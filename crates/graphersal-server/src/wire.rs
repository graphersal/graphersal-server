//! The wire form of the structs the server shares between a server-directory file and an HTTP
//! answer (0.5.0, "fix /api/v1 in place").
//!
//! The server's HTTP answers name every field in snake_case and give every instant as RFC 3339
//! UTC text with `Z` ([`crate::database::utc_text_ms`]). Some structs are also written to the
//! server directory, in camelCase with Unix-millisecond instants: the recovery report
//! (`recovery.json`, [`crate::recovery::UncleanShutdown`]), a database's last verify
//! (`verify.json`, [`crate::recovery::LastVerify`]), the verify result
//! ([`crate::recovery::VerifyFacts`]) and the upgrade record
//! ([`crate::dir_format::DirectoryUpgrade`]). Their files keep their format (no directory
//! format bump); only the answer changes: [`snake_keys`] turns the `serde_json::to_value` of
//! such a struct into its wire form. Never use it on a value holding user-named map keys
//! (database, alias, user or property names): it renames every key.

use serde_json::{Map, Value};

/// `name` in snake_case: `uncleanShutdown` -> `unclean_shutdown`, `tokenLast4` ->
/// `token_last4`; a name in snake_case already stays as it is.
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            if previous_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            previous_lower = false;
        } else {
            previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
            out.push(c);
        }
    }
    out
}

/// Whether `name` has an upper-case letter after a lower-case letter or digit (camelCase, as
/// `readOnly`; never a snake_case name).
#[cfg(test)]
pub(crate) fn is_camel(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes
        .windows(2)
        .any(|w| (w[0].is_ascii_lowercase() || w[0].is_ascii_digit()) && w[1].is_ascii_uppercase())
}

/// The wire form of `value`, the `serde_json::to_value` of a shared struct (module docs): every
/// object key in snake_case ([`snake`]), at any depth; a key naming an instant in Unix
/// milliseconds (`atMs`, `detectedAtMs`: `at_ms`, `*_at_ms` once in snake_case) loses its
/// `_ms` and its whole number becomes RFC 3339 UTC text with milliseconds (`detected_at`); an
/// instant key (`at`, `*_at`) holding an empty string (not happened yet) becomes `null`.
pub(crate) fn snake_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, value) in map {
                let key = snake(&key);
                let value = snake_keys(value);
                let instant = key == "at_ms" || key.ends_with("_at_ms");
                match (instant, value) {
                    (true, Value::Number(n)) if n.as_u64().is_some() => {
                        let ms = n.as_u64().unwrap_or_default();
                        let name = key.trim_end_matches("_ms").to_string();
                        out.insert(name, Value::String(crate::database::utc_text_ms(ms)));
                    }
                    (true, value) => {
                        out.insert(key.trim_end_matches("_ms").to_string(), value);
                    }
                    (false, Value::String(text))
                        if text.is_empty() && (key == "at" || key.ends_with("_at")) =>
                    {
                        out.insert(key, Value::Null);
                    }
                    (false, value) => {
                        out.insert(key, value);
                    }
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(snake_keys).collect()),
        other => other,
    }
}

/// `ms` (Unix milliseconds) as the wire's instant text, `None` staying `null`.
pub(crate) fn instant(ms: Option<u64>) -> Value {
    ms.map_or(Value::Null, |ms| {
        Value::String(crate::database::utc_text_ms(ms))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_turn_snake() {
        assert_eq!(snake("uncleanShutdown"), "unclean_shutdown");
        assert_eq!(snake("tokenLast4"), "token_last4");
        assert_eq!(snake("previousStartedAtMs"), "previous_started_at_ms");
        assert_eq!(snake("read_only"), "read_only");
        assert_eq!(snake("state"), "state");
        assert!(is_camel("readOnly"));
        assert!(is_camel("tokenLast4"));
        assert!(!is_camel("token_last4"));
        assert!(!is_camel("X-Graphersal"));
        assert!(!is_camel("ETag"));
    }

    #[test]
    fn shared_structs_get_their_wire_form() {
        let disk = json!({
            "detectedAtMs": 1_795_000_000_123u64,
            "previousStartedAtMs": null,
            "previousPid": 9,
            "databases": [{"name": "a", "checkedAtMs": 0, "verify": {"snapshotsChecked": 2}}],
            "lastUpgrade": {"startedAt": "2026-11-18T11:06:40Z", "finishedAt": ""},
            "atMs": 1000,
        });
        assert_eq!(
            snake_keys(disk),
            json!({
                "detected_at": "2026-11-18T11:06:40.123Z",
                "previous_started_at": null,
                "previous_pid": 9,
                "databases": [{
                    "name": "a",
                    "checked_at": "1970-01-01T00:00:00.000Z",
                    "verify": {"snapshots_checked": 2},
                }],
                "last_upgrade": {"started_at": "2026-11-18T11:06:40Z", "finished_at": null},
                "at": "1970-01-01T00:00:01.000Z",
            })
        );
        assert_eq!(instant(None), Value::Null);
        assert_eq!(instant(Some(7)), json!("1970-01-01T00:00:00.007Z"));
    }
}
