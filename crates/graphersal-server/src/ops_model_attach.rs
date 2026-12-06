//! Give a database an embedding model the server holds in `models/` (`models attach NAME REPO
//! [--default]`, `POST /api/v1/admin/databases/<name>/models`, the Databases tab's "Add model…",
//! and `db create ... --model REPO --default-model REPO` / the create body's `models` and
//! `default_model`). Part of [`Admin`] (module docs of [`crate::ops`]).
//!
//! The model enters the database's own Store as the engine's model import (ONE commit of its
//! Store defining it, format spec 4.5), from the files of its blob in `models/` (unpacked into
//! `tmp/`, the path [`crate::models::ModelsDir::resolve`] takes for a repository a Store does
//! not define), and its blob is shared with `models/` by hard link afterwards (no second copy
//! stays; copied with a warning where the file system has no hard links):
//!
//! - a LOADED database through its open Store (`Store::import_model`: the commit's hook
//!   rebuilds the graph's model registry, so its next queries can use the model; the engine
//!   loads it once as a check). The shared blob is linked into the Store's `blobs/` before the
//!   import (the engine keeps a blob of the same content it finds there), so no file of the
//!   served Store is renamed over ([`crate::models::ModelsDir`]'s `attach_to_open`);
//! - an UNLOADED one (also offline, the console holding the server lock; also a `needs-model`
//!   one: when the attached repository is the one it waits for, its marker is cleared) on its
//!   closed Store (`Store::import_model_dir` through `ModelsDir::resolve`, then the adoption),
//!   under the loader's idle check so no load runs meanwhile.
//!
//! A model the Store holds already (the repository defined, its blob present) is not imported
//! again (`attached: false`). With `make_default` the model then becomes the default model
//! through [`Admin::set_default_model`] (its own commit, audited as
//! [`AuditEvent::DefaultModelSet`] when it changed).
//!
//! The refusals are the default model's (`409`): a layer (its base's models serve it), a base
//! (frozen for good), a read-only database, one being loaded or unloaded. A repository
//! `models/` does not hold is [`ServerError::ModelNotFound`] (`404`, as every other model
//! route). Audited as [`AuditEvent::ModelAttached`]; the models index (`models/models.toml`)
//! is rebuilt afterwards.
//!
//! At create ([`Admin::create`], [`crate::ops::CreateSpec::with_models`]) the same import runs on
//! the new Store in `tmp/` BEFORE the commit, so the database appears with its models (and
//! its default); a failure drops the build: no database is left.

use std::path::Path;

use graphersal::persist::{ClosedCommitOptions, ModelState, Store};

use super::model_default::{PRINCIPAL, default_refusal, layer_refusal};
use super::{Admin, store_error};
use crate::audit::AuditEvent;
use crate::error::ServerError;
use crate::loader::OpenStoreRef;
use crate::registry::{DatabaseEntry, DbState};

/// What [`Admin::attach_model`] did.
///
/// `#[non_exhaustive]`: further details may be added.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModelAttached {
    /// The database (after the change).
    pub entry: DatabaseEntry,
    /// The model's repository.
    pub repo: String,
    /// Whether the model was imported now (`false`: its Store held it already).
    pub attached: bool,
    /// Whether the default model changed (asked for with `make_default`, and it was not the
    /// default already).
    pub default_changed: bool,
    /// The default model's repository now (`None`: no default).
    pub default_model: Option<String>,
    /// Whether the database is loaded: its open Store was changed and its next queries can
    /// use the model.
    pub loaded: bool,
    /// The repositories of the models its Store holds now.
    pub models: Vec<String>,
    /// Things to know (a blob that could not be shared by hard link).
    pub warnings: Vec<String>,
}

impl Admin {
    /// Gives the plain database `name` the embedding model of the repository `repo` that
    /// `models/` holds, and with `make_default` makes it its default model (module docs).
    ///
    /// `Err`: [`ServerError::NotFound`]; [`ServerError::ModelNotFound`] for a repository
    /// `models/` does not hold; [`ServerError::InvalidInput`] for an empty repository;
    /// [`ServerError::Refused`] for a layer, a base, a read-only database or one being loaded
    /// or unloaded; [`ServerError::Store`] when the Store cannot be read or the import fails.
    pub fn attach_model(
        &self,
        name: &str,
        repo: &str,
        make_default: bool,
    ) -> Result<ModelAttached, ServerError> {
        let entry = self.registry.get(name)?;
        let key = entry.name.clone();
        let repo = repo.trim();
        if repo.is_empty() {
            return Err(ServerError::InvalidInput {
                name: key,
                message: "name the model's repository (owner/name)".to_string(),
            });
        }
        default_refusal(&entry, "add the model")?;
        let models_dir = self.models();
        if !models_dir.holds(repo) {
            return Err(ServerError::ModelNotFound {
                repo: repo.to_string(),
            });
        }
        let open = self.loader.as_ref().and_then(|l| l.open_store_of(&key));
        let (attached, loaded, mut warnings) = match open {
            Some((_context, OpenStoreRef::Plain(store))) => {
                // The context is held: an unload waits for this request.
                let held = store
                    .models()
                    .map_err(|err| store_error(&key, &format!("cannot read its models: {err}")))?;
                if held
                    .iter()
                    .any(|m| m.repo == repo && !matches!(m.state, ModelState::Missing))
                {
                    (false, true, Vec::new())
                } else {
                    let warnings = models_dir
                        .attach_to_open(&store, entry.store_dir().as_path(), repo)
                        .map_err(|message| store_error(&key, &message))?;
                    (true, true, warnings)
                }
            }
            Some((_context, OpenStoreRef::Layer(_))) => return Err(layer_refusal(&key)),
            None => {
                let change = || self.attach_closed(&key, repo);
                let (attached, warnings) = match &self.loader {
                    Some(loader) => loader.while_idle(&key, change)?,
                    None => change()?,
                };
                (attached, false, warnings)
            }
        };
        if attached {
            tracing::info!(
                target: "graphersal_server",
                "database '{key}': embedding model '{repo}' added from models/"
            );
            self.audit.record(AuditEvent::ModelAttached {
                name: key.clone(),
                repo: repo.to_string(),
            });
            if let Err(err) = self.models_index() {
                warnings.push(format!("the models index was not rebuilt: {err}"));
            }
        }
        let (default_changed, default_model, models) = if make_default {
            let done = self.set_default_model(&key, Some(repo))?;
            (done.changed, done.model, done.models)
        } else {
            let (models, default) = self.models_held(&key)?;
            (false, default, models)
        };
        Ok(ModelAttached {
            entry: self.registry.get(&key)?,
            repo: repo.to_string(),
            attached,
            default_changed,
            default_model,
            loaded,
            models,
            warnings,
        })
    }

    /// The attach on the closed Store of the database `key` nothing serves: `(attached,
    /// warnings)`. A `needs-model` database waiting for `repo` is unloaded afterwards (its
    /// marker cleared).
    fn attach_closed(&self, key: &str, repo: &str) -> Result<(bool, Vec<String>), ServerError> {
        let entry = self.registry.get(key)?;
        // Checked again: the database may have changed before the loader's lock was taken.
        default_refusal(&entry, "add the model")?;
        let dir = entry.store_dir();
        let listed = Store::models_dir(dir.as_path())
            .map_err(|err| store_error(key, &format!("cannot read its models: {err}")))?;
        if listed
            .iter()
            .any(|m| m.repo == repo && !matches!(m.state, ModelState::Missing))
        {
            return Ok((false, Vec::new()));
        }
        let warnings = attach_to_closed(self, key, dir.as_path(), &[repo.to_string()])?;
        let waits = entry.config.as_ref().and_then(|c| c.needs_model.as_deref()) == Some(repo);
        if waits {
            self.registry.clear_needs_model(key)?;
            self.registry.set_state(key, DbState::Unloaded)?;
        }
        Ok((true, warnings))
    }

    /// The repositories of the models the database `key`'s Store holds and its default model:
    /// a loaded database's open Store, else its files.
    fn models_held(&self, key: &str) -> Result<(Vec<String>, Option<String>), ServerError> {
        if let Some((_context, OpenStoreRef::Plain(store))) =
            self.loader.as_ref().and_then(|l| l.open_store_of(key))
        {
            let held = store
                .models()
                .map_err(|err| store_error(key, &format!("cannot read its models: {err}")))?;
            let default = held.iter().find(|m| m.default).map(|m| m.repo.clone());
            return Ok((held.into_iter().map(|m| m.repo).collect(), default));
        }
        let entry = self.registry.get(key)?;
        let info = Store::inspect(entry.store_dir().as_path())
            .map_err(|err| store_error(key, &format!("cannot read its Store: {err}")))?;
        Ok((
            info.models.into_iter().map(|m| m.repo).collect(),
            info.default_model,
        ))
    }

    /// The models of a NEW plain database's Store in `tmp/` (`store_dir`, closed, nothing
    /// serves it): `repos` imported from `models/`, then `default` made the default model.
    /// Answers the adoption warnings. `Err` drops the build (the caller's).
    pub(super) fn attach_at_create(
        &self,
        name: &str,
        store_dir: &Path,
        repos: &[String],
        default: Option<&str>,
    ) -> Result<Vec<String>, ServerError> {
        let warnings = attach_to_closed(self, name, store_dir, repos)?;
        if let Some(default) = default {
            Store::set_default_model_dir(
                store_dir,
                Some(default),
                ClosedCommitOptions::new().with_principal(PRINCIPAL),
            )
            .map_err(|err| store_error(name, &format!("cannot set the default model: {err}")))?;
        }
        Ok(warnings)
    }
}

/// The models `repos` from `models/` into the closed Store in `store_dir` of the database
/// `name` ([`crate::models::ModelsDir::resolve`]: import from the blob's files, then the
/// adoption): the adoption warnings, or `Err` naming each repository that is still missing
/// with the notes of the resolution.
fn attach_to_closed(
    admin: &Admin,
    name: &str,
    store_dir: &Path,
    repos: &[String],
) -> Result<Vec<String>, ServerError> {
    let resolution = admin.models().resolve(store_dir, repos);
    if !resolution.missing.is_empty() {
        let mut message = format!(
            "cannot add the embedding model(s) {} from the shared models",
            resolution.missing.join(", ")
        );
        if !resolution.notes.is_empty() {
            message.push_str(": ");
            message.push_str(&resolution.notes.join("; "));
        }
        return Err(store_error(name, &message));
    }
    for note in &resolution.notes {
        tracing::warn!(target: "graphersal_server", "database '{name}': {note}");
    }
    Ok(resolution.adoption.warnings)
}
