//! The offline copies of articles, and how long they are kept.
//!
//! A copy is the cleaned HTML of an article, with the title and the author that
//! its page gave, and the date it was made. It is always the article of the
//! page: the text that a feed provides is never stored as a copy. A saved item
//! and a feed entry have their copies in tables of their own, because they do
//! not live as long:
//!
//! - **The copy of an entry** lives as long as the entry. Pruning the entry, or
//!   removing its feed, removes the copy by cascade, and nothing else does.
//! - **The copy of a saved item** follows the expiry rule below. Removing the
//!   item removes it too. When it comes from an entry (`copy_entry_to_item`) it
//!   is a second copy, which stays after the entry is pruned.
//!
//! A copy belongs to an item or an entry that exists. Both can be removed while
//! their page is requested, since no lock is held then: storing a copy for one
//! that is gone does nothing.
//!
//! # Expiry of the copies of saved items
//!
//! A copy expires [`DEFAULT_CACHE_TTL_DAYS`] days after its `expires_from`,
//! which only depends on the state of the item:
//!
//! | Item after the write | `expires_from` |
//! |---|---|
//! | Unread, or archived | `NULL`: the copy never expires |
//! | Read and not archived, `expires_from` is `NULL` | now |
//! | Read and not archived, `expires_from` is set | unchanged |
//!
//! `update_expiry` is this table, and the only code that sets the column. Every
//! write that changes whether an item is read or archived, or that stores a
//! copy, runs it in its own transaction. As the rule looks at the state and not
//! at what happened, these need no case of their own:
//!
//! - Reading an item again, or replacing its copy, does not restart the delay.
//! - Marking an item unread, or archiving it, stops the delay. The next
//!   reading, or the unarchiving of a read item, starts a full one.
//! - A copy added to an item that is already read gets a full delay.
//!
//! The column holds the start of the delay rather than its end, so that another
//! duration also applies to the copies that exist.
//!
//! `expire_before` deletes the copies whose delay started strictly before a
//! cutoff, so one that is exactly [`DEFAULT_CACHE_TTL_DAYS`] days old is kept.
//! It never removes an item.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::{
    MetroError,
    db::rows,
    models::{EntryId, SavedItemId},
    store::prune,
};

/// How many days the copy of a saved item is kept once the item is read.
pub const DEFAULT_CACHE_TTL_DAYS: u32 = 90;

/// An article to store as a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NewCopy<'a> {
    /// Title given by the page. Never blank.
    pub(crate) title: Option<&'a str>,
    /// Author named by the page. Never blank.
    pub(crate) author: Option<&'a str>,
    /// The article alone, as HTML that shows some text.
    pub(crate) html: &'a str,
}

/// A copy as it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredCopy {
    /// Title given by the page. Never blank.
    pub(crate) title: Option<String>,
    /// Author named by the page. Never blank.
    pub(crate) author: Option<String>,
    /// The article alone, as HTML.
    pub(crate) html: String,
    /// When the page was fetched, in Unix seconds.
    pub(crate) fetched_at: u64,
}

/// Store the copy of a saved item, made `now` (Unix seconds), inside the
/// caller's write transaction.
///
/// It replaces the copy that the item already has, and applies the expiry rule
/// (see the [module documentation](self)). Nothing is stored if the item no
/// longer exists.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the saving and the reading of links")
)]
pub(crate) fn store_item_copy(
    tx: &Transaction<'_>,
    id: SavedItemId,
    copy: &NewCopy<'_>,
    now: i64,
) -> Result<(), MetroError> {
    tx.execute(
        "INSERT INTO saved_content (saved_item_id, title, author, html, fetched_at) \
         SELECT id, ?2, ?3, ?4, ?5 FROM saved_items WHERE id = ?1 \
         ON CONFLICT (saved_item_id) DO UPDATE SET title = excluded.title, \
         author = excluded.author, html = excluded.html, fetched_at = excluded.fetched_at",
        params![id.inner(), copy.title, copy.author, copy.html, now],
    )?;
    update_expiry(tx, &[id], now)
}

/// Store the copy of an entry, made `now` (Unix seconds), inside the caller's
/// write transaction.
///
/// It replaces the copy that the entry already has. Nothing is stored if the
/// entry no longer exists.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database operation fails.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the reading of entries")
)]
pub(crate) fn store_entry_copy(
    tx: &Transaction<'_>,
    id: EntryId,
    copy: &NewCopy<'_>,
    now: i64,
) -> Result<(), MetroError> {
    tx.execute(
        "INSERT INTO entry_content (entry_id, title, author, html, fetched_at) \
         SELECT id, ?2, ?3, ?4, ?5 FROM entries WHERE id = ?1 \
         ON CONFLICT (entry_id) DO UPDATE SET title = excluded.title, \
         author = excluded.author, html = excluded.html, fetched_at = excluded.fetched_at",
        params![id.inner(), copy.title, copy.author, copy.html, now],
    )?;
    Ok(())
}

/// Give a saved item the copy of an entry, with its date, inside the caller's
/// write transaction. The two copies are independent from then on.
///
/// A copy that the item already has is kept. `now` (Unix seconds) only serves
/// the expiry rule (see the [module documentation](self)).
///
/// Returns whether the item received the copy. It does not when the entry has
/// none, or when the item already has one.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the saving of entries")
)]
pub(crate) fn copy_entry_to_item(
    tx: &Transaction<'_>,
    entry_id: EntryId,
    item_id: SavedItemId,
    now: i64,
) -> Result<bool, MetroError> {
    let copied = tx.execute(
        "INSERT INTO saved_content (saved_item_id, title, author, html, fetched_at) \
         SELECT s.id, c.title, c.author, c.html, c.fetched_at \
         FROM saved_items AS s, entry_content AS c WHERE s.id = ?1 AND c.entry_id = ?2 \
         ON CONFLICT (saved_item_id) DO NOTHING",
        params![item_id.inner(), entry_id.inner()],
    )?;
    update_expiry(tx, &[item_id], now)?;
    Ok(copied > 0)
}

/// Load the copy of a saved item, if it has one.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database query fails or the stored
/// row is invalid.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the reading of saved items")
)]
pub(crate) fn load_item_copy(
    conn: &Connection,
    id: SavedItemId,
) -> Result<Option<StoredCopy>, MetroError> {
    query_copy(
        conn,
        "SELECT title, author, html, fetched_at FROM saved_content WHERE saved_item_id = ?1",
        id.inner(),
    )
}

/// Load the copy of an entry, if it has one.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database query fails or the stored
/// row is invalid.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the reading of entries")
)]
pub(crate) fn load_entry_copy(
    conn: &Connection,
    id: EntryId,
) -> Result<Option<StoredCopy>, MetroError> {
    query_copy(
        conn,
        "SELECT title, author, html, fetched_at FROM entry_content WHERE entry_id = ?1",
        id.inner(),
    )
}

/// Apply the expiry rule to the copies of these items, inside the transaction
/// that changed them. `now` is in Unix seconds.
///
/// The [module documentation](self) gives the rule and says who must call this.
/// An item without a copy is left alone, and an ID can be repeated.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails.
pub(super) fn update_expiry(
    tx: &Transaction<'_>,
    ids: &[SavedItemId],
    now: i64,
) -> Result<(), MetroError> {
    let mut statement = tx.prepare(
        "UPDATE saved_content SET expires_from = CASE \
             WHEN s.is_read AND NOT s.is_archived THEN COALESCE(expires_from, ?1) \
         END \
         FROM saved_items AS s WHERE s.id = saved_item_id AND saved_item_id = ?2",
    )?;
    for id in ids {
        statement.execute(params![now, id.inner()])?;
    }
    Ok(())
}

/// The cutoff of [`expire_before`] at `now`, both in Unix seconds.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the refresh of feeds")
)]
pub(crate) fn expiry_cutoff(now: i64) -> i64 {
    prune::days_before(DEFAULT_CACHE_TTL_DAYS, now)
}

/// Delete the copies of saved items whose delay started strictly before
/// `cutoff`, which [`expiry_cutoff`] gives. The items are kept.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "used by the refresh of feeds")
)]
pub(crate) fn expire_before(conn: &mut Connection, cutoff: i64) -> Result<(), MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A comparison with NULL is never true: these copies do not expire.
    tx.execute(
        "DELETE FROM saved_content WHERE expires_from < ?1",
        params![cutoff],
    )?;
    tx.commit()?;
    Ok(())
}

/// Run `sql`, which selects the columns of a [`StoredCopy`] by a row ID.
fn query_copy(conn: &Connection, sql: &str, row_id: u64) -> Result<Option<StoredCopy>, MetroError> {
    conn.query_row(sql, params![row_id], |row| Ok(copy_from_row(row)))
        .optional()?
        .transpose()
}

/// Convert one row of [`query_copy`], rejecting an invalid stored date.
fn copy_from_row(row: &Row<'_>) -> Result<StoredCopy, MetroError> {
    Ok(StoredCopy {
        title: row.get(0)?,
        author: row.get(1)?,
        html: row.get(2)?,
        fetched_at: rows::required_timestamp_from_row(row.get(3)?)?,
    })
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::{
        db::clock,
        models::{FolderId, FolderKind},
        store::{
            entries::ReadState,
            feeds, folders,
            saved::{self, ItemSelection},
        },
        test_utils,
    };

    /// Synthetic "now": 2026-03-01T00:00:00Z.
    const NOW: i64 = 1_772_323_200;
    const DAY: i64 = 86_400;
    /// A start of the delay that no test gets from the clock.
    const EARLIER: i64 = 1_000;

    const COPY: NewCopy<'static> = NewCopy {
        title: Some("Page title"),
        author: Some("Ada"),
        html: "<p>First text.</p>",
    };
    const EDITED: NewCopy<'static> = NewCopy {
        title: None,
        author: Some("Grace"),
        html: "<p>Edited text.</p>",
    };

    /// `copy` as it is stored when it is made at `fetched_at`.
    fn stored(copy: NewCopy<'_>, fetched_at: i64) -> StoredCopy {
        StoredCopy {
            title: copy.title.map(str::to_owned),
            author: copy.author.map(str::to_owned),
            html: copy.html.to_owned(),
            fetched_at: u64::try_from(fetched_at).unwrap(),
        }
    }

    /// The saved folder "Later", created on first use.
    fn later(conn: &mut Connection) -> FolderId {
        folders::create_folder(conn, "Later", FolderKind::Saved).unwrap()
    }

    /// An unread item without a copy, in the folder "Later".
    fn new_item(conn: &mut Connection) -> SavedItemId {
        let folder_id = later(conn);
        test_utils::insert_saved_item(conn, folder_id, false);
        rows::saved_item_id_from_row_id(conn.last_insert_rowid()).unwrap()
    }

    /// An unread item with a copy made at [`NOW`].
    fn new_item_with_copy(conn: &mut Connection) -> SavedItemId {
        let id = new_item(conn);
        store_for_item(conn, id, COPY, NOW);
        id
    }

    /// An item with a copy, read since [`EARLIER`].
    fn read_item(conn: &mut Connection) -> SavedItemId {
        let id = new_item_with_copy(conn);
        mark(conn, id, ReadState::Read);
        set_expires_from(conn, id, EARLIER);
        id
    }

    /// An entry without a copy, published at [`NOW`].
    fn new_entry(conn: &mut Connection) -> EntryId {
        let feed_id = feeds::add_feed(conn, "https://example.com/feed.xml", None, None)
            .unwrap()
            .id;
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, published) \
             VALUES (?1, 'g', 'https://example.com/post', 'Entry title', ?2)",
            params![feed_id.inner(), NOW],
        )
        .unwrap();
        rows::entry_id_from_row_id(conn.last_insert_rowid()).unwrap()
    }

    fn store_for_item(conn: &mut Connection, id: SavedItemId, copy: NewCopy<'_>, now: i64) {
        let tx = conn.transaction().unwrap();
        store_item_copy(&tx, id, &copy, now).unwrap();
        tx.commit().unwrap();
    }

    fn store_for_entry(conn: &mut Connection, id: EntryId, copy: NewCopy<'_>, now: i64) {
        let tx = conn.transaction().unwrap();
        store_entry_copy(&tx, id, &copy, now).unwrap();
        tx.commit().unwrap();
    }

    fn give_to_item(conn: &mut Connection, entry_id: EntryId, id: SavedItemId, now: i64) -> bool {
        let tx = conn.transaction().unwrap();
        let copied = copy_entry_to_item(&tx, entry_id, id, now).unwrap();
        tx.commit().unwrap();
        copied
    }

    fn mark(conn: &mut Connection, id: SavedItemId, state: ReadState) {
        saved::mark(conn, ItemSelection::Ids(&[id]), state).unwrap();
    }

    /// When the delay of the copy of an item started. The item must have one.
    fn expires_from(conn: &Connection, id: SavedItemId) -> Option<i64> {
        conn.query_row(
            "SELECT expires_from FROM saved_content WHERE saved_item_id = ?1",
            params![id.inner()],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn set_expires_from(conn: &Connection, id: SavedItemId, expires_from: i64) {
        conn.execute(
            "UPDATE saved_content SET expires_from = ?1 WHERE saved_item_id = ?2",
            params![expires_from, id.inner()],
        )
        .unwrap();
    }

    /// Run `change`, which must start the delay of the copy of `id` at the time
    /// it runs.
    fn assert_starts_the_delay(
        conn: &mut Connection,
        id: SavedItemId,
        change: impl FnOnce(&mut Connection),
    ) {
        let before = clock::now_unix();
        change(conn);
        let started = expires_from(conn, id);
        assert!(
            started.is_some_and(|date| (before..=clock::now_unix()).contains(&date)),
            "{started:?}"
        );
    }

    #[test]
    fn test_first_reading_starts_the_delay_and_the_second_changes_nothing() {
        let mut conn = test_utils::test_conn();
        let id = new_item_with_copy(&mut conn);
        assert_eq!(expires_from(&conn, id), None);

        assert_starts_the_delay(&mut conn, id, |conn| mark(conn, id, ReadState::Read));

        set_expires_from(&conn, id, EARLIER);
        mark(&mut conn, id, ReadState::Read);
        assert_eq!(expires_from(&conn, id), Some(EARLIER));
    }

    #[test]
    fn test_marking_unread_stops_the_delay_and_the_next_reading_starts_a_full_one() {
        let mut conn = test_utils::test_conn();
        let id = read_item(&mut conn);

        mark(&mut conn, id, ReadState::Unread);
        assert_eq!(expires_from(&conn, id), None);
        assert_starts_the_delay(&mut conn, id, |conn| mark(conn, id, ReadState::Read));
    }

    #[test]
    fn test_marking_a_folder_applies_the_rule_to_each_item() {
        let mut conn = test_utils::test_conn();
        let folder_id = later(&mut conn);
        let queued = new_item_with_copy(&mut conn);
        let archived = new_item_with_copy(&mut conn);
        let already_read = read_item(&mut conn);
        saved::archive_items(&mut conn, &[archived]).unwrap();
        let folder = ItemSelection::Folder(folder_id);

        assert_starts_the_delay(&mut conn, queued, |conn| {
            assert_eq!(saved::mark(conn, folder, ReadState::Read).unwrap(), 2);
        });
        assert_eq!(expires_from(&conn, archived), None);
        assert_eq!(expires_from(&conn, already_read), Some(EARLIER));

        assert_eq!(
            saved::mark(&mut conn, folder, ReadState::Unread).unwrap(),
            3
        );
        for id in [queued, archived, already_read] {
            assert_eq!(expires_from(&conn, id), None, "{id}");
        }
    }

    #[test]
    fn test_marking_with_entries_applies_the_rule() {
        let mut conn = test_utils::test_conn();
        let entry_id = new_entry(&mut conn);
        let id = new_item_with_copy(&mut conn);

        assert_starts_the_delay(&mut conn, id, |conn| {
            saved::mark_entries_and_items(conn, &[entry_id], &[id], ReadState::Read).unwrap();
        });
        saved::mark_entries_and_items(&mut conn, &[entry_id], &[id], ReadState::Unread).unwrap();
        assert_eq!(expires_from(&conn, id), None);
    }

    #[test]
    fn test_archiving_stops_the_delay_and_unarchiving_a_read_item_starts_a_full_one() {
        let mut conn = test_utils::test_conn();
        let id = read_item(&mut conn);

        saved::archive_items(&mut conn, &[id]).unwrap();
        assert_eq!(expires_from(&conn, id), None);
        assert_starts_the_delay(&mut conn, id, |conn| {
            saved::unarchive_items(conn, &[id]).unwrap();
        });

        // The item is not archived any more: doing it again changes nothing.
        set_expires_from(&conn, id, EARLIER);
        saved::unarchive_items(&mut conn, &[id]).unwrap();
        assert_eq!(expires_from(&conn, id), Some(EARLIER));
    }

    #[test]
    fn test_unread_item_has_no_delay_archived_or_not() {
        let mut conn = test_utils::test_conn();
        let id = new_item_with_copy(&mut conn);

        saved::archive_items(&mut conn, &[id]).unwrap();
        assert_eq!(expires_from(&conn, id), None);
        saved::unarchive_items(&mut conn, &[id]).unwrap();
        assert_eq!(expires_from(&conn, id), None);
    }

    #[test]
    fn test_moving_an_item_leaves_its_delay_alone() {
        let mut conn = test_utils::test_conn();
        let id = read_item(&mut conn);
        let other = folders::create_folder(&mut conn, "Other", FolderKind::Saved).unwrap();

        saved::move_items(&mut conn, &[id], other).unwrap();
        assert_eq!(expires_from(&conn, id), Some(EARLIER));
    }

    #[test]
    fn test_copy_added_to_an_item_follows_its_state() {
        let mut conn = test_utils::test_conn();
        let unread = new_item(&mut conn);
        let read = new_item(&mut conn);
        let archived = new_item(&mut conn);
        for id in [read, archived] {
            mark(&mut conn, id, ReadState::Read);
        }
        saved::archive_items(&mut conn, &[archived]).unwrap();

        for id in [unread, read, archived] {
            assert_eq!(load_item_copy(&conn, id).unwrap(), None);
            store_for_item(&mut conn, id, COPY, NOW);
            assert_eq!(
                load_item_copy(&conn, id).unwrap(),
                Some(stored(COPY, NOW)),
                "{id}"
            );
        }
        assert_eq!(expires_from(&conn, unread), None);
        assert_eq!(expires_from(&conn, read), Some(NOW));
        assert_eq!(expires_from(&conn, archived), None);
    }

    #[test]
    fn test_replacing_a_copy_does_not_restart_the_delay() {
        let mut conn = test_utils::test_conn();
        let id = read_item(&mut conn);
        let other = new_item_with_copy(&mut conn);

        store_for_item(&mut conn, id, EDITED, NOW + DAY);
        // A title that the page no longer gives is removed too.
        assert_eq!(
            load_item_copy(&conn, id).unwrap(),
            Some(stored(EDITED, NOW + DAY))
        );
        assert_eq!(expires_from(&conn, id), Some(EARLIER));
        assert_eq!(
            load_item_copy(&conn, other).unwrap(),
            Some(stored(COPY, NOW))
        );
    }

    #[test]
    fn test_nothing_is_stored_for_an_item_that_no_longer_exists() {
        let mut conn = test_utils::test_conn();
        let entry_id = new_entry(&mut conn);
        store_for_entry(&mut conn, entry_id, COPY, NOW);
        let id = new_item(&mut conn);
        saved::remove_items(&mut conn, &[id]).unwrap();

        store_for_item(&mut conn, id, COPY, NOW);
        assert!(!give_to_item(&mut conn, entry_id, id, NOW));
        assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
    }

    #[test]
    fn test_copy_expires_after_ninety_days_and_the_item_stays() {
        let mut conn = test_utils::test_conn();
        let on_time = read_item(&mut conn);
        let too_old = read_item(&mut conn);
        set_expires_from(&conn, on_time, NOW - 90 * DAY);
        set_expires_from(&conn, too_old, NOW - 90 * DAY - 1);

        expire_before(&mut conn, expiry_cutoff(NOW)).unwrap();
        let cached = |id| saved::get_item(&conn, id).unwrap().cached;
        assert!(cached(on_time));
        assert!(!cached(too_old));
    }

    #[test]
    fn test_unread_and_archived_copies_never_expire() {
        let mut conn = test_utils::test_conn();
        let unread = new_item_with_copy(&mut conn);
        let archived = read_item(&mut conn);
        saved::archive_items(&mut conn, &[archived]).unwrap();

        expire_before(&mut conn, i64::MAX).unwrap();
        for id in [unread, archived] {
            assert_eq!(
                load_item_copy(&conn, id).unwrap(),
                Some(stored(COPY, NOW)),
                "{id}"
            );
        }
    }

    #[test]
    fn test_copy_of_an_entry_is_stored_and_replaced() {
        let mut conn = test_utils::test_conn();
        let id = new_entry(&mut conn);
        assert_eq!(load_entry_copy(&conn, id).unwrap(), None);

        store_for_entry(&mut conn, id, COPY, NOW);
        assert_eq!(load_entry_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));

        store_for_entry(&mut conn, id, EDITED, NOW + DAY);
        assert_eq!(
            load_entry_copy(&conn, id).unwrap(),
            Some(stored(EDITED, NOW + DAY))
        );
    }

    #[test]
    fn test_nothing_is_stored_for_an_entry_that_no_longer_exists() {
        let mut conn = test_utils::test_conn();
        let id = new_entry(&mut conn);
        assert_eq!(prune::prune_before(&mut conn, NOW + 1).unwrap(), 1);

        store_for_entry(&mut conn, id, COPY, NOW);
        assert_eq!(test_utils::row_count(&conn, "entry_content"), 0);
    }

    #[test]
    fn test_copy_of_an_entry_never_expires() {
        let mut conn = test_utils::test_conn();
        let id = new_entry(&mut conn);
        store_for_entry(&mut conn, id, COPY, NOW);

        expire_before(&mut conn, i64::MAX).unwrap();
        assert_eq!(load_entry_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));
    }

    #[test]
    fn test_item_keeps_the_copy_of_its_entry_after_the_entry() {
        let mut conn = test_utils::test_conn();
        let entry_id = new_entry(&mut conn);
        store_for_entry(&mut conn, entry_id, COPY, NOW);
        let id = new_item(&mut conn);

        // The copy keeps its own date, not the one at which it is given.
        assert!(give_to_item(&mut conn, entry_id, id, NOW + DAY));
        assert_eq!(load_item_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));
        assert_eq!(expires_from(&conn, id), None);

        // Replacing one of them leaves the other as it is.
        store_for_entry(&mut conn, entry_id, EDITED, NOW + DAY);
        assert_eq!(load_item_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));

        assert_eq!(prune::prune_before(&mut conn, NOW + 1).unwrap(), 1);
        assert_eq!(load_entry_copy(&conn, entry_id).unwrap(), None);
        assert_eq!(load_item_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));
    }

    #[test]
    fn test_copy_of_an_entry_given_to_a_read_item_starts_a_full_delay() {
        let mut conn = test_utils::test_conn();
        let entry_id = new_entry(&mut conn);
        store_for_entry(&mut conn, entry_id, COPY, NOW);
        let id = new_item(&mut conn);
        mark(&mut conn, id, ReadState::Read);

        assert!(give_to_item(&mut conn, entry_id, id, NOW + DAY));
        assert_eq!(expires_from(&conn, id), Some(NOW + DAY));
    }

    #[test]
    fn test_item_keeps_the_copy_it_already_has() {
        let mut conn = test_utils::test_conn();
        let entry_id = new_entry(&mut conn);
        let id = read_item(&mut conn);
        // The entry has no copy to give.
        assert!(!give_to_item(&mut conn, entry_id, id, NOW));

        store_for_entry(&mut conn, entry_id, EDITED, NOW);
        assert!(!give_to_item(&mut conn, entry_id, id, NOW));
        assert_eq!(load_item_copy(&conn, id).unwrap(), Some(stored(COPY, NOW)));
        assert_eq!(expires_from(&conn, id), Some(EARLIER));
    }

    #[test]
    fn test_invalid_stored_date_is_an_error() {
        let mut conn = test_utils::test_conn();
        let id = new_item_with_copy(&mut conn);
        conn.execute("UPDATE saved_content SET fetched_at = -1", [])
            .unwrap();
        let error = load_item_copy(&conn, id).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
    }
}
