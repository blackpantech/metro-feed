//! What the tests that need entries or saved items share: those of this folder,
//! and of [`crate::saving`].

use rusqlite::Connection;

use crate::{
    feed_sync::{self, SubscribeOptions},
    models::{EntryId, FeedKind, SavedItemId},
    parse::FetchedEntry,
    store::{
        entries,
        saved::{self, NewSavedItem},
    },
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

/// Save a link to the default folder, without a copy. In an empty database, the
/// items are s1, s2…
pub(crate) fn save_item(
    conn: &mut Connection,
    url: &str,
    title: &str,
    source_entry_id: Option<EntryId>,
) -> SavedItemId {
    let tx = conn.transaction().unwrap();
    let item = NewSavedItem {
        link: &saved::normalize_saved_url(url).unwrap(),
        title,
        folder_id: None,
        source_entry_id,
        saved_at: 1_767_225_600,
    };
    let id = saved::insert_item(&tx, &item).unwrap();
    tx.commit().unwrap();
    id
}

/// Tell whether a saved item is stored as read.
pub(crate) fn is_item_read(conn: &Connection, id: SavedItemId) -> bool {
    saved::get_item(conn, id).unwrap().item.is_read
}
