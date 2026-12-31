//! Databases for tests, and what tests read from them.

use std::path::Path;

use rusqlite::{Connection, params};

use crate::{
    db::{
        self,
        migrations::{self, V001},
        rows,
    },
    models::{FeedId, FeedKind, FolderId, FolderKind, SavedItemId},
    store::{feeds, folders},
    youtube::samples::{CHANNEL_FEED, LEGACY_CHANNEL_FEED},
};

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

/// Create the database file `path` as Metro 0.1.0 and 0.2.0 leave it: at
/// version 1 of the schema, without saved items. It holds no row.
///
/// The connection does not upgrade it. [`db::open_migrated`] does.
///
/// # Panics
///
/// If the database cannot be created, which fails the test.
#[must_use]
pub fn open_version_1(path: &Path) -> Connection {
    let mut conn = db::open(path).unwrap();
    migrations::apply(&mut conn, &V001).unwrap();
    conn
}

/// Subscribe to the feed of the sample channel under [`LEGACY_CHANNEL_FEED`],
/// bypassing the normalization, as a database written by Metro 0.1.0 holds it.
///
/// # Panics
///
/// If the database cannot be written, which fails the test.
pub fn insert_legacy_channel_feed(conn: &mut Connection) -> FeedId {
    let id = feeds::add_feed(conn, CHANNEL_FEED, None, None).unwrap().id;
    conn.execute(
        "UPDATE feeds SET url = ?1, kind = 'atom' WHERE id = ?2",
        params![LEGACY_CHANNEL_FEED, id.inner()],
    )
    .unwrap();
    id
}

/// Put an unread article without a copy in a saved folder with direct SQL, for
/// the tests that need an item but not the flow that saves a link. Each call
/// inserts another link and returns the ID of its item.
///
/// # Panics
///
/// If the database cannot be written, which fails the test.
pub fn insert_saved_item(conn: &Connection, folder_id: FolderId, is_archived: bool) -> SavedItemId {
    let url = format!(
        "https://example.com/saved/{}",
        row_count(conn, "saved_items")
    );
    conn.execute(
        "INSERT INTO saved_items (url_key, url, title, kind, folder_id, is_archived, saved_at)
         VALUES (?1, ?1, 'Saved article', 'article', ?2, ?3, 1700000000)",
        params![url, folder_id.inner(), is_archived],
    )
    .unwrap();
    rows::saved_item_id_from_row_id(conn.last_insert_rowid()).unwrap()
}

/// Count rows in a table.
///
/// # Panics
///
/// If the query fails, which fails the test.
#[must_use]
pub fn row_count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// Count the entries stored for one feed.
///
/// # Panics
///
/// If the query fails, which fails the test.
#[must_use]
pub fn entry_count(conn: &Connection, feed_id: FeedId) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM entries WHERE feed_id = ?1",
        params![feed_id.inner()],
        |row| row.get(0),
    )
    .unwrap()
}

/// (URL, title, kind, folder) of every subscription, sorted by URL.
///
/// # Panics
///
/// If the database cannot be read, which fails the test.
#[must_use]
pub fn subscriptions(conn: &Connection) -> Vec<(String, String, FeedKind, String)> {
    let mut subscriptions: Vec<_> = feeds::list_feeds(conn, None)
        .unwrap()
        .into_iter()
        .map(|feed| {
            let info = feeds::get_feed_info(conn, feed.id).unwrap();
            (info.url, info.title, info.kind, info.folder_name)
        })
        .collect();
    subscriptions.sort_by(|a, b| a.0.cmp(&b.0));
    subscriptions
}

/// Names of the feed folders, sorted.
///
/// # Panics
///
/// If the database cannot be read, which fails the test.
#[must_use]
pub fn feed_folders(conn: &Connection) -> Vec<String> {
    folders::list_folders(conn, FolderKind::Feeds)
        .unwrap()
        .into_iter()
        .map(|folder| folder.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conn_is_migrated() {
        assert_eq!(migrations::get_version(&test_conn()).unwrap(), 2);
    }
}
