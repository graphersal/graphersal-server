//! Tests of the loader: synthetic stores (the `modern` and `large` samples) in a temporary
//! server directory, real session threads.

use std::path::PathBuf;
use std::sync::mpsc::channel;

use graphersal::persist::StoreOptions;
use graphersal::prelude::{GraphSource, TraversalGraph};
use graphersal::storage::BaseRef;
use graphersal_serve::{Exposure, layer_base_of_store};
use graphersal_session::RunOptions;
use serde_json::Value;

use super::*;
use crate::database::{DATABASE_FILE, STORE_DIR};
use crate::layout::ServerDir;
use crate::registry::tests::{add_db, server};
use crate::test_support::{TempDir, skip_on_ci};

const WAIT: Duration = Duration::from_secs(120);

fn check() -> HostCheck {
    HostCheck::new(Exposure::Loopback, 8484, "http://127.0.0.1:8484/")
}

fn store_path(dir: &ServerDir, name: &str) -> PathBuf {
    dir.databases().join(name).join(STORE_DIR)
}

/// A database `name` with the configuration text `config` and a closed Store holding `graph`.
fn store_db(dir: &ServerDir, name: &str, config: &str, graph: TraversalGraph) {
    add_db(dir, name, Some(config), false);
    Store::create_with(store_path(dir, name), graph, StoreOptions::new())
        .expect("the store is created")
        .close()
        .expect("the store closes");
}

/// A base database `name` holding the modern sample (`database.toml` as written by hand:
/// `read_only` not set).
fn base_db(dir: &ServerDir, name: &str) {
    store_db(
        dir,
        name,
        "role = \"base\"",
        TraversalGraph::tinkerpop_modern(),
    );
}

/// A layer database `name` over the base database `base` (an empty closed layer store).
fn layer_db(dir: &ServerDir, name: &str, base: &str) {
    add_db(
        dir,
        name,
        Some(&format!("kind = \"layer\"\nbase = \"{base}\"")),
        false,
    );
    let opened = layer_base_of_store(store_path(dir, base)).expect("the base");
    Store::<LayeredGraph>::create_layer(store_path(dir, name), &opened.base, StoreOptions::new())
        .expect("the layer store is created")
        .close()
        .expect("the layer store closes");
}

fn loader_of(dir: &ServerDir) -> Arc<Loader> {
    Loader::new(Registry::scan(dir).expect("the scan"), check())
}

/// Loads `name` and waits for the end of the load.
fn load(loader: &Arc<Loader>, name: &str) -> DbState {
    assert_eq!(
        loader.load(name).expect("the load starts"),
        LoadStart::Started
    );
    loader.wait(name, WAIT).expect("the state")
}

fn state(loader: &Loader, name: &str) -> DbState {
    loader.registry().get(name).expect("the entry").state
}

/// The graph info of the session behind `context`.
fn info(context: &Context) -> Value {
    context
        .call(|session| session.info().map_err(String::from))
        .expect("the session answers")
        .expect("the info")
}

fn vertices(context: &Context) -> i64 {
    info(context)["vertex_count"].as_i64().expect("a count")
}

/// Runs `script`: `Ok(answer)` or `Err(error text)`.
fn run(context: &Context, script: &'static str) -> Result<Value, String> {
    let text = context
        .call(move |session| session.execute(script, &RunOptions::default()))
        .expect("the session answers");
    let answer: Value = serde_json::from_str(&text).expect("a JSON answer");
    if answer["ok"] == Value::Bool(false) {
        return Err(answer["execution"]["error"].to_string());
    }
    Ok(answer)
}

const WRITE: &str = r#"g.add_v("person").iterate()"#;

/// The vertex count of the closed plain Store of `name`, and whether it was closed cleanly.
fn closed_store(dir: &ServerDir, name: &str) -> (usize, bool) {
    let clean = Store::inspect(store_path(dir, name))
        .expect("inspect")
        .clean;
    let store = Store::open(store_path(dir, name), StoreOptions::new()).expect("the store opens");
    let count = store.graph().read().vertex_count();
    store.close().expect("the store closes");
    (count, clean)
}

#[test]
fn a_plain_database_loads_and_unloads_cleanly() {
    let temp = TempDir::new("loader-plain");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert!(loader.context("acme").is_none());
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(loader.loaded(), ["acme"]);
    // A second load is no error.
    assert_eq!(loader.load("ACME").unwrap(), LoadStart::AlreadyLoaded);
    let context = loader.context("acme").expect("served");
    assert_eq!(context.mount_path(), Some("/db/acme"));
    assert!(
        context.store().is_some(),
        "served as the session's database"
    );
    assert!(!context.is_read_only());
    assert_eq!(vertices(&context), 6);
    run(&context, WRITE).expect("a write");
    drop(context);
    assert!(loader.unload("acme").unwrap());
    assert_eq!(state(&loader, "acme"), DbState::Unloaded);
    assert!(loader.context("acme").is_none());
    assert!(!loader.unload("acme").unwrap(), "not loaded any more");
    assert_eq!(closed_store(&dir, "acme"), (7, true));
    // Loaded again: the lock was released.
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(vertices(&loader.context("acme").unwrap()), 7);
    loader.shutdown().expect("the shutdown");
    assert!(loader.loaded().is_empty());
    assert_eq!(closed_store(&dir, "acme"), (7, true));
}

#[test]
fn a_layer_and_its_base_share_one_layer_base() {
    let temp = TempDir::new("loader-layers");
    let dir = server(&temp);
    base_db(&dir, "base");
    layer_db(&dir, "l1", "base");
    layer_db(&dir, "l2", "base");
    let loader = loader_of(&dir);

    // The base enters the pool with its first layer, without its own HTTP graph.
    assert_eq!(load(&loader, "l1"), DbState::Loaded);
    assert_eq!(state(&loader, "base"), DbState::Unloaded);
    assert!(loader.context("base").is_none());
    assert_eq!(
        loader.pooled_bases(),
        BTreeMap::from([("base".to_string(), vec!["l1".to_string()])])
    );
    let pooled = loader.lock().pool["base"].base.clone();
    // S0: the identity read from the files equals the pooled base's.
    let inspected = Store::inspect(store_path(&dir, "base")).expect("inspect");
    assert_eq!(
        pooled.base_ref(),
        Some(&BaseRef::new(
            inspected.graph_id,
            inspected.commit_seq,
            inspected.last_commit_at
        ))
    );
    let base_graph_of = |name: &str| -> Arc<TraversalGraph> {
        let state = loader.lock();
        let db = &state.loaded[name];
        match (&db.layer_store, &db.served_layer) {
            (Some(store), _) => store.graph().read().base().clone(),
            (None, Some(layer)) => layer.read().base().clone(),
            (None, None) => panic!("{name} is no layer"),
        }
    };
    assert!(Arc::ptr_eq(&base_graph_of("l1"), pooled.graph()));

    // A second layer and the base loaded for reading: the same Arc.
    assert_eq!(load(&loader, "l2"), DbState::Loaded);
    assert_eq!(load(&loader, "base"), DbState::Loaded);
    assert!(Arc::ptr_eq(&base_graph_of("l2"), pooled.graph()));
    assert!(Arc::ptr_eq(&base_graph_of("base"), pooled.graph()));
    assert_eq!(
        loader.pooled_bases()["base"],
        ["base".to_string(), "l1".to_string(), "l2".to_string()]
    );

    // The layers write their own data; the base is read-only although database.toml does not
    // say so.
    let l1 = loader.context("l1").unwrap();
    run(&l1, WRITE).expect("a layer writes");
    assert_eq!(vertices(&l1), 7);
    assert_eq!(vertices(&loader.context("l2").unwrap()), 6);
    let base = loader.context("base").unwrap();
    assert!(base.is_read_only());
    let refused = run(&base, WRITE).expect_err("the base refuses");
    assert!(refused.contains("read-only"), "{refused}");
    assert!(refused.contains("base database"), "{refused}");
    assert_eq!(vertices(&base), 6);
    assert!(matches!(
        loader.set_read_only("base", false),
        Err(ServerError::ReadOnly { .. })
    ));
    drop((l1, base));

    // Unloading the base is refused while a loaded layer uses it.
    let err = loader.unload("base").expect_err("refused");
    assert!(err.to_string().contains("l1, l2"), "{err}");
    assert!(loader.unload("l1").unwrap());
    assert!(loader.unload("l2").unwrap());
    assert_eq!(loader.pooled_bases()["base"], ["base".to_string()]);
    assert!(loader.unload("base").unwrap());
    assert!(
        loader.pooled_bases().is_empty(),
        "released with its last user"
    );

    // A layer alone: the base leaves the pool with it.
    assert_eq!(load(&loader, "l1"), DbState::Loaded);
    assert_eq!(
        vertices(&loader.context("l1").unwrap()),
        7,
        "the layer kept its commit"
    );
    assert_eq!(loader.pooled_bases().len(), 1);
    assert!(loader.unload("l1").unwrap());
    assert!(loader.pooled_bases().is_empty());
    let layer = Store::inspect(store_path(&dir, "l1")).expect("inspect");
    assert!(layer.clean, "the layer store closed cleanly");
}

#[test]
fn an_unload_lets_a_running_request_finish() {
    let temp = TempDir::new("loader-unload-busy");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let context = loader.context("acme").unwrap();
    let (started, running) = channel();
    let request = std::thread::spawn(move || {
        context
            .call(move |session| {
                let _ = started.send(());
                std::thread::sleep(Duration::from_millis(400));
                session.execute(WRITE, &RunOptions::default())
            })
            .expect("the session answers")
    });
    running.recv().expect("the request runs");
    let begun = Instant::now();
    assert!(loader.unload("acme").unwrap());
    assert!(
        begun.elapsed() >= Duration::from_millis(200),
        "the unload waited for the request"
    );
    let answer: Value = serde_json::from_str(&request.join().unwrap()).unwrap();
    assert_eq!(answer["ok"], Value::Bool(true), "{answer}");
    assert_eq!(
        closed_store(&dir, "acme"),
        (7, true),
        "its commit is durable"
    );
}

#[test]
fn a_failed_load_is_failed_with_its_reason() {
    let temp = TempDir::new("loader-failed");
    let dir = server(&temp);
    // A store directory holding no Store.
    add_db(&dir, "broken", Some(""), true);
    // A layer whose base store is gone after the scan.
    base_db(&dir, "base");
    layer_db(&dir, "layer", "base");
    let loader = loader_of(&dir);
    std::fs::remove_dir_all(store_path(&dir, "base")).unwrap();
    std::fs::create_dir(store_path(&dir, "base")).unwrap();

    let state = load(&loader, "broken");
    assert_eq!(state.as_str(), "failed", "{state}");
    assert!(state.to_string().contains("store"), "{state}");
    assert!(loader.context("broken").is_none());
    let state = load(&loader, "layer");
    assert_eq!(state.as_str(), "failed", "{state}");
    assert!(loader.pooled_bases().is_empty());
    // Failed loads may be tried again; a database without configuration cannot be loaded.
    assert_eq!(loader.load("broken").unwrap(), LoadStart::Started);
    loader.wait("broken", WAIT).unwrap();
    add_db(&dir, "no-config", None, true);
    let loader = loader_of(&dir);
    assert!(matches!(
        loader.load("no-config"),
        Err(ServerError::DatabaseFailed { .. })
    ));
    assert!(matches!(
        loader.load("missing"),
        Err(ServerError::NotFound { .. })
    ));
}

#[test]
fn the_runtime_read_only_toggle_refuses_writes_and_is_persisted() {
    let temp = TempDir::new("loader-read-only");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    store_db(
        &dir,
        "frozen",
        "read_only = true",
        TraversalGraph::tinkerpop_modern(),
    );
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(load(&loader, "frozen"), DbState::Loaded);
    let acme = loader.context("acme").unwrap();
    run(&acme, WRITE).expect("writable");

    loader.set_read_only("acme", true).expect("turned on");
    assert!(acme.is_read_only());
    let refused = run(&acme, WRITE).expect_err("refused");
    assert!(refused.contains("read-only"), "{refused}");
    assert!(refused.contains("'acme'"), "{refused}");
    let text = std::fs::read_to_string(dir.databases().join("acme").join(DATABASE_FILE)).unwrap();
    assert!(text.contains("read_only = true"), "{text}");

    loader.set_read_only("acme", false).expect("turned off");
    run(&acme, WRITE).expect("writable again");
    assert_eq!(vertices(&acme), 8);

    // Loaded read-only from its database.toml.
    let frozen = loader.context("frozen").unwrap();
    assert!(frozen.is_read_only());
    run(&frozen, WRITE).expect_err("refused");
    loader.set_read_only("frozen", false).unwrap();
    run(&frozen, WRITE).expect("writable");
    drop((acme, frozen));
    loader.shutdown().unwrap();
}

#[test]
fn loading_a_large_database_does_not_delay_requests_to_a_loaded_one() {
    if skip_on_ci("timing") {
        return;
    }
    let temp = TempDir::new("loader-large");
    let dir = server(&temp);
    store_db(&dir, "small", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "big", "", GraphSource::large_110k().into_inner());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "small"), DbState::Loaded);
    let small = loader.context("small").unwrap();

    let begun = Instant::now();
    assert_eq!(loader.load("big").unwrap(), LoadStart::Started);
    let mut samples = 0;
    let mut slowest = Duration::ZERO;
    while state(&loader, "big") == DbState::Loading {
        let asked = Instant::now();
        assert_eq!(vertices(&small), 6);
        slowest = slowest.max(asked.elapsed());
        samples += 1;
    }
    let load_time = begun.elapsed();
    assert_eq!(loader.wait("big", WAIT).unwrap(), DbState::Loaded);
    eprintln!(
        "big loaded in {} ms; {samples} requests to small meanwhile, slowest {} ms",
        load_time.as_millis(),
        slowest.as_millis()
    );
    assert!(samples > 0, "no request ran during the load");
    assert!(
        slowest < Duration::from_millis(250),
        "a request waited {} ms",
        slowest.as_millis()
    );
    drop(small);
    loader.shutdown().unwrap();
}

#[test]
fn the_server_auto_loads_at_start_and_unloads_at_stop() {
    let temp = TempDir::new("loader-serve");
    let dir = server(&temp);
    store_db(
        &dir,
        "auto",
        "auto_load = true",
        TraversalGraph::tinkerpop_modern(),
    );
    store_db(&dir, "manual", "", TraversalGraph::tinkerpop_modern());
    base_db(&dir, "base");
    add_db(
        &dir,
        "layer",
        Some("kind = \"layer\"\nbase = \"base\"\nauto_load = true"),
        false,
    );
    {
        let opened = layer_base_of_store(store_path(&dir, "base")).unwrap();
        Store::<LayeredGraph>::create_layer(
            store_path(&dir, "layer"),
            &opened.base,
            StoreOptions::new(),
        )
        .unwrap()
        .close()
        .unwrap();
    }
    // Failed at the scan: skipped.
    add_db(&dir, "broken", Some("auto_load = true"), false);

    let running = crate::serve::start(
        dir.root(),
        crate::serve::ServeOptions::new().with_listen("127.0.0.1:0".parse().unwrap()),
    )
    .expect("the server starts");
    let loader = running.loader().clone();
    assert_eq!(loader.wait("auto", WAIT).unwrap(), DbState::Loaded);
    assert_eq!(loader.wait("layer", WAIT).unwrap(), DbState::Loaded);
    assert_eq!(state(&loader, "manual"), DbState::Unloaded);
    assert_eq!(state(&loader, "base"), DbState::Unloaded);
    assert_eq!(state(&loader, "broken").as_str(), "failed");
    run(&loader.context("auto").unwrap(), WRITE).expect("a write");
    running.stop().expect("the server stops");
    assert!(loader.loaded().is_empty());
    assert!(loader.pooled_bases().is_empty());
    assert_eq!(closed_store(&dir, "auto"), (7, true));
    assert!(Store::inspect(store_path(&dir, "layer")).unwrap().clean);
    // No load starts once the server stopped.
    assert!(matches!(
        loader.load("manual"),
        Err(ServerError::Refused { .. })
    ));
}

/// A loop of `n` Rhai operations at least: stopped by a small `max_operations`.
const HEAVY_SCRIPT: &str = "let n = 0; while n < 20000 { n += 1; } n";

/// Replaces `server.toml` with `text`.
fn server_toml(dir: &ServerDir, text: &str) {
    std::fs::write(dir.config_path(), text).unwrap();
}

/// The host presets of the loaded database `name` (`statistics().limits.presets`).
fn presets_of(loader: &Loader, name: &str) -> Value {
    loader
        .context(name)
        .expect("served")
        .call(|session| session.statistics().map_err(String::from))
        .expect("the session answers")
        .expect("the statistics")["limits"]["presets"]
        .clone()
}

#[test]
fn query_limits_stop_a_heavy_query_of_a_limited_database_only() {
    let temp = TempDir::new("loader-limits");
    let dir = server(&temp);
    server_toml(
        &dir,
        "[limits.query]\nmax_operations = 1000\nmax_traversers = 2\ntimeout_ms = 60000",
    );
    // Takes the global limits.
    store_db(&dir, "limited", "", TraversalGraph::tinkerpop_modern());
    // Lifts every global limit (0 is no limit).
    store_db(
        &dir,
        "free",
        "[limits.query]\nmax_operations = 0\nmax_traversers = 0\ntimeout_ms = 0",
        TraversalGraph::tinkerpop_modern(),
    );
    // Lifts one key only: the global max_operations still holds.
    store_db(
        &dir,
        "partial",
        "[limits.query]\nmax_traversers = 0",
        TraversalGraph::tinkerpop_modern(),
    );
    let loader = loader_of(&dir);
    for name in ["limited", "free", "partial"] {
        assert_eq!(load(&loader, name), DbState::Loaded, "{name}");
    }
    let limited = loader.context("limited").unwrap();
    let err = run(&limited, HEAVY_SCRIPT).expect_err("stopped by max_operations");
    assert!(err.contains("operations"), "{err}");
    let err = run(&limited, "g.v().out().to_list()").expect_err("stopped by max_traversers");
    assert!(err.contains("max_traversers"), "{err}");
    let presets = presets_of(&loader, "limited");
    assert_eq!(
        presets["script_limits"]["max_operations"], 1000,
        "{presets}"
    );
    assert_eq!(
        presets["options"]["traversal.max_traversers"], 2,
        "{presets}"
    );
    assert_eq!(presets["options"]["evaluationTimeout"], 60000, "{presets}");
    assert_eq!(presets["script_timeout_ms"], 60000, "{presets}");

    let free = loader.context("free").unwrap();
    assert_eq!(
        run(&free, HEAVY_SCRIPT).expect("not limited")["execution"]["results"][0],
        20000
    );
    run(&free, "g.v().out().to_list()").expect("not limited");
    let presets = presets_of(&loader, "free");
    assert!(
        presets["script_limits"].as_object().unwrap().is_empty(),
        "{presets}"
    );
    assert!(
        presets["options"].get("evaluationTimeout").is_none(),
        "{presets}"
    );
    assert_eq!(presets["script_timeout_ms"], Value::Null, "{presets}");

    let partial = loader.context("partial").unwrap();
    run(&partial, "g.v().out().to_list()").expect("max_traversers lifted");
    let err = run(&partial, HEAVY_SCRIPT).expect_err("the global max_operations holds");
    assert!(err.contains("operations"), "{err}");
}

#[test]
fn configured_query_limits_are_ceilings_a_query_may_lower_but_not_raise() {
    let temp = TempDir::new("loader-ceilings");
    let dir = server(&temp);
    server_toml(
        &dir,
        "[limits.query]\ntimeout_ms = 60000\nmax_traversers = 100",
    );
    store_db(&dir, "limited", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "limited"), DbState::Loaded);
    let limited = loader.context("limited").unwrap();
    assert_eq!(presets_of(&loader, "limited")["ceilings"], true);
    for raise in [
        "g.with(\"evaluationTimeout\", 120000).v().count().next()",
        "g.with(\"traversal.max_traversers\", 1000).v().count().next()",
    ] {
        let err = run(&limited, raise).expect_err("a raise is refused");
        assert!(err.contains("may only lower this limit"), "{raise}: {err}");
    }
    for lower in [
        "g.with(\"evaluationTimeout\", 1000).v().count().next()",
        "g.with(\"traversal.max_traversers\", 50).v().count().next()",
    ] {
        let answer = run(&limited, lower).expect("a lower value is accepted");
        assert_eq!(answer["execution"]["results"][0], 6, "{lower}: {answer}");
    }
}

#[test]
fn no_query_limit_by_default() {
    let temp = TempDir::new("loader-no-limits");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let context = loader.context("acme").unwrap();
    run(&context, HEAVY_SCRIPT).expect("not limited");
    let presets = presets_of(&loader, "acme");
    assert!(
        presets["options"].as_object().unwrap().is_empty(),
        "{presets}"
    );
    assert!(
        presets["script_limits"].as_object().unwrap().is_empty(),
        "{presets}"
    );
    assert_eq!(presets["script_timeout_ms"], Value::Null, "{presets}");
}

#[test]
fn query_limits_apply_at_the_next_load_and_bad_ones_fail_it() {
    let temp = TempDir::new("loader-limits-reload");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    run(&loader.context("acme").unwrap(), HEAVY_SCRIPT).expect("not limited");

    // Edited by hand while loaded: nothing changes until the next load.
    let file = dir.databases().join("acme").join(DATABASE_FILE);
    std::fs::write(&file, "[limits.query]\nmax_operations = 1000\n").unwrap();
    run(&loader.context("acme").unwrap(), HEAVY_SCRIPT).expect("still not limited");
    // An admin change rewrites database.toml but keeps the limits edited by hand.
    loader.registry().set_auto_load("acme", true).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("auto_load = true") && text.contains("max_operations = 1000"),
        "{text}"
    );
    assert!(loader.unload("acme").unwrap());
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let err = run(&loader.context("acme").unwrap(), HEAVY_SCRIPT).expect_err("limited now");
    assert!(err.contains("operations"), "{err}");
    let entry = loader.registry().get("acme").unwrap();
    assert_eq!(
        entry.config.unwrap().limits.query.max_operations,
        Some(1000),
        "the registry's copy is refreshed"
    );

    // A bad database limit fails the load with its reason.
    assert!(loader.unload("acme").unwrap());
    std::fs::write(&file, "[limits.query]\nmax_operations = -1\n").unwrap();
    let state = load(&loader, "acme");
    assert_eq!(state.as_str(), "failed", "{state}");
    assert!(state.to_string().contains("max_operations"), "{state}");
    // So does a bad global one.
    std::fs::write(&file, "").unwrap();
    server_toml(&dir, "[limits.query]\ntimeout_ms = \"soon\"\n");
    let state = load(&loader, "acme");
    assert_eq!(state.as_str(), "failed", "{state}");
    assert!(state.to_string().contains("server.toml"), "{state}");
    // Fixed: loads again.
    server_toml(&dir, "[limits.query]\ntimeout_ms = 60000\n");
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(presets_of(&loader, "acme")["script_timeout_ms"], 60000);
    assert!(loader.unload("acme").unwrap());
}

/// S1 (graphersal-serve's `Context::set_presets`): `apply_limits` gives a loaded database the
/// limits the files say now, without a reload; a file that does not parse keeps the limits in
/// effect; every loaded database follows a change of `server.toml`.
#[test]
fn query_limits_are_applied_to_a_loaded_database_without_a_reload() {
    let temp = TempDir::new("loader-limits-live");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "other", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(load(&loader, "other"), DbState::Loaded);
    let context = loader.context("acme").unwrap();
    run(&context, HEAVY_SCRIPT).expect("not limited");

    let file = dir.databases().join("acme").join(DATABASE_FILE);
    std::fs::write(&file, "[limits.query]\nmax_operations = 1000\n").unwrap();
    loader.apply_limits("acme").unwrap();
    let err = run(&context, HEAVY_SCRIPT).expect_err("limited at once, same context");
    assert!(err.contains("operations"), "{err}");
    assert_eq!(
        loader.limits_in_effect("acme").unwrap().max_operations,
        Some(1000)
    );
    run(&loader.context("other").unwrap(), HEAVY_SCRIPT).expect("the other is not limited");

    // A broken file: refused, the limits in effect stay.
    std::fs::write(&file, "[limits.query]\nmax_operations = -1\n").unwrap();
    assert!(loader.apply_limits("acme").is_err());
    assert_eq!(
        loader.limits_in_effect("acme").unwrap().max_operations,
        Some(1000)
    );
    run(&context, HEAVY_SCRIPT).expect_err("still limited");

    // The server's default reaches every loaded database; a database's own key wins.
    std::fs::write(&file, "[limits.query]\ntimeout_ms = 50000\n").unwrap();
    server_toml(
        &dir,
        "[limits.query]\nmax_operations = 1000\ntimeout_ms = 60000\n",
    );
    loader.apply_limits_everywhere().unwrap();
    for name in ["acme", "other"] {
        let err = run(&loader.context(name).unwrap(), HEAVY_SCRIPT).expect_err(name);
        assert!(err.contains("operations"), "{name}: {err}");
    }
    assert_eq!(presets_of(&loader, "acme")["script_timeout_ms"], 50000);
    assert_eq!(presets_of(&loader, "other")["script_timeout_ms"], 60000);
    // Not loaded: nothing to apply, no error.
    assert!(loader.unload("other").unwrap());
    loader.apply_limits("other").unwrap();
    assert!(loader.unload("acme").unwrap());
}

#[test]
fn a_bad_database_limit_fails_the_database_at_the_scan() {
    let temp = TempDir::new("loader-limits-scan");
    let dir = server(&temp);
    store_db(
        &dir,
        "acme",
        "[limits.query]\nmax_traversers = \"many\"",
        TraversalGraph::tinkerpop_modern(),
    );
    let loader = loader_of(&dir);
    let state = state(&loader, "acme");
    assert_eq!(state.as_str(), "failed", "{state}");
    assert!(state.to_string().contains("max_traversers"), "{state}");
}

#[test]
fn the_no_default_model_note_names_the_servers_command() {
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    let text = super::note_text(
        "kb",
        "the store databases/kb/store holds embedding models but none is the default",
        &[pair(
            "effect",
            "embed() without a model name uses hash-ngram/1",
        )],
        &[pair(
            "or make one the default, so embed() without a model name uses it",
            "graphersal store models default databases/kb/store acme/tiny",
        )],
    );
    assert!(!text.contains("graphersal store"), "{text}");
    assert!(
        text.ends_with(
            "; or make one the default (it may stay loaded): graphersal-server models default kb \
             acme/tiny --dir <server directory> (or Default model... on the Databases tab)"
        ),
        "{text}"
    );
    assert!(text.contains("; effect: embed() without"), "{text}");
    // Other commands stay as they are.
    let other = super::note_text("kb", "h", &[], &[pair("why", "graphersal store verify x")]);
    assert_eq!(other, "database 'kb': h; why: graphersal store verify x");
}

/// The last commit of the open plain Store of the loaded database `name` and its journal's
/// durable end (the last commit synced, or with `os` handed to the operating system).
fn commit_and_durable_end(loader: &Loader, name: &str) -> (u64, u64) {
    let Some((_context, OpenStoreRef::Plain(store))) = loader.open_store_of(name) else {
        panic!("{name} is not a loaded plain database");
    };
    let last = store.graph().read().last_commit_seq();
    (last, store.durable_end().commit_seq)
}

/// S3: the loader opens a Store with its database's journal durability (read from
/// `database.toml` at the load) and keeps it in effect until the next load; a base opens no
/// Store and has none.
#[test]
fn the_journal_durability_is_passed_to_the_store_and_kept_until_the_next_load() {
    let temp = TempDir::new("loader-durability");
    let dir = server(&temp);
    store_db(
        &dir,
        "acme",
        "durability = \"interval-3600000\"",
        TraversalGraph::tinkerpop_modern(),
    );
    base_db(&dir, "base");
    layer_db(&dir, "l1", "base");
    std::fs::write(
        dir.databases().join("l1").join(DATABASE_FILE),
        "kind = \"layer\"\nbase = \"base\"\ndurability = \"os\"\n",
    )
    .unwrap();
    let loader = loader_of(&dir);
    assert_eq!(loader.durability_in_effect("acme"), None, "not loaded");
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(
        loader.durability_in_effect("ACME"),
        Some(Durability::Interval(3_600_000))
    );
    // An interval of an hour: the open synced, the commits after it are not synced yet (the
    // engine's durable end stays behind the last commit).
    let (_, opened_at) = commit_and_durable_end(&loader, "acme");
    run(&loader.context("acme").unwrap(), WRITE).expect("a write");
    run(&loader.context("acme").unwrap(), WRITE).expect("another write");
    let (last, durable) = commit_and_durable_end(&loader, "acme");
    assert!(last > opened_at, "{last} > {opened_at}");
    assert_eq!(durable, opened_at, "nothing synced within the interval");

    // A change while loaded is written, the loaded Store keeps its mode until the next load.
    loader
        .change_settings(
            "acme",
            &crate::settings::SettingsChange {
                durability: Some(Durability::EveryCommit),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let text = std::fs::read_to_string(dir.databases().join("acme").join(DATABASE_FILE)).unwrap();
    assert!(
        !text.contains("durability"),
        "the default is not written: {text}"
    );
    assert_eq!(
        loader.durability_in_effect("acme"),
        Some(Durability::Interval(3_600_000))
    );
    // The clean unload syncs everything: both writes are in the closed Store.
    assert!(loader.unload("acme").unwrap());
    let (count, clean) = closed_store(&dir, "acme");
    assert_eq!((count, clean), (8, true));
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(
        loader.durability_in_effect("acme"),
        Some(Durability::EveryCommit)
    );
    run(&loader.context("acme").unwrap(), WRITE).expect("a write");
    let (last, durable) = commit_and_durable_end(&loader, "acme");
    assert_eq!(durable, last, "every commit synced");
    assert!(loader.unload("acme").unwrap());

    // A layer opens its own Store with its own mode; its base opens none.
    assert_eq!(load(&loader, "l1"), DbState::Loaded);
    assert_eq!(loader.durability_in_effect("l1"), Some(Durability::Os));
    run(&loader.context("l1").unwrap(), WRITE).expect("a layer write");
    assert_eq!(load(&loader, "base"), DbState::Loaded);
    assert_eq!(loader.durability_in_effect("base"), None);
    assert!(loader.unload("l1").unwrap());
    assert!(loader.unload("base").unwrap());
}

// ---- The server's stop (fast stop): runs cancelled, Stores closed in parallel, graphs left to
// the process's exit.

/// A weak handle on the open plain Store of the loaded database `name` (nothing kept strong).
fn weak_store(loader: &Loader, name: &str) -> std::sync::Weak<Store> {
    let (context, store) = loader.open_store_of(name).expect("loaded");
    drop(context);
    match store {
        OpenStoreRef::Plain(store) => Arc::downgrade(&store),
        OpenStoreRef::Layer(_) => panic!("{name} is a layer"),
    }
}

/// Waits (at most `WAIT`) until nothing holds `weak`'s value: the session thread ends shortly
/// after its context is dropped.
fn freed<T>(weak: &std::sync::Weak<T>) -> bool {
    let deadline = Instant::now() + WAIT;
    while weak.strong_count() > 0 {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn the_stop_closes_every_database_cleanly_and_leaves_their_graphs_to_the_exit() {
    let temp = TempDir::new("loader-stop-keep");
    let dir = server(&temp);
    store_db(&dir, "one", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "two", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    loader.set_open_record(Arc::new(crate::recovery::OpenRecord::new(dir.clone(), 1)));
    loader.set_keep_graphs_at_stop(true);
    assert_eq!(load(&loader, "one"), DbState::Loaded);
    assert_eq!(load(&loader, "two"), DbState::Loaded);
    run(&loader.context("one").unwrap(), WRITE).expect("a write");
    run(&loader.context("two").unwrap(), WRITE).expect("a write");
    let open = crate::recovery::OpenFile::read(&dir)
        .unwrap()
        .expect("server.open");
    assert_eq!(open.databases, ["one", "two"]);
    let weak = [weak_store(&loader, "one"), weak_store(&loader, "two")];

    let begun = Instant::now();
    loader.shutdown().expect("a clean stop");
    let took = begun.elapsed();
    assert!(loader.loaded().is_empty());
    assert_eq!(state(&loader, "one"), DbState::Unloaded);
    assert_eq!(state(&loader, "two"), DbState::Unloaded);
    // Both Stores closed cleanly (the lock released: they open again), no database left open.
    assert_eq!(closed_store(&dir, "one"), (7, true));
    assert_eq!(closed_store(&dir, "two"), (7, true));
    let open = crate::recovery::OpenFile::read(&dir)
        .unwrap()
        .expect("server.open");
    assert!(open.databases.is_empty(), "{:?}", open.databases);
    // Not freed: the process exits after the stop.
    for weak in &weak {
        assert!(weak.upgrade().is_some(), "the graph was freed at the stop");
    }
    if !skip_on_ci("timing") {
        assert!(
            took < Duration::from_secs(10),
            "the stop took {} ms",
            took.as_millis()
        );
    }
}

#[test]
fn a_live_unload_frees_the_graph_also_where_the_stop_keeps_it() {
    let temp = TempDir::new("loader-unload-frees");
    let dir = server(&temp);
    store_db(&dir, "live", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "kept", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    loader.set_keep_graphs_at_stop(true);
    assert_eq!(load(&loader, "live"), DbState::Loaded);
    assert_eq!(load(&loader, "kept"), DbState::Loaded);
    let live = weak_store(&loader, "live");
    let kept = weak_store(&loader, "kept");
    assert!(loader.unload("live").unwrap());
    assert!(freed(&live), "a live unload frees its database");
    assert_eq!(closed_store(&dir, "live"), (6, true));
    loader.shutdown().expect("a clean stop");
    assert!(kept.upgrade().is_some(), "left to the process's exit");
    assert_eq!(closed_store(&dir, "kept"), (6, true));
}

#[test]
fn without_an_exit_after_the_stop_the_stop_frees_the_graphs() {
    let temp = TempDir::new("loader-stop-frees");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let weak = weak_store(&loader, "acme");
    loader.shutdown().expect("a clean stop");
    assert!(freed(&weak), "a library caller gets the memory back");
    assert_eq!(closed_store(&dir, "acme"), (6, true));
}

/// A query that runs until it is cancelled.
const ENDLESS: &str = "let n = 0; while true { n += 1; } n";

#[test]
fn the_stop_cancels_a_running_query_instead_of_waiting_for_it() {
    let temp = TempDir::new("loader-stop-cancel");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "idle", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    loader.set_keep_graphs_at_stop(true);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert_eq!(load(&loader, "idle"), DbState::Loaded);
    let context = loader.context("acme").unwrap();
    let (started, running) = channel();
    // A request as the HTTP layer runs one: registered in the context's runs, with its token.
    let request = std::thread::spawn(move || {
        let token = graphersal::exec::CancelToken::new();
        let runs = context.runs().clone();
        let _registered = runs
            .register("test", None, token.clone())
            .expect("registered");
        let _ = started.send(());
        context
            .call(move |session| {
                session.execute_with_cancel(
                    ENDLESS,
                    &RunOptions::default(),
                    Arc::new(graphersal::auth::AllowAll),
                    &token,
                )
            })
            .expect("the session answers")
    });
    running.recv().expect("the request runs");
    std::thread::sleep(Duration::from_millis(100));
    let begun = Instant::now();
    loader.shutdown().expect("a clean stop");
    let took = begun.elapsed();
    let answer: Value = serde_json::from_str(&request.join().unwrap()).unwrap();
    assert_eq!(answer["ok"], Value::Bool(false), "{answer}");
    assert!(
        answer.to_string().to_lowercase().contains("cancel"),
        "{answer}"
    );
    assert_eq!(closed_store(&dir, "acme"), (6, true));
    assert_eq!(closed_store(&dir, "idle"), (6, true));
    if !skip_on_ci("timing") {
        assert!(
            took < Duration::from_secs(10),
            "the stop waited {} ms (UNLOAD_WAIT is {} s)",
            took.as_millis(),
            UNLOAD_WAIT.as_secs()
        );
    }
}

#[test]
fn at_the_stop_layers_close_before_their_base_and_every_store_cleanly() {
    let temp = TempDir::new("loader-stop-layers");
    let dir = server(&temp);
    base_db(&dir, "base");
    layer_db(&dir, "l1", "base");
    layer_db(&dir, "l2", "base");
    store_db(&dir, "plain", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    loader.set_keep_graphs_at_stop(true);
    for name in ["l1", "base", "l2", "plain"] {
        assert_eq!(load(&loader, name), DbState::Loaded, "{name}");
    }
    run(&loader.context("l1").unwrap(), WRITE).expect("a layer write");
    run(&loader.context("l2").unwrap(), WRITE).expect("a layer write");
    loader.shutdown().expect("a clean stop");
    let order = loader.closed.lock().unwrap().clone();
    assert_eq!(order.len(), 4, "{order:?}");
    let at = |name: &str| order.iter().position(|n| n == name).expect(name);
    assert!(at("base") > at("l1") && at("base") > at("l2"), "{order:?}");
    assert!(at("base") > at("plain"), "{order:?}");
    assert!(loader.pooled_bases().is_empty());
    for layer in ["l1", "l2"] {
        let inspected = Store::inspect(store_path(&dir, layer)).expect("inspect");
        assert!(inspected.clean, "{layer} closed cleanly");
    }
    assert!(Store::inspect(store_path(&dir, "base")).unwrap().clean);
    assert_eq!(closed_store(&dir, "plain"), (6, true));
    // The layers kept their commits.
    let opened = layer_base_of_store(store_path(&dir, "base")).expect("the base");
    let layer = Store::<LayeredGraph>::open_layer(
        store_path(&dir, "l1"),
        &opened.base,
        StoreOptions::new(),
    )
    .expect("the layer opens");
    assert_eq!(layer.graph().read().vertex_count().unwrap(), 7);
    layer.close().expect("the layer closes");
}

// ---- Readers in parallel (`server.toml [limits] readers`, graphersal-serve's
// `ContextBuilder::readers`).

/// `POST /api/v1/gql` with `body` on the context of a loaded database (the path as the router
/// forwards it, the mount stripped): the answer's JSON.
fn gql_on(context: &Arc<Context>, body: &Value) -> Value {
    let body = body.to_string();
    let request = graphersal_serve::Request::new(
        graphersal_serve::Method::Post,
        "/api/v1/gql",
        std::io::Cursor::new(body.as_bytes()),
    )
    .with_header("Host", "127.0.0.1:8484")
    .with_header("Content-Type", "application/json")
    .with_body_length(Some(body.len()));
    let answer = graphersal_serve::handle(context, request);
    assert_eq!(answer.status(), 200);
    serde_json::from_slice(answer.body()).expect("a JSON answer")
}

fn people(context: &Arc<Context>) -> i64 {
    let answer = gql_on(
        context,
        &serde_json::json!({"query": "MATCH (p:person) RETURN count(p) AS n"}),
    );
    assert!(
        answer.get("ok").is_none(),
        "no ok member in a success: {answer}"
    );
    answer["results"][0]["n"].as_i64().expect("a count")
}

#[test]
fn a_database_gets_the_loaders_reader_count() {
    let temp = TempDir::new("loader-readers");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "solo", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    // The unit tests' default: none, every call on the session thread.
    assert_eq!(loader.readers(), 0);
    assert_eq!(load(&loader, "solo"), DbState::Loaded);
    let solo = loader.context("solo").expect("served");
    assert_eq!(solo.readers(), 0);
    assert_eq!(people(&solo), 4);
    assert_eq!(solo.readers_started().unwrap(), 0);

    loader.set_readers(3);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let context = loader.context("acme").expect("served");
    assert_eq!(context.readers(), 3);
    assert_eq!(context.readers_started().unwrap(), 0, "started lazily");
    assert_eq!(people(&context), 4);
    assert_eq!(context.readers_started().unwrap(), 1);
    // A write on the session thread, then a read on a reader sees it (committed and journaled
    // before the write answered).
    let wrote = gql_on(
        &context,
        &serde_json::json!({"query": "INSERT (:person {name: 'ann'})"}),
    );
    assert_eq!(wrote["mutated"], true, "{wrote}");
    assert_eq!(people(&context), 5);
    drop((context, solo));
    loader.shutdown().expect("the shutdown");
    assert_eq!(closed_store(&dir, "acme"), (7, true));
}

#[test]
fn an_unload_under_reading_load_closes_the_store_cleanly() {
    let temp = TempDir::new("loader-readers-unload");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    loader.set_readers(4);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    let weak = weak_store(&loader, "acme");
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let context = loader.context("acme").expect("served");
            std::thread::spawn(move || {
                for _ in 0..50 {
                    assert_eq!(people(&context), 4);
                }
            })
        })
        .collect();
    // The unload waits for the requests holding the context, then closes the Store.
    assert!(loader.unload("acme").unwrap());
    for reader in readers {
        reader.join().expect("every read answered");
    }
    assert!(freed(&weak), "the readers released the Store");
    assert_eq!(closed_store(&dir, "acme"), (6, true));
}

/// The graph resolver (graphersal-serve 0.12's coded `HttpError`): a request that reaches it for
/// a database unloaded in between gets the same problem document as the router's own answer
/// (`7503`, `details.state`), and one naming no database the `0007` 404; both with the server's
/// `type` URIs.
#[test]
fn the_resolver_answers_the_routers_problem_documents() {
    use graphersal_serve::{GraphResolver, Method, Request};
    let temp = TempDir::new("loader-resolver");
    let dir = server(&temp);
    store_db(&dir, "acme", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    let resolver = crate::mounts::Databases {
        loader: loader.clone(),
    };
    let named = Request::new(Method::Get, "/api/info", std::io::empty())
        .with_header(crate::mounts::GRAPH_HEADER, "acme");
    let refused = resolver.resolve(&named).err().expect("not loaded");
    let problem = refused.problem();
    assert_eq!(problem.status(), 409);
    assert_eq!(problem.code().code(), 7503);
    assert_eq!(
        problem.code().type_uri(),
        format!("{}#7503", crate::problem::ERRORS_PAGE)
    );
    assert_eq!(problem.details().unwrap()["state"], "unloaded");
    assert_eq!(problem.details().unwrap()["name"], "acme");
    assert!(problem.help().unwrap().contains("/load"), "{problem:?}");
    let unnamed = Request::new(Method::Get, "/api/info", std::io::empty());
    let refused = resolver.resolve(&unnamed).err().expect("no database named");
    assert_eq!(refused.problem().code().code(), 7);
    assert_eq!(refused.status(), 404);
    assert_eq!(load(&loader, "acme"), DbState::Loaded);
    assert!(resolver.resolve(&named).is_ok());
    assert!(loader.unload("acme").unwrap());
}

/// Diagnostic for the memory of a live unload: the Rust heap the loaded database holds comes back
/// when it is unloaded, load after load. Run it alone (other tests allocate at the same time):
/// `cargo test -p graphersal-server --lib -- --ignored --exact loader::loader_tests::a_live_unload_returns_the_graphs_memory --nocapture`.
#[test]
#[ignore = "reads the process-wide heap: run it alone"]
fn a_live_unload_returns_the_graphs_memory() {
    use graphersal::alloc_tracking::global_live_bytes;
    let temp = TempDir::new("loader-unload-memory");
    let dir = server(&temp);
    store_db(&dir, "big", "", GraphSource::large_110k().into_inner());
    let loader = loader_of(&dir);
    let baseline = global_live_bytes();
    let mut figures = Vec::new();
    for round in 0..3 {
        assert_eq!(load(&loader, "big"), DbState::Loaded);
        let context = loader.context("big").expect("served");
        assert!(vertices(&context) > 1000);
        let _ = run(&context, "g.v().has_label(\"person\").count().next()");
        drop(context);
        let loaded = global_live_bytes();
        assert!(loader.unload("big").unwrap());
        // The session thread ends shortly after its context is dropped.
        std::thread::sleep(Duration::from_millis(500));
        let unloaded = global_live_bytes();
        eprintln!(
            "round {round}: baseline {baseline} loaded {loaded} unloaded {unloaded} \
             (kept {} bytes of {})",
            unloaded.saturating_sub(baseline),
            loaded.saturating_sub(baseline)
        );
        figures.push((
            loaded.saturating_sub(baseline),
            unloaded.saturating_sub(baseline),
        ));
    }
    for (loaded, kept) in figures {
        assert!(loaded > (8 << 20), "the database held something: {loaded}");
        assert!(
            kept < loaded / 10,
            "an unload keeps {kept} of the {loaded} bytes the database held"
        );
    }
}

#[test]
fn the_memory_of_one_database_reads_only_that_database_and_no_models() {
    let temp = TempDir::new("loader-memory-scope");
    let dir = server(&temp);
    base_db(&dir, "base");
    layer_db(&dir, "layer", "base");
    store_db(&dir, "plain", "", TraversalGraph::tinkerpop_modern());
    store_db(&dir, "other", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    for name in ["layer", "plain", "other"] {
        assert_eq!(load(&loader, name), DbState::Loaded);
    }

    let one = loader.database_memory(Some("Plain"));
    assert_eq!(
        one.databases.keys().collect::<Vec<_>>(),
        ["plain"],
        "{one:?}"
    );
    assert!(
        one.databases["plain"].bytes.is_some_and(|b| b > 0),
        "{one:?}"
    );
    assert!(one.models.is_empty());

    // A layer: its own figure and its base's, no other database.
    let layer = loader.database_memory(Some("layer"));
    assert_eq!(
        layer.databases.keys().collect::<Vec<_>>(),
        ["layer"],
        "{layer:?}"
    );
    assert!(
        layer.databases["layer"].shared_bytes.is_some_and(|b| b > 0),
        "{layer:?}"
    );

    // Every database (the listing), still without the models' walk.
    let all = loader.database_memory(None);
    assert!(all.databases.contains_key("plain") && all.databases.contains_key("other"));
    assert_eq!(all.databases["plain"], one.databases["plain"]);
    assert!(loader.database_memory(Some("nope")).databases.is_empty());
    loader.shutdown().unwrap();
}

#[test]
fn a_memory_figure_is_reused_for_the_ttl_and_forgotten_with_its_graph() {
    let temp = TempDir::new("loader-memory-ttl");
    let dir = server(&temp);
    store_db(&dir, "kb", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    let calls = std::cell::Cell::new(0u32);
    let measure = |bytes: Option<u64>| {
        calls.set(calls.get() + 1);
        bytes
    };
    assert_eq!(loader.figure("kb".into(), || measure(Some(10))), Some(10));
    // Within the TTL the graph is not asked again.
    assert_eq!(loader.figure("kb".into(), || measure(Some(99))), Some(10));
    assert_eq!(calls.get(), 1);
    // Another key is measured on its own.
    assert_eq!(loader.figure("other".into(), || measure(None)), None);
    assert_eq!(calls.get(), 2);
    // An old figure is measured again; a graph that answers nothing keeps the last figure.
    loader
        .memory_seen
        .lock()
        .unwrap()
        .insert("kb".into(), (Instant::now() - MEMORY_TTL * 2, 10));
    assert_eq!(loader.figure("kb".into(), || measure(None)), Some(10));
    assert_eq!(calls.get(), 3);
    assert_eq!(loader.figure("kb".into(), || measure(Some(20))), Some(20));
    assert_eq!(loader.figure("kb".into(), || measure(Some(30))), Some(20));
    // The close of the graph forgets its figure: a later graph of that name is measured.
    loader.forget_memory("kb");
    assert_eq!(loader.figure("kb".into(), || measure(Some(30))), Some(30));
    loader.shutdown().unwrap();
}

#[test]
fn an_unloaded_database_is_measured_anew_after_a_reload() {
    let temp = TempDir::new("loader-memory-reload");
    let dir = server(&temp);
    store_db(&dir, "kb", "", TraversalGraph::tinkerpop_modern());
    let loader = loader_of(&dir);
    assert_eq!(load(&loader, "kb"), DbState::Loaded);
    assert!(
        loader.database_memory(Some("kb")).databases["kb"]
            .bytes
            .is_some()
    );
    assert!(loader.memory_seen.lock().unwrap().contains_key("kb"));
    assert!(loader.unload("kb").unwrap());
    assert!(!loader.memory_seen.lock().unwrap().contains_key("kb"));
    assert!(loader.database_memory(Some("kb")).databases.is_empty());
    loader.shutdown().unwrap();
}
