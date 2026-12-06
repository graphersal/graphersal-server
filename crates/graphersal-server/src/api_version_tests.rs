//! The versioned paths of the server's own API ([`crate::api_version`]) over a router: every
//! route is described in exactly one of the two OpenAPI files (`openapi/server.json` public,
//! `openapi/server-ui.json` the UI's) under its versioned path and its deprecated alias; the
//! aliases match their successors; the versioned paths answer, the aliases answer the same with
//! `Deprecation` and `Link`, a misplaced path is a `404` naming the right one; and every check
//! the router makes outside its route match (the admin-only refusals, the login before
//! authentication and its body cap, the refusals of `everyone`, the downloads, the backup path
//! of a job, the unknown endpoints, the body deadline, the upload classification) holds under
//! `/api/v1/` (`/api/ui/` for the login) as under the legacy path.

use std::collections::{BTreeMap, BTreeSet};

use graphersal_serve::Method;
use serde_json::{Value, json};

use super::*;
use crate::api_version::{ApiClass, DEPRECATED_SINCE, DEPRECATION_HEADER, class_of, spec_file_of};

/// Both descriptions as served, by class.
fn files() -> BTreeMap<&'static str, (ApiClass, Value)> {
    let mut files = BTreeMap::new();
    files.insert(
        "server.json",
        (
            ApiClass::Public,
            crate::openapi::server_spec("http://127.0.0.1:8484").unwrap(),
        ),
    );
    files.insert(
        "server-ui.json",
        (
            ApiClass::Ui,
            crate::openapi::server_ui_spec("http://127.0.0.1:8484").unwrap(),
        ),
    );
    files
}

/// The method of an OpenAPI operation key as the router's.
fn method_of(key: &str) -> Method {
    Method::parse(&key.to_ascii_uppercase())
}

/// The class of a described `(method, path)`: an `/api/...` path's endpoint (any form, `{x}`
/// segments kept), a description's own path, else (the probes, a database's description) the
/// public file's.
fn class_of_described(method: &str, path: &str) -> ApiClass {
    if let Some(file) = spec_file_of(path) {
        return file;
    }
    match crate::api_version::ApiPath::parse(path) {
        Some(api) => class_of(&method_of(method), api.endpoint)
            .unwrap_or_else(|| panic!("{method} {path} is not classified (api_version.rs)")),
        None => ApiClass::Public,
    }
}

/// Every `(METHOD, normalized path)` the router handles among the candidates of the route
/// tables, in the legacy form (as `every_route_of_the_router_and_the_admin_api_is_described`
/// finds them).
fn handled_routes(fx: &Fixture) -> BTreeSet<(String, String)> {
    let admin_sources = [
        include_str!("admin_api.rs"),
        include_str!("admin_api_users.rs"),
        include_str!("admin_api_mcp.rs"),
        include_str!("admin_api_settings.rs"),
        include_str!("admin_api_config.rs"),
        include_str!("admin_api_damage.rs"),
        include_str!("control.rs"),
    ];
    let root_sources = [
        include_str!("router.rs"),
        include_str!("user_api.rs"),
        include_str!("mcp.rs"),
        include_str!("openapi.rs"),
    ];
    let mut candidates = BTreeSet::new();
    for source in admin_sources {
        for path in route_candidates(source) {
            candidates.insert(format!("/api/admin/{path}"));
        }
    }
    for source in root_sources {
        candidates.extend(root_candidates(source));
    }
    candidates.extend(["/healthz".to_string(), "/readyz".to_string()]);
    let mut handled = BTreeSet::new();
    for path in &candidates {
        if path == "/mcp" || path.starts_with("/db/") || path == "/" {
            continue;
        }
        // Found in the source under another form: the scan looks at the legacy form.
        if path.starts_with("/api/ui/") {
            continue;
        }
        let url = path.replace("{}", "zz-none");
        for method in [Method::Get, Method::Post, Method::Put, Method::Delete] {
            if handles(fx, &method, &url) {
                handled.insert((method.as_str().to_string(), normalized(path)));
            }
        }
    }
    handled
}

#[test]
fn every_route_is_described_in_exactly_one_file_under_its_versioned_path_and_its_alias() {
    let fx = fixture("apiv1-routes");
    let files = files();
    // No operation is described in two files; every one sits in the file of its class.
    let mut owner: BTreeMap<(String, String), &str> = BTreeMap::new();
    for (name, (class, spec)) in &files {
        for (method, path, _) in crate::openapi::tests::operations(spec) {
            assert_eq!(
                class_of_described(&method, &path),
                *class,
                "{method} {path} is in {name}"
            );
            let key = (method.to_ascii_uppercase(), normalized(&path));
            if let Some(other) = owner.insert(key.clone(), name) {
                panic!("{key:?} is described in {other} and {name}");
            }
        }
    }
    // Every route the router handles: its versioned path and its alias in the file of its
    // class, and the versioned path is handled too.
    let handled = handled_routes(&fx);
    assert!(
        handled.len() > 50,
        "the scan found {} routes",
        handled.len()
    );
    let mut expected = BTreeSet::new();
    for (method, path) in &handled {
        let Some(api) = crate::api_version::ApiPath::parse(path) else {
            expected.insert((method.clone(), path.clone()));
            if path == crate::openapi::SERVER_SPEC_PATH {
                expected.insert((method.clone(), "/api/v1/openapi.json".to_string()));
            }
            if path == crate::openapi::SERVER_UI_SPEC_PATH {
                expected.insert((method.clone(), "/api/ui/openapi.json".to_string()));
            }
            continue;
        };
        let class = class_of(&method_of(method), api.endpoint)
            .unwrap_or_else(|| panic!("{method} {path} is not classified (api_version.rs)"));
        let versioned = format!("{}{}", class.prefix(), api.endpoint);
        assert!(
            handles(&fx, &method_of(method), &versioned.replace("{}", "zz-none")),
            "{method} {versioned} is not routed"
        );
        expected.insert((method.clone(), versioned));
        expected.insert((method.clone(), path.clone()));
    }
    let described: BTreeSet<(String, String)> = owner.keys().cloned().collect();
    let described_api: BTreeSet<&(String, String)> = described
        .iter()
        .filter(|(_, path)| !path.starts_with("/db/"))
        .collect();
    let missing: Vec<&(String, String)> = expected.difference(&described).collect();
    assert!(
        missing.is_empty(),
        "routes missing in the descriptions: {missing:#?}"
    );
    let unrouted: Vec<&&(String, String)> = described_api
        .iter()
        .filter(|key| !expected.contains(**key))
        .collect();
    assert!(
        unrouted.is_empty(),
        "described but not routed (or not found by the scan): {unrouted:#?}"
    );
    // The database description's route stays in the public file.
    assert_eq!(
        owner[&("GET".to_string(), "/db/{}/openapi.json".to_string())],
        "server.json"
    );
}

#[test]
fn every_alias_matches_its_successor() {
    let ignored = [
        "operationId",
        "summary",
        "description",
        "deprecated",
        "x-deprecated-since",
        "x-replacement",
    ];
    let strip = |op: &Value| -> Value {
        let mut op = op.clone();
        if let Some(map) = op.as_object_mut() {
            for key in ignored {
                map.remove(key);
            }
        }
        op
    };
    let mut aliases = 0;
    for (name, (class, spec)) in files() {
        crate::openapi::tests::check_structure(&spec, name);
        let paths = spec["paths"].as_object().expect("paths");
        for (method, path, op) in crate::openapi::tests::operations(&spec) {
            assert_eq!(
                op.get("x-internal")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                class == ApiClass::Ui,
                "{name} {method} {path}: x-internal"
            );
            if path.starts_with("/api/v1/admin/") || path.starts_with("/api/ui/admin/") {
                assert_eq!(op["x-graphersal-access"], "admin", "{method} {path}");
                assert!(
                    op.get("security").is_none(),
                    "{method} {path}: global security"
                );
            }
            let legacy = path.starts_with("/api/")
                && !path.starts_with("/api/v1/")
                && !path.starts_with("/api/ui/");
            // `/api/info` is the version-neutral discovery endpoint: no alias, but the same
            // operation as `/api/v1/info`.
            let successor = match op.get("x-replacement").and_then(Value::as_str) {
                Some(successor) => {
                    assert!(legacy, "{name} {method} {path}: only an alias is replaced");
                    assert_eq!(op["deprecated"], true, "{name} {method} {path}");
                    assert_eq!(op["x-deprecated-since"], DEPRECATED_SINCE, "{path}");
                    let expected = format!("{}{}", class.prefix(), &path["/api/".len()..]);
                    assert_eq!(successor, expected, "{name} {method} {path}");
                    aliases += 1;
                    successor.to_string()
                }
                None if path == "/api/info" => "/api/v1/info".to_string(),
                None => {
                    assert!(!legacy, "{name} {method} {path} is no alias");
                    assert!(op.get("deprecated").is_none(), "{name} {method} {path}");
                    continue;
                }
            };
            let target = &paths
                .get(&successor)
                .unwrap_or_else(|| panic!("{name}: {successor} is not described"))[&method];
            assert_eq!(strip(&op), strip(target), "{name} {method} {path}");
            let own = op["description"].as_str().unwrap_or_default();
            let theirs = target["description"].as_str().unwrap_or_default();
            assert!(own.ends_with(theirs), "{name} {method} {path}: description");
        }
        assert_eq!(
            spec["info"]
                .get("x-internal")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            class == ApiClass::Ui,
            "{name}"
        );
        // Only the UI file is EXPERIMENTAL; the public file carries no such marker.
        let experimental = class == ApiClass::Ui;
        assert_eq!(
            spec["info"].get("x-experimental").and_then(Value::as_bool),
            experimental.then_some(true),
            "{name}"
        );
        assert_eq!(
            spec["info"]["title"]
                .as_str()
                .unwrap_or_default()
                .contains("EXPERIMENTAL"),
            experimental,
            "{name}"
        );
    }
    assert!(aliases > 50, "{aliases}");
}

#[test]
fn versioned_paths_answer_and_aliases_say_they_are_deprecated() {
    let fx = fixture("apiv1-answers");
    let op = Who::Bearer(OPERATOR);
    // The public form answers without a deprecation; the alias the same, with one.
    let v1 = expect(get(&fx, op, "/api/v1/admin/databases"), 200);
    let legacy = get(&fx, op, "/api/admin/databases");
    assert_eq!(legacy.status(), 200);
    assert_eq!(json_of(&legacy)["databases"], v1["databases"]);
    assert!(header(&get(&fx, op, "/api/v1/admin/databases"), "Deprecation").is_none());
    assert_eq!(header(&legacy, "Deprecation"), Some(DEPRECATION_HEADER));
    assert_eq!(
        header(&legacy, "Link"),
        Some(
            "</api/v1/admin/databases>; rel=\"successor-version\", </openapi.json>; \
             rel=\"deprecation\"; type=\"application/json\""
        )
    );
    // An error of an alias carries it too; the successor names the request's own segments.
    let missing = get(&fx, op, "/api/admin/databases/nope");
    assert_eq!(missing.status(), 404);
    assert!(
        header(&missing, "Link").is_some_and(|l| l.starts_with("</api/v1/admin/databases/nope>")),
        "{:?}",
        header(&missing, "Link")
    );
    // `/api/info`: the discovery endpoint, unversioned and not deprecated, also under v1.
    for path in ["/api/info", "/api/v1/info"] {
        let info = get(&fx, op, path);
        assert_eq!(info.status(), 200, "{path}");
        assert!(header(&info, "Deprecation").is_none(), "{path}");
        let info = json_of(&info);
        assert_eq!(
            info["openapi_files"],
            json!({"server": "/openapi.json", "ui": "/openapi-ui.json"})
        );
        assert_eq!(info["apiPaths"], json!({"v1": "/api/v1", "ui": "/api/ui"}));
    }
    let anonymous = expect(get(&fx, Who::Anonymous, "/api/v1/info"), 200);
    assert_eq!(anonymous["apiPaths"]["v1"], "/api/v1", "{anonymous}");
    assert_eq!(
        anonymous["openapi_files"]["ui"], "/openapi-ui.json",
        "{anonymous}"
    );
    assert!(anonymous.get("uploadBytes").is_none(), "{anonymous}");
    // Misplaced: a public endpoint under /api/ui/, a UI one under /api/v1/.
    for (method, path, home) in [
        (
            Method::Get,
            "/api/ui/admin/databases",
            "/api/v1/admin/databases",
        ),
        (Method::Get, "/api/ui/info", "/api/v1/info"),
        (Method::Post, "/api/v1/login", "/api/ui/login"),
        (
            Method::Get,
            "/api/v1/admin/mcp/builtin",
            "/api/ui/admin/mcp/builtin",
        ),
        (
            Method::Get,
            "/api/v1/admin/databases/w/settings",
            "/api/ui/admin/databases/w/settings",
        ),
        (
            Method::Put,
            "/api/ui/admin/databases/w/settings",
            "/api/v1/admin/databases/w/settings",
        ),
    ] {
        for who in [op, Who::Anonymous] {
            let answer = send(&fx, who, method.clone(), path, Some(json!({})), &[]);
            assert_eq!(answer.status(), 404, "{method} {path}");
            let error = json_of(&answer)["detail"].as_str().unwrap().to_string();
            assert!(
                error.ends_with(&format!("it is served at {home}")),
                "{error}"
            );
        }
    }
    // The settings: GET is the UI's, PUT public; each alias names its own file.
    let view = expect(get(&fx, op, "/api/ui/admin/databases/w/settings"), 200);
    let legacy = get(&fx, op, "/api/admin/databases/w/settings");
    assert_eq!(legacy.status(), 200);
    assert!(
        header(&legacy, "Link").is_some_and(|l| l.contains("</api/ui/admin/databases/w/settings>")
            && l.contains("</openapi-ui.json>")),
        "{:?}",
        header(&legacy, "Link")
    );
    let changed = send(
        &fx,
        op,
        Method::Put,
        "/api/v1/admin/databases/w/settings",
        Some(json!({"description": "v1"})),
        &[(
            "If-Match",
            &crate::revision::etag(view["revision"].as_str().unwrap()),
        )],
    );
    assert_eq!(changed.status(), 200, "{}", json_of(&changed));
    let legacy = send(
        &fx,
        op,
        Method::Put,
        "/api/admin/databases/w/settings",
        Some(json!({"description": "legacy"})),
        &[],
    );
    assert_eq!(legacy.status(), 200, "{}", json_of(&legacy));
    assert!(
        header(&legacy, "Link").is_some_and(|l| l.contains("</openapi.json>")),
        "{:?}",
        header(&legacy, "Link")
    );
    // Both descriptions, at both of their paths, without credentials.
    for (path, title) in [
        ("/openapi.json", "graphersal-server HTTP API v1"),
        ("/api/v1/openapi.json", "graphersal-server HTTP API v1"),
        ("/openapi-ui.json", "NOT A PUBLIC API"),
        ("/api/ui/openapi.json", "NOT A PUBLIC API"),
    ] {
        let spec = expect(get(&fx, Who::Anonymous, path), 200);
        assert!(
            spec["info"]["title"].as_str().unwrap().contains(title),
            "{path}: {}",
            spec["info"]["title"]
        );
        assert_eq!(spec["servers"][0]["url"], "http://127.0.0.1:8484", "{path}");
        assert_eq!(post(&fx, Who::Anonymous, path, json!({})).status(), 405);
    }
    // Probes, MCP and the UI files keep their paths.
    assert_eq!(get(&fx, Who::Anonymous, "/healthz").status(), 200);
    assert_eq!(
        get(&fx, Who::Anonymous, "/server-ui/profile.json").status(),
        200
    );
}

#[test]
fn the_admin_api_under_v1_and_ui_is_for_admins_only() {
    let fx = fixture("apiv1-admin-only");
    for path in [
        "/api/v1/admin/databases",
        "/api/v1/admin/users",
        "/api/v1/admin/runs",
        "/api/v1/admin/server",
        "/api/ui/admin/mcp/builtin",
        "/api/ui/admin/databases/w/settings",
    ] {
        assert_unauthorized(&get(&fx, Who::Anonymous, path), path);
        let refused = get(&fx, Who::Bearer(&fx.bob), path);
        assert_eq!(refused.status(), 404, "{path}");
        assert_eq!(
            json_of(&refused)["detail"],
            format!("unknown endpoint {path}"),
            "{path}"
        );
        expect(get(&fx, Who::Bearer(&fx.alice), path), 200);
    }
    // A user's own routes under v1.
    let mine = expect(get(&fx, Who::Bearer(&fx.bob), "/api/v1/databases"), 200);
    assert!(
        mine["databases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "w"),
        "{mine}"
    );
    // Any other /api path: 404 in every form.
    for path in ["/api/v1/nothing", "/api/ui/nothing", "/api/v1", "/api/v1/"] {
        let answer = get(&fx, Who::Bearer(OPERATOR), path);
        assert_eq!(answer.status(), 404, "{path}");
        assert_eq!(
            json_of(&answer)["detail"],
            format!("unknown endpoint {path}"),
            "{path}"
        );
    }
}

#[test]
fn the_browser_login_and_logout_under_ui_run_before_authentication() {
    let fx = fixture("apiv1-login");
    let bob = fx.bob.as_str();
    assert_unauthorized(
        &post(
            &fx,
            Who::Anonymous,
            "/api/ui/login",
            json!({"token": "nope"}),
        ),
        "login",
    );
    assert_eq!(get(&fx, Who::Anonymous, "/api/ui/login").status(), 405);
    // A stale cookie does not block it.
    let answer = send(
        &fx,
        Who::Cookie("stale"),
        Method::Post,
        "/api/ui/login",
        Some(json!({"token": bob})),
        &[],
    );
    assert_eq!(answer.status(), 200, "{}", json_of(&answer));
    assert!(header(&answer, "Deprecation").is_none());
    let cookie = header(&answer, "Set-Cookie").unwrap().to_string();
    let id = cookie
        .strip_prefix("gs_session=")
        .and_then(|rest| rest.split(';').next())
        .unwrap()
        .to_string();
    assert_eq!(
        json_of(&get(&fx, Who::Cookie(&id), "/api/v1/info"))["principal"]["id"],
        "bob"
    );
    // The deprecated alias logs in the same, with the headers.
    let legacy = post(&fx, Who::Anonymous, "/api/login", json!({"token": bob}));
    assert_eq!(legacy.status(), 200);
    assert!(
        header(&legacy, "Link")
            .is_some_and(|l| l.starts_with("</api/ui/login>") && l.contains("</openapi-ui.json>")),
        "{:?}",
        header(&legacy, "Link")
    );
    // The login body is capped at 4 KiB under every path.
    for path in ["/api/ui/login", "/api/login"] {
        let token = "x".repeat(crate::router::MAX_LOGIN_BODY);
        let answer = post(&fx, Who::Anonymous, path, json!({ "token": token }));
        assert_eq!(answer.status(), 413, "{path}");
    }
    let out = send(
        &fx,
        Who::Cookie(&id),
        Method::Post,
        "/api/ui/logout",
        None,
        &[],
    );
    assert_eq!(out.status(), 200);
    assert_eq!(json_of(&out)["logged_out"], true);
    assert_unauthorized(&get(&fx, Who::Cookie(&id), "/api/v1/info"), "ended");
    // The body deadline: the login under each of its paths; a request with credentials not.
    let bearer = [("Authorization".to_string(), "Bearer x".to_string())];
    for path in ["/api/ui/login", "/api/login"] {
        assert!(
            fx.router.may_run_without_credentials(path, &bearer),
            "{path}"
        );
    }
    assert!(
        !fx.router
            .may_run_without_credentials("/api/v1/login", &bearer)
    );
    assert!(
        !fx.router
            .may_run_without_credentials("/api/v1/admin/databases", &bearer)
    );
    assert!(
        fx.router
            .may_run_without_credentials("/api/v1/admin/databases", &[])
    );
}

#[test]
fn everyone_is_refused_credentials_and_the_server_backup_under_v1() {
    let fx = fixture_with(
        "apiv1-everyone",
        Vec::new(),
        modes(false, false, crate::router::DEFAULT_COOKIE_MAX_AGE_SECS),
    );
    for (method, path) in [
        (Method::Post, "/api/v1/admin/users"),
        (Method::Post, "/api/v1/admin/users/carol/token"),
        (Method::Get, "/api/v1/admin/server-backup"),
        (Method::Post, "/api/v1/admin/shutdown"),
    ] {
        let answer = send(
            &fx,
            Who::Anonymous,
            method.clone(),
            path,
            Some(json!({"name": "eve"})),
            &[],
        );
        assert_eq!(
            answer.status(),
            403,
            "{method} {path}: {}",
            json_of(&answer)
        );
    }
    // An admin's token: the server backup and the export are downloads under v1, and the
    // alias's download carries the deprecation.
    let backup = get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/server-backup");
    assert_eq!(backup.status(), 200);
    assert!(header(&backup, "X-Graphersal-Server-Backup").is_some());
    let export = get(
        &fx,
        Who::Bearer(OPERATOR),
        "/api/v1/admin/databases/w/export",
    );
    assert_eq!(export.status(), 200);
    assert_eq!(
        header(&export, "Content-Type"),
        Some("application/octet-stream")
    );
    assert!(header(&export, "Deprecation").is_none());
    let legacy = get(&fx, Who::Bearer(OPERATOR), "/api/admin/databases/w/export");
    assert_eq!(legacy.status(), 200);
    assert_eq!(header(&legacy, "Deprecation"), Some(DEPRECATION_HEADER));
    assert!(
        header(&legacy, "Link")
            .is_some_and(|l| l.starts_with("</api/v1/admin/databases/w/export>")),
        "{:?}",
        header(&legacy, "Link")
    );
}

#[test]
fn a_backup_job_path_is_checked_under_the_versioned_database_path_too() {
    let fx = fixture("apiv1-jobs");
    for path in ["/db/w/api/jobs/define", "/db/w/api/v1/jobs/define"] {
        let answer = post(
            &fx,
            Who::Bearer(OPERATOR),
            path,
            json!({"name": "nightly", "kind": "backup", "path": "/etc/backups"}),
        );
        assert_eq!(answer.status(), 200, "{path}");
        let body = json_of(&answer);
        assert_eq!(body["ok"], false, "{path}: {body}");
        assert_eq!(body["errors"][0]["field"], "path", "{path}: {body}");
    }
}

#[test]
fn uploads_are_recognised_under_v1() {
    for path in [
        "/api/v1/admin/import",
        "/api/v1/admin/models",
        "/api/admin/import",
        "/api/admin/models",
    ] {
        assert!(
            crate::admin_api::is_upload(&Method::Post, path, Some("application/octet-stream")),
            "{path}"
        );
        assert!(
            !crate::admin_api::is_upload(&Method::Post, path, Some("application/json")),
            "{path}"
        );
    }
    assert!(!crate::admin_api::is_upload(
        &Method::Post,
        "/api/ui/admin/import",
        None
    ));
    assert!(!crate::admin_api::is_upload(
        &Method::Get,
        "/api/v1/admin/import",
        None
    ));
}
