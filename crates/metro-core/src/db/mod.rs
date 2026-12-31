//! Database connectivity for Metro.
//!
//! - [`open()`] opens a connection with the mandatory pragmas (WAL, busy
//!   timeout, foreign keys) but does not migrate it.
//! - [`open_migrated`] is the frontend entry point: it creates the parent
//!   directory if needed, opens the database and applies pending migrations,
//!   so callers get a connection every core API can use.
//! - [`resolve_path`] / [`default_path`] decide *which* file to open: an
//!   explicit override (the CLI's `--db <path>` global flag) wins, otherwise
//!   `metro.db` in the platform data directory ([`Config::data_dir`]), which
//!   is `metro-dev` in debug builds and `metro` in release builds, so
//!   a debug build never opens the database of the installed app by default.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use rusqlite::{Connection, ErrorCode};

use crate::{MetroError, config::Config};

pub(crate) mod clock;
pub mod migrations;
pub(crate) mod rows;

/// File name of the database inside the data directory.
pub const DB_FILE_NAME: &str = "metro.db";

/// What `SQLite` adds to the name of a database for the files it keeps next to
/// it: the write-ahead log, its index, and the rollback journal.
pub(crate) const SIDE_FILE_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// How long a connection waits for a lock that another one holds.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Pause between two attempts to enable the write-ahead log.
const WAL_RETRY_DELAY: Duration = Duration::from_millis(10);

/// Default database path: `<data dir>/metro.db`.
///
/// Returns `None` when the platform home directory cannot be determined.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    Config::data_dir().map(|dir| dir.join(DB_FILE_NAME))
}

/// Resolve the database path: the explicit override when given, otherwise
/// [`default_path`].
///
/// Returns `None` when no override is given and the platform data directory
/// cannot be determined. The user can still choose a file, and each frontend has
/// its own way to ask for it.
#[must_use]
pub fn resolve_path(override_path: Option<&Path>) -> Option<PathBuf> {
    override_path.map(Path::to_path_buf).or_else(default_path)
}

/// Open the database at `path`, creating its parent directory if needed,
/// and apply all pending migrations.
///
/// This is what frontends call before using any core API, which all assume
/// a migrated connection.
///
/// # Errors
///
/// - [`MetroError::Generic`] if the parent directory cannot be created, the
///   database cannot be opened or configured, or a migration fails.
pub fn open_migrated(path: &Path) -> Result<Connection, MetroError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| {
            MetroError::Generic(format!(
                "failed to create database directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    let mut conn = open(path)?;
    migrations::run_migrations(&mut conn)?;
    Ok(conn)
}

/// Open a database connection with recommended settings:
/// - WAL mode
/// - Busy timeout (5 seconds)
/// - Foreign keys enabled
///
/// # Errors
///
/// Returns an error if the database cannot be opened or configured.
pub fn open<P: AsRef<Path>>(path: P) -> Result<Connection, MetroError> {
    configure(Connection::open(path)?)
}

/// Open an in-memory database connection for testing.
///
/// # Errors
///
/// Returns an error if the in-memory database cannot be opened or configured.
#[cfg(feature = "test-utils")]
pub fn open_in_memory() -> Result<Connection, MetroError> {
    configure(Connection::open(":memory:")?)
}

/// Apply the settings every connection needs, listed on [`open()`].
///
/// # Errors
///
/// Returns an error if a setting is refused.
fn configure(conn: Connection) -> Result<Connection, MetroError> {
    // In milliseconds.
    conn.execute_batch(&format!(
        "PRAGMA busy_timeout = {}",
        BUSY_TIMEOUT.as_millis()
    ))?;
    enable_wal(&conn)?;
    conn.execute_batch("PRAGMA foreign_keys = ON")?;
    Ok(conn)
}

/// Enable the write-ahead log. It is ignored in memory, where there is no file
/// to write ahead of.
///
/// A new file is converted to this mode once, under an exclusive lock. When two
/// processes create the same database together, `SQLite` refuses one of them at
/// once, whatever the busy timeout: both read the file already, so waiting for
/// each other could last forever. Trying again works, because a refused attempt
/// releases the file.
///
/// # Errors
///
/// Returns an error if the mode is refused, or if the file is still locked
/// after the busy timeout.
fn enable_wal(conn: &Connection) -> Result<(), rusqlite::Error> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.execute_batch("PRAGMA journal_mode = WAL") {
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline =>
            {
                thread::sleep(WAL_RETRY_DELAY);
            }
            result => return result,
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::test_utils::{TempDir, TempPath};

    #[test]
    fn test_wal_mode() {
        let file = TempPath::new();
        let conn = open(file.path()).unwrap();

        let result: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();

        assert_eq!(result, "wal");
    }

    #[test]
    fn test_resolve_path_prefers_override() {
        let explicit = Path::new("custom.db");
        assert_eq!(
            resolve_path(Some(explicit)).unwrap(),
            PathBuf::from("custom.db")
        );
    }

    #[test]
    fn test_default_path_depends_on_build_type() {
        let expected = if cfg!(debug_assertions) {
            "metro-dev/metro.db"
        } else {
            "metro/metro.db"
        };
        let path = resolve_path(None).unwrap();
        assert!(path.ends_with(expected), "{}", path.display());
        assert_eq!(default_path(), Some(path));
    }

    #[test]
    fn test_open_migrated_creates_parent_and_migrates() {
        let dir = TempDir::new();
        let path = dir.join("nested").join(DB_FILE_NAME);

        let conn = open_migrated(&path).unwrap();
        assert_eq!(migrations::get_version(&conn).unwrap(), 2);
        drop(conn);

        // Re-opening an already-migrated database is a no-op migration.
        let conn = open_migrated(&path).unwrap();
        assert_eq!(migrations::get_version(&conn).unwrap(), 2);
    }

    #[test]
    fn test_foreign_keys_enabled() {
        let file = TempPath::new();
        let conn = open(file.path()).unwrap();

        // Create tables with FK
        conn.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)", [])
            .unwrap();
        conn.execute(
            "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER, FOREIGN KEY(parent_id) REFERENCES parent(id))",
            [],
        ).unwrap();

        // Try to insert orphan child (should fail)
        let result = conn.execute("INSERT INTO child (parent_id) VALUES (999)", []);
        assert!(result.is_err());
    }
}
