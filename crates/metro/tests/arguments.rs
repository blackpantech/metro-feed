//! Tests of the real `metro` binary: what `main` does with its arguments.
//!
//! What the commands do is tested in `metro-cli`. These tests cover what only
//! the process shows: the routing between TUI and CLI, what is really printed
//! for a refused argument that holds control characters, arguments that are not
//! Unicode, which `env::args` would panic on (exit code 101), and the width of a
//! text whose stdout is a pipe.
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
    process::{Command, Output},
};

use metro_core::{db, store::feeds, test_utils::TempDir};

/// Run the binary with `home` in place of the user's directories, on Linux and
/// macOS only. Windows ignores these variables, so pass `--db` to any command
/// that opens a database.
fn metro<S: AsRef<OsStr>>(home: &TempDir, args: &[S]) -> Output {
    command(home, args).output().unwrap()
}

/// The command that [`metro`] runs, for a test that changes its environment.
fn command<S: AsRef<OsStr>>(home: &TempDir, args: &[S]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_metro"));
    command
        .args(args)
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path());
    command
}

/// Whether a run left nothing in `home`. On Windows, this says nothing about the
/// default directories, which are not in `home` there (see [`metro`]).
fn is_empty(home: &TempDir) -> bool {
    fs::read_dir(home.path()).unwrap().next().is_none()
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

/// Colors are forced: without them, `clap` removes most escape sequences itself,
/// as it does when stderr is not a terminal.
#[test]
fn test_control_characters_of_a_refused_argument_are_not_printed() {
    let home = TempDir::new();
    let db = home.join("metro.db");
    let args = [
        OsStr::new("--db"),
        db.as_os_str(),
        OsStr::new("view"),
        OsStr::new("\u{1b}[2J\u{9b}5mZ"),
    ];
    let output = command(&home, &args)
        .env("CLICOLOR_FORCE", "1")
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr:?}");
    assert_eq!(output.stdout, b"");
    assert!(stderr.contains(" [2J 5mZ"), "{stderr:?}");
    assert!(!stderr.contains("\u{1b}[2J"), "{stderr:?}");
    assert!(!stderr.contains('\u{9b}'), "{stderr:?}");
    assert!(is_empty(&home));
}

/// The entry has no link, so that nothing is requested.
#[test]
fn test_piped_article_is_80_columns_wide() {
    let home = TempDir::new();
    let path = home.join("metro.db");
    let mut conn = db::open_migrated(&path).unwrap();
    feeds::add_feed(&mut conn, "https://example.com/feed", None, None).unwrap();
    conn.execute(
        "INSERT INTO entries (feed_id, guid, url, title, content) \
         VALUES (1, 'g', '', 'Long', ?1)",
        ["0123456 ".repeat(50)],
    )
    .unwrap();

    let args = [OsStr::new("--db"), path.as_os_str()];
    let args = [&args[..], &["read", "e1"].map(OsStr::new)].concat();
    let output = metro(&home, &args);

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<usize> = stdout
        .lines()
        .filter(|line| line.starts_with("0123456"))
        .map(str::len)
        .collect();
    // 10 words of 7 letters and their spaces fill 79 columns.
    assert_eq!(lines, [79; 5], "{stdout}");
}

#[cfg(unix)]
#[test]
fn test_text_that_is_not_unicode_is_a_usage_error() {
    let home = TempDir::new();
    let db = home.join("metro.db");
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
    let db = home.join(OsStr::from_bytes(b"metro-\xff.db"));
    let file = home.join(OsStr::from_bytes(b"subs-\xff.opml"));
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
