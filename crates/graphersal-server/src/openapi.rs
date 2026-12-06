//! The OpenAPI descriptions the server hands to HTTP clients (round 3 B-OPENAPI; the repository's
//! `book/src/guide/http_clients.md`):
//!
//! - `GET /openapi.json` (also `/api/v1/openapi.json`): the server's own PUBLIC routes (the
//!   probes, `/api/v1/info`, `/api/v1/databases`, the admin API below `/api/v1/admin/`, each
//!   without any unversioned alias), the hand-written
//!   `openapi/server.json` with `info.version` = this crate's version and `servers` = the URL
//!   the request came to. `GET /openapi-ui.json` (also `/api/ui/openapi.json`): the endpoints
//!   only the server's own UI uses (`/api/ui/...`: the browser login and logout, the settings
//!   screen's view, the MCP profile editor's helpers; not a public API), `openapi/server-ui.json`
//!   made the same way. Both public (no credentials: they carry no data). A test walks the route
//!   tables of the router and the admin API, so a route cannot stay undescribed.
//! - The three descriptions of one database's own HTTP API, as graphersal-serve 0.11.0 splits
//!   it ([`DatabaseFile`]): `GET /db/<name>/openapi.json` (also `/db/<name>/api/v1/openapi.json`
//!   and the deprecated `/db/<name>/api/openapi.json`, answered with the engine's `Deprecation`
//!   and `Link` headers): the public data access; `GET /db/<name>/openapi-admin.json` (also
//!   `/db/<name>/api/v1/openapi-admin.json`): the public database management;
//!   `GET /db/<name>/openapi-ui.json` (also `/db/<name>/api/ui/openapi.json`): the playground's
//!   own endpoints (not a public API, EXPERIMENTAL). Each is built from the engine's file of
//!   that kind (taken from the pinned crate by asking a throwaway context once:
//!   [`engine_spec_of`]; the engine's files carry the `409` of a request marked read-only on
//!   every writing route and the file root's `403`/`500`), then made for this server
//!   ([`database_spec_of`]): `servers` = the request's URL
//!   followed by `/db/<name>` (an alias's name stays the alias's), the security schemes `bearerAuth` and
//!   `sessionCookie` (plus `{}` when the name is open to anonymous: an anonymous grant, or
//!   access control off), the access layer's answers on every operation (`401` anonymous, `404`
//!   hidden or unknown, `409` not loaded, a read grant on a writing route), and
//!   `x-graphersal-access` (`read` | `query` | `write`) on every operation. The routes the
//!   server does not serve below a mount are left out, in both their versioned and their
//!   deprecated form (the AI Chat, the engine's run administration, the probes: the server's
//!   own are in its description). Every principal
//!   that reaches the name gets the SAME document (no filtering by level: a reader sees the
//!   writing operations, marked `write`); it is answered also while the database is not loaded.
//!
//! - `GET /openapi-client.json`: the static client-core description `client.json` ([`CLIENT_SPEC_PATH`],
//!   [`crate::client_spec`]), the checked-in file of the release, built by the same patch function
//!   ([`patch_database_paths`]) as the per-database descriptions.
//!
//! The base URL is `<scheme>://<Host>` of the request (`server.toml [http] public_scheme`; the
//! `Host` passed the Host check, so it is the listen address's or an `[http] allowed_hosts`
//! name). Offline (`graphersal-server openapi`), [`offline_base_url`]: the `--server` URL, else
//! the first `allowed_hosts` name, else the listen address.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::config::{PublicScheme, ServerConfig};
use crate::error::ServerError;

/// The path of the server's own (public) description.
pub const SERVER_SPEC_PATH: &str = "/openapi.json";

/// The path of the description of the endpoints only the server's own UI uses (not a public
/// API).
pub const SERVER_UI_SPEC_PATH: &str = "/openapi-ui.json";

/// The path template of a database's description (`{name}`: a database's name or an alias).
pub const DATABASE_SPEC_TEMPLATE: &str = "/db/{name}/openapi.json";

/// One of the three descriptions of a database's HTTP API, as graphersal-serve splits it
/// (0.11.0): the public data access, the public database management and the endpoints only
/// Graphersal's own UI uses (not a public API).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DatabaseFile {
    /// `openapi.json`: queries, their profiling, reads, the change feed (public, `/api/v1/`).
    Data,
    /// `openapi-admin.json`: schema writes, catalog, jobs, Store, reports (public, `/api/v1/`).
    Admin,
    /// `openapi-ui.json`: the playground's own endpoints (`/api/ui/`, not a public API).
    Ui,
}

impl DatabaseFile {
    /// The three files, in the order `data`, `admin`, `ui`.
    pub const ALL: [DatabaseFile; 3] = [DatabaseFile::Data, DatabaseFile::Admin, DatabaseFile::Ui];

    /// The file's short name: `data`, `admin` or `ui` (the console's `--file`, the keys of
    /// `databaseOpenapiFiles` and `openapiFiles`).
    pub fn as_str(self) -> &'static str {
        match self {
            DatabaseFile::Data => "data",
            DatabaseFile::Admin => "admin",
            DatabaseFile::Ui => "ui",
        }
    }

    /// The file of a short name (`data`, `admin`, `ui`), `None` for anything else.
    pub fn of(text: &str) -> Option<DatabaseFile> {
        DatabaseFile::ALL
            .into_iter()
            .find(|file| file.as_str() == text)
    }

    /// The file's path below a mount (the engine's own root path without the `/`):
    /// `openapi.json`, `openapi-admin.json` or `openapi-ui.json`.
    pub fn file_name(self) -> &'static str {
        match self {
            DatabaseFile::Data => "openapi.json",
            DatabaseFile::Admin => "openapi-admin.json",
            DatabaseFile::Ui => "openapi-ui.json",
        }
    }

    /// The path of this file of the database (or alias) `name`: `/db/<name>/<file name>`
    /// (`{name}` gives the path template).
    pub fn path_of(self, name: &str) -> String {
        format!("/db/{name}/{}", self.file_name())
    }

    /// The index of the file in [`DatabaseFile::ALL`].
    fn index(self) -> usize {
        match self {
            DatabaseFile::Data => 0,
            DatabaseFile::Admin => 1,
            DatabaseFile::Ui => 2,
        }
    }
}

/// `{data, admin, ui}`: the paths of the three descriptions of the database (or alias) `name`
/// (`{name}`: the path templates).
pub(crate) fn database_files_json(name: &str) -> Value {
    let mut files = Map::new();
    for file in DatabaseFile::ALL {
        files.insert(file.as_str().to_string(), json!(file.path_of(name)));
    }
    Value::Object(files)
}

/// The paths below a mount (relative to `/db/<name>/`) that answer one of the database's
/// descriptions: the engine's forms of each (graphersal-serve's `openapi_file_of`): the root
/// one, the versioned one and, for the data file, the deprecated `api/openapi.json`.
pub(crate) const DATABASE_SPEC_PATHS: [(&str, DatabaseFile); 7] = [
    ("openapi.json", DatabaseFile::Data),
    ("api/v1/openapi.json", DatabaseFile::Data),
    ("api/openapi.json", DatabaseFile::Data),
    ("openapi-admin.json", DatabaseFile::Admin),
    ("api/v1/openapi-admin.json", DatabaseFile::Admin),
    ("openapi-ui.json", DatabaseFile::Ui),
    ("api/ui/openapi.json", DatabaseFile::Ui),
];

/// The deprecated alias among [`DATABASE_SPEC_PATHS`] and its successor (both relative to the
/// mount), as the engine names them.
pub(crate) const DEPRECATED_DATABASE_SPEC_PATH: (&str, &str) =
    ("api/openapi.json", "api/v1/openapi.json");

/// The `Deprecation` header graphersal-serve sends on its deprecated aliases (RFC 9745: the
/// release date of graphersal-serve 0.11.0, which deprecated the unversioned `/api/...`
/// paths). The router answers a database's deprecated `api/openapi.json` itself, so it sends
/// the same value; a test compares it with what the engine sends through a mount.
pub(crate) const ENGINE_DEPRECATION_HEADER: &str = "@1796169600";

/// The database description a path below a mount (relative to `/db/<name>/`) answers, if any.
pub(crate) fn database_file_of(rest: &str) -> Option<DatabaseFile> {
    DATABASE_SPEC_PATHS
        .iter()
        .find(|(path, _)| *path == rest)
        .map(|(_, file)| *file)
}

/// Whether the engine's `path` (from the root of a mount) answers one of the descriptions:
/// those are answered also while the database is not loaded.
fn is_spec_path(path: &str) -> bool {
    path.strip_prefix('/')
        .is_some_and(|rest| database_file_of(rest).is_some())
}

/// The hand-written description of the server's own public routes.
const SERVER_SPEC: &str = include_str!("../openapi/server.json");

/// The static client-core description (`crates/graphersal-server/openapi/client.json`),
/// GENERATED by [`crate::client_spec`] (a test checks it is current, and rewrites it on request).
const CLIENT_SPEC: &str = include_str!("../openapi/client.json");

/// The path `GET` serves the static client-core description at (`client.json`).
pub const CLIENT_SPEC_PATH: &str = "/openapi-client.json";

/// The text of the file `client.json` served at [`CLIENT_SPEC_PATH`]: the checked-in file
/// byte for byte, with only `info.version` stamped with this crate's version (the placeholder
/// `0.0.0`), so a release serves exactly the bytes of its snapshot `openapi-released/client.json`.
pub fn client_spec_text() -> String {
    stamp_version(CLIENT_SPEC, env!("CARGO_PKG_VERSION"))
}

/// `text` (a generated description holding `"version": "0.0.0"` in its `info`) with that
/// placeholder replaced by `version`; any other text is returned unchanged.
pub(crate) fn stamp_version(text: &str, version: &str) -> String {
    let placeholder = "\"version\": \"0.0.0\"";
    let stamped =
        serde_json::from_str::<Value>(text).is_ok_and(|spec| spec["info"]["version"] == "0.0.0");
    if stamped && text.contains(placeholder) {
        text.replacen(placeholder, &format!("\"version\": \"{version}\""), 1)
    } else {
        text.to_string()
    }
}

/// The hand-written description of the routes only the server's own UI uses.
const SERVER_UI_SPEC: &str = include_str!("../openapi/server-ui.json");

/// The paths of the engine's descriptions the server does not serve below `/db/<name>/`: the
/// probes (`/healthz`, `/readyz`: the server's own, in its description), the engine's run
/// administration (off on every mount: the admin API's runs instead) and the AI Chat (a dev
/// server's; the server has none), each in its versioned and its deprecated form. Prefixes end
/// with `/`.
const NOT_MOUNTED: [&str; 8] = [
    "/healthz",
    "/readyz",
    "/api/v1/admin/runs",
    "/api/v1/admin/runs/cancel",
    "/api/admin/runs",
    "/api/admin/runs/cancel",
    "/api/ui/ai/",
    "/api/ai/",
];

/// The engine routes that run a script, a GQL text, a Gremlin text with parameters or a saved
/// query (each in its versioned and its deprecated form): on a read grant they run under the
/// reading authorizer (a write fails and changes nothing).
const QUERY_OPERATIONS: [(&str, &str); 8] = [
    ("post", "/api/v1/execute"),
    ("post", "/api/v1/query"),
    ("post", "/api/v1/gql"),
    ("post", "/api/v1/gremlin"),
    ("post", "/api/execute"),
    ("post", "/api/query"),
    ("post", "/api/gql"),
    ("post", "/api/gremlin"),
];

/// The HTTP methods of an OpenAPI path item.
const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// The server's own public description with `servers` = `base_url` (no trailing `/`).
pub fn server_spec(base_url: &str) -> Result<Value, ServerError> {
    spec_of(SERVER_SPEC, "server", base_url)
}

/// The description of the endpoints only the server's own UI uses (not a public API, no
/// compatibility promise) with `servers` = `base_url` (no trailing `/`).
pub fn server_ui_spec(base_url: &str) -> Result<Value, ServerError> {
    spec_of(SERVER_UI_SPEC, "server-ui", base_url)
}

/// The hand-written description `text` (`what` names it in an error) with this crate's version
/// and `servers` = `base_url`.
fn spec_of(text: &str, what: &str, base_url: &str) -> Result<Value, ServerError> {
    let mut spec: Value = serde_json::from_str(text).map_err(|err| invalid(what, err))?;
    spec["info"]["version"] = json!(env!("CARGO_PKG_VERSION"));
    spec["servers"] = json!([{
        "url": trim_base(base_url),
        "description": "this graphersal-server",
    }]);
    Ok(spec)
}

/// The engine's description of one database's data access (graphersal-serve's
/// `openapi.json` of the pinned crate, asked once from a throwaway context over an empty graph
/// and kept): [`engine_spec_of`] of [`DatabaseFile::Data`].
pub fn engine_spec() -> Result<Value, ServerError> {
    engine_spec_of(DatabaseFile::Data)
}

/// The engine's description `file` of one database's HTTP API (graphersal-serve's
/// `openapi.json`, `openapi-admin.json` or `openapi-ui.json` of the pinned crate, asked once
/// from a throwaway context over an empty graph and kept).
pub fn engine_spec_of(file: DatabaseFile) -> Result<Value, ServerError> {
    static ENGINE: [OnceLock<Result<Value, String>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    ENGINE[file.index()]
        .get_or_init(|| served_engine_spec_of(file))
        .clone()
        .map_err(|message| ServerError::Serve {
            name: file.file_name().to_string(),
            message,
        })
}

/// The version of the pinned engine (graphersal-serve's `info.version` of its data-access
/// description, [`engine_spec_of`]), `None` when that cannot be built: the root info's
/// `engine_version`.
pub(crate) fn engine_version() -> Option<String> {
    engine_spec_of(DatabaseFile::Data)
        .ok()
        .and_then(|spec| spec["info"]["version"].as_str().map(str::to_string))
}

/// graphersal-serve's own `GET /<file>` of a context over the empty sample graph.
pub(crate) fn served_engine_spec_of(file: DatabaseFile) -> Result<Value, String> {
    let (launched, ()) = graphersal_serve::launch(
        graphersal_serve::ServedSource::Sample("empty".to_string()),
        graphersal_session::SessionPresets::default(),
        |_| Ok::<(), String>(()),
        None,
    )
    .map_err(|err| format!("the engine's API description cannot be built: {err}"))?;
    let check = graphersal_serve::HostCheck::new(
        graphersal_serve::Exposure::Loopback,
        0,
        "http://127.0.0.1:0/",
    );
    let context = launched.context_builder(check).build();
    let request = graphersal_serve::Request::new(
        graphersal_serve::Method::Get,
        &format!("/{}", file.file_name()),
        std::io::empty(),
    )
    .with_header("Host", "127.0.0.1:0");
    let answer = graphersal_serve::handle(&context, request);
    if answer.status() != 200 {
        return Err(format!(
            "the engine answered {} for its API description {}",
            answer.status(),
            file.file_name()
        ));
    }
    serde_json::from_slice(answer.body()).map_err(|err| {
        format!(
            "the engine's API description {} is not JSON: {err}",
            file.file_name()
        )
    })
}

/// The data-access description of the database (or alias) `name`: [`database_spec_of`] of
/// [`DatabaseFile::Data`] over `engine` (the engine's `openapi.json`).
pub fn database_spec(engine: &Value, base_url: &str, name: &str, anonymous: bool) -> Value {
    database_spec_of(DatabaseFile::Data, engine, base_url, name, anonymous)
}

/// The description `file` of the database (or alias) `name` for clients of the server at
/// `base_url` (module docs), built from `engine`, the engine's file of that kind
/// ([`engine_spec_of`]). `anonymous`: the name is open without credentials (an anonymous grant
/// reaching it, or access control off): the security alternatives then include `{}`.
pub fn database_spec_of(
    file: DatabaseFile,
    engine: &Value,
    base_url: &str,
    name: &str,
    anonymous: bool,
) -> Value {
    let mut spec = engine.clone();
    patch_database_paths(&mut spec, anonymous);
    frame_database_doc(&mut spec, file, base_url, name, anonymous);
    spec
}

/// The name-free part of a database's description: the engine's `spec` patched in place (module
/// docs) with the server's security (`anonymous`: the alternative "none" too), the access layer's
/// answers, the paths the server does not mount removed and `x-graphersal-access` on every
/// operation. It never uses a database name, so the static `client.json` ([`crate::client_spec`])
/// is built by the SAME function: the runtime description of a database and `client.json` cannot
/// drift apart.
pub(crate) fn patch_database_paths(spec: &mut Value, anonymous: bool) {
    let mut security = vec![json!({"bearerAuth": []}), json!({"sessionCookie": []})];
    if anonymous {
        security.push(json!({}));
    }
    spec["security"] = Value::Array(security);
    if !spec["components"].is_object() {
        spec["components"] = json!({});
    }
    if !spec["components"]["responses"].is_object() {
        spec["components"]["responses"] = json!({});
    }
    spec["components"]["securitySchemes"] = security_schemes();
    if !spec["components"]["schemas"].is_object() {
        spec["components"]["schemas"] = json!({});
    }
    // The engine's own `Problem` (graphersal-serve 0.12) has the same shape: kept when present.
    if spec["components"]["schemas"].get("Problem").is_none() {
        spec["components"]["schemas"]["Problem"] = problem_schema();
    }
    if let Some(responses) = spec["components"]["responses"].as_object_mut() {
        for (key, response) in access_responses() {
            responses.insert(key.to_string(), response);
        }
    }
    let shared = spec["components"]["responses"].clone();
    if let Some(paths) = spec["paths"].as_object_mut() {
        paths.retain(|path, _| !is_not_mounted(path));
        for (path, item) in paths.iter_mut() {
            let Some(item) = item.as_object_mut() else {
                continue;
            };
            for (method, operation) in item.iter_mut() {
                if !METHODS.contains(&method.as_str()) {
                    continue;
                }
                patch_operation(operation, method, path, &shared);
            }
        }
    }
}

/// The part of a database's description that names the database: `info` and `servers` of the
/// patched `spec` ([`patch_database_paths`]) for the database (or alias) `name` of the server at
/// `base_url`.
fn frame_database_doc(
    spec: &mut Value,
    file: DatabaseFile,
    base_url: &str,
    name: &str,
    anonymous: bool,
) {
    let engine_version = spec["info"]["version"].clone();
    let conventions = spec["info"]["description"]
        .as_str()
        .and_then(|text| text.split_once("Conventions:"))
        .map(|(_, rest)| format!("\n\nConventions of the engine's API:{rest}"))
        .unwrap_or_default();
    let anonymous_text = if anonymous {
        " This database is open to anonymous requests too (an anonymous grant, or access \
         control off): the security alternatives include none."
    } else {
        ""
    };
    let (title, summary, lead) = match file {
        DatabaseFile::Data => (
            format!("graphersal-server database '{name}': data access"),
            format!(
                "The public data-access HTTP API (`/api/v1/`) of the database '{name}' on a \
                 graphersal-server: queries (Gremlin, GQL, saved queries), their profiling, \
                 reads and the change feed."
            ),
            format!(
                "**Public, versioned.** The data-access part of the HTTP API of the database \
                 `{name}` served by graphersal-server below `/db/{name}/`: the engine's \
                 `openapi.json`. The database management (schema writes, catalog, jobs, Store, \
                 reports) is described in `/db/{name}/openapi-admin.json`."
            ),
        ),
        DatabaseFile::Admin => (
            format!("graphersal-server database '{name}': database management"),
            format!(
                "The public database-management HTTP API (`/api/v1/`) of the database '{name}' \
                 on a graphersal-server: schema writes, catalog, jobs, Store, reports."
            ),
            format!(
                "**Public, versioned.** The management part of the HTTP API of the database \
                 `{name}` served by graphersal-server below `/db/{name}/`: the engine's \
                 `openapi-admin.json`. The data access (queries, reads) is described in \
                 `/db/{name}/openapi.json`."
            ),
        ),
        DatabaseFile::Ui => (
            format!(
                "graphersal-server database '{name}': UI-internal endpoints (NOT A PUBLIC API, \
                 EXPERIMENTAL)"
            ),
            format!(
                "The endpoints only Graphersal's own playground uses (`/api/ui/`) on the \
                 database '{name}': not a public API, may change in any release."
            ),
            format!(
                "**NOT A PUBLIC API.** The endpoints of the database `{name}` that only \
                 Graphersal's own playground uses (`/db/{name}/api/ui/...`): the engine's \
                 `openapi-ui.json`. They may change or disappear in any release without a \
                 deprecation window; do not build a client on them."
            ),
        ),
    };
    let mut info = json!({
        "title": title,
        "version": env!("CARGO_PKG_VERSION"),
        "summary": summary,
        "description": format!(
            "{lead} (graphersal-serve {engine_version}; `info.version` is the server's). Every \
             path below is relative to the server URL in `servers`. The paths under `/api/v1/` \
             (`/api/ui/` for the UI's) are the current ones; the former unversioned `/api/...` \
             paths are deprecated aliases (`deprecated: true`, `x-deprecated-since`, \
             `x-replacement`; answers with the headers `Deprecation` and `Link`), as the \
             engine keeps them.\n\n\
             **Security.** Send a user token as `Authorization: Bearer <64 hex digits>` \
             (`bearerAuth`), or the browser session cookie `gs_session` of the server's login \
             (`sessionCookie`). The access layer answers before the database: anonymous \
             without a grant gets `401` for every name; a caller without a grant on the name \
             gets `404` as if the database did not exist; a database that is not loaded \
             answers `409` (`503` with `Retry-After: 1` while it loads). The server's own \
             answers are problem documents (`application/problem+json`, schema `Problem`); the \
             engine's keep their own form. A read grant reaches every operation, but the writing ones \
             (`x-graphersal-access: write`) answer `409` and the queries \
             (`x-graphersal-access: query`) run under the reading authorizer. Wrong \
             credentials are `401`, never anonymous.{anonymous_text}\n\n\
             The server's own routes (login, the caller's databases, the admin API) are \
             described at `/openapi.json` of the server.{conventions}",
            engine_version = engine_version.as_str().unwrap_or("?"),
        ),
        "license": {"name": "Apache-2.0", "identifier": "Apache-2.0"},
        "x-graphersal-database": name,
        "x-graphersal-database-file": file.as_str(),
        "x-graphersal-engine-version": engine_version,
    });
    if file == DatabaseFile::Ui {
        info["x-experimental"] = json!(true);
        info["x-internal"] = json!(true);
    }
    spec["info"] = info;
    spec["servers"] = json!([{
        "url": format!("{}/db/{name}", trim_base(base_url)),
        "description": format!("the database '{name}' on this graphersal-server"),
    }]);
}

/// One operation of a database's description, patched (module docs).
fn patch_operation(operation: &mut Value, method: &str, path: &str, shared: &Value) {
    let access = access_class(operation, method, path);
    let Some(op) = operation.as_object_mut() else {
        return;
    };
    op.insert("x-graphersal-access".to_string(), json!(access));
    let note = match access {
        "write" => " **Writes:** needs a write grant; a read grant answers `409`.",
        "query" => {
            " **Query:** a read grant runs it under the reading authorizer (a write fails and \
             changes nothing); a write grant may write."
        }
        _ => " Needs a read grant.",
    };
    let description = op
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    op.insert(
        "description".to_string(),
        json!(format!("{description}{note}")),
    );
    let spec_route = is_spec_path(path);
    let responses = op
        .entry("responses")
        .or_insert_with(|| json!({}))
        .as_object_mut();
    let Some(responses) = responses else {
        return;
    };
    merge_response(responses, "401", "AccessUnauthorized", shared);
    merge_response(responses, "404", "AccessNotFound", shared);
    if !spec_route {
        let conflict = if access == "write" {
            "AccessConflictWrite"
        } else {
            "AccessConflict"
        };
        merge_response(responses, "409", conflict, shared);
        if path != "/mcp" {
            merge_response(responses, "503", "AccessLoading", shared);
        }
    }
    if path == "/mcp" {
        merge_response(responses, "503", "McpOff", shared);
        let text = op
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        op.insert(
            "description".to_string(),
            json!(format!(
                "{text} On graphersal-server: `404` when `server.toml [mcp] enabled = false` or \
                 `mcp.toml` hides this name from MCP, `503` while `mcp.toml` switches MCP off; \
                 a name MCP serves read-only is marked read-only whatever the grant."
            )),
        );
    }
}

/// `read`, `query` or `write`: a writing route is one whose `409` is the engine's refusal of a
/// request marked read-only (`E409ReadOnlyRequest`, `E409Write`); a query runs a script.
fn access_class(operation: &Value, method: &str, path: &str) -> &'static str {
    if QUERY_OPERATIONS.contains(&(method, path)) {
        return "query";
    }
    let conflict = operation["responses"]["409"]["$ref"]
        .as_str()
        .unwrap_or_default();
    if conflict.ends_with("/E409ReadOnlyRequest") || conflict.ends_with("/E409Write") {
        "write"
    } else {
        "read"
    }
}

/// Puts the shared response `name` at `code`; an answer the engine already describes at that
/// code is kept beside it in one description (both can happen).
fn merge_response(responses: &mut Map<String, Value>, code: &str, name: &str, shared: &Value) {
    let ours = json!({ "$ref": format!("#/components/responses/{name}") });
    let Some(existing) = responses.get(code) else {
        responses.insert(code.to_string(), ours);
        return;
    };
    let theirs = describe(existing, shared);
    let mine = describe(&ours, shared);
    let mut content = existing["content"].as_object().cloned().unwrap_or_default();
    content.insert(
        crate::problem::PROBLEM_CONTENT_TYPE.to_string(),
        json!({"schema": {"$ref": "#/components/schemas/Problem"}}),
    );
    responses.insert(
        code.to_string(),
        json!({
            "description": format!("{mine} Or, from the database's engine: {theirs}"),
            "content": content,
        }),
    );
}

/// The description of a response object (a `$ref` into `components.responses` resolved).
fn describe(response: &Value, shared: &Value) -> String {
    let resolved = match response["$ref"].as_str() {
        Some(target) => target
            .strip_prefix("#/components/responses/")
            .map_or(&Value::Null, |name| &shared[name]),
        None => response,
    };
    resolved["description"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The security schemes of both descriptions (the server's own carries the same).
fn security_schemes() -> Value {
    json!({
        "bearerAuth": {
            "type": "http",
            "scheme": "bearer",
            "description": "A user token: 64 hex digits (256 random bits), shown once by \
                            `graphersal-server user add` / `user token` or the admin API. The \
                            console's operator token (`server.run`) works the same.",
        },
        "sessionCookie": {
            "type": "apiKey",
            "in": "cookie",
            "name": crate::access::SESSION_COOKIE,
            "description": "The browser session cookie `POST /api/ui/login` sets (HttpOnly, \
                            SameSite=Strict).",
        },
    })
}

/// The schema of the server's error answers (`components.schemas.Problem` of
/// `openapi/server.json`): a problem document of RFC 9457 ([`crate::problem`]), added to a
/// database's description for the access layer's answers.
fn problem_schema() -> Value {
    // One definition: the server's own file (also what `client.json` merges, which fails on two
    // different definitions of one component).
    serde_json::from_str::<Value>(SERVER_SPEC)
        .map(|spec| spec["components"]["schemas"]["Problem"].clone())
        .unwrap_or(Value::Null)
}

/// The access layer's answers added to every operation of a database's description.
fn access_responses() -> [(&'static str, Value); 6] {
    let error = |description: &str| {
        json!({
            "description": description,
            "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/Problem"}}},
        })
    };
    [
        (
            "AccessUnauthorized",
            json!({
                "description": "graphersal-server: no credentials and no anonymous grant on \
                                this name (`401` for EVERY name, so nothing about existence \
                                leaks; code `2501`, `details.login: \"/\"`, with \
                                `WWW-Authenticate: Bearer`), or a token nobody holds (`2502`), \
                                or an ended session cookie (`2503`).",
                "headers": {"WWW-Authenticate": {"schema": {"type": "string"}}},
                "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/Problem"}}},
            }),
        ),
        (
            "AccessNotFound",
            error(
                "graphersal-server: no database or alias of this name, or one the caller has \
                 no grant on (it does not exist for the caller).",
            ),
        ),
        (
            "AccessConflict",
            error(
                "graphersal-server: the database is not loaded (code `7503`; failed `7504`, \
                 needs an embedding model `7505`; `details.state`; an admin loads it: `POST \
                 /api/v1/admin/databases/<name>/load`).",
            ),
        ),
        (
            "AccessConflictWrite",
            error(
                "graphersal-server: the database is not loaded (code `7503`, `7504`, `7505`; \
                 `details.state`), or the caller has only a read grant (`the graph is served \
                 read-only: writes are refused`; ask for write access), or the database is \
                 read-only.",
            ),
        ),
        (
            "AccessLoading",
            json!({
                "description": "graphersal-server: the database is loading (code `7002`); \
                                retry (`Retry-After: 1`).",
                "headers": {"Retry-After": {"schema": {"type": "string"}}},
                "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/Problem"}}},
            }),
        ),
        (
            "McpOff",
            error(
                "graphersal-server: `mcp.toml` switches MCP off (code `7508`, `Retry-After` \
                 absent), or the database is loading (code `7002`, `Retry-After: 1`).",
            ),
        ),
    ]
}

/// Whether the engine's `path` is one the server does not serve below a mount.
fn is_not_mounted(path: &str) -> bool {
    NOT_MOUNTED.iter().any(|not| {
        if not.ends_with('/') {
            path.starts_with(not)
        } else {
            path == *not
        }
    })
}

/// `base` without trailing `/`.
fn trim_base(base: &str) -> &str {
    base.trim_end_matches('/')
}

/// The scheme clients use (`[http] public_scheme`).
pub(crate) fn scheme(public: PublicScheme) -> &'static str {
    match public {
        PublicScheme::Https => "https",
        PublicScheme::Http => "http",
    }
}

/// The base URL of a request: `<scheme>://<Host>`; `None` without a `Host` (the Host check
/// refuses that before).
pub(crate) fn request_base_url(https: bool, host: Option<&str>) -> Option<String> {
    let host = host?.trim();
    if host.is_empty() {
        return None;
    }
    Some(format!("{}://{host}", if https { "https" } else { "http" }))
}

/// The base URL `graphersal-server openapi` writes (module docs): `server` (a URL, or a bare
/// `host[:port]` that gets the public scheme), else the first `[http] allowed_hosts` name,
/// else the listen address (`0.0.0.0` named as `127.0.0.1`).
pub fn offline_base_url(config: &ServerConfig, server: Option<&str>) -> String {
    let scheme = scheme(config.http.public_scheme);
    if let Some(server) = server.map(str::trim).filter(|s| !s.is_empty()) {
        if server.contains("://") {
            return trim_base(server).to_string();
        }
        return format!("{scheme}://{}", trim_base(server));
    }
    if let Some(host) = config.http.allowed_hosts.first() {
        return format!("{scheme}://{host}");
    }
    let listen = config.listen.trim();
    let listen = listen
        .strip_prefix("0.0.0.0:")
        .map(|port| format!("127.0.0.1:{port}"))
        .or_else(|| {
            listen
                .strip_prefix("[::]:")
                .map(|port| format!("[::1]:{port}"))
        })
        .unwrap_or_else(|| listen.to_string());
    format!("{scheme}://{listen}")
}

/// The description `graphersal-server openapi --dir DIR [--db NAME] [--server URL]` writes,
/// read from the directory without a running server: the server's, or the database (or alias)
/// `db`'s data access (unknown name: [`ServerError::NotFound`]), with the base URL of
/// [`offline_base_url`]: [`offline_spec_file`] of [`DatabaseFile::Data`].
pub fn offline_spec(
    dir: &crate::layout::ServerDir,
    db: Option<&str>,
    server: Option<&str>,
) -> Result<Value, ServerError> {
    offline_spec_file(dir, db, DatabaseFile::Data, server)
}

/// The description `graphersal-server openapi --dir DIR [--db NAME [--file data|admin|ui]]
/// [--server URL]` writes, read from the directory without a running server: the server's
/// (no `db`: `file` is not used), or the database (or alias) `db`'s description `file`
/// (unknown name: [`ServerError::NotFound`]), with the base URL of [`offline_base_url`].
pub fn offline_spec_file(
    dir: &crate::layout::ServerDir,
    db: Option<&str>,
    file: DatabaseFile,
    server: Option<&str>,
) -> Result<Value, ServerError> {
    // A look never upgrades: an older directory format is refused with a help.
    crate::dir_format::require_current(dir)?;
    let config = dir.load_config()?;
    let base = offline_base_url(&config, server);
    let Some(name) = db else {
        return server_spec(&base);
    };
    let registry = crate::registry::Registry::peek(dir)?;
    let entry = registry.resolve(name)?;
    let name = crate::names::fold(name);
    let anonymous = !config.access.enabled
        || crate::access::AccessFile::read(dir)?.is_some_and(|file| {
            file.granted_level_via(&crate::access::Principal::anonymous(), &name, &entry.name)
                != crate::access::Level::None
        });
    Ok(database_spec_of(
        file,
        &engine_spec_of(file)?,
        &base,
        &name,
        anonymous,
    ))
}

/// The error of a hand-written description that does not parse (a build bug; the tests catch
/// it first).
fn invalid(which: &str, err: serde_json::Error) -> ServerError {
    ServerError::Serve {
        name: format!("openapi/{which}.json"),
        message: format!("the {which} API description does not parse: {err}"),
    }
}

#[cfg(test)]
#[path = "openapi_tests.rs"]
pub(crate) mod tests;
