//! The directory format migrations against the golden fixtures of graphersal-server 0.3.2
//! (`tests/data/v0.3.2/`: the directory `srv/` and its server backup `server-backup.zip`, both
//! written by the released 0.3.2: format 1): the ONE migration path serves the upgrade on disk
//! and the restore of a server backup, with the same files; a restore migrates before it
//! parses; an archive outside the formats this binary reads is refused with its help. Static:
//! the tests copy the fixtures, nothing downloads or runs another binary.

use std::fs;
use std::path::{Path, PathBuf};

use super::testing::*;
use super::*;
use crate::archive::{ZipReader, ZipWriter, sha256_hex};
use crate::ops::Admin;
use crate::server_backup::{RestoreOptions, read_archive_files, restore};
use crate::test_support::TempDir;

/// `tests/data/v0.3.2/` of this crate.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("v0.3.2")
}

/// The golden server backup of 0.3.2 (no databases).
fn golden_archive() -> PathBuf {
    fixtures().join("server-backup.zip")
}

/// Owner-only modes (unix).
fn private(path: &Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, is_dir);
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    private(to, true);
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
            private(&target, false);
        }
    }
}

/// A copy of the fixture directory in `temp` (with the empty directories of
/// `empty-dirs.txt`), owner-only modes.
fn fixture_copy(temp: &TempDir) -> ServerDir {
    let dir = temp.path().join("srv");
    copy_dir(&fixtures().join("srv"), &dir);
    let list = fs::read_to_string(fixtures().join("empty-dirs.txt")).unwrap();
    for rel in list.lines().filter(|line| !line.trim().is_empty()) {
        let path = below(&dir, rel);
        fs::create_dir_all(&path).unwrap();
        private(&path, true);
    }
    ServerDir::new(dir)
}

/// An archive's entries (name, bytes), in order.
type Entries = Vec<(String, Vec<u8>)>;

/// The archive's entries (name, bytes), in order.
fn entries(archive: &Path) -> Entries {
    let bytes = fs::read(archive).unwrap();
    let mut reader = ZipReader::new(bytes.as_slice());
    let mut out = Vec::new();
    while let Some(mut entry) = reader.next_entry().unwrap() {
        let name = entry.name.clone();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut data).unwrap();
        entry.finish().unwrap();
        out.push((name, data));
    }
    out
}

/// The golden archive with `change` applied to its entries (the manifest LAST, its files'
/// lengths and hashes fixed after the change), written to `path`.
fn changed_archive(path: &Path, change: &dyn Fn(&mut Entries, &mut serde_json::Value)) -> PathBuf {
    let mut all = entries(&golden_archive());
    let (_, manifest) = all.pop().unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    change(&mut all, &mut manifest);
    for file in manifest["files"].as_array_mut().unwrap() {
        let (_, data) = all.iter().find(|(n, _)| *n == file["path"]).unwrap();
        file["sha256"] = serde_json::Value::String(sha256_hex(data));
        file["bytes"] = serde_json::Value::from(data.len());
    }
    let mut zip = ZipWriter::new(Vec::new());
    for (name, data) in &all {
        zip.add_bytes(name, data).unwrap();
    }
    zip.add_bytes(
        crate::server_backup::MANIFEST_FILE,
        &serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(path, zip.finish().unwrap()).unwrap();
    path.to_path_buf()
}

/// The fixture's `server.toml` in the OLD shape of [`TO_2_SHAPE`]: `[limits] upload_bytes =
/// 4294967296` written as `upload_mebibytes = 4096`.
fn old_shape(text: &str) -> String {
    let changed = text.replace(
        "\nupload_bytes = 4294967296\n",
        &format!("\n{OLD_UPLOAD_KEY} = 4096\n"),
    );
    assert_ne!(changed, text, "the fixture's server.toml sets upload_bytes");
    changed
}

/// The fixture's root files the restore writes.
const ROOT: &[&str] = &[CONFIG_FILE, "access.toml", "aliases.toml", "mcp.toml"];

#[test]
fn the_golden_archive_restores_as_the_fixture_directory_and_opens() {
    let temp = TempDir::new("dirformat-golden-restore");
    let fixture = fixture_copy(&temp);
    let new = temp.path().join("restored");
    let report = restore(&golden_archive(), &new, RestoreOptions::new()).expect("restored");
    assert_eq!(report.manifest.server_version, "0.3.2");
    assert_eq!(report.manifest.directory_format, 1);
    // A configuration-only archive: every database skipped, nothing migrated.
    let mut skipped: Vec<&str> = report.skipped.iter().map(|(n, _)| n.as_str()).collect();
    skipped.sort();
    assert_eq!(skipped, ["frozen", "over", "plain"]);
    assert!(
        !report.notes.iter().any(|n| n.contains("migrated")),
        "{:?}",
        report.notes
    );
    // The configuration as the fixture's: the same bytes.
    let dir = ServerDir::new(&new);
    for rel in ROOT {
        assert_eq!(
            fs::read(below(dir.root(), rel)).unwrap(),
            fs::read(below(fixture.root(), rel)).unwrap(),
            "{rel}"
        );
    }
    // The databases' configurations the archive carries are the fixture's.
    let files = read_archive_files(&golden_archive(), RestoreOptions::new()).unwrap();
    for db in ["frozen", "over", "plain"] {
        let rel = format!("databases/{db}/database.toml");
        assert_eq!(
            files.bytes(&rel).unwrap(),
            fs::read(below(fixture.root(), &rel)).unwrap(),
            "{rel}"
        );
    }
    // It opens: format 1, users, grants, aliases and MCP settings read.
    assert_eq!(format_of(&dir).unwrap(), 1);
    crate::security::check(&dir).unwrap();
    let (admin, lock) = Admin::open_offline(&dir).unwrap();
    assert!(admin.directory_upgrade().is_none());
    let users = admin.users().unwrap();
    assert!(users.users().contains_key("alice"), "{users:?}");
    let mut grants: Vec<String> = users.grants().iter().map(|g| g.database.clone()).collect();
    grants.sort();
    assert_eq!(grants, ["current", "over"]);
    drop(admin);
    drop(lock);
    let mcp = crate::mcp_control::McpControl::open(&dir).unwrap();
    assert!(mcp.enabled());
    assert!(mcp.settings().expose_new);
    let aliases = fs::read_to_string(dir.aliases_path()).unwrap();
    assert!(aliases.contains("current"), "{aliases}");
}

#[test]
fn the_test_migration_gives_the_same_files_through_an_upgrade_and_a_restore() {
    let temp = TempDir::new("dirformat-both-paths");
    let dir = fixture_copy(&temp);
    let _plan = use_plan(PLAN_2);
    // The upgrade on disk.
    let (admin, lock) = Admin::open_offline(&dir).unwrap();
    let done = admin.directory_upgrade().cloned().expect("upgraded");
    assert_eq!((done.from, done.to), (1, 2));
    drop(admin);
    drop(lock);
    let (upgraded, _) = FileSet::load(&dir).unwrap();
    // The restore's migrated files: the same function, the same result.
    let archived = read_archive_files(&golden_archive(), RestoreOptions::new()).unwrap();
    // Every file the restore migrated is the upgraded directory's file (format2.toml, which
    // the test migration creates, is no server file a directory upgrade reads back), and
    // every server file of the upgraded directory is among them.
    for (rel, bytes) in archived.files() {
        assert_eq!(bytes, fs::read(below(dir.root(), rel)).unwrap(), "{rel}");
    }
    for (rel, _) in upgraded.files() {
        assert!(archived.has(rel), "{rel}");
    }
    let plain = archived
        .text("databases/plain/database.toml")
        .unwrap()
        .unwrap();
    assert!(plain.contains(MARK_2), "{plain}");
    assert!(archived.has(FILE_2));
    assert_eq!(
        format_of_text(archived.text(CONFIG_FILE).unwrap().unwrap(), Path::new("x")).unwrap(),
        2
    );
    // The restore itself writes them so (its databases are skipped: no data in the archive).
    let new = temp.path().join("restored");
    let report = restore(&golden_archive(), &new, RestoreOptions::new()).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("format 1 were migrated to format 2")),
        "{:?}",
        report.notes
    );
    assert!(
        report.files.contains(&FILE_2.to_string()),
        "{:?}",
        report.files
    );
    let restored = ServerDir::new(&new);
    for rel in ROOT.iter().copied().chain([FILE_2]) {
        assert_eq!(
            fs::read(below(restored.root(), rel)).unwrap(),
            fs::read(below(dir.root(), rel)).unwrap(),
            "{rel}"
        );
    }
    assert!(!restored.upgrades().exists());
    assert_eq!(format_of(&restored).unwrap(), 2);
    crate::security::check(&restored).unwrap();
}

#[test]
fn a_restore_migrates_an_old_shape_before_the_current_parser_reads_it() {
    let temp = TempDir::new("dirformat-shape");
    let archive = changed_archive(&temp.path().join("old-shape.zip"), &|all, _| {
        let (_, data) = all.iter_mut().find(|(n, _)| n == CONFIG_FILE).unwrap();
        *data = old_shape(std::str::from_utf8(data).unwrap()).into_bytes();
    });
    // The current parser refuses the old shape: without the migration, no restore.
    let refused = temp.path().join("refused");
    let err = restore(&archive, &refused, RestoreOptions::new()).unwrap_err();
    assert!(err.to_string().contains(OLD_UPLOAD_KEY), "{err}");
    assert!(!refused.exists());

    // A binary of format 2 by that shape change migrates first, then reads.
    let _plan = use_plan(PLAN_SHAPE);
    let new = temp.path().join("restored");
    restore(&archive, &new, RestoreOptions::new()).expect("migrated, then read");
    let restored = ServerDir::new(&new);
    let config = restored.load_config().unwrap();
    assert_eq!(config.limits.upload_bytes, 4096 << 20);
    assert_eq!(format_of(&restored).unwrap(), 2);

    // The upgrade on disk of the same old shape: the same server.toml.
    let dir = fixture_copy(&temp);
    let text = fs::read_to_string(dir.config_path()).unwrap();
    fs::write(dir.config_path(), old_shape(&text)).unwrap();
    let (admin, lock) = Admin::open_offline(&dir).expect("upgraded, then read");
    assert!(admin.directory_upgrade().is_some());
    drop(admin);
    drop(lock);
    assert_eq!(
        fs::read(dir.config_path()).unwrap(),
        fs::read(restored.config_path()).unwrap()
    );
}

#[test]
fn an_archive_below_the_oldest_or_above_the_newest_format_is_refused_with_its_help() {
    let temp = TempDir::new("dirformat-range");
    // Newer than this binary reads: refused, also with --force-version.
    let newer = changed_archive(&temp.path().join("newer.zip"), &|_, manifest| {
        manifest["directoryFormat"] = serde_json::Value::from(CURRENT_FORMAT + 1);
    });
    for options in [
        RestoreOptions::new(),
        RestoreOptions::new().with_force_version(true),
    ] {
        let target = temp.path().join("newer");
        let err = restore(&newer, &target, options).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains(&format!("of format {}", CURRENT_FORMAT + 1))
                && text.contains("restore it with the graphersal-server that wrote it"),
            "{text}"
        );
        assert!(!target.exists());
    }
    // Older than the oldest this binary migrates (a plan of formats 2..=3): refused with the
    // help to go through an intermediate release.
    let _plan = use_plan(Plan {
        current: 3,
        min: 2,
        upgrades: &[TO_3],
    });
    for options in [
        RestoreOptions::new(),
        RestoreOptions::new().with_force_version(true),
    ] {
        let target = temp.path().join("older");
        let err = restore(&golden_archive(), &target, options).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("of format 1, older than")
                && text.contains("intermediate graphersal-server release"),
            "{text}"
        );
        assert!(!target.exists());
    }
}
