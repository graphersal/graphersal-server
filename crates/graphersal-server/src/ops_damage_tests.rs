//! Tests of verify, repair and swap (round 3 B-CRASH) and of the open-set record: synthetic
//! stores in a temporary server directory, a snapshot file damaged by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use graphersal::persist::{Store, StoreOptions};
use graphersal::prelude::TraversalGraph;
use graphersal_serve::{Exposure, HostCheck};

use super::Admin;
use crate::database::STORE_DIR;
use crate::layout::ServerDir;
use crate::loader::Loader;
use crate::recovery::{OpenFile, OpenRecord};
use crate::registry::tests::{add_db, server};
use crate::registry::{DbState, Registry};
use crate::test_support::TempDir;

const WAIT: Duration = Duration::from_secs(120);

fn check() -> HostCheck {
    HostCheck::new(Exposure::Loopback, 8484, "http://127.0.0.1:8484/")
}

fn store_path(dir: &ServerDir, name: &str) -> PathBuf {
    dir.databases().join(name).join(STORE_DIR)
}

/// A plain database `name` (description "orders") with a closed Store of the modern sample.
fn plain_db(dir: &ServerDir, name: &str) {
    add_db(dir, name, Some("description = \"orders\""), false);
    Store::create_with(
        store_path(dir, name),
        TraversalGraph::tinkerpop_modern(),
        StoreOptions::new(),
    )
    .expect("the store is created")
    .close()
    .expect("the store closes");
}

/// [`plain_db`] with `auto_load = true`: the check after an unclean shutdown loads only such a
/// database (the others stay unloaded).
fn auto_db(dir: &ServerDir, name: &str) {
    add_db(
        dir,
        name,
        Some("description = \"orders\"\nauto_load = true"),
        false,
    );
    Store::create_with(
        store_path(dir, name),
        TraversalGraph::tinkerpop_modern(),
        StoreOptions::new(),
    )
    .expect("the store is created")
    .close()
    .expect("the store closes");
}

/// Every file below `dir`.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Damages the snapshot data of the Store of `name`: flips bytes in the middle of its largest
/// snapshot segment file (a chunk), the way a failing disk would.
pub(crate) fn damage_snapshot(store: &Path) -> PathBuf {
    let segment = files(store)
        .into_iter()
        .filter(|p| {
            let text = p.to_string_lossy();
            text.contains("snap") && !text.ends_with(".json") && !text.contains("manifest")
        })
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .unwrap_or_else(|| panic!("a snapshot segment in {:?}", files(store)));
    let mut bytes = fs::read(&segment).unwrap();
    let middle = bytes.len() / 2;
    let end = (middle + 16).min(bytes.len());
    for byte in &mut bytes[middle..end] {
        *byte ^= 0xA5;
    }
    fs::write(&segment, bytes).unwrap();
    segment
}

fn loader_of(dir: &ServerDir) -> Arc<Loader> {
    Loader::new(Registry::scan(dir).expect("the scan"), check())
}

fn load(loader: &Arc<Loader>, name: &str) -> DbState {
    loader.load(name).expect("the load starts");
    loader.wait(name, WAIT).expect("the state")
}

#[test]
fn a_healthy_database_verifies_loaded_and_unloaded() {
    let temp = TempDir::new("damage-healthy");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    let loader = loader_of(&dir);
    let admin = Admin::online(loader.clone());
    let verified = admin.verify("acme").unwrap();
    assert!(verified.facts.ok, "{:?}", verified.facts);
    assert_eq!(verified.facts.how, "files");
    assert_eq!(verified.state, DbState::Unloaded);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let verified = admin.verify("acme").unwrap();
    assert!(verified.facts.ok, "{:?}", verified.facts);
    assert_eq!(verified.facts.how, "open store");
    assert!(verified.facts.snapshots_checked >= 1);
    assert_eq!(verified.state, DbState::Loaded);
    let report = loader.open_report_of("acme").expect("an open report");
    assert!(report.clean_close);
    loader.shutdown().unwrap();
}

#[test]
fn a_damaged_store_loads_in_maintenance_and_repairs_into_a_new_database_then_swaps() {
    let temp = TempDir::new("damage-repair");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    damage_snapshot(&store_path(&dir, "acme"));
    // Offline: the files verify with problems.
    let offline = Admin::offline(Registry::scan(&dir).unwrap());
    let verified = offline.verify("acme").unwrap();
    assert!(
        !verified.facts.ok,
        "the damage is found: {:?}",
        verified.facts
    );

    let loader = loader_of(&dir);
    let admin = Admin::online(loader.clone());
    let state = load(&loader, "acme");
    let DbState::Maintenance { damage } = &state else {
        panic!("maintenance expected, got {state}");
    };
    assert!(damage.contains("damaged item"), "{damage}");
    assert!(state.is_open());
    // Its context serves it (read-only): the context exists.
    assert!(loader.context("acme").is_some());
    let json = crate::admin_api::entry_json(&loader.registry().get("acme").unwrap(), None);
    assert_eq!(json["state"], "maintenance");
    assert!(json["damage"].as_str().unwrap().contains("damaged item"));
    let verified = admin.verify("acme").unwrap();
    assert!(matches!(verified.state, DbState::Maintenance { .. }));

    // A repair into a new database (default name), the damaged one unchanged.
    let repaired = admin.repair("acme", None).unwrap();
    assert_eq!(repaired.entry.name, "acme-repaired");
    assert_eq!(repaired.source, "acme");
    let config = repaired.entry.config.clone().unwrap();
    assert_eq!(config.description, "orders");
    assert!(!config.auto_load);
    assert!(matches!(
        loader.registry().get("acme").unwrap().state,
        DbState::Maintenance { .. }
    ));
    let json = super::repair_json(&repaired.report);
    assert!(json["damage_items"].as_u64().unwrap() >= 1, "{json}");
    // The repaired database verifies and loads healthy.
    let verified = admin.verify("acme-repaired").unwrap();
    assert!(verified.facts.ok, "{:?}", verified.facts);
    assert_eq!(load(&loader, "acme-repaired"), DbState::Loaded);
    // A second repair takes the next free name.
    let again = admin.repair("acme", None).unwrap();
    assert_eq!(again.entry.name, "acme-repaired-2");
    admin.delete("acme-repaired-2").unwrap();

    // The swap: both unloaded, the copy takes the name, the old one to trash/, loaded again.
    let swapped = admin.swap("acme", "acme-repaired").unwrap();
    assert_eq!(swapped.with, "acme-repaired");
    assert!(swapped.reloaded);
    assert!(swapped.trash.starts_with(dir.trash()));
    assert!(swapped.trash.join(STORE_DIR).is_dir());
    assert!(loader.registry().get("acme-repaired").is_err());
    let config = loader.registry().get("acme").unwrap().config.unwrap();
    assert_eq!(config.description, "orders");
    assert_eq!(loader.wait("acme", WAIT).unwrap(), DbState::Loaded);
    let verified = admin.verify("acme").unwrap();
    assert!(verified.facts.ok, "{:?}", verified.facts);
    loader.shutdown().unwrap();
}

#[test]
fn layers_and_bases_are_refused_and_swaps_check_their_rules() {
    let temp = TempDir::new("damage-rules");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    plain_db(&dir, "other");
    add_db(&dir, "frozen", Some("role = \"base\""), false);
    Store::create_with(
        store_path(&dir, "frozen"),
        TraversalGraph::tinkerpop_modern(),
        StoreOptions::new(),
    )
    .unwrap()
    .close()
    .unwrap();
    let admin = Admin::offline(Registry::scan(&dir).unwrap());
    let err = admin.repair("frozen", None).unwrap_err();
    assert!(err.to_string().contains("restore a backup"), "{err}");
    let err = admin.swap("acme", "acme").unwrap_err();
    assert!(err.to_string().contains("its own place"), "{err}");
    let err = admin.swap("acme", "frozen").unwrap_err();
    assert!(err.to_string().contains("plain normal"), "{err}");
    admin.alias_set("orders", "other").unwrap();
    let err = admin.swap("acme", "other").unwrap_err();
    assert!(err.to_string().contains("aliases orders"), "{err}");
    // Offline, a swap works without a loader.
    admin.alias_remove("orders").unwrap();
    let swapped = admin.swap("acme", "other").unwrap();
    assert!(!swapped.reloaded);
    assert_eq!(admin.registry().list().len(), 2);
}

#[test]
fn the_loader_records_its_open_set_in_server_open() {
    let temp = TempDir::new("damage-open-set");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    plain_db(&dir, "beta");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    assert_eq!(
        OpenFile::read(&dir).unwrap().unwrap().databases,
        Vec::<String>::new()
    );
    load(&loader, "acme");
    load(&loader, "beta");
    assert_eq!(
        OpenFile::read(&dir).unwrap().unwrap().databases,
        ["acme", "beta"]
    );
    loader.unload("acme").unwrap();
    assert_eq!(OpenFile::read(&dir).unwrap().unwrap().databases, ["beta"]);
    loader.shutdown().unwrap();
    assert_eq!(
        OpenFile::read(&dir).unwrap().unwrap().databases,
        Vec::<String>::new()
    );
    // The graph data is untouched by all of this.
    let store = Store::open(store_path(&dir, "acme"), StoreOptions::new()).unwrap();
    assert_eq!(store.graph().read().vertex_count(), 6);
    store.close().unwrap();
}

// ---- the background check after an unclean shutdown (crate::recovery) ----

use crate::recovery::{
    CheckOutcome, Previous, Recovery, UncleanShutdown, read_report, start_check,
};
use graphersal_session::RunOptions;
use serde_json::Value;

/// What the last server left: it had `names` open.
fn previous_with(names: &[&str]) -> Previous {
    Previous {
        pid: Some(4242),
        started_at_ms: None,
        url: None,
        databases: Some(names.iter().map(|n| n.to_string()).collect()),
        run_file_left: true,
        interrupted: Vec::new(),
    }
}

/// Runs `script` on the database `name` (`ok` of the answer).
fn run_script(loader: &Loader, name: &str, script: &'static str) -> bool {
    let context = loader.context(name).expect("the database is served");
    let text = context
        .call(move |session| session.execute(script, &RunOptions::default()))
        .expect("the session answers");
    let answer: Value = serde_json::from_str(&text).expect("a JSON answer");
    answer["ok"] == Value::Bool(true)
}

/// The report once `done` (120 s at most).
fn report_done(recovery: &Recovery) -> UncleanShutdown {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let report = recovery.current().expect("a report");
        if report.done {
            return report;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the checks did not end: {report:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_database_is_served_while_its_verify_runs_in_the_background() {
    let temp = TempDir::new("damage-serve-first");
    let dir = server(&temp);
    auto_db(&dir, "acme");
    let loader = loader_of(&dir);
    let recovery = Arc::new(Recovery::open(&dir));
    // The verify is held in the middle (before the engine's verify starts).
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(
        gate.wait_for(1, Duration::from_secs(60)),
        "the background verify starts"
    );
    // It is served, reads and writes, while the verify has not ended.
    assert_eq!(
        loader.registry().get("acme").unwrap().state,
        DbState::Loaded
    );
    assert!(run_script(&loader, "acme", "g.v().count()"));
    assert!(run_script(
        &loader,
        "acme",
        r#"g.add_v("person").iterate()"#
    ));
    // The report says `verifying`, with the open report already in it, in memory and in the file.
    let check = recovery.current().unwrap().databases[0].clone();
    assert_eq!(check.outcome, CheckOutcome::Verifying, "{check:?}");
    assert_eq!(check.state.as_deref(), Some("loaded"));
    assert!(
        check.recovery.is_some(),
        "the open report is published early"
    );
    assert!(check.verify.is_none());
    assert!(!recovery.current().unwrap().done);
    let file = read_report(&dir).expect("recovery.json");
    assert_eq!(file.databases[0].outcome, CheckOutcome::Verifying);
    assert_eq!(
        serde_json::to_value(file.databases[0].outcome).unwrap(),
        "verifying"
    );
    // The admin's own verify of the same database does not run beside it.
    let err = Admin::online(loader.clone()).verify("acme").unwrap_err();
    assert!(
        matches!(err, crate::error::ServerError::Busy { .. }),
        "{err}"
    );
    // Released: the verify ends and the result is the check's.
    gate.release();
    let report = report_done(&recovery);
    let check = &report.databases[0];
    assert_eq!(check.outcome, CheckOutcome::Ok, "{check:?}");
    assert_eq!(check.verify.as_ref().unwrap().how, "open store");
    assert_eq!(
        read_report(&dir).unwrap().databases[0].outcome,
        CheckOutcome::Ok
    );
    // The right to verify is free again.
    assert!(
        Admin::online(loader.clone())
            .verify("acme")
            .unwrap()
            .facts
            .ok
    );
    loader.shutdown().unwrap();
}

#[test]
fn damage_found_by_the_background_verify_makes_the_served_database_read_only() {
    let temp = TempDir::new("damage-background");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    let loader = loader_of(&dir);
    // Served and healthy; the damage happens on disk afterwards.
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    damage_snapshot(&store_path(&dir, "acme"));
    assert!(run_script(
        &loader,
        "acme",
        r#"g.add_v("person").iterate()"#
    ));
    let recovery = Arc::new(Recovery::open(&dir));
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    let check = &report.databases[0];
    assert_eq!(check.outcome, CheckOutcome::Damaged, "{check:?}");
    assert_eq!(check.state.as_deref(), Some("maintenance"), "{check:?}");
    assert!(
        check
            .damage
            .as_deref()
            .unwrap_or_default()
            .contains("verify found")
    );
    assert!(
        check
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("read-only from now on"),
        "{check:?}"
    );
    // The database was up all along and is now in maintenance: reads work, writes are refused.
    assert!(matches!(
        loader.registry().get("acme").unwrap().state,
        DbState::Maintenance { .. }
    ));
    assert!(run_script(&loader, "acme", "g.v().count()"));
    assert!(!run_script(
        &loader,
        "acme",
        r#"g.add_v("person").iterate()"#
    ));
    assert!(!read_report(&dir).unwrap().databases[0].damage.is_none());
    let _ = loader.shutdown();
}

#[test]
fn a_stop_during_a_background_verify_does_not_wait_for_it() {
    let temp = TempDir::new("damage-stop-verify");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    plain_db(&dir, "beta");
    let loader = loader_of(&dir);
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme", "beta"]),
        vec!["acme".to_string(), "beta".to_string()],
        Admin::online(loader.clone()),
    );
    // Both verifies are under way (two at a time), neither ends.
    assert!(gate.wait_for(2, Duration::from_secs(60)));
    let begun = std::time::Instant::now();
    loader.shutdown().unwrap();
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "the stop took {:?}",
        begun.elapsed()
    );
    // The report is done: every unfinished check cancelled, written to the file.
    let file = read_report(&dir).unwrap();
    assert!(file.done);
    for check in &file.databases {
        assert_eq!(check.outcome, CheckOutcome::Cancelled, "{check:?}");
        assert!(
            check
                .message
                .as_deref()
                .unwrap()
                .contains(&format!("db verify {}", check.name))
        );
    }
    // The verifies that outlive the stop write nothing.
    let before = std::fs::read_to_string(dir.recovery_path()).unwrap();
    gate.release();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        std::fs::read_to_string(dir.recovery_path()).unwrap(),
        before
    );
    assert!(
        !dir.databases().join("acme").join("verify.json").exists(),
        "no result kept after the stop"
    );
    // The Stores closed cleanly: they open again at once (their verify did not end, so
    // `server.open` still names them: the tests below).
    let store = Store::open(store_path(&dir, "acme"), StoreOptions::new()).unwrap();
    store.close().unwrap();
}

/// `server.open` of `dir`: the open set and the databases marked as cut short by the stop.
fn open_set(dir: &ServerDir) -> Option<(Vec<String>, Vec<String>)> {
    OpenFile::read(dir)
        .unwrap()
        .map(|open| (open.databases, open.interrupted))
}

#[test]
fn a_database_whose_verify_the_stop_cut_short_is_checked_again_at_the_next_start() {
    let temp = TempDir::new("damage-recheck");
    let dir = server(&temp);
    auto_db(&dir, "acme");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(gate.wait_for(1, Duration::from_secs(60)));
    loader.shutdown().unwrap();
    // The stop is clean, yet the database is still in the open set, marked: its verify did not
    // end, so server.open is not removed.
    loader.end_open_record(&dir).unwrap();
    assert_eq!(
        open_set(&dir),
        Some((vec!["acme".to_string()], vec!["acme".to_string()]))
    );
    let file = read_report(&dir).unwrap();
    assert_eq!(file.databases[0].outcome, CheckOutcome::Cancelled);
    assert!(
        file.databases[0]
            .message
            .as_deref()
            .unwrap()
            .contains("checked again from the start")
    );
    gate.release();
    std::thread::sleep(Duration::from_millis(500));
    drop(loader);

    // The next start: the ordinary scheme finds it (detect -> check).
    let previous = crate::recovery::detect(&dir).expect("server.open is left");
    assert!(!previous.run_file_left);
    assert_eq!(previous.interrupted, ["acme"]);
    assert_eq!(previous.databases, Some(vec!["acme".to_string()]));
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 2)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let gate = loader.hold_verifies();
    let names = crate::recovery::names_to_check(&previous, &loader);
    assert_eq!(names, ["acme"]);
    let begun = start_check(
        &loader,
        &recovery,
        &previous,
        names,
        Admin::online(loader.clone()),
    );
    let headline = begun.headline();
    assert!(
        headline.contains("was stopped before the background verify of acme ended")
            && !headline.contains("did not stop cleanly"),
        "{headline}"
    );
    assert!(gate.wait_for(1, Duration::from_secs(60)), "verified again");
    // Served while the second verify runs, still in the open set, the reason said.
    assert_eq!(
        loader.registry().get("acme").unwrap().state,
        DbState::Loaded
    );
    let check = recovery.current().unwrap().databases[0].clone();
    assert_eq!(check.outcome, CheckOutcome::Verifying, "{check:?}");
    assert!(
        check
            .message
            .as_deref()
            .unwrap()
            .contains("stopped before its verify of this database ended"),
        "{check:?}"
    );
    assert_eq!(open_set(&dir), Some((vec!["acme".to_string()], vec![])));
    gate.release();
    let report = report_done(&recovery);
    let check = &report.databases[0];
    assert_eq!(check.outcome, CheckOutcome::Ok, "{check:?}");
    assert!(
        check
            .message
            .as_deref()
            .unwrap()
            .contains("checked again from the start"),
        "{check:?}"
    );
    // The verify ended: the stop is clean and leaves no open set.
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(open_set(&dir), None);
    assert!(crate::recovery::detect(&dir).is_none());
}

#[test]
fn a_stop_after_the_verifies_ended_leaves_no_open_set_and_only_the_unfinished_one_stays() {
    let temp = TempDir::new("damage-recheck-finished");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    plain_db(&dir, "beta");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    // acme's verify ends before the stop.
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    assert_eq!(report.databases[0].outcome, CheckOutcome::Ok);
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(open_set(&dir), None, "a finished verify leaves the set");

    // Next process: acme's verify has ended, beta's is held when the stop comes.
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 2)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["beta"]),
        vec!["beta".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(gate.wait_for(1, Duration::from_secs(60)));
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    // acme closed cleanly with no pending verify: gone; beta stays, marked.
    assert_eq!(
        open_set(&dir),
        Some((vec!["beta".to_string()], vec!["beta".to_string()]))
    );
    gate.release();
    std::thread::sleep(Duration::from_millis(500));
}

#[test]
fn at_most_the_worker_bound_verifies_run_at_once() {
    let temp = TempDir::new("damage-bound");
    let dir = server(&temp);
    for name in ["a", "b", "c"] {
        auto_db(&dir, name);
    }
    let loader = loader_of(&dir);
    let recovery = Arc::new(Recovery::open(&dir));
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["a", "b", "c"]),
        vec!["a".into(), "b".into(), "c".into()],
        Admin::online(loader.clone()),
    );
    assert!(gate.wait_for(crate::recovery::VERIFY_WORKERS, Duration::from_secs(60)));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !gate.wait_for(
            crate::recovery::VERIFY_WORKERS + 1,
            Duration::from_millis(300)
        ),
        "a third verify started beside the first two"
    );
    // All three are served meanwhile.
    for name in ["a", "b", "c"] {
        assert!(run_script(&loader, name, "g.v().count()"), "{name}");
    }
    gate.release();
    let report = report_done(&recovery);
    assert!(
        report
            .databases
            .iter()
            .all(|c| c.outcome == CheckOutcome::Ok),
        "{report:?}"
    );
    loader.shutdown().unwrap();
}

// ---- the background check is incremental and cancellable (engine 0.12 verify) ----

#[test]
fn a_stop_cancels_a_background_verify_joins_its_thread_and_the_next_start_checks_it_again() {
    let temp = TempDir::new("damage-stop-cancel");
    let dir = server(&temp);
    plain_db(&dir, "acme");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    // The latch is never released: only the cancel of the verify's token lets it go on.
    let _gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(_gate.wait_for(1, Duration::from_secs(60)));
    let begun = std::time::Instant::now();
    loader.shutdown().unwrap();
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "the stop took {:?}",
        begun.elapsed()
    );
    // The check thread was joined: its right to verify is free, nothing was kept.
    assert!(
        loader.begin_verify("acme").is_ok(),
        "no verify of acme is running any more"
    );
    assert!(!dir.databases().join("acme").join("verify.json").exists());
    let file = read_report(&dir).unwrap();
    assert_eq!(file.databases[0].outcome, CheckOutcome::Cancelled);
    // Marked in server.open: the clean stop keeps the file.
    loader.end_open_record(&dir).unwrap();
    assert_eq!(
        open_set(&dir),
        Some((vec!["acme".to_string()], vec!["acme".to_string()]))
    );
    drop(loader);

    // The next start checks it again and ends with a clean stop.
    let previous = crate::recovery::detect(&dir).expect("server.open is left");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 2)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let names = crate::recovery::names_to_check(&previous, &loader);
    assert_eq!(names, ["acme"]);
    start_check(
        &loader,
        &recovery,
        &previous,
        names,
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    assert_eq!(report.databases[0].outcome, CheckOutcome::Ok, "{report:?}");
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(open_set(&dir), None);
}

#[test]
fn an_unload_cancels_a_background_verify_and_keeps_the_database_marked_for_the_next_start() {
    let temp = TempDir::new("damage-unload-cancel");
    let dir = server(&temp);
    auto_db(&dir, "acme");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let _gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(_gate.wait_for(1, Duration::from_secs(60)));
    // The unload cancels the verify (the latch is never released) and waits for it to end.
    let begun = std::time::Instant::now();
    assert!(loader.unload("acme").unwrap());
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "the unload took {:?}",
        begun.elapsed()
    );
    let report = report_done(&recovery);
    let check = &report.databases[0];
    assert_eq!(check.outcome, CheckOutcome::Cancelled, "{check:?}");
    assert!(
        check
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("unloaded before its verify ended"),
        "{check:?}"
    );
    assert!(
        !dir.databases().join("acme").join("verify.json").exists(),
        "a cancelled verify keeps no result"
    );
    // Unloaded, yet still in the open set, marked; a clean stop keeps server.open.
    assert_eq!(
        open_set(&dir),
        Some((vec!["acme".to_string()], vec!["acme".to_string()]))
    );
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(
        open_set(&dir),
        Some((vec!["acme".to_string()], vec!["acme".to_string()]))
    );
    drop(loader);

    // The next start finds it and checks it again from the start.
    let previous = crate::recovery::detect(&dir).expect("server.open is left");
    assert_eq!(previous.interrupted, ["acme"]);
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 2)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let names = crate::recovery::names_to_check(&previous, &loader);
    start_check(
        &loader,
        &recovery,
        &previous,
        names,
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    assert_eq!(report.databases[0].outcome, CheckOutcome::Ok, "{report:?}");
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(
        open_set(&dir),
        None,
        "verified to the end: the mark is gone"
    );
}

#[test]
fn a_verify_that_ends_drops_the_mark_of_an_unload_and_a_reload_keeps_it() {
    let temp = TempDir::new("damage-unload-mark");
    let dir = server(&temp);
    auto_db(&dir, "acme");
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(OpenRecord::new(dir.clone(), 1)));
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    let gate = loader.hold_verifies();
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    assert!(gate.wait_for(1, Duration::from_secs(60)));
    assert!(loader.unload("acme").unwrap());
    report_done(&recovery);
    // Loaded again: a load is no verify, the mark stays.
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(
        open_set(&dir),
        Some((vec!["acme".to_string()], vec!["acme".to_string()]))
    );
    // An admin's verify reads it to the end: the mark is gone, a clean stop leaves nothing.
    gate.release();
    assert!(
        Admin::online(loader.clone())
            .verify("acme")
            .unwrap()
            .facts
            .ok
    );
    assert_eq!(open_set(&dir), Some((vec!["acme".to_string()], vec![])));
    loader.shutdown().unwrap();
    loader.end_open_record(&dir).unwrap();
    assert_eq!(open_set(&dir), None);
}

#[test]
fn the_background_check_is_incremental_and_an_admin_verify_stays_full() {
    let temp = TempDir::new("damage-incremental");
    let dir = server(&temp);
    auto_db(&dir, "acme");
    // A second snapshot: the newest is what loading needs (verified from the files, before the
    // load, never recorded), the older one belongs to the rest (verified by the open Store,
    // which records it, so the next check skips it).
    let store = Store::open(store_path(&dir, "acme"), StoreOptions::new()).unwrap();
    store
        .graph()
        .write()
        .traversal_mut()
        .add_v("person")
        .to_list()
        .unwrap();
    store.checkpoint(None).unwrap();
    store.close().unwrap();
    // First start after a kill: no record of verified files yet, so the incremental check
    // reads everything and records what the open Store read (an open writable Store).
    let loader = loader_of(&dir);
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    let first = report.databases[0].verify.clone().expect("verified");
    assert_eq!(report.databases[0].outcome, CheckOutcome::Ok, "{report:?}");
    assert!(first.files_checked >= 1, "{first:?}");
    assert_eq!(first.files_skipped, 0, "{first:?}");
    loader.shutdown().unwrap();
    drop(loader);

    // Second start: the check skips what the first one read and is unchanged.
    let loader = loader_of(&dir);
    let recovery = Arc::new(Recovery::open(&dir));
    loader.set_recovery(recovery.clone());
    start_check(
        &loader,
        &recovery,
        &previous_with(&["acme"]),
        vec!["acme".to_string()],
        Admin::online(loader.clone()),
    );
    let report = report_done(&recovery);
    let check = &report.databases[0];
    assert_eq!(check.outcome, CheckOutcome::Ok, "{check:?}");
    let second = check.verify.clone().expect("verified");
    assert!(second.incremental, "{second:?}");
    assert!(second.files_skipped >= 1, "{second:?}");
    // In recovery.json (camelCase on disk) and the last verify (verify.json).
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.recovery_path()).unwrap()).unwrap();
    assert_eq!(file["databases"][0]["verify"]["incremental"], true);
    assert!(
        file["databases"][0]["verify"]["filesSkipped"]
            .as_u64()
            .unwrap()
            >= 1
    );
    let last = crate::recovery::LastVerify::read(&dir.databases().join("acme")).unwrap();
    assert!(last.incremental && last.files_skipped >= 1, "{last:?}");
    assert!(
        last.headline().contains("incremental"),
        "{}",
        last.headline()
    );
    // An admin's verify stays the full deep check: every file read, nothing skipped.
    let full = Admin::online(loader.clone()).verify("acme").unwrap().facts;
    assert!(!full.incremental, "{full:?}");
    assert_eq!(full.files_skipped, 0, "{full:?}");
    assert!(
        full.files_checked >= second.files_checked + second.files_skipped,
        "{full:?}"
    );
    let answer =
        crate::admin_api::verify_json(&Admin::online(loader.clone()).verify("acme").unwrap());
    assert_eq!(answer["incremental"], false, "{answer}");
    assert!(answer["files_checked"].as_u64().unwrap() >= 1, "{answer}");
    assert_eq!(answer["files_skipped"], 0, "{answer}");
    loader.shutdown().unwrap();
}
