//! The server directory format end to end (`graphersal_server::dir_format`): the golden
//! fixture `tests/data/v0.3.2/srv` (written by the RELEASED graphersal-server 0.3.2 through
//! `tests/data/v0.3.2/make.sh`: format 1) opens with this binary unchanged, everything listed
//! and loadable; a directory of a newer format is refused by every command that opens one.
//! The golden server backup `tests/data/v0.3.2/server-backup.zip` (0.3.2's backup of that
//! directory, without databases) restores with this binary and opens. The regression net of
//! every future directory format migration: a new migration gets a test through both paths
//! (the directory's upgrade and the archive's restore) in `src/dir_format_fixture_tests.rs`
//! (the test plans are `cfg(test)`), against copies of these fixtures.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use graphersal_server::{DbState, ServeOptions, serve};

const BIN: &str = env!("CARGO_BIN_EXE_graphersal-server");

/// A fresh private directory under the system's temporary directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "graphersal-server-df-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        private(&path, true);
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Owner-only modes (unix): directories `0700`, files `0600` (a checkout's modes follow the
/// umask; the server refuses a directory others could change).
fn private(path: &Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, is_dir);
}

/// Copies the directory `from` into the new directory `to`, owner-only modes.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    private(to, true);
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
            private(&target, false);
        }
    }
}

/// The golden fixture of 0.3.2.
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("v0.3.2")
        .join("srv")
}

/// A copy of the fixture as a server directory in `temp` (`srv/`), with the empty
/// directories git does not keep (`empty-dirs.txt` beside the fixture: a Store's WAL
/// directory among them).
fn fixture_copy(temp: &TempDir) -> PathBuf {
    let dir = temp.path().join("srv");
    copy_dir(&fixture(), &dir);
    let list = std::fs::read_to_string(fixture().with_file_name("empty-dirs.txt")).unwrap();
    for rel in list.lines().filter(|line| !line.trim().is_empty()) {
        let path = rel
            .split('/')
            .fold(dir.clone(), |path, part| path.join(part));
        std::fs::create_dir_all(&path).unwrap();
        private(&path, true);
    }
    dir
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `graphersal-server <args> --dir <dir> --json`: the JSON answer (the command must succeed).
fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    let mut all: Vec<&str> = args.to_vec();
    let dir = dir.to_str().unwrap();
    all.extend(["--dir", dir, "--json"]);
    let out = run(&all);
    assert!(out.status.success(), "{all:?}: {}", text(&out.stderr));
    // A format 1 directory needs no upgrade: no note on stderr.
    assert!(
        !text(&out.stderr).contains("upgraded"),
        "{}",
        text(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{err}: {:?}", out))
}

/// Whether the rendered text has the row `key: value` (aligned with spaces).
fn has_row(text: &str, key: &str, value: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix(key)
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|rest| rest.trim() == value)
    })
}

/// Every file below `dir` with its bytes (relative paths, sorted).
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.push((rel.replace('\\', "/"), std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn the_0_3_2_fixture_opens_as_format_1_listed_and_loadable_without_an_upgrade() {
    let temp = TempDir::new("fixture");
    let dir = fixture_copy(&temp);
    let config_before = std::fs::read(dir.join("server.toml")).unwrap();
    assert!(
        !text(&config_before).contains("\nformat"),
        "format 1 has no key"
    );

    // The console, offline: every database, the alias, the users and grants, MCP.
    let list = json(&dir, &["db", "list"]);
    let mut names: Vec<&str> = list["databases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row.get("alias_of").is_none())
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["frozen", "over", "plain"], "{list}");
    let row = |name: &str| {
        list["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(row("plain")["kind"], "plain", "{list}");
    assert_eq!(row("frozen")["role"], "base", "{list}");
    assert_eq!(row("over")["kind"], "layer", "{list}");
    assert_eq!(row("over")["base"], "frozen", "{list}");
    assert!(list["problems"].as_array().unwrap().is_empty(), "{list}");
    assert_eq!(list["aliases"]["current"], "plain", "{list}");
    assert_eq!(row("current")["alias_of"], "plain", "{list}");
    let info = json(&dir, &["db", "info", "plain"]);
    let info_text = info.to_string();
    assert!(info_text.contains("interval-100"), "{info}");
    assert!(info_text.contains("1000000"), "{info}");
    let users = json(&dir, &["user", "list"]);
    let users_text = users.to_string();
    assert!(users_text.contains("\"alice\""), "{users}");
    assert!(users_text.contains("\"current\""), "{users}");
    let mcp = json(&dir, &["mcp", "status"]);
    assert_eq!(mcp["enabled"], true, "{mcp}");
    let config = json(&dir, &["config", "get"]);
    assert!(config.to_string().contains("30000"), "{config}");
    let status = run(&["status", "--dir", dir.to_str().unwrap()]);
    assert!(
        has_row(&text(&status.stdout), "format", "1"),
        "{}",
        text(&status.stdout)
    );

    // serve: every database loads (the base pooled under the layer), the alias resolves.
    let running = serve::start(
        &dir,
        ServeOptions::new().with_listen("127.0.0.1:0".parse().unwrap()),
    )
    .expect("serves the 0.3.2 directory");
    assert!(running.directory_upgrade().is_none());
    let loader = running.loader().clone();
    for name in ["plain", "frozen", "over"] {
        loader.load(name).unwrap();
        assert_eq!(
            loader.wait(name, Duration::from_secs(120)).unwrap(),
            DbState::Loaded,
            "{name}"
        );
    }
    assert_eq!(running.registry().resolve("current").unwrap().name, "plain");
    let block = graphersal_server::console::start_block(&running);
    assert!(has_row(&block, "format", "1"), "{block}");
    assert!(!block.contains("Directory upgrade"), "{block}");
    running.stop().unwrap();

    // Nothing of the format changed: server.toml as 0.3.2 wrote it, no upgrade copy.
    assert_eq!(
        std::fs::read(dir.join("server.toml")).unwrap(),
        config_before
    );
    assert!(!dir.join("upgrades").exists());
    // The configuration files are the fixture's (a format upgrade would change them).
    let fixture_files = files(&fixture());
    let now = files(&dir);
    for name in ["server.toml", "aliases.toml", "access.toml", "mcp.toml"] {
        let of =
            |all: &[(String, Vec<u8>)]| all.iter().find(|(n, _)| n == name).map(|(_, b)| b.clone());
        assert_eq!(of(&fixture_files), of(&now), "{name}");
    }
}

/// The golden server backup of 0.3.2 (`tests/data/v0.3.2/server-backup.zip`, written by
/// `make.sh` with the released 0.3.2 from the fixture directory, without databases).
fn golden_archive() -> PathBuf {
    fixture().with_file_name("server-backup.zip")
}

#[test]
fn the_0_3_2_server_backup_restores_with_the_fixtures_configuration_and_opens() {
    let temp = TempDir::new("archive");
    let new = temp.path().join("restored");
    let out = run(&[
        "restore",
        golden_archive().to_str().unwrap(),
        "--dir",
        new.to_str().unwrap(),
        "--json",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["server_version"], "0.3.2", "{report}");
    // The configuration files are the fixture's, byte for byte (format 1: nothing migrated).
    let fixture_files = files(&fixture());
    let restored = files(&new);
    for name in ["server.toml", "aliases.toml", "access.toml", "mcp.toml"] {
        let of =
            |all: &[(String, Vec<u8>)]| all.iter().find(|(n, _)| n == name).map(|(_, b)| b.clone());
        assert!(of(&restored).is_some(), "{name}");
        assert_eq!(of(&fixture_files), of(&restored), "{name}");
    }
    // It opens: the users and grants, the MCP settings, the server settings.
    let users = json(&new, &["user", "list"]).to_string();
    assert!(users.contains("\"alice\""), "{users}");
    assert!(users.contains("\"current\""), "{users}");
    let mcp = json(&new, &["mcp", "status"]);
    assert_eq!(mcp["enabled"], true, "{mcp}");
    let config = json(&new, &["config", "get"]);
    assert!(config.to_string().contains("30000"), "{config}");
    let status = run(&["status", "--dir", new.to_str().unwrap()]);
    assert!(
        has_row(&text(&status.stdout), "format", "1"),
        "{}",
        text(&status.stdout)
    );
}

/// A directory of a newer format than this binary's: `init DIR`, then `format = 99` on top of
/// its `server.toml`.
fn newer_dir(temp: &TempDir) -> PathBuf {
    let dir = temp.path().join("srv");
    let out = run(&["init", dir.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let config = dir.join("server.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("format = 99\n{text}")).unwrap();
    dir
}

#[test]
fn a_newer_directory_is_refused_by_every_command_that_opens_one() {
    let temp = TempDir::new("newer");
    let dir = newer_dir(&temp);
    let d = dir.to_str().unwrap();
    let out_file = temp.path().join("backup.zip");
    let commands: Vec<Vec<&str>> = vec![
        vec!["serve", "--dir", d, "--listen", "127.0.0.1:0"],
        vec![
            "start",
            "--dir",
            d,
            "--listen",
            "127.0.0.1:0",
            "--timeout",
            "5",
        ],
        vec!["status", "--dir", d],
        vec!["db", "list", "--dir", d],
        vec!["user", "list", "--dir", d],
        vec!["mcp", "status", "--dir", d],
        vec!["config", "get", "--dir", d],
        vec!["openapi", "--dir", d],
        vec!["backup", "--dir", d, "--out", out_file.to_str().unwrap()],
        vec!["init", d],
    ];
    for args in commands {
        let out = run(&args);
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("has format 99"), "{args:?}: {stderr}");
        assert!(
            stderr.contains("newer graphersal-server"),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains(env!("CARGO_PKG_VERSION")),
            "{args:?}: {stderr}"
        );
    }
    // Nothing was written: no run file, lock holder, copy or backup.
    assert!(!dir.join("server.run").exists());
    assert!(!dir.join("upgrades").exists());
    assert!(!out_file.exists());
    assert!(
        std::fs::read_to_string(dir.join("server.toml"))
            .unwrap()
            .starts_with("format = 99\n")
    );
}
