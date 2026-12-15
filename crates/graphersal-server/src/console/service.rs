//! The text of `graphersal-server start`, `stop` and `status` ([`crate::daemon`]).

use std::path::Path;

use serde_json::{Value, json};

use super::render::{BIN, shell_word};
use crate::daemon::{ADDRESS_PREFIX, Started, Status, Stopped};
use crate::text::{self, Note, Section};

/// What `start` prints: the server's own start block (stderr) and its address line (stdout,
/// `None` if it printed none), as `serve` prints them.
pub fn started_output(started: &Started) -> (String, Option<String>) {
    let mut block = Vec::new();
    let mut address = None;
    for line in started.output.lines() {
        if is_log_record(line) {
            // The server's log records stay in its log file.
            continue;
        }
        if line.starts_with(ADDRESS_PREFIX) {
            address = Some(line.to_string());
        } else {
            block.push(line);
        }
    }
    (block.join("\n").trim_matches('\n').to_string(), address)
}

/// Whether `line` is a record of the server's log (`2026-11-26T10:00:00.123Z  INFO ...`), not
/// a line of its start block.
fn is_log_record(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() > 20
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
}

/// The note under the start block of `start` on `dir`: where the server runs and how to see
/// and stop it.
pub fn started_note(started: &Started, dir: &Path) -> String {
    let arg = shell_word(dir);
    Note::new(format!(
        "Started in the background: pid {}, {}",
        started.pid, started.run.url
    ))
    .detail("log", started.log.display().to_string())
    .command("its state", format!("{BIN} status --dir {arg}"))
    .command("stop it", format!("{BIN} stop --dir {arg}"))
    .text()
}

/// What `stop` on `dir` prints (stdout).
pub fn stop_text(stopped: &Stopped, dir: &Path) -> String {
    match stopped {
        Stopped::Stopped {
            pid,
            url,
            signalled,
        } => {
            let mut note = Note::new(format!("stopped: {}", dir.display()));
            if let Some(pid) = pid {
                note = note.detail("pid", pid.to_string());
            }
            if let Some(url) = url {
                note = note.detail("was at", url.clone());
            }
            if *signalled {
                note = note.detail(
                    "how",
                    "SIGTERM (the admin API could not be used; the same clean stop)",
                );
            }
            note.text()
        }
        Stopped::NotRunning { stale, address } => {
            let mut note = Note::new(format!("not running: {}", dir.display()));
            if let Some(stale) = stale {
                note = note.detail(
                    "stale",
                    format!(
                        "removed the server.run of pid {} ({}): that server did not stop \
                         cleanly",
                        stale.pid, stale.url
                    ),
                );
            }
            if let Some(address) = address {
                note = note.detail("no answer", format!("nothing answers at {address}"));
            }
            note.text()
        }
    }
}

/// `secs` as people read an uptime: `3 d 4 h`, `2 h 5 min`, `4 min 10 s`, `12 s`.
pub(crate) fn uptime_text(secs: u64) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3_600,
        secs % 3_600 / 60,
        secs % 60,
    );
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min {s} s")
    } else {
        format!("{s} s")
    }
}

/// The names of the JSON array `value` (strings only).
fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What `status` on `dir` prints (stdout).
pub fn status_text(status: &Status, dir: &Path) -> String {
    let arg = shell_word(dir);
    let mut section = Section::new("Server");
    section.unwrapped("directory", dir.display().to_string());
    if !status.running {
        section.row("state", "stopped");
        if let (true, Some(run)) = (status.stale, &status.run) {
            section.row(
                "stale",
                format!(
                    "server.run of pid {} ({}) is left from a server that did not stop \
                     cleanly; the next start replaces it, stop removes it",
                    run.pid, run.url
                ),
            );
        }
        if let Some(why) = &status.unanswered {
            section.row("no answer", why.clone());
        }
        if let Some(log) = &status.log {
            section.unwrapped("log", log.display().to_string());
        }
        section.unwrapped("start", format!("{BIN} start --dir {arg}"));
        let server_dir = crate::layout::ServerDir::new(dir);
        // The directory format: an upgrade pending is done by the next start (never here).
        if let Some(format) = crate::dir_format::describe(&server_dir) {
            section.row("format", format);
        }
        if let Some(last) = crate::dir_format::last_upgrade(&server_dir) {
            section.row("last upgrade", upgrade_text(&last));
        }
        let pending = crate::recovery::detect(&server_dir);
        let last = crate::recovery::read_report(&server_dir)
            .and_then(|r| serde_json::to_value(r).ok())
            .map(crate::wire::snake_keys);
        return text::render(&[
            section,
            unclean_section(last.as_ref(), pending.as_ref(), &arg),
        ]);
    }
    section.row("state", "running");
    let server = status.server.as_ref();
    let field = |key: &str| server.and_then(|s| s.get(key));
    if let Some(run) = &status.run {
        section.row("pid", run.pid.to_string());
        section.unwrapped("address", run.url.clone());
        let version = field("version")
            .and_then(Value::as_str)
            .unwrap_or(&run.version);
        section.row("version", version.to_string());
    }
    // The server's `started_at` (RFC 3339), else the run file's; its `uptime_ms` (a 0.4
    // server's `uptimeSecs`, turned snake by `remote_json`), else counted from the run file.
    let run_started = status.run.as_ref().and_then(|run| run.started_at_ms);
    let started = field("started_at")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| run_started.map(|ms| crate::database::utc_text(ms / 1000)));
    let uptime = field("uptime_ms")
        .and_then(Value::as_u64)
        .map(|ms| ms / 1000)
        .or_else(|| field("uptime_secs").and_then(Value::as_u64))
        .or_else(|| {
            let now = crate::control::unix_ms(std::time::SystemTime::now());
            run_started.map(|ms| now.saturating_sub(ms) / 1000)
        });
    if let Some(uptime) = uptime {
        let since = started
            .map(|at| format!(" (since {at})"))
            .unwrap_or_default();
        section.row("uptime", format!("{}{since}", uptime_text(uptime)));
    }
    if let Some(databases) = field("databases") {
        let total = databases
            .get("total")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let loaded = names(&databases["loaded"]);
        let loading = names(&databases["loading"]);
        let mut text = format!("{total} ({} loaded", loaded.len());
        if !loaded.is_empty() {
            text.push_str(&format!(": {}", loaded.join(", ")));
        }
        text.push(')');
        if !loading.is_empty() {
            text.push_str(&format!("; loading: {}", loading.join(", ")));
        }
        section.row("databases", text);
    }
    if let Some(memory) = field("memory") {
        for (name, text) in memory_rows(memory) {
            section.row(name, text);
        }
    }
    if let Some(format) = field("directory_format").filter(|v| !v.is_null()) {
        if let Some(found) = format["format"].as_u64() {
            section.row("format", found.to_string());
        }
        let at_start = format["upgraded_at_start"].is_object();
        if let Some(last) = format["last_upgrade"].as_object() {
            section.row(
                "last upgrade",
                format!(
                    "format {} -> {} at {}{}; old files in {}",
                    last.get("from").and_then(Value::as_u64).unwrap_or_default(),
                    last.get("to").and_then(Value::as_u64).unwrap_or_default(),
                    last.get("finished_at")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    if at_start { " (by this start)" } else { "" },
                    last.get("backup")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ),
            );
        }
    }
    // Round 4 B-SETTINGS: server.toml keys saved but not yet applied.
    let pending = field("restart_pending").map(names).unwrap_or_default();
    if !pending.is_empty() {
        section.row(
            "restart pending",
            format!(
                "{} (saved in server.toml; applied at the next start: {BIN} stop, then start)",
                pending.join(", ")
            ),
        );
    }
    if let Some(why) = &status.unanswered {
        section.row(
            "no answer",
            format!("{why} (the server holds the directory but did not answer its admin API)"),
        );
    }
    if let Some(log) = &status.log {
        section.unwrapped("log", log.display().to_string());
    }
    section.unwrapped("stop", format!("{BIN} stop --dir {arg}"));
    let last = field("unclean_shutdown").filter(|v| !v.is_null());
    text::render(&[section, unclean_section(last, None, &arg)])
}

/// A finished directory upgrade as the `last upgrade` row of `status`.
fn upgrade_text(upgrade: &crate::dir_format::DirectoryUpgrade) -> String {
    format!(
        "format {} -> {} at {}; old files in {}",
        upgrade.from,
        upgrade.to,
        upgrade.finished_at,
        upgrade.backup.display()
    )
}

/// The "Last unclean shutdown" section of `status` (round 3 B-CRASH, [`crate::recovery`]):
/// `last` = the report (`GET /api/v1/admin/server`'s `unclean_shutdown`, or `recovery.json` of a
/// stopped server), `pending` = what a stopped server's directory shows (a `server.open` or
/// a stale `server.run`: the next start checks it). Empty (left out) when there is neither.
pub(crate) fn unclean_section(
    last: Option<&Value>,
    pending: Option<&crate::recovery::Previous>,
    arg: &str,
) -> Section {
    let mut section = Section::new("Last unclean shutdown");
    if let Some(previous) = pending {
        let names = match &previous.databases {
            Some(names) if names.is_empty() => "no database (none was open)".to_string(),
            Some(names) => names.join(", "),
            None => "the auto-load databases (the open set is unknown)".to_string(),
        };
        section.row(
            "pending",
            format!(
                "the last server{} did not stop cleanly; the next start checks (loads only those with auto_load): \
                 {names}",
                previous
                    .pid
                    .map(|pid| format!(" (pid {pid})"))
                    .unwrap_or_default()
            ),
        );
    }
    let Some(last) = last else {
        return section;
    };
    let when = last["detected_at"].as_str().unwrap_or_default();
    let pid = last["previous_pid"]
        .as_u64()
        .map(|pid| format!(" (the server with pid {pid} did not stop cleanly)"))
        .unwrap_or_default();
    section.row("found", format!("at the start of {when}{pid}"));
    if last["databases_known"] == Value::Bool(false) {
        section.row(
            "checked",
            "the auto-load databases (the open set was unknown)",
        );
    }
    let checks = last["databases"].as_array().cloned().unwrap_or_default();
    if checks.is_empty() {
        section.row("databases", "none was open");
    }
    let mut damaged = Vec::new();
    for check in &checks {
        let name = check["name"].as_str().unwrap_or_default();
        let outcome = check["outcome"].as_str().unwrap_or_default();
        let mut parts = vec![outcome.to_string()];
        if let Some(recovery) = check.get("recovery").filter(|r| !r.is_null()) {
            let replayed = recovery["commits_replayed"].as_u64().unwrap_or_default();
            let at = recovery["commit_seq"].as_u64().unwrap_or_default();
            parts.push(format!("{replayed} WAL commit(s) replayed, at commit {at}"));
            if let Some(tail) = recovery["torn_tail"].as_str() {
                parts.push(format!("torn tail cut: {tail}"));
            }
        }
        if let Some(verify) = check.get("verify").filter(|v| !v.is_null()) {
            if verify["ok"] == Value::Bool(true) {
                parts.push("verify ok".to_string());
            } else {
                parts.push(format!(
                    "verify found {} problem(s)",
                    verify["problems"].as_array().map(Vec::len).unwrap_or(0)
                ));
            }
        }
        if let Some(message) = check["message"].as_str() {
            parts.push(message.to_string());
        }
        if outcome == "damaged" {
            damaged.push(name.to_string());
        }
        section.row(format!("  {name}"), parts.join("; "));
    }
    if last["done"] == Value::Bool(false) {
        section.row("state", "the checks are still running");
    }
    for name in damaged {
        section.unwrapped(
            format!("repair {name}"),
            format!("{BIN} db repair {name} --dir {arg} (or db backups {name})"),
        );
    }
    section
}

/// The memory rows of `status` from the `memory` object of `GET /api/v1/admin/server`
/// (`crate::usage`): `memory` (the process's resident memory, the loaded databases' and the
/// loaded embedding models'),
/// `machine` (total and available), `memory limit` (the engine's ceiling, where it comes from,
/// what `server.toml` sets) and `free` (under the limit, else on the machine). A figure the
/// server does not know is said so, never shown as 0.
pub(crate) fn memory_rows(memory: &Value) -> Vec<(&'static str, String)> {
    let num = |key: &str| memory.get(key).and_then(Value::as_u64);
    let known = |n: Option<u64>| n.map_or_else(|| "unknown".to_string(), text::bytes);
    let mut rows = Vec::new();
    let mut used = format!("process {} resident", known(num("process_bytes")));
    if let Some(live) = num("live_bytes") {
        used.push_str(&format!(" ({} live heap)", text::bytes(live)));
    }
    used.push_str(&format!(
        ", loaded databases {}",
        text::bytes(num("databases_bytes").unwrap_or(0))
    ));
    if let Some(models) = num("models_bytes") {
        used.push_str(&format!(", embedding models {}", text::bytes(models)));
    }
    rows.push(("memory", used));
    rows.push((
        "machine",
        format!(
            "{} total, {} available",
            known(num("machine_total_bytes")),
            known(num("machine_available_bytes"))
        ),
    ));
    let source = memory.get("limit_source").and_then(Value::as_str);
    let configured = match memory.get("configured_limit") {
        Some(Value::Number(n)) => format!("memory_limit = {n}"),
        Some(Value::String(word)) => format!("memory_limit = \"{word}\""),
        _ => "memory_limit not set: \"auto\"".to_string(),
    };
    let headroom = num("headroom_bytes")
        .map(|h| format!(", memory_headroom = {h}"))
        .unwrap_or_default();
    let limit = match (num("limit_bytes"), source) {
        (Some(limit), Some("cgroup")) => format!(
            "{} (the container's cgroup limit minus the headroom)",
            text::bytes(limit)
        ),
        (Some(limit), Some("physical")) => {
            format!("{} (80 % of the machine's memory)", text::bytes(limit))
        }
        (Some(limit), _) => text::bytes(limit),
        (None, _) => "none (the process may grow until the system stops it)".to_string(),
    };
    rows.push((
        "memory limit",
        format!("{limit}; server.toml [limits] {configured}{headroom}"),
    ));
    let free = num("free_bytes");
    let basis = memory.get("free_basis").and_then(Value::as_str);
    let free = match (free, basis) {
        (Some(free), Some("limit")) => format!("{} under the limit", text::bytes(free)),
        (Some(free), Some("machine-below-limit")) => format!(
            "{} available on the machine (less than the limit leaves)",
            text::bytes(free)
        ),
        (Some(free), _) => format!("{} available on the machine (no limit)", text::bytes(free)),
        (None, _) => "unknown".to_string(),
    };
    rows.push(("free", free));
    rows
}

/// What `status --json` prints: `state` (`running` | `stopped`), the run file's `pid`,
/// `address`, `url`, `version`, `started_at` (no token), `stale_run_file`, the server's answer
/// as `server`, `unanswered`, `log`.
pub fn status_json(status: &Status) -> Value {
    let run = status.run.as_ref().map(|run| {
        json!({
            "pid": run.pid,
            "address": run.address.to_string(),
            "url": run.url,
            "version": run.version,
            "started_at": crate::wire::instant(run.started_at_ms),
        })
    });
    json!({
        "state": if status.running { "running" } else { "stopped" },
        "run": run,
        "stale_run_file": status.stale,
        "server": status.server,
        "unanswered": status.unanswered,
        "log": status.log.as_ref().map(|p| p.display().to_string()),
    })
}

/// [`status_json`] of the server directory `dir`: a stopped server's also carries
/// `unclean_shutdown` (the last report of `recovery.json`) and `unclean_shutdown_pending` (a
/// `server.open` or stale `server.run` the next start checks: `{"pid", "databases"}`, or
/// `null`); a running server's report is in `server.uncleanShutdown`.
pub fn status_json_of(status: &Status, dir: &Path) -> Value {
    let mut out = status_json(status);
    if !status.running {
        let server_dir = crate::layout::ServerDir::new(dir);
        out["unclean_shutdown"] = crate::recovery::read_report(&server_dir)
            .and_then(|r| serde_json::to_value(r).ok())
            .map_or(Value::Null, crate::wire::snake_keys);
        out["unclean_shutdown_pending"] = crate::recovery::detect(&server_dir)
            .map(|p| json!({ "pid": p.pid, "databases": p.databases }))
            .unwrap_or(Value::Null);
        // The directory format of a stopped server (as `GET /api/v1/admin/server` answers it for
        // a running one), `upgrade_pending` when the next start upgrades it.
        let format = crate::dir_format::format_of(&server_dir).ok();
        let supported = crate::dir_format::supported_format();
        out["directory_format"] = json!({
            "format": format,
            "supported": supported,
            "upgrade_pending": format.is_some_and(|f| f < supported),
            "last_upgrade": crate::dir_format::last_upgrade(&server_dir)
                .and_then(|u| serde_json::to_value(u).ok())
                .map(crate::wire::snake_keys),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_records_are_told_from_the_start_block() {
        assert!(is_log_record(
            "2026-11-25T22:12:55.924550Z  INFO graphersal_server: registry: 0 databases"
        ));
        assert!(!is_log_record("── Server ──────"));
        assert!(!is_log_record("Graphersal server: http://127.0.0.1:1/"));
        assert!(!is_log_record("2026"));
    }

    #[test]
    fn memory_rows_name_the_loaded_embedding_models() {
        let memory =
            json!({"process_bytes": 1024, "databases_bytes": 2048, "models_bytes": 3 << 20});
        let rows = memory_rows(&memory);
        assert!(
            rows[0]
                .1
                .ends_with("loaded databases 2.0 KiB, embedding models 3.0 MiB"),
            "{}",
            rows[0].1
        );
    }

    #[test]
    fn memory_rows_name_every_figure() {
        let memory = json!({
            "process_bytes": 50 * 1024 * 1024, "live_bytes": null, "databases_bytes": 2048,
            "machine_total_bytes": 16u64 << 30, "machine_available_bytes": 8u64 << 30,
            "limit_bytes": 12u64 << 30, "limit_source": "physical", "configured_limit": null,
            "headroom_bytes": null, "available_bytes": 12u64 << 30,
            "free_bytes": (12u64 << 30) - 50 * 1024 * 1024, "free_basis": "limit",
        });
        let rows = memory_rows(&memory);
        let names: Vec<&str> = rows.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["memory", "machine", "memory limit", "free"]);
        assert!(rows[0].1.starts_with("process 50"), "{}", rows[0].1);
        assert!(rows[0].1.contains("loaded databases 2"), "{}", rows[0].1);
        assert!(rows[1].1.contains("total") && rows[1].1.contains("available"));
        assert!(rows[2].1.contains("80 % of the machine"), "{}", rows[2].1);
        assert!(rows[2].1.contains("memory_limit not set"), "{}", rows[2].1);
        assert!(rows[3].1.ends_with("under the limit"), "{}", rows[3].1);

        let configured = json!({
            "process_bytes": null, "databases_bytes": 0, "limit_bytes": null,
            "limit_source": "none", "configured_limit": "none", "headroom_bytes": 1024,
            "free_bytes": 4096, "free_basis": "machine",
        });
        let rows = memory_rows(&configured);
        assert!(rows[0].1.starts_with("process unknown"), "{}", rows[0].1);
        assert_eq!(rows[1].1, "unknown total, unknown available");
        assert!(rows[2].1.starts_with("none"), "{}", rows[2].1);
        assert!(
            rows[2]
                .1
                .contains("memory_limit = \"none\", memory_headroom = 1024")
        );
        assert!(
            rows[3].1.contains("available on the machine"),
            "{}",
            rows[3].1
        );
    }

    #[test]
    fn uptimes_read_like_people_say_them() {
        assert_eq!(uptime_text(0), "0 s");
        assert_eq!(uptime_text(59), "59 s");
        assert_eq!(uptime_text(250), "4 min 10 s");
        assert_eq!(uptime_text(2 * 3600 + 5 * 60 + 9), "2 h 5 min");
        assert_eq!(uptime_text(3 * 86_400 + 4 * 3600 + 1), "3 d 4 h");
    }
}
