//! Tests of the real `metro` binary: what `main` does with its arguments.
//!
//! What the commands do is tested in `metro-cli`. These tests cover what only
//! the process shows: the routing between TUI and CLI, and arguments that are
//! not Unicode, which `env::args` would panic on (exit code 101).
//!
//! Any command that opens a database must get `--db`, or it could open the
//! user's own. Every run also gets a temporary directory as its home and data
//! directories, but through environment variables that only work on Linux and
//! macOS: Windows is asked for its directories directly and ignores them.
//! Nothing here makes a request.

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::{
    ffi::OsStr,
    fs,
    path::PathBuf,
    process::{Command, Output},
};

use metro_core::test_utils;

/// A temporary directory removed with its content on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        // Any unique path will do, whatever its extension.
        let path = test_utils::temp_db_path();
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run the binary with `home` in place of the user's directories, on Linux and
/// macOS only. Windows ignores these variables, so pass `--db` to any command
/// that opens a database.
fn metro<S: AsRef<OsStr>>(home: &TempDir, args: &[S]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_metro"))
        .args(args)
        .env("HOME", &home.0)
        .env("XDG_DATA_HOME", &home.0)
        .env("XDG_CONFIG_HOME", &home.0)
        .output()
        .unwrap()
}

/// Whether a run left nothing in `home`. On Windows, this says nothing about the
/// default directories, which are not in `home` there (see [`metro`]).
fn is_empty(home: &TempDir) -> bool {
    fs::read_dir(&home.0).unwrap().next().is_none()
}

#[test]
fn test_no_argument_starts_the_tui_stub() {
    let home = TempDir::new();
    let output = metro::<&str>(&home, &[]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("TUI arrives in M5"), "{stdout}");
}

#[test]
fn test_help_and_version_go_to_the_cli() {
    let home = TempDir::new();
    let version = format!("metro {}\n", env!("CARGO_PKG_VERSION"));
    for (flag, text) in [("--help", "Usage: metro"), ("--version", version.as_str())] {
        let output = metro(&home, &[flag]);
        assert_eq!(output.status.code(), Some(0), "{flag}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(text), "{flag}: {stdout}");
    }
    assert!(is_empty(&home));
}

#[cfg(unix)]
#[test]
fn test_text_that_is_not_unicode_is_a_usage_error() {
    let home = TempDir::new();
    let db = home.0.join("metro.db");
    let args = [
        OsStr::new("--db"),
        db.as_os_str(),
        OsStr::new("folders"),
        OsStr::new("add"),
        OsStr::from_bytes(b"caf\xe9"),
    ];
    let output = metro(&home, &args);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("invalid UTF-8"), "{stderr}");
    assert!(is_empty(&home));
}

/// Only for Linux: the file systems of macOS may refuse such names.
#[cfg(target_os = "linux")]
#[test]
fn test_paths_that_are_not_unicode_are_accepted() {
    let home = TempDir::new();
    let db = home.0.join(OsStr::from_bytes(b"metro-\xff.db"));
    let file = home.0.join(OsStr::from_bytes(b"subs-\xff.opml"));
    for command in [
        &[OsStr::new("export"), OsStr::new("-o"), file.as_os_str()][..],
        &[OsStr::new("import"), file.as_os_str()][..],
    ] {
        let args = [&[OsStr::new("--db"), db.as_os_str()], command].concat();
        let output = metro(&home, &args);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {stderr}");
    }
    assert!(db.exists());
    assert!(file.exists());
}
