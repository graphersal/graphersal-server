//! The server's own admin routes (round 3 B2): what `graphersal-server status` and `stop` ask
//! a running server.
//!
//! - `GET /api/v1/admin/server`: the running server itself (any admin): `version`, `allocator`
//!   and `libc` (the build's global allocator and C library: [`crate::allocator`]), `pid`,
//!   `address`, `url`, `directory`, `started_at` (RFC 3339 UTC), `uptime_ms`,
//!   `databases {total, loaded, loading}` (names), `aliases` (count), `memory` (round 3 B5:
//!   the process's resident memory, the loaded databases' memory, the machine's total and
//!   available memory, the engine's memory ceiling with its source and the configured
//!   `[limits] memory_limit`/`memory_headroom`, and "free under the limit"; the fields and how
//!   each is measured: [`crate::usage`]; a figure the process does not know is `null`),
//!   `restart_pending` (round 4 B-SETTINGS: the `server.toml` keys whose change waits for a
//!   restart, [`crate::server_settings::LiveConfig::pending`]), `readers` (the reader threads
//!   every loaded database gets, `[limits] readers` resolved), `query_cache_capacity` (the
//!   query texts each thread keeps compiled per cache, as the engine applies it now:
//!   `[limits] query_cache_capacity`, else the engine's default 256), `directory_format` (the server
//!   directory's `format`, the `supported` one, `upgraded_at_start` and `last_upgrade`:
//!   [`crate::dir_format::DirectoryUpgrade`] or `null`).
//! - `POST /api/v1/admin/shutdown`: the server answers `202 {"stopping": true, "pid"}` and then
//!   stops exactly as on Ctrl+C or SIGTERM (the same graceful path in the process that owns
//!   it: [`crate::serve::StopHook`]). Only the operator (the token of `server.run`) or a user
//!   with the admin role may ask; the admin principal `everyone` of a server with access
//!   control off may not (stopping needs real credentials even then), `403`. A server started
//!   without a stop hook (a library caller that did not give one) answers `409`. The request
//!   is audited (`server shutdown requested`, with the actor).

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use graphersal_serve::{Method, Response};
use serde_json::{Value, json};

use crate::access::{Access, Principal, PrincipalKind};
use crate::audit::AuditEvent;
use crate::loader::Loader;
use crate::problem::{Problem, ProblemResponse, codes};
use crate::registry::DbState;
use crate::serve::StopHook;
use crate::usage::{MemoryFigures, MemorySettings, memory_json};

/// The admin endpoint of the server itself (below `/api/v1/admin/`).
pub(crate) const SERVER: &str = "server";
/// The admin endpoint that stops the server (below `/api/v1/admin/`).
pub(crate) const SHUTDOWN: &str = "shutdown";

/// What the router knows about the server it routes for (set at start).
#[derive(Debug, Clone)]
pub(crate) struct ServerFacts {
    /// The bound address.
    pub(crate) address: std::net::SocketAddr,
    /// The URL a browser on this machine opens.
    pub(crate) url: String,
    /// When the server started (wall clock).
    pub(crate) started: SystemTime,
    /// When the server started (monotonic, for the uptime).
    pub(crate) started_instant: Instant,
    /// `server.toml`'s memory settings as applied at start (`None`: not known, a router of
    /// the unit tests).
    pub(crate) memory: Option<MemorySettings>,
    /// The directory format upgrade the start ran, if any ([`crate::dir_format`]).
    pub(crate) directory_upgrade: Option<crate::dir_format::DirectoryUpgrade>,
}

impl ServerFacts {
    /// The facts of a server listening on `address` with `url`, starting now.
    pub(crate) fn now(address: std::net::SocketAddr, url: String) -> Self {
        Self {
            address,
            url,
            started: SystemTime::now(),
            started_instant: Instant::now(),
            memory: None,
            directory_upgrade: None,
        }
    }

    /// The facts with `server.toml`'s memory settings (`[limits] memory_limit`,
    /// `memory_headroom`).
    pub(crate) fn with_memory(mut self, settings: MemorySettings) -> Self {
        self.memory = Some(settings);
        self
    }

    /// The facts with the directory format upgrade the start ran.
    pub(crate) fn with_directory_upgrade(
        mut self,
        upgrade: Option<crate::dir_format::DirectoryUpgrade>,
    ) -> Self {
        self.directory_upgrade = upgrade;
        self
    }

    /// The start time in Unix milliseconds.
    pub(crate) fn started_at_ms(&self) -> u64 {
        unix_ms(self.started)
    }
}

/// `time` in Unix milliseconds (0 before the epoch).
pub(crate) fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The answer of `method endpoint` when `endpoint` is one of this module's (module docs);
/// `None` for every other admin endpoint. `principal` is an admin (the router checked).
pub(crate) fn route(
    facts: Option<&ServerFacts>,
    hook: Option<&StopHook>,
    (loader, access): (&Loader, &Access),
    principal: &Principal,
    method: &Method,
    endpoint: &str,
) -> Option<Response> {
    let read = matches!(method, Method::Get | Method::Head);
    match endpoint {
        SERVER if read => Some(Response::json(200, &server_json(facts, loader))),
        SHUTDOWN if *method == Method::Post => Some(shutdown(hook, access, principal)),
        SERVER | SHUTDOWN => Some(
            Problem::new(
                codes::METHOD_NOT_ALLOWED,
                format!("method {method} is not allowed on /api/v1/admin/{endpoint}"),
            )
            .response(),
        ),
        _ => None,
    }
}

/// `GET /api/v1/admin/server` (module docs).
fn server_json(facts: Option<&ServerFacts>, loader: &Loader) -> Value {
    let registry = loader.registry();
    let entries = registry.list();
    let names = |wanted: fn(&DbState) -> bool| -> Vec<String> {
        entries
            .iter()
            .filter(|e| wanted(&e.state))
            .map(|e| e.name.clone())
            .collect()
    };
    let loaded = names(DbState::is_open);
    let loading = names(|state| matches!(state, DbState::Loading));
    let maintenance = names(|state| matches!(state, DbState::Maintenance { .. }));
    let unclean = match loader.recovery() {
        Some(recovery) => recovery.current(),
        None => crate::recovery::read_report(registry.dir()),
    };
    let figures = MemoryFigures::now(loader.memory());
    // The memory settings the server applies now (a settings change applies them at runtime),
    // and the server.toml keys that wait for a restart (round 4 B-SETTINGS).
    let live = loader.live_config();
    let memory = match live {
        Some(live) => {
            let applied = live.applied();
            Some(MemorySettings {
                limit: applied.limits.memory_limit,
                headroom: applied.limits.memory_headroom,
            })
        }
        None => facts.and_then(|f| f.memory),
    };
    let restart_pending: Vec<&str> = match (live, registry.dir().load_config()) {
        (Some(live), Ok(file)) => live.pending(&file),
        _ => Vec::new(),
    };
    json!({
        "server": crate::router::SERVER_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "allocator": crate::allocator::NAME,
        "libc": crate::allocator::libc(),
        "pid": std::process::id(),
        "address": facts.map(|f| f.address.to_string()),
        "url": facts.map(|f| f.url.clone()),
        "directory": registry.dir().root().display().to_string(),
        "started_at": crate::wire::instant(facts.map(ServerFacts::started_at_ms)),
        "uptime_ms": facts.map(|f| {
            u64::try_from(f.started_instant.elapsed().as_millis()).unwrap_or(u64::MAX)
        }),
        "databases": {
            "total": entries.len(),
            "loaded": loaded,
            "loading": loading,
            "maintenance": maintenance,
        },
        "unclean_shutdown": unclean
            .and_then(|r| serde_json::to_value(r).ok())
            .map(crate::wire::snake_keys),
        "aliases": registry.aliases().len(),
        "memory": memory_json(memory.as_ref(), &figures),
        "restart_pending": restart_pending,
        "readers": loader.readers(),
        "query_cache_capacity": crate::limits::query_cache_in_effect(),
        "directory_format": {
            "format": crate::dir_format::format_of(registry.dir()).ok(),
            "supported": crate::dir_format::supported_format(),
            "upgraded_at_start": facts
                .and_then(|f| f.directory_upgrade.as_ref())
                .and_then(|u| serde_json::to_value(u).ok())
                .map(crate::wire::snake_keys),
            "last_upgrade": crate::dir_format::last_upgrade(registry.dir())
                .and_then(|u| serde_json::to_value(u).ok())
                .map(crate::wire::snake_keys),
        },
    })
}

/// `POST /api/v1/admin/shutdown` (module docs).
fn shutdown(hook: Option<&StopHook>, access: &Access, principal: &Principal) -> Response {
    if principal.kind == PrincipalKind::Everyone {
        return Problem::new(
            codes::OPERATOR_REQUIRED,
            "stopping the server needs the operator token or an admin user's token, also with \
             access control off",
        )
        .with_help(
            "run graphersal-server stop --dir DIR as the directory's owner (the operator token \
             of server.run), or send an admin user's token",
        )
        .response();
    }
    let Some(hook) = hook else {
        return Problem::new(
            codes::NOT_STOPPABLE,
            "this server cannot be stopped through its API: the process that started it gave \
             no stop hook",
        )
        .with_help(
            "stop it in the process that runs it (Ctrl+C or SIGTERM for graphersal-server serve)",
        )
        .response();
    };
    access
        .audit_as(principal)
        .record(AuditEvent::ShutdownRequested {});
    tracing::info!(
        target: "graphersal_server",
        "shutdown requested through the admin API by {}",
        principal.id
    );
    // The process that owns the server stops it (the Ctrl+C path), which lets this request
    // finish first: running requests get their grace period.
    hook.request();
    Response::json(202, &json!({ "stopping": true, "pid": std::process::id() }))
}
