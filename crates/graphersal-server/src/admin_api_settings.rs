//! The admin API's settings route of one database (`/api/v1/admin/databases/<name>/settings`,
//! round 3 B7; [`crate::settings`]): everything about a database in one answer, and the change
//! of its runtime-editable settings; the web UI's Settings tab and the console's `db info` /
//! `db set` use it.
//!
//! | Method | Path | Body | Answer |
//! |---|---|---|---|
//! | GET | `databases/<name>/settings` | | `200` the settings (below; `<name>` may be an alias; `ETag` = `revision`) |
//! | PUT | `databases/<name>/settings` | `{"description"?: text, "read_only"?: bool, "auto_load"?: bool, "durability"?: "every-commit" \| "os" \| "interval-<ms>", "limits"?: {key: n \| null}}` | `200` the settings + `"changed": [field...]` |
//!
//! The settings: `name` (the real name), `requested` (the alias asked for, else absent),
//! `revision` (of its `database.toml`), `database` (the listing row: state, kind, role, base,
//! readOnly, autoLoad, description, created, sizeBytes, memoryBytes, ...), `aliases` (the
//! aliases naming it), `layers` (a base: the layers over it), `limits` (`loaded`,
//! `reload_needed` (loaded and the limits in effect differ from what the files say: a hand edit
//! not applied yet; the next change through the server or the next load applies it),
//! `applies` (when a change applies), `server_error` (a `server.toml` that cannot be read, else
//! `null`), `keys`: one row per key of `[limits.query]`: `key`, `override` (the database's
//! own value or `null`), `server` (`server.toml`'s or `null`), `effective` (what the files say
//! now: what a change applies and the next load uses), `source` (`database` | `server` | `none`), `in_effect` (only when loaded: what the
//! running session uses)), `durability` (S3, `crate::durability`: `value` (the file's mode,
//! `every-commit` when unset), `loaded`, `in_effect` (the mode the loaded Store was opened with,
//! else `null`; a base: `null`), `reload_needed` (loaded and `in_effect` differs from `value`: a
//! change applies at the next load), `applies` (text), `max_interval_ms` (3600000), `locked`
//! (a base: only the default), `help` (a base's text, else `null`)), `mcp` (the MCP state's `enabled`, `endpoint_built`, `serving`,
//! `revision` and `names`: the MCP rows of the database and its aliases; or `{"error"}`),
//! `grants` (`{"subject", "database", "level", "via": "database" | "alias" | "all"}`: the
//! grants on its name, on an alias naming it and on `*`), `admins` (the users with the admin
//! role: they reach every database), `backups` (`count`, `bytes`, `latest`: a backup row or
//! `null`), `store` (the Store's creation parameters and position from the engine's
//! `Store::inspect`: `store_id`, `graph_id`, `damage_policy`, `chunk_bytes`, `created_at`,
//! `format_version`, `backend`, `commit_seq`, `last_commit_at`, `layer_base`, `snapshots`,
//! `wal_bytes`, `clean`, `models` (the repositories of the embedding models its catalog holds),
//! `default_model` (the default one's repository or `null`); read-only) or `store_error`, and `recovery` (round 3 B-CRASH:
//! `maintenance` (bool), `damage` (the damage report of a database in maintenance, else
//! `null`), `needs_model` (B-VERIFY: the missing model's repository of a `needs-model`
//! database, else `null`), `last_verify` (B-VERIFY: `null` = never verified, or the last verify
//! kept in `databases/<name>/verify.json`: `version`, `at`, `verdict` (`ok` | `needs-model`
//! | `damaged` | `failed`), `how`, `problem_count`, `problems` (at most 100, the verify result's
//! problem objects), `models_missing`, `error` (`failed`), `headline` (in words)), `help` (in
//! maintenance: repair or restore), `unclean_shutdown` (`null`, or
//! `{"detected_at", "previous_pid", "check"}` when the last unclean shutdown's check covered
//! this database: `check` = its `DatabaseCheck`, `crate::recovery`)), and `server_defaults`
//! (round 4 B-SETTINGS: what a NEW database starts with: `auto_load`, `read_only`, `durability`, `chunk_bytes`,
//! `damage_policy` (`server.toml [defaults]`), `mcp_expose_new` (`mcp.toml`); or `{"error"}`).
//!
//! **Cost.** The answer reads files and takes no lock a job holds. `database` measures only
//! this database: `size_bytes` (a directory walk, reused for 5 seconds: `usage::DISK_TTL`) and
//! `memory_bytes` (the engine's footprint of its own graph, and a layer's base; reused for 5
//! seconds: `loader::MEMORY_TTL`; never another loaded database's graph or the loaded models,
//! which the server's memory summary reads), and nothing opens an unloaded database's Store
//! graph (`store` reads its files with `Store::inspect`). Each part is timed: a `tracing` debug
//! event of the target `graphersal_server::settings_timing` (`part`, `elapsed_ms`; the
//! `listing.*` parts are inside `database`), the diagnostic for a slow Settings tab (for
//! example `RUST_LOG=graphersal_server::settings_timing=debug`).
//!
//! A change takes the real name (an alias is `404` with a help naming the database). Each
//! field is optional, at least one is given; `limits` sets a key to a whole number
//! `0..=9223372036854775807` or clears it with `null` (the server's default applies again);
//! the change is ONE write of `database.toml`, based on `If-Match` (a stale
//! one is `412` with the current revision in `details.revision`), and audited field by field. Description and
//! auto-load apply at once, read-only at once (a loaded database is flipped), a limit at once
//! (a loaded database's new runs; `Loader::apply_limits`), the durability at the next load
//! (written at once). Errors: `400` (an empty change, an unknown key, a bad value, mode or
//! description), `404`, `412` (stale `If-Match`), `409` (read-only off or a durability other than
//! `every-commit` for a base, a failed database),
//! `500`.

use graphersal_serve::{Method, Request, Response};

use crate::problem::{Problem, codes};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Extras, backup_json, body_of, error_answer, layers_of, read_only_help};
use crate::database::{DatabaseConfig, DatabaseRole};
use crate::durability::{DURABILITY_APPLY_TEXT, Durability, MAX_INTERVAL_MS};
use crate::error::ServerError;
use crate::limits::QUERY_LIMIT_KEYS;
use crate::names::fold;
use crate::ops::Admin;
use crate::registry::DatabaseEntry;
use crate::settings::{
    BASE_DURABILITY_TEXT, LIMITS_APPLY_TEXT, SettingsChange, limit_value_of_json,
};

/// `PUT databases/<name>/settings`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeBody {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    read_only: Option<bool>,
    #[serde(default)]
    auto_load: Option<bool>,
    #[serde(default)]
    durability: Option<String>,
    #[serde(default)]
    limits: Option<Map<String, Value>>,
}

/// Answers `method databases/<name>/settings`; `None` when the path is not this route.
pub(super) fn route(
    admin: &Admin,
    method: &Method,
    segments: &[&str],
    request: &mut Request<'_>,
    expecting: &dyn Fn() -> Admin,
) -> Option<Result<Response, Problem>> {
    let ["databases", name, "settings"] = segments else {
        return None;
    };
    if name.is_empty() {
        return None;
    }
    let name = *name;
    Some(match method {
        Method::Get | Method::Head => view(admin, name).map(answer).ok_or_else(|| {
            crate::error::ServerError::NotFound {
                name: crate::names::fold(name),
            }
            .problem()
        }),
        Method::Put => change(admin, name, request, expecting),
        _ => Err(Problem::new(
            codes::METHOD_NOT_ALLOWED,
            format!("method {method} is not allowed on /api/v1/admin/databases/{name}/settings"),
        )),
    })
}

/// Runs `work` and emits its elapsed time as a `tracing` debug event of the target
/// `graphersal_server::settings_timing` (`part`, `elapsed_ms`): the diagnostic for a slow Settings tab (module
/// docs).
pub(super) fn timed<T>(part: &'static str, work: impl FnOnce() -> T) -> T {
    let begun = std::time::Instant::now();
    let out = work();
    let elapsed = begun.elapsed();
    tracing::debug!(
        target: "graphersal_server::settings_timing",
        part,
        elapsed_ms = elapsed.as_secs_f64() * 1000.0,
        "settings part"
    );
    out
}

/// `PUT databases/<name>/settings`.
fn change(
    admin: &Admin,
    name: &str,
    request: &mut Request<'_>,
    expecting: &dyn Fn() -> Admin,
) -> Result<Response, Problem> {
    let body: ChangeBody = body_of(request)?;
    let mut limits = Vec::new();
    for (key, value) in body.limits.iter().flatten() {
        let invalid = |message: String| Problem::new(codes::INVALID_INPUT, message);
        crate::settings::check_limit_key(key).map_err(invalid)?;
        let value = limit_value_of_json(key, value).map_err(invalid)?;
        limits.push((key.clone(), value));
    }
    let durability = body
        .durability
        .as_deref()
        .map(Durability::parse)
        .transpose()
        .map_err(|message| Problem::new(codes::INVALID_INPUT, message))?;
    let change = SettingsChange {
        description: body.description,
        read_only: body.read_only,
        auto_load: body.auto_load,
        durability,
        limits,
    };
    let registry = admin.registry();
    match expecting().change_settings(name, &change) {
        Ok(entry) => {
            let mut out = view(admin, &entry.name).unwrap_or_else(|| json!({}));
            out["changed"] = json!(changed_fields(&change));
            Ok(answer(out))
        }
        Err(err) => {
            let help = match &err {
                ServerError::NotFound { .. } => match registry.aliases().get(&fold(name)) {
                    Some(target) => Some(format!(
                        "'{}' is an alias of '{target}': change the settings of the database \
                         itself: PUT /api/v1/admin/databases/{target}/settings",
                        fold(name)
                    )),
                    None => Some(
                        "GET /api/v1/admin/databases lists the databases and aliases".to_string(),
                    ),
                },
                ServerError::InvalidInput { .. } => Some(format!(
                    "the editable settings: description, read_only, auto_load, durability, limits \
                     {{{}}}",
                    QUERY_LIMIT_KEYS.join(", ")
                )),
                ServerError::ReadOnly { .. } if change.durability.is_some() => Some(
                    "a base is never written: set the durability of a layer over it instead: \
                     PUT /api/v1/admin/databases/<layer>/settings"
                        .to_string(),
                ),
                _ => change
                    .read_only
                    .and_then(|read_only| read_only_help(registry, name, read_only, &err)),
            };
            Ok(error_answer(&err, help))
        }
    }
}

/// The fields `change` names, in the order of the body.
fn changed_fields(change: &SettingsChange) -> Vec<String> {
    let mut out = Vec::new();
    if change.description.is_some() {
        out.push("description".to_string());
    }
    if change.read_only.is_some() {
        out.push("read_only".to_string());
    }
    if change.auto_load.is_some() {
        out.push("auto_load".to_string());
    }
    if change.durability.is_some() {
        out.push("durability".to_string());
    }
    out.extend(change.limits.iter().map(|(key, _)| format!("limits.{key}")));
    out
}

/// `200` of the settings with its revision as `ETag`.
fn answer(view: Value) -> Response {
    let etag = view["revision"].as_str().map(crate::revision::etag);
    let response = Response::json(200, &view);
    match etag {
        Some(etag) => response.with_header("ETag", &etag),
        None => response,
    }
}

/// The settings of the database or alias `name` (module docs); `None` when it names nothing.
pub(crate) fn view(admin: &Admin, name: &str) -> Option<Value> {
    let registry = admin.registry();
    let (entry, requested) = match registry.get(name) {
        Ok(entry) => (entry, None),
        Err(_) => {
            let alias = fold(name);
            registry.aliases().get(&alias)?;
            (registry.resolve(&alias).ok()?, Some(alias))
        }
    };
    let real = entry.name.clone();
    let aliases: Vec<String> = registry
        .aliases()
        .into_iter()
        .filter(|(_, target)| *target == real)
        .map(|(alias, _)| alias)
        .collect();
    let mut out = json!({
        "name": real,
        "revision": entry.revision(),
        "database": timed("database", || Extras::of_database(admin, &real).row(&entry, None)),
        "aliases": aliases,
        "layers": layers_of(registry, &real),
        "limits": timed("limits", || limits_json(admin, &entry)),
        "durability": timed("durability", || durability_json(admin, &entry)),
        "mcp": timed("mcp", || mcp_json(admin, &real, &aliases)),
        "grants": timed("grants", || grants_json(admin, &real, &aliases)),
        "admins": timed("admins", || admins_json(admin)),
        "backups": timed("backups", || backups_json(admin, &real)),
    });
    if let Some(requested) = requested {
        out["requested"] = json!(requested);
    }
    match timed("store", || admin.store_facts(&entry)) {
        Ok(facts) => {
            out["store"] = json!({
                "store_id": facts.store_id,
                "graph_id": facts.graph_id,
                "damage_policy": facts.damage_policy,
                "chunk_bytes": facts.chunk_bytes,
                "created_at": facts.created_at,
                "format_version": facts.format_version,
                "backend": facts.backend,
                "commit_seq": facts.commit_seq,
                "last_commit_at": facts.last_commit_at,
                "layer_base": facts.layer_base,
                "snapshots": facts.snapshots,
                "wal_bytes": facts.wal_bytes,
                "clean": facts.clean,
                "models": facts.models,
                "default_model": facts.default_model,
            });
        }
        Err(reason) => out["store_error"] = json!(reason),
    }
    out["recovery"] = timed("recovery", || recovery_json(admin, &entry));
    out["server_defaults"] = timed("server_defaults", || server_defaults_json(admin));
    Some(out)
}

/// The `server_defaults` of the settings (module docs): what a NEW database starts with
/// (`server.toml`'s `[defaults]` and `mcp.toml`'s `expose_new`), shown beside the database's
/// own values; `{"error"}` when `server.toml` cannot be read.
fn server_defaults_json(admin: &Admin) -> Value {
    match admin.registry().dir().load_config() {
        Ok(config) => json!({
            "auto_load": config.defaults.auto_load,
            "read_only": config.defaults.read_only,
            "durability": config.defaults.durability.as_text(),
            "chunk_bytes": config.defaults.chunk_bytes,
            "damage_policy": config.damage_policy().map(|p| p.name().to_string()).ok(),
            "mcp_expose_new": admin.mcp_control().ok().map(|c| c.settings().expose_new),
        }),
        Err(err) => json!({ "error": err.to_string() }),
    }
}

/// The `recovery` of the settings (module docs): the damage state and this database's part of
/// the last unclean shutdown's check.
fn recovery_json(admin: &Admin, entry: &DatabaseEntry) -> Value {
    let damage = match &entry.state {
        crate::registry::DbState::Maintenance { damage } => Some(damage.clone()),
        _ => None,
    };
    let unclean = super::unclean_json(admin);
    let check = unclean["databases"].as_array().and_then(|checks| {
        checks
            .iter()
            .find(|c| c["name"].as_str() == Some(entry.name.as_str()))
            .cloned()
    });
    let needs_model = match &entry.state {
        crate::registry::DbState::NeedsModel { repo } => Some(repo.clone()),
        _ => None,
    };
    let last = crate::recovery::LastVerify::read(&entry.dir);
    let mut out = json!({
        "maintenance": damage.is_some(),
        "damage": damage,
        "needs_model": needs_model,
        "last_verify": last.as_ref().map(|last| {
            let mut value = crate::wire::snake_keys(serde_json::to_value(last).unwrap_or(Value::Null));
            value["headline"] = json!(last.headline());
            value
        }),
        "unclean_shutdown": check.map(|check| json!({
            "detected_at": unclean["detected_at"],
            "previous_pid": unclean["previous_pid"],
            "check": check,
        })),
    });
    if damage.is_some() {
        out["help"] = json!(super::damage_help(&entry.name));
    }
    out
}

/// The `durability` of the settings (module docs).
fn durability_json(admin: &Admin, entry: &DatabaseEntry) -> Value {
    // The file now (a hand edit since the last load shows), else the registry's copy.
    let config = DatabaseConfig::read(&entry.dir)
        .ok()
        .or_else(|| entry.config.clone());
    let value = config
        .as_ref()
        .map(|config| config.durability)
        .unwrap_or_default();
    let base = config
        .as_ref()
        .is_some_and(|config| config.role == DatabaseRole::Base);
    let in_effect = admin.durability_in_effect(&entry.name);
    json!({
        "value": value.as_text(),
        "loaded": in_effect.is_some(),
        "in_effect": in_effect.map(|mode| mode.as_text()),
        "reload_needed": in_effect.is_some_and(|now| now != value),
        "applies": DURABILITY_APPLY_TEXT,
        "max_interval_ms": MAX_INTERVAL_MS,
        "locked": base,
        "help": base.then_some(BASE_DURABILITY_TEXT),
    })
}

/// The `limits` of the settings (module docs).
fn limits_json(admin: &Admin, entry: &DatabaseEntry) -> Value {
    // The file now (a hand edit since the last load shows), else the registry's copy.
    let own = DatabaseConfig::read(&entry.dir)
        .ok()
        .or_else(|| entry.config.clone())
        .map(|config| config.limits.query)
        .unwrap_or_default();
    let (server, server_error) = match admin.server_query_limits() {
        Ok(limits) => (limits, None),
        Err(err) => (Default::default(), Some(err.to_string())),
    };
    let effective = own.over(&server);
    let in_effect = admin.limits_in_effect(&entry.name);
    let keys: Vec<Value> = QUERY_LIMIT_KEYS
        .iter()
        .map(|key| {
            let own = own.get(key).flatten();
            let server = server.get(key).flatten();
            let source = match (own, server) {
                (Some(_), _) => "database",
                (None, Some(_)) => "server",
                (None, None) => "none",
            };
            let mut row = json!({
                "key": key,
                "override": own,
                "server": server,
                "effective": own.or(server),
                "source": source,
            });
            if let Some(in_effect) = &in_effect {
                row["in_effect"] = json!(in_effect.get(key).flatten());
            }
            row
        })
        .collect();
    json!({
        "loaded": in_effect.is_some(),
        "reload_needed": in_effect.as_ref().is_some_and(|now| *now != effective),
        "applies": LIMITS_APPLY_TEXT,
        "server_error": server_error,
        "keys": keys,
    })
}

/// The `mcp` of the settings: the MCP state reduced to the database and its aliases.
fn mcp_json(admin: &Admin, real: &str, aliases: &[String]) -> Value {
    match super::mcp::state(admin) {
        Ok(state) => {
            let names: Vec<Value> = state["databases"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter(|row| {
                            let name = row["name"].as_str().unwrap_or_default();
                            name == real || aliases.iter().any(|a| a == name)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "enabled": state["enabled"],
                "endpoint_built": state["endpoint_built"],
                "serving": state["serving"],
                "revision": state["revision"],
                "names": names,
            })
        }
        Err(err) => json!({ "error": err.to_string() }),
    }
}

/// The `grants` of the settings: on the name, on an alias naming it, on `*`.
fn grants_json(admin: &Admin, real: &str, aliases: &[String]) -> Value {
    let Ok(file) = admin.users() else {
        return json!([]);
    };
    let rows: Vec<Value> = file
        .grants()
        .iter()
        .filter_map(|grant| {
            let via = if grant.database == real {
                "database"
            } else if aliases.contains(&grant.database) {
                "alias"
            } else if grant.database == "*" {
                "all"
            } else {
                return None;
            };
            Some(json!({
                "subject": grant.subject.to_string(),
                "database": grant.database,
                "level": grant.level.as_str(),
                "via": via,
            }))
        })
        .collect();
    json!(rows)
}

/// The users with the admin role (they reach every database).
fn admins_json(admin: &Admin) -> Value {
    let Ok(file) = admin.users() else {
        return json!([]);
    };
    let names: Vec<&String> = file
        .users()
        .iter()
        .filter(|(_, user)| user.roles.iter().any(|r| r == crate::access::ADMIN_ROLE))
        .map(|(name, _)| name)
        .collect();
    json!(names)
}

/// The `backups` of the settings.
fn backups_json(admin: &Admin, real: &str) -> Value {
    let list = admin.backups(real).unwrap_or_default();
    let latest = list
        .iter()
        .max_by(|a, b| a.backup.cmp(&b.backup))
        .map(|b| backup_json(admin.registry(), b));
    json!({
        "count": list.len(),
        "bytes": list.iter().map(|b| b.bytes).sum::<u64>(),
        "latest": latest,
    })
}
