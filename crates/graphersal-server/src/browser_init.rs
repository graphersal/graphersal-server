//! The initialization in the browser (`serve --init-in-browser`,
//! `GRAPHERSAL_SERVER_INIT_IN_BROWSER=1`; [`crate::serve::ServeOptions::with_init_in_browser`]).
//!
//! Without it, the first start on a directory without `access.toml` makes the first admin and
//! prints its token once on stderr: in a container platform that ships its logs to a central
//! store, the admin token would leave the environment and stay in the logs. With it, a
//! directory that is not initialized (no `access.toml`: missing, empty, or a server directory
//! without one; [`awaits_init`]) is not touched at start: nothing is created, no token is
//! made. The server listens and answers
//!
//! - the probes: `/healthz` `200 {"status": "ok", "initialized": false}`, `/readyz` `200
//!   {"status": "ready", "initialized": false}` (a Kubernetes pod becomes ready);
//! - the web UI (the playground shell at `/`, the `server` profile's files): `GET /api/info`
//!   names the profile's initialization view (`initialized: false`), its one tab
//!   (`ui/init-tab.js`) offers the "Initialize" button;
//! - `GET /api/ui/init` (`{"initialized": false}`) and `POST /api/ui/init`;
//! - every other request (the API, MCP, the database routes): `503`, code 7511
//!   (`server_not_initialized`, not retryable).
//!
//! The first `POST /api/ui/init` runs the same initialization as `graphersal-server init` on the
//! directory ([`ServerDir::init`]: the layout, `server.toml` when missing, `access.toml` with
//! the first admin), then the rest of the server's start that needs the directory (the lock,
//! `server.run`, the registry scan, the access state, the loader, the open record, the model
//! adoption: [`BrowserInit::initialize`]), and answers `{"initialized": true, "user", "token"}`:
//! the first admin's token, ONCE, in this answer only (never logged, never in an audit text;
//! `access.toml` keeps its hash). The audit records `server initialized via the browser`. From
//! then on the same process serves as if it had started on the initialized directory. The
//! requests are serialized: exactly one wins; any later `POST` (and every `POST` of a server
//! that started initialized) is `409`, code 7512 (`already_initialized`); `GET` answers
//! `{"initialized": true}`.
//!
//! A failure after the first admin was made removes its `access.toml` again (a token nobody
//! saw must not close the directory for good), so a later `POST` can try again.
//!
//! Anyone who reaches an uninitialized server can initialize it: the `Host`/`Origin` checks run
//! as on every request (no other site's page can post it), and the operator should initialize
//! right after the start (the book's "Running in Docker" page).

use std::sync::{Arc, Mutex, OnceLock};

use graphersal_serve::{HostCheck, Method, Request, Response};
use serde_json::json;

use crate::access::{Access, FirstAdmin, Secret};
use crate::audit::{Audit, AuditEvent};
use crate::error::ServerError;
use crate::layout::ServerDir;
use crate::loader::Loader;
use crate::lock::ServerLock;
use crate::problem::{Problem, codes};
use crate::registry::Registry;
use crate::router::Router;
use crate::run_file::RunInfo;
use crate::serve::Adoption;
use crate::sessions::FileSessions;

/// The endpoint (unversioned, [`crate::api_version`]; served at `/api/ui/init`).
pub(crate) const INIT: &str = "/api/init";

/// Whether `dir` waits for its initialization: it has no `access.toml`, and it is missing, an
/// empty directory or a server directory (`server.toml`). `Err`: something else is there (a
/// file, a directory with other files), [`ServerError::NotServerDir`] as `serve` answers it.
pub(crate) fn awaits_init(dir: &ServerDir) -> Result<bool, ServerError> {
    if dir.access_path().exists() {
        return Ok(false);
    }
    let root = dir.root();
    match std::fs::metadata(root) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(ServerError::io("read", root, err)),
        Ok(meta) if !meta.is_dir() => Err(ServerError::NotServerDir {
            path: root.to_path_buf(),
        }),
        Ok(_) if dir.config_path().is_file() => Ok(true),
        Ok(_) => {
            let mut entries = std::fs::read_dir(root)
                .map_err(|err| ServerError::io("read directory", root, err))?;
            if entries.next().is_some() {
                Err(ServerError::NotServerDir {
                    path: root.to_path_buf(),
                })
            } else {
                Ok(true)
            }
        }
    }
}

/// What the listener of a server waiting for its initialization knows (the rest of the start
/// needs it).
pub(crate) struct Listening {
    /// The bound address.
    pub(crate) address: std::net::SocketAddr,
    /// The URL a browser on this machine opens.
    pub(crate) url: String,
    /// Whether `--listen` gave the address (the settings' `listen` key).
    pub(crate) listen_given: bool,
    /// The listener's `Host`/`Origin` checks (every database context gets them).
    pub(crate) host_check: HostCheck,
    /// When the server started (`server.run`).
    pub(crate) started_at_ms: u64,
    /// `serve --readers`.
    pub(crate) readers: Option<crate::limits::Readers>,
    /// [`crate::serve::ServeOptions::with_exit_after_stop`].
    pub(crate) exit_after_stop: bool,
}

/// The registry, the loader and the access state [`BrowserInit::bring_up`] opens.
type OpenParts = (Arc<Registry>, Arc<Loader>, Arc<Access>);

/// The initialization a server waits for (module docs).
pub(crate) struct BrowserInit {
    dir: ServerDir,
    listening: Listening,
    /// Held by the `POST` that initializes: the requests are serialized.
    gate: Mutex<()>,
    /// What the initialization made; set once.
    done: OnceLock<Initialized>,
}

/// The parts of the server's start the initialization made ([`crate::serve::Running`] reads
/// them from here).
pub(crate) struct Initialized {
    /// `server.lock` (taken by the stop).
    pub(crate) lock: Mutex<Option<ServerLock>>,
    /// The scanned registry.
    pub(crate) registry: Arc<Registry>,
    /// The loader of the databases.
    pub(crate) loader: Arc<Loader>,
    /// The access state.
    pub(crate) access: Arc<Access>,
    /// The background model adoption (taken by the stop).
    pub(crate) adoption: Mutex<Option<Adoption>>,
}

/// The value of `slot`, taken (a poisoned lock is still taken from).
pub(crate) fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    match slot.lock() {
        Ok(mut guard) => guard.take(),
        Err(poisoned) => poisoned.into_inner().take(),
    }
}

/// Why `POST /api/ui/init` did not initialize.
enum Refused {
    /// The directory is initialized already.
    Already,
    /// The server is stopping.
    Stopping,
    /// The initialization failed.
    Failed(ServerError),
}

impl BrowserInit {
    /// The initialization of `dir` by a server listening as `listening`.
    pub(crate) fn new(dir: ServerDir, listening: Listening) -> Self {
        Self {
            dir,
            listening,
            gate: Mutex::new(()),
            done: OnceLock::new(),
        }
    }

    /// What the initialization made, once it ran.
    pub(crate) fn done(&self) -> Option<&Initialized> {
        self.done.get()
    }

    /// Whether the server still waits for its initialization.
    pub(crate) fn pending(&self) -> bool {
        self.done.get().is_none()
    }

    /// Initializes the directory and completes the server's start on it (module docs): the
    /// first admin, whose token the caller hands out once.
    fn initialize(&self, router: &Router) -> Result<FirstAdmin, Refused> {
        let _gate = match self.gate.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !self.pending() {
            return Err(Refused::Already);
        }
        if router.lifecycle.state() == graphersal_serve::Lifecycle::Stopping {
            return Err(Refused::Stopping);
        }
        // The same initialization as `graphersal-server init` (its audit records the first
        // admin with the last four characters of the token only).
        let report = crate::layout::ServerDir::init(self.dir.root()).map_err(Refused::Failed)?;
        // `init`, or another server, made the first admin meanwhile: its token is not ours to
        // show.
        let Some(first) = report.first_admin else {
            return Err(Refused::Already);
        };
        match self.bring_up(&report.dir, router) {
            Ok(initialized) => {
                Audit::default().record(AuditEvent::ServerInitialized {
                    via: "the browser".to_string(),
                });
                // Only this request (under the gate) sets it.
                let _ = self.done.set(initialized);
                Ok(first)
            }
            Err(err) => {
                // A first admin nobody will see must not close the directory for good.
                let _ = std::fs::remove_file(&first.path);
                Err(Refused::Failed(err))
            }
        }
    }

    /// The part of [`crate::serve::start`] after the bind on the initialized `dir`: the lock,
    /// the configuration's process settings, the backup root, `server.run`, the registry scan,
    /// the loader, the access state, the router made ready, the open record, the auto-loads and
    /// the model adoption.
    fn bring_up(&self, dir: &ServerDir, router: &Router) -> Result<Initialized, ServerError> {
        let listening = &self.listening;
        crate::security::check(dir)?;
        crate::dir_format::check(dir)?;
        let lock = ServerLock::acquire(dir)?;
        crate::dir_format::upgrade(
            dir,
            &lock,
            &Audit::default()
                .with_actor(Some(crate::access::OPERATOR.to_string()))
                .with_os_user(crate::security::os_user()),
        )?;
        let config = dir.load_config()?;
        let config_error = |message: String| ServerError::Config {
            path: dir.config_path(),
            message,
        };
        crate::limits::apply_memory_ceiling(
            config.limits.memory_limit,
            config.limits.memory_headroom,
        )
        .map_err(config_error)?;
        crate::limits::apply_query_cache_capacity(config.limits.query_cache_capacity)
            .map_err(config_error)?;
        let backup_root = dir.ensure_backup_root(&dir.backup_root(&config))?;
        let mcp_control = Arc::new(crate::mcp_control::McpControl::open(dir)?);
        let operator = Secret::generate().map_err(|message| ServerError::Random { message })?;
        let operator_hash = operator.hash();
        RunInfo::new(listening.address, listening.url.clone())
            .with_operator_token(operator)
            .with_started_at_ms(listening.started_at_ms)
            .write(dir)?;
        let made = self.open_parts(
            dir,
            &config,
            (backup_root, mcp_control),
            operator_hash,
            router,
        );
        let (registry, loader, access) = match made {
            Ok(parts) => parts,
            Err(err) => {
                let _ = RunInfo::remove(dir);
                return Err(err);
            }
        };
        loader.set_open_record(Arc::new(crate::recovery::OpenRecord::new(
            dir.clone(),
            listening.started_at_ms,
        )));
        loader.auto_load();
        let adoption = crate::serve::start_adoption(&loader);
        tracing::info!(
            target: "graphersal_server",
            "initialized {} in the browser: serving on {}",
            dir.root().display(),
            listening.url
        );
        Ok(Initialized {
            lock: Mutex::new(Some(lock)),
            registry,
            loader,
            access,
            adoption: Mutex::new(adoption),
        })
    }

    /// The registry, the loader and the access state of `dir`, the router made ready on them.
    fn open_parts(
        &self,
        dir: &ServerDir,
        config: &crate::config::ServerConfig,
        (backup_root, mcp_control): (std::path::PathBuf, Arc<crate::mcp_control::McpControl>),
        operator_hash: crate::access::TokenHash,
        router: &Router,
    ) -> Result<OpenParts, ServerError> {
        let listening = &self.listening;
        let mcp = crate::mcp::persistent_endpoint(&config.mcp, dir, mcp_control.usage().clone());
        let registry = Registry::scan(dir)?;
        let loader = Loader::with_backup_root(
            registry.clone(),
            listening.host_check.clone(),
            mcp,
            Some(backup_root),
        );
        loader.set_mcp_control(mcp_control);
        loader.set_readers(listening.readers.unwrap_or(config.limits.readers).count());
        let live = Arc::new(
            crate::server_settings::LiveConfig::new(config.clone())
                .with_listening(listening.address, listening.listen_given),
        );
        loader.set_live_config(live.clone());
        loader.set_keep_graphs_at_stop(listening.exit_after_stop);
        loader.set_recovery(Arc::new(crate::recovery::Recovery::open(dir)));
        let (access, _) = Access::open_with_limits(
            dir,
            Some(operator_hash),
            Arc::new(FileSessions::open(dir)),
            config.sessions.limits(),
            Audit::default().with_os_user(crate::security::os_user()),
        )?;
        let access = Arc::new(access);
        live.set_access(access.clone());
        router
            .ready(loader.clone(), access.clone())
            .map_err(|err| ServerError::Thread {
                message: err.to_string(),
            })?;
        Ok((registry, loader, access))
    }
}

/// `GET`/`POST /api/ui/init` (module docs); `init`: the initialization this server waits for or
/// ran, `None` when it started initialized.
pub(crate) fn answer(
    init: Option<&BrowserInit>,
    router: &Router,
    request: &Request<'_>,
    shown: &str,
) -> Response {
    let pending = init.is_some_and(BrowserInit::pending);
    let answer = match request.method() {
        Method::Get | Method::Head => Ok(Response::json(200, &json!({ "initialized": !pending }))),
        Method::Post => match init.filter(|init| init.pending()) {
            None => Err(already()),
            Some(init) => match init.initialize(router) {
                Ok(first) => Ok(Response::json(
                    200,
                    &json!({
                        "initialized": true,
                        "user": first.name,
                        "token": first.token.expose(),
                    }),
                )),
                Err(Refused::Already) => Err(already()),
                Err(Refused::Stopping) => {
                    Err(Problem::new(codes::STOPPING, "the server is stopping"))
                }
                Err(Refused::Failed(err)) => {
                    tracing::error!(
                        target: "graphersal_server",
                        "the initialization in the browser failed: {err}"
                    );
                    Err(Problem::from(err))
                }
            },
        },
        method => Err(Problem::new(
            codes::METHOD_NOT_ALLOWED,
            format!("method {method} is not allowed on {shown}"),
        )),
    };
    answer.unwrap_or_else(|problem| {
        use crate::problem::ProblemResponse;
        crate::problem::server_problem(problem).response()
    })
}

/// The `409` of a server that is initialized already.
fn already() -> Problem {
    Problem::new(
        codes::ALREADY_INITIALIZED,
        "the server is initialized already: its first admin exists",
    )
    .with_help(
        "sign in with an admin's token; a server you did not initialize yourself is not yours: \
         delete its directory (volume) and start it again",
    )
}

/// The `503` of every other request while the server waits for its initialization.
pub(crate) fn not_initialized() -> Response {
    use crate::problem::ProblemResponse;
    Problem::new(
        codes::SERVER_NOT_INITIALIZED,
        "the server is not initialized yet: open its web page and press Initialize",
    )
    .with_help("the server was started with --init-in-browser; the page at / initializes it")
    .response()
}

/// The probe answer of a server waiting for its initialization: `/healthz` and `/readyz` `200`
/// with `"initialized": false` (`None` for another path or method: the lifecycle's answer).
pub(crate) fn probe(method: &Method, url: &str) -> Option<Response> {
    if !matches!(method, Method::Get | Method::Head) {
        return None;
    }
    let status = match url.split('?').next().unwrap_or_default() {
        "/healthz" => "ok",
        "/readyz" => "ready",
        _ => return None,
    };
    Some(Response::json(
        200,
        &json!({ "status": status, "initialized": false }),
    ))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};

    use serde_json::Value;

    use super::*;
    use crate::client::request;
    use crate::serve::{Running, ServeOptions, start};
    use crate::test_support::TempDir;

    /// A server waiting for its initialization in the browser on `root` (port 0).
    fn serve_awaiting(root: &std::path::Path) -> Running {
        start(
            root,
            ServeOptions::new()
                .with_listen("127.0.0.1:0".parse().unwrap())
                .with_init_in_browser(true),
        )
        .unwrap()
    }

    /// The status and body of `GET path` (any content type).
    fn get_raw(address: SocketAddr, path: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(address).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        let status = text[9..12].parse().unwrap();
        (status, text)
    }

    /// The names in `root` (none when it is missing).
    fn entries(root: &std::path::Path) -> Vec<String> {
        match std::fs::read_dir(root) {
            Ok(dir) => dir
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    #[test]
    fn a_directory_awaits_its_initialization_until_it_has_access_toml() {
        let temp = TempDir::new("init-awaits");
        let missing = ServerDir::new(temp.path().join("missing"));
        assert!(awaits_init(&missing).unwrap());
        let empty = ServerDir::new(temp.path().join("empty"));
        std::fs::create_dir(empty.root()).unwrap();
        assert!(awaits_init(&empty).unwrap());
        // A server directory without `access.toml` (the layout `start` makes for its log).
        let layout = temp.path().join("layout");
        ServerDir::init_with(layout.clone(), false, None).unwrap();
        assert!(awaits_init(&ServerDir::new(&layout)).unwrap());
        let initialized = temp.path().join("initialized");
        ServerDir::init(&initialized).unwrap();
        assert!(!awaits_init(&ServerDir::new(&initialized)).unwrap());
        // Something else: refused as serve refuses it.
        let other = temp.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("notes.txt"), "x").unwrap();
        assert!(matches!(
            awaits_init(&ServerDir::new(&other)),
            Err(ServerError::NotServerDir { .. })
        ));
        let file = temp.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(awaits_init(&ServerDir::new(&file)).is_err());
    }

    #[test]
    fn the_server_waits_untouched_until_one_post_initializes_it_and_hands_out_the_token() {
        let temp = TempDir::new("init-browser");
        let root = temp.path().join("srv");
        let mut running = serve_awaiting(&root);
        let address = running.address();
        assert!(running.awaits_init());
        assert!(running.access().is_none());
        assert!(running.take_first_admin().is_none());
        // The probes are ready, with the state.
        assert_eq!(
            request(address, None, "GET", "/readyz", None).unwrap(),
            (
                200,
                serde_json::json!({"status": "ready", "initialized": false})
            )
        );
        assert_eq!(
            request(address, None, "GET", "/healthz", None).unwrap(),
            (
                200,
                serde_json::json!({"status": "ok", "initialized": false})
            )
        );
        // The UI and its root info: the Initialize tab only.
        let (status, info) = request(address, None, "GET", "/api/info", None).unwrap();
        assert_eq!(status, 200);
        assert_eq!(info["initialized"], false);
        assert_eq!(info["api"], graphersal_serve::API);
        assert_eq!(info["ui_profile"]["startTab"], "init");
        assert_eq!(info["principal"]["kind"], "anonymous");
        assert_eq!(get_raw(address, "/").0, 200);
        assert_eq!(get_raw(address, "/server-ui/init-tab.js").0, 200);
        assert_eq!(
            request(address, None, "GET", "/api/ui/init", None).unwrap(),
            (200, serde_json::json!({"initialized": false}))
        );
        // Everything else: 503 code 7511, without Retry-After.
        for path in [
            "/api/v1/admin/databases",
            "/api/v1/databases",
            "/db/acme/",
            "/mcp",
            "/openapi.json",
            "/api/ui/login",
        ] {
            let (status, body) = request(address, None, "GET", path, None).unwrap();
            assert_eq!(status, 503, "{path}");
            assert_eq!(body["code"], 7511, "{path}");
            assert_eq!(body["retryable"], false, "{path}");
        }
        let (raw_status, raw) = get_raw(address, "/api/v1/admin/server");
        assert_eq!(raw_status, 503);
        assert!(!raw.to_ascii_lowercase().contains("retry-after"), "{raw}");
        // Nothing was created.
        assert!(!root.exists());

        // The initialization: the token once.
        let (status, answer) = request(address, None, "POST", "/api/ui/init", None).unwrap();
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["initialized"], true);
        assert_eq!(answer["user"], crate::access::FIRST_ADMIN);
        let token = answer["token"].as_str().unwrap().to_string();
        assert_eq!(token.len(), 64);
        assert!(!running.awaits_init());
        assert!(running.access().is_some());
        assert!(root.join("access.toml").is_file());
        assert!(root.join("server.toml").is_file());
        assert!(root.join("server.run").is_file());
        // `access.toml` keeps the hash only.
        let access = std::fs::read_to_string(root.join("access.toml")).unwrap();
        assert!(!access.contains(&token));
        // The same process serves now: the token is an admin's.
        let (status, listing) = request(
            address,
            Some(&token),
            "GET",
            "/api/v1/admin/databases",
            None,
        )
        .unwrap();
        assert_eq!(status, 200, "{listing}");
        assert_eq!(
            request(address, None, "GET", "/readyz", None).unwrap(),
            (200, serde_json::json!({"status": "ready"}))
        );
        let (status, _) = request(address, None, "GET", "/api/v1/admin/databases", None).unwrap();
        assert_eq!(status, 401);
        let (_, info) = request(address, None, "GET", "/api/info", None).unwrap();
        assert_eq!(info["ui_profile"]["startTab"], "login");
        assert!(info.get("initialized").is_none());
        // Never again.
        let (status, refused) = request(address, None, "POST", "/api/ui/init", None).unwrap();
        assert_eq!(status, 409);
        assert_eq!(refused["code"], 7512);
        assert!(refused.get("token").is_none());
        assert_eq!(
            request(address, None, "GET", "/api/ui/init", None).unwrap(),
            (200, serde_json::json!({"initialized": true}))
        );
        // The stop releases what the initialization took.
        running.stop().unwrap();
        assert!(!root.join("server.run").exists());
        assert!(!crate::lock::ServerLock::is_held(&ServerDir::new(&root)).unwrap());
    }

    #[test]
    fn of_two_racing_posts_exactly_one_gets_the_token() {
        let temp = TempDir::new("init-race");
        std::fs::create_dir(temp.path().join("srv")).unwrap();
        let running = serve_awaiting(&temp.path().join("srv"));
        let address = running.address();
        let answers: Vec<(u16, Value)> = std::thread::scope(|scope| {
            let posts: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(move || {
                        request(address, None, "POST", "/api/ui/init", None).unwrap()
                    })
                })
                .collect();
            posts.into_iter().map(|p| p.join().unwrap()).collect()
        });
        let won: Vec<_> = answers
            .iter()
            .filter(|(status, _)| *status == 200)
            .collect();
        assert_eq!(won.len(), 1, "{answers:?}");
        assert!(won[0].1["token"].is_string());
        for (status, body) in answers.iter().filter(|(status, _)| *status != 200) {
            assert_eq!(*status, 409);
            assert_eq!(body["code"], 7512);
        }
        running.stop().unwrap();
    }

    #[test]
    fn an_initialized_directory_starts_as_always_and_refuses_the_post() {
        let temp = TempDir::new("init-done");
        let root = temp.path().join("srv");
        ServerDir::init(&root).unwrap();
        let running = serve_awaiting(&root);
        assert!(!running.awaits_init());
        let address = running.address();
        assert_eq!(
            request(address, None, "GET", "/readyz", None).unwrap(),
            (200, serde_json::json!({"status": "ready"}))
        );
        assert_eq!(
            request(address, None, "GET", "/api/ui/init", None).unwrap(),
            (200, serde_json::json!({"initialized": true}))
        );
        let (status, body) = request(address, None, "POST", "/api/ui/init", None).unwrap();
        assert_eq!((status, body["code"].clone()), (409, Value::from(7512)));
        let (status, body) = request(address, None, "DELETE", "/api/ui/init", None).unwrap();
        assert_eq!(status, 405);
        assert_eq!(body["code"], codes::METHOD_NOT_ALLOWED.code());
        running.stop().unwrap();
        // Without the mode, a new directory gets its first admin at start (unchanged).
        let fresh = temp.path().join("fresh");
        let mut running = start(
            &fresh,
            ServeOptions::new().with_listen("127.0.0.1:0".parse().unwrap()),
        );
        assert!(
            running.is_err(),
            "serve without the mode needs a server directory"
        );
        ServerDir::init_with(fresh.clone(), false, None).unwrap();
        running = start(
            &fresh,
            ServeOptions::new().with_listen("127.0.0.1:0".parse().unwrap()),
        );
        let mut running = running.unwrap();
        assert!(running.take_first_admin().is_some());
        assert!(!running.awaits_init());
        running.stop().unwrap();
    }

    #[test]
    fn a_directory_with_other_files_is_refused_and_left_alone() {
        let temp = TempDir::new("init-other");
        std::fs::write(temp.path().join("notes.txt"), "x").unwrap();
        let refused = start(
            temp.path(),
            ServeOptions::new()
                .with_listen("127.0.0.1:0".parse().unwrap())
                .with_init_in_browser(true),
        );
        assert!(matches!(refused, Err(ServerError::NotServerDir { .. })));
        assert_eq!(entries(temp.path()), ["notes.txt"]);
    }
}
