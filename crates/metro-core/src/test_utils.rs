//! Test utilities for Metro.
//!
//! Only available when the `test-utils` feature is enabled.
//!
//! - **Databases**: [`test_conn`] opens a migrated one in memory.
//! - **Temporary files**: [`TempPath`] for a database on disk or any other file,
//!   [`TempDir`] for a directory. Each has a name of its own, so tests can run
//!   side by side, in several processes too, and is removed on drop.
//! - **Shared feed fixtures**: [`fixtures_dir`], [`fixture_path`], and
//!   [`load_fixture`] read the RSS / Atom / JSON Feed documents kept in the
//!   repository-level `test-fixtures/` directory, so parser tests run without
//!   network access. The directory is located from this crate's
//!   `CARGO_MANIFEST_DIR` at compile time, which makes it independent of the
//!   working directory `cargo test` runs from (it always runs from the source
//!   tree, so the path is valid whenever these helpers are compiled).

use std::{
    env,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::Connection;

use crate::db::{self, migrations};

/// Name of the repository-level directory holding shared test fixtures.
const FIXTURES_DIR_NAME: &str = "test-fixtures";

/// What `SQLite` adds to the name of a database for the files it keeps next to
/// it, after the database itself.
const DATABASE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// Open a migrated in-memory database.
///
/// # Panics
///
/// If the database cannot be opened or migrated, which fails the test.
#[must_use]
pub fn test_conn() -> Connection {
    let mut conn = db::open_in_memory().unwrap();
    migrations::run_migrations(&mut conn).unwrap();
    conn
}

/// A path for a temporary file, such as a database, removed on drop with the
/// files `SQLite` keeps next to it.
///
/// Nothing is created. Declare it before the connections that use it: Windows
/// only removes a file once it is closed, and variables are dropped in reverse
/// order.
#[derive(Debug)]
pub struct TempPath(PathBuf);

impl TempPath {
    /// A path that no other test uses.
    #[must_use]
    pub fn new() -> Self {
        Self(unique_path())
    }

    /// [`TempPath::new`] with `suffix` at the end of the file name.
    #[must_use]
    pub fn with_suffix(suffix: &OsStr) -> Self {
        Self(append(&unique_path(), suffix))
    }

    /// The path itself.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Default for TempPath {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        for suffix in DATABASE_SUFFIXES {
            let _ = fs::remove_file(append(&self.0, OsStr::new(suffix)));
        }
    }
}

/// A temporary directory, removed with its content on drop.
#[derive(Debug)]
pub struct TempDir(PathBuf);

impl TempDir {
    /// Create an empty directory that no other test uses.
    ///
    /// # Panics
    ///
    /// If the directory cannot be created, which fails the test.
    #[must_use]
    pub fn new() -> Self {
        let path = unique_path();
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// The path of the directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The path of an entry of the directory, which may not exist.
    #[must_use]
    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }

    /// The names of its entries, sorted.
    ///
    /// # Panics
    ///
    /// If the directory cannot be read, or a name is not Unicode.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Default for TempDir {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A path in the temporary directory of the system that no other test uses.
fn unique_path() -> PathBuf {
    env::temp_dir().join(format!("metro_test_{}.db", uuid_simple()))
}

/// `path` with `suffix` at the end of its file name.
fn append(path: &Path, suffix: &OsStr) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Generate a simple unique ID for temp files.
///
/// Combines the wall-clock time with a process-wide counter, so IDs stay
/// unique even when two calls land on the same timestamp or the system clock
/// reports a time before the Unix epoch (treated as zero instead of
/// panicking).
fn uuid_simple() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}_{}_{}_{sequence}",
        duration.as_secs(),
        duration.subsec_nanos(),
        process::id()
    )
}

/// Absolute path of the repository-level `test-fixtures/` directory.
///
/// `metro-core` lives at `<repo>/crates/metro-core`, so the directory is two
/// levels above this crate's manifest.
#[must_use]
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(FIXTURES_DIR_NAME)
}

/// Absolute path of one shared fixture, e.g. `fixture_path("rss2.xml")`.
#[must_use]
pub fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// Read one shared fixture as raw bytes (what [`crate::parse::parse_feed`]
/// takes), e.g. `load_fixture("atom.xml")`.
///
/// # Errors
///
/// Returns the I/O error of the failed read, with the fixture path added to
/// its message so a missing or misnamed fixture is easy to diagnose.
pub fn load_fixture(name: &str) -> io::Result<Vec<u8>> {
    let path = fixture_path(name);
    fs::read(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("failed to read fixture {}: {error}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::*;

    #[test]
    fn test_conn_is_migrated() {
        assert_eq!(migrations::get_version(&test_conn()).unwrap(), 1);
    }

    #[test]
    fn test_temp_paths_are_unique() {
        let (one, other) = (TempPath::new(), TempPath::with_suffix(OsStr::new("-x")));
        assert!(one.path().starts_with(env::temp_dir()));
        assert_ne!(one.path(), other.path());
        assert!(other.path().to_string_lossy().ends_with("-x"));
        assert!(!one.path().exists());
    }

    /// `SQLite` leaves the side files of a database behind when a process does
    /// not close it properly.
    #[test]
    fn test_temp_path_is_removed_with_the_side_files_of_a_database() {
        let temporary = TempPath::new();
        let files = DATABASE_SUFFIXES.map(|suffix| append(temporary.path(), OsStr::new(suffix)));
        for file in &files {
            fs::write(file, "x").unwrap();
        }

        drop(temporary);

        for file in &files {
            assert!(!file.exists(), "{}", file.display());
        }
    }

    #[test]
    fn test_temp_dir_is_removed_with_its_content() {
        let dir = TempDir::new();
        fs::write(dir.join("b"), "").unwrap();
        fs::create_dir(dir.join("a")).unwrap();
        fs::write(dir.join("a").join("c"), "").unwrap();
        assert_eq!(dir.names(), ["a", "b"]);
        let path = dir.path().to_path_buf();

        drop(dir);

        assert!(!path.exists());
    }

    #[test]
    fn test_fixtures_dir_exists() {
        let dir = fixtures_dir();
        assert!(dir.is_dir(), "missing fixtures dir {}", dir.display());
    }

    #[test]
    fn test_load_fixture_reads_bytes() {
        let bytes = load_fixture("rss2.xml").unwrap();
        assert!(bytes.starts_with(b"<?xml"));
    }

    #[test]
    fn test_load_missing_fixture_reports_path() {
        let error = load_fixture("does-not-exist.xml").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert!(error.to_string().contains("does-not-exist.xml"));
    }
}
