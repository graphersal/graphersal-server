//! Opening a database's Store with its journal durability (S3, [`crate::durability`]).
//!
//! graphersal-serve's [`graphersal_serve::open_store`] / [`graphersal_serve::open_layer_store`]
//! open a Store with the engine's default options (every commit synced) and take no
//! `StoreOptions`. With the default durability the loader keeps calling them, unchanged. With
//! another durability ([`opens_itself`]) the loader opens the Store through this module, which
//! passes `StoreOptions::with_durability` and says what the open found as log lines in the
//! words of those functions (maintenance, an unclean last close, a repaired `GRAPH` file, the
//! recovery's warnings, embedding models not served). A directory that holds no Store, or a
//! backup (opened read-only: its journal is never written), still goes to graphersal-serve's
//! function, so their refusals and notes stay the engine's.

use std::path::Path;
use std::sync::Arc;

use graphersal::persist::{ModelInfo, ModelState, OpenReport, Store, StoreOptions};
use graphersal::storage::{LayerBase, LayeredGraph};

use crate::durability::Durability;

/// A line of what an open found, for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenLine {
    /// A warning (else a note).
    pub(crate) warning: bool,
    /// The text, without the database's name.
    pub(crate) text: String,
}

impl OpenLine {
    fn note(text: impl Into<String>) -> Self {
        Self {
            warning: false,
            text: text.into(),
        }
    }

    fn warning(text: impl Into<String>) -> Self {
        Self {
            warning: true,
            text: text.into(),
        }
    }
}

/// An open plain Store.
pub(crate) struct OpenedPlain {
    pub(crate) store: Arc<Store>,
    pub(crate) models: Vec<ModelInfo>,
    pub(crate) lines: Vec<OpenLine>,
}

/// An open layer Store.
pub(crate) struct OpenedLayer {
    pub(crate) store: Arc<Store<LayeredGraph>>,
    pub(crate) lines: Vec<OpenLine>,
}

/// Whether the loader opens the Store in `dir` through this module (module docs): a
/// durability other than the default, of a directory that holds a Store which is no backup.
pub(crate) fn opens_itself(dir: &Path, durability: Durability) -> bool {
    !durability.is_default()
        && Store::is_store(dir).unwrap_or(false)
        && !matches!(Store::backup_marker_dir(dir), Ok(Some(_)))
}

/// The Store options of a database opened with `durability`.
fn options(durability: Durability) -> StoreOptions {
    StoreOptions::new().with_durability(durability.engine())
}

/// Opens the plain Store in `dir` read-write with `durability` (module docs). `Err` with the
/// engine's diagnostic.
pub(crate) fn open_plain(dir: &Path, durability: Durability) -> Result<OpenedPlain, String> {
    let location = dir.display().to_string();
    let store = Store::open(dir, options(durability))
        .map_err(|err| graphersal::error::format_diagnostic(&err))?;
    let mut lines = vec![OpenLine::note(format!(
        "the store {location} is opened with durability {durability}"
    ))];
    let report = store.open_report();
    if let Some(damage) = store.maintenance() {
        lines.push(OpenLine::warning(format!(
            "the store {location} has DAMAGE and opened READ-ONLY in maintenance mode: queries \
             read the intact data, writes are refused; damage: {}",
            damage.to_string().trim_end()
        )));
    } else {
        lines.extend(unclean_close(&location, report));
    }
    if let Some(what) = &report.graph_file_repaired {
        lines.push(OpenLine::note(format!("the store {location}: {what}")));
    }
    lines.extend(report.warnings.iter().map(OpenLine::warning));
    let models = store
        .models()
        .map_err(|err| graphersal::error::format_diagnostic(&err))?;
    lines.extend(model_lines(&location, &models));
    Ok(OpenedPlain {
        store: Arc::new(store),
        models,
        lines,
    })
}

/// Opens the layer Store in `dir` read-write over `base` with `durability` (module docs).
/// `Err` with the engine's diagnostic.
pub(crate) fn open_layer(
    dir: &Path,
    base: &LayerBase,
    durability: Durability,
) -> Result<OpenedLayer, String> {
    let location = dir.display().to_string();
    let store = Store::<LayeredGraph>::open_layer(dir, base, options(durability))
        .map_err(|err| graphersal::error::format_diagnostic(&err))?;
    let mut lines = vec![OpenLine::note(format!(
        "the layer store {location} is opened with durability {durability}"
    ))];
    let report = store.open_report();
    lines.extend(unclean_close(&location, report));
    lines.extend(report.warnings.iter().map(OpenLine::warning));
    Ok(OpenedLayer {
        store: Arc::new(store),
        lines,
    })
}

/// The line of a Store whose last close was not clean (what the open recovered).
fn unclean_close(location: &str, report: &OpenReport) -> Option<OpenLine> {
    if report.clean_close {
        return None;
    }
    let mut text = format!(
        "the store {location} was not closed cleanly last time; recovered to: commit {}; commits \
         replayed: {}",
        report.commit_seq, report.commits_replayed
    );
    if let Some(torn) = &report.torn_tail {
        text.push_str(&format!(
            "; interrupted last write: {} bytes cut",
            torn.bytes
        ));
    }
    Some(OpenLine::note(text))
}

/// The lines of embedding models a Store holds but does not serve.
fn model_lines(location: &str, models: &[ModelInfo]) -> Vec<OpenLine> {
    models
        .iter()
        .filter_map(|model| {
            let why = match &model.state {
                ModelState::Damaged { reason } | ModelState::Unsupported { reason } => {
                    reason.clone()
                }
                ModelState::Missing => "its blob is missing".to_string(),
                _ => return None,
            };
            Some(OpenLine::warning(format!(
                "the embedding model {} of the store {location} is not served; why: {why}",
                model.repo
            )))
        })
        .collect()
}
