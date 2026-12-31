//! Database migrations for Metro.
//!
//! The `user_version` pragma holds the version of the schema, and each
//! migration takes the database from one version to the next.
//!
//! - **Released migrations are frozen.** A database never runs a migration
//!   twice, so an edit would not reach those that already have it. A migration
//!   may change only until a published release contains it. After that, a new
//!   schema change is a new migration.
//! - **Several processes can open the same database at once**, such as a refresh
//!   run by cron and a command typed by the user. The version that decides is
//!   read under the write lock: the process that comes second waits, then finds
//!   the work done.

use rusqlite::{Connection, TransactionBehavior};

use crate::MetroError;

/// One step of the schema.
pub(crate) struct Migration {
    /// The version of the database once the migration is applied.
    version: i32,
    /// The statements to run.
    sql: &'static str,
}

/// Folders, feeds and entries: the schema of versions 0.1.0 and 0.2.0.
pub(crate) const V001: Migration = Migration {
    version: 1,
    sql: include_str!("v001__init.sql"),
};

/// Saved items, and the copies of articles.
const V002: Migration = Migration {
    version: 2,
    sql: include_str!("v002__saved_items.sql"),
};

/// Every migration, in the order they are applied.
const MIGRATIONS: [Migration; 2] = [V001, V002];

/// Get the current schema version from `user_version` pragma.
///
/// # Errors
///
/// Returns an error if the database query fails.
pub fn get_version(conn: &Connection) -> Result<i32, MetroError> {
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version)
}

/// Run all pending migrations.
///
/// Migrations are executed in order, each in its own transaction. If one fails,
/// it is rolled back and the next ones do not run.
///
/// # Errors
///
/// Returns an error if any migration fails or the database cannot be updated.
pub fn run_migrations(conn: &mut Connection) -> Result<(), MetroError> {
    for migration in &MIGRATIONS {
        apply(conn, migration)?;
    }
    Ok(())
}

/// Apply one migration, unless the database already has it.
///
/// The version is read twice. The first time takes no lock, so opening an up to
/// date database never waits for a process that is writing. It can only be
/// trusted when it says that the migration is applied, since a version never
/// goes down. Otherwise it is read again under the write lock, because another
/// process may have applied the migration in between.
///
/// # Errors
///
/// Returns an error if the migration fails, in which case nothing of it is
/// kept, or if the write lock is not free within the busy timeout.
pub(crate) fn apply(conn: &mut Connection, migration: &Migration) -> Result<(), MetroError> {
    let Migration { version, sql } = migration;
    if get_version(conn)? >= *version {
        return Ok(());
    }

    // Rolled back when dropped before the commit.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if get_version(&tx)? >= *version {
        return Ok(());
    }
    tx.execute_batch(sql)
        .map_err(|e| MetroError::Generic(format!("Migration v{version:03} failed: {e}")))?;
    tx.execute_batch(&format!("PRAGMA user_version = {version}"))?;
    tx.commit()?;
    Ok(())
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::{sync::Barrier, thread, time::Duration};

    use rusqlite::types::Value;

    use super::*;
    use crate::{
        db,
        test_utils::{self, TempPath},
    };

    /// A migration that fails when it runs twice, unlike the real ones.
    const NOT_REPEATABLE: Migration = Migration {
        version: 3,
        sql: "CREATE TABLE once (id INTEGER)",
    };

    /// Insert one feed folder, one saved folder, one feed and one entry, all
    /// but the saved folder with the ID 1.
    fn insert_v001_rows(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO folders (id, name, kind) VALUES (1, 'Tech', 'feeds'), (2, 'Later', 'saved');
             INSERT INTO feeds (id, url, title, site_url, kind, folder_id, etag, last_fetch)
                 VALUES (1, 'https://example.com/feed', 'Feed', 'https://example.com', 'rss', 1, 'tag', 1700000000);
             INSERT INTO entries (id, feed_id, guid, url, title, author, published, is_read, first_seen)
                 VALUES (1, 1, 'guid', 'https://example.com/1', 'Entry', 'Ann', 1700000000, 1, 1700000001);",
        )
        .unwrap();
    }

    /// Insert an item saved from the entry 1 in the folder 2, and return its
    /// ID.
    fn insert_saved_item(conn: &Connection, url_key: &str) -> rusqlite::Result<i64> {
        conn.query_row(
            "INSERT INTO saved_items (url_key, url, title, kind, folder_id, saved_at, source_entry_id)
             VALUES (?1, ?1, 'Item', 'article', 2, 1700000000, 1) RETURNING id",
            [url_key],
            |row| row.get(0),
        )
    }

    /// A migrated database with the rows of [`insert_v001_rows`].
    fn conn_with_rows() -> Connection {
        let conn = test_utils::test_conn();
        insert_v001_rows(&conn);
        conn
    }

    /// Everything v001 is responsible for: the rows of its tables, and the
    /// statements that define these tables and their indexes.
    fn v001_content(conn: &Connection) -> Vec<Vec<Value>> {
        [
            "SELECT * FROM folders ORDER BY id",
            "SELECT * FROM feeds ORDER BY id",
            "SELECT * FROM entries ORDER BY id",
            "SELECT name, sql FROM sqlite_master
             WHERE tbl_name IN ('folders', 'feeds', 'entries') ORDER BY name",
        ]
        .into_iter()
        .flat_map(|query| {
            let mut statement = conn.prepare(query).unwrap();
            let columns = statement.column_count();
            statement
                .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                .unwrap()
                .collect::<Result<Vec<Vec<Value>>, _>>()
                .unwrap()
        })
        .collect()
    }

    /// Open one file from two threads at the same time, and check that both
    /// succeed and leave it at version 2. It is done many times over, each time
    /// on a new path given to `prepare` first.
    fn open_together(prepare: fn(&TempPath)) {
        for _ in 0..20 {
            let file = TempPath::new();
            prepare(&file);
            let barrier = Barrier::new(2);
            thread::scope(|scope| {
                let openings: Vec<_> = (0..2)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            db::open_migrated(file.path()).map(drop)
                        })
                    })
                    .collect();
                for opening in openings {
                    opening.join().unwrap().unwrap();
                }
            });
            let conn = db::open(file.path()).unwrap();
            assert_eq!(get_version(&conn).unwrap(), 2);
        }
    }

    #[test]
    fn test_fresh_db_version_zero() {
        let conn = db::open_in_memory().unwrap();
        let version = get_version(&conn).unwrap();
        assert_eq!(version, 0);
    }

    #[test]
    fn test_migration_advances_version() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        let version = get_version(&conn).unwrap();
        assert_eq!(version, 2);
    }

    #[test]
    fn test_migration_idempotent() {
        let mut conn = db::open_in_memory().unwrap();

        // Run migrations twice
        run_migrations(&mut conn).unwrap();
        run_migrations(&mut conn).unwrap();

        // Should still be at version 2
        let version = get_version(&conn).unwrap();
        assert_eq!(version, 2);
    }

    #[test]
    fn test_migration_creates_all_tables() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // Verify all tables exist
        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert_eq!(
            tables,
            vec![
                "entries",
                "entry_content",
                "feeds",
                "folders",
                "saved_content",
                "saved_items"
            ]
        );
    }

    #[test]
    fn test_migration_fk_enforcement() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // Insert a folder first
        conn.execute(
            "INSERT INTO folders (id, name, kind) VALUES (1, 'Test Folder', 'feeds')",
            [],
        )
        .unwrap();

        // Try to insert a feed with invalid folder_id (should fail due to FK)
        let result = conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (1, 'https://example.com/feed', 'Test', 'https://example.com', 'rss', 999)",
            [],
        );

        assert!(
            result.is_err(),
            "FK constraint should prevent inserting feed with non-existent folder_id"
        );

        // Insert feed with valid folder_id
        let result = conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (1, 'https://example.com/feed', 'Test', 'https://example.com', 'rss', 1)",
            [],
        );
        assert!(result.is_ok());

        // Try to insert an entry with invalid feed_id (should fail due to FK)
        let entry_result = conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, is_read) VALUES (999, 'guid1', 'https://example.com/1', 'Test Entry', 0)",
            [],
        );
        assert!(
            entry_result.is_err(),
            "FK constraint should prevent inserting entry with non-existent feed_id"
        );
    }

    #[test]
    fn test_migration_fk_cascade_delete() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // Insert a folder
        conn.execute(
            "INSERT INTO folders (id, name, kind) VALUES (1, 'Test Folder', 'feeds')",
            [],
        )
        .unwrap();

        // Insert a feed in that folder
        conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (1, 'https://example.com/feed', 'Test', 'https://example.com', 'rss', 1)",
            [],
        )
        .unwrap();

        // Insert an entry for that feed
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, is_read) VALUES (1, 'guid1', 'https://example.com/1', 'Test Entry', 0)",
            [],
        )
        .unwrap();

        // Verify entry exists
        assert_eq!(test_utils::row_count(&conn, "entries"), 1);

        // Delete the feed - entries should be cascade deleted
        conn.execute("DELETE FROM feeds WHERE id = 1", []).unwrap();

        // Verify entry is gone
        assert_eq!(test_utils::row_count(&conn, "entries"), 0);
    }

    /// `entries` dedup keys are unique per feed: a duplicate guid within one
    /// feed is rejected, the same guid in another feed is accepted.
    #[test]
    fn test_migration_unique_guid_per_feed_constraint() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // Insert a folder and two feeds
        conn.execute(
            "INSERT INTO folders (id, name, kind) VALUES (1, 'Test', 'feeds')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (1, 'https://example.com/feed', 'Test', 'https://example.com', 'rss', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (2, 'https://other.example.com/feed', 'Other', 'https://other.example.com', 'rss', 1)",
            [],
        )
        .unwrap();

        // Insert an entry
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, is_read) VALUES (1, 'unique-guid', 'https://example.com/1', 'Entry 1', 0)",
            [],
        )
        .unwrap();

        // Try to insert duplicate guid in the same feed (should fail)
        let result = conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, is_read) VALUES (1, 'unique-guid', 'https://example.com/2', 'Entry 2', 0)",
            [],
        );
        assert!(
            result.is_err(),
            "UNIQUE constraint should prevent duplicate guid within a feed"
        );

        // The same guid in another feed is a distinct entry (should succeed)
        let result = conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, is_read) VALUES (2, 'unique-guid', 'https://example.com/1', 'Entry 1', 0)",
            [],
        );
        assert!(
            result.is_ok(),
            "the same guid in another feed should be accepted: {result:?}"
        );
    }

    /// The `entries` table carries a unique index on exactly
    /// `(feed_id, guid)`, and no unique index on `guid` alone.
    #[test]
    fn test_migration_entries_unique_index_is_feed_scoped() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        let unique_indexes: Vec<String> = conn
            .prepare("SELECT name FROM pragma_index_list('entries') WHERE \"unique\" = 1")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let column_sets: Vec<Vec<String>> = unique_indexes
            .iter()
            .map(|index| {
                conn.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno")
                    .unwrap()
                    .query_map([index], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap()
            })
            .collect();

        assert_eq!(
            column_sets,
            vec![vec!["feed_id".to_string(), "guid".to_string()]]
        );
    }

    #[test]
    fn test_migration_indexes_exist() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // Verify indexes exist
        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'idx_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert!(indexes.contains(&"idx_feeds_folder_id".to_string()));
        assert!(indexes.contains(&"idx_entries_feed_id".to_string()));
        assert!(indexes.contains(&"idx_entries_feed_url".to_string()));
        assert!(indexes.contains(&"idx_entries_published".to_string()));
        assert!(indexes.contains(&"idx_entries_is_read".to_string()));
        assert!(indexes.contains(&"idx_feeds_next_retry".to_string()));
        assert!(indexes.contains(&"idx_saved_items_folder_id".to_string()));
        assert!(indexes.contains(&"idx_saved_items_source_entry_id".to_string()));
    }

    /// `feeds` carries the backoff state of the `backoff` spec (two
    /// columns, so the skip decision is one comparison against now):
    /// `consecutive_failures INTEGER DEFAULT 0`, a nullable
    /// `next_retry INTEGER` (Unix seconds), and the nullable failure
    /// timestamp `last_error_at INTEGER` (Unix seconds) of the
    /// `feed-fetching` spec.
    #[test]
    fn test_migration_feeds_backoff_columns() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        // (name, declared type, NOT NULL flag, default expression)
        let columns: Vec<(String, String, bool, Option<String>)> = conn
            .prepare("SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('feeds')")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let column = |name: &str| {
            columns
                .iter()
                .find(|column| column.0 == name)
                .unwrap_or_else(|| panic!("feeds.{name} is missing"))
        };

        let failures = column("consecutive_failures");
        assert_eq!(failures.1, "INTEGER");
        assert!(!failures.2);
        assert_eq!(failures.3.as_deref(), Some("0"));

        let next_retry = column("next_retry");
        assert_eq!(next_retry.1, "INTEGER");
        assert!(!next_retry.2);
        assert_eq!(next_retry.3, None);

        let last_error_at = column("last_error_at");
        assert_eq!(last_error_at.1, "INTEGER");
        assert!(!last_error_at.2);
        assert_eq!(last_error_at.3, None);
    }

    /// A feed inserted without backoff state starts healthy: zero failures,
    /// no retry deadline, and no failure timestamp.
    #[test]
    fn test_migration_feeds_backoff_defaults() {
        let mut conn = db::open_in_memory().unwrap();

        run_migrations(&mut conn).unwrap();

        conn.execute(
            "INSERT INTO folders (id, name, kind) VALUES (1, 'Test', 'feeds')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feeds (id, url, title, site_url, kind, folder_id) VALUES (1, 'https://example.com/feed', 'Test', 'https://example.com', 'rss', 1)",
            [],
        )
        .unwrap();

        let (failures, next_retry, last_error_at): (Option<i64>, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT consecutive_failures, next_retry, last_error_at FROM feeds WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(failures, Some(0));
        assert_eq!(next_retry, None);
        assert_eq!(last_error_at, None);
    }

    #[test]
    fn test_upgrade_from_version_1_keeps_rows() {
        let file = TempPath::new();
        let conn = test_utils::open_version_1(file.path());
        assert_eq!(get_version(&conn).unwrap(), 1);
        insert_v001_rows(&conn);
        let before = v001_content(&conn);
        drop(conn);

        let conn = db::open_migrated(file.path()).unwrap();

        assert_eq!(get_version(&conn).unwrap(), 2);
        assert_eq!(v001_content(&conn), before);
        assert_eq!(test_utils::row_count(&conn, "entries"), 1);
        assert_eq!(test_utils::row_count(&conn, "saved_items"), 0);
    }

    #[test]
    fn test_two_connections_upgrade_together() {
        open_together(|file| drop(test_utils::open_version_1(file.path())));
    }

    #[test]
    fn test_two_connections_create_a_database_together() {
        open_together(|_| ());
    }

    /// Another process can apply a migration between the two readings of the
    /// version. The pause leaves the second connection the time to see the old
    /// version and to wait for the write lock.
    #[test]
    fn test_migration_applied_by_another_connection_is_not_repeated() {
        let file = TempPath::new();
        let mut first = db::open_migrated(file.path()).unwrap();
        let mut second = db::open(file.path()).unwrap();
        let tx = first
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute_batch(NOT_REPEATABLE.sql).unwrap();
        tx.execute_batch("PRAGMA user_version = 3").unwrap();

        thread::scope(|scope| {
            let migration = scope.spawn(|| apply(&mut second, &NOT_REPEATABLE));
            thread::sleep(Duration::from_millis(200));
            tx.commit().unwrap();
            migration.join().unwrap().unwrap();
        });

        assert_eq!(get_version(&second).unwrap(), 3);
    }

    /// A command that only reads works while another process writes.
    #[test]
    fn test_up_to_date_database_needs_no_write_lock() {
        let file = TempPath::new();
        let mut writer = db::open_migrated(file.path()).unwrap();
        let mut conn = db::open(file.path()).unwrap();
        conn.busy_timeout(Duration::ZERO).unwrap();
        let _lock = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();

        run_migrations(&mut conn).unwrap();
    }

    #[test]
    fn test_failed_migration_rolls_back() {
        let mut conn = test_utils::test_conn();
        let failing = Migration {
            version: 3,
            sql: "CREATE TABLE half (id INTEGER); INSERT INTO missing VALUES (1);",
        };

        let error = apply(&mut conn, &failing).unwrap_err();

        assert!(
            error.to_string().contains("Migration v003 failed"),
            "{error}"
        );
        assert_eq!(get_version(&conn).unwrap(), 2);
        assert!(conn.prepare("SELECT * FROM half").is_err());
        // The transaction is over, so the connection still works.
        apply(&mut conn, &NOT_REPEATABLE).unwrap();
    }

    /// The schema protects the items of a folder by itself, whatever the
    /// version of Metro that deletes it.
    #[test]
    fn test_folder_with_saved_items_cannot_be_deleted() {
        let conn = conn_with_rows();
        insert_saved_item(&conn, "https://example.com/1").unwrap();

        let error = conn
            .execute("DELETE FROM folders WHERE id = 2", [])
            .unwrap_err();
        assert!(
            error.to_string().contains("FOREIGN KEY constraint failed"),
            "{error}"
        );

        conn.execute("DELETE FROM saved_items", []).unwrap();
        conn.execute("DELETE FROM folders WHERE id = 2", [])
            .unwrap();
    }

    #[test]
    fn test_saved_item_outlives_its_entry() {
        for deletion in ["DELETE FROM entries", "DELETE FROM feeds"] {
            let conn = conn_with_rows();
            insert_saved_item(&conn, "https://example.com/1").unwrap();
            let source = || -> Option<i64> {
                conn.query_row("SELECT source_entry_id FROM saved_items", [], |row| {
                    row.get(0)
                })
                .unwrap()
            };
            assert_eq!(source(), Some(1));

            conn.execute(deletion, []).unwrap();

            assert_eq!(source(), None, "{deletion}");
        }
    }

    #[test]
    fn test_copy_of_an_entry_is_deleted_with_it() {
        for deletion in ["DELETE FROM entries", "DELETE FROM feeds"] {
            let conn = conn_with_rows();
            conn.execute(
                "INSERT INTO entry_content (entry_id, html, fetched_at) VALUES (1, '<p>', 1700000000)",
                [],
            )
            .unwrap();

            conn.execute(deletion, []).unwrap();

            assert_eq!(
                test_utils::row_count(&conn, "entry_content"),
                0,
                "{deletion}"
            );
        }
    }

    #[test]
    fn test_copy_of_a_saved_item_is_deleted_with_it() {
        let conn = conn_with_rows();
        let id = insert_saved_item(&conn, "https://example.com/1").unwrap();
        conn.execute(
            "INSERT INTO saved_content (saved_item_id, html, fetched_at) VALUES (?1, '<p>', 1700000000)",
            [id],
        )
        .unwrap();

        conn.execute("DELETE FROM saved_items", []).unwrap();

        assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
    }

    /// Rows that refer to nothing are refused.
    #[test]
    fn test_saved_rows_need_what_they_refer_to() {
        let conn = conn_with_rows();
        for insertion in [
            "INSERT INTO saved_items (url_key, url, title, kind, folder_id, saved_at)
             VALUES ('k', 'u', 't', 'article', 999, 0)",
            "INSERT INTO saved_items (url_key, url, title, kind, folder_id, saved_at, source_entry_id)
             VALUES ('k', 'u', 't', 'article', 2, 0, 999)",
            "INSERT INTO saved_content (saved_item_id, html, fetched_at) VALUES (999, '', 0)",
            "INSERT INTO entry_content (entry_id, html, fetched_at) VALUES (999, '', 0)",
        ] {
            let error = conn.execute(insertion, []).unwrap_err();
            assert!(
                error.to_string().contains("FOREIGN KEY constraint failed"),
                "{insertion}: {error}"
            );
        }
    }

    #[test]
    fn test_saved_item_url_key_is_unique() {
        let conn = conn_with_rows();
        insert_saved_item(&conn, "https://example.com/1").unwrap();

        let error = insert_saved_item(&conn, "https://example.com/1").unwrap_err();
        assert!(error.to_string().contains("saved_items.url_key"), "{error}");
    }

    /// `SQLite` gives the ID of the newest row again once it is deleted, unless
    /// the table asks for the contrary.
    #[test]
    fn test_saved_item_ids_are_not_reused() {
        let conn = conn_with_rows();
        let first = insert_saved_item(&conn, "https://example.com/1").unwrap();
        conn.execute("DELETE FROM saved_items", []).unwrap();

        let second = insert_saved_item(&conn, "https://example.com/2").unwrap();

        assert!(second > first, "{second} after {first}");
    }

    #[test]
    fn test_saved_item_defaults_and_kinds() {
        let conn = conn_with_rows();
        insert_saved_item(&conn, "https://example.com/1").unwrap();

        let state: (bool, bool, Option<String>) = conn
            .query_row(
                "SELECT is_read, is_archived, tags FROM saved_items",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, (false, false, None));

        conn.execute("UPDATE saved_items SET kind = 'video'", [])
            .unwrap();
        let error = conn
            .execute("UPDATE saved_items SET kind = 'podcast'", [])
            .unwrap_err();
        assert!(
            error.to_string().contains("CHECK constraint failed"),
            "{error}"
        );
    }
}
