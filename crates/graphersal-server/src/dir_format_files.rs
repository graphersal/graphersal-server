//! The in-memory set of a server directory's own files that the directory format migrations
//! work on ([`FileSet`]; the contract is in the module docs of [`crate::dir_format`]).
//!
//! A path is `/`-separated and relative to the server directory (the key of the set; a disk
//! path is built from it one component at a time). A path pattern names files by components:
//! `*` is any one name, `*<suffix>` any name ending in `<suffix>` (a name starting with `.` is
//! never matched by a wildcard), anything else is the name itself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::ServerError;
use crate::layout::{ServerDir, is_temp_name};

/// The files of a server directory the format covers, as path patterns: the server's own
/// configuration files. Never anything below `databases/*/store/` (the engine's files, which
/// the engine versions and upgrades itself) and no JSON state (it carries its own `version`
/// and is ignored when unknown).
pub(crate) const SERVER_FILES: &[&str] = &[
    crate::layout::CONFIG_FILE,
    crate::layout::ACCESS_FILE,
    crate::layout::ALIASES_FILE,
    crate::layout::MCP_SETTINGS_FILE,
    "databases/*/database.toml",
    "backups/*/*.toml",
];

/// The `/`-separated relative path `rel` below `base`, joined one component at a time.
pub(crate) fn below(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|part| !part.is_empty())
        .fold(base.to_path_buf(), |path, part| path.join(part))
}

/// Whether `rel` is a plain relative path (no `..`, no root, no empty name, no `\` or `:`).
pub(crate) fn plain_relative(rel: &str) -> bool {
    !rel.is_empty()
        && rel.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', ':'])
        })
}

/// Whether the plain path (or pattern) `rel` is one a migration may name: not below
/// `upgrades/` (the copies of the upgrades) and not below a database's `store/` (the
/// engine's).
pub(crate) fn in_domain(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        [first, ..] if *first == crate::dir_format::UPGRADES_DIR => false,
        ["databases", _, store, ..] if *store == crate::database::STORE_DIR => false,
        _ => true,
    }
}

/// Whether the name `name` matches the pattern component `pattern` (module docs).
fn component_matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_prefix('*') {
        Some(suffix) => {
            !name.starts_with('.') && name.len() > suffix.len() && name.ends_with(suffix)
        }
        None => pattern == name,
    }
}

/// Whether the path `path` matches the pattern `pattern` (module docs).
pub(crate) fn matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    pattern.len() == path.len()
        && pattern
            .iter()
            .zip(&path)
            .all(|(pattern, name)| component_matches(pattern, name))
}

/// Whether the pattern `pattern` names one path only (no wildcard).
pub(crate) fn is_exact(pattern: &str) -> bool {
    !pattern.contains('*')
}

/// The paths a running migration may touch ([`FileSet`] refuses every other one).
#[derive(Debug, Clone, Copy)]
struct Scope {
    /// The format the migration upgrades from.
    from: u32,
    /// Its declared path patterns.
    paths: &'static [&'static str],
}

/// The in-memory files of a server directory a directory format migration reads and writes
/// (module docs of [`crate::dir_format`]): path -> bytes, with the paths changed (written or
/// created) and removed since the set was made.
///
/// A migration reaches only the paths its declared patterns name (the set refuses others,
/// a defect of the upgrade table); it reads and writes untyped values ([`FileSet::table`],
/// [`FileSet::json`], [`FileSet::text`]), never the current typed structs.
#[derive(Debug, Clone, Default)]
pub(crate) struct FileSet {
    /// The files (path -> bytes).
    files: BTreeMap<String, Vec<u8>>,
    /// The paths written since the set was made.
    changed: BTreeSet<String>,
    /// The paths removed since the set was made (and not written again).
    removed: BTreeSet<String>,
    /// The running migration's paths (`None`: no migration runs, every path is reachable).
    scope: Option<Scope>,
}

/// The refusal of a path that is no path of a server's own file.
fn not_a_server_path(path: &str) -> ServerError {
    ServerError::Config {
        path: PathBuf::from(path),
        message: format!(
            "{path:?} is not a plain path of a server directory's own files (never below \
             upgrades/ or a database's store/)"
        ),
    }
}

impl FileSet {
    /// An empty set.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds the original file `path` (not counted as a change).
    ///
    /// `Err`: [`ServerError::Config`] when `path` is no plain path of the server's own files.
    pub(crate) fn insert_original(
        &mut self,
        path: &str,
        bytes: Vec<u8>,
    ) -> Result<(), ServerError> {
        if !plain_relative(path) || !in_domain(path) {
            return Err(not_a_server_path(path));
        }
        self.files.insert(path.to_string(), bytes);
        Ok(())
    }

    /// The server's own files of the directory `dir` ([`SERVER_FILES`] that exist), with their
    /// permissions (to write a changed file back with its mode).
    ///
    /// `Err`: [`ServerError::Io`] when a file or directory cannot be read.
    pub(crate) fn load(
        dir: &ServerDir,
    ) -> Result<(FileSet, BTreeMap<String, fs::Permissions>), ServerError> {
        let mut set = FileSet::new();
        let mut modes = BTreeMap::new();
        for pattern in SERVER_FILES {
            for rel in expand(dir.root(), pattern)? {
                let path = below(dir.root(), &rel);
                let bytes = crate::layout::read_replaced_bytes(&path)
                    .map_err(|err| ServerError::io("read", &path, err))?;
                let mode = fs::metadata(&path)
                    .map_err(|err| ServerError::io("read", &path, err))?
                    .permissions();
                set.insert_original(&rel, bytes)?;
                modes.insert(rel, mode);
            }
        }
        Ok((set, modes))
    }

    /// Runs `run` with the set limited to the paths `paths` (the migration from `from`).
    pub(crate) fn scoped<T>(
        &mut self,
        from: u32,
        paths: &'static [&'static str],
        run: impl FnOnce(&mut FileSet) -> Result<T, ServerError>,
    ) -> Result<T, ServerError> {
        let before = self.scope.replace(Scope { from, paths });
        let result = run(self);
        self.scope = before;
        result
    }

    /// `Err` when a migration runs and its declared paths do not name `path`.
    fn reach(&self, path: &str) -> Result<(), ServerError> {
        if !plain_relative(path) || !in_domain(path) {
            return Err(not_a_server_path(path));
        }
        match self.scope {
            Some(scope) if !scope.paths.iter().any(|p| matches(p, path)) => {
                Err(ServerError::Config {
                    path: PathBuf::from(path),
                    message: format!(
                        "the upgrade from format {} reaches {path:?}, which its declared paths \
                         {:?} do not name (a defect of its upgrade table)",
                        scope.from, scope.paths
                    ),
                })
            }
            _ => Ok(()),
        }
    }

    /// The bytes of `path`, `None` when the set has no such file.
    ///
    /// `Err`: [`ServerError::Config`] for a path the running migration may not reach.
    pub(crate) fn get(&self, path: &str) -> Result<Option<&[u8]>, ServerError> {
        self.reach(path)?;
        Ok(self.files.get(path).map(Vec::as_slice))
    }

    /// The text of `path` (UTF-8), `None` when the set has no such file.
    ///
    /// `Err`: as [`FileSet::get`]; [`ServerError::Config`] when it is not UTF-8.
    pub(crate) fn text(&self, path: &str) -> Result<Option<&str>, ServerError> {
        match self.get(path)? {
            None => Ok(None),
            Some(bytes) => std::str::from_utf8(bytes)
                .map(Some)
                .map_err(|_| ServerError::Config {
                    path: PathBuf::from(path),
                    message: "not UTF-8 text".to_string(),
                }),
        }
    }

    /// The TOML table of `path`, `None` when the set has no such file.
    ///
    /// `Err`: as [`FileSet::text`]; [`ServerError::Config`] when it is not TOML.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn table(&self, path: &str) -> Result<Option<toml::Table>, ServerError> {
        match self.text(path)? {
            None => Ok(None),
            Some(text) => toml::from_str(text)
                .map(Some)
                .map_err(|err: toml::de::Error| ServerError::Config {
                    path: PathBuf::from(path),
                    message: err.message().to_string(),
                }),
        }
    }

    /// The JSON value of `path`, `None` when the set has no such file.
    ///
    /// `Err`: as [`FileSet::get`]; [`ServerError::Config`] when it is not JSON.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn json(&self, path: &str) -> Result<Option<serde_json::Value>, ServerError> {
        match self.get(path)? {
            None => Ok(None),
            Some(bytes) => {
                serde_json::from_slice(bytes)
                    .map(Some)
                    .map_err(|err| ServerError::Config {
                        path: PathBuf::from(path),
                        message: err.to_string(),
                    })
            }
        }
    }

    /// Writes (or creates) `path` with `bytes`.
    ///
    /// `Err`: [`ServerError::Config`] for a path the running migration may not reach.
    pub(crate) fn set(&mut self, path: &str, bytes: impl Into<Vec<u8>>) -> Result<(), ServerError> {
        self.reach(path)?;
        self.files.insert(path.to_string(), bytes.into());
        self.removed.remove(path);
        self.changed.insert(path.to_string());
        Ok(())
    }

    /// Writes (or creates) `path` with the TOML text of `table`.
    ///
    /// `Err`: as [`FileSet::set`]; [`ServerError::Config`] when the table has no TOML text.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_table(&mut self, path: &str, table: &toml::Table) -> Result<(), ServerError> {
        let text = toml::to_string(table).map_err(|err| ServerError::Config {
            path: PathBuf::from(path),
            message: err.to_string(),
        })?;
        self.set(path, text)
    }

    /// Removes `path`; answers whether the set had it.
    ///
    /// `Err`: [`ServerError::Config`] for a path the running migration may not reach.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn remove(&mut self, path: &str) -> Result<bool, ServerError> {
        self.reach(path)?;
        let had = self.files.remove(path).is_some();
        self.changed.remove(path);
        self.removed.insert(path.to_string());
        Ok(had)
    }

    /// The paths of the set matching `pattern`, sorted. While a migration runs, `pattern` must
    /// be one of its declared patterns.
    ///
    /// `Err`: [`ServerError::Config`] for a pattern the running migration did not declare.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn paths(&self, pattern: &str) -> Result<Vec<String>, ServerError> {
        if let Some(scope) = self.scope
            && !scope.paths.contains(&pattern)
        {
            return Err(ServerError::Config {
                path: PathBuf::from(pattern),
                message: format!(
                    "the upgrade from format {} lists {pattern:?}, which is not one of its \
                     declared paths {:?} (a defect of its upgrade table)",
                    scope.from, scope.paths
                ),
            });
        }
        Ok(self
            .files
            .keys()
            .filter(|path| matches(pattern, path))
            .cloned()
            .collect())
    }

    /// Whether the set has `path` (no scope check: for the writers of the set).
    pub(crate) fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// The bytes of `path` (no scope check: for the writers of the set).
    pub(crate) fn bytes(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// Every file of the set, sorted by path.
    pub(crate) fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// The paths written since the set was made, sorted.
    pub(crate) fn changed(&self) -> impl Iterator<Item = &str> {
        self.changed.iter().map(String::as_str)
    }

    /// The paths removed since the set was made (and not written again), sorted.
    pub(crate) fn removed(&self) -> impl Iterator<Item = &str> {
        self.removed.iter().map(String::as_str)
    }
}

/// The existing files below `root` matching the pattern `pattern` (temporary names and
/// non-files left out), as relative paths.
fn expand(root: &Path, pattern: &str) -> Result<Vec<String>, ServerError> {
    let mut found: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let parts: Vec<&str> = pattern.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let mut next = Vec::new();
        for (path, rel) in found {
            let join = |name: &str| {
                if rel.is_empty() {
                    name.to_string()
                } else {
                    format!("{rel}/{name}")
                }
            };
            if is_exact(part) {
                let candidate = path.join(part);
                if is_kind(&candidate, last)? {
                    next.push((candidate, join(part)));
                }
                continue;
            }
            let entries = match fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(ServerError::io("read directory", &path, err)),
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !component_matches(part, &name) || is_temp_name(&name) || !plain_relative(&name)
                {
                    continue;
                }
                let candidate = entry.path();
                if is_kind(&candidate, last)? {
                    next.push((candidate, join(&name)));
                }
            }
        }
        found = next;
    }
    let mut out: Vec<String> = found.into_iter().map(|(_, rel)| rel).collect();
    out.sort();
    Ok(out)
}

/// Whether `path` is a regular file (`file`) or a directory (not `file`); missing = no.
fn is_kind(path: &Path, file: bool) -> Result<bool, ServerError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(if file { meta.is_file() } else { meta.is_dir() }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(ServerError::io("read", path, err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_by_component() {
        assert!(matches("server.toml", "server.toml"));
        assert!(matches(
            "databases/*/database.toml",
            "databases/a/database.toml"
        ));
        assert!(!matches(
            "databases/*/database.toml",
            "databases/a/b/database.toml"
        ));
        assert!(matches(
            "backups/*/*.toml",
            "backups/a/2026-01-01T00-00-00Z.toml"
        ));
        assert!(!matches("backups/*/*.toml", "backups/a/x.zip"));
        assert!(!matches("backups/*/*.toml", "backups/a/.toml"));
        assert!(!matches(
            "databases/*/database.toml",
            "databases/.x/database.toml"
        ));
        assert!(in_domain("databases/a/database.toml"));
        assert!(!in_domain("databases/a/store/GRAPH"));
        assert!(!in_domain("upgrades/1-2-x/server.toml"));
    }

    const ONLY_ALIASES: &[&str] = &["aliases.toml"];
    const ONLY_DATABASES: &[&str] = &["databases/*/database.toml"];

    #[test]
    fn a_set_tracks_changes_and_refuses_paths_out_of_scope() {
        let mut set = FileSet::new();
        set.insert_original("server.toml", b"listen = \"x\"\n".to_vec())
            .unwrap();
        set.insert_original("databases/a/database.toml", b"kind = \"plain\"\n".to_vec())
            .unwrap();
        assert!(
            set.insert_original("databases/a/store/GRAPH", Vec::new())
                .is_err()
        );
        assert!(set.insert_original("../x", Vec::new()).is_err());
        assert_eq!(set.changed().count(), 0);
        // Out of scope: reading, writing and listing are refused.
        let err = set
            .scoped(1, ONLY_ALIASES, |set| set.get("server.toml").map(|_| ()))
            .unwrap_err();
        assert!(err.to_string().contains("declared paths"), "{err}");
        assert!(
            set.scoped(1, ONLY_ALIASES, |set| set
                .paths("databases/*/database.toml"))
                .is_err()
        );
        // In scope.
        set.scoped(1, ONLY_DATABASES, |set| {
            for path in set.paths("databases/*/database.toml")? {
                let mut table = set.table(&path)?.unwrap_or_default();
                table.insert("description".into(), toml::Value::String("d".into()));
                set.set_table(&path, &table)?;
            }
            set.set("databases/b/database.toml", "kind = \"plain\"\n")?;
            set.remove("databases/b/database.toml")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            set.changed().collect::<Vec<_>>(),
            ["databases/a/database.toml"]
        );
        assert_eq!(
            set.removed().collect::<Vec<_>>(),
            ["databases/b/database.toml"]
        );
        // Out of a migration every path is reachable again.
        assert!(set.text("server.toml").unwrap().is_some());
        assert!(set.json("server.toml").is_err());
    }
}
