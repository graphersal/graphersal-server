//! The API descriptions themselves: structure, the engine patch, the per-database patch and the
//! offline base URL. The served answers, the route coverage and the console's export are
//! tested over a router in `router_access_tests.rs`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;

/// The HTTP methods an OpenAPI path item may hold.
const OPERATION_METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Every `(method, path, operation)` of `spec`.
pub(crate) fn operations(spec: &Value) -> Vec<(String, String, Value)> {
    let mut out = Vec::new();
    for (path, item) in spec["paths"].as_object().into_iter().flatten() {
        for (method, operation) in item.as_object().into_iter().flatten() {
            if OPERATION_METHODS.contains(&method.as_str()) {
                out.push((method.clone(), path.clone(), operation.clone()));
            }
        }
    }
    out
}

/// Every `$ref` string below `value`.
fn refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if key == "$ref" {
                    if let Some(target) = item.as_str() {
                        out.push(target.to_string());
                    }
                } else {
                    refs(item, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| refs(item, out)),
        _ => {}
    }
}

/// The structural checks of an OpenAPI 3.1 document every description here must pass (no
/// validator crate: the rules clients and generators trip over): the required top-level
/// fields, a `servers` URL, the two security schemes, unique operation ids, responses on every
/// operation, path parameters declared exactly as the template names them, and every `$ref`
/// resolving inside the document.
pub(crate) fn check_structure(spec: &Value, what: &str) {
    assert_eq!(spec["openapi"], "3.1.0", "{what}");
    assert!(spec["info"]["title"].is_string(), "{what}: info.title");
    assert!(spec["info"]["version"].is_string(), "{what}: info.version");
    assert!(spec["paths"].is_object(), "{what}: paths");
    let servers = spec["servers"].as_array().expect("servers");
    assert!(!servers.is_empty(), "{what}: servers");
    for server in servers {
        let url = server["url"].as_str().expect("servers[].url");
        // A server variable (`client.json`: `{base}`) must be declared with a default.
        let variable = url.strip_prefix('{').and_then(|v| v.strip_suffix('}'));
        match variable {
            Some(name) => assert!(
                server["variables"][name]["default"].is_string(),
                "{what}: server variable {name} has no default"
            ),
            None => assert!(
                url.starts_with("http://") || url.starts_with("https://"),
                "{what}: {url}"
            ),
        }
        assert!(!url.ends_with('/'), "{what}: {url}");
    }
    let schemes = &spec["components"]["securitySchemes"];
    assert_eq!(schemes["bearerAuth"]["type"], "http", "{what}");
    assert_eq!(schemes["bearerAuth"]["scheme"], "bearer", "{what}");
    assert_eq!(schemes["sessionCookie"]["type"], "apiKey", "{what}");
    assert_eq!(schemes["sessionCookie"]["in"], "cookie", "{what}");
    assert_eq!(schemes["sessionCookie"]["name"], "gs_session", "{what}");
    let security = spec["security"].as_array().expect("security");
    assert!(security.contains(&json!({"bearerAuth": []})), "{what}");
    assert!(security.contains(&json!({"sessionCookie": []})), "{what}");
    let mut ids = BTreeSet::new();
    for (method, path, operation) in operations(spec) {
        let at = format!("{what}: {method} {path}");
        let id = operation["operationId"]
            .as_str()
            .unwrap_or_else(|| panic!("{at}: operationId"));
        assert!(
            ids.insert(id.to_string()),
            "{at}: duplicate operationId {id}"
        );
        let responses = operation["responses"].as_object().expect("responses");
        assert!(!responses.is_empty(), "{at}: no responses");
        for (code, response) in responses {
            assert!(
                code.len() == 3 && code.chars().all(|c| c.is_ascii_digit()),
                "{at}: response code {code}"
            );
            assert!(
                response.get("$ref").is_some() || response["description"].is_string(),
                "{at} {code}: a response needs a description"
            );
        }
        let templated: BTreeSet<String> = path
            .split('/')
            .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
            .map(str::to_string)
            .collect();
        let mut declared = BTreeSet::new();
        let item_params = spec["paths"][&path]["parameters"].as_array().cloned();
        let op_params = operation["parameters"].as_array().cloned();
        for param in item_params.into_iter().chain(op_params).flatten() {
            let param = match param["$ref"].as_str() {
                Some(target) => resolve(spec, target).clone(),
                None => param,
            };
            if param["in"] == "path" {
                assert_eq!(param["required"], true, "{at}: path parameter not required");
                declared.insert(param["name"].as_str().unwrap_or_default().to_string());
            }
        }
        assert_eq!(templated, declared, "{at}: path parameters");
    }
    let mut targets = Vec::new();
    refs(spec, &mut targets);
    for target in targets {
        assert!(
            !resolve(spec, &target).is_null(),
            "{what}: unresolved $ref {target}"
        );
    }
}

/// The value a local `$ref` (`#/a/b`) names, `Null` when none.
fn resolve<'a>(spec: &'a Value, target: &str) -> &'a Value {
    let Some(pointer) = target.strip_prefix('#') else {
        return &Value::Null;
    };
    spec.pointer(pointer).unwrap_or(&Value::Null)
}

#[test]
fn the_server_description_is_a_valid_openapi_document() {
    let spec = server_spec("http://127.0.0.1:8484/").unwrap();
    check_structure(&spec, "server");
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(spec["servers"][0]["url"], "http://127.0.0.1:8484");
    // MCP is named in the description, not described as REST.
    assert!(spec["paths"].get("/mcp").is_none());
    let text = spec["info"]["description"].as_str().unwrap();
    assert!(
        text.contains("/mcp") && text.contains("/db/<name>/mcp"),
        "{text}"
    );
    // Errors are problem documents; a stale revision is a 412 naming the current one.
    let problem = &spec["components"]["schemas"]["Problem"];
    for key in [
        "type",
        "title",
        "status",
        "detail",
        "code",
        "retryable",
        "help",
        "details",
    ] {
        assert!(problem["properties"][key].is_object(), "Problem.{key}");
    }
    for name in ["Error", "Conflict", "Unauthorized"] {
        assert!(
            spec["components"]["schemas"].get(name).is_none(),
            "the old error schema {name} is gone"
        );
    }
    let mismatch = &spec["components"]["responses"]["RevisionMismatch"];
    assert!(
        mismatch["description"]
            .as_str()
            .unwrap()
            .contains("details.revision")
    );
    assert!(mismatch["content"]["application/problem+json"].is_object());
    // Every error response is application/problem+json.
    for (name, response) in spec["components"]["responses"].as_object().unwrap() {
        assert!(
            response["content"]["application/problem+json"].is_object()
                && response["content"].get("application/json").is_none(),
            "responses.{name}: problem+json"
        );
    }
    // Revisions only through If-Match: no body takes `revision`; every change that checks a
    // revision says so: If-Match and a 412.
    for (method, path, operation) in operations(&spec) {
        let body_has_revision =
            operation["requestBody"]["content"]["application/json"]["schema"]["properties"]
                .get("revision")
                .is_some();
        assert!(!body_has_revision, "{method} {path}: a body field revision");
        if operation["responses"].get("412").is_some() {
            let params = operation["parameters"].to_string();
            assert!(params.contains("IfMatch"), "{method} {path}: If-Match");
        }
        if operation["parameters"].to_string().contains("IfMatch") {
            assert!(
                operation["responses"]["412"].is_object(),
                "{method} {path}: 412"
            );
        }
        let access = operation["x-graphersal-access"]
            .as_str()
            .unwrap_or_default();
        assert!(
            ["admin", "any", "public", "probe"].contains(&access),
            "{method} {path}: x-graphersal-access {access:?}"
        );
        if path.starts_with("/api/v1/admin/") {
            assert_eq!(access, "admin", "{method} {path}");
            assert!(
                operation.get("security").is_none(),
                "{method} {path}: global security"
            );
        }
    }
}

/// The engine's descriptions carry what the server once inferred or patched in itself: the
/// write and query markers of every operation (graphersal-serve 0.12, `x-graphersal-writes`,
/// `x-graphersal-query`) and the file root's `403`/`500`.
#[test]
fn the_engine_marks_writes_and_queries_and_describes_the_file_root() {
    let engine = engine_spec().unwrap();
    let admin = engine_spec_of(DatabaseFile::Admin).unwrap();
    assert_eq!(
        admin["paths"]["/api/v1/schema/set"]["post"]["x-graphersal-writes"],
        true
    );
    assert_eq!(
        admin["paths"]["/api/v1/schema/stored"]["get"]["x-graphersal-writes"],
        Value::Null,
        "stored schema is in the data file"
    );
    assert_eq!(
        engine["paths"]["/api/v1/schema/stored"]["get"]["x-graphersal-writes"],
        false
    );
    assert_eq!(
        engine["paths"]["/api/v1/gql"]["post"]["x-graphersal-query"],
        true
    );
    assert!(admin["components"]["responses"]["E403FileRoot"].is_object());
    assert!(admin["components"]["responses"]["E500FileRoot"].is_object());
    assert!(
        admin["paths"]["/api/v1/store/backup"]["post"]["responses"]["403"]["$ref"]
            .as_str()
            .unwrap()
            .ends_with("E403FileRoot")
    );
    assert!(
        engine["paths"]["/api/v1/changes"]["get"]["description"]
            .as_str()
            .unwrap()
            .contains("another identity")
    );
}

#[test]
fn a_database_description_names_the_mount_security_and_the_access_answers() {
    let engine = engine_spec().unwrap();
    let spec = database_spec(&engine, "https://db.example.com/", "acme", false);
    check_structure(&spec, "database");
    assert_eq!(spec["servers"][0]["url"], "https://db.example.com/db/acme");
    assert_eq!(
        spec["security"],
        json!([{"bearerAuth": []}, {"sessionCookie": []}])
    );
    assert_eq!(spec["info"]["x-graphersal-database"], "acme");
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    for path in [
        "/healthz",
        "/readyz",
        "/api/v1/admin/runs",
        "/api/v1/admin/runs/cancel",
    ] {
        assert!(spec["paths"].get(path).is_none(), "{path} is not mounted");
    }
    assert!(
        !spec["paths"]
            .as_object()
            .unwrap()
            .keys()
            .any(|p| p.starts_with("/api/ai/"))
    );
    // graphersal-serve 0.11.0 splits its description into three files: the access layer is
    // checked on each; `writes` collects every file's writing operations.
    let specs: Vec<(DatabaseFile, Value)> = DatabaseFile::ALL
        .into_iter()
        .map(|file| {
            let engine = engine_spec_of(file).unwrap();
            let patched = database_spec_of(file, &engine, "https://db.example.com/", "acme", false);
            (file, patched)
        })
        .collect();
    let mut writes = BTreeSet::new();
    let mut per_file = Vec::new();
    for (file, patched) in &specs {
        check_structure(patched, file.file_name());
        let before = writes.len();
        // Counted independently from the engine's own file: an operation it marks as writing
        // and not as a query, on a path the mounts serve (the MCP endpoint aside: a read grant
        // gets its read-only profile there).
        let engine = engine_spec_of(*file).unwrap();
        let expected = operations(&engine)
            .into_iter()
            .filter(|(_, path, _)| !is_not_mounted(path) && path != "/mcp")
            .filter(|(_, _, op)| {
                op["x-graphersal-writes"] == true && op["x-graphersal-query"] != true
            })
            .count();
        for (method, path, operation) in operations(patched) {
            let at = format!("{method} {path}");
            for code in ["401", "404"] {
                assert!(operation["responses"][code].is_object(), "{at}: {code}");
            }
            // Every description path (openapi.json, openapi-admin.json, openapi-ui.json, any form).
            let spec_route = path.ends_with(".json");
            assert_eq!(
                operation["responses"]["409"].is_object(),
                !spec_route,
                "{at}: 409 (the description is answered also when not loaded)"
            );
            let access = operation["x-graphersal-access"].as_str().unwrap();
            if access == "write" {
                writes.insert(at.clone());
                let text = operation["description"].as_str().unwrap();
                assert!(
                    text.contains("a read grant answers `403` (code `2010`)"),
                    "{at}: {text}"
                );
            }
            assert!(
                ["read", "query", "write"].contains(&access),
                "{at}: {access}"
            );
        }
        assert_eq!(writes.len() - before, expected, "{}", file.file_name());
        per_file.push(writes.len() - before);
    }
    // The engine's writing routes that are no query (`x-graphersal-writes`, without the run
    // administration the mounts keep off): 36 endpoints under their versioned paths only
    // (graphersal-serve 0.12 has no unversioned alias), none in the data file.
    assert_eq!(per_file, [0, 33, 3], "{writes:#?}");
    assert!(
        writes
            .iter()
            .all(|at| at.contains(" /api/v1/") || at.contains(" /api/ui/")),
        "{writes:#?}"
    );
    for at in [
        "post /api/v1/schema/set",
        "post /api/ui/element/create",
        "post /api/v1/save",
        "post /api/v1/store/backup",
        "post /api/v1/catalog/load",
        "post /api/v1/jobs/define",
    ] {
        assert!(writes.contains(at), "{at}");
    }
    let ui = &specs[DatabaseFile::Ui.index()].1;
    assert_eq!(
        ui["paths"]["/api/ui/execute"]["post"]["x-graphersal-access"],
        "query"
    );
    assert_eq!(
        spec["paths"]["/api/v1/gql"]["post"]["x-graphersal-access"],
        "query"
    );
    assert_eq!(
        spec["paths"]["/api/v1/graph"]["get"]["x-graphersal-access"],
        "read"
    );
    assert_eq!(spec["paths"]["/mcp"]["post"]["x-graphersal-access"], "read");
    // A 404 the engine describes too is kept beside the access layer's.
    let layout = ui["paths"]["/api/ui/layout"]["post"]["responses"]["404"]["description"]
        .as_str()
        .unwrap();
    assert!(layout.starts_with("graphersal-server:"), "{layout}");
    assert!(layout.contains("from the database's engine"), "{layout}");
    // The MCP endpoint of the mount says what the switches answer.
    let mcp = &spec["paths"]["/mcp"]["post"];
    assert!(mcp["description"].as_str().unwrap().contains("mcp.toml"));
    assert!(mcp["responses"]["503"].is_object());

    let open = database_spec(&engine, "http://127.0.0.1:8484", "cur", true);
    assert_eq!(
        open["security"],
        json!([{"bearerAuth": []}, {"sessionCookie": []}, {}])
    );
    assert_eq!(open["servers"][0]["url"], "http://127.0.0.1:8484/db/cur");
}

#[test]
fn the_offline_base_url_follows_server_toml() {
    let parse =
        |text: &str| ServerConfig::parse(text, std::path::Path::new("server.toml")).unwrap();
    let config = parse("");
    assert_eq!(offline_base_url(&config, None), "http://127.0.0.1:8484");
    assert_eq!(
        offline_base_url(&config, Some("https://db.example.com/")),
        "https://db.example.com"
    );
    assert_eq!(
        offline_base_url(&config, Some("10.0.0.5:9000")),
        "http://10.0.0.5:9000"
    );
    let config = parse("listen = \"0.0.0.0:7000\"\n");
    assert_eq!(offline_base_url(&config, None), "http://127.0.0.1:7000");
    let config = parse("[http]\npublic_scheme = \"https\"\nallowed_hosts = [\"db.example.com\"]\n");
    assert_eq!(offline_base_url(&config, None), "https://db.example.com");
    assert_eq!(
        offline_base_url(&config, Some("proxy:8443")),
        "https://proxy:8443"
    );
    assert_eq!(
        request_base_url(true, Some("db.example.com")).as_deref(),
        Some("https://db.example.com")
    );
    assert_eq!(request_base_url(false, None), None);
}

/// DB-V1: each of the three files of a database (graphersal-serve 0.12, versioned paths only)
/// is patched: the not-mounted routes left out, the access layer's answers everywhere (no `409`
/// on the descriptions themselves), every query route `query` (`gql`, `gremlin`, `query` and the
/// UI's `execute`), and only the UI file internal.
#[test]
fn every_database_file_is_patched() {
    for file in DatabaseFile::ALL {
        let engine = engine_spec_of(file).unwrap();
        let spec = database_spec_of(file, &engine, "http://127.0.0.1:8484", "acme", false);
        let what = file.file_name();
        check_structure(&spec, what);
        assert_eq!(spec["servers"][0]["url"], "http://127.0.0.1:8484/db/acme");
        assert_eq!(spec["info"]["x-graphersal-database-file"], file.as_str());
        let title = spec["info"]["title"].as_str().unwrap();
        let internal = file == DatabaseFile::Ui;
        assert_eq!(
            title.contains("NOT A PUBLIC API"),
            internal,
            "{what}: {title}"
        );
        assert_eq!(
            spec["info"]["x-experimental"].as_bool(),
            internal.then_some(true)
        );
        assert_eq!(
            spec["info"]["x-internal"].as_bool(),
            internal.then_some(true)
        );
        let paths = spec["paths"].as_object().unwrap();
        for path in paths.keys() {
            assert!(
                !(path.contains("/admin/runs") || path.contains("/ai/") || path.ends_with("z")),
                "{what}: {path} is not mounted"
            );
        }
        for (method, path, operation) in operations(&spec) {
            let at = format!("{what}: {method} {path}");
            for code in ["401", "404"] {
                assert!(operation["responses"][code].is_object(), "{at}: {code}");
            }
            let spec_route = path.trim_start_matches('/').ends_with(".json");
            assert_eq!(
                operation["responses"]["409"].is_object(),
                !spec_route,
                "{at}"
            );
            let access = operation["x-graphersal-access"].as_str().unwrap();
            assert!(operation.get("x-replacement").is_none(), "{at}: no alias");
            let runs_query = method == "post"
                && [
                    "/api/ui/execute",
                    "/api/v1/query",
                    "/api/v1/gql",
                    "/api/v1/gremlin",
                ]
                .contains(&path.as_str());
            assert_eq!(access == "query", runs_query, "{at}: {access}");
        }
        for (rest, of) in DATABASE_SPEC_PATHS {
            if of == file {
                assert!(paths.contains_key(&format!("/{rest}")), "{what}: /{rest}");
            }
        }
    }
    let admin = database_spec_of(
        DatabaseFile::Admin,
        &engine_spec_of(DatabaseFile::Admin).unwrap(),
        "http://127.0.0.1:8484",
        "acme",
        false,
    );
    for path in [
        "/api/v1/jobs/define",
        "/api/v1/schema/set",
        "/api/v1/store/backup",
    ] {
        assert_eq!(
            admin["paths"][path]["post"]["x-graphersal-access"], "write",
            "{path}"
        );
    }
    let data = database_spec(
        &engine_spec().unwrap(),
        "http://127.0.0.1:8484",
        "acme",
        true,
    );
    assert_eq!(
        data["paths"]["/api/v1/gql"]["post"]["x-graphersal-access"],
        "query"
    );
    assert_eq!(data["security"].as_array().unwrap().len(), 3);
}

#[test]
fn database_files_have_names_and_paths() {
    for file in DatabaseFile::ALL {
        assert_eq!(DatabaseFile::of(file.as_str()), Some(file));
        assert_eq!(database_file_of(file.file_name()), Some(file));
    }
    assert_eq!(DatabaseFile::of("public"), None);
    assert_eq!(DatabaseFile::Admin.path_of("x"), "/db/x/openapi-admin.json");
    assert_eq!(
        database_file_of("api/v1/openapi.json"),
        Some(DatabaseFile::Data)
    );
    assert_eq!(
        database_file_of("api/ui/openapi.json"),
        Some(DatabaseFile::Ui)
    );
    assert_eq!(database_file_of("api/ui/openapi-admin.json"), None);
    assert_eq!(
        database_files_json("{name}")["admin"],
        "/db/{name}/openapi-admin.json"
    );
}

/// Every property name (also in `required`) and every query parameter of `value`, with its
/// JSON path.
fn wire_names(path: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            if let Some(properties) = map.get("properties").and_then(Value::as_object) {
                for name in properties.keys() {
                    out.push((format!("{path}.properties"), name.clone()));
                }
            }
            if let Some(required) = map.get("required").and_then(Value::as_array) {
                for name in required.iter().filter_map(Value::as_str) {
                    out.push((format!("{path}.required"), name.to_string()));
                }
            }
            if map.get("in").and_then(Value::as_str) == Some("query")
                && let Some(name) = map.get("name").and_then(Value::as_str)
            {
                out.push((format!("{path}.name"), name.to_string()));
            }
            for (key, inner) in map {
                wire_names(&format!("{path}.{key}"), inner, out);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                wire_names(&format!("{path}[{i}]"), item, out);
            }
        }
        _ => {}
    }
}

/// 0.5.0: both server descriptions name every field and query parameter in snake_case, but
/// MCP's own `serverInfo` (the preview answer passes graphersal-mcp's `initialize` result
/// through).
#[test]
fn server_descriptions_use_snake_case() {
    const KEPT: [&str; 1] = ["serverInfo"];
    for (what, text) in [
        ("server.json", SERVER_SPEC),
        ("server-ui.json", SERVER_UI_SPEC),
    ] {
        let spec: Value = serde_json::from_str(text).unwrap();
        let mut names = Vec::new();
        wire_names("$", &spec, &mut names);
        assert!(
            names.len() > 100 || what == "server-ui.json",
            "{what}: {}",
            names.len()
        );
        let camel: Vec<String> = names
            .iter()
            .filter(|(_, name)| crate::wire::is_camel(name) && !KEPT.contains(&name.as_str()))
            .map(|(path, name)| format!("{path}: {name}"))
            .collect();
        assert!(camel.is_empty(), "{what}: {camel:#?}");
        let info = &spec["components"]["schemas"]["Info"]["properties"];
        if what == "server.json" {
            assert!(info.get("experimental").is_none());
            assert!(info["engine_version"].is_object());
            for time in ["started_at", "finished_at"] {
                assert_eq!(
                    spec["components"]["schemas"]["ModelDownload"]["properties"][time]["format"],
                    "date-time"
                );
            }
            assert!(
                spec["components"]["schemas"]["ServerState"]["properties"]["uptime_ms"].is_object()
            );
        }
    }
}
