//! Verify, repair and swap (round 3 B-CRASH, [`crate::recovery`]): the admin side of a
//! damaged Store.
//!
//! - [`Admin::verify`]: the engine's scrub of one database's Store, always a FULL verify (every
//!   file read whole: the deep check, `VerifyOptions::new()`). A loaded plain or layer
//!   database: its open Store (`Store::verify_with`, the context held so an unload waits; what
//!   it read is recorded in the Store's `VERIFIED` sidecar, so the next incremental verify, the
//!   check after an unclean shutdown, skips it); found damage under the damage policy
//!   `maintenance` makes the engine refuse writes, and the database's state becomes
//!   `maintenance`. Anything else (unloaded, failed, needs-model, a base, the console without a
//!   server): its files (`Store::verify_dir_with`, no lock, nothing written; a layer Store is
//!   verified without its base). The result carries `incremental`, `files_checked` and
//!   `files_skipped` ([`VerifyFacts`]). Audited as [`AuditEvent::DatabaseChecked`].
//! - [`Admin::repair`]: the engine's repair (`Store::repair_to` of the open Store, else
//!   `Store::repair_dir`) into a NEW database built in `tmp/` (default name
//!   `<name>-repaired`, `-2`, ... when taken): never in place, the damaged database is not
//!   changed. The new database is a plain database with the damaged one's description and
//!   read-only flag, `auto_load` off; the engine verifies it before the build is committed. A
//!   layer or base database is refused (the engine repairs plain Stores only; a base's new
//!   identity would not match its layers): restore a backup instead.
//! - [`Admin::swap`]: the repaired copy takes the damaged database's name: both unloaded first
//!   (the old one is loaded again afterwards when it was loaded), `databases/<name>/` moves to
//!   `trash/`, `databases/<with>/` is renamed to `databases/<name>/` and gets the old
//!   `database.toml` back (description, flags, limits), the name `<with>` is gone (its grants
//!   and MCP settings removed; refused while an alias names it). Grants, aliases and MCP
//!   settings of `<name>` stay. Both must be plain normal databases.

use graphersal::exec::CancelToken;
use graphersal::persist::{
    DamagePolicy, ModelState, PersistError, RepairReport, Store, StoreFailure, VerifyOptions,
    VerifyScope,
};
use serde_json::{Value, json};

use super::{Admin, store_error};
use crate::audit::AuditEvent;
use crate::database::{DatabaseConfig, DatabaseKind, DatabaseRole};
use crate::error::ServerError;
use crate::loader::OpenStoreRef;
use crate::names::fold;
use crate::recovery::{LastVerify, VERDICT_DAMAGED, VERDICT_NEEDS_MODEL, VERDICT_OK, VerifyFacts};
use crate::registry::{DatabaseEntry, DbState};

/// How many diverged elements a repair answer lists (the count is always given).
const DIVERGED_SHOWN: usize = 100;

/// What [`Admin::verify`] found.
///
/// `#[non_exhaustive]`: further details may be added.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Verified {
    /// The database (real name).
    pub name: String,
    /// What the verify found.
    pub facts: VerifyFacts,
    /// The database's state afterwards (`maintenance` when the verify froze its open Store).
    pub state: DbState,
}

/// What [`Admin::repair`] built.
///
/// `#[non_exhaustive]`: further details may be added.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Repaired {
    /// The damaged database (unchanged).
    pub source: String,
    /// The new database.
    pub entry: DatabaseEntry,
    /// The engine's report.
    pub report: RepairReport,
}

/// What [`Admin::swap`] did.
///
/// `#[non_exhaustive]`: further details may be added.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Swapped {
    /// The database under the kept name now.
    pub entry: DatabaseEntry,
    /// The name that is gone.
    pub with: String,
    /// Where the replaced database went.
    pub trash: std::path::PathBuf,
    /// Whether it was loaded again (it was loaded before).
    pub reloaded: bool,
    /// How many grants on the gone name were removed.
    pub grants_removed: usize,
}

/// Why a verify did not produce a result ([`Admin::verify_background`]).
#[derive(Debug)]
pub(crate) enum VerifyEnd {
    /// The verify failed ([`Admin::verify`]'s errors).
    Failed(ServerError),
    /// It was cancelled, or its result discarded: the server stops, or the database was
    /// unloaded or reloaded while its Store was verified (the reason in words).
    Cancelled(String),
}

/// What a background verify runs under ([`Admin::verify_background`]).
struct Background<'a> {
    /// Whether its result is wanted no more (the stop, the token).
    cancelled: &'a dyn Fn() -> bool,
    /// The token the engine's verify checks.
    token: &'a CancelToken,
    /// The part of the Store it verifies.
    scope: VerifyScope,
    /// The facts of the part verified before (the check's `Load` part), joined with this one's.
    earlier: Option<VerifyFacts>,
}

impl From<ServerError> for VerifyEnd {
    fn from(err: ServerError) -> Self {
        VerifyEnd::Failed(err)
    }
}

impl Admin {
    /// Verifies the database `name` (module docs).
    ///
    /// One verify per database runs at a time (also against the check after an unclean
    /// shutdown): another one under way is [`ServerError::Busy`].
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::Busy`]; [`ServerError::Store`] when the
    /// verify itself fails (a Store that cannot be read at all).
    pub fn verify(&self, name: &str) -> Result<Verified, ServerError> {
        let key = self.registry.get(name)?.name;
        let _guard = match &self.loader {
            Some(loader) => Some(loader.begin_verify(&key)?),
            None => None,
        };
        match self.verify_run(&key, None) {
            Ok(verified) => Ok(verified),
            Err(VerifyEnd::Failed(err)) => Err(err),
            Err(VerifyEnd::Cancelled(reason)) => Err(ServerError::refused(&key, reason)),
        }
    }

    /// The verify of the check after an unclean shutdown ([`crate::recovery`]): an INCREMENTAL
    /// verify (the engine reads only what an earlier verify of the Store did not read whole, or
    /// what changed since; `VerifyOptions::with_incremental`) under a cancel token of its own,
    /// which the server's stop and an unload of the database cancel
    /// ([`crate::Loader::register_background_verify`]); the engine then stops at its next file
    /// or chunk ([`VerifyEnd::Cancelled`]: nothing is written, the state is not touched). It
    /// never holds the database's context, waits for another verify of the database to end
    /// first, and ends early when `cancelled()` answers true. A result is discarded too when
    /// the database was unloaded or loaded again meanwhile.
    pub(crate) fn verify_background(
        &self,
        name: &str,
        scope: VerifyScope,
        earlier: Option<VerifyFacts>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Verified, VerifyEnd> {
        let key = self.registry.get(name)?.name;
        let token = CancelToken::new();
        let _registered = self
            .loader
            .as_ref()
            .map(|loader| loader.register_background_verify(&key, token.clone()));
        let stop = || cancelled() || token.is_cancelled();
        let _guard = match &self.loader {
            Some(loader) => loop {
                match loader.begin_verify(&key) {
                    Ok(guard) => break Some(guard),
                    Err(ServerError::Busy { .. }) => {
                        if stop() {
                            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    Err(err) => return Err(err.into()),
                }
            },
            None => None,
        };
        self.verify_run(
            &key,
            Some(Background {
                cancelled: &stop,
                token: &token,
                scope,
                earlier,
            }),
        )
    }

    /// The first part of the check after an unclean shutdown ([`crate::recovery`]): the engine's
    /// `Load` verify (`VerifyScope::Load`: what loading the database needs, checksums only, no
    /// graph built) of the database's FILES, before the database is loaded. Incremental,
    /// cancellable like [`Admin::verify_background`] (its token is registered the same way),
    /// and it records nothing: no last verify, no state change, no audit record; the check
    /// does that when its second part ended. The database is not loaded by it.
    pub(crate) fn verify_load_background(
        &self,
        name: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<VerifyFacts, VerifyEnd> {
        let entry = self.registry.get(name)?;
        let key = entry.name.clone();
        let token = CancelToken::new();
        let _registered = self
            .loader
            .as_ref()
            .map(|loader| loader.register_background_verify(&key, token.clone()));
        let stop = || cancelled() || token.is_cancelled();
        let _guard = match &self.loader {
            Some(loader) => loop {
                match loader.begin_verify(&key) {
                    Ok(guard) => break Some(guard),
                    Err(ServerError::Busy { .. }) => {
                        if stop() {
                            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    Err(err) => return Err(err.into()),
                }
            },
            None => None,
        };
        if stop() {
            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
        }
        let options = VerifyOptions::new()
            .with_incremental(true)
            .with_scope(VerifyScope::Load)
            .with_cancel(token.clone());
        let verified = Store::verify_dir_with(entry.store_dir().as_path(), &options);
        if let Err(PersistError::Store {
            cause: StoreFailure::Cancelled,
            ..
        }) = &verified
        {
            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
        }
        if stop() {
            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
        }
        match verified {
            Ok(report) => Ok(VerifyFacts::of(&report, "files")),
            Err(err) => Err(store_error(&key, &format!("cannot verify it: {err}")).into()),
        }
    }

    /// Why a background verify of `key` was cancelled: the server stops, else the database
    /// was unloaded.
    fn cancel_reason(&self, key: &str) -> String {
        if self.loader.as_ref().is_none_or(|l| l.is_stopping()) {
            "the server is stopping".to_string()
        } else {
            format!(
                "the database was unloaded before its verify ended (the verify was cancelled); \
                 it stays in server.open and is checked again from the start at the next start; \
                 to verify it now: graphersal-server db verify {key}"
            )
        }
    }

    /// The verify of the database `key` (its real name), the verify right taken: FULL and
    /// recorded for an admin (`background` `None`), incremental and cancellable for the check
    /// after an unclean shutdown ([`Admin::verify_background`]).
    fn verify_run(
        &self,
        key: &str,
        background: Option<Background<'_>>,
    ) -> Result<Verified, VerifyEnd> {
        let entry = self.registry.get(key)?;
        let key = entry.name.clone();
        let cancelled = || background.as_ref().is_some_and(|b| (b.cancelled)());
        // An admin's verify is the deep check: every file read whole, and what it read is
        // recorded (an open writable Store's `VERIFIED`) for the next incremental verify.
        let options = match &background {
            Some(b) => VerifyOptions::new()
                .with_incremental(true)
                .with_scope(b.scope)
                .with_cancel(b.token.clone()),
            None => VerifyOptions::new(),
        };
        let open = self.loader.as_ref().and_then(|l| l.open_store_of(&key));
        // An admin's verify holds the context (an unload waits for it); the background check
        // does not (an unload or the stop never waits for it).
        let (_context, open) = match open {
            Some((context, store)) => (background.is_none().then_some(context), Some(store)),
            None => (None, None),
        };
        let failed = |err: graphersal::persist::PersistError| {
            store_error(&key, &format!("cannot verify it: {err}"))
        };
        #[cfg(test)]
        if let Some(b) = &background
            && let Some(loader) = &self.loader
        {
            loader.pause_verify(b.token);
        }
        let verified = match &open {
            Some(OpenStoreRef::Plain(store)) => store.verify_with(&options).map(|report| {
                let frozen = frozen(store.damage_found().ok(), store.damage_policy().ok());
                (report, "open store", frozen)
            }),
            Some(OpenStoreRef::Layer(store)) => store.verify_with(&options).map(|report| {
                let frozen = frozen(store.damage_found().ok(), store.damage_policy().ok());
                (report, "open store", frozen)
            }),
            None => Store::verify_dir_with(entry.store_dir().as_path(), &options)
                .map(|report| (report, "files", false)),
        };
        // A cancelled verify found nothing and changed nothing (but its record of verified
        // files): a clean interruption, not a failure.
        if let Err(PersistError::Store {
            cause: StoreFailure::Cancelled,
            ..
        }) = &verified
        {
            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
        }
        // A result nobody is waiting for any more is dropped: the server stops, or the Store
        // that was verified is not the database's open one any more.
        if cancelled() {
            return Err(VerifyEnd::Cancelled(self.cancel_reason(&key)));
        }
        if let (Some(opened), Some(loader)) = (&open, &self.loader)
            && background.is_some()
            && !loader
                .open_store_of(&key)
                .is_some_and(|(_, now)| now.is_same(opened))
        {
            return Err(VerifyEnd::Cancelled(
                "the database was unloaded while it was verified: the result is discarded".into(),
            ));
        }
        let (report, how, frozen) = match verified {
            Ok(verified) => {
                // Read to the end: a mark of an earlier verify cut short is done with.
                if let Some(loader) = &self.loader {
                    loader.verify_ended(&key);
                }
                verified
            }
            Err(err) => {
                let err = failed(err);
                self.keep_last_verify(&key, &LastVerify::failed(&err.to_string(), now_ms()));
                return Err(err.into());
            }
        };
        let mut facts = VerifyFacts::of(&report, how);
        if let Some(earlier) = background.as_ref().and_then(|b| b.earlier.clone()) {
            facts.absorb(earlier);
        }
        if !facts.ok {
            // A missing blob of an embedding model is named as that model (B-VERIFY).
            let models = self.models();
            let missing: Vec<String> = report
                .models
                .iter()
                .filter(|m| matches!(m.state, ModelState::Missing))
                .map(|m| m.repo.clone())
                .collect();
            // Exactly by the blob's content address (`ModelInfo::blob_hash`, every model the
            // Store's catalog defines, in every state), else the shared models' manifest.
            let known = |hash: &str| {
                report
                    .models
                    .iter()
                    .find(|m| m.blob_hash == hash)
                    .map(|m| m.repo.clone())
                    .or_else(|| models.repo_of_blob(hash))
            };
            facts.name_models(&known, &missing, &|repo| models.holds(repo));
        }
        if frozen && self.registry.get(&key)?.state == DbState::Loaded {
            let damage = format!(
                "verify found {} problem(s):\n{}",
                facts.problems.len(),
                facts.problems_text()
            );
            self.registry
                .set_state(&key, DbState::maintenance(damage))?;
            tracing::error!(
                target: "graphersal_server",
                "database '{key}': the verify found damage; it is read-only from now on \
                 (maintenance)"
            );
        }
        self.follow_models(&key, &facts);
        let state = self.registry.get(&key)?.state;
        let outcome = if matches!(state, DbState::Maintenance { .. }) {
            VERDICT_DAMAGED
        } else {
            facts.verdict()
        };
        self.keep_last_verify(&key, &LastVerify::of(&facts, now_ms()));
        self.audit.record(AuditEvent::DatabaseChecked {
            name: key.clone(),
            outcome: outcome.to_string(),
            detail: facts.summary(),
        });
        Ok(Verified {
            name: key,
            facts,
            state,
        })
    }

    /// The database state follows a verify's models (B-VERIFY): a plain, not loaded database
    /// whose only problems are missing embedding model blobs becomes `needs-model` (its
    /// `needs_model` marker is set, so `models add` resolves it, as for an import); a
    /// `needs-model` database that verifies without a problem is `unloaded` again (marker
    /// cleared). A loaded database, a layer or a base is left as it is. A failure is a warning.
    fn follow_models(&self, key: &str, facts: &VerifyFacts) {
        let Ok(entry) = self.registry.get(key) else {
            return;
        };
        let Some(config) = &entry.config else {
            return;
        };
        if config.kind != DatabaseKind::Plain || config.role == DatabaseRole::Base {
            return;
        }
        let change = match (facts.verdict(), &entry.state) {
            (VERDICT_NEEDS_MODEL, DbState::Unloaded | DbState::NeedsModel { .. }) => {
                let Some(repo) = facts.models_missing.first().cloned() else {
                    return;
                };
                if config.needs_model.as_deref() == Some(repo.as_str())
                    && entry.state == DbState::needs_model(repo.clone())
                {
                    return;
                }
                Some(repo)
            }
            (VERDICT_OK, DbState::NeedsModel { .. }) => None,
            _ => return,
        };
        let apply = || match &change {
            Some(repo) => {
                self.registry.set_needs_model(key, repo)?;
                self.registry
                    .set_state(key, DbState::needs_model(repo.clone()))
            }
            None => {
                self.registry.clear_needs_model(key)?;
                self.registry.set_state(key, DbState::Unloaded)
            }
        };
        let applied = match &self.loader {
            Some(loader) => loader.while_idle(key, apply),
            None => apply(),
        };
        match (applied, &change) {
            (Ok(()), Some(repo)) => tracing::warn!(
                target: "graphersal_server",
                "database '{key}': the verify found the blob of the embedding model '{repo}' \
                 missing: needs-model (add the model: graphersal-server models add ...)"
            ),
            (Ok(()), None) => tracing::info!(
                target: "graphersal_server",
                "database '{key}': the verify found its models complete: unloaded"
            ),
            (Err(err), _) => tracing::warn!(
                target: "graphersal_server",
                "database '{key}': cannot follow the verify's models: {err}"
            ),
        }
    }

    /// Keeps `last` as the database `key`'s last verify (a failure is a warning).
    fn keep_last_verify(&self, key: &str, last: &LastVerify) {
        let Ok(entry) = self.registry.get(key) else {
            return;
        };
        if let Err(err) = last.write(&entry.dir) {
            tracing::warn!(
                target: "graphersal_server",
                "database '{key}': cannot keep the last verify: {err}"
            );
        }
    }

    /// Verifies every database ([`Admin::verify`] each, in name order): each one's result,
    /// a failure with the database's name.
    pub fn verify_all(&self) -> Vec<(String, Result<Verified, ServerError>)> {
        self.registry
            .list()
            .into_iter()
            .map(|entry| {
                let result = self.verify(&entry.name);
                (entry.name, result)
            })
            .collect()
    }

    /// Repairs the database `name` into the new database `new_name` (default
    /// `<name>-repaired`; module docs).
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::DatabaseFailed`] without a
    /// configuration; [`ServerError::Refused`] for a layer or base database; the name errors of
    /// a new database; [`ServerError::Store`] when the repair fails.
    pub fn repair(&self, name: &str, new_name: Option<&str>) -> Result<Repaired, ServerError> {
        let entry = self.registry.get(name)?;
        let key = entry.name.clone();
        let Some(config) = entry.config.clone() else {
            return Err(ServerError::DatabaseFailed {
                name: key,
                reason: entry.state.to_string(),
            });
        };
        if config.kind == DatabaseKind::Layer {
            return Err(ServerError::Refused {
                name: key,
                message: "a layer database cannot be repaired (the engine repairs plain Stores \
                          only): restore a backup of it, or rebuild the layer"
                    .to_string(),
            });
        }
        if config.role == DatabaseRole::Base {
            return Err(ServerError::Refused {
                name: key,
                message: "a base database cannot be repaired (a repaired copy has a new \
                          identity, which its layers do not match): restore a backup of it"
                    .to_string(),
            });
        }
        let target = match new_name {
            Some(given) => fold(given),
            None => self.free_repair_name(&key),
        };
        let new_config = DatabaseConfig::plain()
            .with_read_only(config.read_only)
            .with_description(config.description.clone());
        let build = self.registry.prepare_tmp(&target, new_config)?;
        let store_dir = build.store_dir();
        let open = self.loader.as_ref().and_then(|l| l.open_store_of(&key));
        let failed = |err: graphersal::persist::PersistError| {
            store_error(&key, &format!("cannot repair it: {err}"))
        };
        let report = match open {
            // Loaded: its open Store repairs (the context held makes an unload wait).
            Some((_context, OpenStoreRef::Plain(store))) => {
                store.repair_to(store_dir.as_path()).map_err(failed)?
            }
            Some((_context, OpenStoreRef::Layer(_))) => {
                return Err(ServerError::Refused {
                    name: key,
                    message: "a layer database cannot be repaired".to_string(),
                });
            }
            None => Store::repair_dir(entry.store_dir().as_path(), store_dir.as_path())
                .map_err(failed)?,
        };
        self.adopt_build(&target, &store_dir);
        let (new_entry, _leftover) = self.commit_new(build)?;
        let lossless = report.is_lossless();
        self.audit.record(AuditEvent::DatabaseRepaired {
            source: key.clone(),
            name: new_entry.name.clone(),
            lossless,
        });
        tracing::info!(
            target: "graphersal_server",
            "database '{key}' repaired into '{}' at commit {} ({})",
            new_entry.name,
            report.commit_seq,
            if lossless { "lossless" } else { "data lost: see the repair report" }
        );
        Ok(Repaired {
            source: key,
            entry: new_entry,
            report,
        })
    }

    /// `<name>-repaired`, else `<name>-repaired-2`, ... (the first name no database or alias
    /// has).
    fn free_repair_name(&self, key: &str) -> String {
        let taken = |n: &str| self.registry.resolve(n).is_ok();
        let first = format!("{key}-repaired");
        if !taken(&first) {
            return first;
        }
        (2..1000)
            .map(|n| format!("{key}-repaired-{n}"))
            .find(|candidate| !taken(candidate))
            .unwrap_or(first)
    }

    /// Lets the database `with` take the place of the database `name` (module docs).
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::InvalidInput`] for the same name twice;
    /// [`ServerError::Refused`] for a layer or base database, while an alias names `with`, or
    /// while one of them cannot be unloaded; [`ServerError::Io`].
    pub fn swap(&self, name: &str, with: &str) -> Result<Swapped, ServerError> {
        let old = self.registry.get(name)?;
        let new = self.registry.get(with)?;
        let (key, other) = (old.name.clone(), new.name.clone());
        if key == other {
            return Err(ServerError::InvalidInput {
                name: key,
                message: "a database cannot take its own place".to_string(),
            });
        }
        let was_loaded = old.state.is_open();
        if let Some(loader) = &self.loader {
            if new.state.is_open() {
                loader.unload(&other)?;
            }
            if was_loaded {
                loader.unload(&key)?;
            }
        }
        let swap = || {
            self.registry
                .swap_in(&key, &other, |gone| self.drop_grants_on(gone))
        };
        let (entry, trash, grants) = match &self.loader {
            Some(loader) => loader.while_all_idle(&[&key, &other], swap)?,
            None => swap()?,
        };
        self.audit.record(AuditEvent::DatabaseSwapped {
            name: key.clone(),
            with: other.clone(),
            trash: trash.clone(),
        });
        let reloaded = match (&self.loader, was_loaded) {
            (Some(loader), true) => match loader.load(&key) {
                Ok(_) => true,
                Err(err) => {
                    tracing::warn!(
                        target: "graphersal_server",
                        "database '{key}': cannot load it again after the swap: {err}"
                    );
                    false
                }
            },
            _ => false,
        };
        Ok(Swapped {
            entry,
            with: other,
            trash,
            reloaded,
            grants_removed: grants.unwrap_or(0),
        })
    }
}

/// Now in Unix milliseconds.
fn now_ms() -> u64 {
    crate::control::unix_ms(std::time::SystemTime::now())
}

/// Whether found damage froze the open Store (the damage policy `maintenance`).
fn frozen(
    found: Option<Vec<graphersal::persist::FoundDamage>>,
    policy: Option<DamagePolicy>,
) -> bool {
    found.is_some_and(|found| !found.is_empty()) && policy == Some(DamagePolicy::Maintenance)
}

/// A repair report as JSON (`book/src/reference/admin_api.md`, "Verify, repair and swap").
pub(crate) fn repair_json(report: &RepairReport) -> Value {
    let element = |e: &graphersal::changes::ElementRef| {
        let kind = match e.kind {
            graphersal::storage::ElementKind::Vertex => "vertex",
            graphersal::storage::ElementKind::Edge => "edge",
        };
        format!("{kind} {}", e.id)
    };
    let diverged: Vec<Value> = report
        .diverged
        .iter()
        .take(DIVERGED_SHOWN)
        .map(|d| json!({ "element": element(&d.element), "commit_seq": d.commit_seq, "reason": d.reason }))
        .collect();
    json!({
        "commit_seq": report.commit_seq,
        "lossless": report.is_lossless(),
        "damage": report.damage.to_string().trim_end(),
        "damage_items": report.damage.damage.len(),
        "repaired": report.repaired,
        "lost_commits": report
            .lost_commits
            .iter()
            .map(|(first, last)| if *last == u64::MAX {
                json!({ "first": first, "last": null })
            } else {
                json!({ "first": first, "last": last })
            })
            .collect::<Vec<_>>(),
        "lost_ranges": report.lost_ranges.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "lost_elements": report.lost_elements.iter().map(element).collect::<Vec<_>>(),
        "diverged": diverged,
        "diverged_count": report.diverged.len(),
        "marks_not_carried": report.marks_not_carried.len(),
        "models_not_carried": report.models_not_carried,
        "blobs_not_carried": report.blobs_not_carried,
        "not_carried": report.not_carried(),
    })
}
