//! The global memory allocator the `graphersal-server` binary is built with, chosen at build
//! time by a cargo feature of this crate:
//!
//! | Feature | Allocator |
//! |---|---|
//! | none (the cargo default) | the system allocator: the C library's `malloc` (musl's in a musl build, glibc's in a glibc build, macOS's in the macOS release binary, the Windows heap in a Windows build without `mimalloc`) |
//! | `mimalloc` | [mimalloc](https://github.com/microsoft/mimalloc) (crate `mimalloc`, MIT): the Linux and Windows release binaries and the default Docker image (musl's own `malloc` serves concurrent requests about four times slower; the Windows heap never gives an unloaded database's memory back to the OS) |
//! | `jemalloc` | [jemalloc](https://jemalloc.net/) (crate `tikv-jemallocator`, MIT/Apache-2.0; not on Windows) |
//!
//! The features are mutually exclusive: both at once is a compile error. Only the binary
//! (`src/main.rs`) installs the allocator as its `#[global_allocator]`; the library never sets
//! one, so a program that embeds this crate keeps its own. [`NAME`] is what the binary's
//! `--version`, the start block (row `allocator`) and `GET /api/v1/admin/server` (`allocator`)
//! report, so a measurement can tell which build ran.
//!
//! Every allocator runs with its own defaults; their runtime knobs (environment variables, no
//! rebuild) are listed in the book's "Running in Docker" page, section "Allocator variants".

#[cfg(all(feature = "mimalloc", feature = "jemalloc"))]
compile_error!(
    "the cargo features `mimalloc` and `jemalloc` of graphersal-server are mutually exclusive: \
     build with at most one of them (the binary has one global allocator)"
);

#[cfg(all(feature = "jemalloc", target_env = "msvc"))]
compile_error!(
    "the cargo feature `jemalloc` of graphersal-server does not build on Windows (MSVC): use \
     `mimalloc` or the system allocator there"
);

/// The allocator of this build: `"system"`, `"mimalloc"` or `"jemalloc"` (module docs).
#[cfg(feature = "mimalloc")]
pub const NAME: &str = "mimalloc";
/// The allocator of this build: `"system"`, `"mimalloc"` or `"jemalloc"` (module docs).
#[cfg(all(feature = "jemalloc", not(feature = "mimalloc")))]
pub const NAME: &str = "jemalloc";
/// The allocator of this build: `"system"`, `"mimalloc"` or `"jemalloc"` (module docs).
#[cfg(not(any(feature = "mimalloc", feature = "jemalloc")))]
pub const NAME: &str = "system";

/// The C library this binary was built against: `"musl"`, `"glibc"` (Linux), `"macos"`,
/// `"windows"`, or `"other"`. With the system allocator it names whose `malloc` runs.
pub const fn libc() -> &'static str {
    if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(all(target_os = "linux", target_env = "gnu")) {
        "glibc"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "other"
    }
}

/// [`NAME`] with the C library, as the start block shows it: `system (musl)`,
/// `mimalloc (glibc)`, ...
pub fn describe() -> String {
    format!("{NAME} ({})", libc())
}

/// The `--version` line of the binary: `graphersal-server <version>` with the system
/// allocator, `graphersal-server <version> (allocator: <name>)` with a feature allocator (the
/// Linux and Windows release binaries: `mimalloc`). The release checks and installer tests compare the
/// line exactly.
pub fn version_line() -> String {
    let version = env!("CARGO_PKG_VERSION");
    if NAME == "system" {
        format!("graphersal-server {version}")
    } else {
        format!("graphersal-server {version} (allocator: {NAME})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_follows_the_cargo_features() {
        let expected = if cfg!(feature = "mimalloc") {
            "mimalloc"
        } else if cfg!(feature = "jemalloc") {
            "jemalloc"
        } else {
            "system"
        };
        assert_eq!(NAME, expected);
        assert!(describe().starts_with(&format!("{expected} (")));
    }

    #[test]
    fn the_version_line_of_the_system_allocator_is_unchanged() {
        let line = version_line();
        let plain = format!("graphersal-server {}", env!("CARGO_PKG_VERSION"));
        if NAME == "system" {
            assert_eq!(line, plain);
        } else {
            assert_eq!(line, format!("{plain} (allocator: {NAME})"));
        }
    }

    #[test]
    fn the_c_library_of_this_target_is_named() {
        let libc = libc();
        if cfg!(target_os = "macos") {
            assert_eq!(libc, "macos");
        }
        assert!(["musl", "glibc", "macos", "windows", "other"].contains(&libc));
    }
}
