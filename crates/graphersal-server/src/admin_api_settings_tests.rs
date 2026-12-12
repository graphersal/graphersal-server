//! Tests of the settings answer's cost (`GET databases/<name>/settings`): what it measures of a
//! big database, and that a slow figure never delays it. Synthetic data only.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use graphersal::persist::StoreOptions;
use graphersal::prelude::{GraphSource, TraversalGraph};
use graphersal_serve::{Exposure, HostCheck};
use serde_json::Value;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};

use crate::database::STORE_DIR;
use crate::layout::ServerDir;
use crate::loader::Loader;
use crate::ops::Admin;
use crate::registry::tests::{add_db, server};
use crate::registry::{DbState, Registry};
use crate::test_support::TempDir;

const WAIT: Duration = Duration::from_secs(120);

/// A database `name` with a closed Store holding `graph`.
fn store_db(dir: &ServerDir, name: &str, graph: TraversalGraph) {
    add_db(dir, name, Some(""), false);
    let path: PathBuf = dir.databases().join(name).join(STORE_DIR);
    graphersal::persist::Store::create_with(path, graph, StoreOptions::new())
        .expect("the store is created")
        .close()
        .expect("the store closes");
}

fn loader_of(dir: &ServerDir) -> Arc<Loader> {
    Loader::new(
        Registry::scan(dir).expect("scan"),
        HostCheck::new(Exposure::Loopback, 8484, "http://127.0.0.1:8484/"),
    )
}

/// The `(part, elapsed_ms)` events of the target `graphersal_server::settings_timing`.
#[derive(Clone, Default)]
struct Timings(Arc<Mutex<Vec<(String, f64)>>>);

struct Fields {
    part: String,
    ms: f64,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "part" {
            self.part = value.to_string();
        }
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        if field.name() == "elapsed_ms" {
            self.ms = value;
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Timings {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "graphersal_server::settings_timing" {
            return;
        }
        let mut fields = Fields {
            part: String::new(),
            ms: 0.0,
        };
        event.record(&mut fields);
        if let Ok(mut all) = self.0.lock() {
            all.push((fields.part, fields.ms));
        }
    }
}

/// The settings view of `name` with the timings of its parts.
fn timed_view(admin: &Admin, name: &str) -> (Value, Duration, Vec<(String, f64)>) {
    let timings = Timings::default();
    let subscriber = tracing_subscriber::registry().with(timings.clone());
    let begun = Instant::now();
    let view = tracing::subscriber::with_default(subscriber, || {
        super::settings::view(admin, name).expect("the view")
    });
    let all = timings.0.lock().unwrap().clone();
    (view, begun.elapsed(), all)
}

/// The parts every settings answer times.
const PARTS: [&str; 10] = [
    "database",
    "limits",
    "durability",
    "mcp",
    "grants",
    "admins",
    "backups",
    "store",
    "recovery",
    "server_defaults",
];

fn print(label: &str, total: Duration, parts: &[(String, f64)]) {
    let mut line = format!("{label}: total {:.1} ms:", total.as_secs_f64() * 1000.0);
    for (part, ms) in parts {
        line.push_str(&format!(" {part}={ms:.2}"));
    }
    eprintln!("{line}");
}

/// The answer times each of its parts (the diagnostic of a slow Settings tab), loaded or not,
/// and an unloaded database has no memory figure.
#[test]
fn the_settings_answer_times_every_part() {
    let temp = TempDir::new("settings-parts");
    let dir = server(&temp);
    store_db(&dir, "kb", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    let admin = Admin::online(loader.clone());

    let (view, total, parts) = timed_view(&admin, "kb");
    print("unloaded", total, &parts);
    for part in PARTS {
        assert!(
            parts.iter().any(|(name, _)| name == part),
            "{part}: {parts:?}"
        );
    }
    assert_eq!(view["database"]["state"], "unloaded");
    assert!(view["database"]["memory_bytes"].is_null(), "{view}");

    loader.load("kb").unwrap();
    assert_eq!(loader.wait("kb", WAIT).unwrap(), DbState::Loaded);
    let (view, total, parts) = timed_view(&admin, "kb");
    print("loaded", total, &parts);
    for part in PARTS {
        assert!(
            parts.iter().any(|(name, _)| name == part),
            "{part}: {parts:?}"
        );
    }
    assert!(
        view["database"]["memory_bytes"].as_u64().unwrap() > 0,
        "{view}"
    );
    loader.shutdown().unwrap();
}

/// The settings of one database read only its own graph: another loaded database's memory is
/// neither walked nor in the answer's source, and it never waits for a graph a writer holds.
#[test]
fn the_settings_of_a_database_do_not_measure_the_other_loaded_ones() {
    let temp = TempDir::new("settings-scope");
    let dir = server(&temp);
    store_db(&dir, "big", GraphSource::large_110k().into_inner());
    store_db(&dir, "other", GraphSource::large_110k().into_inner());
    let loader = loader_of(&dir);
    let admin = Admin::online(loader.clone());
    for name in ["big", "other"] {
        loader.load(name).unwrap();
        assert_eq!(loader.wait(name, WAIT).unwrap(), DbState::Loaded);
    }
    // `other` is held by a writer for the whole test: a view of `big` neither waits for it nor
    // reads it (its figure is measured for the listing, never for `big`'s settings).
    let (_, held) = loader.open_store_of("other").expect("loaded");
    let crate::loader::OpenStoreRef::Plain(store) = held else {
        panic!("a plain database");
    };
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        let _write = store.graph().write();
        ready_tx.send(()).unwrap();
        release_rx.recv().ok();
    });
    ready_rx.recv().unwrap();
    let (view, total, parts) = timed_view(&admin, "big");
    print("loaded, another held by a writer", total, &parts);
    assert!(
        view["database"]["memory_bytes"].as_u64().unwrap() > 0,
        "{view}"
    );
    assert!(total < Duration::from_secs(5), "{total:?}");
    release_tx.send(()).unwrap();
    writer.join().unwrap();
    loader.shutdown().unwrap();
}

/// The server's memory report (`GET /api/v1/admin/server`, [`Loader::memory`]) reads the loaded
/// embedding models from the engine's process-wide cache: it neither walks nor waits for the
/// graph of a loaded database a writer holds (the figure of that database is its last one).
#[test]
fn the_server_memory_report_never_waits_for_a_database_a_writer_holds() {
    let temp = TempDir::new("server-memory-held");
    let dir = server(&temp);
    // `aaa` sorts first: the old report read the models through the first loaded graph, whose
    // process components asked every OTHER open Store (`bbb`) for its live graph.
    store_db(&dir, "aaa", GraphSource::tinkerpop_modern().into_inner());
    store_db(&dir, "bbb", GraphSource::large_110k().into_inner());
    let loader = loader_of(&dir);
    for name in ["aaa", "bbb"] {
        loader.load(name).unwrap();
        assert_eq!(loader.wait(name, WAIT).unwrap(), DbState::Loaded);
    }
    let (_, held) = loader.open_store_of("bbb").expect("loaded");
    let crate::loader::OpenStoreRef::Plain(store) = held else {
        panic!("a plain database");
    };
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        let _write = store.graph().write();
        ready_tx.send(()).unwrap();
        release_rx.recv().ok();
    });
    ready_rx.recv().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let reader = loader.clone();
    let measuring = std::thread::spawn(move || {
        let started = Instant::now();
        let memory = reader.memory();
        done_tx.send((memory, started.elapsed())).ok();
    });
    let answer = done_rx.recv_timeout(Duration::from_secs(30));
    release_tx.send(()).unwrap();
    writer.join().unwrap();
    measuring.join().unwrap();
    let (memory, took) = answer.expect("the report answers while `bbb` is held by a writer");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(memory.databases.contains_key("aaa"), "{memory:?}");
    loader.shutdown().unwrap();
}
