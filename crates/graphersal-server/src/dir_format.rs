//! The format version of a server directory, and its migrations.
//!
//! ONE format version covers the server's OWN files in a server directory: `server.toml`,
//! `access.toml`, `aliases.toml`, `mcp.toml`, each database's `databases/<name>/database.toml`
//! and the per-database backups' sidecars `backups/<name>/<stamp>.toml` (the patterns of
//! `files::SERVER_FILES`). The JSON state files (`databases/*/verify.json`, `sessions/*.json`,
//! `recovery.json`, `server.open`, ...) carry their own `version` and are ignored when unknown,
//! so they are not migrated. Nothing below `databases/*/store/` belongs to it: the Stores are
//! the engine's, which versions and upgrades them itself. The format is the top-level key
//! `format` of `server.toml` ([`FORMAT_KEY`]); a `server.toml` without it is format 1, the
//! layout of every graphersal-server up to 0.3.x. The key is written only from format 2 on, so
//! today's directories stay unchanged on disk, and a graphersal-server 0.3.x (whose
//! `server.toml` parser refuses unknown keys) refuses a directory upgraded past 1.
//!
//! - A directory of a NEWER format than this binary knows ([`CURRENT_FORMAT`]), or one older
//!   than the oldest it upgrades ([`MIN_FORMAT`]), is refused by everything that opens it:
//!   [`ServerError::DirectoryFormat`] (help: run a newer graphersal-server, or roll back an
//!   upgrade by hand). [`crate::config::ServerConfig::parse`] refuses such a `server.toml`
//!   itself (it reads the key before anything else), so every reader of the configuration
//!   refuses it too; [`check`] does the same without parsing the rest.
//! - An OLDER format (from [`MIN_FORMAT`]) is upgraded automatically by `serve`
//!   ([`crate::serve::start`]) and by the offline console ([`crate::ops::Admin::open_offline`]),
//!   with the server lock held ([`upgrade`] takes the lock as proof) and before the registry
//!   scan. The read-only looks (`openapi --dir`, `status` of a stopped server) never upgrade:
//!   `openapi --dir` refuses with a help naming the upgrade ([`require_current`]), `status`
//!   reports it as pending.
//! - The restore of a server backup ([`crate::server_backup::restore`]) runs the SAME
//!   migrations over the archive's files, in memory, BEFORE it parses them (module docs
//!   there).
//!
//! # Migrations
//!
//! A migration (one row of `UPGRADES`, from format `from` to `from + 1`) is a function over an
//! in-memory `FileSet` (path -> bytes, plus the paths it removes): the server's own files of a
//! directory read from the disk (an upgrade) or from a server backup (a restore). It declares
//! the paths it may read, change, create or remove (`Migration::paths`, patterns: `*` is one
//! name, `*.toml` one name ending in `.toml`); the set refuses every other path. The rules:
//!
//! - A migration reads and writes UNTYPED values only: `toml::Table` / `toml::Value`,
//!   `serde_json::Value` or text. It never uses the current typed structs (`ServerConfig`,
//!   `AccessFile`, `DatabaseConfig`, ...): those describe the CURRENT format, so a 1 -> 2
//!   migration written with them would stop compiling, or change its meaning, when a later
//!   format changes them. Written with untyped values it keeps meaning the same forever.
//! - It names only the server's own files (never `upgrades/`, never a database's `store/`).
//! - It need not be idempotent: every run starts from the original files (crash safety below).
//! - It is tested through BOTH paths against the golden fixtures of 0.3.2:
//!   `tests/data/v0.3.2/srv` (a directory) and `tests/data/v0.3.2/server-backup.zip` (its
//!   server backup), with the same migrated files.
//!
//! After the migrations, `format = <current>` is written into the set's `server.toml`
//! (`stamp_text`), by both paths.
//!
//! # The upgrade sequence (on disk)
//!
//! 1. Under `upgrades/` (mode `0700`): an interrupted copy phase's staging directory
//!    (`upgrades/.partial-*`) is removed (the files were not touched yet).
//! 2. The server's own files are read into a `FileSet` (with their modes).
//! 3. A copy of every file the migrations may change or remove (the set's files their declared
//!    paths match, and always `server.toml`) is made into
//!    `upgrades/.partial-<from>-<to>-<stamp>/` (the same relative paths; each file keeps its
//!    mode), with the record `upgrade.json` (from, to, the copied files, the declared files
//!    that did not exist, state `running`); the staging directory is then renamed to
//!    `upgrades/<from>-<to>-<stamp>/` (`<stamp>` = the UTC time with `-` for `:`). Until this
//!    rename nothing was changed.
//! 4. The migrations of `UPGRADES` run in order, `from` to the current format, IN MEMORY;
//!    `format` is written into the set's `server.toml`. The files they create are added to the
//!    record's `absent` list (before anything is written).
//! 5. The changed and created files are written (atomically, each with its mode; a new file
//!    owner only) and the removed ones removed; `server.toml` LAST (it carries `format`).
//! 6. The record's state becomes `done`; the upgrade is logged and audited
//!    ([`crate::audit::AuditEvent::DirectoryUpgraded`]).
//!
//! # Crash safety
//!
//! A crash (or an error) before `server.toml` is written leaves it at the old format, so the
//! next open upgrades again. It finds the record of the unfinished upgrade from that format and
//! first puts every copied file back (atomically, with its mode) and removes every recorded
//! file that did not exist, then reads the files and runs the migrations again: each run starts
//! from the original files, so a migration need NOT be idempotent. A crash after `server.toml`
//! was written leaves a record in state `running` whose format is reached: the next open marks
//! it `done`.
//!
//! The copy in `upgrades/` is kept for the operator: to roll an upgrade back by hand (with no
//! server running), copy its files back over the directory's, remove the files its record
//! lists as `absent`, and run the older graphersal-server again (`book/src/troubleshooting.md`
//! "Undo a directory upgrade"). Nothing removes it automatically; it is not part of a server
//! backup.
//!
//! A server backup records the directory format in its manifest
//! ([`crate::server_backup::Manifest::directory_format`]); its restore migrates the archive's
//! files in memory before it reads them, and keeps no copy in `upgrades/` (the archive is the
//! original).
//!
//! # Changing the format
//!
//! A change to the meaning or shape of a server directory file bumps [`CURRENT_FORMAT`] and
//! adds a row to `UPGRADES` (`from` = the old current format) with its migration (untyped
//! values only) and a test through both paths against the golden fixtures
//! `tests/data/v0.3.2/` (written by the released 0.3.2: format 1). `REVIEWED_FOR` must then be
//! moved too: a unit test fails until it is. Raising [`MIN_FORMAT`] drops the oldest
//! migrations: a directory or archive of an older format is then refused, with the help to
//! open it with an intermediate graphersal-server release first.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audit::{Audit, AuditEvent};
use crate::error::ServerError;
use crate::layout::{CONFIG_FILE, ServerDir, sync_dir, write_atomic_private};
use crate::lock::ServerLock;

#[path = "dir_format_files.rs"]
pub(crate) mod files;

pub(crate) use files::FileSet;
use files::{below, in_domain, is_exact, matches, plain_relative};

/// The server directory format this binary writes (and the newest it opens).
pub const CURRENT_FORMAT: u32 = 1;

/// The oldest server directory format this binary upgrades (format 1: every directory up to
/// graphersal-server 0.3.x).
pub const MIN_FORMAT: u32 = 1;

/// The key of `server.toml` that holds the format (top level; absent = format 1).
pub const FORMAT_KEY: &str = "format";

/// The directory of the copies the upgrades made (`upgrades/` of the server directory).
pub const UPGRADES_DIR: &str = "upgrades";

/// The record of one upgrade inside its copy directory.
pub const UPGRADE_RECORD: &str = "upgrade.json";

/// The prefix of a copy directory still being written (`upgrades/.partial-...`).
const STAGING_PREFIX: &str = ".partial-";

/// The comment line written above the `format` key.
const FORMAT_COMMENT: &str =
    "# The format of this server directory: written by graphersal-server, never edit it.";

/// One step of the upgrade table: the migration from format `from` to `from + 1` (module
/// docs, "Migrations": over a [`FileSet`], untyped values only).
#[derive(Clone, Copy)]
pub(crate) struct Migration {
    /// The format it upgrades from (it upgrades to `from + 1`).
    pub(crate) from: u32,
    /// What it changes, in words (logs).
    pub(crate) what: &'static str,
    /// The paths it may read, change, create or remove: `/`-separated patterns relative to
    /// the server directory (`*` = one name, `*.toml` = one name ending in `.toml`), within
    /// the server's own files.
    pub(crate) paths: &'static [&'static str],
    /// The migration itself: it changes the set in place.
    pub(crate) run: fn(&mut FileSet) -> Result<(), ServerError>,
}

impl std::fmt::Debug for Migration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Migration")
            .field("from", &self.from)
            .field("what", &self.what)
            .field("paths", &self.paths)
            .finish()
    }
}

/// The upgrade table: one row per format from [`MIN_FORMAT`] up to (not including)
/// [`CURRENT_FORMAT`], in order (module docs). Empty while format 1 is the only one.
pub(crate) const UPGRADES: &[Migration] = &[];

/// The (oldest, current) formats [`UPGRADES`] was last reviewed for. Changing
/// [`CURRENT_FORMAT`] or [`MIN_FORMAT`] without reviewing the table (and moving this) fails the
/// test `the_upgrade_table_covers_every_format`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const REVIEWED_FOR: (u32, u32) = (1, 1);

/// The formats a binary handles and its upgrade table (the tests swap it: [`testing`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan {
    /// The format it writes.
    pub(crate) current: u32,
    /// The oldest it upgrades.
    pub(crate) min: u32,
    /// The upgrade table.
    pub(crate) upgrades: &'static [Migration],
}

/// This binary's plan.
const PRODUCTION: Plan = Plan {
    current: CURRENT_FORMAT,
    min: MIN_FORMAT,
    upgrades: UPGRADES,
};

thread_local! {
    /// The plan of this thread when a test set one ([`testing::Use`]).
    static TEST_PLAN: Cell<Option<Plan>> = const { Cell::new(None) };
    /// Where this thread's next upgrade stops (tests: [`testing::fail_at`]).
    static FAIL_AT: Cell<Option<FailAt>> = const { Cell::new(None) };
}

/// The plan in effect on this thread.
pub(crate) fn plan() -> Plan {
    if cfg!(test) {
        TEST_PLAN.with(Cell::get).unwrap_or(PRODUCTION)
    } else {
        PRODUCTION
    }
}

/// The newest server directory format this binary opens (it writes it):
/// [`CURRENT_FORMAT`].
pub fn supported_format() -> u32 {
    plan().current
}

/// Where a test stops an upgrade, as a crash would ([`testing::fail_at`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailAt {
    /// After the copy into `upgrades/` (nothing migrated yet).
    Copied,
    /// After the migration from this format.
    Migrated(u32),
    /// After `format` was written, before the record says `done`.
    Stamped,
}

/// `Err` when a test asked this thread's upgrade to stop at `at`.
fn fail_point(at: FailAt) -> Result<(), ServerError> {
    if cfg!(test) && FAIL_AT.with(Cell::get) == Some(at) {
        FAIL_AT.with(|cell| cell.set(None));
        return Err(ServerError::Config {
            path: PathBuf::from(UPGRADES_DIR),
            message: format!("test fail point {at:?}"),
        });
    }
    Ok(())
}

/// The format of the `server.toml` text `text` (`path` names it in errors): its top-level
/// [`FORMAT_KEY`], else 1. A text that is not TOML answers 1 (the configuration's own parse
/// reports it).
///
/// `Err`: [`ServerError::Config`] for a `format` that is not a whole number of at least 1.
pub(crate) fn format_of_text(text: &str, path: &Path) -> Result<u32, ServerError> {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return Ok(1);
    };
    match table.get(FORMAT_KEY) {
        None => Ok(1),
        Some(toml::Value::Integer(n)) if *n >= 1 => {
            u32::try_from(*n).map_err(|_| bad_format(path, &n.to_string()))
        }
        Some(other) => Err(bad_format(path, &other.to_string())),
    }
}

/// The refusal of a `format` value that is not a format.
fn bad_format(path: &Path, value: &str) -> ServerError {
    ServerError::Config {
        path: path.to_path_buf(),
        message: format!(
            "{FORMAT_KEY}: expected a whole number of at least 1, not {value} (the key is \
             written by graphersal-server; never edit it)"
        ),
    }
}

/// The refusal of a directory whose format `found` this binary does not open.
pub(crate) fn unsupported(dir: &Path, found: u32) -> ServerError {
    let plan = plan();
    ServerError::DirectoryFormat {
        dir: dir.to_path_buf(),
        found,
        min: plan.min,
        supported: plan.current,
    }
}

/// `Err` ([`unsupported`]) when the format `found` of the directory `dir` is newer than this
/// binary's or older than the oldest it upgrades.
pub(crate) fn refuse_unsupported(dir: &Path, found: u32) -> Result<(), ServerError> {
    let plan = plan();
    if found > plan.current || found < plan.min {
        return Err(unsupported(dir, found));
    }
    Ok(())
}

/// The format of the server directory `dir` (its `server.toml`'s [`FORMAT_KEY`], else 1).
///
/// `Err`: [`ServerError::Io`] when `server.toml` cannot be read; [`ServerError::Config`] for a
/// `format` that is not a whole number of at least 1.
pub fn format_of(dir: &ServerDir) -> Result<u32, ServerError> {
    let path = dir.config_path();
    let text =
        crate::layout::read_replaced(&path).map_err(|err| ServerError::io("read", &path, err))?;
    format_of_text(&text, &path)
}

/// The format of the server directory `dir`, refused when this binary does not open it
/// (newer than [`supported_format`], or older than [`MIN_FORMAT`]). Never writes: an older
/// format it upgrades is answered as it is (`< supported_format()`: an upgrade is pending).
///
/// `Err`: [`ServerError::DirectoryFormat`]; the errors of [`format_of`].
pub fn check(dir: &ServerDir) -> Result<u32, ServerError> {
    let found = format_of(dir)?;
    refuse_unsupported(dir.root(), found)?;
    Ok(found)
}

/// [`check`] for a read-only look that cannot upgrade (`openapi --dir`): an older format is
/// refused too, with a help naming what upgrades it.
///
/// `Err`: as [`check`]; [`ServerError::Refused`] for a format an upgrade is pending for.
pub fn require_current(dir: &ServerDir) -> Result<(), ServerError> {
    let found = check(dir)?;
    let current = supported_format();
    if found < current {
        return Err(ServerError::Refused {
            name: dir.root().display().to_string(),
            message: format!(
                "the server directory has format {found} and is upgraded to format {current} \
                 by its next start (graphersal-server serve or start) or console command (such \
                 as graphersal-server db list); this look at it does not upgrade it"
            ),
        });
    }
    Ok(())
}

/// What an upgrade of a server directory did ([`upgrade`]), or the last one it records
/// ([`last_upgrade`]).
///
/// `#[non_exhaustive]`: further details may be added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DirectoryUpgrade {
    /// The format before.
    pub from: u32,
    /// The format after.
    pub to: u32,
    /// The copy of the files it changed (`upgrades/<from>-<to>-<stamp>/`).
    pub backup: PathBuf,
    /// When it started and finished (RFC 3339 UTC; `finished_at` empty when it did not).
    pub started_at: String,
    /// When it finished.
    pub finished_at: String,
    /// Whether it took over an interrupted upgrade (its files put back from its copy first).
    pub resumed: bool,
}

/// The state of an upgrade's record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RecordState {
    /// Started, not finished (the copy is complete).
    Running,
    /// Finished: `format` was written.
    Done,
    /// Given up: its files were put back for an upgrade to another format.
    Abandoned,
}

/// `upgrade.json`: the record of one upgrade in its copy directory (module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// Always 1 (the record's own version).
    version: u32,
    /// The format before.
    from: u32,
    /// The format after.
    to: u32,
    /// Its state.
    state: RecordState,
    /// When the upgrade started.
    started_at: String,
    /// When it finished (empty until then).
    #[serde(default)]
    finished_at: String,
    /// The graphersal-server version that ran it.
    server_version: String,
    /// The copied files (`/`-separated, relative to the server directory and to the copy).
    files: Vec<String>,
    /// The files that did not exist before (a migration may create them; put back = removed).
    #[serde(default)]
    absent: Vec<String>,
}

/// Upgrades the server directory `dir` to [`supported_format`] when it is older (module docs).
/// `lock` is the server lock of `dir`, held by the caller. `audit` records the upgrade.
/// `Ok(None)`: nothing to do.
///
/// `Err`: [`ServerError::DirectoryFormat`] for a format this binary does not open; the errors
/// of a migration or a file operation (the directory stays at its old format: the next open
/// upgrades again, module docs).
pub fn upgrade(
    dir: &ServerDir,
    lock: &ServerLock,
    audit: &Audit,
) -> Result<Option<DirectoryUpgrade>, ServerError> {
    let _ = lock;
    upgrade_by(dir, plan(), audit)
}

/// [`upgrade`] with the plan `plan`.
fn upgrade_by(
    dir: &ServerDir,
    plan: Plan,
    audit: &Audit,
) -> Result<Option<DirectoryUpgrade>, ServerError> {
    let found = format_of(dir)?;
    if found > plan.current || found < plan.min {
        return Err(unsupported(dir.root(), found));
    }
    let upgrades = dir.upgrades();
    remove_staging(&upgrades);
    // An upgrade that wrote `format` and stopped before its record said so.
    for (path, mut record) in records(&upgrades) {
        if record.state == RecordState::Running && record.to == found {
            record.state = RecordState::Done;
            if record.finished_at.is_empty() {
                record.finished_at = crate::database::utc_now();
            }
            write_record(&path, &record)?;
        }
    }
    if found == plan.current {
        return Ok(None);
    }
    let steps = steps(plan, found, &dir.config_path())?;
    // An interrupted upgrade from this format: its files back first.
    let mut resumed = None;
    for (path, mut record) in records(&upgrades) {
        if record.state != RecordState::Running || record.from != found {
            continue;
        }
        put_back(dir, &path, &record)?;
        if record.to == plan.current && resumed.is_none() {
            resumed = Some((path, record));
        } else {
            record.state = RecordState::Abandoned;
            write_record(&path, &record)?;
        }
    }
    let was_resumed = resumed.is_some();
    let (original, modes) = FileSet::load(dir)?;
    let (backup, mut record) = match resumed {
        Some(found) => found,
        None => copy_files(dir, &original, &steps, found, plan.current)?,
    };
    tracing::info!(
        target: "graphersal_server",
        "server directory {}: upgrading from format {found} to {} (the files it changes were \
         copied into {})",
        dir.root().display(),
        plan.current,
        backup.display()
    );
    fail_point(FailAt::Copied)?;
    let mut files = original.clone();
    run_steps(&mut files, &steps, plan.current)?;
    note_created(dir, &original, &files, &backup, &mut record)?;
    write_changes(dir, &original, &files, &modes)?;
    fail_point(FailAt::Stamped)?;
    record.state = RecordState::Done;
    record.finished_at = crate::database::utc_now();
    write_record(&backup, &record)?;
    audit.record(AuditEvent::DirectoryUpgraded {
        from: found,
        to: plan.current,
        backup: backup.clone(),
    });
    tracing::info!(
        target: "graphersal_server",
        "server directory {} upgraded from format {found} to {}",
        dir.root().display(),
        plan.current
    );
    Ok(Some(DirectoryUpgrade {
        from: found,
        to: plan.current,
        backup,
        started_at: record.started_at,
        finished_at: record.finished_at,
        resumed: was_resumed,
    }))
}

/// The migrations from `found` to `plan.current`, in order, their declared paths checked
/// (`path` names the server directory's configuration in errors).
pub(crate) fn steps(plan: Plan, found: u32, path: &Path) -> Result<Vec<Migration>, ServerError> {
    let defect = |message: String| ServerError::Config {
        path: path.to_path_buf(),
        message,
    };
    (found..plan.current)
        .map(|from| {
            let rows: Vec<&Migration> = plan.upgrades.iter().filter(|m| m.from == from).collect();
            let [one] = rows.as_slice() else {
                return Err(defect(format!(
                    "this graphersal-server has no single upgrade of a server directory from \
                     format {from} (a defect of its upgrade table)"
                )));
            };
            for pattern in one.paths {
                if !plain_relative(pattern) || !in_domain(pattern) {
                    return Err(defect(format!(
                        "the upgrade from format {from} names {pattern:?}, not a plain path of \
                         the server's own files (a defect of its upgrade table)"
                    )));
                }
            }
            Ok(**one)
        })
        .collect()
}

/// Runs the migrations `steps` over `files` in order, each limited to its declared paths, then
/// writes `format = <to>` into the set's `server.toml` (module docs, "Migrations"). The ONE
/// migration path of the upgrade on disk and of the restore of a server backup. Nothing to do
/// without steps.
///
/// `Err`: the error of a migration; [`ServerError::Config`] for a set without `server.toml`,
/// or one `format` cannot be written into.
pub(crate) fn run_steps(
    files: &mut FileSet,
    steps: &[Migration],
    to: u32,
) -> Result<(), ServerError> {
    if steps.is_empty() {
        return Ok(());
    }
    for step in steps {
        tracing::info!(
            target: "graphersal_server",
            "server directory upgrade {} -> {}: {}",
            step.from,
            step.from + 1,
            step.what
        );
        files.scoped(step.from, step.paths, step.run)?;
        fail_point(FailAt::Migrated(step.from))?;
    }
    let config = PathBuf::from(CONFIG_FILE);
    let text = files
        .text(CONFIG_FILE)?
        .ok_or_else(|| ServerError::Config {
            path: config.clone(),
            message: "the migrated files have no server.toml".to_string(),
        })?;
    let stamped = stamp_text(text, to).map_err(|message| ServerError::Config {
        path: config,
        message,
    })?;
    files.set(CONFIG_FILE, stamped)
}

/// Adds the files the migrations created (in `files`, not in `original`) to the record's
/// `absent` list and writes it, before any of them is written (module docs, step 4). A created
/// file the directory has (one the set did not read) is a defect: refused.
fn note_created(
    dir: &ServerDir,
    original: &FileSet,
    files: &FileSet,
    backup: &Path,
    record: &mut Record,
) -> Result<(), ServerError> {
    let mut added = false;
    for rel in files.changed().chain(files.removed()) {
        if original.has(rel) {
            if !record.files.iter().any(|f| f == rel) {
                return Err(ServerError::Config {
                    path: below(dir.root(), rel),
                    message: "the upgrade changes this file but did not copy it first (a defect \
                              of its upgrade table)"
                        .to_string(),
                });
            }
            continue;
        }
        if !files.has(rel) || record.absent.iter().any(|f| f == rel) {
            // Created and removed again, or listed already.
            continue;
        }
        let path = below(dir.root(), rel);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(ServerError::Config {
                path,
                message: "the upgrade creates this file, but the directory has it already (a \
                          defect of its upgrade table)"
                    .to_string(),
            });
        }
        record.absent.push(rel.to_string());
        added = true;
    }
    if added {
        record.absent.sort();
        write_record(backup, record)?;
    }
    Ok(())
}

/// Writes the files the migrations changed or created and removes the removed ones (module
/// docs, step 5): each changed file with its mode (`modes`), a new one owner only, its parent
/// directory made when missing; `server.toml` LAST.
fn write_changes(
    dir: &ServerDir,
    original: &FileSet,
    files: &FileSet,
    modes: &BTreeMap<String, fs::Permissions>,
) -> Result<(), ServerError> {
    let write = |rel: &str| -> Result<(), ServerError> {
        let Some(bytes) = files.bytes(rel) else {
            return Ok(());
        };
        if original.bytes(rel) == Some(bytes) {
            return Ok(());
        }
        let target = below(dir.root(), rel);
        if let Some(parent) = target.parent()
            && !parent.exists()
        {
            crate::security::create_private_dir(parent)?;
        }
        // Written owner only first, then given its old mode (a secret is never wider).
        write_atomic_private(&target, bytes)?;
        if let Some(mode) = modes.get(rel) {
            fs::set_permissions(&target, mode.clone())
                .map_err(|err| ServerError::io("set the permissions of", &target, err))?;
        }
        Ok(())
    };
    for rel in files.changed().filter(|rel| *rel != CONFIG_FILE) {
        write(rel)?;
    }
    for rel in files.removed().filter(|rel| original.has(rel)) {
        let target = below(dir.root(), rel);
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(ServerError::io("remove", &target, err)),
        }
    }
    write(CONFIG_FILE)
}

/// Removes the staging directories an interrupted copy left (`upgrades/.partial-*`): nothing
/// was migrated while one existed. A failure is a warning.
fn remove_staging(upgrades: &Path) {
    let Ok(entries) = fs::read_dir(upgrades) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
            && let Err(err) = fs::remove_dir_all(entry.path())
        {
            tracing::warn!(
                target: "graphersal_server",
                "cannot remove the interrupted upgrade copy {}: {err}",
                entry.path().display()
            );
        }
    }
}

/// The records of `upgrades/` (copy directory, record), oldest first (by name: the stamp
/// orders them within one `<from>-<to>`); unreadable records are left out with a warning.
fn records(upgrades: &Path) -> Vec<(PathBuf, Record)> {
    let Ok(entries) = fs::read_dir(upgrades) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf, Record)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(STAGING_PREFIX) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        match read_record(&path) {
            Ok(record) => found.push((stamp_of(&name, &record), path, record)),
            Err(message) => tracing::warn!(
                target: "graphersal_server",
                "upgrade copy {}: {message}",
                path.display()
            ),
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
        .into_iter()
        .map(|(_, path, record)| (path, record))
        .collect()
}

/// The sort key of a copy directory: its start time, then its name.
fn stamp_of(name: &str, record: &Record) -> String {
    format!("{}/{name}", record.started_at)
}

/// The record of the copy directory `copy`.
fn read_record(copy: &Path) -> Result<Record, String> {
    let path = copy.join(UPGRADE_RECORD);
    let text = fs::read_to_string(&path).map_err(|err| format!("cannot read its record: {err}"))?;
    serde_json::from_str(&text).map_err(|err| format!("its record does not parse: {err}"))
}

/// Writes `record` into the copy directory `copy` (atomically, owner only).
fn write_record(copy: &Path, record: &Record) -> Result<(), ServerError> {
    let text = serde_json::to_string_pretty(record).map_err(|err| ServerError::Config {
        path: copy.join(UPGRADE_RECORD),
        message: err.to_string(),
    })?;
    write_atomic_private(&copy.join(UPGRADE_RECORD), format!("{text}\n").as_bytes())
}

/// Copies the files of `original` that `steps` may change or remove (their declared paths
/// match), and `server.toml`, into a new copy directory (module docs, step 3); answers it and
/// its record (the declared exact paths that do not exist listed as absent).
fn copy_files(
    dir: &ServerDir,
    original: &FileSet,
    steps: &[Migration],
    from: u32,
    to: u32,
) -> Result<(PathBuf, Record), ServerError> {
    let mut files = vec![CONFIG_FILE.to_string()];
    let mut absent = Vec::new();
    for step in steps {
        for pattern in step.paths {
            if is_exact(pattern) && !original.has(pattern) {
                absent.push((*pattern).to_string());
            }
        }
    }
    for (rel, _) in original.files() {
        if steps
            .iter()
            .any(|step| step.paths.iter().any(|p| matches(p, rel)))
        {
            files.push(rel.to_string());
        }
    }
    files.sort();
    files.dedup();
    absent.sort();
    absent.dedup();
    let upgrades = dir.upgrades();
    crate::security::create_private_dir(&upgrades)?;
    let started_at = crate::database::utc_now();
    let name = format!("{from}-{to}-{}", started_at.replace(':', "-"));
    let staging = upgrades.join(format!("{STAGING_PREFIX}{name}"));
    let _ = fs::remove_dir_all(&staging);
    crate::security::create_private_dir(&staging)?;
    let mut copied = Vec::new();
    for rel in files {
        let source = below(dir.root(), &rel);
        match fs::metadata(&source) {
            Ok(meta) if meta.is_file() => {
                let target = below(&staging, &rel);
                if let Some(parent) = target.parent() {
                    crate::security::create_private_dir(parent)?;
                }
                copy_synced(&source, &target)?;
                copied.push(rel);
            }
            Ok(_) => {
                return Err(ServerError::Config {
                    path: source,
                    message: "an upgrade copies files only, and this is not a file".to_string(),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => absent.push(rel),
            Err(err) => return Err(ServerError::io("read", &source, err)),
        }
    }
    absent.sort();
    absent.dedup();
    let record = Record {
        version: 1,
        from,
        to,
        state: RecordState::Running,
        started_at,
        finished_at: String::new(),
        server_version: env!("CARGO_PKG_VERSION").to_string(),
        files: copied,
        absent,
    };
    write_record(&staging, &record)?;
    sync_dir(&staging).map_err(|err| ServerError::io("sync", &staging, err))?;
    let mut target = upgrades.join(&name);
    let mut n = 2;
    while target.exists() {
        target = upgrades.join(format!("{name}-{n}"));
        n += 1;
    }
    fs::rename(&staging, &target).map_err(|err| ServerError::io("rename", &staging, err))?;
    sync_dir(&upgrades).map_err(|err| ServerError::io("sync", &upgrades, err))?;
    Ok((target, record))
}

/// Copies the file `source` to the NEW file `target` with its mode, flushed to the disk.
///
/// The bytes go through the one handle that created `target` (owner only on Unix until the
/// copy's mode is set on that handle), and that handle is flushed: Windows refuses to flush a
/// handle opened read-only (`FlushFileBuffers` needs write access: "Access is denied"), and
/// reopening `target` for writing would fail when the source, and so the copy, is read-only.
fn copy_synced(source: &Path, target: &Path) -> Result<(), ServerError> {
    let copy = || -> io::Result<()> {
        let mut from = fs::File::open(source)?;
        let mode = from.metadata()?.permissions();
        let mut to = crate::layout::create_new_file(target, true)?;
        io::copy(&mut from, &mut to)?;
        to.set_permissions(mode)?;
        to.sync_all()
    };
    copy().map_err(|err| ServerError::io("copy", source, err))
}

/// Puts the files of the interrupted upgrade `record` (copy directory `copy`) back into `dir`
/// and removes the files it lists as absent (module docs, crash safety).
fn put_back(dir: &ServerDir, copy: &Path, record: &Record) -> Result<(), ServerError> {
    for rel in &record.files {
        if !plain_relative(rel) {
            continue;
        }
        let source = below(copy, rel);
        let target = below(dir.root(), rel);
        let bytes = fs::read(&source).map_err(|err| ServerError::io("read", &source, err))?;
        // Written owner only first, then given the copy's mode (a secret is never wider).
        write_atomic_private(&target, &bytes)?;
        let mode = fs::metadata(&source)
            .map_err(|err| ServerError::io("read", &source, err))?
            .permissions();
        fs::set_permissions(&target, mode)
            .map_err(|err| ServerError::io("set the permissions of", &target, err))?;
    }
    for rel in &record.absent {
        if !plain_relative(rel) {
            continue;
        }
        let target = below(dir.root(), rel);
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(ServerError::io("remove", &target, err)),
        }
    }
    tracing::info!(
        target: "graphersal_server",
        "server directory {}: the interrupted upgrade {} -> {} was undone from {}",
        dir.root().display(),
        record.from,
        record.to,
        copy.display()
    );
    Ok(())
}

/// Whether `line` opens a table (`[section]`, `[[array]]`).
fn opens_table(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// Whether `line` assigns the top-level key [`FORMAT_KEY`].
fn assigns_format(line: &str) -> bool {
    line.trim_start()
        .strip_prefix(FORMAT_KEY)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// The `server.toml` text `text` with `format = <format>` (and its comment) at the top level,
/// replacing an earlier one; the rest unchanged (checked by parsing both).
///
/// `Err`: why the text cannot be stamped (it does not parse, or the result would not be the
/// same table with the new format).
pub(crate) fn stamp_text(text: &str, format: u32) -> Result<String, String> {
    let before: toml::Table = toml::from_str(text).map_err(|err| err.message().to_string())?;
    let lines: Vec<&str> = text.lines().collect();
    let top_end = lines
        .iter()
        .position(|line| opens_table(line))
        .unwrap_or(lines.len());
    let mut kept: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i < top_end && (assigns_format(line) || line.trim() == FORMAT_COMMENT) {
            continue;
        }
        kept.push((*line).to_string());
    }
    // After the leading comment block (and its blank lines), before the first key or table.
    let at = kept
        .iter()
        .position(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .unwrap_or(kept.len());
    let mut insert = vec![
        FORMAT_COMMENT.to_string(),
        format!("{FORMAT_KEY} = {format}"),
    ];
    if at < kept.len() {
        insert.push(String::new());
    }
    kept.splice(at..at, insert);
    let mut out = kept.join("\n");
    out.push('\n');
    let after: toml::Table = toml::from_str(&out).map_err(|err| err.message().to_string())?;
    let mut expected = before;
    expected.insert(
        FORMAT_KEY.to_string(),
        toml::Value::Integer(i64::from(format)),
    );
    if after != expected {
        return Err(format!(
            "the {FORMAT_KEY} key cannot be written into it without changing its other keys"
        ));
    }
    Ok(out)
}

/// The last finished upgrade `dir`'s `upgrades/` records, if any.
pub fn last_upgrade(dir: &ServerDir) -> Option<DirectoryUpgrade> {
    records(&dir.upgrades())
        .into_iter()
        .rev()
        .find(|(_, record)| record.state == RecordState::Done)
        .map(|(backup, record)| DirectoryUpgrade {
            from: record.from,
            to: record.to,
            backup,
            started_at: record.started_at,
            finished_at: record.finished_at,
            resumed: false,
        })
}

/// The format of `dir` for a report (`status` of a stopped server, the start block): the
/// format found, the one this binary writes, and whether an upgrade is pending. `None` when
/// `server.toml` cannot be read.
pub fn describe(dir: &ServerDir) -> Option<String> {
    let found = format_of(dir).ok()?;
    let current = supported_format();
    Some(if found == current {
        found.to_string()
    } else if found < current {
        format!("{found} (upgraded to {current} at the next start or console command)")
    } else {
        format!("{found} (newer than this graphersal-server reads: {current})")
    })
}

/// Swapping the plan and stopping an upgrade on purpose (unit tests).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Sets this thread's plan until dropped.
    pub(crate) struct Use(Option<Plan>);

    impl Drop for Use {
        fn drop(&mut self) {
            TEST_PLAN.with(|cell| cell.set(self.0));
            FAIL_AT.with(|cell| cell.set(None));
        }
    }

    /// This thread runs with `plan` until the answer is dropped.
    pub(crate) fn use_plan(plan: Plan) -> Use {
        Use(TEST_PLAN.with(|cell| cell.replace(Some(plan))))
    }

    /// This thread's next upgrade stops at `at` (as a crash would).
    pub(crate) fn fail_at(at: FailAt) {
        FAIL_AT.with(|cell| cell.set(Some(at)));
    }

    /// The description appended by [`TO_2`] to every database (once per run).
    pub(crate) const MARK_2: &str = " [format 2]";

    /// The file [`TO_2`] creates.
    pub(crate) const FILE_2: &str = "format2.toml";

    /// The pattern of every database's `database.toml`.
    const DATABASE_FILES: &str = "databases/*/database.toml";

    /// The test migration 1 -> 2: every database's description gets [`MARK_2`] (NOT
    /// idempotent on purpose: a re-run after a crash must start from the copy), and the new
    /// file [`FILE_2`] is created.
    pub(crate) const TO_2: Migration = Migration {
        from: 1,
        what: "test: mark every database's description, create format2.toml",
        paths: &[DATABASE_FILES, FILE_2],
        run: |files| {
            for path in files.paths(DATABASE_FILES)? {
                let mut table = files.table(&path)?.unwrap_or_default();
                let description = table
                    .get("description")
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                table.insert(
                    "description".to_string(),
                    toml::Value::String(format!("{description}{MARK_2}")),
                );
                files.set_table(&path, &table)?;
            }
            files.set(FILE_2, "made = \"by the test migration\"\n")
        },
    };

    /// The test migration 2 -> 3: `aliases.toml` gets a comment line on top.
    pub(crate) const TO_3: Migration = Migration {
        from: 2,
        what: "test: a comment on top of aliases.toml",
        paths: &[crate::layout::ALIASES_FILE],
        run: |files| {
            let text = files
                .text(crate::layout::ALIASES_FILE)?
                .unwrap_or_default()
                .to_string();
            files.set(crate::layout::ALIASES_FILE, format!("# format 3\n{text}"))
        },
    };

    /// The key of the OLD shape [`TO_2_SHAPE`] migrates: `[limits] upload_mebibytes` (the
    /// current parser of `server.toml` refuses it as unknown).
    pub(crate) const OLD_UPLOAD_KEY: &str = "upload_mebibytes";

    /// A test migration 1 -> 2 that changes a file's SHAPE: `server.toml`'s `[limits]
    /// upload_mebibytes = N` (an old shape the current parser refuses) becomes `upload_bytes =
    /// N * 2^20`. Untyped (a `toml::Table`), as every migration.
    pub(crate) const TO_2_SHAPE: Migration = Migration {
        from: 1,
        what: "test: [limits] upload_mebibytes becomes upload_bytes",
        paths: &[CONFIG_FILE],
        run: |files| {
            let mut table = files.table(CONFIG_FILE)?.unwrap_or_default();
            if let Some(toml::Value::Table(limits)) = table.get_mut("limits")
                && let Some(value) = limits.remove(OLD_UPLOAD_KEY)
            {
                let mebibytes = value.as_integer().unwrap_or_default();
                limits.insert(
                    "upload_bytes".to_string(),
                    toml::Value::Integer(mebibytes << 20),
                );
            }
            files.set_table(CONFIG_FILE, &table)
        },
    };

    /// A plan whose current format is 2 by the shape change [`TO_2_SHAPE`].
    pub(crate) const PLAN_SHAPE: Plan = Plan {
        current: 2,
        min: 1,
        upgrades: &[TO_2_SHAPE],
    };

    /// A plan whose current format is 2 (the table [`TO_2`]).
    pub(crate) const PLAN_2: Plan = Plan {
        current: 2,
        min: 1,
        upgrades: &[TO_2],
    };

    /// A plan whose current format is 3 (the table [`TO_2`], [`TO_3`]).
    pub(crate) const PLAN_3: Plan = Plan {
        current: 3,
        min: 1,
        upgrades: &[TO_2, TO_3],
    };
}

#[cfg(test)]
#[path = "dir_format_fixture_tests.rs"]
mod fixture_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::testing::*;
    use super::*;
    use crate::audit::MemoryAudit;
    use crate::ops::{Admin, CreateSpec};
    use crate::test_support::TempDir;

    #[test]
    fn the_upgrade_table_covers_every_format() {
        assert_eq!(
            REVIEWED_FOR,
            (MIN_FORMAT, CURRENT_FORMAT),
            "CURRENT_FORMAT or MIN_FORMAT changed: review UPGRADES (one migration per format \
             from MIN_FORMAT up to CURRENT_FORMAT, with a test against the golden fixture \
             tests/data/v0.3.2/), then move REVIEWED_FOR"
        );
        // This binary's table and the test tables: one migration per format, none else.
        for plan in [PRODUCTION, PLAN_2, PLAN_3, PLAN_SHAPE] {
            assert!(plan.min >= 1 && plan.min <= plan.current, "{plan:?}");
            for from in plan.min..plan.current {
                let rows = plan.upgrades.iter().filter(|m| m.from == from).count();
                assert_eq!(rows, 1, "format {from}: {plan:?}");
            }
            assert!(
                plan.upgrades
                    .iter()
                    .all(|m| (plan.min..plan.current).contains(&m.from)),
                "{plan:?}"
            );
        }
    }

    #[test]
    fn the_format_key_is_read_absent_is_1_and_bad_values_are_refused() {
        let path = Path::new("server.toml");
        assert_eq!(
            format_of_text("listen = \"127.0.0.1:0\"\n", path).unwrap(),
            1
        );
        assert_eq!(format_of_text("format = 7\n[mcp]\n", path).unwrap(), 7);
        assert_eq!(format_of_text("not toml [", path).unwrap(), 1);
        // A `format` inside a table is no format.
        assert_eq!(format_of_text("[mcp]\nformat = 3\n", path).unwrap(), 1);
        for bad in [
            "format = 0",
            "format = -1",
            "format = \"2\"",
            "format = 1.5",
        ] {
            let err = format_of_text(bad, path).unwrap_err();
            assert!(err.to_string().contains("whole number"), "{bad}: {err}");
        }
    }

    #[test]
    fn stamping_writes_the_key_at_the_top_and_keeps_the_rest() {
        let text = crate::config::default_config_text();
        let stamped = stamp_text(&text, 2).unwrap();
        assert!(stamped.contains("\nformat = 2\n"), "{stamped}");
        // The comment block on top stays first; the key comes before the first key.
        assert!(stamped.starts_with(text.lines().next().unwrap()));
        let at = stamped.find("format = 2").unwrap();
        assert!(at < stamped.find("\nlisten =").unwrap(), "{stamped}");
        // Restamping replaces it (and its comment): one each.
        let again = stamp_text(&stamped, 3).unwrap();
        assert_eq!(again.matches("format =").count(), 1, "{again}");
        assert_eq!(again.matches(FORMAT_COMMENT).count(), 1, "{again}");
        assert!(again.contains("format = 3"));
        // A text without comments or keys.
        assert_eq!(
            stamp_text("", 2).unwrap(),
            format!("{FORMAT_COMMENT}\nformat = 2\n")
        );
        assert_eq!(
            stamp_text("[mcp]\nenabled = true\n", 2).unwrap(),
            format!("{FORMAT_COMMENT}\nformat = 2\n\n[mcp]\nenabled = true\n")
        );
        assert!(stamp_text("not toml [", 2).is_err());
    }

    /// A server directory with two databases (descriptions) and an alias.
    fn populated(temp: &TempDir) -> ServerDir {
        let dir = ServerDir::init(temp.path().join("srv")).unwrap().dir;
        let (admin, _lock) = Admin::open_offline(&dir).unwrap();
        admin
            .create("acme", &CreateSpec::plain().with_description("first"))
            .unwrap();
        admin
            .create("beta", &CreateSpec::plain().with_description("second"))
            .unwrap();
        admin.alias_set("prod", "acme").unwrap();
        dir
    }

    fn description(dir: &ServerDir, name: &str) -> String {
        let text = fs::read_to_string(
            dir.databases()
                .join(name)
                .join(crate::database::DATABASE_FILE),
        )
        .unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        table["description"].as_str().unwrap().to_string()
    }

    fn upgrade_now(
        dir: &ServerDir,
        audit: &Audit,
    ) -> Result<Option<DirectoryUpgrade>, ServerError> {
        let lock = ServerLock::acquire(dir).unwrap();
        upgrade(dir, &lock, audit)
    }

    #[test]
    fn an_older_directory_is_copied_then_migrated_then_stamped_and_audited() {
        let temp = TempDir::new("dirformat-upgrade");
        let dir = populated(&temp);
        let config_before = fs::read_to_string(dir.config_path()).unwrap();
        let aliases_before = fs::read_to_string(dir.aliases_path()).unwrap();
        let _plan = use_plan(PLAN_2);
        assert_eq!(check(&dir).unwrap(), 1);
        assert!(
            require_current(&dir)
                .unwrap_err()
                .to_string()
                .contains("upgraded to format 2")
        );
        let memory = Arc::new(MemoryAudit::default());
        let audit = Audit::new(memory.clone()).with_actor(Some("operator".to_string()));
        let done = upgrade_now(&dir, &audit).unwrap().expect("upgraded");
        assert_eq!((done.from, done.to, done.resumed), (1, 2, false));
        assert!(done.backup.starts_with(dir.upgrades()));
        let name = done
            .backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("1-2-") && !name.contains(':'), "{name}");
        // The migrated files, the format written last.
        assert_eq!(description(&dir, "acme"), format!("first{MARK_2}"));
        assert_eq!(description(&dir, "beta"), format!("second{MARK_2}"));
        assert!(dir.root().join(FILE_2).is_file());
        assert_eq!(format_of(&dir).unwrap(), 2);
        let config = fs::read_to_string(dir.config_path()).unwrap();
        assert_eq!(config, stamp_text(&config_before, 2).unwrap());
        assert_eq!(
            fs::read_to_string(dir.aliases_path()).unwrap(),
            aliases_before
        );
        // The copy: the originals, with their modes; the record.
        assert_eq!(
            fs::read_to_string(done.backup.join(CONFIG_FILE)).unwrap(),
            config_before
        );
        let copied = below(&done.backup, "databases/acme/database.toml");
        assert!(fs::read_to_string(&copied).unwrap().contains("\"first\""));
        let record = read_record(&done.backup).unwrap();
        assert_eq!(record.state, RecordState::Done);
        assert_eq!(record.absent, vec![FILE_2.to_string()]);
        assert!(record.files.contains(&CONFIG_FILE.to_string()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir.upgrades()), 0o700);
            assert_eq!(mode(&done.backup), 0o700);
            assert_eq!(
                mode(&done.backup.join(CONFIG_FILE)),
                mode(&dir.config_path())
            );
        }
        // Audited, and reported as the last upgrade.
        let lines = memory.lines();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("upgraded from format 1 to 2")),
            "{lines:?}"
        );
        assert_eq!(last_upgrade(&dir).unwrap().backup, done.backup);
        // Nothing more to do; the directory is current and its checks pass.
        assert!(upgrade_now(&dir, &audit).unwrap().is_none());
        require_current(&dir).unwrap();
        crate::security::check(&dir).unwrap();
        assert_eq!(memory.lines().len(), lines.len());
    }

    #[test]
    fn a_crash_at_any_step_is_undone_and_upgraded_again_from_the_originals() {
        let audit = Audit::default();
        for at in [
            FailAt::Copied,
            FailAt::Migrated(1),
            FailAt::Migrated(2),
            FailAt::Stamped,
        ] {
            let temp = TempDir::new("dirformat-crash");
            let dir = populated(&temp);
            let aliases_before = fs::read_to_string(dir.aliases_path()).unwrap();
            let _plan = use_plan(PLAN_3);
            fail_at(at);
            let err = upgrade_now(&dir, &audit).unwrap_err();
            assert!(err.to_string().contains("fail point"), "{at:?}: {err}");
            let expected_format = if at == FailAt::Stamped { 3 } else { 1 };
            assert_eq!(format_of(&dir).unwrap(), expected_format, "{at:?}");
            // The next open finishes it: from the originals, so each migration ran once.
            let again = upgrade_now(&dir, &audit).unwrap();
            if at == FailAt::Stamped {
                assert!(again.is_none(), "{at:?}");
            } else {
                assert!(again.expect("upgraded").resumed, "{at:?}");
            }
            assert_eq!(format_of(&dir).unwrap(), 3, "{at:?}");
            assert_eq!(
                description(&dir, "acme"),
                format!("first{MARK_2}"),
                "{at:?}"
            );
            assert_eq!(
                fs::read_to_string(dir.aliases_path()).unwrap(),
                format!("# format 3\n{aliases_before}"),
                "{at:?}"
            );
            // One copy, finished.
            let records = records(&dir.upgrades());
            assert_eq!(records.len(), 1, "{at:?}: {records:?}");
            assert_eq!(records[0].1.state, RecordState::Done, "{at:?}");
            assert!(last_upgrade(&dir).is_some());
        }
    }

    #[test]
    fn a_read_only_file_is_copied_with_its_mode_and_flushed() {
        // The copy is flushed through its creating handle: reopening a read-only copy for
        // writing (what Windows needs to flush it) would be refused on every platform.
        let temp = TempDir::new("dirformat-readonly");
        let source = temp.path().join("database.toml");
        let target = temp.path().join("copy.toml");
        fs::write(&source, "name = \"acme\"\n").unwrap();
        let mut read_only = fs::metadata(&source).unwrap().permissions();
        read_only.set_readonly(true);
        fs::set_permissions(&source, read_only).unwrap();
        copy_synced(&source, &target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "name = \"acme\"\n");
        assert!(fs::metadata(&target).unwrap().permissions().readonly());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode(&target), mode(&source));
        }
        // An existing target is never overwritten.
        assert!(copy_synced(&source, &target).is_err());
        // Writable again, so the temporary directory can be removed (Windows refuses to
        // delete a read-only file).
        for path in [&source, &target] {
            let mut writable = fs::metadata(path).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            fs::set_permissions(path, writable).unwrap();
        }
    }

    #[test]
    fn an_interrupted_copy_is_removed_and_the_originals_are_untouched() {
        let temp = TempDir::new("dirformat-staging");
        let dir = populated(&temp);
        let _plan = use_plan(PLAN_2);
        // A copy interrupted before its rename.
        let staging = dir.upgrades().join(".partial-1-2-2026-01-01T00-00-00Z");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(CONFIG_FILE), "half").unwrap();
        upgrade_now(&dir, &Audit::default())
            .unwrap()
            .expect("upgraded");
        assert!(!staging.exists());
        assert_eq!(records(&dir.upgrades()).len(), 1);
    }

    #[test]
    fn a_newer_or_too_old_directory_is_refused_by_every_opener_here() {
        let temp = TempDir::new("dirformat-newer");
        let dir = populated(&temp);
        let text = fs::read_to_string(dir.config_path()).unwrap();
        fs::write(dir.config_path(), stamp_text(&text, 99).unwrap()).unwrap();
        let refused = |err: ServerError| {
            assert!(
                matches!(
                    err,
                    ServerError::DirectoryFormat {
                        found: 99,
                        supported: CURRENT_FORMAT,
                        ..
                    }
                ),
                "{err}"
            );
            assert!(err.to_string().contains("format 99"), "{err}");
        };
        refused(check(&dir).unwrap_err());
        refused(upgrade_now(&dir, &Audit::default()).unwrap_err());
        refused(dir.load_config().unwrap_err());
        refused(Admin::open_offline(&dir).map(|_| ()).unwrap_err());
        refused(
            crate::registry::Registry::peek(&dir)
                .map(|_| ())
                .unwrap_err(),
        );
        refused(
            crate::openapi::offline_spec(&dir, None, None)
                .map(|_| ())
                .unwrap_err(),
        );
        refused(
            crate::serve::start(dir.root(), crate::serve::ServeOptions::new())
                .map(|_| ())
                .unwrap_err(),
        );
        refused(
            crate::console::run(&dir, &crate::console::DbCommand::List)
                .map(|_| ())
                .unwrap_err(),
        );
        refused(
            crate::layout::ServerDir::init(dir.root())
                .map(|_| ())
                .unwrap_err(),
        );
        refused(crate::daemon::status(dir.root()).map(|_| ()).unwrap_err());
        refused(
            crate::daemon::start(
                dir.root(),
                Path::new("graphersal-server-not-run"),
                &[],
                std::time::Duration::from_secs(1),
            )
            .map(|_| ())
            .unwrap_err(),
        );
        // Nothing was written: no copy, the text unchanged.
        assert!(!dir.upgrades().exists());
        assert!(
            fs::read_to_string(dir.config_path())
                .unwrap()
                .contains("format = 99")
        );

        // Older than the oldest this binary upgrades.
        let _plan = use_plan(Plan {
            current: 3,
            min: 2,
            upgrades: &[TO_3],
        });
        fs::write(dir.config_path(), &text).unwrap();
        let err = check(&dir).unwrap_err();
        assert!(
            matches!(
                err,
                ServerError::DirectoryFormat {
                    found: 1,
                    min: 2,
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn the_offline_console_and_serve_upgrade_and_report_it() {
        let temp = TempDir::new("dirformat-openers");
        let dir = populated(&temp);
        let serve_temp = TempDir::new("dirformat-serve");
        let serve_dir = populated(&serve_temp);
        let _plan = use_plan(PLAN_2);
        // The offline console upgrades before its scan.
        let outcome = crate::console::run(&dir, &crate::console::DbCommand::List).unwrap();
        let upgraded = outcome.directory_upgrade.clone().expect("upgraded");
        assert_eq!((upgraded.from, upgraded.to), (1, 2));
        assert_eq!(format_of(&dir).unwrap(), 2);
        let rows = outcome.body["databases"].as_array().unwrap();
        assert!(
            rows.iter()
                .any(|row| row["description"] == format!("first{MARK_2}").as_str()),
            "{rows:?}"
        );
        // A second command: nothing to upgrade.
        let outcome = crate::console::run(&dir, &crate::console::DbCommand::List).unwrap();
        assert!(outcome.directory_upgrade.is_none());

        // serve on an older directory upgrades it at start and reports it.
        let dir = serve_dir;
        let running = crate::serve::start(
            dir.root(),
            crate::serve::ServeOptions::new().with_listen("127.0.0.1:0".parse().unwrap()),
        )
        .unwrap();
        let upgraded = running
            .directory_upgrade()
            .cloned()
            .expect("upgraded at start");
        assert_eq!((upgraded.from, upgraded.to), (1, 2));
        assert_eq!(format_of(&dir).unwrap(), 2);
        let block = crate::console::start_block(&running);
        assert!(block.contains("Directory upgrade"), "{block}");
        assert!(block.contains("1 -> 2"), "{block}");
        assert_eq!(
            running
                .registry()
                .get("acme")
                .unwrap()
                .config
                .unwrap()
                .description,
            format!("first{MARK_2}")
        );
        running.stop().unwrap();
    }

    #[test]
    fn init_writes_the_current_format_and_refuses_another_in_a_given_file() {
        let temp = TempDir::new("dirformat-init");
        // Format 1: nothing is written.
        let report = ServerDir::init(temp.path().join("one")).unwrap();
        let text = fs::read_to_string(report.dir.config_path()).unwrap();
        assert!(!text.contains("format ="), "{text}");
        let given = ServerDir::init_configured(temp.path().join("given1"), "format = 1\n");
        given.expect("the current format is fine");
        let err =
            ServerDir::init_configured(temp.path().join("given2"), "format = 2\n").unwrap_err();
        assert!(
            matches!(err, ServerError::DirectoryFormat { found: 2, .. }),
            "{err}"
        );
        assert!(!temp.path().join("given2").exists());
        // A binary of format 2 writes it into every new directory.
        let _plan = use_plan(PLAN_2);
        let report = ServerDir::init(temp.path().join("two")).unwrap();
        assert_eq!(format_of(&report.dir).unwrap(), 2);
        report.dir.load_config().unwrap();
        let err =
            ServerDir::init_configured(temp.path().join("given3"), "format = 1\n").unwrap_err();
        assert!(err.to_string().contains("written by the server"), "{err}");
        let report =
            ServerDir::init_configured(temp.path().join("given4"), "format = 2\n").unwrap();
        assert_eq!(format_of(&report.dir).unwrap(), 2);
    }
}
