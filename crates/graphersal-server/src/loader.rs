//! Loading and unloading databases: the served [`Context`] of each loaded database, the pool
//! of shared layer bases, and the states in the [`Registry`].
//!
//! [`Loader::load`] starts a background thread that opens the database's Store, launches its
//! session (`graphersal_serve::launch`) and builds its [`Context`] (mounted under
//! `/db/<name>`, with the listener's `Host`/`Origin` checks and the runtime read-only toggle);
//! the context is inserted only when it is ready, so requests to the other loaded databases
//! never wait for a load. The registry shows `loading` meanwhile, then `loaded`, `failed
//! (reason)` or `needs-model (repo)` (an embedding model whose blob is missing: the database is
//! not served until the model is added).
//!
//! With MCP on ([`crate::config::McpConfig`]), every context is a host of the server's ONE MCP
//! endpoint (`shared_mcp`): `/db/<name>/mcp` and the graphs of the server-wide `/mcp`
//! (module `mcp`); a base's context has a read-only MCP profile.
//!
//! **Backup root** (`server.toml [jobs] backup_root`, resolved at start; `Loader::with_backup_root`):
//! every context gets it as its file root (`ContextBuilder::file_root`): a backup job's path
//! (`jobs/define`) is resolved under it and refused outside it, `catalog/load` refuses a
//! catalog with a job writing outside it, and the `dir` of the Store panel's fork, attic fork
//! and backup must lie inside it. The router refuses an absolute job path before forwarding
//! (`crate::router`). At load, the stored jobs of a plain or layer database that write outside
//! the root (an imported, restored or cloned store, or a root moved in `server.toml`) are
//! DROPPED in the launch, before the context serves a request or the ticker starts, each with a
//! warning naming the job and its path (`drop_jobs_outside`).
//!
//! The three kinds of database:
//! - **plain**: its Store opened read-write ([`graphersal_serve::open_store_with`], with the
//!   journal durability of `database.toml` `durability` in its `StoreOptions`), served as the
//!   session's database (Store panel, history, checkpoints), with a scheduled-jobs ticker;
//! - **layer**: its base put into the pool first (below), then its layer store opened over the
//!   pooled base ([`graphersal_serve::open_layer_store_with`], with its durability, as for
//!   plain), with a ticker;
//! - **base** (`role = "base"`): served for reading as an EMPTY layer over the pooled base with
//!   the read-only toggle on for good, whatever `database.toml` says (the engine has no served
//!   graph over a bare frozen base; the empty layer shares its memory, nothing is copied).
//!
//! The **base pool** holds one [`LayerBase`] per base database (read from its Store without a
//! lock: nothing writes a base), shared by every loaded layer over it and by the base's own
//! reading context: they all use the same frozen graph (the same `Arc`). A base enters the pool
//! with its first user and leaves it with its last; unloading a base database is refused while
//! a loaded layer uses it.
//!
//! [`Loader::unload`] removes the context from the map first (new requests will not reach it),
//! stops the ticker, waits (bounded) until the scheduled-job runs and the requests holding the
//! context are done, drops the context (the session thread ends) and shuts the Store down
//! cleanly (a checkpoint per the Store's normal close). [`Loader::shutdown`] unloads every
//! database when the server stops.
//!
//! **At the server's stop** ([`Loader::shutdown`]) the order is built for speed, as the
//! graphersal CLI's dev server stops: every loaded database's queued and running runs are
//! cancelled at once (`Runs::cancel_all`: they end at their next cancel check), the requests
//! holding a context get [`STOP_WAIT`] in all (not per database), then the databases are closed
//! IN PARALLEL: the plain databases and layers first, the bases after every layer is closed.
//! A scheduled-job run cannot be cancelled through graphersal-serve's API: it is not awaited
//! past [`STOP_WAIT`] either; `Store::shutdown` waits for a commit in progress, and a later
//! commit of the run is refused by the closed Store. When the process exits right after the
//! stop (`Loader::set_keep_graphs_at_stop`, set by `graphersal-server serve`), a database whose
//! Store closed cleanly is NOT freed: its graph's memory is left to the process's exit (freeing
//! a graph of gigabytes allocation by allocation takes minutes on some systems and serves
//! nothing). A database whose close failed is freed as before.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use graphersal::exec::CancelToken;
use graphersal::persist::{ModelInfo, ModelState, Store, StoreOptions};
use graphersal::prelude::{Graph, GraphStorage};
use graphersal::storage::{LayerBase, LayeredGraph};
use graphersal_mcp::{Mcp, Profile};
use graphersal_serve::{
    Context, HostCheck, JobTicker, NoteLevel, OpenNote, OpenStore, ServeError, ServedSource,
};
use graphersal_session::{Session, SessionPresets};

use crate::database::{DatabaseConfig, DatabaseKind, DatabaseRole};
use crate::durability::Durability;
use crate::error::ServerError;
use crate::limits::QueryLimits;
use crate::mounts::DatabaseInfo;
use crate::names::fold;
use crate::registry::{DatabaseEntry, DbState, Registry};

/// How long [`Loader::unload`] waits for the scheduled-job runs and the requests of a database
/// before it closes the Store anyway (a commit after that is refused by the closed Store).
pub const UNLOAD_WAIT: Duration = Duration::from_secs(30);

/// How long [`Loader::shutdown`] (the server stops) waits in all, after cancelling every run,
/// for the requests and scheduled-job runs still holding a database's context before it closes
/// the Stores anyway: one deadline for every database, not one per database.
pub const STOP_WAIT: Duration = Duration::from_secs(1);

/// The most threads beside the stopping one that close databases in parallel at the stop.
const MAX_CLOSE_THREADS: usize = 16;

/// How long a database's measured memory figure is reused ([`Loader::database_memory`],
/// [`Loader::memory`]): the listing, the settings of a database and the server's memory summary
/// read a graph at most once per this time (the engine caches its walk per commit, but a graph
/// under writes is walked again after each commit).
pub(crate) const MEMORY_TTL: Duration = Duration::from_secs(5);

/// The help text of a base database's read-only refusals.
const BASE_HELP: &str = "A base database is always served read-only: layers are made over it, \
                         change the data in a layer.";

/// What [`Loader::load`] did.
///
/// `#[non_exhaustive]`: further answers may be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadStart {
    /// A background load started (the state is `loading`).
    Started,
    /// The database is being loaded already: nothing new started.
    AlreadyLoading,
    /// The database is loaded already: nothing to do.
    AlreadyLoaded,
}

/// The open Store of a loaded plain or layer database ([`Loader::open_store_of`]).
pub(crate) enum OpenStoreRef {
    /// A plain database's Store.
    Plain(Arc<Store>),
    /// A layer database's layer Store.
    Layer(Arc<Store<LayeredGraph>>),
}

impl OpenStoreRef {
    /// Whether `other` is the same open Store (not one opened by a later load of the database).
    pub(crate) fn is_same(&self, other: &OpenStoreRef) -> bool {
        match (self, other) {
            (OpenStoreRef::Plain(a), OpenStoreRef::Plain(b)) => Arc::ptr_eq(a, b),
            (OpenStoreRef::Layer(a), OpenStoreRef::Layer(b)) => Arc::ptr_eq(a, b),
            (OpenStoreRef::Plain(_), OpenStoreRef::Layer(_))
            | (OpenStoreRef::Layer(_), OpenStoreRef::Plain(_)) => false,
        }
    }
}

/// The right to verify the Store of one database ([`Loader::begin_verify`]); released on drop.
pub(crate) struct VerifyGuard<'a> {
    loader: &'a Loader,
    key: String,
}

impl Drop for VerifyGuard<'_> {
    fn drop(&mut self) {
        self.loader
            .verifying
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

/// A background verify registered with its cancel token
/// ([`Loader::register_background_verify`]); unregistered on drop.
pub(crate) struct BackgroundVerify<'a> {
    loader: &'a Loader,
    key: String,
}

impl Drop for BackgroundVerify<'_> {
    fn drop(&mut self) {
        self.loader
            .background_verifies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

/// How long an unload waits for the background verify it cancelled to end (the engine checks
/// the token between files, chunks, records and blobs, so it ends at once).
const VERIFY_CANCEL_WAIT: Duration = Duration::from_secs(30);

/// A latch of the tests ([`Loader::hold_verifies`]).
#[cfg(test)]
pub(crate) struct VerifyGate {
    state: Mutex<(bool, usize)>,
    changed: Condvar,
}

#[cfg(test)]
impl VerifyGate {
    /// Waits (at most `timeout`) until `count` background verifies are at the latch.
    pub(crate) fn wait_for(&self, count: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while state.1 < count {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|p| p.into_inner().0);
        }
        true
    }

    /// Lets the verifies at the latch (and later ones) go on.
    pub(crate) fn release(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0 = true;
        self.changed.notify_all();
    }
}

/// What a loaded database is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Layer,
    Base,
}

/// A loaded database: its context and what its close needs.
struct LoadedDb {
    /// The name (folded).
    name: String,
    kind: Kind,
    /// The served context (requests clone it for their duration).
    context: Arc<Context>,
    /// The scheduled-jobs ticker (plain and layer databases).
    ticker: Option<JobTicker>,
    /// The Store of a plain database.
    store: Option<Arc<Store>>,
    /// The layer store of a layer database.
    layer_store: Option<Arc<Store<LayeredGraph>>>,
    /// The empty layer a base database is served as.
    served_layer: Option<Arc<Graph<LayeredGraph>>>,
    /// The pooled base this database uses (a layer's base, or a base's own name).
    base: Option<String>,
    /// The query limits its session runs under (`server.toml`'s with its `database.toml`'s
    /// over them, as read by this load or the last [`Loader::apply_limits`];
    /// [`Loader::limits_in_effect`]).
    limits: QueryLimits,
    /// The journal durability its Store was opened with (S3; `None` for a base: no Store
    /// opened; [`Loader::durability_in_effect`]).
    durability: Option<Durability>,
}

impl LoadedDb {
    /// The damage report of a Store the engine opened in maintenance mode (`None`: healthy, or
    /// a base, whose Store is never opened).
    fn damage(&self) -> Option<String> {
        let report = match (&self.store, &self.layer_store) {
            (Some(store), _) => store.maintenance().cloned(),
            (None, Some(store)) => store.maintenance().cloned(),
            (None, None) => None,
        };
        report.map(|report| report.to_string().trim_end().to_string())
    }
}

/// A base in the pool and the databases using it.
struct PoolEntry {
    base: LayerBase,
    users: BTreeSet<String>,
}

/// The loader's state behind its lock.
#[derive(Default)]
struct State {
    loaded: BTreeMap<String, LoadedDb>,
    loading: BTreeSet<String>,
    unloading: BTreeSet<String>,
    /// The databases whose Store did not close cleanly at their last unload: they stay in
    /// `server.open` (checked after the next start) until they are loaded again.
    unclean: BTreeSet<String>,
    /// The databases whose background verify (the check after an unclean shutdown) the stop or
    /// an unload cut short: closed cleanly, yet they stay in `server.open` (marked
    /// `interrupted`) and are checked again from the start at the next start, until a verify
    /// of them ends (`Loader::verify_ended`).
    interrupted: BTreeSet<String>,
    pool: BTreeMap<String, PoolEntry>,
}

/// The engine's footprint of `graph` without waiting (`None` while a writer holds it, or when
/// the storage reports no figures).
fn footprint<S: GraphStorage>(graph: &Graph<S>) -> Option<u64> {
    graph.try_read()?.memory_footprint_bytes().ok().flatten()
}

/// Why a background load did not serve the database.
enum LoadFailure {
    NeedsModel(String),
    Failed(String),
}

impl From<ServeError> for LoadFailure {
    fn from(err: ServeError) -> Self {
        LoadFailure::Failed(err.to_string())
    }
}

/// The loaded databases of a server, their base pool and their loads (module docs).
pub struct Loader {
    registry: Arc<Registry>,
    host_check: HostCheck,
    state: Mutex<State>,
    /// Notified whenever a load ends.
    changed: Condvar,
    /// Serializes the base loads into the pool (one base read at a time).
    pool_loads: Mutex<()>,
    /// Serializes the read-only flips (an admin flip and the sync after a load).
    flips: Mutex<()>,
    /// The background load threads (joined by [`Loader::shutdown`]).
    threads: Mutex<Vec<JoinHandle<()>>>,
    stopping: AtomicBool,
    /// Whether the graphs of the cleanly closed databases are left to the process's exit at
    /// the stop (`Loader::set_keep_graphs_at_stop`).
    keep_graphs_at_stop: AtomicBool,
    unload_wait: Duration,
    /// The server's MCP endpoint, shared by every context it builds (`None`: MCP is off).
    mcp: Option<Arc<Mcp>>,
    /// The MCP switches (`mcp.toml`) and usage statistics (`serve` sets them once; unset in the
    /// unit tests: everything on, no statistics).
    mcp_control: std::sync::OnceLock<Arc<crate::mcp_control::McpControl>>,
    /// The settings the running server applies (`server.toml`, round 4 B-SETTINGS; `serve`
    /// sets them once; unset in the unit tests: the file is all there is).
    live_config: std::sync::OnceLock<Arc<crate::server_settings::LiveConfig>>,
    /// The backup root (`server.toml [jobs] backup_root`, resolved): every context's file root
    /// (`ContextBuilder::file_root`), and the root the stored jobs of a loaded database are
    /// checked against (`None`: no confinement, the unit tests).
    backup_root: Option<PathBuf>,
    /// The reader threads of every context built from now on (`server.toml [limits] readers`
    /// resolved, `serve` sets it; `0` in the unit tests: every call on the session thread).
    readers: std::sync::atomic::AtomicUsize,
    /// The last memory figure measured per graph (a loaded database's own graph by its folded
    /// name, a pooled base by `base:<name>`): answered while a writer holds the graph's lock
    /// ([`Loader::memory`]).
    memory_seen: Mutex<BTreeMap<String, (Instant, u64)>>,
    /// The `server.open` writer (round 3 B-CRASH, [`crate::recovery`]; `serve` sets it once,
    /// unset in the unit tests: nothing recorded).
    open_record: std::sync::OnceLock<Arc<crate::recovery::OpenRecord>>,
    /// The last unclean shutdown's report (`serve` sets it once).
    recovery: std::sync::OnceLock<Arc<crate::recovery::Recovery>>,
    /// The server-side model download (S1, [`crate::model_download`]): one at a time.
    downloads: crate::model_download::Downloads,
    /// The databases whose Store is being verified now (folded names): one verify at a time per
    /// database ([`Loader::begin_verify`]).
    verifying: Mutex<BTreeSet<String>>,
    /// The cancel tokens of the background verifies (the check after an unclean shutdown) by
    /// folded name ([`Loader::register_background_verify`]): the stop and an unload of the
    /// database cancel them (a leaf lock).
    background_verifies: Mutex<BTreeMap<String, CancelToken>>,
    /// Tests: a latch the background verify of the check after an unclean shutdown waits at
    /// (before the engine's verify), so a test can hold it in the middle.
    #[cfg(test)]
    verify_gate: Mutex<Option<Arc<VerifyGate>>>,
    /// The databases in the order their closes ended (tests: the stop's order).
    #[cfg(test)]
    closed: Mutex<Vec<String>>,
}

/// The memory of the loaded databases ([`Loader::memory`]): the engine's footprint of each
/// graph (`GraphStorage::memory_footprint_bytes`: the graph's own data, cached by the engine
/// per commit, so an unchanged graph is not walked again; the workload statistics are not part
/// of it), and the embedding models loaded in the process beside it ([`LoadedMemory::models`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoadedMemory {
    /// Per loaded database (folded name): its memory. A plain database: its graph; a layer:
    /// its own changes (the delta over the base); a base: the frozen base graph.
    pub(crate) databases: BTreeMap<String, DatabaseMemory>,
    /// Every loaded graph once: the plain databases, the layers' deltas and each pooled base
    /// once (a base shared by several layers and its own reading context counts one time).
    pub(crate) total_bytes: u64,
    /// The embedding models loaded in the process, each blob once (the engine shares one load
    /// of a blob between every graph using it): not part of `total_bytes`.
    pub(crate) models: Vec<ModelMemory>,
}

/// One embedding model loaded in the process ([`LoadedMemory::models`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ModelMemory {
    /// The model's identity (its repository and revision, as the engine names it).
    pub(crate) identity: String,
    /// Its bytes in memory.
    pub(crate) bytes: u64,
    /// Whether `bytes` was counted at the load (else the engine's estimate).
    pub(crate) exact: bool,
}

/// The embedding models loaded in the process (the engine's `loaded_model_memory`: the
/// process-wide model cache only; no graph is looked at, no graph lock is taken or waited for,
/// so it answers at once while another database is held by a writer). A failure (none today)
/// is a warning and no models.
fn loaded_models() -> Vec<ModelMemory> {
    match graphersal::storage::loaded_model_memory() {
        Ok(models) => models
            .into_iter()
            .map(|model| ModelMemory {
                identity: model.identity,
                bytes: model.bytes,
                exact: model.exact,
            })
            .collect(),
        Err(err) => {
            tracing::warn!(target: "graphersal_server", "cannot read the loaded models' memory: {err}");
            Vec::new()
        }
    }
}

/// One loaded database's memory ([`LoadedMemory`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DatabaseMemory {
    /// Its own memory (`None`: not measured: the graph was busy from the start, or the storage
    /// reports no figures).
    pub(crate) bytes: Option<u64>,
    /// A layer: the memory of its base, shared with the base and the other layers over it (not
    /// part of `bytes`).
    pub(crate) shared_bytes: Option<u64>,
}

impl std::fmt::Debug for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        f.debug_struct("Loader")
            .field("loaded", &state.loaded.keys().collect::<Vec<_>>())
            .field("loading", &state.loading)
            .field("pool", &state.pool.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Loader {
    /// The loader of `registry`'s databases; their contexts check requests with `host_check`
    /// (the listener's).
    pub fn new(registry: Arc<Registry>, host_check: HostCheck) -> Arc<Loader> {
        Self::with_mcp(registry, host_check, None)
    }

    /// [`Loader::new`] whose contexts serve the MCP endpoint `mcp` (`/db/<name>/mcp`, and the
    /// graphs of the server-wide `/mcp`): every context gets it with `shared_mcp`, a base
    /// (`role = "base"`) also a read-only profile (only reading tools).
    pub(crate) fn with_mcp(
        registry: Arc<Registry>,
        host_check: HostCheck,
        mcp: Option<Arc<Mcp>>,
    ) -> Arc<Loader> {
        Self::with_backup_root(registry, host_check, mcp, None)
    }

    /// [`Loader::with_mcp`] whose contexts confine file paths to `backup_root` (the resolved
    /// `server.toml [jobs] backup_root`; module docs, "Backup root"): `serve` builds its loader
    /// with it.
    pub(crate) fn with_backup_root(
        registry: Arc<Registry>,
        host_check: HostCheck,
        mcp: Option<Arc<Mcp>>,
        backup_root: Option<PathBuf>,
    ) -> Arc<Loader> {
        Arc::new(Loader {
            registry,
            host_check,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            pool_loads: Mutex::new(()),
            flips: Mutex::new(()),
            threads: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
            keep_graphs_at_stop: AtomicBool::new(false),
            unload_wait: UNLOAD_WAIT,
            mcp,
            mcp_control: std::sync::OnceLock::new(),
            live_config: std::sync::OnceLock::new(),
            backup_root,
            readers: std::sync::atomic::AtomicUsize::new(0),
            memory_seen: Mutex::new(BTreeMap::new()),
            open_record: std::sync::OnceLock::new(),
            recovery: std::sync::OnceLock::new(),
            downloads: crate::model_download::Downloads::default(),
            verifying: Mutex::new(BTreeSet::new()),
            background_verifies: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            verify_gate: Mutex::new(None),
            #[cfg(test)]
            closed: Mutex::new(Vec::new()),
        })
    }

    /// The server's model download slot ([`crate::model_download`]).
    pub(crate) fn downloads(&self) -> &crate::model_download::Downloads {
        &self.downloads
    }

    /// Sets the `server.open` writer (once) and records the open set now.
    pub(crate) fn set_open_record(&self, record: Arc<crate::recovery::OpenRecord>) {
        let _ = self.open_record.set(record);
        self.record_open();
    }

    /// Leaves the graphs of the databases whose Store closes cleanly at [`Loader::shutdown`] to
    /// the process's exit (`true`) instead of freeing them (module docs): only for a process
    /// that exits right after the stop (`graphersal-server serve`; [`crate::ServeOptions`]).
    /// A live [`Loader::unload`] always frees its database.
    pub(crate) fn set_keep_graphs_at_stop(&self, keep: bool) {
        self.keep_graphs_at_stop.store(keep, Ordering::SeqCst);
    }

    /// Whether a close now leaves its graph to the process's exit (the server stops and the
    /// process exits after it).
    /// Gives every database loaded from now on `readers` reader threads (graphersal-serve's
    /// `ContextBuilder::readers`: the client calls that only read run on them beside the
    /// session thread; `0`: none). `serve` sets `server.toml [limits] readers` here at start.
    pub(crate) fn set_readers(&self, readers: usize) {
        self.readers.store(readers, Ordering::SeqCst);
    }

    /// The reader threads every database loaded now gets ([`Loader::set_readers`]).
    pub(crate) fn readers(&self) -> usize {
        self.readers.load(Ordering::SeqCst)
    }

    fn keeps_graphs(&self) -> bool {
        self.stopping.load(Ordering::SeqCst) && self.keep_graphs_at_stop.load(Ordering::SeqCst)
    }

    /// Cancels every queued and running run of every loaded database (graphersal-serve's
    /// `Runs::cancel_all`: a run ends at its next cancel check, a queued one when it starts);
    /// answers how many were cancelled. The server's stop calls it before it waits for the
    /// running requests. Scheduled-job runs are not in a context's run registry: they are not
    /// cancelled.
    pub(crate) fn cancel_runs(&self) -> usize {
        let contexts: Vec<(String, Arc<Context>)> = self
            .lock()
            .loaded
            .values()
            .map(|db| (db.name.clone(), db.context.clone()))
            .collect();
        let mut cancelled = 0;
        for (name, context) in contexts {
            match context.runs().cancel_all() {
                Ok(count) => cancelled += count,
                Err(err) => tracing::warn!(
                    target: "graphersal_server",
                    "database '{name}': its runs cannot be cancelled: {err}"
                ),
            }
        }
        cancelled
    }

    /// Whether the server is stopping ([`Loader::shutdown`] began): background work ends.
    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Takes the right to verify the Store of the database `key` (its real name): one verify
    /// per database at a time, whoever starts it (an admin's `verify`, the background check
    /// after an unclean shutdown).
    ///
    /// `Err`: [`ServerError::Busy`] while another verify of it runs.
    pub(crate) fn begin_verify(&self, key: &str) -> Result<VerifyGuard<'_>, ServerError> {
        let key = fold(key);
        let mut running = self.verifying.lock().unwrap_or_else(|p| p.into_inner());
        if !running.insert(key.clone()) {
            return Err(ServerError::busy(
                &key,
                "a verify of it is running already (an admin's verify, or the check after an \
                 unclean shutdown); try again when it ends",
            ));
        }
        Ok(VerifyGuard { loader: self, key })
    }

    /// Tests: makes every background verify wait at a latch until it is released.
    #[cfg(test)]
    pub(crate) fn hold_verifies(&self) -> Arc<VerifyGate> {
        let gate = Arc::new(VerifyGate {
            state: Mutex::new((false, 0)),
            changed: Condvar::new(),
        });
        *self.verify_gate.lock().unwrap_or_else(|p| p.into_inner()) = Some(gate.clone());
        gate
    }

    /// Tests: a background verify reaches its latch (waits there while one is held, until it
    /// is released or `token` is cancelled).
    #[cfg(test)]
    pub(crate) fn pause_verify(&self, token: &CancelToken) {
        let gate = self
            .verify_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(gate) = gate else {
            return;
        };
        let mut state = gate.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 += 1;
        gate.changed.notify_all();
        while !state.0 && !token.is_cancelled() {
            state = gate
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .map(|(guard, _)| guard)
                .unwrap_or_else(|p| p.into_inner().0);
        }
    }

    /// Registers the background verify of the database `key` (its real name) with `token`:
    /// [`Loader::shutdown`] and [`Loader::unload`] of the database cancel it. Unregistered when
    /// the answer is dropped.
    pub(crate) fn register_background_verify(
        &self,
        key: &str,
        token: CancelToken,
    ) -> BackgroundVerify<'_> {
        let key = fold(key);
        self.background_verifies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.clone(), token);
        BackgroundVerify { loader: self, key }
    }

    /// Cancels the background verify of the database `key` (folded): whether one was
    /// registered.
    fn cancel_background_verify(&self, key: &str) -> bool {
        let verifies = self
            .background_verifies
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match verifies.get(key) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Cancels every background verify (the stop).
    fn cancel_background_verifies(&self) {
        for token in self
            .background_verifies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
        {
            token.cancel();
        }
    }

    /// Waits (at most `timeout`) until no verify of the database `key` (folded) runs.
    fn wait_verify_end(&self, key: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self
            .verifying
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(key)
        {
            if Instant::now() >= deadline {
                tracing::warn!(
                    target: "graphersal_server",
                    "database '{key}': its cancelled background verify did not end in {} s",
                    timeout.as_secs()
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A verify of the database `key` ended (it read the Store to the end, whatever it found):
    /// a mark of an earlier verify cut short (the loader's `interrupted` set) is dropped, and
    /// `server.open` is written again when there was one.
    pub(crate) fn verify_ended(&self, key: &str) {
        let removed = self.lock().interrupted.remove(&fold(key));
        if removed {
            self.record_open();
        }
    }

    /// Sets the recovery state (once).
    pub(crate) fn set_recovery(&self, recovery: Arc<crate::recovery::Recovery>) {
        let _ = self.recovery.set(recovery);
    }

    /// The recovery state (`None`: not set, the unit tests).
    pub(crate) fn recovery(&self) -> Option<&Arc<crate::recovery::Recovery>> {
        self.recovery.get()
    }

    /// Writes the open set (loaded, loading and unloading databases, and those whose last close
    /// failed) into `server.open`, when a writer is set. Never called with the loader's state lock held (the writer's lock comes first).
    fn record_open(&self) {
        let Some(record) = self.open_record.get() else {
            return;
        };
        let _guard = record.guard();
        let (names, interrupted): (BTreeSet<String>, Vec<String>) = {
            let state = self.lock();
            // A database being closed is still open on disk, and one whose close failed stays
            // until it is loaded again: both are checked after a kill. So is one whose
            // background verify the stop cut short (its Store closed cleanly, but no verify of
            // it ended).
            let names = state
                .loaded
                .keys()
                .chain(state.loading.iter())
                .chain(state.unloading.iter())
                .chain(state.unclean.iter())
                .chain(state.interrupted.iter())
                .cloned()
                .collect();
            (names, state.interrupted.iter().cloned().collect())
        };
        let _ = record.write(names.into_iter().collect(), interrupted);
    }

    /// The end of a clean stop ([`Loader::shutdown`] succeeded): removes `server.open`, so the
    /// next start finds nothing to check, unless a database's background verify did not end
    /// (the stop cut it short): then the file stays and names it (module docs of
    /// [`crate::recovery`]). Does nothing without a writer.
    pub(crate) fn end_open_record(
        &self,
        dir: &crate::layout::ServerDir,
    ) -> Result<(), ServerError> {
        if self.open_record.get().is_none() || !self.lock().interrupted.is_empty() {
            return Ok(());
        }
        crate::recovery::OpenFile::remove(dir)
    }

    /// What the open of the loaded plain or layer database `name`'s Store did (the engine's
    /// recovery report); `None` when it is not loaded or is a base (no Store opened).
    pub(crate) fn open_report_of(&self, name: &str) -> Option<graphersal::persist::OpenReport> {
        let (_context, store) = self.open_store_of(name)?;
        Some(match store {
            OpenStoreRef::Plain(store) => store.open_report().clone(),
            OpenStoreRef::Layer(store) => store.open_report().clone(),
        })
    }

    /// Sets the MCP switches and statistics (once; a second call is ignored).
    pub(crate) fn set_mcp_control(&self, control: Arc<crate::mcp_control::McpControl>) {
        let _ = self.mcp_control.set(control);
    }

    /// Sets the settings the running server applies (once; a second call is ignored).
    pub(crate) fn set_live_config(&self, live: Arc<crate::server_settings::LiveConfig>) {
        let _ = self.live_config.set(live);
    }

    /// The settings the running server applies (`None`: not set, the unit tests).
    pub(crate) fn live_config(&self) -> Option<&Arc<crate::server_settings::LiveConfig>> {
        self.live_config.get()
    }

    /// The MCP switches and statistics (`None`: not set, the unit tests: everything on).
    pub(crate) fn mcp_control(&self) -> Option<&Arc<crate::mcp_control::McpControl>> {
        self.mcp_control.get()
    }

    /// The server's MCP endpoint, `None` when MCP is off (`server.toml` `[mcp] enabled`).
    pub(crate) fn mcp(&self) -> Option<&Arc<Mcp>> {
        self.mcp.as_ref()
    }

    /// The registry.
    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// The served context of the loaded database `name` (case-insensitive), `None` when it is
    /// not loaded. A request holds the clone for its duration (an unload waits for it).
    pub fn context(&self, name: &str) -> Option<Arc<Context>> {
        self.lock()
            .loaded
            .get(&fold(name))
            .map(|db| db.context.clone())
    }

    /// The query limits the loaded database `name` runs under: what its load (or the last
    /// [`Loader::apply_limits`]) read from `server.toml` and its `database.toml`. `None` when it
    /// is not loaded.
    pub(crate) fn limits_in_effect(&self, name: &str) -> Option<QueryLimits> {
        self.lock()
            .loaded
            .get(&fold(name))
            .map(|db| db.limits.clone())
    }

    /// The journal durability the loaded database `name`'s Store was opened with (S3,
    /// [`crate::durability`]): what its load read from its `database.toml`. `None` when it is
    /// not loaded, or a base (its Store is never opened).
    pub fn durability_in_effect(&self, name: &str) -> Option<Durability> {
        self.lock()
            .loaded
            .get(&fold(name))
            .and_then(|db| db.durability)
    }

    /// The names of the loaded databases.
    pub fn loaded(&self) -> Vec<String> {
        self.lock().loaded.keys().cloned().collect()
    }

    /// The memory of the loaded databases and their sum ([`LoadedMemory`]), with the embedding
    /// models loaded in the process. Never waits for a graph: the handles are cloned under the
    /// loader's lock, then each graph is asked with a `try_read`; a graph a writer holds answers
    /// its last measured figure (`None` before the first). A frozen base is never written, so it
    /// always answers. The models come from the engine's process-wide model cache
    /// (`loaded_model_memory`), which looks at no graph.
    pub(crate) fn memory(&self) -> LoadedMemory {
        self.measure_memory(None, true)
    }

    /// [`Loader::memory`] without the models
    /// ([`LoadedMemory::models`] stays empty, [`LoadedMemory::total_bytes`] is the sum of what
    /// was measured): the figures of the listing rows (`only` `None`: every loaded database) or
    /// of the one database `only` and, for a layer, its base (the settings of a database never
    /// measure another one).
    pub(crate) fn database_memory(&self, only: Option<&str>) -> LoadedMemory {
        self.measure_memory(only.map(fold), false)
    }

    /// The measurement behind [`Loader::memory`] and [`Loader::database_memory`]; `only`
    /// limits it to one database (and its base).
    fn measure_memory(&self, only: Option<String>, with_models: bool) -> LoadedMemory {
        enum Handle {
            Plain(Arc<Store>),
            Layer(Arc<Store<LayeredGraph>>),
            Base,
        }
        let (dbs, bases, any) = {
            let state = self.lock();
            // A model is held by the graphs using it: none loaded, none in memory.
            let any = with_models && !state.loaded.is_empty();
            let dbs: Vec<(String, Handle, Option<String>)> = state
                .loaded
                .values()
                .filter(|db| only.as_ref().is_none_or(|only| *only == db.name))
                .map(|db| {
                    let handle = match (db.kind, &db.store, &db.layer_store) {
                        (Kind::Plain, Some(store), _) => Handle::Plain(store.clone()),
                        (Kind::Layer, _, Some(store)) => Handle::Layer(store.clone()),
                        _ => Handle::Base,
                    };
                    (db.name.clone(), handle, db.base.clone())
                })
                .collect();
            let bases: BTreeMap<String, LayerBase> = state
                .pool
                .iter()
                .filter(|(name, _)| {
                    only.is_none() || dbs.iter().any(|(_, _, base)| base.as_ref() == Some(*name))
                })
                .map(|(name, entry)| (name.clone(), entry.base.clone()))
                .collect();
            (dbs, bases, any)
        };
        // The graphs are measured here, outside the loader's lock.
        let base_bytes: BTreeMap<String, Option<u64>> = bases
            .iter()
            .map(|(name, base)| {
                let bytes = self.figure(format!("base:{name}"), || {
                    base.graph().memory_footprint_bytes().ok().flatten()
                });
                (name.clone(), bytes)
            })
            .collect();
        let mut memory = LoadedMemory::default();
        if any {
            memory.models = loaded_models();
        }
        for (name, handle, base) in dbs {
            let shared = base
                .as_ref()
                .and_then(|b| base_bytes.get(b).copied().flatten());
            // A base's own row is the pooled base, counted once below.
            let is_base = matches!(handle, Handle::Base);
            let one = match handle {
                Handle::Plain(store) => DatabaseMemory {
                    bytes: self.figure(name.clone(), || footprint(store.graph())),
                    shared_bytes: None,
                },
                Handle::Layer(store) => DatabaseMemory {
                    bytes: self.figure(name.clone(), || footprint(store.graph())),
                    shared_bytes: shared,
                },
                Handle::Base => DatabaseMemory {
                    bytes: shared,
                    shared_bytes: None,
                },
            };
            if !is_base {
                memory.total_bytes = memory.total_bytes.saturating_add(one.bytes.unwrap_or(0));
            }
            memory.databases.insert(name, one);
        }
        for bytes in base_bytes.values() {
            memory.total_bytes = memory.total_bytes.saturating_add(bytes.unwrap_or(0));
        }
        // Forget the figures of graphs no longer loaded (a measurement of every database only).
        if only.is_none()
            && let Ok(mut seen) = self.memory_seen.lock()
        {
            seen.retain(|key, _| match key.strip_prefix("base:") {
                Some(base) => base_bytes.contains_key(base),
                None => memory.databases.contains_key(key),
            });
        }
        memory
    }

    /// The figure of `key`: the one measured less than [`MEMORY_TTL`] ago, else `measure`'s
    /// (remembered with its time); when `measure` has none (a writer holds the graph), the
    /// last figure whatever its age.
    fn figure(&self, key: String, measure: impl FnOnce() -> Option<u64>) -> Option<u64> {
        if let Ok(seen) = self.memory_seen.lock()
            && let Some((at, bytes)) = seen.get(&key)
            && at.elapsed() < MEMORY_TTL
        {
            return Some(*bytes);
        }
        // Measured without the lock of the figures: a walk never delays another database's.
        let measured = measure();
        let Ok(mut seen) = self.memory_seen.lock() else {
            return measured;
        };
        match measured {
            Some(bytes) => {
                seen.insert(key, (Instant::now(), bytes));
                Some(bytes)
            }
            None => seen.get(&key).map(|(_, bytes)| *bytes),
        }
    }

    /// Forgets the remembered figure of `key` (a graph that left memory: a later graph of the
    /// same name is measured anew).
    fn forget_memory(&self, key: &str) {
        if let Ok(mut seen) = self.memory_seen.lock() {
            seen.remove(key);
        }
    }

    /// Every base in the pool with the databases using it (its layers, and the base itself
    /// when it is loaded for reading).
    pub fn pooled_bases(&self) -> BTreeMap<String, Vec<String>> {
        self.lock()
            .pool
            .iter()
            .map(|(name, entry)| (name.clone(), entry.users.iter().cloned().collect()))
            .collect()
    }

    /// The open Store of the loaded plain or layer database `name` with its context: holding
    /// the context makes an unload wait (bounded) until it is dropped. `None` when it is not
    /// loaded, or is a base (served without opening its Store).
    pub(crate) fn open_store_of(&self, name: &str) -> Option<(Arc<Context>, OpenStoreRef)> {
        let state = self.lock();
        let db = state.loaded.get(&fold(name))?;
        let store = match (&db.store, &db.layer_store) {
            (Some(store), _) => OpenStoreRef::Plain(store.clone()),
            (None, Some(store)) => OpenStoreRef::Layer(store.clone()),
            (None, None) => return None,
        };
        Some((db.context.clone(), store))
    }

    /// The pooled base `name`, when a loaded layer or the base itself uses it.
    pub(crate) fn pooled_base(&self, name: &str) -> Option<LayerBase> {
        self.lock()
            .pool
            .get(&fold(name))
            .map(|entry| entry.base.clone())
    }

    /// Runs `change` while the database `name` is neither loaded nor being loaded or unloaded,
    /// holding the loader's lock so that no load starts meanwhile (a delete). Refused
    /// otherwise.
    pub(crate) fn while_idle<T>(
        &self,
        name: &str,
        change: impl FnOnce() -> Result<T, ServerError>,
    ) -> Result<T, ServerError> {
        self.while_all_idle(&[name], change)
    }

    /// [`Loader::while_idle`] for several databases at once (a swap of two).
    pub(crate) fn while_all_idle<T>(
        &self,
        names: &[&str],
        change: impl FnOnce() -> Result<T, ServerError>,
    ) -> Result<T, ServerError> {
        let state = self.lock();
        for name in names {
            let key = fold(name);
            let busy = if state.loaded.contains_key(&key) {
                Some("it is loaded; unload it first")
            } else if state.loading.contains(&key) {
                Some("it is being loaded; unload it once it is loaded")
            } else if state.unloading.contains(&key) {
                Some("it is being unloaded; try again in a moment")
            } else if state.pool.contains_key(&key) {
                Some("loaded layers use it as their base; unload them first")
            } else {
                None
            };
            if let Some(message) = busy {
                return Err(ServerError::busy(&key, message));
            }
        }
        let out = change();
        drop(state);
        out
    }

    /// Starts loading the database `name` on a background thread (module docs). Loading a
    /// database that is loaded or being loaded is no error: the answer says so. A database
    /// whose last load failed (or that needs a model) may be loaded again.
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::DatabaseFailed`] when its
    /// `database.toml` cannot be read; [`ServerError::Refused`] while it is being unloaded or
    /// the server stops; [`ServerError::Thread`].
    pub fn load(self: &Arc<Self>, name: &str) -> Result<LoadStart, ServerError> {
        let entry = self.registry.get(name)?;
        let Some(config) = entry.config.clone() else {
            return Err(ServerError::DatabaseFailed {
                name: entry.name.clone(),
                reason: entry.state.to_string(),
            });
        };
        let key = entry.name.clone();
        let previous = entry.state.clone();
        {
            let mut state = self.lock();
            if self.stopping.load(Ordering::SeqCst) {
                return Err(ServerError::refused(&key, "the server is stopping"));
            }
            if state.loaded.contains_key(&key) {
                return Ok(LoadStart::AlreadyLoaded);
            }
            if state.loading.contains(&key) {
                return Ok(LoadStart::AlreadyLoading);
            }
            if state.unloading.contains(&key) {
                return Err(ServerError::busy(
                    &key,
                    "it is being unloaded; load it again once it is unloaded",
                ));
            }
            state.loading.insert(key.clone());
            // Recorded as loading from now on (its earlier failed close is the open's to find).
            state.unclean.remove(&key);
            // A mark of a verify cut short stays until a verify of it ends
            // (`Loader::verify_ended`): the load is no verify.
            if let Err(err) = self.registry.set_state(&key, DbState::Loading) {
                // Deleted meanwhile.
                state.loading.remove(&key);
                return Err(err);
            }
        }
        // Recorded before the Store is opened: a kill during the load names it too.
        self.record_open();
        tracing::info!(target: "graphersal_server", "loading database '{key}'");
        let loader = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("graphersal-server-load-{key}"))
            .spawn(move || loader.run_load(entry, config));
        match spawned {
            Ok(handle) => {
                let mut threads = self.threads.lock().unwrap_or_else(|p| p.into_inner());
                threads.retain(|thread| !thread.is_finished());
                threads.push(handle);
                Ok(LoadStart::Started)
            }
            Err(err) => {
                self.lock().loading.remove(&key);
                let _ = self.registry.set_state(&key, previous);
                self.changed.notify_all();
                self.record_open();
                Err(ServerError::Thread {
                    message: err.to_string(),
                })
            }
        }
    }

    /// Waits until the database `name` is no longer being loaded (at most `timeout`) and
    /// answers its state then (`loading` when the time ran out).
    pub fn wait(&self, name: &str, timeout: Duration) -> Result<DbState, ServerError> {
        let key = self.registry.get(name)?.name;
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        while state.loading.contains(&key) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|p| p.into_inner().0);
        }
        drop(state);
        Ok(self.registry.get(&key)?.state)
    }

    /// Unloads the database `name` (module docs): `Ok(true)` once it is unloaded, `Ok(false)`
    /// when it was not loaded. Its state is `unloaded` afterwards, also when its Store reported
    /// an error at the close (then `Err`).
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::Refused`] while it is being loaded or
    /// unloaded, or for a base database a loaded layer uses; [`ServerError::Serve`] when its
    /// Store could not be closed cleanly.
    pub fn unload(&self, name: &str) -> Result<bool, ServerError> {
        let key = self.registry.get(name)?.name;
        let db = {
            let mut state = self.lock();
            if state.loading.contains(&key) {
                return Err(ServerError::busy(
                    &key,
                    "it is being loaded; unload it once it is loaded",
                ));
            }
            if state.unloading.contains(&key) {
                return Err(ServerError::busy(&key, "it is being unloaded already"));
            }
            let Some(db) = state.loaded.get(&key) else {
                return Ok(false);
            };
            if db.kind == Kind::Base {
                let layers: Vec<&str> = state
                    .pool
                    .get(&key)
                    .map(|entry| {
                        entry
                            .users
                            .iter()
                            .filter(|user| **user != key)
                            .map(String::as_str)
                            .collect()
                    })
                    .unwrap_or_default();
                if !layers.is_empty() {
                    return Err(ServerError::busy(
                        &key,
                        format!(
                            "it is the base of the loaded layers {}; unload them first",
                            layers.join(", ")
                        ),
                    ));
                }
            }
            state.unloading.insert(key.clone());
            match state.loaded.remove(&key) {
                Some(db) => db,
                None => return Ok(false),
            }
        };
        tracing::info!(target: "graphersal_server", "unloading database '{key}'");
        // A background verify of it (the check after an unclean shutdown) is cancelled and
        // awaited before the close; the database was not verified to the end, so it stays in
        // `server.open`, marked, and the next start checks it again from the start.
        if self.cancel_background_verify(&key) {
            self.lock().interrupted.insert(key.clone());
            self.wait_verify_end(&key, VERIFY_CANCEL_WAIT);
            tracing::info!(
                target: "graphersal_server",
                "database '{key}': its background verify is cancelled by the unload; it is \
                 checked again at the next start"
            );
        }
        let closed = self.close(db);
        self.finish_close(&key, &closed);
        closed.map(|()| true)
    }

    /// The end of the close of the database `key` (an unload, or the server's stop): no longer
    /// unloading, state `unloaded`. Only a cleanly closed Store leaves the open set: one whose
    /// close failed stays in `server.open` and is checked after the next start as if the
    /// server had been killed.
    fn finish_close(&self, key: &str, closed: &Result<(), ServerError>) {
        {
            let mut state = self.lock();
            state.unloading.remove(key);
            if closed.is_err() {
                state.unclean.insert(key.to_string());
            }
        }
        self.forget_memory(key);
        #[cfg(test)]
        self.closed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(key.to_string());
        let _ = self.registry.set_state(key, DbState::Unloaded);
        self.changed.notify_all();
        if closed.is_ok() {
            self.record_open();
        }
    }

    /// Turns read-only on or off for the database `name`: persisted in its `database.toml`
    /// (the admin core), and flipped at once on its context when it is loaded (a request
    /// already running finishes under the old setting). A base database refuses `false`: it is
    /// always served read-only.
    ///
    /// `Err`: the admin core's errors ([`Registry::set_read_only`]); [`ServerError::Refused`]
    /// for `false` on a base; [`ServerError::Serve`] when the loaded context refuses the flip.
    pub fn set_read_only(&self, name: &str, read_only: bool) -> Result<DatabaseEntry, ServerError> {
        self.set_read_only_expecting(name, read_only, None)
    }

    /// [`Loader::set_read_only`] based on the database's revision `expected`
    /// ([`crate::registry::DatabaseEntry::revision`]; `None`: no check): a stale one is
    /// [`ServerError::Conflict`], nothing changed.
    pub fn set_read_only_expecting(
        &self,
        name: &str,
        read_only: bool,
        expected: Option<&str>,
    ) -> Result<DatabaseEntry, ServerError> {
        let entry = self.registry.get(name)?;
        if !read_only
            && entry
                .config
                .as_ref()
                .is_some_and(|config| config.role == DatabaseRole::Base)
        {
            return Err(ServerError::read_only(
                &entry.name,
                "a base database is always served read-only (layers are made over it)",
            ));
        }
        let _flip = self.flips.lock().unwrap_or_else(|p| p.into_inner());
        let entry = self
            .registry
            .set_read_only_expecting(&entry.name, read_only, expected)?;
        if let Some(context) = self.context(&entry.name) {
            context
                .set_read_only(read_only)
                .map_err(|err| ServerError::Serve {
                    name: entry.name.clone(),
                    message: format!("cannot turn read-only {}: {err}", on_off(read_only)),
                })?;
        }
        Ok(entry)
    }

    /// Changes the settings of the database `name` ([`Registry::change_settings`], based on
    /// its revision `expected`), and, when the change sets read-only, flips its context at once
    /// when it is loaded (as [`Loader::set_read_only`]; a base refuses `false`). A query limit
    /// override applies at once to the new runs of a loaded database ([`Loader::apply_limits`],
    /// [`crate::settings`]).
    pub(crate) fn change_settings(
        &self,
        name: &str,
        change: &crate::settings::SettingsChange,
        expected: Option<&str>,
    ) -> Result<DatabaseEntry, ServerError> {
        let entry = self.registry.get(name)?;
        if change.read_only == Some(false)
            && entry
                .config
                .as_ref()
                .is_some_and(|config| config.role == DatabaseRole::Base)
        {
            return Err(ServerError::read_only(
                &entry.name,
                "a base database is always served read-only (layers are made over it)",
            ));
        }
        let _flip = self.flips.lock().unwrap_or_else(|p| p.into_inner());
        let entry = self
            .registry
            .change_settings(&entry.name, expected, change)?;
        if let Some(read_only) = change.read_only
            && let Some(context) = self.context(&entry.name)
        {
            context
                .set_read_only(read_only)
                .map_err(|err| ServerError::Serve {
                    name: entry.name.clone(),
                    message: format!("cannot turn read-only {}: {err}", on_off(read_only)),
                })?;
        }
        // The file is written: a failure to apply (a `server.toml` broken by hand) leaves the
        // limits in effect as they were and is logged; the next load reports it.
        if !change.limits.is_empty()
            && let Err(err) = self.apply_limits_locked(&entry.name)
        {
            tracing::warn!(
                target: "graphersal_server",
                "database '{}': its new query limits are written but not applied: {err}",
                entry.name
            );
        }
        Ok(entry)
    }

    /// Applies the query limits of the loaded database `name` as the files say NOW
    /// (`server.toml`'s `[limits.query]` with its `database.toml`'s over it): its context's
    /// session presets are replaced (`Context::set_presets`), so every run that starts from
    /// now on runs under them; a run already going keeps its limits. Nothing happens when it
    /// is not loaded (its next load reads the files) or the limits did not change.
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::Serve`] (a file that does not parse:
    /// the limits in effect stay; or the context refused).
    pub(crate) fn apply_limits(&self, name: &str) -> Result<(), ServerError> {
        let _flip = self.flips.lock().unwrap_or_else(|p| p.into_inner());
        self.apply_limits_locked(name)
    }

    /// [`Loader::apply_limits`] of every loaded database (a change of `server.toml`'s
    /// `[limits.query]`); a failure is logged and the first one answered, the others are
    /// applied anyway.
    pub(crate) fn apply_limits_everywhere(&self) -> Result<(), ServerError> {
        let _flip = self.flips.lock().unwrap_or_else(|p| p.into_inner());
        let mut first = None;
        for name in self.loaded() {
            if let Err(err) = self.apply_limits_locked(&name) {
                tracing::warn!(
                    target: "graphersal_server",
                    "database '{name}': cannot apply its query limits: {err}"
                );
                first.get_or_insert(err);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// [`Loader::apply_limits`] with the flips lock held (it serializes the appliers, so the
    /// last file state wins).
    fn apply_limits_locked(&self, name: &str) -> Result<(), ServerError> {
        let Some(context) = self.context(name) else {
            return Ok(());
        };
        let entry = self.registry.get(name)?;
        let (presets, limits) = self.query_presets(&entry).map_err(|failure| {
            let (LoadFailure::Failed(message) | LoadFailure::NeedsModel(message)) = failure;
            ServerError::Serve {
                name: entry.name.clone(),
                message: format!("cannot read its query limits: {message}"),
            }
        })?;
        if self.limits_in_effect(name).as_ref() == Some(&limits) {
            return Ok(());
        }
        context
            .set_presets(presets)
            .map_err(|err| ServerError::Serve {
                name: entry.name.clone(),
                message: format!("cannot change its query limits: {err}"),
            })?;
        if let Some(db) = self.lock().loaded.get_mut(&fold(name)) {
            db.limits = limits;
        }
        Ok(())
    }

    /// Starts loading every database with `auto_load = true` in the background; a failed one
    /// (its directory or configuration broken) is skipped with a warning.
    pub fn auto_load(self: &Arc<Self>) {
        self.auto_load_except(&[]);
    }

    /// [`Loader::auto_load`] without the databases of `skip` (folded names): the check after an
    /// unclean shutdown loads those itself, once what loading them needs was verified
    /// ([`crate::recovery`]).
    pub(crate) fn auto_load_except(self: &Arc<Self>, skip: &[String]) {
        for entry in self.registry.list() {
            if skip.contains(&fold(&entry.name)) {
                continue;
            }
            let auto = entry.config.as_ref().is_some_and(|config| config.auto_load);
            if !auto {
                continue;
            }
            if let DbState::Failed { reason } = &entry.state {
                tracing::warn!(
                    target: "graphersal_server",
                    "database '{}' is not loaded at start: it is failed ({reason})",
                    entry.name
                );
                continue;
            }
            if let Err(err) = self.load(&entry.name) {
                tracing::warn!(target: "graphersal_server", "auto_load: {err}");
            }
        }
    }

    /// Unloads every database (the server stops; module docs, "At the server's stop"): no new
    /// load starts, every run is cancelled, the running loads are awaited, the requests get
    /// [`STOP_WAIT`] in all, then the databases are closed in parallel, the plain databases and
    /// layers before the bases. Every failure is logged; the first (by name) is answered.
    pub fn shutdown(&self) -> Result<(), ServerError> {
        self.stopping.store(true, Ordering::SeqCst);
        // The background checks of an unclean shutdown end now: a verify under way is cancelled
        // (the engine stops at its next file or chunk) and its thread joined below; nothing is
        // written after the stop. A database whose verify did not finish is not done with its
        // check: it stays in `server.open` (marked), so the next start checks it again from the
        // start.
        if let Some(recovery) = self.recovery.get() {
            let cut_short: Vec<String> = recovery
                .stop()
                .into_iter()
                .filter(|name| self.registry.get(name).is_ok())
                .collect();
            if !cut_short.is_empty() {
                self.lock().interrupted.extend(cut_short);
                self.record_open();
            }
        }
        self.cancel_background_verifies();
        // The running queries end at their next cancel check instead of being awaited.
        let cancelled = self.cancel_runs();
        if cancelled > 0 {
            tracing::info!(
                target: "graphersal_server",
                "stopping: {cancelled} running or queued queries cancelled"
            );
        }
        // A model download stops at its next chunk; its thread cleans up after itself.
        if let Some((true, status)) = self.downloads.cancel() {
            tracing::info!(
                target: "graphersal_server",
                "the download of {} is cancelled: the server stops",
                status.repo
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while self
                .downloads
                .current()
                .is_some_and(|s| s.state == crate::model_download::DownloadState::Running)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let threads: Vec<JoinHandle<()>> =
            std::mem::take(&mut *self.threads.lock().unwrap_or_else(|p| p.into_inner()));
        for thread in threads {
            if thread.join().is_err() {
                tracing::error!(target: "graphersal_server", "a load thread panicked (a bug)");
            }
        }
        // The check threads end promptly (their verifies are cancelled, a database still
        // loading was awaited above): joined before the Stores close.
        if let Some(recovery) = self.recovery.get() {
            recovery.join_workers();
        }
        // Every loaded database leaves the map at once (no request reaches it any more; it
        // stays in the open set while it is closed); the ones loaded while the threads were
        // joined get their runs cancelled too.
        let (layers_and_plain, bases) = {
            let mut state = self.lock();
            let names: Vec<String> = state.loaded.keys().cloned().collect();
            let mut first = Vec::new();
            let mut bases = Vec::new();
            for name in names {
                let Some(db) = state.loaded.remove(&name) else {
                    continue;
                };
                if let Err(err) = db.context.runs().cancel_all() {
                    tracing::warn!(
                        target: "graphersal_server",
                        "database '{name}': its runs cannot be cancelled: {err}"
                    );
                }
                state.unloading.insert(name);
                if db.kind == Kind::Base {
                    bases.push(db);
                } else {
                    first.push(db);
                }
            }
            (first, bases)
        };
        let count = layers_and_plain.len() + bases.len();
        if count == 0 {
            return Ok(());
        }
        tracing::info!(target: "graphersal_server", "stopping: closing {count} databases");
        let started = Instant::now();
        let deadline = started + STOP_WAIT;
        // Layers and plain databases first, the bases after all their layers are closed.
        let mut results = self.close_in_parallel(layers_and_plain, deadline);
        results.extend(self.close_in_parallel(bases, deadline));
        results.sort_by(|a, b| a.0.cmp(&b.0));
        let mut first = None;
        for (_, closed) in results {
            if let Err(err) = closed {
                tracing::warn!(target: "graphersal_server", "at stop: {err}");
                first.get_or_insert(err);
            }
        }
        tracing::info!(
            target: "graphersal_server",
            "stopping: {count} databases closed in {} ms",
            started.elapsed().as_millis()
        );
        first.map_or(Ok(()), Err)
    }

    /// Closes `dbs` (already out of the map, marked unloading) on parallel threads, the
    /// requests holding them awaited until `deadline` at most; answers each close's result by
    /// name. The calling thread closes databases too, so a thread that cannot be spawned only
    /// makes the close slower.
    fn close_in_parallel(
        &self,
        dbs: Vec<LoadedDb>,
        deadline: Instant,
    ) -> Vec<(String, Result<(), ServerError>)> {
        if dbs.is_empty() {
            return Vec::new();
        }
        let helpers = dbs.len().saturating_sub(1).min(MAX_CLOSE_THREADS);
        let queue = Mutex::new(dbs);
        let results = Mutex::new(Vec::new());
        let work = || {
            loop {
                let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop();
                let Some(db) = next else {
                    break;
                };
                let name = db.name.clone();
                let closed = self.close_until(db, deadline, STOP_WAIT);
                self.finish_close(&name, &closed);
                results
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((name, closed));
            }
        };
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for index in 0..helpers {
                match std::thread::Builder::new()
                    .name(format!("graphersal-server-close-{index}"))
                    .spawn_scoped(scope, work)
                {
                    Ok(handle) => handles.push(handle),
                    Err(err) => {
                        tracing::warn!(
                            target: "graphersal_server",
                            "stopping: a close thread cannot be spawned ({err}); closing on \
                             fewer threads"
                        );
                        break;
                    }
                }
            }
            work();
            // Joined here, so a panic is logged instead of being raised by the scope.
            for handle in handles {
                if handle.join().is_err() {
                    tracing::error!(target: "graphersal_server", "a close thread panicked (a bug)");
                }
            }
        });
        results.into_inner().unwrap_or_else(|p| p.into_inner())
    }

    /// The loader's state (a poisoned lock is taken over: every change keeps it consistent).
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The background load of `entry` (module docs).
    fn run_load(self: Arc<Self>, entry: DatabaseEntry, config: DatabaseConfig) {
        let key = entry.name.clone();
        let started = Instant::now();
        let result = self.open_and_build(&entry, &config);
        let mut leftover = None;
        let state_now = {
            let mut state = self.lock();
            state.loading.remove(&key);
            let next = match result {
                Ok(db) if self.stopping.load(Ordering::SeqCst) => {
                    // The server stops: closed again below, never served (open on disk until
                    // then: in the open set as unloading).
                    state.unloading.insert(key.clone());
                    leftover = Some(db);
                    DbState::Unloaded
                }
                Ok(db) => {
                    // A Store the engine opened in maintenance mode (damage found at the open)
                    // is served read-only by the engine itself: state `maintenance`.
                    let damage = db.damage();
                    state.loaded.insert(key.clone(), db);
                    match damage {
                        Some(damage) => DbState::maintenance(damage),
                        None => DbState::Loaded,
                    }
                }
                Err(LoadFailure::NeedsModel(repo)) => DbState::needs_model(repo),
                Err(LoadFailure::Failed(reason)) => DbState::failed(reason),
            };
            let _ = self.registry.set_state(&key, next.clone());
            next
        };
        self.changed.notify_all();
        if let Some(db) = leftover {
            let closed = self.close(db);
            self.finish_close(&key, &closed);
        }
        self.record_open();
        match &state_now {
            DbState::Maintenance { damage } => tracing::error!(
                target: "graphersal_server",
                "database '{key}' is loaded READ-ONLY in maintenance mode: its Store is damaged \
                 ({}); repair it into a new database (graphersal-server db repair {key}) or \
                 restore a backup (graphersal-server db backups {key})",
                damage.lines().next().unwrap_or_default()
            ),
            DbState::Loaded => {
                tracing::info!(
                    target: "graphersal_server",
                    "database '{key}' is loaded ({} ms)",
                    started.elapsed().as_millis()
                );
                self.sync_read_only(&key, config.read_only);
                // A limit change made while the database was loading reaches its context.
                if let Err(err) = self.apply_limits(&key) {
                    tracing::warn!(
                        target: "graphersal_server",
                        "database '{key}': cannot apply its query limits: {err}"
                    );
                }
                // An import's `needs_model` marker: the model is there now.
                if let Err(err) = self.registry.clear_needs_model(&key) {
                    tracing::warn!(
                        target: "graphersal_server",
                        "database '{key}': cannot clear its needs_model marker: {err}"
                    );
                }
            }
            other => tracing::warn!(
                target: "graphersal_server",
                "database '{key}' is not loaded: {other}"
            ),
        }
    }

    /// After a load: a read-only flip made while the database was loading reaches its context.
    fn sync_read_only(&self, key: &str, built_with: bool) {
        let _flip = self.flips.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(entry) = self.registry.get(key) else {
            return;
        };
        let Some(config) = entry.config else {
            return;
        };
        if config.role == DatabaseRole::Base || config.read_only == built_with {
            return;
        }
        if let Some(context) = self.context(key)
            && let Err(err) = context.set_read_only(config.read_only)
        {
            tracing::warn!(
                target: "graphersal_server",
                "database '{key}': cannot turn read-only {}: {err}",
                on_off(config.read_only)
            );
        }
    }

    /// Opens the database of `entry` and builds its served context (module docs). Whatever it
    /// opened is closed again when it fails.
    fn open_and_build(
        &self,
        entry: &DatabaseEntry,
        config: &DatabaseConfig,
    ) -> Result<LoadedDb, LoadFailure> {
        let key = entry.name.clone();
        let (presets, limits) = self.query_presets(entry)?;
        let kind = if config.role == DatabaseRole::Base {
            Kind::Base
        } else if config.kind == DatabaseKind::Layer {
            Kind::Layer
        } else {
            Kind::Plain
        };
        // The journal durability as the file says now (a hand edit since the scan counts).
        let durability = DatabaseConfig::read(&entry.dir)
            .map(|file| file.durability)
            .unwrap_or(config.durability);
        let mut db = Partial {
            loader: self,
            name: key.clone(),
            store: None,
            layer_store: None,
            base: None,
        };
        let (source, served_layer) = match kind {
            Kind::Plain => {
                let dir = entry.store_dir();
                let opened = graphersal_serve::open_store_with(
                    dir,
                    OpenStore::new(),
                    store_options(durability),
                )?;
                log_durability(&key, durability);
                log_notes(&key, &opened.notes);
                let (store, models) = (opened.store, opened.models);
                db.store = Some(store.clone());
                if let Some(repo) = missing_model(&models) {
                    return Err(LoadFailure::NeedsModel(repo));
                }
                (ServedSource::Store(store), None)
            }
            Kind::Layer => {
                let Some(base_name) = config.base.clone() else {
                    return Err(LoadFailure::Failed(
                        "a layer names its base (base = \"<name>\")".to_string(),
                    ));
                };
                let base = self.acquire_base(&base_name, &key)?;
                db.base = Some(fold(&base_name));
                let dir = entry.store_dir();
                let opened = graphersal_serve::open_layer_store_with(
                    dir,
                    &base,
                    OpenStore::new(),
                    store_options(durability),
                )?;
                log_durability(&key, durability);
                log_notes(&key, &opened.notes);
                let store = opened.store;
                db.layer_store = Some(store.clone());
                (ServedSource::layer_store(store, key.clone(), "store"), None)
            }
            Kind::Base => {
                let base = self.acquire_base(&key, &key)?;
                db.base = Some(key.clone());
                let layer = base.new_layer().map_err(|err| {
                    LoadFailure::Failed(format!("cannot serve the base as a layer: {err}"))
                })?;
                let layer = Arc::new(layer);
                (
                    ServedSource::graph(layer.clone(), key.clone(), "store"),
                    Some(layer),
                )
            }
        };
        // A base is read-only for good (its jobs are never run): only a plain or layer
        // database's stored jobs are checked against the backup root.
        let root = match kind {
            Kind::Base => None,
            Kind::Plain | Kind::Layer => self.backup_root.clone(),
        };
        let (launched, dropped) = graphersal_serve::launch(
            source,
            presets,
            move |session: &mut Session| match root {
                Some(root) => drop_jobs_outside(session, &root),
                None => Ok(Vec::new()),
            },
            None,
        )?;
        for warning in &launched.warnings {
            tracing::warn!(target: "graphersal_server", "database '{key}': {warning}");
        }
        for job in &dropped {
            tracing::warn!(
                target: "graphersal_server",
                "database '{key}': dropped the backup job '{}': it writes '{}' outside the \
                 backup root ({}); define it again with a path inside the root \
                 (server.toml [jobs] backup_root)",
                job.job,
                job.path.display(),
                job.reason
            );
        }
        let (read_only, help) = match kind {
            Kind::Base => (true, BASE_HELP.to_string()),
            Kind::Plain | Kind::Layer => (
                config.read_only,
                format!(
                    "An operator turned read-only on for the database '{key}'; ask them to turn \
                     it off to change the data."
                ),
            ),
        };
        let mut builder = launched
            .context_builder(self.host_check.clone())
            .server_name(crate::router::SERVER_NAME)
            // `GET /db/<name>/api/info` `server.version` is this server's, `engine_version`
            // the engine's (graphersal-serve 0.12).
            .server_version(env!("CARGO_PKG_VERSION"))
            .mount_path(Some(format!("/db/{key}")))
            .hooks(Arc::new(DatabaseInfo { name: key.clone() }))
            .read_only(read_only)
            .runtime_read_only(Some(help))
            .file_root(self.backup_root.clone())
            .readers(self.readers());
        if let Some(mcp) = &self.mcp {
            builder = builder.shared_mcp(mcp.clone());
            // A base is read-only for good: its agents see only the reading tools. A plain or
            // layer database keeps the endpoint's profile: its read-only flag is the runtime
            // toggle, whose commit hook refuses an agent's writes too.
            if kind == Kind::Base {
                builder = builder.mcp_profile(Profile::new(true).with_config(mcp.config().clone()));
            }
        }
        if kind == Kind::Layer {
            builder = builder.save_refusal(Some(
                "the database is a layer store: every commit is already durable in it, there is \
                 nothing to save (the base is never written)"
                    .to_string(),
            ));
        }
        let context = builder.build();
        // The launch's job sender is dropped here: the context holds the only one, so the
        // session thread ends with the context.
        drop(launched);
        let ticker = match kind {
            // A base is read-only for good: its ticker would never tick.
            Kind::Base => None,
            Kind::Plain | Kind::Layer => match graphersal_serve::start_job_ticker(&context, None) {
                Ok(ticker) => Some(ticker),
                Err(err) => {
                    tracing::warn!(
                        target: "graphersal_server",
                        "database '{key}': no scheduled jobs: {err}"
                    );
                    None
                }
            },
        };
        let (store, layer_store, base) = db.keep();
        Ok(LoadedDb {
            name: key,
            kind,
            context,
            ticker,
            store,
            layer_store,
            served_layer,
            base,
            limits,
            durability: match kind {
                Kind::Base => None,
                Kind::Plain | Kind::Layer => Some(durability),
            },
        })
    }

    /// The session presets of the database of `entry`: `server.toml`'s `[limits.query]` with
    /// its `database.toml`'s over it, both read now (`crate::limits`); the registry's copy of
    /// the database's limits is refreshed. A file that does
    /// not parse fails the load with its reason.
    /// Also answers the merged limits themselves (kept as the limits in effect).
    fn query_presets(
        &self,
        entry: &DatabaseEntry,
    ) -> Result<(SessionPresets, QueryLimits), LoadFailure> {
        let global = self
            .registry
            .dir()
            .load_config()
            .map_err(|err| LoadFailure::Failed(err.to_string()))?
            .limits
            .query;
        let own = DatabaseConfig::read(&entry.dir)
            .map_err(|err| LoadFailure::Failed(err.to_string()))?
            .limits;
        let limits = own.query.over(&global);
        if !limits.is_empty() {
            tracing::info!(
                target: "graphersal_server",
                "database '{}': query limits {}",
                entry.name,
                limits.summary()
            );
        }
        self.registry.refresh_limits(&entry.name, own);
        Ok((limits.presets(), limits))
    }

    /// The pooled base `base` for the database `user`: from the pool, or read from the base
    /// database's Store into it. `user` is recorded as one of its users.
    fn acquire_base(&self, base: &str, user: &str) -> Result<LayerBase, LoadFailure> {
        let base_key = fold(base);
        let _one_at_a_time = self.pool_loads.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = self.lock().pool.get_mut(&base_key) {
            entry.users.insert(user.to_string());
            return Ok(entry.base.clone());
        }
        let entry = self
            .registry
            .get(&base_key)
            .map_err(|err| LoadFailure::Failed(format!("its base: {err}")))?;
        match &entry.config {
            Some(config) if config.role == DatabaseRole::Base => {}
            Some(_) => {
                return Err(LoadFailure::Failed(format!(
                    "its base '{base_key}' is not a base database (role = \"base\")"
                )));
            }
            None => {
                return Err(LoadFailure::Failed(format!(
                    "its base '{base_key}' is {}",
                    entry.state
                )));
            }
        }
        let started = Instant::now();
        let opened = graphersal_serve::layer_base_of_store(entry.store_dir())?;
        log_notes(&base_key, &opened.notes);
        if let Some(repo) = missing_model(&opened.models) {
            return Err(LoadFailure::NeedsModel(repo));
        }
        let layer_base = opened.base.with_name(base_key.clone());
        tracing::info!(
            target: "graphersal_server",
            "base '{base_key}' is in the pool ({} ms)",
            started.elapsed().as_millis()
        );
        self.lock().pool.insert(
            base_key,
            PoolEntry {
                base: layer_base.clone(),
                users: BTreeSet::from([user.to_string()]),
            },
        );
        Ok(layer_base)
    }

    /// `user` no longer uses the pooled base `base`: the base leaves the pool with its last
    /// user.
    fn release_base(&self, base: &str, user: &str) {
        let mut state = self.lock();
        if let Some(entry) = state.pool.get_mut(base) {
            entry.users.remove(user);
            if entry.users.is_empty() {
                if let Some(entry) = state.pool.remove(base)
                    && self.keeps_graphs()
                {
                    // The process exits after the stop: the frozen base graph is not freed
                    // (module docs, "At the server's stop").
                    std::mem::forget(entry.base);
                }
                tracing::info!(target: "graphersal_server", "base '{base}' left the pool");
                self.forget_memory(&format!("base:{base}"));
            }
        }
    }

    /// Closes an unloaded database (module docs), its requests and scheduled-job runs awaited
    /// for [`UNLOAD_WAIT`] at most.
    fn close(&self, db: LoadedDb) -> Result<(), ServerError> {
        self.close_until(db, Instant::now() + self.unload_wait, self.unload_wait)
    }

    /// [`Loader::close`] awaiting the requests and scheduled-job runs until `deadline` at most
    /// (`waited`: that wait's length, for the warning).
    fn close_until(
        &self,
        mut db: LoadedDb,
        deadline: Instant,
        waited: Duration,
    ) -> Result<(), ServerError> {
        let name = db.name.clone();
        if let Some(ticker) = db.ticker.take()
            && let Err(err) = ticker.stop()
        {
            tracing::warn!(target: "graphersal_server", "database '{name}': {err}");
        }
        // The scheduled-job runs and the requests holding the context finish first.
        loop {
            let runs = db.context.background_runs().unwrap_or(0);
            let holders = Arc::strong_count(&db.context) - 1;
            if runs == 0 && holders == 0 {
                break;
            }
            if Instant::now() >= deadline {
                tracing::warn!(
                    target: "graphersal_server",
                    "database '{name}': closing with {runs} scheduled-job runs and {holders} \
                     requests still running (waited {} ms); a commit they make is refused",
                    waited.as_millis()
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let keep = self.keeps_graphs();
        let LoadedDb {
            context,
            store,
            layer_store,
            served_layer,
            base,
            ..
        } = db;
        let mut context = Some(context);
        let mut served_layer = served_layer;
        if !keep {
            // The session's job queue closes: the session thread ends.
            context = None;
            served_layer = None;
        }
        let mut result = Ok(());
        if let Some(store) = &store
            && let Err(err) = store.shutdown()
        {
            result = Err(close_error(&name, &err.to_string()));
        }
        if let Some(store) = &layer_store
            && let Err(err) = store.shutdown()
        {
            result = Err(close_error(&name, &err.to_string()));
        }
        let kept = keep && result.is_ok();
        if kept {
            // The server stops and the process exits right after (as the graphersal CLI's dev
            // server: `Store::shutdown`, then `process::exit`): the Store is closed cleanly
            // (journal synced, clean flag written, lock released), so freeing its graph would
            // only cost time: a graph of gigabytes freed allocation by allocation takes
            // minutes on some systems (Windows with a paged-out working set). These handles
            // keep it alive until the OS takes the whole process back. A failed close is
            // freed as before (below), and a live unload never gets here.
            std::mem::forget(context);
            std::mem::forget(served_layer);
            std::mem::forget(store);
            std::mem::forget(layer_store);
        } else {
            drop((context, served_layer, store, layer_store));
        }
        if let Some(base) = base {
            self.release_base(&base, &name);
        }
        if let Err(err) = &result {
            tracing::warn!(target: "graphersal_server", "{err}");
        } else if kept {
            tracing::info!(
                target: "graphersal_server",
                "database '{name}' is closed (its Store closed cleanly; its memory is left to \
                 the process's exit)"
            );
        } else {
            tracing::info!(target: "graphersal_server", "database '{name}' is unloaded");
        }
        result
    }
}

/// What a load opened so far: closed again unless [`Partial::keep`] takes it.
struct Partial<'a> {
    loader: &'a Loader,
    name: String,
    store: Option<Arc<Store>>,
    layer_store: Option<Arc<Store<LayeredGraph>>>,
    base: Option<String>,
}

impl Partial<'_> {
    /// The handles, kept by the loaded database.
    #[allow(clippy::type_complexity)]
    fn keep(
        mut self,
    ) -> (
        Option<Arc<Store>>,
        Option<Arc<Store<LayeredGraph>>>,
        Option<String>,
    ) {
        (self.store.take(), self.layer_store.take(), self.base.take())
    }
}

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        if let Some(store) = self.store.take()
            && let Err(err) = store.shutdown()
        {
            tracing::warn!(target: "graphersal_server", "database '{}': {err}", self.name);
        }
        if let Some(store) = self.layer_store.take()
            && let Err(err) = store.shutdown()
        {
            tracing::warn!(target: "graphersal_server", "database '{}': {err}", self.name);
        }
        if let Some(base) = self.base.take() {
            self.loader.release_base(&base, &self.name);
        }
    }
}

/// The first embedding model whose blob is missing.
fn missing_model(models: &[ModelInfo]) -> Option<String> {
    models
        .iter()
        .find(|model| matches!(model.state, ModelState::Missing))
        .map(|model| model.repo.clone())
}

/// The Store options a plain or layer database is opened with: its journal durability
/// (`database.toml` `durability`), the engine's defaults otherwise.
fn store_options(durability: Durability) -> StoreOptions {
    StoreOptions::new().with_durability(durability.engine())
}

/// Logs the journal durability a Store was opened with, when it is not the default.
fn log_durability(name: &str, durability: Durability) {
    if !durability.is_default() {
        tracing::info!(
            target: "graphersal_server",
            "database '{name}': its store is opened with durability {durability}"
        );
    }
}

/// Logs what an open found.
fn log_notes(name: &str, notes: &[OpenNote]) {
    for note in notes {
        let text = note_text(name, &note.headline, &note.details, &note.commands);
        match note.level {
            NoteLevel::Warning => tracing::warn!(target: "graphersal_server", "{text}"),
            _ => tracing::info!(target: "graphersal_server", "{text}"),
        }
    }
}

/// The log line of an open's note of the database `name`. The engine names its own CLI's
/// `graphersal store models default <store> <repo>` (a closed store) for a Store whose models
/// have no default; the server's command replaces it (KBFIX: it works while the database is
/// loaded, and the server holds the Store's lock, so the engine's command would be refused).
fn note_text(
    name: &str,
    headline: &str,
    details: &[(String, String)],
    commands: &[(String, String)],
) -> String {
    let mut text = format!("database '{name}': {headline}");
    for (key, value) in details {
        text.push_str(&format!("; {key}: {value}"));
    }
    for (why, command) in commands {
        match command.strip_prefix("graphersal store models default ") {
            Some(args) => {
                let repo = args.split_whitespace().last().unwrap_or("<repo>");
                text.push_str(&format!(
                    "; or make one the default (it may stay loaded): graphersal-server models \
                     default {name} {repo} --dir <server directory> (or Default model... on the \
                     Databases tab)"
                ));
            }
            None => text.push_str(&format!("; {why}: {command}")),
        }
    }
    text
}

fn close_error(name: &str, reason: &str) -> ServerError {
    ServerError::Serve {
        name: name.to_string(),
        message: format!("its Store did not close cleanly: {reason}"),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Drops the stored jobs of the session's database that write outside the backup `root`
/// (`graphersal_serve::jobs_outside_file_root`: an imported, restored or cloned store may carry
/// backup jobs pointing anywhere, and the ticker or `jobs/run` would run them). Runs in the
/// launch, before the context exists, so no request or tick sees them; answers what it dropped
/// (each job once). A drop that fails fails the load: such a job is never served.
fn drop_jobs_outside(
    session: &mut Session,
    root: &Path,
) -> Result<Vec<graphersal_serve::JobOutsideFileRoot>, String> {
    let definitions = session
        .graph()
        .definitions(Some(graphersal::catalog::DefinitionKind::JOB))
        .map_err(|err| format!("cannot read the stored jobs: {err}"))?;
    let mut outside = graphersal_serve::jobs_outside_file_root(&definitions, root);
    outside.dedup_by(|a, b| a.job == b.job);
    for job in &outside {
        session.drop_job(&job.job).map_err(|err| {
            format!(
                "the backup job '{}' writes outside the backup root and cannot be dropped: {err}",
                job.job
            )
        })?;
    }
    Ok(outside)
}

#[cfg(test)]
#[path = "loader_tests.rs"]
mod tests;
