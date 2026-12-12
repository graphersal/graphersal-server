//! Access control on every route class of the router (B3): the admin API and Runs, the
//! database routes (write, read, none), both MCP endpoints, the browser login and logout, and
//! `/api/info`, for the operator, an admin, a writer/reader, a user without grants and
//! anonymous. In process: a [`Router`] over a server directory with loaded databases.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use graphersal::persist::{Store, StoreOptions};
use graphersal::prelude::TraversalGraph;
use graphersal_serve::{Exposure, HostCheck, Method, Request, Response};
use serde_json::{Value, json};

use super::{Modes, Router};
use crate::access::{Access, Grant, Level, Principal, Subject, TokenHash};
use crate::audit::{Audit, MemoryAudit};
use crate::loader::Loader;
use crate::registry::DbState;
use crate::registry::Registry;
use crate::registry::tests::server;
use crate::test_support::TempDir;

const HOST: &str = "127.0.0.1:8484";
const OPERATOR: &str = "access-tests-operator-token";
const WAIT: Duration = Duration::from_secs(120);
const WRITE: &str = r#"g.add_v("person").iterate()"#;

/// Who sends a request.
#[derive(Clone, Copy)]
enum Who<'a> {
    /// No credentials.
    Anonymous,
    /// `Authorization: Bearer <token>`.
    Bearer(&'a str),
    /// The browser session cookie `gs_session=<id>`.
    Cookie(&'a str),
}

/// A ready router over the databases `w`, `r` and `h` (loaded; aliases `cur` -> `r`, `hid` ->
/// `h`), with the users `alice` (admin), `bob` (`w` write, `r` read) and `carol` (no grant).
struct Fixture {
    router: Router,
    access: Arc<Access>,
    loader: Arc<Loader>,
    audit: Arc<MemoryAudit>,
    alice: String,
    bob: String,
    carol: String,
    _temp: TempDir,
}

fn fixture(name: &str) -> Fixture {
    fixture_with(name, Vec::new(), Modes::default())
}

/// [`fixture`] with the allowed host names `allowed` and the router's `modes`.
fn fixture_with(name: &str, allowed: Vec<String>, modes: Modes) -> Fixture {
    fixture_configured(name, allowed, modes, None)
}

/// [`fixture_with`] whose loader runs with `config` as the server's live configuration (its
/// MCP endpoint built from `config.mcp`), when given.
fn fixture_configured(
    name: &str,
    allowed: Vec<String>,
    modes: Modes,
    config: Option<crate::config::ServerConfig>,
) -> Fixture {
    let temp = TempDir::new(name);
    let dir = server(&temp);
    // MCP on (a new server starts with it off: round 4 B-MCPDEF).
    std::fs::write(dir.mcp_settings_path(), "enabled = true\n").unwrap();
    for db in ["w", "r", "h"] {
        let path = dir.databases().join(db);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("database.toml"), "").unwrap();
        Store::create_with(
            path.join("store"),
            TraversalGraph::tinkerpop_modern(),
            StoreOptions::new(),
        )
        .unwrap()
        .close()
        .unwrap();
    }
    let host_check = HostCheck::new(Exposure::Loopback, 8484, "http://127.0.0.1:8484/")
        .with_allowed_hosts(allowed);
    let registry = Registry::scan(&dir).unwrap();
    registry.alias_set("cur", "r").unwrap();
    registry.alias_set("hid", "h").unwrap();
    let control = Arc::new(crate::mcp_control::McpControl::open(&dir).unwrap());
    let mcp_config = config
        .as_ref()
        .map_or_else(crate::config::McpConfig::default, |c| c.mcp.clone());
    let mcp = crate::mcp::endpoint(&mcp_config, control.usage().clone());
    let loader = Loader::with_mcp(registry, host_check.clone(), mcp);
    loader.set_mcp_control(control);
    if let Some(config) = config {
        loader.set_live_config(Arc::new(crate::server_settings::LiveConfig::new(config)));
    }
    let audit = Arc::new(MemoryAudit::default());
    let (access, _) = Access::open(
        &dir,
        Some(TokenHash::of(OPERATOR)),
        Audit::new(audit.clone()),
    )
    .unwrap();
    let operator = Principal::operator();
    let alice = access
        .add_user(&operator, "alice", vec!["admin".to_string()])
        .unwrap();
    let bob = access.add_user(&operator, "bob", Vec::new()).unwrap();
    let carol = access.add_user(&operator, "carol", Vec::new()).unwrap();
    for (database, level) in [("w", Level::Write), ("r", Level::Read)] {
        let grant = Grant::new(Subject::parse("user:bob").unwrap(), database, level).unwrap();
        access.grant(&operator, grant).unwrap();
    }
    let access = Arc::new(access);
    let router = Router::new(host_check).with_modes(modes);
    router.ready(loader.clone(), access.clone()).unwrap();
    for db in ["w", "r", "h"] {
        loader.load(db).unwrap();
        assert_eq!(loader.wait(db, WAIT).unwrap(), DbState::Loaded);
    }
    Fixture {
        router,
        access,
        loader,
        audit,
        alice: alice.expose().to_string(),
        bob: bob.expose().to_string(),
        carol: carol.expose().to_string(),
        _temp: temp,
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for db in ["w", "r", "h"] {
            let _ = self.loader.unload(db);
        }
    }
}

/// Sends `method url` (with `body` as JSON and `extra` headers) as `who`.
fn send(
    fx: &Fixture,
    who: Who<'_>,
    method: Method,
    url: &str,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> Response {
    let bytes = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
    let length = bytes.len();
    let mut request = Request::new(method, url, std::io::Cursor::new(bytes))
        .with_body_length(Some(length))
        .with_header("Host", HOST)
        .with_header("Content-Type", "application/json");
    match who {
        Who::Anonymous => {}
        Who::Bearer(token) => {
            request = request.with_header("Authorization", &format!("Bearer {token}"));
        }
        Who::Cookie(id) => request = request.with_header("Cookie", &format!("gs_session={id}")),
    }
    for (name, value) in extra {
        request = request.with_header(name, value);
    }
    fx.router.route(request)
}

fn get(fx: &Fixture, who: Who<'_>, url: &str) -> Response {
    send(fx, who, Method::Get, url, None, &[])
}

fn post(fx: &Fixture, who: Who<'_>, url: &str, body: Value) -> Response {
    send(fx, who, Method::Post, url, Some(body), &[])
}

fn json_of(response: &Response) -> Value {
    serde_json::from_slice(response.body())
        .unwrap_or_else(|err| panic!("{err}: {}", String::from_utf8_lossy(response.body())))
}

fn header<'r>(response: &'r Response, name: &str) -> Option<&'r str> {
    response
        .headers()
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// A `401` that names the login page.
fn assert_unauthorized(response: &Response, what: &str) {
    assert_eq!(response.status(), 401, "{what}");
    assert_eq!(json_of(response)["details"]["login"], "/", "{what}");
    assert!(
        json_of(response).get("login").is_none(),
        "{what}: only details.login (0.5.0)"
    );
    assert_eq!(
        header(response, "WWW-Authenticate"),
        Some("Bearer"),
        "{what}"
    );
}

/// The first result of `script` run on `/db/<db>/` as `who`.
fn execute(fx: &Fixture, who: Who<'_>, db: &str, script: &str) -> Value {
    let answer = post(
        fx,
        who,
        &format!("/db/{db}/api/ui/execute"),
        json!({ "script": script }),
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    json_of(&answer)["execution"].clone()
}

fn person_count(fx: &Fixture, db: &str) -> i64 {
    let execution = execute(
        fx,
        Who::Bearer(OPERATOR),
        db,
        r#"g.v().has_label("person").count()"#,
    );
    execution["results"][0]
        .as_i64()
        .or_else(|| execution["results"][0]["value"].as_i64())
        .unwrap_or_else(|| panic!("no count: {execution}"))
}

#[test]
fn the_admin_api_and_runs_are_for_admins_only() {
    let fx = fixture("access-admin");
    let (alice, bob, carol) = (fx.alice.as_str(), fx.bob.as_str(), fx.carol.as_str());
    for url in [
        "/api/v1/admin/databases",
        "/api/v1/admin/runs",
        "/api/v1/admin/databases/w/runs",
        "/api/v1/admin/aliases",
        "/api/v1/admin/models",
        "/api/v1/admin/databases/w/export",
        "/api/v1/admin/nothing-here",
    ] {
        assert_unauthorized(&get(&fx, Who::Anonymous, url), url);
        for user in [bob, carol] {
            let refused = get(&fx, Who::Bearer(user), url);
            assert_eq!(refused.status(), 404, "{url}");
            assert_eq!(
                json_of(&refused)["detail"],
                format!("unknown endpoint {url}"),
                "as if the API did not exist: {url}"
            );
        }
    }
    for who in [Who::Bearer(alice), Who::Bearer(OPERATOR)] {
        assert_eq!(get(&fx, who, "/api/v1/admin/databases").status(), 200);
        assert_eq!(get(&fx, who, "/api/v1/admin/runs").status(), 200);
    }
    // A writer cannot unload, cancel runs, or change flags.
    for (method, url, body) in [
        (Method::Post, "/api/v1/admin/databases/w/unload", None),
        (
            Method::Post,
            "/api/v1/admin/databases/w/runs/cancel",
            Some(json!({"id": 1})),
        ),
        (
            Method::Put,
            "/api/v1/admin/databases/w/auto-load",
            Some(json!({"auto_load": true})),
        ),
    ] {
        let answer = send(
            &fx,
            Who::Bearer(bob),
            method.clone(),
            url,
            body.clone(),
            &[],
        );
        assert_eq!(answer.status(), 404, "{url}");
        let answer = send(&fx, Who::Anonymous, method, url, body, &[]);
        assert_unauthorized(&answer, url);
    }
    assert!(fx.loader.context("w").is_some(), "still loaded");
    // Wrong credentials are refused, never treated as anonymous.
    assert_unauthorized(
        &get(&fx, Who::Bearer("nope"), "/api/v1/admin/databases"),
        "bad",
    );
    assert_unauthorized(&get(&fx, Who::Bearer("nope"), "/api/info"), "bad info");
    // The admin's operations carry the admin as the actor.
    let answer = send(
        &fx,
        Who::Bearer(alice),
        Method::Put,
        "/api/v1/admin/databases/w/auto-load",
        Some(json!({"auto_load": true})),
        &[],
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    let lines = fx.audit.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("user:alice: ") && l.contains("auto-load")),
        "{lines:?}"
    );
}

#[test]
fn database_routes_follow_the_grant_and_hide_the_rest() {
    let fx = fixture("access-db");
    let (alice, bob, carol) = (fx.alice.as_str(), fx.bob.as_str(), fx.carol.as_str());
    // Anonymous: 401 for every name (known, hidden, unknown); a page goes to the login page.
    for name in ["w", "r", "h", "cur", "nope"] {
        let url = format!("/db/{name}/api/info");
        assert_unauthorized(&get(&fx, Who::Anonymous, &url), &url);
        let url = format!("/db/{name}/mcp");
        assert_unauthorized(&post(&fx, Who::Anonymous, &url, json!({})), &url);
        for page in [
            format!("/db/{name}/"),
            format!("/db/{name}"),
            format!("/db/{name}/js/main.js"),
        ] {
            let answer = get(&fx, Who::Anonymous, &page);
            assert_eq!(answer.status(), 303, "{page}");
            assert_eq!(
                header(&answer, "Location"),
                Some(format!("/?next={page}").as_str()),
                "{page}"
            );
        }
    }
    let answer = get(&fx, Who::Anonymous, "/db/w/?a=1&b=2");
    assert_eq!(
        header(&answer, "Location"),
        Some("/?next=/db/w/%3Fa%3D1%26b%3D2")
    );
    // Logged in without a grant: exactly the unknown-name answer.
    let unknown = get(&fx, Who::Bearer(bob), "/db/nope/api/info");
    assert_eq!(unknown.status(), 404);
    for (who, name) in [
        (bob, "h"),
        (bob, "hid"),
        (carol, "w"),
        (carol, "r"),
        (carol, "cur"),
    ] {
        for rest in ["api/info", "", "mcp"] {
            let url = format!("/db/{name}/{rest}");
            let hidden = get(&fx, Who::Bearer(who), &url);
            assert_eq!(hidden.status(), 404, "{url}");
            assert_eq!(
                json_of(&hidden),
                serde_json::from_str::<Value>(
                    &crate::problem::Problem::new(
                        crate::problem::codes::DATABASE_NOT_FOUND,
                        format!("no database or alias '{name}'"),
                    )
                    .with_help("GET /api/v1/databases lists the databases you can reach")
                    .with_detail_field("name", json!(name))
                    .to_json_text()
                )
                .unwrap(),
                "{url}"
            );
        }
        let short = get(&fx, Who::Bearer(who), &format!("/db/{name}"));
        assert_eq!(short.status(), 404, "no redirect leaks the name");
    }
    // Write: the writer and the admin change the data.
    let before = person_count(&fx, "w");
    execute(&fx, Who::Bearer(bob), "w", WRITE);
    execute(&fx, Who::Bearer(alice), "w", WRITE);
    assert_eq!(person_count(&fx, "w"), before + 2);
    let info = json_of(&get(&fx, Who::Bearer(bob), "/db/w/api/info"));
    assert_eq!(info["read_only"], false, "{info}");
    // Read: the reader reads, and every write is refused (script, commit routes).
    let before = person_count(&fx, "r");
    for name in ["r", "cur"] {
        let info = json_of(&get(&fx, Who::Bearer(bob), &format!("/db/{name}/api/info")));
        assert_eq!(info["read_only"], true, "{name}: {info}");
        assert_eq!(info["database"], "r", "{info}");
        let read = execute(&fx, Who::Bearer(bob), name, "g.v().count()");
        assert!(read.to_string().contains('6'), "{read}");
        let write = execute(&fx, Who::Bearer(bob), name, WRITE);
        assert!(
            write.to_string().to_lowercase().contains("denied"),
            "{name}: {write}"
        );
        let define = post(
            &fx,
            Who::Bearer(bob),
            &format!("/db/{name}/api/v1/queries/define"),
            json!({"name": "q", "script": "g.v().count()"}),
        );
        // A read grant's write: the engine's 403, code 2010 (graphersal-serve 0.12).
        assert_eq!(
            define.status(),
            403,
            "{}",
            String::from_utf8_lossy(define.body())
        );
        assert_eq!(json_of(&define)["code"], 2010);
    }
    assert_eq!(person_count(&fx, "r"), before, "nothing changed");
    let info = json_of(&get(&fx, Who::Bearer(alice), "/db/r/api/info"));
    assert_eq!(
        info["read_only"], false,
        "the admin writes everywhere: {info}"
    );
    // An anonymous grant opens a database to everyone (read here), logged in or not.
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    for who in [Who::Anonymous, Who::Bearer(carol)] {
        let info = get(&fx, who, "/db/h/api/info");
        assert_eq!(info.status(), 200);
        assert_eq!(json_of(&info)["read_only"], true);
    }
    assert_eq!(get(&fx, Who::Anonymous, "/db/h/").status(), 200, "its page");
}

/// Posts one JSON-RPC message to `path` as `who` (in the MCP session `session`).
fn mcp(fx: &Fixture, who: Who<'_>, path: &str, session: Option<&str>, message: Value) -> Response {
    let mut extra = vec![("Accept", "application/json, text/event-stream")];
    if let Some(session) = session {
        extra.push(("Mcp-Session-Id", session));
    }
    send(fx, who, Method::Post, path, Some(message), &extra)
}

fn mcp_initialize(fx: &Fixture, who: Who<'_>, path: &str) -> String {
    let answer = mcp(
        fx,
        who,
        path,
        None,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "clientInfo": {"name": "t", "version": "1"}}}),
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    header(&answer, "Mcp-Session-Id").unwrap().to_string()
}

/// Calls the tool `name` with `args`: (text, isError).
fn mcp_tool(
    fx: &Fixture,
    who: Who<'_>,
    path: &str,
    session: &str,
    name: &str,
    args: Value,
) -> (String, bool) {
    let answer = mcp(
        fx,
        who,
        path,
        Some(session),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": name, "arguments": args}}),
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    let result = json_of(&answer)["result"].clone();
    (
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        result["isError"].as_bool().unwrap_or(false),
    )
}

fn mcp_tool_names(fx: &Fixture, who: Who<'_>, path: &str, session: &str) -> Vec<String> {
    let answer = mcp(
        fx,
        who,
        path,
        Some(session),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(answer.status(), 200);
    json_of(&answer)["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn mcp_lists_uses_and_calls_per_principal() {
    let fx = fixture("access-mcp");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    let session = mcp_initialize(&fx, Who::Bearer(bob), "/mcp");
    // list_graphs: only what bob may see.
    let (listing, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "list_graphs",
        json!({}),
    );
    assert!(!error, "{listing}");
    for name in ["\"w\"", "\"r\"", "\"cur\""] {
        assert!(listing.contains(name), "{name}: {listing}");
    }
    for name in ["\"h\"", "\"hid\""] {
        assert!(!listing.contains(name), "{name}: {listing}");
    }
    // use_graph / a call on a hidden graph: the unknown-name error, word for word.
    let (hidden, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "h"}),
    );
    assert!(error, "{hidden}");
    let (unknown, _) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "zz"}),
    );
    assert_eq!(hidden.replace("'h'", "'zz'"), unknown);
    let query = json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "h"});
    let (hidden, error) = mcp_tool(&fx, Who::Bearer(bob), "/mcp", &session, "gql", query);
    assert!(error, "{hidden}");
    let query = json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "zz"});
    let (unknown, _) = mcp_tool(&fx, Who::Bearer(bob), "/mcp", &session, "gql", query);
    assert_eq!(hidden.replace("'h'", "'zz'"), unknown);
    // A reader cannot write through MCP; a writer can.
    let before = person_count(&fx, "r");
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "query",
        json!({"script": WRITE, "graph": "r"}),
    );
    assert!(error || text.to_lowercase().contains("denied"), "{text}");
    assert_eq!(person_count(&fx, "r"), before);
    let before = person_count(&fx, "w");
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "query",
        json!({"script": WRITE, "graph": "w"}),
    );
    assert!(!error, "{text}");
    assert_eq!(person_count(&fx, "w"), before + 1);
    // The session is bob's: nobody else can borrow it (anonymous included: without an
    // anonymous grant `/mcp` refuses anonymous with 401, SEC M2).
    for who in [Who::Bearer(alice), Who::Anonymous, Who::Bearer(OPERATOR)] {
        let borrowed = mcp(
            &fx,
            who,
            "/mcp",
            Some(&session),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        let expected = if matches!(who, Who::Anonymous) {
            401
        } else {
            404
        };
        assert_eq!(borrowed.status(), expected);
    }
    // Anonymous MCP gets nothing without anonymous grants (401, SEC M2); wrong credentials
    // are 401.
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "clientInfo": {"name": "t", "version": "1"}}});
    assert_unauthorized(
        &mcp(&fx, Who::Anonymous, "/mcp", None, initialize),
        "anonymous mcp",
    );
    assert_unauthorized(
        &mcp(&fx, Who::Bearer("nope"), "/mcp", None, json!({})),
        "mcp",
    );
    // /db/<name>/mcp: the reader gets the reading tools, the admin all of them.
    let reader = mcp_initialize(&fx, Who::Bearer(bob), "/db/r/mcp");
    let tools = mcp_tool_names(&fx, Who::Bearer(bob), "/db/r/mcp", &reader);
    assert!(!tools.iter().any(|t| t == "set_schema"), "{tools:?}");
    let admin = mcp_initialize(&fx, Who::Bearer(alice), "/db/r/mcp");
    let tools = mcp_tool_names(&fx, Who::Bearer(alice), "/db/r/mcp", &admin);
    assert!(tools.iter().any(|t| t == "set_schema"), "{tools:?}");
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/db/r/mcp",
        &reader,
        "query",
        json!({"script": WRITE}),
    );
    assert!(error || text.to_lowercase().contains("denied"), "{text}");
    assert_eq!(person_count(&fx, "r"), before);
    // A session of /db/r/mcp is not the reader's on another principal either.
    let borrowed = mcp(
        &fx,
        Who::Bearer(alice),
        "/db/r/mcp",
        Some(&reader),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(borrowed.status(), 404);
}

#[test]
fn browser_login_and_logout() {
    let fx = fixture("access-login");
    let bob = fx.bob.as_str();
    // Wrong token, wrong method, wrong body.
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
    assert_eq!(
        post(&fx, Who::Anonymous, "/api/ui/login", json!({"secret": bob})).status(),
        400
    );
    let answer = post(&fx, Who::Anonymous, "/api/ui/login", json!({"token": bob}));
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    assert_eq!(json_of(&answer)["principal"]["id"], "bob");
    let cookie = header(&answer, "Set-Cookie").unwrap().to_string();
    assert!(
        cookie.ends_with("; HttpOnly; SameSite=Strict; Path=/"),
        "{cookie}"
    );
    assert!(!cookie.contains("Secure"), "{cookie}");
    let id = cookie
        .strip_prefix("gs_session=")
        .and_then(|rest| rest.split(';').next())
        .unwrap()
        .to_string();
    assert_eq!(id.len(), 64);
    // The cookie is bob's credentials everywhere.
    let info = json_of(&get(&fx, Who::Cookie(&id), "/api/info"));
    assert_eq!(info["principal"]["id"], "bob", "{info}");
    assert_eq!(get(&fx, Who::Cookie(&id), "/db/w/api/info").status(), 200);
    assert_eq!(get(&fx, Who::Cookie(&id), "/db/h/api/info").status(), 404);
    assert_eq!(
        get(&fx, Who::Cookie(&id), "/api/v1/admin/databases").status(),
        404
    );
    // A stale cookie does not lock the browser out of the login.
    let again = send(
        &fx,
        Who::Cookie("stale"),
        Method::Post,
        "/api/ui/login",
        Some(json!({"token": bob})),
        &[],
    );
    assert_eq!(again.status(), 200);
    // Logout ends the session and clears the cookie.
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
    let cleared = header(&out, "Set-Cookie").unwrap();
    assert!(
        cleared.starts_with("gs_session=;") && cleared.contains("Max-Age=0"),
        "{cleared}"
    );
    // The ended session: 401 with the cookie cleared; a page goes to the login page.
    let refused = get(&fx, Who::Cookie(&id), "/db/w/api/info");
    assert_unauthorized(&refused, "ended");
    assert!(
        header(&refused, "Set-Cookie")
            .unwrap()
            .contains("Max-Age=0")
    );
    let page = get(&fx, Who::Cookie(&id), "/db/w/");
    assert_eq!(page.status(), 303);
    assert_eq!(header(&page, "Location"), Some("/?next=/db/w/"));
    assert!(header(&page, "Set-Cookie").unwrap().contains("Max-Age=0"));
    let root = get(&fx, Who::Cookie(&id), "/");
    assert_eq!(root.status(), 303);
    assert_eq!(header(&root, "Location"), Some("/"));
    let out = send(
        &fx,
        Who::Cookie(&id),
        Method::Post,
        "/api/ui/logout",
        None,
        &[],
    );
    assert_eq!(json_of(&out)["logged_out"], false);
    assert_eq!(get(&fx, Who::Anonymous, "/api/ui/logout").status(), 405);
    // The login events are audited.
    let lines = fx.audit.lines();
    for needle in ["user:bob: ", "login"] {
        assert!(
            lines.iter().any(|l| l.contains(needle)),
            "{needle}: {lines:?}"
        );
    }
    assert!(
        lines.iter().filter(|l| l.starts_with("user:bob: ")).count() >= 3,
        "two logins and a logout: {lines:?}"
    );
}

#[test]
fn the_root_info_is_minimal_for_anonymous_and_names_the_principal() {
    let fx = fixture("access-info");
    let anonymous = json_of(&get(&fx, Who::Anonymous, "/api/info"));
    assert_eq!(anonymous["api"], "graphersal-database/1");
    assert_eq!(anonymous["ui_profile"]["name"], "server");
    assert_eq!(anonymous["login"], "/");
    assert_eq!(
        anonymous["principal"],
        json!({"id": "anonymous", "kind": "anonymous", "admin": false})
    );
    for key in ["upload_bytes", "mcp", "experimental"] {
        assert!(anonymous.get(key).is_none(), "{key}: {anonymous}");
    }
    // 0.5.0: the versions are shown to anonymous too (unless `show_version_to_anonymous`).
    assert_eq!(anonymous["version"], env!("CARGO_PKG_VERSION"));
    let bob = json_of(&get(&fx, Who::Bearer(&fx.bob), "/api/info"));
    assert_eq!(
        bob["principal"],
        json!({"id": "bob", "kind": "user", "admin": false})
    );
    assert!(bob["upload_bytes"].is_u64(), "{bob}");
    assert_eq!(bob["api"], "graphersal-database/1");
    let alice = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/info"));
    assert_eq!(alice["principal"]["admin"], true);
    let operator = json_of(&get(&fx, Who::Bearer(OPERATOR), "/api/info"));
    assert_eq!(
        operator["principal"],
        json!({"id": "operator", "kind": "operator", "admin": true})
    );
    // The UI files are public: the login page is one of them.
    assert_eq!(get(&fx, Who::Anonymous, "/").status(), 200);
    assert_eq!(
        get(&fx, Who::Anonymous, "/server-ui/databases-tab.js").status(),
        200
    );
    assert_eq!(get(&fx, Who::Anonymous, "/api/other").status(), 404);
}

// ---------------------------------------------------------------------------------------------
// Users and grants over the admin API (B5)
// ---------------------------------------------------------------------------------------------

/// A browser login with `token`: the session id of its cookie.
fn login(fx: &Fixture, token: &str) -> String {
    let answer = post(
        fx,
        Who::Anonymous,
        "/api/ui/login",
        json!({ "token": token }),
    );
    assert_eq!(answer.status(), 200, "login");
    header(&answer, "Set-Cookie")
        .and_then(|c| c.strip_prefix("gs_session="))
        .and_then(|rest| rest.split(';').next())
        .unwrap()
        .to_string()
}

fn delete(fx: &Fixture, who: Who<'_>, url: &str) -> Response {
    send(fx, who, Method::Delete, url, None, &[])
}

fn put(fx: &Fixture, who: Who<'_>, url: &str, body: Value) -> Response {
    send(fx, who, Method::Put, url, Some(body), &[])
}

/// [`put`] based on `revision` (`If-Match`).
fn put_if(fx: &Fixture, who: Who<'_>, url: &str, body: Value, revision: &str) -> Response {
    let tag = crate::revision::etag(revision);
    send(fx, who, Method::Put, url, Some(body), &[("If-Match", &tag)])
}

/// `response`'s JSON, asserting `status`.
fn expect(response: Response, status: u16) -> Value {
    assert_eq!(
        response.status(),
        status,
        "{}",
        String::from_utf8_lossy(response.body())
    );
    json_of(&response)
}

#[test]
fn the_users_api_is_for_admins_and_manages_users_and_grants() {
    let fx = fixture("access-users-api");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    for url in [
        "/api/v1/admin/users",
        "/api/v1/admin/users/bob",
        "/api/v1/admin/grants",
    ] {
        assert_unauthorized(&get(&fx, Who::Anonymous, url), url);
        let refused = expect(get(&fx, Who::Bearer(bob), url), 404);
        assert_eq!(refused["detail"], format!("unknown endpoint {url}"));
    }
    assert_unauthorized(
        &post(
            &fx,
            Who::Anonymous,
            "/api/v1/admin/users",
            json!({"name": "eve"}),
        ),
        "anonymous add",
    );
    expect(
        post(
            &fx,
            Who::Bearer(bob),
            "/api/v1/admin/users",
            json!({"name": "eve"}),
        ),
        404,
    );
    assert!(fx.access.file().user("eve").is_none());

    // The listing: roles, the token's last 4 characters (never a hash), the grants.
    let list = expect(get(&fx, Who::Bearer(alice), "/api/v1/admin/users"), 200);
    let row = |list: &Value, name: &str| {
        list["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name} in {list}"))
    };
    let alice_row = row(&list, "alice");
    assert_eq!(alice_row["admin"], true);
    assert_eq!(alice_row["token_last4"], alice[alice.len() - 4..]);
    assert_eq!(alice_row["has_token"], true);
    let bob_row = row(&list, "bob");
    assert_eq!(bob_row["roles"], json!([]));
    assert_eq!(
        bob_row["grants"],
        json!([
            {"database": "w", "level": "write", "kind": "database", "target": null},
            {"database": "r", "level": "read", "kind": "database", "target": null}
        ])
    );
    assert!(!list.to_string().contains(&TokenHash::of(bob).to_hex()));
    assert_eq!(list["grants"].as_array().unwrap().len(), 2, "{list}");

    // Add: the token once; it works at once.
    let dave = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users",
            json!({"name": "Dave"}),
        ),
        201,
    );
    assert_eq!(dave["name"], "dave");
    let token = dave["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    assert_eq!(dave["token_last4"], token[60..]);
    let info = expect(get(&fx, Who::Bearer(&token), "/api/info"), 200);
    assert_eq!(info["principal"]["id"], "dave");
    assert_eq!(
        get(&fx, Who::Bearer(&token), "/db/w/api/info").status(),
        404
    );
    let again = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users",
            json!({"name": "dave"}),
        ),
        409,
    );
    assert!(
        again["detail"].as_str().unwrap().contains("exists"),
        "{again}"
    );
    expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users",
            json!({"name": "anonymous"}),
        ),
        409,
    );
    expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users",
            json!({"name": "no way"}),
        ),
        400,
    );

    // Grants: a bare user name, read; unknown names are refused (an alias is granted: see
    // `a_grant_on_an_alias_*`).
    let grant = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/grants",
            json!({"subject": "dave", "database": "W", "level": "read"}),
        ),
        200,
    );
    assert_eq!(
        grant,
        json!({"subject": "user:dave", "database": "w", "level": "read", "kind": "database",
               "target": null})
    );
    assert_eq!(
        get(&fx, Who::Bearer(&token), "/db/w/api/info").status(),
        200
    );
    for (body, status) in [
        (
            json!({"subject": "dave", "database": "nope", "level": "read"}),
            404,
        ),
        (
            json!({"subject": "nobody", "database": "w", "level": "read"}),
            404,
        ),
        (
            json!({"subject": "dave", "database": "w", "level": "admin"}),
            400,
        ),
        (
            json!({"subject": "x:y", "database": "w", "level": "read"}),
            400,
        ),
    ] {
        expect(
            post(
                &fx,
                Who::Bearer(alice),
                "/api/v1/admin/grants",
                body.clone(),
            ),
            status,
        );
    }
    // Anonymous grants: everyone reaches `r`, until revoked.
    expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/grants",
            json!({"subject": "anonymous", "database": "r", "level": "read"}),
        ),
        200,
    );
    assert_eq!(get(&fx, Who::Anonymous, "/db/r/api/info").status(), 200);
    let revoked = expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/grants/anonymous/r"),
        200,
    );
    assert_eq!(
        revoked,
        json!({"subject": "anonymous", "database": "r", "revoked": true})
    );
    assert_unauthorized(&get(&fx, Who::Anonymous, "/db/r/api/info"), "revoked");
    let none = expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/grants/anonymous/r"),
        200,
    );
    assert_eq!(none["revoked"], false);
    // A percent-encoded subject.
    let revoked = expect(
        delete(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/grants/user%3Adave/w",
        ),
        200,
    );
    assert_eq!(revoked["revoked"], true, "{revoked}");
    assert_eq!(
        get(&fx, Who::Bearer(&token), "/db/w/api/info").status(),
        404
    );

    // The admin flag and roles.
    let user = expect(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users/dave/admin",
            json!({"admin": true}),
        ),
        200,
    );
    assert_eq!(user["admin"], true);
    assert_eq!(
        get(&fx, Who::Bearer(&token), "/api/v1/admin/users").status(),
        200
    );
    let user = expect(
        put(
            &fx,
            Who::Bearer(&token),
            "/api/v1/admin/users/dave/roles",
            json!({"roles": ["analyst"]}),
        ),
        200,
    );
    assert_eq!(user["roles"], json!(["analyst"]));
    assert_eq!(user["admin"], false);
    assert_eq!(
        get(&fx, Who::Bearer(&token), "/api/v1/admin/users").status(),
        404
    );
    expect(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users/nobody/admin",
            json!({"admin": true}),
        ),
        404,
    );
    expect(
        send(
            &fx,
            Who::Bearer(alice),
            Method::Patch,
            "/api/v1/admin/users/dave",
            None,
            &[],
        ),
        405,
    );

    // Every change is audited with the actor.
    let lines = fx.audit.lines();
    for wanted in [
        "user:alice: user 'dave' added",
        "user:alice: grant user:dave read on 'w'",
        "user:alice: grant of anonymous on 'r' revoked",
        "user:alice: user 'dave' roles set to [admin]",
        "user:dave: user 'dave' roles set to [analyst]",
    ] {
        assert!(
            lines.iter().any(|l| l.starts_with(wanted)),
            "{wanted}: {lines:#?}"
        );
    }
}

#[test]
fn a_token_change_or_removal_ends_browser_and_mcp_sessions() {
    let fx = fixture("access-users-sessions");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    let cookie = login(&fx, bob);
    let session = mcp_initialize(&fx, Who::Bearer(bob), "/mcp");
    assert_eq!(
        get(&fx, Who::Cookie(&cookie), "/db/w/api/info").status(),
        200
    );

    // A new token: the old token, the browser session and the MCP session end.
    let answer = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users/bob/token",
            json!({}),
        ),
        200,
    );
    assert_eq!(answer["mcp_sessions_ended"], 1, "{answer}");
    let new_token = answer["token"].as_str().unwrap().to_string();
    assert_ne!(new_token, bob);
    assert_eq!(answer["token_last4"], new_token[60..]);
    assert_unauthorized(&get(&fx, Who::Bearer(bob), "/api/info"), "old token");
    assert_eq!(
        get(&fx, Who::Cookie(&cookie), "/db/w/api/info").status(),
        401,
        "the browser session ended"
    );
    // The MCP session is gone even for bob's new token (same identity).
    let gone = mcp(
        &fx,
        Who::Bearer(&new_token),
        "/mcp",
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(
        gone.status(),
        404,
        "{}",
        String::from_utf8_lossy(gone.body())
    );

    // A revoked token: the same.
    let cookie = login(&fx, &new_token);
    let session = mcp_initialize(&fx, Who::Bearer(&new_token), "/mcp");
    let answer = expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/users/bob/token"),
        200,
    );
    assert_eq!(answer["has_token"], false);
    assert_eq!(answer["token_last4"], Value::Null);
    assert_eq!(answer["mcp_sessions_ended"], 1);
    assert_unauthorized(&get(&fx, Who::Bearer(&new_token), "/api/info"), "revoked");
    assert_eq!(get(&fx, Who::Cookie(&cookie), "/api/info").status(), 401);
    assert_eq!(
        fx.loader
            .mcp()
            .unwrap()
            .forget_sessions_of(Some("user:bob")),
        0
    );
    let _ = session;

    // A removed user: its sessions and grants go with it.
    let newest = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users/bob/token",
            json!({}),
        ),
        200,
    )["token"]
        .as_str()
        .unwrap()
        .to_string();
    let cookie = login(&fx, &newest);
    mcp_initialize(&fx, Who::Bearer(&newest), "/mcp");
    let removed = expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/users/bob"),
        200,
    );
    assert_eq!(
        removed,
        json!({"name": "bob", "removed": true, "grants_removed": 2, "mcp_sessions_ended": 1})
    );
    assert_eq!(get(&fx, Who::Cookie(&cookie), "/api/info").status(), 401);
    assert!(fx.access.file().grants().is_empty());
    expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/users/bob"),
        404,
    );
    // Other users' sessions are untouched.
    let carol = login(&fx, &fx.carol);
    assert_eq!(get(&fx, Who::Cookie(&carol), "/api/info").status(), 200);
}

#[test]
fn the_last_admin_is_never_removed_demoted_or_locked_out() {
    let fx = fixture("access-users-last-admin");
    let alice = fx.alice.as_str();
    // Two admins (init's `admin` and alice): one may go.
    expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/users/admin"),
        200,
    );
    for (method, url, body) in [
        (Method::Delete, "/api/v1/admin/users/alice", None),
        (Method::Delete, "/api/v1/admin/users/alice/token", None),
        (
            Method::Put,
            "/api/v1/admin/users/alice/admin",
            Some(json!({"admin": false})),
        ),
        (
            Method::Put,
            "/api/v1/admin/users/alice/roles",
            Some(json!({"roles": []})),
        ),
    ] {
        for who in [Who::Bearer(alice), Who::Bearer(OPERATOR)] {
            let refused = expect(send(&fx, who, method.clone(), url, body.clone(), &[]), 409);
            assert!(
                refused["detail"]
                    .as_str()
                    .unwrap()
                    .contains("'alice' is the last admin"),
                "{refused}"
            );
            assert!(
                refused["help"]
                    .as_str()
                    .unwrap()
                    .contains("POST /api/v1/admin/users/<name>/token"),
                "{refused}"
            );
        }
    }
    let file = fx.access.file();
    assert!(
        file.user("alice")
            .unwrap()
            .roles
            .contains(&"admin".to_string())
    );
    assert_eq!(file.usable_admins(), 1);
    // A new token is fine (it replaces, it does not lock out); a second admin frees alice.
    let token = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/users/alice/token",
            json!({}),
        ),
        200,
    )["token"]
        .as_str()
        .unwrap()
        .to_string();
    expect(
        put(
            &fx,
            Who::Bearer(&token),
            "/api/v1/admin/users/carol/admin",
            json!({"admin": true}),
        ),
        200,
    );
    expect(
        delete(&fx, Who::Bearer(&token), "/api/v1/admin/users/alice"),
        200,
    );
}

// ---------------------------------------------------------------------------------------------
// "My databases" (B4): `GET /api/v1/databases` and the profile per principal
// ---------------------------------------------------------------------------------------------

/// The `(name, level, alias_of)` of each row of `GET /api/v1/databases` as `who`.
fn listed(fx: &Fixture, who: Who<'_>) -> Vec<(String, String, Option<String>)> {
    let answer = expect(get(fx, who, "/api/v1/databases"), 200);
    answer["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let name = row["name"].as_str().unwrap().to_string();
            assert_eq!(row["playground"], format!("/db/{name}/"), "{row}");
            assert_eq!(row["state"], "loaded", "{row}");
            // 0.5.0: `read_only` is the database's own mode, not `level == "read"`: a
            // read-only database caps every level at `read`, so `write` means not read-only
            // (`databases_row_level_and_read_only_differ` checks both directions).
            assert!(row["read_only"].is_boolean(), "{row}");
            if row["level"] == "write" {
                assert_eq!(row["read_only"], false, "{row}");
            }
            assert!(row["description"].is_string(), "{row}");
            assert!(row.get("reason").is_none(), "no admin detail: {row}");
            (
                name,
                row["level"].as_str().unwrap().to_string(),
                row["alias_of"].as_str().map(str::to_string),
            )
        })
        .collect()
}

fn row(name: &str, level: &str, alias_of: Option<&str>) -> (String, String, Option<String>) {
    (
        name.to_string(),
        level.to_string(),
        alias_of.map(str::to_string),
    )
}

#[test]
fn my_databases_lists_only_what_the_principal_may_reach() {
    let fx = fixture("access-mine");
    // bob: `w` write, `r` read (and its alias `cur`); `h` and its alias `hid` are hidden.
    assert_eq!(
        listed(&fx, Who::Bearer(&fx.bob)),
        [
            row("cur", "read", Some("r")),
            row("r", "read", None),
            row("w", "write", None),
        ]
    );
    // The same through the browser session.
    let session = login(&fx, &fx.bob);
    assert_eq!(listed(&fx, Who::Cookie(&session)).len(), 3);
    // carol has no grant: an empty list, never a hidden name.
    assert!(listed(&fx, Who::Bearer(&fx.carol)).is_empty());
    let carol = get(&fx, Who::Bearer(&fx.carol), "/api/v1/databases");
    let text = String::from_utf8_lossy(carol.body()).into_owned();
    for hidden in ["\"h\"", "\"hid\"", "\"w\"", "\"r\""] {
        assert!(!text.contains(hidden), "{hidden} leaks: {text}");
    }
    // Anonymous is a principal: an empty list (200, not 401) until an anonymous grant opens one.
    assert!(listed(&fx, Who::Anonymous).is_empty());
    // An admin and the operator reach everything, at write.
    let all = [
        row("cur", "write", Some("r")),
        row("h", "write", None),
        row("hid", "write", Some("h")),
        row("r", "write", None),
        row("w", "write", None),
    ];
    assert_eq!(listed(&fx, Who::Bearer(&fx.alice)), all);
    assert_eq!(listed(&fx, Who::Bearer(OPERATOR)), all);
    // An anonymous grant opens `h` (and its alias) to everyone, logged in or not.
    let operator = Principal::operator();
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&operator, grant).unwrap();
    assert_eq!(
        listed(&fx, Who::Anonymous),
        [row("h", "read", None), row("hid", "read", Some("h"))]
    );
    assert_eq!(
        listed(&fx, Who::Bearer(&fx.carol)),
        [row("h", "read", None), row("hid", "read", Some("h"))]
    );
    // The level is capped by the database's mode: a read-only `w` is `read` for bob.
    fx.loader.set_read_only("w", true).unwrap();
    assert!(listed(&fx, Who::Bearer(&fx.bob)).contains(&row("w", "read", None)));
    // Wrong credentials are 401, never anonymous; a write method is 405.
    assert_unauthorized(
        &get(&fx, Who::Bearer("not-a-token"), "/api/v1/databases"),
        "wrong token",
    );
    let post = post(&fx, Who::Bearer(&fx.bob), "/api/v1/databases", json!({}));
    assert_eq!(post.status(), 405);
}

#[test]
fn the_root_profile_follows_the_principal() {
    let fx = fixture("access-profile");
    let tabs = |who| -> (Vec<String>, Value) {
        let info = expect(get(&fx, who, "/api/info"), 200);
        let profile = info["ui_profile"].clone();
        assert_eq!(profile["name"], "server");
        assert_eq!(profile["header"]["module"], "header.js");
        let ids = profile["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect();
        (ids, profile["startTab"].clone())
    };
    assert_eq!(
        tabs(Who::Anonymous),
        (vec!["login".to_string()], json!("login"))
    );
    assert_eq!(
        tabs(Who::Bearer(&fx.bob)),
        (vec!["mine".to_string()], json!("mine"))
    );
    let (admin, start) = tabs(Who::Bearer(&fx.alice));
    assert_eq!(start, "databases");
    assert!(admin.contains(&"users".to_string()), "{admin:?}");
    assert_eq!(tabs(Who::Bearer(OPERATOR)).0, admin);
    // The modules of every view are public files (the login page loads before any login).
    for module in [
        "login-tab.js",
        "mine-tab.js",
        "header.js",
        "access-api.js",
        "users-tab.js",
    ] {
        assert_eq!(
            get(&fx, Who::Anonymous, &format!("/server-ui/{module}")).status(),
            200,
            "{module}"
        );
    }
}

// B6: the modes of server.toml (`[access] enabled`, `[http] public_scheme`, `[http]
// allowed_hosts`, the login cookie's `Max-Age`).

fn modes(access_enabled: bool, secure_cookies: bool, cookie_max_age_secs: u64) -> Modes {
    Modes {
        access_enabled,
        secure_cookies,
        cookie_max_age_secs,
    }
}

#[test]
fn access_off_makes_every_request_an_admin() {
    let fx = fixture_with(
        "modes-access-off",
        Vec::new(),
        modes(false, false, super::DEFAULT_COOKIE_MAX_AGE_SECS),
    );
    let principal = |who| expect(get(&fx, who, "/api/info"), 200)["principal"].clone();
    let everyone = json!({"id": "everyone", "kind": "everyone", "admin": true});
    // No credentials, a user without the admin role, wrong credentials: `everyone`, an admin.
    for who in [
        Who::Anonymous,
        Who::Bearer(&fx.carol),
        Who::Bearer(&fx.bob),
        Who::Bearer("nope"),
        Who::Cookie("stale"),
    ] {
        assert_eq!(principal(who), everyone);
    }
    // Valid admin credentials keep their identity (the audit names them).
    assert_eq!(principal(Who::Bearer(&fx.alice))["id"], "alice");
    assert_eq!(principal(Who::Bearer(OPERATOR))["kind"], "operator");
    // The admin view of the UI, the admin API, every database read-write.
    let info = expect(get(&fx, Who::Anonymous, "/api/info"), 200);
    assert_eq!(info["ui_profile"]["startTab"], "databases", "{info}");
    assert!(info.get("upload_bytes").is_some(), "{info}");
    expect(get(&fx, Who::Anonymous, "/api/v1/admin/databases"), 200);
    expect(get(&fx, Who::Anonymous, "/api/v1/admin/users"), 200);
    for db in ["w", "r", "h", "hid"] {
        expect(get(&fx, Who::Anonymous, &format!("/db/{db}/api/info")), 200);
    }
    let before = person_count(&fx, "h");
    execute(&fx, Who::Anonymous, "h", WRITE);
    execute(&fx, Who::Bearer(&fx.carol), "h", WRITE);
    assert_eq!(person_count(&fx, "h"), before + 2);
    let listed = expect(get(&fx, Who::Anonymous, "/api/v1/databases"), 200);
    assert_eq!(listed["databases"].as_array().unwrap().len(), 5, "{listed}");
    // The audit still records, with `everyone` as the actor.
    let answer = send(
        &fx,
        Who::Anonymous,
        Method::Put,
        "/api/v1/admin/databases/w/auto-load",
        Some(json!({"auto_load": true})),
        &[],
    );
    assert_eq!(answer.status(), 200);
    let lines = fx.audit.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("everyone: ") && l.contains("auto-load")),
        "{lines:?}"
    );
    // MCP: every graph, every tool, writes allowed.
    let session = mcp_initialize(&fx, Who::Anonymous, "/mcp");
    let (listing, error) = mcp_tool(
        &fx,
        Who::Anonymous,
        "/mcp",
        &session,
        "list_graphs",
        json!({}),
    );
    assert!(!error, "{listing}");
    for name in ["\"w\"", "\"r\"", "\"h\"", "\"cur\"", "\"hid\""] {
        assert!(listing.contains(name), "{name}: {listing}");
    }
    let before = person_count(&fx, "r");
    let (text, error) = mcp_tool(
        &fx,
        Who::Anonymous,
        "/mcp",
        &session,
        "query",
        json!({"script": WRITE, "graph": "r"}),
    );
    assert!(!error, "{text}");
    assert_eq!(person_count(&fx, "r"), before + 1);
    let db = mcp_initialize(&fx, Who::Anonymous, "/db/h/mcp");
    let tools = mcp_tool_names(&fx, Who::Anonymous, "/db/h/mcp", &db);
    assert!(tools.iter().any(|t| t == "set_schema"), "{tools:?}");
    // Login still works (nobody needs it) and answers the user it logged in.
    let answer = post(
        &fx,
        Who::Anonymous,
        "/api/ui/login",
        json!({"token": fx.bob}),
    );
    assert_eq!(expect(answer, 200)["principal"]["id"], "bob");
}

#[test]
fn access_on_is_the_default_mode() {
    assert_eq!(Modes::default(), modes(true, false, 30 * 24 * 60 * 60));
    let config = crate::config::ServerConfig::default();
    assert_eq!(Modes::of(&config), Modes::default());
    let config = crate::config::ServerConfig::parse(
        "[access]\nenabled = false\n[http]\npublic_scheme = \"https\"\n\
         [sessions]\nlifetime_secs = 3600",
        std::path::Path::new("server.toml"),
    )
    .unwrap();
    assert_eq!(Modes::of(&config), modes(false, true, 3600));
}

/// The `Set-Cookie` of a login of `token` and of a logout with the cookie it set.
fn login_and_logout_cookies(fx: &Fixture, token: &str) -> (String, String) {
    let answer = post(fx, Who::Anonymous, "/api/ui/login", json!({"token": token}));
    assert_eq!(answer.status(), 200);
    let set = header(&answer, "Set-Cookie").unwrap().to_string();
    let id = set
        .strip_prefix("gs_session=")
        .and_then(|rest| rest.split(';').next())
        .unwrap()
        .to_string();
    let answer = post(fx, Who::Cookie(&id), "/api/ui/logout", json!({}));
    assert_eq!(answer.status(), 200);
    assert_eq!(json_of(&answer)["logged_out"], true);
    (set, header(&answer, "Set-Cookie").unwrap().to_string())
}

#[test]
fn the_login_cookie_is_secure_only_on_https_and_persistent() {
    // http (the default): no Secure, Max-Age 30 days (the default lifetime); the clear cookie
    // Max-Age=0.
    let fx = fixture_with("modes-http", Vec::new(), Modes::default());
    let (set, cleared) = login_and_logout_cookies(&fx, &fx.bob.clone());
    assert!(set.contains("; Max-Age=2592000;"), "{set}");
    assert!(!set.contains("Secure"), "{set}");
    assert!(cleared.starts_with("gs_session=;") && cleared.contains("; Max-Age=0;"));
    assert!(!cleared.contains("Secure"), "{cleared}");
    // A refused cookie is cleared the same way.
    let refused = get(&fx, Who::Cookie("stale"), "/api/info");
    let cleared = header(&refused, "Set-Cookie").unwrap();
    assert!(
        cleared.contains("Max-Age=0") && !cleared.contains("Secure"),
        "{cleared}"
    );
    drop(fx);
    // https: Secure on the set and the clear cookie; Max-Age = [sessions] lifetime_secs.
    let fx = fixture_with("modes-https", Vec::new(), modes(true, true, 3600));
    let (set, cleared) = login_and_logout_cookies(&fx, &fx.bob.clone());
    assert!(set.contains("; Max-Age=3600;"), "{set}");
    assert!(
        set.ends_with("; HttpOnly; SameSite=Strict; Path=/; Secure"),
        "{set}"
    );
    assert!(
        cleared.contains("; Max-Age=0;") && cleared.ends_with("; Secure"),
        "{cleared}"
    );
    let refused = get(&fx, Who::Cookie("stale"), "/api/info");
    let cleared = header(&refused, "Set-Cookie").unwrap();
    assert!(
        cleared.contains("Max-Age=0") && cleared.ends_with("; Secure"),
        "{cleared}"
    );
    let page = get(&fx, Who::Cookie("stale"), "/db/w/");
    assert_eq!(page.status(), 303);
    assert!(header(&page, "Set-Cookie").unwrap().ends_with("; Secure"));
}

/// `GET url` as the operator with `Host: host` (and `Origin: origin`).
fn get_from_host(fx: &Fixture, url: &str, host: &str, origin: Option<&str>) -> Response {
    let mut request = Request::new(Method::Get, url, std::io::Cursor::new(Vec::new()))
        .with_header("Host", host)
        .with_header("Authorization", &format!("Bearer {OPERATOR}"));
    if let Some(origin) = origin {
        request = request.with_header("Origin", origin);
    }
    fx.router.route(request)
}

#[test]
fn allowed_hosts_admit_a_proxy_name_and_refuse_others() {
    let fx = fixture_with(
        "modes-allowed-hosts",
        vec!["db.example.com".to_string()],
        Modes::default(),
    );
    for host in [
        "db.example.com",
        "db.example.com:443",
        "DB.Example.com:8080",
        HOST,
    ] {
        let answer = get_from_host(&fx, "/api/info", host, None);
        assert_eq!(answer.status(), 200, "{host}");
    }
    let answer = get_from_host(
        &fx,
        "/api/info",
        "db.example.com",
        Some("https://db.example.com"),
    );
    assert_eq!(answer.status(), 200);
    for host in [
        "other.example.com",
        "evil.db.example.com",
        "example.com:443",
    ] {
        let answer = get_from_host(&fx, "/api/info", host, None);
        assert_eq!(answer.status(), 403, "{host}");
    }
    let answer = get_from_host(
        &fx,
        "/api/info",
        "db.example.com",
        Some("https://evil.example.com"),
    );
    assert_eq!(answer.status(), 403);
    // Without allowed names the proxy name is refused (as before).
    drop(fx);
    let fx = fixture("modes-no-allowed-hosts");
    assert_eq!(
        get_from_host(&fx, "/api/info", "db.example.com", None).status(),
        403
    );
}

#[test]
fn the_import_inbox_is_listed_and_imported_by_admins_only_and_stays_inside() {
    let fx = fixture("access-inbox");
    let imports = fx.loader.registry().dir().imports();
    use graphersal::prelude::GraphExport;
    graphersal::prelude::Graph::new(TraversalGraph::tinkerpop_modern())
        .export_graphson_writer(std::fs::File::create(imports.join("people.json")).unwrap())
        .unwrap();
    std::fs::write(imports.join(".hidden.json"), "{}").unwrap();
    let outside = fx.loader.registry().dir().root().join("outside.json");
    std::fs::write(&outside, "{}").unwrap();
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());

    // Admins only: anonymous 401, a user without the admin role 404, the listing and the
    // import alike.
    assert_unauthorized(&get(&fx, Who::Anonymous, "/api/v1/admin/imports"), "list");
    assert_eq!(
        get(&fx, Who::Bearer(bob), "/api/v1/admin/imports").status(),
        404
    );
    let by_bob = post(
        &fx,
        Who::Bearer(bob),
        "/api/v1/admin/import",
        json!({"inbox": "people.json", "name": "bobs"}),
    );
    assert_eq!(by_bob.status(), 404);
    assert!(!fx.loader.registry().dir().databases().join("bobs").exists());

    // The listing.
    let listing = expect(get(&fx, Who::Bearer(alice), "/api/v1/admin/imports"), 200);
    assert_eq!(listing["dir"], imports.to_string_lossy().as_ref());
    let rows = listing["imports"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{listing}");
    assert_eq!(rows[0]["name"], "people.json");
    assert_eq!(rows[0]["kind"], "graphson");
    assert_eq!(rows[0]["directory"], false);
    assert!(rows[0]["bytes"].as_u64().unwrap() > 0);
    assert!(rows[0]["modified"].is_string());
    let refused = send(
        &fx,
        Who::Bearer(alice),
        Method::Post,
        "/api/v1/admin/imports",
        None,
        &[],
    );
    assert_eq!(refused.status(), 405);

    // An import by inbox name.
    let imported = expect(
        post(
            &fx,
            Who::Bearer(OPERATOR),
            "/api/v1/admin/import",
            json!({"inbox": "people.json", "name": "people"}),
        ),
        201,
    );
    assert_eq!(imported["name"], "people");
    assert_eq!(imported["import"]["format"], "graphson");
    assert!(
        imports.join("people.json").is_file(),
        "the inbox file stays"
    );

    // Traversal and other names that are not one inbox entry: 400; missing: 404.
    for name in [
        "../outside.json",
        "..",
        ".",
        "",
        ".hidden.json",
        "sub/people.json",
        "..\\outside.json",
        "/etc/passwd",
    ] {
        let answer = post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/import",
            json!({"inbox": name, "name": "evil"}),
        );
        assert_eq!(answer.status(), 400, "{name:?}: {:?}", json_of(&answer));
    }
    let missing = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/import",
            json!({"inbox": "nope.json", "name": "evil"}),
        ),
        404,
    );
    assert!(
        missing["help"]
            .as_str()
            .unwrap()
            .contains("GET /api/v1/admin/imports")
    );
    // Both or neither of path and inbox: 400.
    for body in [
        json!({"inbox": "people.json", "path": outside.to_str().unwrap(), "name": "evil"}),
        json!({"name": "evil"}),
    ] {
        let answer = post(&fx, Who::Bearer(alice), "/api/v1/admin/import", body);
        assert_eq!(answer.status(), 400);
    }
    // A link leading outside the inbox: not listed, refused (409).
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, imports.join("escape.json")).unwrap();
        let listing = expect(get(&fx, Who::Bearer(alice), "/api/v1/admin/imports"), 200);
        assert_eq!(listing["imports"].as_array().unwrap().len(), 1, "{listing}");
        let answer = expect(
            post(
                &fx,
                Who::Bearer(alice),
                "/api/v1/admin/import",
                json!({"inbox": "escape.json", "name": "evil"}),
            ),
            409,
        );
        assert!(
            answer["detail"]
                .as_str()
                .unwrap()
                .contains("outside imports/"),
            "{answer}"
        );
    }
    assert!(!fx.loader.registry().dir().databases().join("evil").exists());
}

// ---------------------------------------------------------------------------------------------
// Grants on aliases (round 3 B3)
// ---------------------------------------------------------------------------------------------

/// The person count of the database `name` names, asked by `who` through that name.
fn person_count_as(fx: &Fixture, who: Who<'_>, name: &str) -> i64 {
    let execution = execute(fx, who, name, r#"g.v().has_label("person").count()"#);
    execution["results"][0]
        .as_i64()
        .or_else(|| execution["results"][0]["value"].as_i64())
        .unwrap_or_else(|| panic!("no count: {execution}"))
}

/// The person count an MCP call in `session` answers (on the session's graph): the result
/// line of the answer (the first line carries the timing), and whether it is an error.
fn mcp_person_count(fx: &Fixture, who: Who<'_>, session: &str) -> (String, bool) {
    let (text, error) = mcp_tool(
        fx,
        who,
        "/mcp",
        session,
        "query",
        json!({"script": r#"g.v().has_label("person").count()"#}),
    );
    (result_line(&text), error)
}

/// The last line of a tool answer (the result, without the timing line), before the block
/// "Instructions for this database" a first call on `/mcp` gets (0.3.1).
fn result_line(text: &str) -> String {
    let text = text
        .split("\n\n--- Instructions for this database")
        .next()
        .unwrap_or_default();
    text.lines().last().unwrap_or_default().to_string()
}

#[test]
fn a_grant_on_an_alias_reaches_its_current_target_only_through_the_alias() {
    let fx = fixture("access-alias-grant");
    let (alice, carol) = (fx.alice.as_str(), fx.carol.as_str());
    // `w` gets one more person than `h`, so the two are told apart.
    execute(&fx, Who::Bearer(OPERATOR), "w", WRITE);
    let (in_h, in_w) = (person_count(&fx, "h"), person_count(&fx, "w"));
    assert_eq!(in_w, in_h + 1);
    // An admin grants carol `read` on the alias `hid` (-> `h`): taken, marked as an alias.
    let grant = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/grants",
            json!({"subject": "carol", "database": "HID", "level": "read"}),
        ),
        200,
    );
    assert_eq!(
        grant,
        json!({"subject": "user:carol", "database": "hid", "level": "read", "kind": "alias",
               "target": "h"})
    );
    // Through the alias: reachable at `read`; through the real name: the unknown-name 404,
    // byte for byte the answer of a name that does not exist.
    assert_eq!(person_count_as(&fx, Who::Bearer(carol), "hid"), in_h);
    let refused = post(
        &fx,
        Who::Bearer(carol),
        "/db/hid/api/ui/execute",
        json!({ "script": WRITE }),
    );
    let text = String::from_utf8_lossy(refused.body()).to_lowercase();
    assert!(
        refused.status() != 200 || text.contains("denied") || text.contains("read-only"),
        "a read grant does not write: {text}"
    );
    assert_eq!(person_count(&fx, "h"), in_h);
    let real = get(&fx, Who::Bearer(carol), "/db/h/api/info");
    assert_eq!(real.status(), 404);
    let unknown = get(&fx, Who::Bearer(carol), "/db/zz/api/info");
    assert_eq!(
        String::from_utf8_lossy(real.body())
            .replace("'h'", "'zz'")
            .replace("\"name\":\"h\"", "\"name\":\"zz\""),
        String::from_utf8_lossy(unknown.body())
    );
    // Anonymous has no grant on the alias: 401 as for every name.
    assert_unauthorized(&get(&fx, Who::Anonymous, "/db/hid/api/info"), "no grant");
    // "My databases": the alias only, marked, never the real database's own row.
    assert_eq!(
        listed(&fx, Who::Bearer(carol)),
        [row("hid", "read", Some("h"))]
    );
    let mine = expect(get(&fx, Who::Bearer(carol), "/api/v1/databases"), 200);
    assert_eq!(mine["databases"][0]["kind"], "alias", "{mine}");
    let bob_mine = expect(get(&fx, Who::Bearer(&fx.bob), "/api/v1/databases"), 200);
    let kinds: Vec<(&str, &str)> = bob_mine["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["name"].as_str().unwrap(), r["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [("cur", "alias"), ("r", "database"), ("w", "database")]
    );

    // MCP: list_graphs shows the alias (not the real database as a graph of its own),
    // use_graph takes the alias and refuses the real name like an unknown one.
    let session = mcp_initialize(&fx, Who::Bearer(carol), "/mcp");
    let (listing, error) = mcp_tool(
        &fx,
        Who::Bearer(carol),
        "/mcp",
        &session,
        "list_graphs",
        json!({}),
    );
    assert!(!error, "{listing}");
    assert!(listing.contains("\"name\":\"hid\""), "{listing}");
    for hidden in ["\"name\":\"h\"", "\"name\":\"w\"", "\"name\":\"r\""] {
        assert!(!listing.contains(hidden), "{hidden}: {listing}");
    }
    let (used, error) = mcp_tool(
        &fx,
        Who::Bearer(carol),
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "hid"}),
    );
    assert!(!error, "{used}");
    assert!(
        used.contains("\"graph\":\"hid\""),
        "the real name stays out: {used}"
    );
    assert!(used.contains("\"read_only\":true"), "{used}");
    let (real, error) = mcp_tool(
        &fx,
        Who::Bearer(carol),
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "h"}),
    );
    assert!(error, "{real}");
    let (unknown, _) = mcp_tool(
        &fx,
        Who::Bearer(carol),
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "zz"}),
    );
    assert_eq!(real.replace("'h'", "'zz'"), unknown);
    let (before, error) = mcp_person_count(&fx, Who::Bearer(carol), &session);
    assert!(!error, "{before}");
    let (on_h, _) = mcp_tool(
        &fx,
        Who::Bearer(alice),
        "/mcp",
        &mcp_initialize(&fx, Who::Bearer(alice), "/mcp"),
        "query",
        json!({"script": r#"g.v().has_label("person").count()"#, "graph": "h"}),
    );
    assert_eq!(before, result_line(&on_h));
    assert_eq!(before, format!("[{in_h}]"));

    // A flip moves the access at once: HTTP and the open MCP session follow the alias; the
    // old target is hidden again, the new one only through the alias.
    expect(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/aliases/hid",
            json!({"target": "w"}),
        ),
        200,
    );
    assert_eq!(person_count_as(&fx, Who::Bearer(carol), "hid"), in_w);
    assert_eq!(get(&fx, Who::Bearer(carol), "/db/w/api/info").status(), 404);
    assert_eq!(get(&fx, Who::Bearer(carol), "/db/h/api/info").status(), 404);
    let (after, error) = mcp_person_count(&fx, Who::Bearer(carol), &session);
    assert!(!error, "{after}");
    assert_eq!(after, format!("[{in_w}]"), "the session follows the flip");
    let users = expect(get(&fx, Who::Bearer(alice), "/api/v1/admin/users"), 200);
    let marked: Vec<&Value> = users["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["subject"] == "user:carol")
        .collect();
    assert_eq!(
        marked,
        [
            &json!({"subject": "user:carol", "database": "hid", "level": "read",
                 "kind": "alias", "target": "w"})
        ]
    );
    let carol_row = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "carol")
        .unwrap()
        .clone();
    assert_eq!(
        carol_row["grants"],
        json!([{"database": "hid", "level": "read", "kind": "alias", "target": "w"}])
    );
    let bob_row = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "bob")
        .unwrap()
        .clone();
    assert_eq!(bob_row["grants"][0]["kind"], "database", "{bob_row}");
    assert_eq!(bob_row["grants"][0]["target"], Value::Null, "{bob_row}");

    // A rename carries the grant (and the MCP session) to the new name.
    let renamed = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/aliases/hid/rename",
            json!({"name": "seen"}),
        ),
        200,
    );
    assert_eq!(renamed["grants_moved"], 1, "{renamed}");
    assert_eq!(person_count_as(&fx, Who::Bearer(carol), "seen"), in_w);
    assert_eq!(
        get(&fx, Who::Bearer(carol), "/db/hid/api/info").status(),
        404
    );
    let (moved, error) = mcp_person_count(&fx, Who::Bearer(carol), &session);
    assert!(!error, "{moved}");
    assert_eq!(moved, after);

    // A removal drops the grant: a later alias of that name gives carol nothing.
    let removed = expect(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/aliases/seen"),
        200,
    );
    assert_eq!(removed["grants_removed"], 1, "{removed}");
    assert_eq!(fx.access.file().grants_on("seen"), 0);
    expect(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/aliases/seen",
            json!({"target": "w"}),
        ),
        200,
    );
    assert_eq!(
        get(&fx, Who::Bearer(carol), "/db/seen/api/info").status(),
        404
    );
    assert!(listed(&fx, Who::Bearer(carol)).is_empty());
}

#[test]
fn an_alias_grant_and_a_real_grant_add_up_capped_by_the_database_mode() {
    let fx = fixture("access-alias-levels");
    let operator = Principal::operator();
    // bob: `r` read (fixture); a write grant on its alias `cur` raises it through `cur` only.
    let grant = Grant::new(Subject::parse("user:bob").unwrap(), "cur", Level::Write).unwrap();
    fx.access.grant(&operator, grant).unwrap();
    let registry = fx.loader.registry();
    let bob = fx.access.file().principal_of("bob").unwrap();
    assert_eq!(fx.access.level_in(registry, &bob, "cur"), Level::Write);
    assert_eq!(fx.access.level_in(registry, &bob, "r"), Level::Read);
    // The database's mode still caps it.
    fx.loader.set_read_only("r", true).unwrap();
    assert_eq!(fx.access.level_in(registry, &bob, "cur"), Level::Read);
    // A `*` grant reaches every database by its name and through every alias, as before.
    let carol = fx.access.file().principal_of("carol").unwrap();
    let all = Grant::new(Subject::parse("user:carol").unwrap(), "*", Level::Read).unwrap();
    fx.access.grant(&operator, all).unwrap();
    for name in ["h", "hid", "w", "cur"] {
        assert_eq!(
            fx.access.level_in(registry, &carol, name),
            Level::Read,
            "{name}"
        );
    }
    let users = expect(
        get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/grants"),
        200,
    );
    let star = users["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["database"] == "*")
        .unwrap()
        .clone();
    assert_eq!(star["kind"], "all", "{star}");
}

/// Unloads `name` through the admin API and waits until it is.
fn unload_as_admin(fx: &Fixture, name: &str) {
    expect(
        post(
            fx,
            Who::Bearer(&fx.alice),
            &format!("/api/v1/admin/databases/{name}/unload"),
            json!({}),
        ),
        200,
    );
}

/// Loads `name` through the admin API and waits until it is.
fn load_as_admin(fx: &Fixture, name: &str) {
    let answer = post(
        fx,
        Who::Bearer(&fx.alice),
        &format!("/api/v1/admin/databases/{name}/load"),
        json!({}),
    );
    assert!(
        matches!(answer.status(), 200 | 202),
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    assert_eq!(fx.loader.wait(name, WAIT).unwrap(), DbState::Loaded);
}

/// Whether `who` reaches `name` over MCP: `use_graph` succeeds and `list_graphs` names it.
fn mcp_reaches(fx: &Fixture, who: Who<'_>, name: &str) -> bool {
    let session = mcp_initialize(fx, who, "/mcp");
    let (listing, error) = mcp_tool(fx, who, "/mcp", &session, "list_graphs", json!({}));
    assert!(!error, "{listing}");
    let listed = listing.contains(&format!("\"name\":\"{name}\""));
    let (used, error) = mcp_tool(
        fx,
        who,
        "/mcp",
        &session,
        "use_graph",
        json!({"name": name}),
    );
    assert_eq!(
        listed, !error,
        "list_graphs and use_graph agree: {listing} / {used}"
    );
    !error
}

#[test]
fn deleting_a_database_drops_its_grants_and_neither_a_new_one_nor_a_restore_revives_them() {
    let fx = fixture("access-delete-grants");
    let (alice, carol) = (fx.alice.clone(), fx.carol.clone());
    expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/grants",
            json!({"subject": "carol", "database": "h", "level": "write"}),
        ),
        200,
    );
    assert_eq!(
        person_count_as(&fx, Who::Bearer(&carol), "h"),
        person_count(&fx, "h")
    );
    assert!(mcp_reaches(&fx, Who::Bearer(&carol), "h"));
    // A backup to restore later; the alias `hid` names `h`, so it goes first.
    let backup = expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/databases/h/backup",
            json!({}),
        ),
        201,
    );
    let backup = backup["backup"].as_str().unwrap().to_string();
    expect(
        delete(&fx, Who::Bearer(&alice), "/api/v1/admin/aliases/hid"),
        200,
    );
    unload_as_admin(&fx, "h");

    // The delete drops carol's grant (audited) and says so.
    let deleted = expect(
        delete(&fx, Who::Bearer(&alice), "/api/v1/admin/databases/h"),
        200,
    );
    assert_eq!(deleted["grants_removed"], 1, "{deleted}");
    assert_eq!(fx.access.file().grants_on("h"), 0);
    let lines = fx.audit.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("grant of user:carol on 'h' revoked")),
        "{lines:?}"
    );

    // A new database of that name: no leftover to remove, and carol does not reach it.
    let created = expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/databases",
            json!({"name": "h"}),
        ),
        201,
    );
    assert!(
        created.get("leftover_grants_removed").is_none(),
        "{created}"
    );
    load_as_admin(&fx, "h");
    assert_eq!(
        get(&fx, Who::Bearer(&carol), "/db/h/api/info").status(),
        404
    );
    assert!(!mcp_reaches(&fx, Who::Bearer(&carol), "h"));

    // Deleted again and restored from the old backup: the grant does not come back.
    unload_as_admin(&fx, "h");
    let deleted = expect(
        delete(&fx, Who::Bearer(&alice), "/api/v1/admin/databases/h"),
        200,
    );
    assert_eq!(deleted["grants_removed"], 0, "{deleted}");
    let restored = expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/databases/h/restore",
            json!({"backup": backup}),
        ),
        201,
    );
    assert!(
        restored.get("leftover_grants_removed").is_none(),
        "{restored}"
    );
    assert_eq!(fx.access.file().grants_on("h"), 0);
    load_as_admin(&fx, "h");
    assert_eq!(
        get(&fx, Who::Bearer(&carol), "/db/h/api/info").status(),
        404
    );
    assert!(!mcp_reaches(&fx, Who::Bearer(&carol), "h"));
    // The admin still reaches it, and it holds the backed-up data.
    assert_eq!(person_count(&fx, "h"), person_count(&fx, "r"));
}

#[test]
fn grants_left_on_a_name_are_listed_revocable_and_removed_when_the_name_is_taken() {
    let fx = fixture("access-leftover-grants");
    let (alice, carol) = (fx.alice.clone(), fx.carol.clone());
    // Grants left on names nothing holds (as an older version left them on deleted names).
    let operator = Principal::operator();
    for name in ["gone", "gone-alias", "gone-rename", "kept"] {
        let grant = Grant::new(Subject::parse("user:carol").unwrap(), name, Level::Write).unwrap();
        fx.access.grant(&operator, grant).unwrap();
    }
    // Listed as `missing`, and revocable.
    let grants = expect(get(&fx, Who::Bearer(&alice), "/api/v1/admin/grants"), 200);
    let missing: Vec<&str> = grants["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["kind"] == "missing")
        .map(|g| g["database"].as_str().unwrap())
        .collect();
    assert_eq!(missing, ["gone", "gone-alias", "gone-rename", "kept"]);
    let revoked = expect(
        delete(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/grants/user:carol/kept",
        ),
        200,
    );
    assert_eq!(revoked["revoked"], true, "{revoked}");

    // A new database takes `gone`: the grant goes first, the answer warns.
    let created = expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/databases",
            json!({"name": "gone"}),
        ),
        201,
    );
    assert_eq!(created["leftover_grants_removed"], 1, "{created}");
    assert_eq!(fx.access.file().grants_on("gone"), 0);
    load_as_admin(&fx, "gone");
    assert_eq!(
        get(&fx, Who::Bearer(&carol), "/db/gone/api/info").status(),
        404
    );
    assert!(!mcp_reaches(&fx, Who::Bearer(&carol), "gone"));

    // A new alias takes `gone-alias`: the same.
    let set = expect(
        put(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/aliases/gone-alias",
            json!({"target": "w"}),
        ),
        200,
    );
    assert_eq!(set["leftover_grants_removed"], 1, "{set}");
    assert_eq!(
        get(&fx, Who::Bearer(&carol), "/db/gone-alias/api/info").status(),
        404
    );
    // A flip of an existing alias removes nothing.
    let flipped = expect(
        put(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/aliases/gone-alias",
            json!({"target": "r"}),
        ),
        200,
    );
    assert!(
        flipped.get("leftover_grants_removed").is_none(),
        "{flipped}"
    );

    // A rename onto `gone-rename`: the leftover goes, the alias's own grants (none) move.
    let renamed = expect(
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/aliases/gone-alias/rename",
            json!({"name": "gone-rename"}),
        ),
        200,
    );
    assert_eq!(renamed["leftover_grants_removed"], 1, "{renamed}");
    assert_eq!(renamed["grants_moved"], 0, "{renamed}");
    assert_eq!(
        get(&fx, Who::Bearer(&carol), "/db/gone-rename/api/info").status(),
        404
    );
    assert!(!mcp_reaches(&fx, Who::Bearer(&carol), "gone-rename"));

    // carol has no grant left; each removal was audited.
    assert!(
        fx.access
            .file()
            .grants()
            .iter()
            .all(|g| g.subject.to_string() != "user:carol")
    );
    let lines = fx.audit.lines();
    for name in ["gone", "gone-alias", "gone-rename", "kept"] {
        let revoked = format!("grant of user:carol on '{name}' revoked");
        assert!(
            lines.iter().any(|l| l.ends_with(&revoked)),
            "{name}: {lines:?}"
        );
    }
    let _ = fx.loader.unload("gone");
}

/// Every answer says `Cache-Control: no-store` exactly once (round 3 #1: a tab shows the
/// current state on every visit, never an answer a browser kept): the root, user and admin API
/// (reads, writes, refusals, unknown routes), each database's API, the UI files, a redirect.
#[test]
fn every_answer_says_no_store_exactly_once() {
    let fx = fixture("no-store");
    let alice = fx.alice.clone();
    let bob = fx.bob.clone();
    let mut answers: Vec<(String, Response)> = Vec::new();
    for (who, url) in [
        (Who::Bearer(OPERATOR), "/api/info"),
        (Who::Anonymous, "/api/info"),
        (Who::Bearer(&bob), "/api/v1/databases"),
        (Who::Anonymous, "/api/v1/databases"),
        (Who::Bearer(&alice), "/api/v1/admin/databases"),
        (Who::Bearer(&alice), "/api/v1/admin/databases/w"),
        (Who::Bearer(&alice), "/api/v1/admin/aliases"),
        (Who::Bearer(&alice), "/api/v1/admin/users"),
        (Who::Bearer(&alice), "/api/v1/admin/grants"),
        (Who::Bearer(&alice), "/api/v1/admin/models"),
        (Who::Bearer(&alice), "/api/v1/admin/imports"),
        (Who::Bearer(&alice), "/api/v1/admin/runs"),
        (Who::Bearer(&alice), "/api/v1/admin/databases/w/backups"),
        (Who::Bearer(&alice), "/api/v1/admin/nope"),
        (Who::Bearer(&bob), "/api/v1/admin/users"),
        (Who::Anonymous, "/api/v1/admin/users"),
        (Who::Bearer(&bob), "/db/w/api/info"),
        (Who::Bearer(&bob), "/db/cur/api/info"),
        (Who::Anonymous, "/db/w/api/info"),
        (Who::Bearer(&bob), "/db/w"),
        (Who::Bearer(&bob), "/api/nope"),
        (Who::Anonymous, "/"),
        (Who::Anonymous, "/server-ui/users-tab.js"),
    ] {
        answers.push((format!("GET {url}"), get(&fx, who, url)));
    }
    answers.push((
        "POST /api/v1/admin/users".to_string(),
        post(
            &fx,
            Who::Bearer(&alice),
            "/api/v1/admin/users",
            json!({ "name": "dave" }),
        ),
    ));
    answers.push((
        "POST /api/info".to_string(),
        post(&fx, Who::Bearer(&alice), "/api/info", json!({})),
    ));
    answers.push((
        "POST /api/ui/login (wrong token)".to_string(),
        post(
            &fx,
            Who::Anonymous,
            "/api/ui/login",
            json!({ "token": "nope" }),
        ),
    ));
    answers.push((
        "PUT /db/w/ (bad credentials)".to_string(),
        send(
            &fx,
            Who::Bearer("wrong"),
            Method::Put,
            "/db/w/api/info",
            None,
            &[],
        ),
    ));
    for (what, answer) in &answers {
        let values: Vec<&str> = answer
            .headers()
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(values, ["no-store"], "{what} ({})", answer.status());
    }
    // The answers above are what the UI reads: a user added meanwhile shows on the next read.
    let users = json_of(&get(&fx, Who::Bearer(&alice), "/api/v1/admin/users"));
    assert!(users.to_string().contains("\"dave\""), "{users}");
}

/// Round 3 B6: the MCP switches of `mcp.toml` through the admin API, enforced on `/mcp` and
/// `/db/<name>/mcp`: off globally (503, sessions kept, back on), a name hidden (unknown on
/// `/mcp`, 404 on its endpoint, HTTP untouched), MCP read-only (writes refused through MCP,
/// the HTTP API with a write grant still writes), revisions (409), admins only.
#[test]
fn mcp_switches_turn_off_hide_and_force_read_only() {
    let fx = fixture("access-mcp-switches");
    let (alice, bob) = (Who::Bearer(fx.alice.as_str()), Who::Bearer(fx.bob.as_str()));
    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    assert_eq!(state["enabled"], true);
    assert_eq!(state["serving"], true);
    assert_eq!(state["endpoint_built"], true);
    assert_eq!(state["online"], true);
    let names: Vec<&str> = state["databases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["h", "r", "w", "cur", "hid"]);
    let r0 = state["revision"].as_str().unwrap().to_string();
    // Only admins see the routes.
    assert_eq!(get(&fx, bob, "/api/v1/admin/mcp").status(), 404);
    let session = mcp_initialize(&fx, bob, "/mcp");
    let mounted = mcp_initialize(&fx, alice, "/db/w/mcp");
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});

    // Off: both endpoints 503 with help, a stale revision is refused, back on: the sessions go on.
    let off = expect(
        put_if(
            &fx,
            alice,
            "/api/v1/admin/mcp",
            json!({"enabled": false}),
            &r0,
        ),
        200,
    );
    assert_eq!(off["enabled"], false);
    assert_eq!(off["serving"], false);
    let stale = expect(
        put_if(
            &fx,
            alice,
            "/api/v1/admin/mcp",
            json!({"enabled": true}),
            &r0,
        ),
        412,
    );
    assert_eq!(stale["details"]["revision"], off["revision"]);
    for (path, id, who) in [("/mcp", &session, bob), ("/db/w/mcp", &mounted, alice)] {
        let refused = mcp(&fx, who, path, Some(id), list.clone());
        assert_eq!(refused.status(), 503, "{path}");
        let body = json_of(&refused);
        assert_eq!(body["detail"], "MCP is switched off on this server");
        assert!(body["help"].as_str().unwrap().contains("mcp on"), "{body}");
    }
    let text = std::fs::read_to_string(fx.loader.registry().dir().mcp_settings_path()).unwrap();
    assert!(text.contains("enabled = false"), "{text}");
    expect(
        put(&fx, alice, "/api/v1/admin/mcp", json!({"enabled": true})),
        200,
    );
    assert_eq!(
        mcp(&fx, bob, "/mcp", Some(&session), list.clone()).status(),
        200
    );
    assert_eq!(
        mcp(&fx, alice, "/db/w/mcp", Some(&mounted), list.clone()).status(),
        200
    );

    // A hidden name: not listed, unknown on use_graph and `graph`, its endpoint 404; HTTP as before.
    let hidden = expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/W",
            json!({"exposed": false}),
        ),
        200,
    );
    assert_eq!(
        hidden["changed"],
        json!({"name": "w", "exposed": false, "read_only": false})
    );
    let (listing, _) = mcp_tool(&fx, bob, "/mcp", &session, "list_graphs", json!({}));
    assert!(!listing.contains("\"w\""), "{listing}");
    assert!(listing.contains("\"r\""), "{listing}");
    let (used, error) = mcp_tool(
        &fx,
        bob,
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "w"}),
    );
    assert!(error, "{used}");
    let (unknown, _) = mcp_tool(
        &fx,
        bob,
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "zz"}),
    );
    assert_eq!(used.replace("'w'", "'zz'"), unknown);
    let query = json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "w"});
    let (text, error) = mcp_tool(&fx, bob, "/mcp", &session, "gql", query);
    assert!(error, "{text}");
    let refused = mcp(&fx, alice, "/db/w/mcp", Some(&mounted), list.clone());
    assert_eq!(refused.status(), 404);
    assert_eq!(json_of(&refused)["detail"], "MCP is switched off for 'w'");
    let before = person_count(&fx, "w");
    execute(&fx, bob, "w", WRITE);
    assert_eq!(person_count(&fx, "w"), before + 1, "HTTP is not touched");
    // An alias hidden on its own: its database stays listed.
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/cur",
            json!({"exposed": false}),
        ),
        200,
    );
    let (listing, _) = mcp_tool(&fx, bob, "/mcp", &session, "list_graphs", json!({}));
    assert!(!listing.contains("\"cur\""), "{listing}");
    assert!(listing.contains("\"r\""), "{listing}");

    // MCP read-only: bob's write grant on w no longer writes through MCP, still over HTTP.
    let state = expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/w",
            json!({"exposed": true, "read_only": true}),
        ),
        200,
    );
    let row = state["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "w")
        .unwrap()
        .clone();
    assert_eq!(row["effective_exposed"], true);
    assert_eq!(row["effective_read_only"], true);
    let (listing, _) = mcp_tool(&fx, bob, "/mcp", &session, "list_graphs", json!({}));
    let graphs: Value = serde_json::from_str(&listing).unwrap();
    let w = graphs["graphs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["name"] == "w")
        .unwrap()
        .clone();
    assert_eq!(w["read_only"], true, "{listing}");
    let before = person_count(&fx, "w");
    let (text, error) = mcp_tool(
        &fx,
        bob,
        "/mcp",
        &session,
        "query",
        json!({"script": WRITE, "graph": "w"}),
    );
    assert!(error || text.to_lowercase().contains("denied"), "{text}");
    let bob_mounted = mcp_initialize(&fx, bob, "/db/w/mcp");
    let (text, error) = mcp_tool(
        &fx,
        bob,
        "/db/w/mcp",
        &bob_mounted,
        "query",
        json!({"script": WRITE}),
    );
    assert!(error || text.to_lowercase().contains("denied"), "{text}");
    assert_eq!(person_count(&fx, "w"), before, "MCP did not write");
    execute(&fx, bob, "w", WRITE);
    assert_eq!(
        person_count(&fx, "w"),
        before + 1,
        "the HTTP API still writes"
    );
    // Read-only on an alias narrows only the alias, also for a caller granted its database.
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/w",
            json!({"read_only": false}),
        ),
        200,
    );
    expect(
        // Offered to MCP at birth (a new alias is hidden by default: round 4 B-MCPDEF).
        put(
            &fx,
            alice,
            "/api/v1/admin/aliases/ww",
            json!({"target": "w", "mcp": true}),
        ),
        200,
    );
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/ww",
            json!({"read_only": true}),
        ),
        200,
    );
    let admin_session = mcp_initialize(&fx, alice, "/mcp");
    let (_, error) = mcp_tool(
        &fx,
        alice,
        "/mcp",
        &admin_session,
        "use_graph",
        json!({"name": "ww"}),
    );
    assert!(!error);
    let before = person_count(&fx, "w");
    let (text, error) = mcp_tool(
        &fx,
        alice,
        "/mcp",
        &admin_session,
        "query",
        json!({"script": WRITE}),
    );
    assert!(error || text.to_lowercase().contains("denied"), "{text}");
    let (text, error) = mcp_tool(
        &fx,
        alice,
        "/mcp",
        &admin_session,
        "query",
        json!({"script": WRITE, "graph": "w"}),
    );
    assert!(!error, "{text}");
    assert_eq!(person_count(&fx, "w"), before + 1);
    // A rename carries the alias's settings, a removal drops them.
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/aliases/ww/rename",
            json!({"name": "wv"}),
        ),
        200,
    );
    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    let find = |name: &str| {
        state["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .cloned()
    };
    assert_eq!(find("wv").unwrap()["read_only"], true);
    assert!(find("ww").is_none());
    expect(delete(&fx, alice, "/api/v1/admin/aliases/wv"), 200);
    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    assert!(
        !state["databases"].to_string().contains("\"wv\""),
        "{state}"
    );

    // Refusals: an unknown name, nothing to change, a stale revision of a name's change.
    let unknown = expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/nope",
            json!({"exposed": false}),
        ),
        404,
    );
    assert!(
        unknown["help"]
            .as_str()
            .unwrap()
            .contains("GET /api/v1/admin/mcp"),
        "{unknown}"
    );
    expect(
        put(&fx, alice, "/api/v1/admin/mcp/databases/w", json!({})),
        400,
    );
    expect(
        put_if(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/w",
            json!({"exposed": false}),
            &r0,
        ),
        412,
    );
    assert_eq!(get(&fx, alice, "/api/v1/admin/mcp/other").status(), 404);
    assert_eq!(
        post(&fx, alice, "/api/v1/admin/mcp", json!({})).status(),
        405
    );
}

/// Round 3 B6: the usage statistics count open sessions (by user, by database), tool calls per
/// tool, user and database, errors with the recent ones, and requests refused while off.
#[test]
fn mcp_usage_statistics_count_sessions_calls_and_errors() {
    let fx = fixture("access-mcp-usage");
    let (alice, bob) = (Who::Bearer(fx.alice.as_str()), Who::Bearer(fx.bob.as_str()));
    let session = mcp_initialize(&fx, bob, "/mcp");
    let (_, error) = mcp_tool(
        &fx,
        bob,
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "w"}),
    );
    assert!(!error);
    let (_, error) = mcp_tool(
        &fx,
        bob,
        "/mcp",
        &session,
        "use_graph",
        json!({"name": "zz"}),
    );
    assert!(error);
    let mounted = mcp_initialize(&fx, alice, "/db/w/mcp");
    let query = json!({"query": "MATCH (p:person) RETURN count(p) AS n"});
    let (text, error) = mcp_tool(&fx, alice, "/db/w/mcp", &mounted, "gql", query);
    assert!(!error, "{text}");
    expect(
        put(&fx, alice, "/api/v1/admin/mcp", json!({"enabled": false})),
        200,
    );
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    assert_eq!(mcp(&fx, bob, "/mcp", Some(&session), list).status(), 503);
    expect(
        put(&fx, alice, "/api/v1/admin/mcp", json!({"enabled": true})),
        200,
    );

    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    let usage = &state["usage"];
    assert_eq!(
        usage["calls"],
        json!({"total": 3, "errors": 1, "refused": 1})
    );
    assert_eq!(usage["sessions"]["open"], 2);
    assert_eq!(
        usage["sessions"]["by_database"],
        json!([{"database": "w", "sessions": 2}])
    );
    assert_eq!(
        usage["sessions"]["by_user"],
        json!([{"user": "alice", "sessions": 1}, {"user": "bob", "sessions": 1}])
    );
    assert_eq!(
        usage["tools"],
        json!([
            {"tool": "use_graph", "calls": 2, "errors": 1},
            {"tool": "gql", "calls": 1, "errors": 0},
        ])
    );
    assert_eq!(
        usage["users"],
        json!([
            {"user": "bob", "calls": 2, "errors": 1},
            {"user": "alice", "calls": 1, "errors": 0},
        ])
    );
    assert_eq!(
        usage["databases"],
        json!([
            {"database": "w", "calls": 2, "errors": 0},
            {"database": "zz", "calls": 1, "errors": 1},
        ])
    );
    let recent = usage["recent_errors"].as_array().unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0]["tool"], "use_graph");
    assert_eq!(recent[0]["user"], "bob");
    assert_eq!(recent[0]["database"], "zz");
    assert!(
        recent[0]["message"].as_str().unwrap().contains("zz"),
        "{recent:?}"
    );
    assert!(
        recent[0]["at"].as_str().is_some_and(is_utc_instant),
        "{recent:?}"
    );
    let w = state["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "w")
        .unwrap()
        .clone();
    assert_eq!(
        (w["sessions"].clone(), w["calls"].clone()),
        (json!(2), json!(2))
    );
    // An ended session leaves the count.
    let ended = send(
        &fx,
        bob,
        Method::Delete,
        "/mcp",
        None,
        &[("Mcp-Session-Id", session.as_str())],
    );
    assert!(ended.status() < 300, "{}", ended.status());
    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    assert_eq!(state["usage"]["sessions"]["open"], 1);
}

/// A script run on `/db/<db>/` as the operator: the answer's JSON, whatever its status.
fn run_as_operator(fx: &Fixture, db: &str, script: &str) -> Value {
    json_of(&post(
        fx,
        Who::Bearer(OPERATOR),
        &format!("/db/{db}/api/ui/execute"),
        json!({ "script": script }),
    ))
}

/// Whether the answer of [`run_as_operator`] is a refusal naming `needle`.
fn refused_with(answer: &Value, needle: &str) -> bool {
    answer["ok"] == Value::Bool(false) && answer.to_string().contains(needle)
}

/// The row of the limit `key` in a settings answer.
fn limit_row(settings: &Value, key: &str) -> Value {
    settings["limits"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("no {key}: {settings}"))
        .clone()
}

const HEAVY: &str = "let n = 0; while n < 20000 { n += 1; } n";

#[test]
fn database_settings_show_everything_and_change_with_revisions_validation_and_audit() {
    let fx = fixture("access-settings");
    let alice = Who::Bearer(&fx.alice);
    let url = "/api/v1/admin/databases/w/settings";
    let view_url = "/api/ui/admin/databases/w/settings";
    // Admins only.
    assert_eq!(get(&fx, Who::Bearer(&fx.bob), view_url).status(), 404);
    assert_unauthorized(&get(&fx, Who::Anonymous, view_url), "anonymous settings");

    // The view of `r` (alias `cur`, bob reads it).
    let view = expect(get(&fx, alice, "/api/ui/admin/databases/r/settings"), 200);
    assert_eq!(view["name"], "r");
    assert!(view.get("requested").is_none(), "{view}");
    assert_eq!(view["aliases"], json!(["cur"]));
    assert_eq!(view["layers"], json!([]));
    let db = &view["database"];
    assert_eq!(db["state"], "loaded");
    assert_eq!(db["kind"], "plain");
    assert_eq!(db["role"], "normal");
    assert_eq!(db["read_only"], false);
    assert!(db["size_bytes"].as_u64().unwrap() > 0, "{db}");
    assert!(
        db["memory_bytes"].is_u64() || db["memory_bytes"].is_null(),
        "{db}"
    );
    assert_eq!(view["limits"]["loaded"], true);
    assert_eq!(view["limits"]["reload_needed"], false);
    assert!(
        view["limits"]["applies"]
            .as_str()
            .unwrap()
            .contains("applies at once"),
        "{view}"
    );
    let keys: Vec<&str> = view["limits"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, crate::limits::QUERY_LIMIT_KEYS.to_vec());
    let row = limit_row(&view, "max_operations");
    assert_eq!(row["source"], "none");
    assert_eq!(row["override"], Value::Null);
    assert_eq!(row["in_effect"], Value::Null);
    let mcp_names: Vec<&str> = view["mcp"]["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(mcp_names, ["r", "cur"], "{view}");
    assert_eq!(view["mcp"]["serving"], true, "{view}");
    assert_eq!(
        view["grants"],
        json!([{"subject": "user:bob", "database": "r", "level": "read", "via": "database"}])
    );
    assert!(
        view["admins"].as_array().unwrap().contains(&json!("alice")),
        "{view}"
    );
    assert_eq!(view["backups"]["count"], 0);
    assert_eq!(view["backups"]["latest"], Value::Null);
    let store = &view["store"];
    assert_eq!(store["store_id"].as_str().unwrap().len(), 32, "{store}");
    assert_eq!(store["damage_policy"], "maintenance");
    assert_eq!(store["backend"], "directory");
    assert!(store["chunk_bytes"].as_u64().unwrap() > 0, "{store}");
    assert!(store["format_version"].as_u64().unwrap() > 0, "{store}");
    assert!(
        store["created_at"].as_str().unwrap().ends_with('Z'),
        "{store}"
    );
    assert_eq!(store["layer_base"], Value::Null);

    // Through the alias; a grant on the alias shows as one; a backup is counted.
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/grants",
            json!({"subject": "carol", "database": "cur", "level": "read"}),
        ),
        200,
    );
    expect(
        post(&fx, alice, "/api/v1/admin/databases/r/backup", json!({})),
        201,
    );
    let via = expect(get(&fx, alice, "/api/ui/admin/databases/cur/settings"), 200);
    assert_eq!(via["name"], "r");
    assert_eq!(via["requested"], "cur");
    assert!(
        via["grants"].as_array().unwrap().contains(
            &json!({"subject": "user:carol", "database": "cur", "level": "read", "via": "alias"})
        ),
        "{via}"
    );
    assert_eq!(via["backups"]["count"], 1);
    assert!(via["backups"]["latest"]["backup"].is_string(), "{via}");
    assert_eq!(
        get(&fx, alice, "/api/ui/admin/databases/nope/settings").status(),
        404
    );

    // ETag = the revision; a description change based on it.
    let answer = get(&fx, alice, view_url);
    let w = json_of(&answer);
    let revision = w["revision"].as_str().unwrap().to_string();
    assert_eq!(
        header(&answer, "ETag"),
        Some(crate::revision::etag(&revision).as_str())
    );
    let changed = expect(
        put_if(
            &fx,
            alice,
            url,
            json!({"description": "Acme's graph"}),
            &revision,
        ),
        200,
    );
    assert_eq!(changed["changed"], json!(["description"]));
    assert_eq!(changed["database"]["description"], "Acme's graph");
    let new_revision = changed["revision"].as_str().unwrap().to_string();
    assert_ne!(new_revision, revision);
    // The old revision is stale now: 412 with the current one, nothing changed.
    let stale = expect(
        put_if(&fx, alice, url, json!({"description": "lost"}), &revision),
        412,
    );
    assert_eq!(stale["details"]["revision"], new_revision.as_str());
    assert!(
        stale["help"].as_str().unwrap().contains("reload"),
        "{stale}"
    );
    let stale = send(
        &fx,
        alice,
        Method::Put,
        url,
        Some(json!({"auto_load": true})),
        &[("If-Match", &crate::revision::etag(&revision))],
    );
    assert_eq!(stale.status(), 412);
    let now = expect(get(&fx, alice, view_url), 200);
    assert_eq!(now["database"]["description"], "Acme's graph");
    assert_eq!(now["database"]["auto_load"], false);

    // Read-only and auto-load in one change: the loaded database is flipped at once.
    let before = person_count(&fx, "w");
    let changed = expect(
        put_if(
            &fx,
            alice,
            url,
            json!({"read_only": true, "auto_load": true}),
            &new_revision,
        ),
        200,
    );
    assert_eq!(changed["changed"], json!(["read_only", "auto_load"]));
    assert_eq!(changed["database"]["read_only"], true);
    assert_eq!(changed["database"]["auto_load"], true);
    let _ = run_as_operator(&fx, "w", WRITE);
    assert_eq!(person_count(&fx, "w"), before, "read-only at once");
    let changed = expect(put(&fx, alice, url, json!({"read_only": false})), 200);
    assert_eq!(changed["database"]["read_only"], false);
    let _ = run_as_operator(&fx, "w", WRITE);
    assert_eq!(person_count(&fx, "w"), before + 1, "writable again");

    // A limit override: written and in effect at once (S1: `Context::set_presets`).
    assert_eq!(run_as_operator(&fx, "w", HEAVY)["ok"], true);
    let changed = expect(
        put(&fx, alice, url, json!({"limits": {"max_operations": 1000}})),
        200,
    );
    assert_eq!(changed["changed"], json!(["limits.max_operations"]));
    let row = limit_row(&changed, "max_operations");
    assert_eq!(row["override"], 1000);
    assert_eq!(row["effective"], 1000);
    assert_eq!(row["source"], "database");
    assert_eq!(row["in_effect"], 1000, "applied to the loaded database");
    assert_eq!(changed["limits"]["reload_needed"], false);
    let file = fx
        .loader
        .registry()
        .dir()
        .databases()
        .join("w")
        .join("database.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("[limits.query]\nmax_operations = 1000"),
        "{text}"
    );
    assert!(
        text.contains("description = \"Acme's graph\""),
        "the other settings are kept: {text}"
    );
    let answer = run_as_operator(&fx, "w", HEAVY);
    assert!(refused_with(&answer, "operations"), "at once: {answer}");
    unload_as_admin(&fx, "w");
    let unloaded = expect(get(&fx, alice, view_url), 200);
    assert_eq!(unloaded["limits"]["loaded"], false);
    assert!(
        limit_row(&unloaded, "max_operations")
            .get("in_effect")
            .is_none()
    );
    load_as_admin(&fx, "w");
    let answer = run_as_operator(&fx, "w", HEAVY);
    assert!(refused_with(&answer, "operations"), "{answer}");
    let loaded = expect(get(&fx, alice, view_url), 200);
    assert_eq!(loaded["limits"]["reload_needed"], false);
    assert_eq!(limit_row(&loaded, "max_operations")["in_effect"], 1000);
    // Cleared: the server's default (none) applies at once.
    let changed = expect(
        put(&fx, alice, url, json!({"limits": {"max_operations": null}})),
        200,
    );
    let row = limit_row(&changed, "max_operations");
    assert_eq!(row["override"], Value::Null);
    assert_eq!(row["source"], "none");
    assert_eq!(row["in_effect"], Value::Null);
    assert_eq!(changed["limits"]["reload_needed"], false);
    assert_eq!(
        run_as_operator(&fx, "w", HEAVY)["ok"],
        true,
        "unlimited again"
    );
    assert!(
        !std::fs::read_to_string(&file).unwrap().contains("limits"),
        "the empty table is not written"
    );

    // Validation: like server.toml's parser, before anything is written.
    let revision_before = expect(get(&fx, alice, view_url), 200)["revision"].clone();
    for (body, needle) in [
        (json!({}), "nothing to change"),
        (json!({"limits": {"max_operations": -1}}), "whole number"),
        (json!({"limits": {"max_operations": 1.5}}), "whole number"),
        (json!({"limits": {"timeout_ms": "5"}}), "whole number"),
        (
            json!({"limits": {"max_traverser": 1}}),
            "unknown query limit",
        ),
        (json!({"limits": {"memory_limit": 1}}), "server.toml"),
        (json!({"description": "two\nlines"}), "one line"),
        (json!({"readonly": true}), "unknown field"),
    ] {
        let refusal = expect(put(&fx, alice, url, body.clone()), 400);
        assert!(
            refusal["detail"].as_str().unwrap().contains(needle),
            "{body}: {refusal}"
        );
    }
    assert_eq!(
        expect(get(&fx, alice, view_url), 200)["revision"],
        revision_before
    );
    // A change takes the real name; an alias names its database in the help.
    let refusal = expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/databases/cur/settings",
            json!({"description": "x"}),
        ),
        404,
    );
    assert!(
        refusal["help"]
            .as_str()
            .unwrap()
            .contains("PUT /api/v1/admin/databases/r/settings"),
        "{refusal}"
    );
    assert_eq!(
        send(&fx, alice, Method::Post, url, Some(json!({})), &[]).status(),
        405
    );

    let lines = fx.audit.lines();
    for needle in [
        "database 'w' description set to \"Acme's graph\"",
        "database 'w' read-only on",
        "database 'w' auto-load on",
        "database 'w' query limit max_operations = 1000 (applies to its new runs)",
        "database 'w' query limit max_operations cleared",
    ] {
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("user:alice: ") && l.contains(needle)),
            "{needle}: {lines:?}"
        );
    }
    assert!(
        !lines.iter().any(|l| l.contains("lost")),
        "a refused change is not audited: {lines:?}"
    );
}

#[test]
fn a_base_keeps_read_only_and_shows_its_layers_in_the_settings() {
    let fx = fixture("access-settings-base");
    let alice = Who::Bearer(&fx.alice);
    unload_as_admin(&fx, "h");
    expect(
        post(&fx, alice, "/api/v1/admin/databases/h/promote", json!({})),
        200,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases",
            json!({"name": "l1", "kind": "layer", "base": "h"}),
        ),
        201,
    );
    let base = expect(get(&fx, alice, "/api/ui/admin/databases/h/settings"), 200);
    assert_eq!(base["database"]["role"], "base");
    assert_eq!(base["layers"], json!(["l1"]));
    let refusal = expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/databases/h/settings",
            json!({"read_only": false, "description": "not written"}),
        ),
        409,
    );
    assert!(
        refusal["help"].as_str().unwrap().contains("layer over it"),
        "{refusal}"
    );
    let base = expect(get(&fx, alice, "/api/ui/admin/databases/h/settings"), 200);
    assert_eq!(base["database"]["description"], "");
    // Other settings of a base change freely.
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/databases/h/settings",
            json!({"description": "frozen", "limits": {"timeout_ms": 0}}),
        ),
        200,
    );
    let layer = expect(get(&fx, alice, "/api/ui/admin/databases/l1/settings"), 200);
    assert_eq!(layer["database"]["kind"], "layer");
    assert_eq!(layer["database"]["base"], "h");
    assert!(layer["store"]["layer_base"].is_string(), "{layer}");
}

/// S3: a database's journal durability through the settings route: written at once, in
/// effect at the next load (`reload_needed` meanwhile), checked, audited; a base refuses any
/// mode but the default; the server's default for new databases shows.
#[test]
fn database_durability_is_written_at_once_and_applies_at_the_next_load() {
    let fx = fixture("access-settings-durability");
    let alice = Who::Bearer(&fx.alice);
    let url = "/api/v1/admin/databases/w/settings";
    let view_url = "/api/ui/admin/databases/w/settings";
    let view = expect(get(&fx, alice, view_url), 200);
    assert_eq!(
        view["durability"],
        json!({
            "value": "every-commit",
            "loaded": true,
            "in_effect": "every-commit",
            "reload_needed": false,
            "applies": crate::durability::DURABILITY_APPLY_TEXT,
            "max_interval_ms": 3_600_000,
            "locked": false,
            "help": null,
        })
    );
    assert_eq!(view["server_defaults"]["durability"], "every-commit");
    // Not an admin: the route is unknown.
    assert_eq!(
        put(&fx, Who::Bearer(&fx.bob), url, json!({"durability": "os"})).status(),
        404
    );
    // A bad mode: 400 naming the modes; nothing written.
    for bad in ["never", "interval-0", "interval-3600001", "OS"] {
        let refusal = expect(put(&fx, alice, url, json!({"durability": bad})), 400);
        assert!(
            refusal["detail"].as_str().unwrap().contains("every-commit"),
            "{bad}: {refusal}"
        );
    }
    expect(put(&fx, alice, url, json!({"durability": 5})), 400);
    let file = fx
        .loader
        .registry()
        .get("w")
        .unwrap()
        .dir
        .join("database.toml");
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("durability")
    );

    // Set while loaded: written, the loaded Store keeps its mode until the next load.
    let changed = expect(
        put(&fx, alice, url, json!({"durability": "interval-250"})),
        200,
    );
    assert_eq!(changed["changed"], json!(["durability"]));
    assert_eq!(changed["durability"]["value"], "interval-250");
    assert_eq!(changed["durability"]["in_effect"], "every-commit");
    assert_eq!(changed["durability"]["reload_needed"], true);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("durability = \"interval-250\""), "{text}");
    assert!(
        fx.audit
            .lines()
            .iter()
            .any(|line| line.contains("database 'w' durability interval-250")),
        "{:?}",
        fx.audit.lines()
    );
    unload_as_admin(&fx, "w");
    let view = expect(get(&fx, alice, view_url), 200);
    assert_eq!(view["durability"]["loaded"], false);
    assert_eq!(view["durability"]["in_effect"], Value::Null);
    assert_eq!(view["durability"]["reload_needed"], false);
    load_as_admin(&fx, "w");
    let view = expect(get(&fx, alice, view_url), 200);
    assert_eq!(view["durability"]["in_effect"], "interval-250");
    assert_eq!(view["durability"]["reload_needed"], false);
    // Back to the default: the key leaves the file.
    expect(
        put(&fx, alice, url, json!({"durability": "every-commit"})),
        200,
    );
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("durability")
    );

    // A base refuses another mode (409 with help), takes the default.
    unload_as_admin(&fx, "h");
    expect(
        post(&fx, alice, "/api/v1/admin/databases/h/promote", json!({})),
        200,
    );
    let base_url = "/api/v1/admin/databases/h/settings";
    let base_view_url = "/api/ui/admin/databases/h/settings";
    let refusal = expect(put(&fx, alice, base_url, json!({"durability": "os"})), 409);
    assert!(
        refusal["detail"]
            .as_str()
            .unwrap()
            .contains("never opened for writing"),
        "{refusal}"
    );
    assert!(
        refusal["help"].as_str().unwrap().contains("layer over it"),
        "{refusal}"
    );
    expect(
        put(&fx, alice, base_url, json!({"durability": "every-commit"})),
        200,
    );
    let base = expect(get(&fx, alice, base_view_url), 200);
    assert_eq!(base["durability"]["locked"], true);
    assert!(base["durability"]["help"].is_string(), "{base}");

    // The listing names what a new database starts with.
    let list = expect(get(&fx, alice, "/api/v1/admin/databases"), 200);
    assert_eq!(list["new_databases"]["durability"], "every-commit");
}

/// The MCP state names why a database is read-only for MCP whatever its own setting: a base,
/// the database's read-only flag, an alias whose database is read-only for MCP.
#[test]
fn the_mcp_state_names_why_a_name_is_read_only_anyway() {
    let fx = fixture("access-mcp-read-only-reason");
    let alice = Who::Bearer(&fx.alice);
    unload_as_admin(&fx, "h");
    expect(
        post(&fx, alice, "/api/v1/admin/databases/h/promote", json!({})),
        200,
    );
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/r",
            json!({"read_only": true}),
        ),
        200,
    );
    let state = expect(get(&fx, alice, "/api/v1/admin/mcp"), 200);
    let row = |name: &str| {
        state["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap()
            .clone()
    };
    let h = row("h");
    assert_eq!(h["read_only"], false, "{h}");
    assert_eq!(h["effective_read_only"], true, "{h}");
    assert_eq!(h["read_only_reason"], "base", "{h}");
    assert_eq!(row("hid")["read_only_reason"], "base");
    // r: its own MCP setting, nothing forces it; its alias cur is forced by it.
    assert_eq!(row("r")["read_only_reason"], Value::Null);
    let cur = row("cur");
    assert_eq!(cur["read_only"], false, "{cur}");
    assert_eq!(cur["read_only_reason"], "database", "{cur}");
    assert_eq!(row("w")["read_only_reason"], Value::Null);
    assert_eq!(row("w")["effective_read_only"], false);
}

/// `GET /api/v1/admin/server-backup`: the operator and admin users only (anonymous `401`, other
/// users the unknown-endpoint `404`, `everyone` of a server without access control `403`: the
/// archive holds the token hashes); a ZIP download, audited.
#[test]
fn the_server_backup_download_is_for_admins_only_and_audited() {
    let fx = fixture("server-backup-access");
    assert_unauthorized(
        &get(&fx, Who::Anonymous, "/api/v1/admin/server-backup"),
        "anonymous",
    );
    for who in [Who::Bearer(&fx.bob), Who::Bearer(&fx.carol)] {
        assert_eq!(get(&fx, who, "/api/v1/admin/server-backup").status(), 404);
    }
    for who in [Who::Bearer(OPERATOR), Who::Bearer(&fx.alice)] {
        let answer = get(&fx, who, "/api/v1/admin/server-backup");
        assert_eq!(
            answer.status(),
            200,
            "{}",
            String::from_utf8_lossy(answer.body())
        );
        assert_eq!(
            header(&answer, "Content-Type"),
            Some("application/octet-stream")
        );
        let disposition = header(&answer, "Content-Disposition").unwrap_or_default();
        assert!(disposition.contains("-server-backup-"), "{disposition}");
        assert_eq!(
            header(&answer, "X-Graphersal-Server-Backup"),
            Some("config")
        );
        assert!(answer.body().starts_with(b"PK\x03\x04"));
    }
    // With the databases (all three loaded: backed up from their open Stores).
    let full = get(
        &fx,
        Who::Bearer(&fx.alice),
        "/api/v1/admin/server-backup?with_databases=1",
    );
    assert_eq!(
        full.status(),
        200,
        "{}",
        String::from_utf8_lossy(full.body())
    );
    assert_eq!(
        header(&full, "X-Graphersal-Server-Backup"),
        Some("with-databases")
    );
    assert_eq!(header(&full, "X-Graphersal-Databases"), Some("3"));
    assert_eq!(header(&full, "X-Graphersal-Skipped"), Some(""));
    assert_eq!(
        get(
            &fx,
            Who::Bearer(&fx.alice),
            "/api/v1/admin/server-backup?full=1"
        )
        .status(),
        400
    );
    assert_eq!(
        send(
            &fx,
            Who::Bearer(&fx.alice),
            Method::Post,
            "/api/v1/admin/server-backup",
            None,
            &[]
        )
        .status(),
        404
    );
    let lines = fx.audit.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("server backup (configuration only") && l.contains("alice")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("with 3 database(s)")),
        "{lines:?}"
    );

    // Without access control: `everyone` is refused, an admin's token still works.
    let open = fixture_with(
        "server-backup-access-off",
        Vec::new(),
        modes(false, false, super::DEFAULT_COOKIE_MAX_AGE_SECS),
    );
    let refused = get(&open, Who::Anonymous, "/api/v1/admin/server-backup");
    assert_eq!(refused.status(), 403);
    assert!(
        json_of(&refused)["detail"]
            .as_str()
            .unwrap()
            .contains("token hashes")
    );
    assert_eq!(
        get(
            &open,
            Who::Bearer(&open.alice),
            "/api/v1/admin/server-backup"
        )
        .status(),
        200
    );
}

// B-OPENAPI: the API descriptions over the router (crate::openapi): the server's own, each
// database's, the route coverage of the server's description, and the console's export.

/// `GET url` with the `Host` header `host` as `who`.
fn get_at(fx: &Fixture, who: Who<'_>, url: &str, host: &str) -> Response {
    let mut request = Request::new(Method::Get, url, std::io::empty()).with_header("Host", host);
    if let Who::Bearer(token) = who {
        request = request.with_header("Authorization", &format!("Bearer {token}"));
    }
    fx.router.route(request)
}

#[test]
fn the_client_description_is_public_static_and_the_release_file() {
    let fx = fixture_with(
        "openapi-client",
        vec!["db.example.com".to_string()],
        Modes::default(),
    );
    let text = crate::openapi::client_spec_text();
    for who in [
        Who::Anonymous,
        Who::Bearer("not-a-token"),
        Who::Bearer(&fx.bob),
    ] {
        let answer = get(&fx, who, "/openapi-client.json");
        assert_eq!(answer.status(), 200);
        // The same bytes for everyone, whatever the Host (no per-request `servers`).
        assert_eq!(answer.body(), text.as_bytes());
    }
    assert_eq!(
        get_at(
            &fx,
            Who::Anonymous,
            "/openapi-client.json",
            "db.example.com"
        )
        .body(),
        text.as_bytes()
    );
    let spec: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(spec["servers"][0]["url"], "{base}");
    assert_eq!(
        get_at(&fx, Who::Anonymous, "/openapi-client.json", "evil.example").status(),
        403,
        "the Host check runs first"
    );
    assert_eq!(
        send(
            &fx,
            Who::Anonymous,
            Method::Post,
            "/openapi-client.json",
            None,
            &[]
        )
        .status(),
        405
    );
}

#[test]
fn the_server_description_is_public_and_names_the_request_url() {
    let fx = fixture_with(
        "openapi-server",
        vec!["db.example.com".to_string()],
        Modes::default(),
    );
    // No credentials needed; a wrong token is not even read.
    for who in [
        Who::Anonymous,
        Who::Bearer("not-a-token"),
        Who::Bearer(&fx.bob),
    ] {
        let answer = get(&fx, who, "/openapi.json");
        assert_eq!(answer.status(), 200);
        let spec = json_of(&answer);
        crate::openapi::tests::check_structure(&spec, "served server description");
        assert_eq!(spec["servers"][0]["url"], format!("http://{HOST}"));
    }
    let spec = json_of(&get_at(
        &fx,
        Who::Anonymous,
        "/openapi.json",
        "db.example.com",
    ));
    assert_eq!(spec["servers"][0]["url"], "http://db.example.com");
    assert_eq!(
        get_at(&fx, Who::Anonymous, "/openapi.json", "evil.example").status(),
        403,
        "the Host check runs first"
    );
    assert_eq!(
        send(
            &fx,
            Who::Anonymous,
            Method::Post,
            "/openapi.json",
            None,
            &[]
        )
        .status(),
        405
    );
    // /api/info names both descriptions, for anonymous too.
    for who in [Who::Anonymous, Who::Bearer(&fx.bob), Who::Bearer(OPERATOR)] {
        let info = json_of(&get(&fx, who, "/api/info"));
        assert_eq!(info["openapi"], "/openapi.json");
        assert_eq!(info["database_openapi"], "/db/{name}/openapi.json");
    }
    // My databases names each database's description.
    let mine = json_of(&get(&fx, Who::Bearer(&fx.bob), "/api/v1/databases"));
    let rows = mine["databases"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(
            row["openapi"],
            format!("/db/{}/openapi.json", row["name"].as_str().unwrap())
        );
    }
}

#[test]
fn a_database_description_follows_the_grant_and_the_url() {
    let fx = fixture("openapi-database");
    let bob = Who::Bearer(&fx.bob);
    let spec = json_of(&get(&fx, bob, "/db/w/openapi.json"));
    crate::openapi::tests::check_structure(&spec, "served database description");
    assert_eq!(spec["servers"][0]["url"], format!("http://{HOST}/db/w"));
    assert_eq!(
        spec["security"],
        json!([{"bearerAuth": []}, {"sessionCookie": []}])
    );
    // A reader gets the same document as a writer (no filtering; writes are marked).
    let reader = json_of(&get(&fx, bob, "/db/r/openapi.json"));
    let mut a = spec.clone();
    let mut b = reader.clone();
    for doc in [&mut a, &mut b] {
        doc["servers"] = Value::Null;
        doc["info"] = Value::Null;
    }
    assert_eq!(a, b);
    // graphersal-serve 0.11.0: the management routes are in the database's admin file.
    let reader_admin = json_of(&get(&fx, bob, "/db/r/openapi-admin.json"));
    assert_eq!(
        reader_admin["paths"]["/api/v1/schema/set"]["post"]["x-graphersal-access"],
        "write"
    );
    // The alias's name stays in the URL; the other path answers the same.
    let alias = json_of(&get(&fx, bob, "/db/cur/api/v1/openapi.json"));
    assert_eq!(alias["servers"][0]["url"], format!("http://{HOST}/db/cur"));
    assert_eq!(alias["info"]["x-graphersal-database"], "cur");
    // The access layer answers as on every database route.
    assert_unauthorized(&get(&fx, Who::Anonymous, "/db/w/openapi.json"), "anonymous");
    assert_eq!(
        get(&fx, Who::Bearer(&fx.carol), "/db/w/openapi.json").status(),
        404
    );
    assert_eq!(get(&fx, bob, "/db/h/openapi.json").status(), 404);
    assert_eq!(get(&fx, bob, "/db/nope/openapi.json").status(), 404);
    assert_eq!(
        send(&fx, bob, Method::Post, "/db/w/openapi.json", None, &[]).status(),
        405
    );
    // Answered also while the database is not loaded (its other routes are 409).
    fx.loader.unload("h").unwrap();
    assert_eq!(
        get(&fx, Who::Bearer(OPERATOR), "/db/h/api/info").status(),
        409
    );
    assert_eq!(
        get(&fx, Who::Bearer(OPERATOR), "/db/h/openapi.json").status(),
        200
    );
    // An anonymous grant makes the anonymous alternative part of the document.
    let grant = Grant::new(Subject::Anonymous, "r", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    let open = json_of(&get(&fx, Who::Anonymous, "/db/r/openapi.json"));
    assert_eq!(
        open["security"],
        json!([{"bearerAuth": []}, {"sessionCookie": []}, {}])
    );
    assert_eq!(
        json_of(&get(&fx, bob, "/db/w/openapi.json"))["security"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "w has no anonymous grant"
    );
}

#[test]
fn the_descriptions_name_https_with_public_scheme_https() {
    let fx = fixture_with(
        "openapi-https",
        vec!["db.example.com".to_string()],
        modes(true, true, super::DEFAULT_COOKIE_MAX_AGE_SECS),
    );
    let server = json_of(&get_at(
        &fx,
        Who::Anonymous,
        "/openapi.json",
        "db.example.com",
    ));
    assert_eq!(server["servers"][0]["url"], "https://db.example.com");
    let db = json_of(&get_at(
        &fx,
        Who::Bearer(&fx.bob),
        "/db/cur/openapi.json",
        "db.example.com",
    ));
    assert_eq!(db["servers"][0]["url"], "https://db.example.com/db/cur");
}

#[test]
fn the_console_export_equals_the_served_descriptions() {
    let fx = fixture("openapi-console");
    let dir = fx.loader.registry().dir().clone();
    let base = format!("http://{HOST}");
    let offline = crate::openapi::offline_spec(&dir, None, Some(&base)).unwrap();
    let served = json_of(&get(&fx, Who::Anonymous, "/openapi.json"));
    assert_eq!(offline, served);
    for name in ["w", "cur"] {
        let offline = crate::openapi::offline_spec(&dir, Some(name), Some(&base)).unwrap();
        let served = json_of(&get(
            &fx,
            Who::Bearer(&fx.bob),
            &format!("/db/{name}/openapi.json"),
        ));
        assert_eq!(offline, served, "{name}");
        // Another base URL changes only `servers`.
        let mut elsewhere =
            crate::openapi::offline_spec(&dir, Some(name), Some("https://x.example")).unwrap();
        assert_eq!(
            elsewhere["servers"][0]["url"],
            format!("https://x.example/db/{name}")
        );
        elsewhere["servers"] = served["servers"].clone();
        assert_eq!(elsewhere, served, "{name}");
    }
    let unknown = crate::openapi::offline_spec(&dir, Some("nope"), None).unwrap_err();
    assert!(unknown.to_string().contains("nope"), "{unknown}");
    // Without --server: server.toml's listen address.
    let default = crate::openapi::offline_spec(&dir, None, None).unwrap();
    assert!(
        default["servers"][0]["url"]
            .as_str()
            .unwrap()
            .starts_with("http://")
    );
}

/// `source` up to its first test module (`#[cfg(test)]` before `mod` or `#[path]`; a
/// `#[cfg(test)]` function before the routes is kept).
fn without_test_modules(source: &str) -> &str {
    let end = source
        .match_indices("#[cfg(test)]")
        .map(|(at, _)| at)
        .find(|at| {
            let next = source[at + "#[cfg(test)]".len()..].trim_start();
            next.starts_with("mod ") || next.starts_with("#[path")
        })
        .unwrap_or(source.len());
    &source[..end]
}

/// The segment lists of the route arms of a route-table source (`["databases", name,
/// "clone"]`, alternatives `"a" | "b"` expanded, a binding or `..` as one `{}` segment), and
/// its one-word string literals and constants (`"server"`, `endpoint == "server-backup"`) as
/// one-segment candidates. Test modules are left out. Candidates
/// that are no route are filtered by asking the router.
fn route_candidates(source: &str) -> BTreeSet<String> {
    let source = without_test_modules(source);
    let flat: String = source.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = BTreeSet::new();
    let mut i = 0;
    while let Some(at) = flat[i..].find('[') {
        let start = i + at;
        i = start + 1;
        if !flat[start + 1..].trim_start().starts_with('"') {
            continue;
        }
        let Some(len) = flat[start..].find(']') else {
            break;
        };
        let list = &flat[start + 1..start + len];
        let mut paths = vec![String::new()];
        let mut ok = true;
        for element in list.split(',') {
            let element = element.trim();
            if element.is_empty() {
                continue;
            }
            let options: Vec<String> = if element.starts_with('"') {
                element
                    .split('|')
                    .map(|o| o.trim().trim_matches('"').to_string())
                    .collect()
            } else {
                vec!["{}".to_string()]
            };
            if options
                .iter()
                .any(|o| o != "{}" && !o.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            {
                ok = false;
                break;
            }
            paths = paths
                .iter()
                .flat_map(|p| {
                    options.iter().map(move |o| {
                        if p.is_empty() {
                            o.clone()
                        } else {
                            format!("{p}/{o}")
                        }
                    })
                })
                .collect();
        }
        if ok {
            out.extend(paths.into_iter().filter(|p| !p.is_empty()));
        }
    }
    // One-word literals: `"server"`, `endpoint == "server-backup"` (each quote tried as an
    // opening one: a quote inside a comment never hides the next literal).
    for (at, _) in flat.match_indices('"') {
        let word: String = flat[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect();
        if !word.is_empty() && flat[at + 1 + word.len()..].starts_with('"') {
            out.insert(word);
        }
    }
    out
}

/// The root paths a route-table source compares with (`"/api/info"`, constants such as
/// `LOGIN`), as candidates.
fn root_candidates(source: &str) -> BTreeSet<String> {
    let source = without_test_modules(source);
    let mut out = BTreeSet::new();
    for (at, _) in source.match_indices("\"/") {
        let path: String = source[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || matches!(c, '/' | '-' | '.' | '_'))
            .collect();
        if source[at + 1 + path.len()..].starts_with('"') {
            out.insert(path);
        }
    }
    out
}

/// Whether the router handles `method url` as a route (not `405`, not an unknown endpoint, a
/// JSON or download answer rather than a UI file).
fn handles(fx: &Fixture, method: &Method, url: &str) -> bool {
    let answer = send(fx, Who::Bearer(OPERATOR), method.clone(), url, None, &[]);
    if answer.status() == 405 {
        return false;
    }
    let kind = header(&answer, "Content-Type")
        .unwrap_or_default()
        .to_string();
    if answer.status() == 404 {
        let error = serde_json::from_slice::<Value>(answer.body())
            .ok()
            .and_then(|v| v["detail"].as_str().map(str::to_string))
            .unwrap_or_default();
        if error.starts_with("unknown") || error.starts_with("not found") || error.is_empty() {
            return false;
        }
    }
    kind.starts_with("application/json")
        || kind.starts_with("application/problem+json")
        || kind.starts_with("application/octet-stream")
}

/// `{x}` segments as `{}`.
fn normalized(path: &str) -> String {
    path.split('/')
        .map(|s| {
            if s.starts_with('{') && s.ends_with('}') {
                "{}"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn server_settings_are_for_admins_audited_and_based_on_the_files_revision() {
    let fx = fixture("access-config");
    let alice = Who::Bearer(&fx.alice);
    assert_eq!(
        get(&fx, Who::Bearer(&fx.bob), "/api/v1/admin/config").status(),
        404
    );
    assert_unauthorized(
        &get(&fx, Who::Anonymous, "/api/v1/admin/config"),
        "anonymous config",
    );
    let view = expect(get(&fx, alice, "/api/v1/admin/config"), 200);
    let revision = view["revision"].as_str().unwrap().to_string();
    // No live settings in this router (the unit fixture): nothing pending, nothing applied.
    assert_eq!(view["restart_pending"], json!([]));
    assert_eq!(view["mcp_expose_new"], json!(false));
    let changed = expect(
        put_if(
            &fx,
            alice,
            "/api/v1/admin/config",
            json!({"set": {"limits.query.timeout_ms": 250, "jobs.backup_root": "vault"}}),
            &revision,
        ),
        200,
    );
    assert_eq!(
        changed["changed"],
        json!(["limits.query.timeout_ms", "jobs.backup_root"])
    );
    assert_ne!(changed["revision"], json!(revision));
    let lines = fx.audit.lines();
    assert!(
        lines.iter().any(|l| l.starts_with("user:alice: ")
            && l.contains("server.toml: limits.query.timeout_ms = 250")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("server.toml: jobs.backup_root = \"vault\"")),
        "{lines:?}"
    );
    // The database settings see the new server default at once (read at every load).
    let settings = expect(get(&fx, alice, "/api/ui/admin/databases/w/settings"), 200);
    let row = settings["limits"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "timeout_ms")
        .unwrap()
        .clone();
    assert_eq!(
        (row["server"].clone(), row["source"].clone()),
        (json!(250), json!("server"))
    );
    // The old revision is refused, nothing changed.
    let stale = expect(
        put_if(
            &fx,
            alice,
            "/api/v1/admin/config",
            json!({"set": {"limits.query.timeout_ms": 1}}),
            &revision,
        ),
        412,
    );
    assert_eq!(stale["details"]["revision"], changed["revision"]);
    let view = expect(get(&fx, alice, "/api/v1/admin/config"), 200);
    let timeout = view["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "limits.query.timeout_ms")
        .unwrap()
        .clone();
    assert_eq!(timeout["value"], json!(250));
    expect(
        put(&fx, alice, "/api/v1/admin/config", json!({"set": {"x": 1}})),
        400,
    );
    expect(
        put(&fx, alice, "/api/v1/admin/config", json!({"sett": {}})),
        400,
    );
}

/// The vertex count of the loaded database `db`, read through its mount as `who`.
fn mounted_count(fx: &Fixture, who: Who<'_>, db: &str) -> i64 {
    let answer = execute(fx, who, db, "g.v().count().next()");
    answer["results"][0]
        .as_i64()
        .unwrap_or_else(|| panic!("a count in {answer}"))
}

#[test]
fn a_layer_reset_over_http_discards_the_changes_and_keeps_grants_aliases_and_mcp() {
    let fx = fixture("access-reset-layer");
    let alice = Who::Bearer(&fx.alice);
    // A base and a layer over it, a grant on the layer and one via an alias, MCP exposure.
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases",
            json!({"name": "b0", "role": "base"}),
        ),
        201,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases",
            json!({"name": "l0", "kind": "layer", "base": "b0", "description": "scratch"}),
        ),
        201,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases",
            json!({"name": "l9", "kind": "layer", "base": "b0"}),
        ),
        201,
    );
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/aliases/lx",
            json!({"target": "l0"}),
        ),
        200,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/grants",
            json!({"subject": "user:bob", "database": "l0", "level": "write"}),
        ),
        200,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/grants",
            json!({"subject": "user:carol", "database": "lx", "level": "read"}),
        ),
        200,
    );
    expect(
        put(
            &fx,
            alice,
            "/api/v1/admin/mcp/databases/l0",
            json!({"exposed": true}),
        ),
        200,
    );
    for db in ["l0", "l9"] {
        expect(
            post(
                &fx,
                alice,
                &format!("/api/v1/admin/databases/{db}/load"),
                json!({}),
            ),
            202,
        );
        assert_eq!(fx.loader.wait(db, WAIT).unwrap(), DbState::Loaded);
    }
    execute(&fx, Who::Bearer(&fx.bob), "l0", WRITE);
    execute(&fx, Who::Bearer(&fx.bob), "l0", WRITE);
    execute(&fx, alice, "l9", WRITE);
    assert_eq!(mounted_count(&fx, alice, "l0"), 2);
    let grants_before = expect(get(&fx, alice, "/api/v1/admin/grants"), 200)["grants"].clone();
    let mcp_row = |state: &Value, name: &str| {
        state["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mcp_before = mcp_row(&expect(get(&fx, alice, "/api/v1/admin/mcp"), 200), "l0");
    assert_eq!(mcp_before["exposed"], true, "{mcp_before}");

    // Refusals: not an admin, no confirmation, plain and base databases.
    assert_eq!(
        post(
            &fx,
            Who::Bearer(&fx.bob),
            "/api/v1/admin/databases/l0/reset-layer",
            json!({"confirm": true})
        )
        .status(),
        404
    );
    let unconfirmed = expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases/l0/reset-layer",
            json!({}),
        ),
        400,
    );
    assert!(
        unconfirmed["detail"].as_str().unwrap().contains("confirm"),
        "{unconfirmed}"
    );
    let plain = expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases/w/reset-layer",
            json!({"confirm": true}),
        ),
        409,
    );
    assert!(
        plain["detail"].as_str().unwrap().contains("not a layer"),
        "{plain}"
    );
    assert!(
        plain["help"].as_str().unwrap().contains("restore"),
        "{plain}"
    );
    let base = expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases/b0/reset-layer",
            json!({"confirm": true}),
        ),
        409,
    );
    assert!(
        base["detail"].as_str().unwrap().contains("base database"),
        "{base}"
    );
    assert!(base["help"].as_str().unwrap().contains("l0"), "{base}");
    assert_eq!(
        send(
            &fx,
            alice,
            Method::Get,
            "/api/v1/admin/databases/l0/reset-layer",
            None,
            &[]
        )
        .status(),
        405
    );

    // The reset (loaded: in place, on its open Store).
    let done = expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases/l0/reset-layer",
            json!({"confirm": true}),
        ),
        200,
    );
    assert_eq!(done["name"], "l0", "{done}");
    assert_eq!(done["base"], "b0");
    assert_eq!(done["in_place"], true);
    assert_eq!(done["state"], "loaded");
    assert_eq!(done["discarded"]["added"]["vertices"], 2);
    assert_eq!(done["jobs_kept"], 0);
    assert!(done.get("trash").is_none(), "{done}");
    assert_eq!(done["description"], "scratch");
    assert_eq!(fx.loader.wait("l0", WAIT).unwrap(), DbState::Loaded);
    assert_eq!(mounted_count(&fx, alice, "l0"), 0);
    assert_eq!(mounted_count(&fx, alice, "l9"), 1);
    // Kept: the grants (bob's on the layer, carol's via the alias), the alias, MCP.
    assert_eq!(
        expect(get(&fx, alice, "/api/v1/admin/grants"), 200)["grants"],
        grants_before
    );
    execute(&fx, Who::Bearer(&fx.bob), "l0", WRITE);
    assert_eq!(mounted_count(&fx, Who::Bearer(&fx.carol), "lx"), 1);
    assert_eq!(
        expect(get(&fx, alice, "/api/v1/admin/aliases"), 200)["aliases"]["lx"],
        "l0"
    );
    assert_eq!(
        mcp_row(&expect(get(&fx, alice, "/api/v1/admin/mcp"), 200), "l0")["exposed"],
        true
    );
    // Audited.
    let lines = fx.audit.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("layer database 'l0' reset to its base 'b0'")),
        "{lines:#?}"
    );
    for db in ["l0", "l9"] {
        let _ = fx.loader.unload(db);
    }
}

// SEC-FIX: the findings of the security review that the router fixes.

/// SEC L1: with access control off, `everyone` may not make a user or a token (it would make
/// itself an admin token and get past the shutdown and server-backup refusals); an admin's
/// own token still may, and nothing changed for the refused requests.
#[test]
fn access_off_refuses_new_users_and_tokens_to_everyone() {
    let fx = fixture_with(
        "sec-l1-access-off",
        Vec::new(),
        modes(false, false, super::DEFAULT_COOKIE_MAX_AGE_SECS),
    );
    for who in [Who::Anonymous, Who::Bearer(&fx.carol), Who::Bearer("nope")] {
        let created = post(&fx, who, "/api/v1/admin/users", json!({"name": "eve"}));
        assert_eq!(created.status(), 403, "{}", json_of(&created));
        assert!(
            json_of(&created)["detail"]
                .as_str()
                .unwrap()
                .contains("also with access control off")
        );
        for url in [
            "/api/v1/admin/users/alice/token",
            "/api/v1/admin/users/alice/token/",
        ] {
            let issued = post(&fx, who, url, json!({}));
            assert_eq!(issued.status(), 403, "{url}: {}", json_of(&issued));
        }
    }
    assert!(fx.access.file().user("eve").is_none());
    // alice's token is still the one she holds: no rotation happened.
    assert_eq!(
        expect(get(&fx, Who::Bearer(&fx.alice), "/api/info"), 200)["principal"]["id"],
        "alice"
    );
    // Reading the users stays open to everyone (access control is off), and an admin's
    // token still makes users.
    expect(get(&fx, Who::Anonymous, "/api/v1/admin/users"), 200);
    let created = post(
        &fx,
        Who::Bearer(&fx.alice),
        "/api/v1/admin/users",
        json!({"name": "eve"}),
    );
    assert_eq!(created.status(), 201, "{}", json_of(&created));
    // With access control on, an admin is not refused either.
    let on = fixture("sec-l1-access-on");
    let issued = post(
        &on,
        Who::Bearer(OPERATOR),
        "/api/v1/admin/users/bob/token",
        json!({}),
    );
    assert_eq!(issued.status(), 200, "{}", json_of(&issued));
}

/// SEC M3, the reproduced scenario: the operator's page commits under the client id
/// `victim-page-1`; bob (read grant only) reads the change feed and does not see that id, and
/// his `POST /api/cancel` with the same `X-Graphersal-Client` stops nothing; the operator's
/// own page still cancels its run.
#[test]
fn a_reader_cannot_see_or_cancel_another_identitys_runs() {
    let fx = fixture("sec-m3-cancel");
    let victim = [("X-Graphersal-Client", "victim-page-1")];
    let commit = send(
        &fx,
        Who::Bearer(OPERATOR),
        Method::Post,
        "/db/r/api/ui/execute",
        Some(json!({"script": WRITE})),
        &victim,
    );
    assert_eq!(commit.status(), 200);
    let feed = expect(get(&fx, Who::Bearer(&fx.bob), "/db/r/api/v1/changes"), 200);
    assert!(!feed.to_string().contains("victim-page-1"), "{feed}");
    let last = feed["recent"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["by"], "another identity", "{feed}");
    // The writer sees its own page id as it sent it (the playground tells its own changes).
    let own = expect(
        send(
            &fx,
            Who::Bearer(OPERATOR),
            Method::Get,
            "/db/r/api/v1/changes",
            None,
            &victim,
        ),
        200,
    );
    assert_eq!(
        own["recent"].as_array().unwrap().last().unwrap()["by"],
        "victim-page-1",
        "{own}"
    );

    // The operator's endless query, under the same client id.
    std::thread::scope(|scope| {
        let page = scope.spawn(|| {
            send(
                &fx,
                Who::Bearer(OPERATOR),
                Method::Post,
                "/db/r/api/ui/execute",
                Some(json!({"script": "let n = 0; loop { n += 1; }"})),
                &victim,
            )
        });
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let runs = expect(
                get(&fx, Who::Bearer(OPERATOR), "/api/v1/admin/databases/r/runs"),
                200,
            );
            if runs["runs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|run| run["state"] == "running")
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the run never showed");
            std::thread::sleep(Duration::from_millis(20));
        }
        // bob with the same header: his own identity, so nothing of his to cancel.
        let answer = send(
            &fx,
            Who::Bearer(&fx.bob),
            Method::Post,
            "/db/r/api/v1/cancel",
            None,
            &victim,
        );
        assert_eq!(expect(answer, 200)["cancelled"], false);
        let answer = send(
            &fx,
            Who::Bearer(&fx.bob),
            Method::Post,
            "/db/r/api/v1/cancel",
            None,
            &[],
        );
        // No shared empty key: graphersal-serve 0.12 refuses a cancel without a client id
        // (400, code 1041 invalid_run_id).
        assert_eq!(answer.status(), 400, "no shared empty key");
        assert_eq!(json_of(&answer)["code"], 1041, "no shared empty key");
        let runs = expect(
            get(&fx, Who::Bearer(OPERATOR), "/api/v1/admin/databases/r/runs"),
            200,
        );
        assert!(
            runs["runs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|run| run["state"] == "running" && run["cancelled"] == false),
            "{runs}"
        );
        // The operator's own page stops it.
        let answer = send(
            &fx,
            Who::Bearer(OPERATOR),
            Method::Post,
            "/db/r/api/v1/cancel",
            None,
            &victim,
        );
        assert_eq!(expect(answer, 200)["cancelled"], true);
        let finished = page.join().unwrap();
        assert!(
            String::from_utf8_lossy(finished.body()).contains("cancel"),
            "{}",
            String::from_utf8_lossy(finished.body())
        );
    });
}

/// SEC M2, the reproduced scenario scaled down (a table of 6 sessions, 2 per principal): a
/// flood of anonymous `initialize` requests (anonymous granted read on `h`) ends only
/// anonymous's own sessions, and bob's session lives on; bob's own new sessions end his oldest.
#[test]
fn an_initialize_flood_evicts_only_its_own_mcp_sessions() {
    let config = crate::config::ServerConfig::parse(
        "[mcp]\nmax_sessions = 6\nmax_sessions_per_identity = 2",
        std::path::Path::new("server.toml"),
    )
    .unwrap();
    let fx = fixture_configured("sec-m2-flood", Vec::new(), Modes::default(), Some(config));
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    let tools_list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let bob = mcp_initialize(&fx, Who::Bearer(&fx.bob), "/mcp");
    let mut anonymous = Vec::new();
    for i in 0..12 {
        let path = if i % 3 == 0 { "/db/h/mcp" } else { "/mcp" };
        anonymous.push((path, mcp_initialize(&fx, Who::Anonymous, path)));
    }
    let alive = |who, path: &str, session: &str| {
        mcp(&fx, who, path, Some(session), tools_list.clone()).status() == 200
    };
    assert!(
        alive(Who::Bearer(&fx.bob), "/mcp", &bob),
        "bob's session lives on"
    );
    let live: Vec<bool> = anonymous
        .iter()
        .map(|(path, id)| alive(Who::Anonymous, path, id))
        .collect();
    assert_eq!(live.iter().filter(|l| **l).count(), 2, "{live:?}");
    assert!(live[10] && live[11], "anonymous keeps its newest: {live:?}");
    // bob's own sessions over the quota: his oldest ends, his newest live.
    let second = mcp_initialize(&fx, Who::Bearer(&fx.bob), "/mcp");
    let third = mcp_initialize(&fx, Who::Bearer(&fx.bob), "/db/w/mcp");
    assert!(!alive(Who::Bearer(&fx.bob), "/mcp", &bob));
    assert!(alive(Who::Bearer(&fx.bob), "/mcp", &second));
    assert!(alive(Who::Bearer(&fx.bob), "/db/w/mcp", &third));
}

/// SEC M2 and M1: without an anonymous grant `/mcp` refuses anonymous at once (no session, no
/// body read); with one, an anonymous body is capped at 1 MiB while a user's is not.
#[test]
fn anonymous_mcp_needs_a_grant_and_sends_small_bodies() {
    let fx = fixture("sec-m2-anonymous");
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "clientInfo": {"name": "t", "version": "1"}}});
    assert_unauthorized(
        &mcp(&fx, Who::Anonymous, "/mcp", None, initialize.clone()),
        "no anonymous grant",
    );
    assert_eq!(
        fx.loader
            .mcp_control()
            .unwrap()
            .usage()
            .sessions_of(None)
            .len(),
        0
    );
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    mcp_initialize(&fx, Who::Anonymous, "/mcp");
    // A body over 1 MiB: declared or not, anonymous gets 413.
    let big = json!({"jsonrpc": "2.0", "id": 9, "method": "ping",
        "params": {"pad": "x".repeat(crate::mcp::MAX_ANONYMOUS_BODY)}});
    for path in ["/mcp", "/db/h/mcp"] {
        let answer = mcp(&fx, Who::Anonymous, path, None, big.clone());
        assert_eq!(answer.status(), 413, "{path}");
        let bytes = big.to_string().into_bytes();
        let undeclared = fx.router.route(
            Request::new(Method::Post, path, std::io::Cursor::new(bytes))
                .with_header("Host", HOST)
                .with_header("Content-Type", "application/json")
                .with_header("Accept", "application/json, text/event-stream"),
        );
        assert_eq!(undeclared.status(), 413, "{path} undeclared");
    }
    // A user's body of the same size is read (the endpoint answers it).
    let answer = mcp(&fx, Who::Bearer(&fx.bob), "/mcp", None, big);
    assert_ne!(answer.status(), 413);
}

/// SEC L6: the admin UI, a database's playground and the API answers refuse framing, plugins and
/// a changed base URL.
#[test]
fn every_page_refuses_framing() {
    let fx = fixture("sec-l6-framing");
    for (who, url) in [
        (Who::Anonymous, "/"),
        (Who::Anonymous, "/server-ui/databases-tab.js"),
        (Who::Bearer(OPERATOR), "/db/w/"),
        (Who::Bearer(OPERATOR), "/db/w/api/info"),
        (Who::Bearer(OPERATOR), "/api/v1/admin/databases"),
        (Who::Anonymous, "/api/v1/admin/databases"),
    ] {
        let answer = get(&fx, who, url);
        assert_eq!(header(&answer, "X-Frame-Options"), Some("DENY"), "{url}");
        let policy = header(&answer, "Content-Security-Policy").unwrap_or_default();
        for directive in [
            "frame-ancestors 'none'",
            "object-src 'none'",
            "base-uri 'none'",
        ] {
            assert!(policy.contains(directive), "{url}: {policy}");
        }
        let count = answer
            .headers()
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("X-Frame-Options"))
            .count();
        assert_eq!(count, 1, "{url}");
    }
}

/// S1: the model download routes are admin routes like every other (anonymous `401`, other
/// users the unknown-endpoint `404`); an admin reads the state (`null` before any download),
/// a bad repository is `400` before anything runs, a cancel without a download is `false`.
#[test]
fn the_model_download_routes_are_for_admins_only() {
    let fx = fixture("access-model-download");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    for (url, body) in [
        (
            "/api/v1/admin/models/download",
            Some(json!({"repo": "acme/tiny"})),
        ),
        ("/api/v1/admin/models/download/cancel", Some(json!({}))),
        ("/api/v1/admin/models/download", None),
    ] {
        let send_as = |who: Who<'_>| match &body {
            Some(body) => post(&fx, who, url, body.clone()),
            None => get(&fx, who, url),
        };
        assert_unauthorized(&send_as(Who::Anonymous), url);
        assert_eq!(send_as(Who::Bearer(bob)).status(), 404, "{url}");
    }
    let state = expect(
        get(&fx, Who::Bearer(alice), "/api/v1/admin/models/download"),
        200,
    );
    assert_eq!(state["download"], Value::Null, "{state}");
    let refused = post(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/models/download",
        json!({"repo": "not a repo"}),
    );
    assert_eq!(refused.status(), 400, "{}", json_of(&refused));
    assert!(
        json_of(&refused)["detail"]
            .as_str()
            .unwrap()
            .contains("not a Hugging Face repository name")
    );
    let unknown = post(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/models/download",
        json!({"repo": "acme/tiny", "endpoint": "http://evil.example"}),
    );
    assert_eq!(unknown.status(), 400, "a client never names the endpoint");
    let cancel = expect(
        post(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/models/download/cancel",
            json!({}),
        ),
        200,
    );
    assert_eq!(cancel, json!({"cancelled": false, "download": null}));
    assert_eq!(
        expect(
            get(&fx, Who::Bearer(alice), "/api/v1/admin/models/download"),
            200
        )["download"],
        Value::Null,
        "the refused request started nothing"
    );
}

// MCP profiles (MCPPROF, crate::mcp_profiles).

/// `initialize` on `path` as `who`: (session id, its `result`).
fn mcp_initialize_result(fx: &Fixture, who: Who<'_>, path: &str) -> (String, Value) {
    let answer = mcp(
        fx,
        who,
        path,
        None,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "t", "version": "1"}}}),
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    let session = header(&answer, "Mcp-Session-Id").unwrap().to_string();
    (session, json_of(&answer)["result"].clone())
}

/// The `tools/list` entries on `path` in `session` as `who`.
fn mcp_tool_list(fx: &Fixture, who: Who<'_>, path: &str, session: &str) -> Vec<Value> {
    let answer = mcp(
        fx,
        who,
        path,
        Some(session),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(
        answer.status(),
        200,
        "{}",
        String::from_utf8_lossy(answer.body())
    );
    json_of(&answer)["result"]["tools"]
        .as_array()
        .unwrap()
        .clone()
}

fn names_of(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn mcp_profiles_apply_per_name_at_once_follow_aliases_and_are_checked() {
    let fx = fixture("access-mcp-profiles");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    let open = mcp_initialize(&fx, Who::Bearer(bob), "/db/w/mcp");
    let before = names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/db/w/mcp", &open));
    assert!(before.len() > 10, "{before:?}");
    let profile = json!({
        "_comment": "w for agents",
        "server_name": "w-kb",
        "instructions": {"mode": "replace", "text": "Only the w graph."},
        "tools": {"include": ["gql", "query", "set_schema"],
                  "overrides": {"gql": {"description": "Ask w in GQL."}}},
    });
    // Admins only.
    let refused = put(
        &fx,
        Who::Bearer(bob),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": profile}),
    );
    assert_eq!(refused.status(), 404);
    let set = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": profile}),
    );
    assert_eq!(set.status(), 200, "{}", String::from_utf8_lossy(set.body()));
    let view = json_of(&set);
    assert_eq!(view["source"], "own");
    assert_eq!(view["profile"]["server_name"], "w-kb");
    assert_eq!(view["loaded"], true);
    assert!(
        fx.audit
            .lines()
            .iter()
            .any(|l| l.contains("MCP profile of 'w' set")),
        "{:?}",
        fx.audit.lines()
    );
    // At once, also in the session opened before.
    let tools = mcp_tool_list(&fx, Who::Bearer(bob), "/db/w/mcp", &open);
    assert_eq!(names_of(&tools), ["query", "gql", "set_schema"]);
    assert_eq!(
        tools.iter().find(|t| t["name"] == "gql").unwrap()["description"],
        "Ask w in GQL."
    );
    let (_, init) = mcp_initialize_result(&fx, Who::Bearer(bob), "/db/w/mcp");
    assert_eq!(init["instructions"], "Only the w graph.");
    assert_eq!(init["serverInfo"]["name"], "w-kb");
    // A tool the profile leaves out is refused; one it names runs.
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/db/w/mcp",
        &open,
        "gql",
        json!({"query": "MATCH (p:person) RETURN count(p) AS n"}),
    );
    assert!(!error, "{text}");
    let refused = mcp(
        &fx,
        Who::Bearer(bob),
        "/db/w/mcp",
        Some(&open),
        json!({"jsonrpc": "2.0",
        "id": 4, "method": "tools/call", "params": {"name": "statistics", "arguments": {}}}),
    );
    let body = String::from_utf8_lossy(refused.body()).to_string();
    assert!(
        body.contains("error") && !body.contains("\"isError\":false"),
        "{body}"
    );

    // A reader never gets the writing tool a profile names, and no error at request time.
    let put_r = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/r/profile",
        json!({"profile": profile}),
    );
    assert_eq!(put_r.status(), 200);
    assert!(
        json_of(&put_r)["warnings"][0]
            .as_str()
            .unwrap()
            .contains("set_schema"),
        "{}",
        String::from_utf8_lossy(put_r.body())
    );
    let reader = mcp_initialize(&fx, Who::Bearer(bob), "/db/r/mcp");
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/db/r/mcp", &reader)),
        ["query", "gql"]
    );
    let writer = mcp_initialize(&fx, Who::Bearer(alice), "/db/r/mcp");
    assert_eq!(
        names_of(&mcp_tool_list(
            &fx,
            Who::Bearer(alice),
            "/db/r/mcp",
            &writer
        )),
        ["query", "gql", "set_schema"]
    );
    // An alias without a profile of its own is served its database's; with one, its own.
    let alias = get(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/cur/profile",
    );
    assert_eq!(json_of(&alias)["source"], "database");
    let cur = mcp_initialize(&fx, Who::Bearer(bob), "/db/cur/mcp");
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/db/cur/mcp", &cur)),
        ["query", "gql"]
    );
    let own = json!({"tools": {"include": ["get_schema"]}});
    assert_eq!(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/cur/profile",
            json!({"profile": own})
        )
        .status(),
        200
    );
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/db/cur/mcp", &cur)),
        ["get_schema"]
    );
    // A renamed alias keeps its profile; a removed one loses it.
    let renamed = post(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/aliases/cur/rename",
        json!({"name": "now"}),
    );
    assert_eq!(
        renamed.status(),
        200,
        "{}",
        String::from_utf8_lossy(renamed.body())
    );
    let moved = get(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/now/profile",
    );
    assert_eq!(json_of(&moved)["source"], "own");
    assert_eq!(json_of(&moved)["profile"], own);
    assert_eq!(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/aliases/now").status(),
        200
    );
    assert_eq!(
        get(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/now/profile"
        )
        .status(),
        404
    );
    let again = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/aliases/now",
        json!({"target": "r"}),
    );
    assert_eq!(
        again.status(),
        200,
        "{}",
        String::from_utf8_lossy(again.body())
    );
    assert_eq!(
        json_of(&get(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/now/profile"
        ))["source"],
        "database"
    );

    // Structural mistakes are refused when saving, with graphersal-mcp's message.
    let typo = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": {"tools": {"inclde": ["gql"]}}}),
    );
    assert_eq!(typo.status(), 400);
    let error = json_of(&typo)["detail"].as_str().unwrap().to_string();
    assert!(error.contains("did you mean \"tools.include\""), "{error}");
    let file = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": {"instructions": {"mode": "replace", "file": "notes.md"}}}),
    );
    assert_eq!(file.status(), 400);
    assert_eq!(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/zz/profile",
            json!({"profile": {}})
        )
        .status(),
        404
    );
    // A stale revision is refused.
    let stale = put_if(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": {}}),
        "0000000000000000",
    );
    assert_eq!(stale.status(), 412);

    // The server default: names without a profile of their own, and /mcp for everything.
    let default =
        json!({"server_name": "acme-mcp", "tools": {"include": ["gql", "list_saved_queries"]}});
    let set = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/profile",
        json!({"profile": default}),
    );
    assert_eq!(set.status(), 200, "{}", String::from_utf8_lossy(set.body()));
    assert!(
        fx.audit
            .lines()
            .iter()
            .any(|l| l.contains("server default MCP profile set"))
    );
    let state = json_of(&get(&fx, Who::Bearer(alice), "/api/v1/admin/mcp"));
    assert_eq!(state["default_profile"], true);
    let row = |name: &str| {
        state["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap()["profile"]
            .clone()
    };
    assert_eq!(row("w"), "own");
    assert_eq!(row("h"), "default");
    let hs = mcp_initialize(&fx, Who::Bearer(alice), "/db/h/mcp");
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(alice), "/db/h/mcp", &hs)),
        ["gql", "list_saved_queries"]
    );
    let (session, init) = mcp_initialize_result(&fx, Who::Bearer(bob), "/mcp");
    assert_eq!(init["serverInfo"]["name"], "acme-mcp");
    assert!(init["instructions"].as_str().unwrap().contains("use_graph"));
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/mcp", &session)),
        ["list_graphs", "use_graph", "gql", "list_saved_queries"]
    );
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        &session,
        "gql",
        json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "w"}),
    );
    assert!(!error, "{text}");
    // A call runs under the profile of its database (0.3.1): w's own profile leaves out
    // statistics.
    let refused = mcp(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        Some(&session),
        json!({"jsonrpc": "2.0",
        "id": 4, "method": "tools/call", "params": {"name": "statistics", "arguments": {"graph": "w"}}}),
    );
    let body = String::from_utf8_lossy(refused.body()).to_string();
    assert!(
        body.contains("error") || body.contains("\"isError\":true"),
        "{body}"
    );
    // Cleared: back to the built-in profile at once.
    assert_eq!(
        delete(&fx, Who::Bearer(alice), "/api/v1/admin/mcp/profile").status(),
        200
    );
    assert!(mcp_tool_list(&fx, Who::Bearer(bob), "/mcp", &session).len() > 10);
    let cleared = delete(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
    );
    assert_eq!(json_of(&cleared)["source"], "builtin");
    assert_eq!(
        names_of(&mcp_tool_list(&fx, Who::Bearer(bob), "/db/w/mcp", &open)),
        before
    );
    assert!(
        fx.audit
            .lines()
            .iter()
            .any(|l| l.contains("MCP profile of 'w' cleared"))
    );
}

#[test]
fn saved_query_tools_of_a_profile_are_listed_run_and_previewed() {
    let fx = fixture("access-mcp-profile-queries");
    let alice = fx.alice.as_str();
    for (name, folder) in [("people", "kb"), ("deep", "kb/sub"), ("other", "misc")] {
        let script = format!(
            "g.define_query(#{{name: \"{name}\", folder: \"{folder}\", description: \"The {name}.\", \
             body: \"fn {name}() {{ g.v().has_label(\\\"person\\\").values(\\\"name\\\") }}\"}})"
        );
        execute(&fx, Who::Bearer(OPERATOR), "w", &script);
    }
    let view = json_of(&get(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
    ));
    let saved = view["saved_queries"].as_array().unwrap();
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert!(
        saved
            .iter()
            .any(|q| q["name"] == "deep" && q["folder"] == "kb/sub"),
        "{saved:?}"
    );
    let profile = json!({"tools": {"include": ["gql"]}, "saved_query_tools": {"folders": ["kb"]}});
    // The preview before saving: what an agent would see.
    let preview = post(
        &fx,
        Who::Bearer(alice),
        "/api/ui/admin/mcp/preview",
        json!({"name": "w", "profile": profile}),
    );
    assert_eq!(
        preview.status(),
        200,
        "{}",
        String::from_utf8_lossy(preview.body())
    );
    let preview = json_of(&preview);
    assert_eq!(
        names_of(preview["tools"].as_array().unwrap()),
        ["gql", "deep", "people"]
    );
    assert_eq!(preview["endpoint"], "/db/w/mcp");
    assert_eq!(preview["loaded"], true);
    assert_eq!(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/w/profile",
            json!({"profile": profile})
        )
        .status(),
        200
    );
    let session = mcp_initialize(&fx, Who::Bearer(alice), "/db/w/mcp");
    assert_eq!(
        names_of(&mcp_tool_list(
            &fx,
            Who::Bearer(alice),
            "/db/w/mcp",
            &session
        )),
        ["gql", "deep", "people"]
    );
    let (text, error) = mcp_tool(
        &fx,
        Who::Bearer(alice),
        "/db/w/mcp",
        &session,
        "people",
        json!({}),
    );
    assert!(!error && text.contains("marko"), "{text}");
    // An invalid preview profile is a 400 with the message; the built-in texts are there.
    let bad = post(
        &fx,
        Who::Bearer(alice),
        "/api/ui/admin/mcp/preview",
        json!({"profile": {"resources": ["schemaa"]}}),
    );
    assert_eq!(bad.status(), 400);
    assert!(
        json_of(&bad)["detail"]
            .as_str()
            .unwrap()
            .contains("did you mean \"schema\"")
    );
    let builtin = json_of(&get(&fx, Who::Bearer(alice), "/api/ui/admin/mcp/builtin"));
    assert_eq!(builtin["instructions"], graphersal_mcp::instructions());
    // A reader's preview of a read-only name.
    let reader = json_of(&post(
        &fx,
        Who::Bearer(alice),
        "/api/ui/admin/mcp/preview",
        json!({"name": "r", "level": "read", "profile": {"tools": {"include": ["gql", "set_schema"]}}}),
    ));
    assert_eq!(names_of(reader["tools"].as_array().unwrap()), ["gql"]);
    assert_eq!(reader["read_only"], true);
}

/// The knowledge-base configuration of the graphersal CLI (`--mcp-config FILE` with an
/// instructions file beside it) imports cleanly and gives the same `initialize` and
/// `tools/list` as graphersal-mcp serving that configuration itself (what the CLI dev server
/// does), on a synthetic graph with saved queries in folders like the knowledge base's.
#[test]
fn a_cli_mcp_config_imports_and_answers_as_graphersal_mcp_does() {
    let fx = fixture("access-mcp-profile-cli");
    let alice = fx.alice.as_str();
    for (name, folder) in [
        ("recall", "kb"),
        ("symbol", "kb"),
        ("outline", "kb/code"),
        ("memories", "memory"),
        ("sessions", "memory"),
        ("maintenance", "admin"),
    ] {
        let script = format!(
            "g.define_query(#{{name: \"{name}\", folder: \"{folder}\", description: \"Finds {name}.\", \
             params: #{{text: #{{schema: #{{type: \"string\"}}, default: \"\"}}}}, \
             body: \"fn {name}(text) {{ g.v().has_label(\\\"person\\\").values(\\\"name\\\") }}\"}})"
        );
        execute(&fx, Who::Bearer(OPERATOR), "w", &script);
    }
    let temp = TempDir::new("access-mcp-profile-cli-files");
    let config_text = r#"{
  "_comment": "Profile of a knowledge-base server: only the saved queries of folders kb and memory",
  "server_name": "graphersal-kb",
  "instructions": { "mode": "replace", "file": "mcp-instructions.md" },
  "descriptions": "short",
  "tools": { "include": ["gql", "query", "get_schema", "run_saved_query"] },
  "saved_query_tools": { "folders": ["kb", "memory"], "paging_params": false },
  "resources": ["schema", "saved-queries", "gql-reference", "dsl-reference"]
}"#;
    let instructions = "kb: the knowledge graph of a repository.\n\nProject (folder kb):\n- recall(text)\n\nMemory (folder memory):\n- memories(text)\n";
    std::fs::write(temp.path().join("mcp-config.json"), config_text).unwrap();
    std::fs::write(temp.path().join("mcp-instructions.md"), instructions).unwrap();
    let profile = crate::console::read_mcp_profile(&temp.path().join("mcp-config.json")).unwrap();
    assert_eq!(profile["instructions"]["text"], instructions);
    let set = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/mcp/databases/w/profile",
        json!({"profile": profile}),
    );
    assert_eq!(set.status(), 200, "{}", String::from_utf8_lossy(set.body()));
    assert!(
        json_of(&set)["warnings"].as_array().unwrap().is_empty(),
        "{}",
        String::from_utf8_lossy(set.body())
    );

    // What the server answers on /db/w/mcp.
    let (session, served_init) = mcp_initialize_result(&fx, Who::Bearer(alice), "/db/w/mcp");
    let served_tools = mcp_tool_list(&fx, Who::Bearer(alice), "/db/w/mcp", &session);
    let resources = mcp(
        &fx,
        Who::Bearer(alice),
        "/db/w/mcp",
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}),
    );
    let served_resources = json_of(&resources)["result"]["resources"].clone();

    // What graphersal-mcp answers with the CLI's reading of the same file, on the same graph.
    let dir = temp.path().to_path_buf();
    let config = graphersal_mcp::McpConfig::parse(config_text, &mut |file| {
        std::fs::read_to_string(dir.join(file)).map_err(|err| err.to_string())
    })
    .unwrap();
    let cli = graphersal_mcp::Mcp::new(false, None, false).with_config(config);
    let context = fx.loader.context("w").unwrap();
    let ask = |id: u64, method: &str, params: Value, session: Option<&str>| {
        let body =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let mut request = graphersal_mcp::McpRequest::new("POST", body.as_bytes())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        let answer = cli.handle(context.as_ref(), request);
        let session = answer.header("Mcp-Session-Id").map(str::to_string);
        (
            session,
            serde_json::from_slice::<Value>(answer.body()).unwrap()["result"].clone(),
        )
    };
    let (cli_session, cli_init) = ask(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18",
        "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        None,
    );
    let (_, cli_tools) = ask(2, "tools/list", json!({}), cli_session.as_deref());
    let (_, cli_resources) = ask(3, "resources/list", json!({}), cli_session.as_deref());

    assert_eq!(served_init, cli_init);
    assert_eq!(served_init["instructions"], instructions.trim());
    assert_eq!(served_init["serverInfo"]["name"], "graphersal-kb");
    assert_eq!(Value::Array(served_tools.clone()), cli_tools["tools"]);
    assert_eq!(served_resources, cli_resources["resources"]);
    assert_eq!(
        names_of(&served_tools),
        [
            "query",
            "gql",
            "run_saved_query",
            "get_schema",
            "memories",
            "outline",
            "recall",
            "sessions",
            "symbol"
        ]
    );
}

// Per-database guidance on /mcp (MCPDB, crate::mcp_guidance).

/// The block "Instructions for this database" at the end of a tool answer, if any.
fn guidance_of(text: &str) -> Option<String> {
    text.find("--- Instructions for this database")
        .map(|at| text[at..].to_string())
}

/// Calls `name` with `args` on `/mcp` in `session` as `who`: (text, isError).
fn directory_tool(
    fx: &Fixture,
    who: Who<'_>,
    session: &str,
    name: &str,
    args: Value,
) -> (String, bool) {
    mcp_tool(fx, who, "/mcp", session, name, args)
}

/// Defines the saved query `name` in `folder` of the database `db`.
fn define_saved_query(fx: &Fixture, db: &str, name: &str, folder: &str, description: &str) {
    let script = format!(
        "g.define_query(#{{name: \"{name}\", folder: \"{folder}\", description: \"{description}\", \
         params: #{{text: #{{schema: #{{type: \"string\"}}}}}}, \
         body: \"fn {name}(text) {{ g.v().has_label(\\\"person\\\").values(\\\"name\\\") }}\"}})"
    );
    execute(fx, Who::Bearer(OPERATOR), db, &script);
}

#[test]
fn mcp_directory_gives_each_databases_guidance_after_use_graph() {
    let fx = fixture("access-mcp-guidance");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    define_saved_query(&fx, "w", "people", "kb", "The people.");
    define_saved_query(&fx, "w", "deep", "kb/sub", "Deeper people.");
    define_saved_query(&fx, "w", "other", "misc", "Not offered.");
    for (name, profile) in [
        (
            "w",
            json!({
                "instructions": {"mode": "append", "text": "W holds the people graph."},
                "tools": {"include": ["gql", "query", "set_schema", "list_saved_queries", "run_saved_query"]},
                "saved_query_tools": {"folders": ["kb"]},
            }),
        ),
        (
            "r",
            json!({
                "instructions": {"mode": "replace", "text": "R is for reading."},
                "tools": {"include": ["gql", "set_schema"]},
            }),
        ),
    ] {
        let set = put(
            &fx,
            Who::Bearer(alice),
            &format!("/api/v1/admin/mcp/databases/{name}/profile"),
            json!({ "profile": profile }),
        );
        assert_eq!(set.status(), 200, "{}", String::from_utf8_lossy(set.body()));
    }
    let session = mcp_initialize(&fx, Who::Bearer(bob), "/mcp");

    // list_graphs marks the names with a profile of their own (an alias: its database's).
    let (text, error) = directory_tool(&fx, Who::Bearer(bob), &session, "list_graphs", json!({}));
    assert!(!error, "{text}");
    let listing: Value = serde_json::from_str(&text).unwrap();
    let marked = |name: &str| {
        listing["graphs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == name)
            .unwrap()
            .get("has_instructions")
            .cloned()
    };
    assert_eq!(marked("w"), Some(json!(true)));
    assert_eq!(marked("r"), Some(json!(true)));
    assert_eq!(marked("cur"), Some(json!(true)), "{text}");
    assert!(
        text.starts_with("{\"graphs\":[{\"name\":"),
        "graphersal-mcp's key order: {text}"
    );

    // use_graph: a writer's block (instructions, tools, the profile's saved queries).
    let (text, error) = directory_tool(
        &fx,
        Who::Bearer(bob),
        &session,
        "use_graph",
        json!({"name": "w"}),
    );
    assert!(!error, "{text}");
    let w_block = guidance_of(&text).expect("the block after use_graph");
    assert!(
        w_block.starts_with(
            "--- Instructions for this database \"w\" ---\nW holds the people graph.\n"
        ),
        "{w_block}"
    );
    let tools_line = w_block
        .lines()
        .find(|l| l.starts_with("Tools available on \"w\" for you: "))
        .unwrap();
    for tool in ["gql", "query", "set_schema", "run_saved_query"] {
        assert!(tools_line.contains(tool), "{tools_line}");
    }
    assert!(
        w_block.contains("statistics"),
        "the session's other tools are named: {w_block}"
    );
    assert!(
        w_block.contains("(not offered by the database's MCP profile)"),
        "{w_block}"
    );
    assert!(
        w_block.contains("- people: The people. Parameters: text (string, required)."),
        "{w_block}"
    );
    assert!(w_block.contains("- deep: Deeper people."), "{w_block}");
    assert!(!w_block.contains("- other"), "{w_block}");
    assert!(w_block.contains("run_saved_query"), "{w_block}");
    // The answer of use_graph itself is unchanged before the block.
    let answer: Value = serde_json::from_str(text.split("\n\n---").next().unwrap()).unwrap();
    assert_eq!(answer["selected"], "w");
    // The calls on the selected graph after it: no block again.
    let (text, error) = directory_tool(
        &fx,
        Who::Bearer(bob),
        &session,
        "gql",
        json!({"query": "MATCH (p:person) RETURN count(p) AS n"}),
    );
    assert!(!error && guidance_of(&text).is_none(), "{text}");

    // A reader: other tools, the reason named.
    let (text, _) = directory_tool(
        &fx,
        Who::Bearer(bob),
        &session,
        "use_graph",
        json!({"name": "r"}),
    );
    let r_block = guidance_of(&text).unwrap();
    assert!(r_block.contains("\nR is for reading.\n"), "{r_block}");
    assert!(
        r_block.contains("Tools available on \"r\" for you: gql."),
        "{r_block}"
    );
    assert!(
        r_block.contains("set_schema (your access to this database is read-only)"),
        "{r_block}"
    );
    let writer = mcp_initialize(&fx, Who::Bearer(alice), "/mcp");
    let (text, _) = directory_tool(
        &fx,
        Who::Bearer(alice),
        &writer,
        "use_graph",
        json!({"name": "r"}),
    );
    assert!(
        guidance_of(&text)
            .unwrap()
            .contains("Tools available on \"r\" for you: gql, set_schema."),
        "{text}"
    );

    // The previews give the same text as the session got (the admin API, the console's route).
    let preview = json_of(&post(
        &fx,
        Who::Bearer(alice),
        "/api/ui/admin/mcp/preview",
        json!({"name": "r", "level": "read"}),
    ));
    assert_eq!(preview["directory_block"], json!(r_block));
    let preview = json_of(&post(
        &fx,
        Who::Bearer(alice),
        "/api/ui/admin/mcp/preview",
        json!({"name": "w", "endpoint": "server", "level": "write"}),
    ));
    assert_eq!(preview["endpoint"], "/mcp");
    assert_eq!(preview["directory_block"], json!(w_block));
    assert!(
        json_of(&post(
            &fx,
            Who::Bearer(alice),
            "/api/ui/admin/mcp/preview",
            json!({})
        ))["directory_block"]
            .is_null()
    );

    // A refused tool names the tools available on the database.
    let refused = mcp(
        &fx,
        Who::Bearer(bob),
        "/mcp",
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
               "params": {"name": "set_schema", "arguments": {"graph": "r", "schema": {}}}}),
    );
    let message = json_of(&refused)["error"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.starts_with("unknown tool \"set_schema\""),
        "{message}"
    );
    assert!(message.contains("On \"r\" you can use: gql."), "{message}");
    assert!(
        message.contains("Instructions for this database"),
        "{message}"
    );
}

#[test]
fn mcp_directory_shows_a_databases_guidance_once_until_it_changes() {
    let fx = fixture("access-mcp-guidance-once");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    let profile = |text: &str| json!({"instructions": {"mode": "append", "text": text}});
    for name in ["w", "r"] {
        let set = put(
            &fx,
            Who::Bearer(alice),
            &format!("/api/v1/admin/mcp/databases/{name}/profile"),
            json!({ "profile": profile(&format!("About {name}.")) }),
        );
        assert_eq!(set.status(), 200);
    }
    let session = mcp_initialize(&fx, Who::Bearer(bob), "/mcp");
    let count = json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "w"});
    // The first call naming a database with `graph` gets the block, the second does not.
    let (text, error) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count.clone());
    assert!(!error, "{text}");
    assert!(guidance_of(&text).unwrap().contains("About w."), "{text}");
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count.clone());
    assert!(guidance_of(&text).is_none(), "{text}");
    // Another session gets it again.
    let other = mcp_initialize(&fx, Who::Bearer(bob), "/mcp");
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &other, "gql", count.clone());
    assert!(guidance_of(&text).is_some(), "{text}");

    // The profile changed: shown again, once.
    assert_eq!(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/w/profile",
            json!({"profile": profile("New notes on w.")}),
        )
        .status(),
        200
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count.clone());
    assert!(
        guidance_of(&text).unwrap().contains("New notes on w."),
        "{text}"
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count.clone());
    assert!(guidance_of(&text).is_none(), "{text}");

    // The grant changed (write -> read): shown again with the reason.
    let grant = post(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/grants",
        json!({"subject": "user:bob", "database": "w", "level": "read"}),
    );
    assert_eq!(
        grant.status(),
        200,
        "{}",
        String::from_utf8_lossy(grant.body())
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count.clone());
    let block = guidance_of(&text).unwrap();
    assert!(
        block.contains("(your access to this database is read-only)"),
        "{block}"
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", count);
    assert!(guidance_of(&text).is_none(), "{text}");

    // An alias re-pointed: shown again, naming the new database.
    let by_alias = json!({"query": "MATCH (p:person) RETURN count(p) AS n", "graph": "cur"});
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", by_alias.clone());
    let block = guidance_of(&text).unwrap();
    assert!(
        block.starts_with(
            "--- Instructions for this database \"cur\" (alias of \"r\") ---\nAbout r."
        ),
        "{block}"
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", by_alias.clone());
    assert!(guidance_of(&text).is_none(), "{text}");
    let flip = put(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/aliases/cur",
        json!({"target": "w"}),
    );
    assert_eq!(
        flip.status(),
        200,
        "{}",
        String::from_utf8_lossy(flip.body())
    );
    let (text, _) = directory_tool(&fx, Who::Bearer(bob), &session, "gql", by_alias);
    let block = guidance_of(&text).unwrap();
    assert!(
        block.starts_with(
            "--- Instructions for this database \"cur\" (alias of \"w\") ---\nNew notes on w."
        ),
        "{block}"
    );

    // A session that ended is forgotten.
    let control = fx.loader.mcp_control().unwrap();
    let before = control.shown().len();
    let ended = send(
        &fx,
        Who::Bearer(bob),
        Method::Delete,
        "/mcp",
        None,
        &[("Mcp-Session-Id", other.as_str())],
    );
    assert_eq!(ended.status(), 200);
    assert_eq!(control.shown().len(), before - 1);
}

#[test]
fn mcp_directory_guidance_obeys_the_answer_limit() {
    let fx = fixture("access-mcp-guidance-limit");
    let alice = fx.alice.as_str();
    for n in 0..40 {
        define_saved_query(
            &fx,
            "h",
            &format!("query_{n:02}"),
            "kb",
            "A saved query with a description long enough to fill the answer limit soon.",
        );
    }
    let profile = json!({
        "answer_limit_chars": 1000,
        "instructions": {"mode": "append", "text": "H has many saved queries."},
        "saved_query_tools": {"folders": ["kb"]},
    });
    assert_eq!(
        put(
            &fx,
            Who::Bearer(alice),
            "/api/v1/admin/mcp/databases/h/profile",
            json!({ "profile": profile }),
        )
        .status(),
        200
    );
    let session = mcp_initialize(&fx, Who::Bearer(alice), "/mcp");
    let (text, error) = directory_tool(
        &fx,
        Who::Bearer(alice),
        &session,
        "use_graph",
        json!({"name": "h"}),
    );
    assert!(!error, "{text}");
    let block = guidance_of(&text).unwrap();
    assert!(
        block.chars().count() <= 1000,
        "{} chars: {block}",
        block.chars().count()
    );
    assert!(block.contains("H has many saved queries."), "{block}");
    assert!(block.contains("- query_00:"), "{block}");
    assert!(!block.contains("- query_39:"), "{block}");
    assert!(
        block.contains("more saved queries are not shown here: list_saved_queries {\"graph\": \"h\"} lists them all"),
        "{block}"
    );
}

#[test]
fn attaching_a_model_to_a_database_is_for_admins_only() {
    let fx = fixture("access-model-attach");
    let (alice, bob) = (fx.alice.as_str(), fx.bob.as_str());
    let url = "/api/v1/admin/databases/w/models";
    let body = json!({"repo": "acme/tiny", "default": true});
    assert_unauthorized(&post(&fx, Who::Anonymous, url, body.clone()), url);
    assert_eq!(post(&fx, Who::Bearer(bob), url, body.clone()).status(), 404);
    // An admin reaches the core: the shared models hold nothing yet (404 with the way to add
    // one); a bad body is 400.
    let refused = post(&fx, Who::Bearer(alice), url, body.clone());
    assert_eq!(refused.status(), 404, "{}", json_of(&refused));
    let answer = json_of(&refused);
    assert!(
        answer["help"]
            .as_str()
            .unwrap()
            .contains("hold no model yet"),
        "{answer}"
    );
    let bad = post(&fx, Who::Bearer(alice), url, json!({"model": "acme/tiny"}));
    assert_eq!(bad.status(), 400, "{}", json_of(&bad));
    // The create body's models: the same rules.
    let refused = post(
        &fx,
        Who::Bearer(bob),
        "/api/v1/admin/databases",
        json!({"name": "n", "models": ["acme/tiny"]}),
    );
    assert_eq!(refused.status(), 404);
    let refused = post(
        &fx,
        Who::Bearer(alice),
        "/api/v1/admin/databases",
        json!({"name": "n", "models": ["acme/tiny"]}),
    );
    assert_eq!(refused.status(), 404, "{}", json_of(&refused));
    assert!(fx.loader.registry().get("n").is_err());
}

#[path = "api_version_tests.rs"]
mod api_version_tests;

#[path = "database_api_tests.rs"]
mod database_api_tests;

// ---------------------------------------------------------------------------------------------
// 0.5.0 "fix /api/v1 in place": snake_case names, RFC 3339 instants, `_ms` durations, the
// databases row's `level` vs `read_only`, the versions in the root info
// ---------------------------------------------------------------------------------------------

/// Whether `text` is an RFC 3339 UTC instant with `Z` (`2026-11-18T11:06:40Z`, optionally with
/// a fraction).
fn is_utc_instant(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|b| b.iter().all(u8::is_ascii_digit))
    };
    bytes.len() >= 20
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19)
        && text.ends_with('Z')
        && (bytes.len() == 20 || (bytes[19] == b'.' && digits(20..bytes.len() - 1)))
}

/// Every key of `value` (at JSON path `path`) breaking the wire convention: a camelCase name,
/// an instant (`at`, `*_at`) that is neither RFC 3339 UTC nor null, a duration in seconds
/// (`*_secs`) or a `*_ms` that is not a whole number. Not walked: the maps whose keys are
/// user-named (alias names, MCP profile documents) and the playground's UI profile document
/// (`ui_profile`: the engine's profile format, its own key names).
fn wire_problems(path: &str, value: &Value, out: &mut Vec<String>) {
    const NOT_WALKED: [&str; 4] = ["ui_profile", "aliases", "profile", "effective"];
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                let here = format!("{path}.{key}");
                if crate::wire::is_camel(key) {
                    out.push(format!("camelCase {here}"));
                }
                let instant = key == "at" || key.ends_with("_at");
                if instant && !inner.is_null() && !inner.as_str().is_some_and(is_utc_instant) {
                    out.push(format!("instant {here} = {inner}"));
                }
                if key.ends_with("_secs") {
                    out.push(format!("duration in seconds {here}"));
                }
                if key.ends_with("_ms") && !inner.is_null() && !inner.is_u64() {
                    out.push(format!("duration {here} = {inner}"));
                }
                if !NOT_WALKED.contains(&key.as_str()) {
                    wire_problems(&here, inner, out);
                }
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                wire_problems(&format!("{path}[{i}]"), item, out);
            }
        }
        _ => {}
    }
}

/// Every public answer of the server's own routes (the root info, the caller's databases, every
/// admin GET, a verify, a repair-free damage view) names its fields in snake_case, gives
/// instants as RFC 3339 UTC text and durations as whole `_ms` numbers; the server directory's
/// shared files (`recovery.json`, `verify.json`) keep their camelCase disk format.
#[test]
fn no_camel_case_key_in_any_public_answer() {
    let fx = fixture("wire-casing");
    let dir = fx.loader.registry().dir().clone();
    // A recovery report and a last verify, so their wire forms are walked too.
    let recovery = crate::recovery::Recovery::open(&dir);
    recovery.begin(
        &crate::recovery::Previous {
            pid: Some(9),
            started_at_ms: Some(1_795_000_000_123),
            url: None,
            databases: Some(vec!["w".to_string()]),
            run_file_left: true,
            interrupted: Vec::new(),
        },
        &["w".to_string()],
    );
    let verified = post(
        &fx,
        Who::Bearer(&fx.alice),
        "/api/v1/admin/databases/w/verify",
        json!({}),
    );
    assert_eq!(verified.status(), 200);
    let mut problems = Vec::new();
    wire_problems("verify $", &json_of(&verified), &mut problems);
    let admin = [
        "databases",
        "databases/w",
        "databases/cur",
        "databases/w/backups",
        "databases/w/runs",
        "aliases",
        "imports",
        "models",
        "models/download",
        "runs",
        "users",
        "users/bob",
        "grants",
        "mcp",
        "mcp/profile",
        "mcp/databases/w/profile",
        "config",
        "recovery",
        "server",
    ];
    let mut answers = vec![
        (
            "/api/v1/info (anonymous)",
            get(&fx, Who::Anonymous, "/api/v1/info"),
        ),
        (
            "/api/v1/info",
            get(&fx, Who::Bearer(&fx.alice), "/api/v1/info"),
        ),
        (
            "/api/v1/databases",
            get(&fx, Who::Bearer(&fx.bob), "/api/v1/databases"),
        ),
    ];
    let urls: Vec<String> = admin.iter().map(|p| format!("/api/v1/admin/{p}")).collect();
    for url in &urls {
        answers.push((url.as_str(), get(&fx, Who::Bearer(&fx.alice), url)));
    }
    // The settings view and the MCP builtin texts are routes of the UI's API (`/api/ui/`),
    // named the same way.
    for url in [
        "/api/ui/admin/databases/w/settings",
        "/api/ui/admin/mcp/builtin",
    ] {
        answers.push((url, get(&fx, Who::Bearer(&fx.alice), url)));
    }
    for (url, answer) in &answers {
        assert_eq!(answer.status(), 200, "{url}");
        let mut found = Vec::new();
        wire_problems("$", &json_of(answer), &mut found);
        problems.extend(found.into_iter().map(|problem| format!("{url}: {problem}")));
    }
    assert!(problems.is_empty(), "{problems:#?}");
    // The answers carry the converted shared structs.
    let server = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/server"));
    let unclean = &server["unclean_shutdown"];
    assert_eq!(unclean["previous_pid"], 9);
    assert_eq!(unclean["previous_started_at"], "2026-11-18T11:06:40.123Z");
    assert!(
        unclean["detected_at"].as_str().is_some_and(is_utc_instant),
        "{unclean}"
    );
    assert_eq!(unclean["databases"][0]["name"], "w");
    let row = json_of(&get(
        &fx,
        Who::Bearer(&fx.alice),
        "/api/v1/admin/databases/w",
    ));
    let listing = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/databases"));
    let w = listing["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "w")
        .unwrap();
    assert!(
        w["last_verify"]["at"].as_str().is_some_and(is_utc_instant),
        "{w}"
    );
    assert_eq!(w["last_verify"]["verdict"], "ok");
    assert_eq!(row["name"], "w");
    // The disk files keep their format (no directory format bump).
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.recovery_path()).unwrap()).unwrap();
    assert_eq!(disk["previousPid"], 9);
    assert_eq!(disk["previousStartedAtMs"], 1_795_000_000_123u64);
    assert!(disk["detectedAtMs"].is_u64(), "{disk}");
    assert!(disk.get("detected_at").is_none());
    let verify_file = dir
        .databases()
        .join("w")
        .join(crate::recovery::LAST_VERIFY_FILE);
    let disk: Value = serde_json::from_str(&std::fs::read_to_string(verify_file).unwrap()).unwrap();
    assert!(disk["atMs"].is_u64(), "{disk}");
    assert!(disk.get("problemCount").is_some(), "{disk}");
    assert!(disk.get("at").is_none());
}

/// Instants are RFC 3339 UTC text with `Z`, durations whole numbers named `_ms`.
#[test]
fn instants_are_rfc3339_utc_and_durations_ms() {
    let fx = fixture("wire-times");
    let server = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/server"));
    assert!(server.get("startedAtMs").is_none() && server.get("uptimeSecs").is_none());
    // In process the router has no run facts: null; a served server's are checked below.
    assert!(
        server["started_at"].is_null() || server["started_at"].as_str().is_some_and(is_utc_instant)
    );
    let mcp = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/v1/admin/mcp"));
    assert!(
        mcp["usage"]["started_at"]
            .as_str()
            .is_some_and(is_utc_instant),
        "{mcp}"
    );
    assert!(is_utc_instant(&crate::database::utc_text_ms(
        1_795_000_000_123
    )));
    assert!(is_utc_instant("2026-11-18T11:06:40Z"));
    assert!(!is_utc_instant("2026-11-18T11:06:40+01:00"));
    assert!(!is_utc_instant("1795000000123"));
}

/// `GET /api/v1/info` drops `experimental`, names `version` and `engine_version` to everyone,
/// and hides both from anonymous only with `[http] show_version_to_anonymous = false`.
#[test]
fn anonymous_info_shows_the_version_unless_hidden() {
    let fx = fixture("wire-version");
    for who in [Who::Anonymous, Who::Bearer(&fx.bob)] {
        let info = json_of(&get(&fx, who, "/api/v1/info"));
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"), "{info}");
        assert!(
            info["engine_version"]
                .as_str()
                .is_some_and(|v| !v.is_empty()),
            "{info}"
        );
        assert!(info.get("experimental").is_none(), "{info}");
    }
    drop(fx);
    let mut config = crate::config::ServerConfig::default();
    config.http.show_version_to_anonymous = false;
    let fx = fixture_configured(
        "wire-version-hidden",
        Vec::new(),
        Modes::default(),
        Some(config),
    );
    let anonymous = json_of(&get(&fx, Who::Anonymous, "/api/v1/info"));
    assert!(anonymous.get("version").is_none(), "{anonymous}");
    assert!(anonymous.get("engine_version").is_none(), "{anonymous}");
    assert_eq!(anonymous["login"], "/");
    let bob = json_of(&get(&fx, Who::Bearer(&fx.bob), "/api/v1/info"));
    assert_eq!(bob["version"], env!("CARGO_PKG_VERSION"));
    assert!(bob["engine_version"].is_string());
}

/// A database's `GET /db/<name>/api/info` names this server's version (`server.version`,
/// `ContextBuilder::server_version`) and the engine's (`engine_version`); with `[http]
/// show_version_to_anonymous = false` an anonymous request is marked to hide both
/// (`Request::mark_hide_versions`), a logged-in one still sees them.
#[test]
fn a_database_info_names_the_versions_and_hides_them_from_anonymous_on_request() {
    let shown = |fx: &Fixture, who| {
        let info = json_of(&get(fx, who, "/db/h/api/info"));
        assert_eq!(info["server"]["name"], "graphersal-server", "{info}");
        info
    };
    let fx = fixture("wire-db-version");
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    for who in [Who::Anonymous, Who::Bearer(OPERATOR)] {
        let info = shown(&fx, who);
        assert_eq!(
            info["server"]["version"],
            env!("CARGO_PKG_VERSION"),
            "{info}"
        );
        assert_eq!(info["engine_version"], graphersal_serve::VERSION, "{info}");
    }
    drop(fx);
    let mut config = crate::config::ServerConfig::default();
    config.http.show_version_to_anonymous = false;
    let fx = fixture_configured(
        "wire-db-version-hidden",
        Vec::new(),
        Modes::default(),
        Some(config),
    );
    let grant = Grant::new(Subject::parse("anonymous").unwrap(), "h", Level::Read).unwrap();
    fx.access.grant(&Principal::operator(), grant).unwrap();
    let anonymous = shown(&fx, Who::Anonymous);
    assert!(anonymous["server"].get("version").is_none(), "{anonymous}");
    assert!(anonymous.get("engine_version").is_none(), "{anonymous}");
    let operator = shown(&fx, Who::Bearer(OPERATOR));
    assert_eq!(operator["server"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(operator["engine_version"], graphersal_serve::VERSION);
}

/// The caller's databases: `level` is what the caller may do (its grant capped by the mode),
/// `read_only` the database's own mode, whatever the grant.
#[test]
fn databases_row_level_and_read_only_differ() {
    let fx = fixture("wire-level");
    let set = put(
        &fx,
        Who::Bearer(&fx.alice),
        "/api/v1/admin/databases/w/read-only",
        json!({ "read_only": true }),
    );
    assert_eq!(set.status(), 200, "{}", String::from_utf8_lossy(set.body()));
    let rows = json_of(&get(&fx, Who::Bearer(&fx.bob), "/api/v1/databases"));
    let row = |name: &str| {
        rows["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name}: {rows}"))
    };
    // A write grant on a read-only database: may only read, and the database is read-only.
    assert_eq!(row("w")["level"], "read");
    assert_eq!(row("w")["read_only"], true);
    // A read grant on a writable database: may only read, but the database is not read-only.
    assert_eq!(row("r")["level"], "read");
    assert_eq!(row("r")["read_only"], false);
    assert_eq!(row("cur")["alias_of"], "r");
    assert_eq!(row("cur")["read_only"], false);
    assert!(row("w").get("readOnly").is_none());
    // An admin's view of the same database.
    let alice = json_of(&get(&fx, Who::Bearer(&fx.alice), "/api/v1/databases"));
    let w = alice["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "w")
        .cloned()
        .unwrap();
    assert_eq!(w["level"], "read");
    assert_eq!(w["read_only"], true);
}

/// `method url` with the raw `body` and its `content_type` as the operator (the cases `send`
/// cannot build: a body that is not JSON, another media type).
fn send_raw(fx: &Fixture, method: Method, url: &str, content_type: &str, body: &[u8]) -> Response {
    let request = Request::new(method, url, std::io::Cursor::new(body.to_vec()))
        .with_body_length(Some(body.len()))
        .with_header("Host", HOST)
        .with_header("Content-Type", content_type)
        .with_header("Authorization", &format!("Bearer {OPERATOR}"));
    fx.router.route(request)
}

/// The problem document of `response` (problem): its media type, the members of RFC 9457 and
/// the code table's `type`, `title`, `status` and `retryable` for `code`.
fn assert_problem(response: &Response, status: u16, code: u16, what: &str) -> Value {
    let body = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(response.status(), status, "{what}: {body}");
    assert_eq!(
        header(response, "Content-Type"),
        Some(crate::problem::PROBLEM_CONTENT_TYPE),
        "{what}"
    );
    assert_eq!(
        header(response, "Cache-Control"),
        Some("no-store"),
        "{what}"
    );
    let problem = json_of(response);
    let entry = crate::problem::code_of(code)
        .unwrap_or_else(|| panic!("{what}: {code} is not in the table"));
    assert_eq!(problem["code"], code, "{what}: {body}");
    assert_eq!(problem["status"], status, "{what}: {body}");
    assert_eq!(
        entry.status(),
        status,
        "{what}: the table's status of {code}"
    );
    assert_eq!(problem["title"], entry.title(), "{what}");
    assert_eq!(problem["type"], entry.type_uri(), "{what}");
    assert_eq!(problem["retryable"], entry.retryable(), "{what}");
    assert!(
        problem["detail"].as_str().is_some_and(|d| !d.is_empty()),
        "{what}: {body}"
    );
    assert!(problem.get("error").is_none(), "{what}: no old error key");
    assert!(problem.get("instance").is_none(), "{what}");
    if entry.retryable() && status == 503 {
        assert_eq!(header(response, "Retry-After"), Some("1"), "{what}");
    }
    problem
}

/// Every error answer the server makes is a problem document of RFC 9457 with the code of its
/// case (table-driven over the router, the admin API and the mounts).
#[test]
fn every_error_answer_is_a_problem_document() {
    let fx = fixture("problem-documents");
    let (alice, bob) = (Who::Bearer(&fx.alice), Who::Bearer(&fx.bob));
    expect(
        post(&fx, alice, "/api/v1/admin/databases", json!({"name": "u"})),
        201,
    );
    expect(
        post(
            &fx,
            alice,
            "/api/v1/admin/databases",
            json!({"name": "frozen", "role": "base"}),
        ),
        201,
    );
    let cases: Vec<(&str, Response, u16, u16)> = vec![
        (
            "anonymous on the admin API",
            get(&fx, Who::Anonymous, "/api/v1/admin/databases"),
            401,
            2501,
        ),
        (
            "a token nobody holds",
            get(&fx, Who::Bearer("nope"), "/api/v1/admin/databases"),
            401,
            2502,
        ),
        (
            "a user without the admin role",
            get(&fx, bob, "/api/v1/admin/databases"),
            404,
            7,
        ),
        (
            "an unknown endpoint",
            get(&fx, alice, "/api/v1/nothing-here"),
            404,
            7,
        ),
        (
            "the initialization in the browser on an initialized server",
            send(&fx, Who::Anonymous, Method::Post, "/api/ui/init", None, &[]),
            409,
            7512,
        ),
        (
            "an unknown admin endpoint",
            get(&fx, alice, "/api/v1/admin/nothing-here"),
            404,
            7,
        ),
        (
            "a public endpoint under /api/ui/",
            get(&fx, alice, "/api/ui/admin/databases"),
            404,
            9,
        ),
        (
            "a method not allowed",
            send(&fx, alice, Method::Delete, "/api/v1/info", None, &[]),
            405,
            8,
        ),
        (
            "malformed JSON",
            send_raw(
                &fx,
                Method::Post,
                "/api/v1/admin/databases",
                "application/json",
                b"{",
            ),
            400,
            2,
        ),
        (
            "another media type",
            send_raw(
                &fx,
                Method::Post,
                "/api/v1/admin/databases",
                "text/plain",
                b"{}",
            ),
            415,
            3,
        ),
        (
            "an unknown body field",
            post(
                &fx,
                alice,
                "/api/v1/admin/databases",
                json!({"name": "x", "colour": "red"}),
            ),
            400,
            4,
        ),
        (
            "a missing body field",
            post(&fx, alice, "/api/v1/admin/databases", json!({})),
            400,
            5,
        ),
        (
            "an unknown query parameter",
            get(&fx, alice, "/api/v1/admin/databases/w/export?x=1"),
            400,
            11,
        ),
        (
            "a missing UI file",
            get(&fx, Who::Anonymous, "/no-such-file.html"),
            404,
            12,
        ),
        (
            "an invalid name",
            post(
                &fx,
                alice,
                "/api/v1/admin/databases",
                json!({"name": "Bad"}),
            ),
            400,
            1501,
        ),
        (
            "a refused Host",
            get_from_host(&fx, "/api/v1/info", "evil.example", None),
            403,
            2005,
        ),
        (
            "a refused Origin",
            get_from_host(&fx, "/api/v1/info", HOST, Some("http://evil.example")),
            403,
            2006,
        ),
        (
            "no database of this name",
            get(&fx, alice, "/api/v1/admin/databases/nope"),
            404,
            7501,
        ),
        (
            "a mount of no database",
            get(&fx, alice, "/db/nope/api/info"),
            404,
            7501,
        ),
        (
            "a mount of an unloaded database",
            get(&fx, alice, "/db/u/api/info"),
            409,
            7503,
        ),
        (
            "a taken name",
            post(&fx, alice, "/api/v1/admin/databases", json!({"name": "w"})),
            409,
            7506,
        ),
        (
            "a loaded database deleted",
            send(
                &fx,
                alice,
                Method::Delete,
                "/api/v1/admin/databases/w",
                None,
                &[],
            ),
            409,
            7507,
        ),
        (
            "a base made writable",
            put(
                &fx,
                alice,
                "/api/v1/admin/databases/frozen/read-only",
                json!({"read_only": false}),
            ),
            409,
            7003,
        ),
        (
            "an unknown user",
            send(
                &fx,
                alice,
                Method::Delete,
                "/api/v1/admin/users/nobody",
                None,
                &[],
            ),
            404,
            9502,
        ),
        (
            "an unknown backup",
            post(
                &fx,
                alice,
                "/api/v1/admin/databases/u/restore",
                json!({"backup": "2000-01-01T00-00-00Z"}),
            ),
            404,
            9504,
        ),
        (
            "a stale If-Match",
            put_if(
                &fx,
                alice,
                "/api/v1/admin/aliases/cur",
                json!({"target": "r"}),
                "0000000000000000",
            ),
            412,
            5009,
        ),
    ];
    for (what, response, status, code) in &cases {
        assert_problem(response, *status, *code, what);
    }
    // Every code the cases name is in the table and differs per case kind.
    assert!(cases.len() >= 25);
}

/// A `401` carries `details.login` (0.5.0: no top-level `login` any more).
#[test]
fn a_401_is_a_problem_document_naming_the_login_page() {
    let fx = fixture("problem-401");
    let refused = get(&fx, Who::Anonymous, "/api/v1/admin/databases");
    let problem = assert_problem(&refused, 401, 2501, "anonymous");
    assert_eq!(problem["details"]["login"], "/");
    assert!(problem.get("login").is_none(), "{problem}");
    assert_eq!(header(&refused, "WWW-Authenticate"), Some("Bearer"));
    let ended = get(&fx, Who::Cookie("not-a-session"), "/api/v1/admin/databases");
    let problem = assert_problem(&ended, 401, 2503, "an ended session");
    assert_eq!(problem["details"]["login"], "/");
    assert!(
        header(&ended, "Set-Cookie").is_some(),
        "the cookie is cleared"
    );
}

/// A database that is loading answers `503` with `Retry-After: 1` (code 7002) and its state.
#[test]
fn a_loading_database_is_503_with_retry_after() {
    let fx = fixture("problem-loading");
    let alice = Who::Bearer(&fx.alice);
    expect(
        post(&fx, alice, "/api/v1/admin/databases", json!({"name": "u"})),
        201,
    );
    fx.loader
        .registry()
        .set_state("u", DbState::Loading)
        .unwrap();
    let answer = get(&fx, alice, "/db/u/api/info");
    let problem = assert_problem(&answer, 503, 7002, "loading");
    assert_eq!(header(&answer, "Retry-After"), Some("1"));
    assert_eq!(problem["retryable"], true);
    assert_eq!(problem["details"]["state"], "loading");
    assert_eq!(problem["details"]["name"], "u");
    fx.loader
        .registry()
        .set_state("u", DbState::Unloaded)
        .unwrap();
    let answer = get(&fx, alice, "/db/u/api/info");
    let problem = assert_problem(&answer, 409, 7503, "unloaded");
    assert!(header(&answer, "Retry-After").is_none());
    assert_eq!(problem["details"]["state"], "unloaded");
}

/// A stale `If-Match` is `412` (code 5009) naming the current revision; nothing changes; the
/// current revision passes.
#[test]
fn a_stale_if_match_is_412_with_the_current_revision() {
    let fx = fixture("problem-412");
    let alice = Who::Bearer(&fx.alice);
    let aliases = expect(get(&fx, alice, "/api/v1/admin/aliases"), 200);
    let current = aliases["revision"].as_str().unwrap().to_string();
    let stale = put_if(
        &fx,
        alice,
        "/api/v1/admin/aliases/cur",
        json!({"target": "w"}),
        "0000000000000000",
    );
    let problem = assert_problem(&stale, 412, 5009, "stale");
    assert_eq!(problem["details"]["revision"], current.as_str());
    assert_eq!(problem["help"], crate::revision::CONFLICT_HELP);
    assert_eq!(
        fx.loader.registry().aliases()["cur"],
        "r",
        "nothing changed"
    );
    let done = put_if(
        &fx,
        alice,
        "/api/v1/admin/aliases/cur",
        json!({"target": "w"}),
        &current,
    );
    assert_eq!(done.status(), 200, "{}", json_of(&done));
    assert_eq!(fx.loader.registry().aliases()["cur"], "w");
}

/// An unknown body field is `400` with code 0004 naming the field; the former body field
/// `revision` is one now (revisions travel in `If-Match`).
#[test]
fn an_unknown_body_field_has_its_code() {
    let fx = fixture("problem-unknown-field");
    let alice = Who::Bearer(&fx.alice);
    for (method, url, body) in [
        (
            Method::Put,
            "/api/v1/admin/aliases/cur",
            json!({"target": "w", "revision": "x"}),
        ),
        (
            Method::Post,
            "/api/v1/admin/databases",
            json!({"name": "x", "colour": "red"}),
        ),
        (
            Method::Put,
            "/api/v1/admin/config",
            json!({"set": {"limits.query.timeout_ms": 5}, "revision": "x"}),
        ),
        (
            Method::Post,
            "/api/ui/admin/mcp/preview",
            json!({"profile": {}, "nam": "w"}),
        ),
    ] {
        let what = format!("{method} {url}");
        let answer = send(&fx, alice, method, url, Some(body.clone()), &[]);
        let problem = assert_problem(&answer, 400, 4, &what);
        let field = body
            .as_object()
            .unwrap()
            .keys()
            .find(|k| ["revision", "colour", "nam"].contains(&k.as_str()))
            .unwrap()
            .clone();
        assert_eq!(problem["details"]["field"], field.as_str(), "{what}");
    }
    assert_eq!(
        fx.loader.registry().aliases()["cur"],
        "r",
        "nothing changed"
    );
}
