//! What the tests that need entries share: those of this folder, and of
//! [`crate::saving`].

use rusqlite::Connection;

use crate::{
    feed_sync::{self, SubscribeOptions},
    models::{EntryId, FeedKind},
    parse::FetchedEntry,
    store::entries,
    test_utils,
};

/// Subscribe to a feed titled "Blog" that has these entries. In an empty
/// database, it is f1 and its entries are e1, e2… They are stored by the code
/// that stores every fetched entry.
pub(crate) fn subscribe(conn: &mut Connection, site_url: &str, entries: &[FetchedEntry]) {
    let fetcher = test_utils::url_fetcher(|_| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            Some("Blog"),
            Some(site_url),
            entries.to_vec(),
        ))
    });
    feed_sync::subscribe_feed(
        conn,
        &fetcher,
        "https://example.com/feed.xml",
        &SubscribeOptions::default(),
    )
    .unwrap();
}

/// Tell whether an entry is stored as read.
pub(crate) fn is_read(conn: &Connection, id: u64) -> bool {
    entries::get_entry(conn, EntryId::new(id))
        .unwrap()
        .is_read()
}
