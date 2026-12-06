//! The checks of `client.json` ([`crate::client_spec`]): generated and current, no break against
//! the last release's snapshot (FAILS), equal to the runtime descriptions for the core
//! operations, the agreed set of operations, the engine-minor rule.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;
use crate::openapi::{DatabaseFile, database_spec_of, engine_spec_of, server_spec};
use crate::openapi_compat::{CLIENT_FILE, client_breaks, crate_dir, error_code_breaks, read};

const UPDATE_ENV: &str = "GRAPHERSAL_SERVER_UPDATE_CLIENT_SPEC";

fn client_path() -> std::path::PathBuf {
    crate_dir().join("openapi").join(CLIENT_FILE)
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The checked-in file, parsed.
fn current() -> Value {
    read(&client_path())
}

/// The operations of `spec` as `(METHOD, path)`.
fn operations(spec: &Value) -> BTreeSet<(String, String)> {
    crate::openapi::tests::operations(spec)
        .into_iter()
        .map(|(method, path, _)| (method.to_ascii_uppercase(), path))
        .collect()
}

#[test]
fn client_json_is_generated_and_current() {
    let generated = generated_client_text().expect("client.json is generated");
    if on(UPDATE_ENV) {
        std::fs::write(client_path(), &generated).expect("client.json is written");
        return;
    }
    let on_disk = std::fs::read_to_string(client_path()).expect("openapi/client.json exists");
    assert!(
        on_disk == generated,
        "openapi/client.json is stale: regenerate it with `{UPDATE_ENV}=1 cargo test \
         client_json_is_generated_and_current` and review the diff like code"
    );
    // The placeholder version is the first `"version": "0.0.0"` and the one of `info`.
    let spec: Value = serde_json::from_str(&on_disk).unwrap();
    assert_eq!(spec["info"]["version"], "0.0.0");
    let stamped: Value = serde_json::from_str(&stamp_check(&on_disk)).unwrap();
    assert_eq!(stamped["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(stamped["paths"], spec["paths"]);
    assert_eq!(stamped["components"], spec["components"]);
    crate::openapi::tests::check_structure(&spec, "client.json");
}

fn stamp_check(text: &str) -> String {
    crate::openapi::stamp_version(text, env!("CARGO_PKG_VERSION"))
}

/// The allowed breaks `openapi/client-allowed-breaks.json` lists: `[{"break": <exact text of the
/// report line>, "reason": <why>}]`, emptied at each release (`book/src/compatibility.md`).
fn allowed_breaks() -> Vec<String> {
    let list = read(
        &crate_dir()
            .join("openapi")
            .join("client-allowed-breaks.json"),
    );
    list.as_array()
        .expect("client-allowed-breaks.json is a list")
        .iter()
        .map(|entry| {
            assert!(
                entry["reason"]
                    .as_str()
                    .is_some_and(|r| !r.trim().is_empty()),
                "every allowed break names its reason: {entry}"
            );
            entry["break"]
                .as_str()
                .expect("every allowed break has a `break` text")
                .to_string()
        })
        .collect()
}

#[test]
fn client_json_has_no_break_against_the_last_release() {
    // The snapshot of the first release carrying client.json (0.5.0) is its baseline: until a
    // release shipped the file, the snapshot is the first generated one and is refreshed
    // (`GRAPHERSAL_SERVER_UPDATE_OPENAPI_SNAPSHOT=1`) at the release itself.
    let old = read(&crate_dir().join("openapi-released").join(CLIENT_FILE));
    let new = current();
    let allowed = allowed_breaks();
    let breaks = client_breaks(&old, &new);
    let unlisted: Vec<&String> = breaks.iter().filter(|b| !allowed.contains(b)).collect();
    assert!(
        unlisted.is_empty(),
        "client.json breaks the last release (list a deliberate break with its reason in \
         openapi/client-allowed-breaks.json, and in the release notes):\n{unlisted:#?}"
    );
    let stale: Vec<&String> = allowed.iter().filter(|a| !breaks.contains(a)).collect();
    assert!(
        stale.is_empty(),
        "client-allowed-breaks.json lists breaks that do not occur (empty it): {stale:#?}"
    );
}

#[test]
fn the_error_code_comparison_finds_each_kind_of_break() {
    let table = |entries: Value| json!({"info": {"x-graphersal-error-codes": entries}});
    let old = table(json!([
        {"code": 1, "name": "a", "title": "A", "status": 400, "retryable": false},
        {"code": 2, "name": "b", "title": "B", "status": 404, "retryable": false},
        {"code": 3, "name": "c", "title": "C", "status": 503, "retryable": true},
    ]));
    let new = table(json!([
        {"code": 1, "name": "a", "title": "A", "status": 400, "retryable": false},
        {"code": 3, "name": "c", "title": "C2", "status": 409, "retryable": false},
        {"code": 4, "name": "d", "title": "D", "status": 500, "retryable": false},
    ]));
    assert_eq!(
        error_code_breaks(&old, &new),
        vec![
            "error code 2: removed",
            "error code 3: status changed from 503 to 409",
            "error code 3: retryable changed from true to false",
            "error code 3: title changed from \"C\" to \"C2\"",
        ]
    );
    assert!(error_code_breaks(&new, &new).is_empty());
    // A new code is additive.
    assert!(error_code_breaks(&table(json!([])), &new).is_empty());
}

/// An operation without its `Db` path parameter reference.
fn without_db(operation: &Value) -> Value {
    let mut operation = operation.clone();
    let list = operation["parameters"].as_array_mut().expect("parameters");
    let db = json!({"$ref": "#/components/parameters/Db"});
    assert_eq!(list.first(), Some(&db), "the Db parameter comes first");
    list.remove(0);
    if list.is_empty() {
        operation.as_object_mut().unwrap().remove("parameters");
    }
    operation
}

#[test]
fn runtime_database_documents_equal_client_json_for_core_operations() {
    let client = current();
    for anonymous in [false, true] {
        let runtimes: Vec<Value> = [DatabaseFile::Data, DatabaseFile::Admin]
            .into_iter()
            .map(|file| {
                database_spec_of(
                    file,
                    &engine_spec_of(file).unwrap(),
                    "http://127.0.0.1:8484",
                    "sample",
                    anonymous,
                )
            })
            .collect();
        for (method, path) in CORE_DATABASE_OPERATIONS {
            let here = &client["paths"][format!("{DATABASE_PREFIX}{path}")][method];
            assert!(!here.is_null(), "{method} {path} is in client.json");
            let there: Vec<&Value> = runtimes
                .iter()
                .map(|runtime| &runtime["paths"][path][method])
                .filter(|operation| !operation.is_null())
                .collect();
            assert_eq!(there.len(), 1, "{method} {path} is in one runtime file");
            assert_eq!(&without_db(here), there[0], "{method} {path}");
        }
    }
    // The server's core operations equal the server's description.
    let server = server_spec("http://127.0.0.1:8484").unwrap();
    for (method, path) in CORE_SERVER_OPERATIONS {
        assert_eq!(
            client["paths"][path][method], server["paths"][path][method],
            "{method} {path}"
        );
    }
    // Every component the core operations reach is the one the runtime files carry.
    let data = database_spec_of(
        DatabaseFile::Data,
        &engine_spec_of(DatabaseFile::Data).unwrap(),
        "http://127.0.0.1:8484",
        "sample",
        true,
    );
    for (name, schema) in client["components"]["schemas"].as_object().unwrap() {
        if let Some(runtime) = data["components"]["schemas"].get(name) {
            assert_eq!(schema, runtime, "schema {name}");
        }
    }
}

#[test]
fn client_core_operations_are_the_agreed_set() {
    // The agreed set (api-inventory F): 4 of the server, 15 of each database.
    let expected: BTreeSet<(String, String)> = [
        ("GET", "/healthz"),
        ("GET", "/readyz"),
        ("GET", "/api/v1/info"),
        ("GET", "/api/v1/databases"),
        ("GET", "/db/{db}/api/v1/info"),
        ("GET", "/db/{db}/api/v1/graph"),
        ("POST", "/db/{db}/api/v1/gql"),
        ("POST", "/db/{db}/api/v1/gremlin"),
        ("POST", "/db/{db}/api/v1/query"),
        ("POST", "/db/{db}/api/v1/cancel"),
        ("GET", "/db/{db}/api/v1/queries"),
        ("GET", "/db/{db}/api/v1/queries/get"),
        ("POST", "/db/{db}/api/v1/queries/define"),
        ("POST", "/db/{db}/api/v1/queries/drop"),
        ("GET", "/db/{db}/api/v1/schema/stored"),
        ("GET", "/db/{db}/api/v1/schema/infer"),
        ("POST", "/db/{db}/api/v1/schema/set"),
        ("POST", "/db/{db}/api/v1/schema/patch"),
        ("POST", "/db/{db}/api/v1/schema/validate"),
    ]
    .into_iter()
    .map(|(m, p)| (m.to_string(), p.to_string()))
    .collect();
    assert_eq!(operations(&current()), expected);
    assert_eq!(
        CORE_DATABASE_OPERATIONS.len() + CORE_SERVER_OPERATIONS.len(),
        19
    );
    // Every operation names its access class and a typed answer.
    for (method, path, operation) in crate::openapi::tests::operations(&current()) {
        assert!(
            operation["x-graphersal-access"].is_string(),
            "{method} {path} has no x-graphersal-access"
        );
        assert!(
            operation["operationId"].is_string(),
            "{method} {path} has no operationId"
        );
    }
}

#[test]
fn a_component_defined_twice_with_other_content_fails_the_generator() {
    let data = engine_spec_of(DatabaseFile::Data).unwrap();
    let admin = engine_spec_of(DatabaseFile::Admin).unwrap();
    let server = server_spec("http://127.0.0.1:8484").unwrap();
    assert!(client_spec(&data, &admin, &server).is_ok());
    // The server's `Problem` differs from the engine's: the generator refuses, never picks one.
    let mut other = server.clone();
    other["components"]["schemas"]["Problem"]["description"] = json!("changed");
    let mut engine = data.clone();
    engine["components"]["schemas"]["Problem"] = json!({"type": "object"});
    let err = client_spec(&engine, &admin, &other)
        .unwrap_err()
        .to_string();
    assert!(err.contains("defined twice"), "{err}");
    // A core operation the engine does not describe fails too.
    let mut missing = data.clone();
    missing["paths"]
        .as_object_mut()
        .unwrap()
        .remove("/api/v1/gql");
    let err = client_spec(&missing, &admin, &server)
        .unwrap_err()
        .to_string();
    assert!(err.contains("/api/v1/gql"), "{err}");
}

#[test]
fn the_engine_minor_moves_only_in_a_server_minor() {
    // Rule 8 (api-stabilization 11): a server patch release never bumps the engine's minor. The
    // snapshot names the server release it is of and the engine release it was built on.
    let snapshot = read(&crate_dir().join("openapi-released").join(CLIENT_FILE));
    let minor = |version: &str| -> (String, String) {
        let mut parts = version.split('.');
        (
            parts.next().unwrap_or_default().to_string(),
            parts.next().unwrap_or_default().to_string(),
        )
    };
    let released = snapshot["info"]["version"].as_str().unwrap();
    let engine_released = snapshot["info"]["x-graphersal-engine-version"]
        .as_str()
        .unwrap();
    assert_ne!(released, "0.0.0", "the snapshot names its release");
    if minor(released) == minor(env!("CARGO_PKG_VERSION")) {
        let engine_now = current()["info"]["x-graphersal-engine-version"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            minor(&engine_now),
            minor(engine_released),
            "this is a patch release of the server ({released} -> {}): the engine's minor must \
             stay {engine_released}; move it in a server minor release",
            env!("CARGO_PKG_VERSION")
        );
    }
}

#[test]
fn a_break_of_client_json_is_found_and_an_addition_is_not() {
    let old = current();
    assert!(client_breaks(&old, &old).is_empty());
    // A removed operation and a removed code break.
    let mut removed = old.clone();
    removed["paths"]
        .as_object_mut()
        .unwrap()
        .remove("/db/{db}/api/v1/gql");
    removed["info"]["x-graphersal-error-codes"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let breaks = client_breaks(&old, &removed);
    assert!(
        breaks
            .iter()
            .any(|b| b == "POST /db/{db}/api/v1/gql: operation removed"),
        "{breaks:?}"
    );
    assert!(
        breaks.iter().any(|b| b.contains("error code")),
        "{breaks:?}"
    );
    // A new operation and a new code do not.
    let mut added = old.clone();
    added["paths"]["/db/{db}/api/v1/extra"] = old["paths"]["/db/{db}/api/v1/graph"].clone();
    added["info"]["x-graphersal-error-codes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code": 9999, "name": "x", "title": "X", "status": 500, "retryable": false}));
    assert!(client_breaks(&old, &added).is_empty());
}
