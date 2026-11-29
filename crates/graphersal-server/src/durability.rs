//! A database's journal durability (stage S3): when the Store's write-ahead journal (WAL) is
//! made durable on disk (`fsync`), one setting per database.
//!
//! ```toml
//! durability = "every-commit"   # database.toml (default; not written) | "os" | "interval-1000"
//! ```
//!
//! The values map to the engine's [`graphersal::persist::Durability`]:
//!
//! - `"every-commit"` (default): every commit is synced before it returns (`EveryCommit`).
//! - `"os"`: never synced explicitly; the record is written to the operating system before the
//!   commit returns and the OS writes it to disk when it decides (`Os`).
//! - `"interval-<ms>"`: synced at a commit when at least `<ms>` milliseconds passed since the
//!   last sync (`Interval`); `<ms>` is a whole number from 1 to [`MAX_INTERVAL_MS`] (one hour).
//!
//! The setting is read when the loader opens the database's Store (the engine has no switch of
//! an open Store): a change is written at once and applies at the database's next load
//! ([`crate::loader::Loader::durability_in_effect`] keeps the mode a loaded Store was opened
//! with, so the settings view says when a reload is needed). A base refuses any mode but the
//! default: its Store is never opened for writing. `server.toml [defaults] durability` is what
//! a new database (create, import) starts with.
//!
//! What each mode may lose in a crash is the book's "Journal durability" (guide page
//! `durability.md`).

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The longest interval of `"interval-<ms>"`: one hour, in milliseconds.
pub const MAX_INTERVAL_MS: u64 = 3_600_000;

/// When a durability change applies (shown by the UI, the console and the docs).
pub(crate) const DURABILITY_APPLY_TEXT: &str = "a durability change is written at once and \
     applies at the database's next load: a loaded database keeps the mode its Store was opened \
     with until it is unloaded and loaded again";

/// A database's journal durability (module docs).
///
/// `#[non_exhaustive]`: further modes may be added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Durability {
    /// Every commit synced before it returns (the default).
    #[default]
    EveryCommit,
    /// Never synced explicitly: the operating system writes the journal when it decides.
    Os,
    /// Synced at a commit when at least this many milliseconds passed since the last sync
    /// (1 to [`MAX_INTERVAL_MS`]).
    Interval(u64),
}

impl Durability {
    /// The setting's text: `every-commit`, `os`, `interval-<ms>`.
    pub fn as_text(&self) -> String {
        match self {
            Durability::EveryCommit => "every-commit".to_string(),
            Durability::Os => "os".to_string(),
            Durability::Interval(ms) => format!("interval-{ms}"),
        }
    }

    /// Parses the setting's text (surrounding spaces ignored, lower case expected). `Err` with
    /// [`problem`] for anything else.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        match text {
            "every-commit" => return Ok(Durability::EveryCommit),
            "os" => return Ok(Durability::Os),
            _ => {}
        }
        let digits = text
            .strip_prefix("interval-")
            .ok_or_else(|| problem(text))?;
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(problem(text));
        }
        match digits.parse::<u64>() {
            Ok(ms) if (1..=MAX_INTERVAL_MS).contains(&ms) => Ok(Durability::Interval(ms)),
            _ => Err(problem(text)),
        }
    }

    /// Whether this is the default ([`Durability::EveryCommit`]), which `database.toml` does
    /// not write.
    pub fn is_default(&self) -> bool {
        *self == Durability::EveryCommit
    }

    /// The engine's durability of a Store opened with this setting.
    pub fn engine(&self) -> graphersal::persist::Durability {
        match self {
            Durability::EveryCommit => graphersal::persist::Durability::EveryCommit,
            Durability::Os => graphersal::persist::Durability::Os,
            Durability::Interval(ms) => {
                graphersal::persist::Durability::Interval(Duration::from_millis(*ms))
            }
        }
    }
}

impl fmt::Display for Durability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_text())
    }
}

/// The refusal of `text` as a durability (the same text everywhere: API, console, files).
pub fn problem(text: &str) -> String {
    format!(
        "durability '{text}' is not a mode: every-commit (the default: every commit synced), os \
         (the operating system writes the journal) or interval-<ms> (synced at a commit at most \
         every <ms> milliseconds, 1 to {MAX_INTERVAL_MS})"
    )
}

impl Serialize for Durability {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_text())
    }
}

impl<'de> Deserialize<'de> for Durability {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Durability::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_parse_and_print_as_they_are_written() {
        assert_eq!(
            Durability::parse("every-commit"),
            Ok(Durability::EveryCommit)
        );
        assert_eq!(Durability::parse(" os "), Ok(Durability::Os));
        assert_eq!(
            Durability::parse("interval-1000"),
            Ok(Durability::Interval(1000))
        );
        assert_eq!(
            Durability::parse("interval-3600000"),
            Ok(Durability::Interval(MAX_INTERVAL_MS))
        );
        for mode in [
            Durability::EveryCommit,
            Durability::Os,
            Durability::Interval(1),
            Durability::Interval(250),
        ] {
            assert_eq!(Durability::parse(&mode.as_text()), Ok(mode));
            assert_eq!(mode.to_string(), mode.as_text());
        }
        assert!(Durability::default().is_default());
        assert!(!Durability::Os.is_default());
    }

    #[test]
    fn anything_else_is_refused_with_the_modes() {
        for bad in [
            "",
            "OS",
            "always",
            "interval",
            "interval-",
            "interval-0",
            "interval--5",
            "interval-1.5",
            "interval-3600001",
            "interval-99999999999999999999999",
            "interval-1s",
            "every_commit",
        ] {
            let err = Durability::parse(bad).unwrap_err();
            assert!(err.contains("every-commit"), "{bad}: {err}");
            assert!(err.contains("1 to 3600000"), "{bad}: {err}");
        }
    }

    #[test]
    fn the_engine_gets_the_same_mode() {
        use graphersal::persist::Durability as Engine;
        assert_eq!(Durability::EveryCommit.engine(), Engine::EveryCommit);
        assert_eq!(Durability::Os.engine(), Engine::Os);
        assert_eq!(
            Durability::Interval(1500).engine(),
            Engine::Interval(Duration::from_millis(1500))
        );
    }
}
