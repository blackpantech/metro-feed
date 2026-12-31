//! Saved item API for Metro: the reading queue and its rules.
//!
//! A saved item is a link the user keeps to read or watch later. It has its own
//! folder and read state, and outlives the entry it was saved from.
//!
//! - `normalize_saved_url`, `find_item_by_key`, `insert_item` and
//!   `rename_item_in` are the building blocks of saving a link, which
//!   [`crate::saving`] puts together.
//! - [`get_item`] finds one item by ID, and [`list_items`] lists the queue or
//!   the archive.
//! - [`move_items`], [`archive_items`], [`unarchive_items`] and
//!   [`remove_items`] sort the queue.
//! - [`mark`] makes items read or unread, and [`mark_entries_and_items`] marks
//!   feed entries with them.
//!
//! # Duplicates
//!
//! Two links are the same item when their *keys* are equal. The key is the
//! generic normalization of the URL ([`url::normalize_url`]), and for a video
//! the one canonical URL of that video. The key only finds duplicates: the item
//! keeps the URL as it was given, which is the one to open, so the start time
//! of a video still applies.
//!
//! Saving a link takes two steps, a lookup and an insertion. A page can be
//! requested in between, with no lock held, so another process can save the
//! same link meanwhile. The caller therefore looks the key up again in the
//! transaction that inserts, and handles what it finds like any duplicate. The
//! schema refuses a second row with the same key in any case.
//!
//! # Folders
//!
//! An item is in exactly one folder of kind [`FolderKind::Saved`]. Without an
//! explicit folder it goes to the default one, `Saved`, created in the
//! transaction of the insertion. A feed folder is refused.
//!
//! # Operations on several items
//!
//! Moving, archiving, unarchiving, removing and marking take a list of IDs and
//! run in one `IMMEDIATE` transaction:
//!
//! - **All or nothing**: if one ID is unknown, the error names it and nothing
//!   changes.
//! - **Repeated IDs count once.**
//! - **Doing it again succeeds**: an item that is already archived, or already
//!   in the folder, is no error. Only a removal cannot be repeated, since the
//!   item is then unknown.
//!
//! All but marking return the items as [`SavedItemInfo`], one per distinct ID
//! in argument order, so that frontends can report them without a second, racy
//! read. Marking returns the number of changes, as for entries.
//!
//! The ID of a removed item is never given to another one.
//!
//! # Copies
//!
//! Whether an item is read or archived decides how long its offline copy is
//! kept. Every operation that changes one of the two applies the expiry rule of
//! [`crate::store::content`] in the same transaction.
//!
//! # Lists
//!
//! [`list_items`] returns either the unarchived items or the archived ones
//! ([`ItemScope`]), most recently saved first. Items saved in the same second
//! are ordered by descending ID. The limit and the title sort are those of the
//! entry lists ([`crate::store::entries`]): titles ignore case and accents, and
//! a limit keeps the most recently saved items whatever the sort. As in the
//! other lists, an ID that is not a saved folder gives an empty list.
//!
//! Reads never write: neither finding nor listing items marks them read.

use std::str::FromStr;

use rusqlite::{Connection, Params, Row, ToSql, Transaction, TransactionBehavior, params};
use serde::Serialize;

use crate::{
    MetroError,
    db::{clock, rows},
    models::{EntryId, FolderId, FolderKind, SavedItem, SavedItemId, SavedKind},
    store::{
        content,
        entries::{self, EntryLimit, EntrySelection, EntrySort, ReadState},
        feeds, folders,
    },
    url, video,
};

/// A link that can be saved, as [`normalize_saved_url`] recognized it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedLink<'a> {
    /// The URL as given, without the spaces around it.
    pub(crate) url: &'a str,
    /// The normalized URL: two links are the same item when it is equal.
    pub(crate) key: String,
    /// What the link leads to.
    pub(crate) kind: SavedKind,
}

/// A saved item with what a list shows next to it.
///
/// In JSON it is the object of its [`SavedItem`] with two more fields,
/// `folder_name` and `cached`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedItemInfo {
    /// The item.
    #[serde(flatten)]
    pub item: SavedItem,
    /// Name of the folder the item is in.
    pub folder_name: String,
    /// Whether the item has an offline copy.
    pub cached: bool,
}

/// Column values of a new item, see [`insert_item`].
#[derive(Debug)]
pub(crate) struct NewSavedItem<'a> {
    /// The link, whose key is not in the database.
    pub(crate) link: &'a SavedLink<'a>,
    /// Final title, which is not blank: the URL when no better one is known.
    pub(crate) title: &'a str,
    /// The folder asked for, or `None` for the default one.
    pub(crate) folder_id: Option<FolderId>,
    /// The entry the item is saved from.
    pub(crate) source_entry_id: Option<EntryId>,
    /// Time of saving, in Unix seconds.
    pub(crate) saved_at: i64,
}

/// Which items [`list_items`] lists, by archived state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemScope {
    /// The reading queue: the items that are not archived.
    #[default]
    Saved,
    /// The archived items.
    Archived,
}

/// Filter for [`list_items`]. The default lists the whole queue, most recently
/// saved first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemFilter {
    /// The queue or the archive.
    pub scope: ItemScope,
    /// Only list the items of this saved folder.
    pub folder: Option<FolderId>,
    /// Maximum number of items.
    pub limit: EntryLimit,
    /// Order of the items, by time of saving or by title.
    pub sort: EntrySort,
}

/// Which items [`mark`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelection<'a> {
    /// These items, which must all exist. An ID can be repeated, and an empty
    /// slice selects nothing.
    Ids(&'a [SavedItemId]),
    /// Every item of this saved folder, archived ones included.
    Folder(FolderId),
}

/// Query of every read, in the column order of [`info_from_row`]. `s` is the
/// `saved_items` table. The text of a copy is never loaded.
const SELECT_ITEMS: &str = "\
    SELECT s.id, s.url, s.title, s.kind, s.folder_id, s.is_read, s.is_archived, \
           s.saved_at, s.source_entry_id, fo.name, \
           EXISTS (SELECT 1 FROM saved_content AS c WHERE c.saved_item_id = s.id) \
    FROM saved_items AS s JOIN folders AS fo ON fo.id = s.folder_id";

/// Check a link to save, and find its key and its kind.
///
/// This is the only definition of "the same link" (see the
/// [module documentation](self)): every key that is stored or looked up comes
/// from here. Saving a playlist or a channel gives an article, since neither is
/// a video.
///
/// # Errors
///
/// Returns [`MetroError::Usage`] if `raw` is not an absolute `http(s)` URL, or
/// is one that could not be opened later.
pub(crate) fn normalize_saved_url(raw: &str) -> Result<SavedLink<'_>, MetroError> {
    let normalized = url::normalize_url(raw)?;
    // The normalization only looks at the parts of the URL. Requests and the
    // browser need the whole of it to be valid, a host without spaces for
    // example, and a link that nothing can open is not worth keeping.
    url::parse_http_url(raw)?;

    // The link as given: the normalization reads a backslash after the host as a
    // part of the host, and would put the ID of the video in lower case.
    let (key, kind) = match video::recognize(raw) {
        Some(video) => (video.canonical_url, SavedKind::Video),
        None => (normalized, SavedKind::Article),
    };
    Ok(SavedLink {
        url: raw.trim(),
        key,
        kind,
    })
}

/// Find the item that a link is already saved as, archived or not, by the key
/// that [`normalize_saved_url`] gives.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database query fails or the stored
/// row is invalid.
pub(crate) fn find_item_by_key(
    conn: &Connection,
    key: &str,
) -> Result<Option<SavedItemInfo>, MetroError> {
    query_item(conn, "s.url_key = ?1", params![key])
}

/// Insert an unread and unarchived item inside the caller's write transaction.
///
/// The caller looks the key up first, in the same transaction, and commits.
/// Without an explicit folder, the item goes to the default one, which is
/// created if needed.
///
/// The source entry can have been pruned since the caller read it. The link is
/// saved all the same, without a source entry, as if the pruning had come
/// later.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if the folder does not exist.
/// - [`MetroError::Usage`] if it is not a saved folder.
/// - [`MetroError::Generic`] if the insertion fails, which includes a link that
///   is already saved.
pub(crate) fn insert_item(
    tx: &Transaction<'_>,
    item: &NewSavedItem<'_>,
) -> Result<SavedItemId, MetroError> {
    let folder_id = folders::requested_or_default_in(tx, item.folder_id, FolderKind::Saved)?;
    folders::ensure_folder_kind(tx, folder_id, FolderKind::Saved)?;

    tx.execute(
        "INSERT INTO saved_items (url_key, url, title, kind, folder_id, saved_at, source_entry_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, (SELECT id FROM entries WHERE id = ?7))",
        params![
            item.link.key,
            item.link.url,
            item.title,
            item.link.kind.as_str(),
            folder_id.inner(),
            item.saved_at,
            item.source_entry_id.map(|id| id.inner()),
        ],
    )?;
    rows::saved_item_id_from_row_id(tx.last_insert_rowid())
}

/// Find one item by ID.
///
/// `conn` must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no item exists with the given ID.
/// - [`MetroError::Generic`] if the database query fails or the stored row is
///   invalid.
pub fn get_item(conn: &Connection, id: SavedItemId) -> Result<SavedItemInfo, MetroError> {
    query_item(conn, "s.id = ?1", params![id.inner()])?
        .ok_or_else(|| MetroError::NotFound(format!("saved item {id} not found")))
}

/// List the items of the queue or of the archive, in the order of
/// `filter.sort`.
///
/// See the [module documentation](self) for ordering, limits and unknown
/// folders. `conn` must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the limit is [`EntryLimit::AtMost`]`(0)`.
/// - [`MetroError::Generic`] if the database query fails or a stored row is
///   invalid.
pub fn list_items(
    conn: &Connection,
    filter: &ItemFilter,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    let limit = filter.limit.sql_limit()?;
    let is_archived = filter.scope == ItemScope::Archived;
    let folder_row_id = filter.folder.map(|id| id.inner());

    let mut items = query_items(
        conn,
        "s.is_archived = ?1 AND (?2 IS NULL OR s.folder_id = ?2) \
         ORDER BY s.saved_at DESC, s.id DESC LIMIT ?3",
        params![is_archived, folder_row_id, limit],
    )?;
    // Sorting here rather than in SQL makes the limit keep the items saved
    // last. The sort is stable, so titles with equal keys stay in that order.
    if filter.sort == EntrySort::Title {
        items.sort_by_cached_key(|info| entries::title_sort_key(&info.item.title));
    }
    Ok(items)
}

/// Move items to one saved folder, all or nothing.
///
/// See the [module documentation](self). The items are returned as they are
/// after the move.
///
/// # Errors
///
/// Nothing is moved in any of these cases:
///
/// - [`MetroError::NotFound`] for an unknown folder, or for the first ID (in
///   argument order) that does not exist.
/// - [`MetroError::Usage`] if the folder is not a saved folder.
/// - [`MetroError::Generic`] if a database operation fails or a stored row is
///   invalid.
pub fn move_items(
    conn: &mut Connection,
    ids: &[SavedItemId],
    folder_id: FolderId,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let moved = move_items_in(&tx, ids, folder_id)?;
    tx.commit()?;
    Ok(moved)
}

/// [`move_items`] inside the caller's write transaction. On an error, the caller
/// rolls back.
pub(crate) fn move_items_in(
    tx: &Transaction<'_>,
    ids: &[SavedItemId],
    folder_id: FolderId,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    folders::ensure_folder_kind(tx, folder_id, FolderKind::Saved)?;
    update_items(
        tx,
        ids,
        "UPDATE saved_items SET folder_id = ?1 WHERE id = ?2",
        &folder_id.inner(),
    )
}

/// Give an item the title chosen by the user, inside the caller's write
/// transaction.
///
/// `title` is already checked: it is not blank.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if the item does not exist.
/// - [`MetroError::Generic`] if a database operation fails or the stored row is
///   invalid.
pub(crate) fn rename_item_in(
    tx: &Transaction<'_>,
    id: SavedItemId,
    title: &str,
) -> Result<(), MetroError> {
    update_items(
        tx,
        &[id],
        "UPDATE saved_items SET title = ?1 WHERE id = ?2",
        &title,
    )?;
    Ok(())
}

/// Archive items, all or nothing. They keep their folder and read state.
///
/// See the [module documentation](self). The items are returned archived, with
/// whether each has a copy: only the link of the others is kept.
///
/// # Errors
///
/// Nothing is archived in any of these cases:
///
/// - [`MetroError::NotFound`] for the first ID (in argument order) that does
///   not exist.
/// - [`MetroError::Generic`] if a database operation fails or a stored row is
///   invalid.
pub fn archive_items(
    conn: &mut Connection,
    ids: &[SavedItemId],
) -> Result<Vec<SavedItemInfo>, MetroError> {
    set_archived(conn, ids, true)
}

/// Put archived items back in the queue, all or nothing. They keep their folder
/// and read state.
///
/// See the [module documentation](self). The items are returned unarchived.
///
/// # Errors
///
/// Those of [`archive_items`]. Nothing changes then.
pub fn unarchive_items(
    conn: &mut Connection,
    ids: &[SavedItemId],
) -> Result<Vec<SavedItemInfo>, MetroError> {
    set_archived(conn, ids, false)
}

/// Remove items and, by cascade, their copies, all or nothing.
///
/// The entry an item was saved from is not affected. See the
/// [module documentation](self). The items are returned as they were before
/// their removal.
///
/// # Errors
///
/// Nothing is removed in any of these cases:
///
/// - [`MetroError::NotFound`] for the first ID (in argument order) that does
///   not exist.
/// - [`MetroError::Generic`] if a database operation fails or a stored row is
///   invalid.
pub fn remove_items(
    conn: &mut Connection,
    ids: &[SavedItemId],
) -> Result<Vec<SavedItemInfo>, MetroError> {
    // Returning early drops the transaction, which rolls it back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let ids = feeds::unique_ids(ids);
    let mut removed = Vec::with_capacity(ids.len());
    for id in ids {
        removed.push(get_item(&tx, id)?);
        tx.execute("DELETE FROM saved_items WHERE id = ?1", params![id.inner()])?;
    }
    tx.commit()?;
    Ok(removed)
}

/// Mark the selected items read or unread, all or nothing.
///
/// Returns the number of items whose state changed: those that already had it
/// are not counted. The entries that the items were saved from keep their own
/// state. See the [module documentation](self).
///
/// # Errors
///
/// Nothing changes in any of these cases:
///
/// - [`MetroError::NotFound`] for the first ID (in argument order) that does
///   not exist, or for an unknown folder.
/// - [`MetroError::Usage`] if the folder is not a saved folder.
/// - [`MetroError::Generic`] if a database operation fails or a stored row is
///   invalid.
pub fn mark(
    conn: &mut Connection,
    selection: ItemSelection<'_>,
    state: ReadState,
) -> Result<usize, MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = mark_in(&tx, selection, state)?;
    tx.commit()?;
    Ok(changed)
}

/// Mark feed entries and saved items together, all or nothing: an unknown ID
/// of one kind also leaves the other kind unchanged.
///
/// Returns the number of entries and items whose state changed.
///
/// # Errors
///
/// Nothing changes in any of these cases:
///
/// - [`MetroError::NotFound`] for the first entry that does not exist, else for
///   the first such item.
/// - [`MetroError::Generic`] if a database operation fails or a stored row is
///   invalid.
pub fn mark_entries_and_items(
    conn: &mut Connection,
    entry_ids: &[EntryId],
    item_ids: &[SavedItemId],
    state: ReadState,
) -> Result<usize, MetroError> {
    // Returning early drops the transaction, which rolls back both kinds.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let entries = entries::mark_in(&tx, EntrySelection::Ids(entry_ids), state)?;
    let items = mark_in(&tx, ItemSelection::Ids(item_ids), state)?;
    tx.commit()?;
    Ok(entries + items)
}

/// [`mark`] inside the caller's write transaction. On an error, the caller
/// rolls back.
pub(crate) fn mark_in(
    tx: &Transaction<'_>,
    selection: ItemSelection<'_>,
    state: ReadState,
) -> Result<usize, MetroError> {
    // Only the rows in the other state are touched, so the items updated are
    // those that changed.
    const MARK_SQL: &str = "UPDATE saved_items SET is_read = ?1 WHERE is_read <> ?1";

    let is_read = state.is_read();
    let changed = match selection {
        ItemSelection::Ids(ids) => {
            let sql = format!("{MARK_SQL} AND id = ?2");
            let mut changed = Vec::with_capacity(ids.len());
            for id in ids {
                // An update of no row does not tell an unknown item from one
                // that already has the state.
                get_item(tx, *id)?;
                if tx.execute(&sql, params![is_read, id.inner()])? > 0 {
                    changed.push(*id);
                }
            }
            changed
        }
        ItemSelection::Folder(folder_id) => {
            folders::ensure_folder_kind(tx, folder_id, FolderKind::Saved)?;
            tx.prepare(&format!("{MARK_SQL} AND folder_id = ?2 RETURNING id"))?
                .query_and_then(params![is_read, folder_id.inner()], |row| {
                    rows::saved_item_id_from_row_id(row.get(0)?)
                })?
                .collect::<Result<Vec<_>, MetroError>>()?
        }
    };
    content::update_expiry(tx, &changed, clock::now_unix())?;
    Ok(changed.len())
}

/// Shared implementation of [`archive_items`] and [`unarchive_items`].
fn set_archived(
    conn: &mut Connection,
    ids: &[SavedItemId],
    is_archived: bool,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = update_items(
        &tx,
        ids,
        "UPDATE saved_items SET is_archived = ?1 WHERE id = ?2",
        &is_archived,
    )?;
    content::update_expiry(&tx, ids, clock::now_unix())?;
    tx.commit()?;
    Ok(changed)
}

/// Run `sql` on each distinct item, with `value` as `?1` and the ID as `?2`,
/// and return the items as they are afterwards.
///
/// # Errors
///
/// [`MetroError::NotFound`] for the first ID that does not exist. Items before
/// it are changed already: the caller rolls back.
fn update_items(
    tx: &Transaction<'_>,
    ids: &[SavedItemId],
    sql: &str,
    value: &dyn ToSql,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    let ids = feeds::unique_ids(ids);
    let mut updated = Vec::with_capacity(ids.len());
    for id in ids {
        tx.execute(sql, params![value, id.inner()])?;
        updated.push(get_item(tx, id)?);
    }
    Ok(updated)
}

/// The item that `condition` selects, if any. The condition matches at most one
/// row, on a unique column.
fn query_item(
    conn: &Connection,
    condition: &str,
    params: impl Params,
) -> Result<Option<SavedItemInfo>, MetroError> {
    Ok(query_items(conn, condition, params)?.pop())
}

/// The items that `condition` selects. It is the text after `WHERE`, which can
/// go on with an order and a limit.
fn query_items(
    conn: &Connection,
    condition: &str,
    params: impl Params,
) -> Result<Vec<SavedItemInfo>, MetroError> {
    conn.prepare(&format!("{SELECT_ITEMS} WHERE {condition}"))?
        .query_and_then(params, info_from_row)?
        .collect()
}

/// Convert one row of [`SELECT_ITEMS`], rejecting invalid stored values.
fn info_from_row(row: &Row<'_>) -> Result<SavedItemInfo, MetroError> {
    let kind_text: String = row.get(3)?;
    let kind = SavedKind::from_str(&kind_text).map_err(|_| {
        MetroError::Generic(format!(
            "invalid saved item kind {kind_text:?} stored in database"
        ))
    })?;
    let source_entry_id: Option<i64> = row.get(8)?;
    Ok(SavedItemInfo {
        item: SavedItem {
            id: rows::saved_item_id_from_row_id(row.get(0)?)?,
            url: row.get(1)?,
            title: row.get(2)?,
            kind,
            folder_id: rows::folder_id_from_row_id(row.get(4)?)?,
            is_read: row.get(5)?,
            is_archived: row.get(6)?,
            saved_at: rows::required_timestamp_from_row(row.get(7)?)?,
            source_entry_id: source_entry_id
                .map(rows::entry_id_from_row_id)
                .transpose()?,
        },
        folder_name: row.get(9)?,
        cached: row.get(10)?,
    })
}

#[cfg(test)]
mod link_tests {
    use super::*;

    fn key(raw: &str) -> String {
        normalize_saved_url(raw).unwrap().key
    }

    #[test]
    fn test_article_keeps_its_url_and_gets_a_normalized_key() {
        assert_eq!(
            normalize_saved_url(" https://EXAMPLE.com/post/?utm_source=rss&id=1#top ").unwrap(),
            SavedLink {
                url: "https://EXAMPLE.com/post/?utm_source=rss&id=1#top",
                key: "https://example.com/post?id=1".to_string(),
                kind: SavedKind::Article,
            }
        );
    }

    #[test]
    fn test_forms_of_a_video_share_a_key_and_keep_their_url() {
        let url = "https://www.youtube.com/watch?v=abcdefghijk&t=120";
        assert_eq!(
            normalize_saved_url(url).unwrap(),
            SavedLink {
                url,
                key: "https://www.youtube.com/watch?v=abcdefghijk".to_string(),
                kind: SavedKind::Video,
            }
        );
        for link in [
            "https://youtu.be/abcdefghijk",
            "http://m.youtube.com/shorts/abcdefghijk/",
            "https://www.youtube.com/live/abcdefghijk?utm_source=rss",
            "https://www.youtube.com/embed/abcdefghijk#t=3",
        ] {
            assert_eq!(key(link), key(url), "{link:?}");
        }
    }

    /// Browsers read a backslash as a slash.
    #[test]
    fn test_video_link_with_a_backslash_keeps_the_case_of_its_id() {
        assert_eq!(
            key(r"https://youtu.be\ABCdefGHIjk"),
            "https://www.youtube.com/watch?v=ABCdefGHIjk"
        );
    }

    #[test]
    fn test_pages_that_are_not_a_video_are_articles() {
        for link in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@name",
            "https://en.wikipedia.org/wiki/Currency",
        ] {
            let saved = normalize_saved_url(link).unwrap();
            assert_eq!(saved.kind, SavedKind::Article, "{link:?}");
            assert_eq!(saved.key, link);
        }
    }

    #[test]
    fn test_different_links_have_different_keys() {
        // Redirects are not followed, so the scheme and the host count.
        let links = [
            "https://example.com/post",
            "http://example.com/post",
            "https://www.example.com/post",
            "https://example.com/Post",
            "https://example.com/post?page=2",
        ];
        let mut keys: Vec<_> = links.into_iter().map(key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), links.len(), "{keys:?}");
    }

    #[test]
    fn test_other_links_are_usage_errors() {
        for link in [
            "",
            "ftp://example.com/file",
            "not a url",
            "example.com/post",
            // Its parts are there, but nothing can open it.
            "https://exa mple.com/post",
        ] {
            let error = normalize_saved_url(link).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{link:?}: {error:?}");
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        db,
        store::prune,
        test_utils::{self, TempPath},
    };

    const LINK: &str = "https://example.com/post";

    /// Save a link in a transaction of its own.
    fn save_as(
        conn: &mut Connection,
        url: &str,
        title: &str,
        folder_id: Option<FolderId>,
        saved_at: i64,
    ) -> Result<SavedItemId, MetroError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = insert_item(
            &tx,
            &NewSavedItem {
                link: &normalize_saved_url(url)?,
                title,
                folder_id,
                source_entry_id: None,
                saved_at,
            },
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Save `https://example.com/<title>`.
    fn save(
        conn: &mut Connection,
        title: &str,
        folder_id: Option<FolderId>,
        saved_at: i64,
    ) -> SavedItemId {
        let url = format!("https://example.com/{title}");
        save_as(conn, &url, title, folder_id, saved_at).unwrap()
    }

    /// Save an entry, as an item titled `From entry`.
    fn save_entry(conn: &mut Connection, entry_id: EntryId) -> SavedItemId {
        let link = normalize_saved_url(LINK).unwrap();
        let tx = conn.transaction().unwrap();
        let item = NewSavedItem {
            link: &link,
            title: "From entry",
            folder_id: None,
            source_entry_id: Some(entry_id),
            saved_at: 1,
        };
        let id = insert_item(&tx, &item).unwrap();
        tx.commit().unwrap();
        id
    }

    fn saved_folder(conn: &mut Connection, name: &str) -> FolderId {
        folders::create_folder(conn, name, FolderKind::Saved).unwrap()
    }

    fn feed_folder(conn: &mut Connection, name: &str) -> FolderId {
        folders::create_folder(conn, name, FolderKind::Feeds).unwrap()
    }

    /// Insert an unread entry published at `published` in a feed of its own.
    fn insert_entry(conn: &mut Connection, guid: &str, published: i64) -> EntryId {
        let url = format!("https://{guid}.example.com/feed.xml");
        let feed_id = feeds::add_feed(conn, &url, None, None).unwrap().id;
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, published) VALUES (?1, ?2, ?3, ?2, ?4)",
            params![feed_id.inner(), guid, LINK, published],
        )
        .unwrap();
        rows::entry_id_from_row_id(conn.last_insert_rowid()).unwrap()
    }

    fn insert_copy(conn: &Connection, id: SavedItemId) {
        conn.execute(
            "INSERT INTO saved_content (saved_item_id, html, fetched_at) VALUES (?1, '<p>', 1)",
            params![id.inner()],
        )
        .unwrap();
    }

    fn item(conn: &Connection, id: SavedItemId) -> SavedItem {
        get_item(conn, id).unwrap().item
    }

    fn entry_is_read(conn: &Connection, id: EntryId) -> bool {
        entries::get_entry(conn, id).unwrap().is_read()
    }

    fn list(conn: &Connection, filter: ItemFilter) -> Vec<String> {
        list_items(conn, &filter)
            .unwrap()
            .into_iter()
            .map(|info| info.item.title)
            .collect()
    }

    fn archived() -> ItemFilter {
        ItemFilter {
            scope: ItemScope::Archived,
            ..ItemFilter::default()
        }
    }

    fn by_title() -> ItemFilter {
        ItemFilter {
            sort: EntrySort::Title,
            ..ItemFilter::default()
        }
    }

    /// Check that an operation on `ids`, the last of which is unknown, is
    /// refused with an error naming it.
    fn assert_names_unknown<T>(result: Result<T, MetroError>, id: &str) {
        match result {
            Err(MetroError::NotFound(message)) => assert!(message.contains(id), "{message}"),
            Err(error) => panic!("expected a not-found error, got {error:?}"),
            Ok(_) => panic!("expected a not-found error naming {id}"),
        }
    }

    #[test]
    fn test_new_item_is_unread_in_the_default_folder() {
        let mut conn = test_utils::test_conn();
        let url = "https://youtu.be/abcdefghijk?t=120";
        let id = save_as(&mut conn, url, "A video", None, 1_700_000_000).unwrap();

        let saved = folders::find_folder(&conn, "Saved", FolderKind::Saved).unwrap();
        assert_eq!(
            get_item(&conn, id).unwrap(),
            SavedItemInfo {
                item: SavedItem {
                    id,
                    url: url.to_string(),
                    title: "A video".to_string(),
                    kind: SavedKind::Video,
                    folder_id: saved.id(),
                    is_read: false,
                    is_archived: false,
                    saved_at: 1_700_000_000,
                    source_entry_id: None,
                },
                folder_name: "Saved".to_string(),
                cached: false,
            }
        );
    }

    #[test]
    fn test_item_goes_to_the_folder_asked_for() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        let id = save(&mut conn, "a", Some(later), 1);
        assert_eq!(get_item(&conn, id).unwrap().folder_name, "Later");
        // The default folder is only created when it is needed.
        let names: Vec<_> = folders::list_folders(&conn, FolderKind::Saved)
            .unwrap()
            .into_iter()
            .map(|folder| folder.name)
            .collect();
        assert_eq!(names, ["Later"]);
    }

    #[test]
    fn test_item_is_refused_in_a_feed_folder_or_an_unknown_one() {
        let mut conn = test_utils::test_conn();
        let tech = feed_folder(&mut conn, "Tech");
        let error = save_as(&mut conn, LINK, "a", Some(tech), 1).unwrap_err();
        assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
        assert!(
            error
                .to_string()
                .contains("saved items must belong to a saved folder"),
            "{error}"
        );

        let error = save_as(&mut conn, LINK, "a", Some(FolderId::new(99)), 1).unwrap_err();
        assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
        assert_eq!(test_utils::row_count(&conn, "saved_items"), 0);
    }

    #[test]
    fn test_duplicates_are_found_by_key() {
        let mut conn = test_utils::test_conn();
        let article = save_as(&mut conn, LINK, "Article", None, 1).unwrap();
        let video_url = "https://www.youtube.com/watch?v=abcdefghijk&t=120";
        let video = save_as(&mut conn, video_url, "Video", None, 1).unwrap();
        archive_items(&mut conn, &[video]).unwrap();

        let find = |url| {
            let link = normalize_saved_url(url).unwrap();
            find_item_by_key(&conn, &link.key).unwrap()
        };
        let found = find("https://EXAMPLE.com/post/?utm_source=rss#top").unwrap();
        assert_eq!(found, get_item(&conn, article).unwrap());
        // An archived item is found too, as it is.
        let found = find("https://youtu.be/abcdefghijk").unwrap().item;
        assert_eq!((found.id, found.is_archived), (video, true));
        assert_eq!(found.url, video_url);

        assert_eq!(find("https://example.com/other"), None);
    }

    #[test]
    fn test_link_saved_by_another_connection_is_a_duplicate() {
        let path = TempPath::new();
        let mut first = db::open_migrated(path.path()).unwrap();
        let mut second = db::open_migrated(path.path()).unwrap();
        let link = normalize_saved_url(LINK).unwrap();

        // Both processes look the link up before their request.
        assert_eq!(find_item_by_key(&first, &link.key).unwrap(), None);
        assert_eq!(find_item_by_key(&second, &link.key).unwrap(), None);
        let id = save_as(&mut second, LINK, "Second", None, 1).unwrap();

        // The first one sees the item in its write transaction.
        let tx = first
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let found = find_item_by_key(&tx, &link.key).unwrap().unwrap();
        assert_eq!((found.item.id, found.item.title.as_str()), (id, "Second"));
        drop(tx);

        // Without that lookup, the insertion fails and nothing is stored twice.
        let error = save_as(&mut first, LINK, "First", None, 1).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert_eq!(test_utils::row_count(&first, "saved_items"), 1);
    }

    #[test]
    fn test_item_outlives_its_source_entry() {
        let mut conn = test_utils::test_conn();
        let entry_id = insert_entry(&mut conn, "g", 100);
        let id = save_entry(&mut conn, entry_id);
        let before = item(&conn, id);
        assert_eq!(before.source_entry_id, Some(entry_id));

        assert_eq!(prune::prune_before(&mut conn, 200).unwrap(), 1);
        assert_eq!(
            item(&conn, id),
            SavedItem {
                source_entry_id: None,
                ..before
            }
        );
    }

    #[test]
    fn test_entry_pruned_before_the_insertion_is_no_error() {
        let mut conn = test_utils::test_conn();
        let id = save_entry(&mut conn, EntryId::new(999));
        assert_eq!(item(&conn, id).source_entry_id, None);
    }

    #[test]
    fn test_unknown_item_is_not_found() {
        let conn = test_utils::test_conn();
        assert_names_unknown(get_item(&conn, SavedItemId::new(999)), "s999");
    }

    #[test]
    fn test_move_items() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        let a = save(&mut conn, "a", None, 1);
        let b = save(&mut conn, "b", None, 1);
        let c = save(&mut conn, "c", None, 1);

        // A repeated ID counts once, and the order is that of the arguments.
        let moved = move_items(&mut conn, &[b, a, b], later).unwrap();
        let moved: Vec<_> = moved
            .iter()
            .map(|info| (info.item.id, info.item.folder_id, info.folder_name.as_str()))
            .collect();
        assert_eq!(moved, [(b, later, "Later"), (a, later, "Later")]);
        assert_eq!(get_item(&conn, a).unwrap().folder_name, "Later");
        assert_eq!(get_item(&conn, c).unwrap().folder_name, "Saved");

        // Moving an item where it already is succeeds.
        assert_eq!(move_items(&mut conn, &[a], later).unwrap().len(), 1);
    }

    #[test]
    fn test_move_is_refused_as_a_whole() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        let tech = feed_folder(&mut conn, "Tech");
        let id = save(&mut conn, "a", None, 1);

        let result = move_items(&mut conn, &[id, SavedItemId::new(999)], later);
        assert_names_unknown(result, "s999");
        let result = move_items(&mut conn, &[id], FolderId::new(99));
        assert_names_unknown(result, "fo99");
        let error = move_items(&mut conn, &[id], tech).unwrap_err();
        assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
        assert_eq!(get_item(&conn, id).unwrap().folder_name, "Saved");
    }

    #[test]
    fn test_rename_changes_the_title_of_one_item() {
        let mut conn = test_utils::test_conn();
        let a = save(&mut conn, "a", None, 1);
        let b = save(&mut conn, "b", None, 1);
        let before = item(&conn, a);

        let tx = conn.transaction().unwrap();
        rename_item_in(&tx, a, "To read").unwrap();
        assert_names_unknown(rename_item_in(&tx, SavedItemId::new(999), "x"), "s999");
        tx.commit().unwrap();

        let expected = SavedItem {
            title: "To read".to_string(),
            ..before
        };
        assert_eq!(item(&conn, a), expected);
        assert_eq!(item(&conn, b).title, "b");
    }

    #[test]
    fn test_archive_and_unarchive_keep_the_folder_and_the_read_state() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        let unread = save(&mut conn, "unread", Some(later), 2);
        let read = save(&mut conn, "read", None, 1);
        mark(&mut conn, ItemSelection::Ids(&[read]), ReadState::Read).unwrap();
        let before = [item(&conn, unread), item(&conn, read)];

        // Doing it twice gives the same result.
        for _ in 0..2 {
            let result = archive_items(&mut conn, &[unread, read, unread]).unwrap();
            let result: Vec<_> = result.into_iter().map(|info| info.item).collect();
            let expected = before.each_ref().map(|item| SavedItem {
                is_archived: true,
                ..item.clone()
            });
            assert_eq!(result, expected);
            assert_eq!(list(&conn, ItemFilter::default()), [""; 0]);
            assert_eq!(list(&conn, archived()), ["unread", "read"]);
        }
        for _ in 0..2 {
            let result = unarchive_items(&mut conn, &[unread, read]).unwrap();
            let result: Vec<_> = result.into_iter().map(|info| info.item).collect();
            assert_eq!(result, before);
            assert_eq!(list(&conn, ItemFilter::default()), ["unread", "read"]);
            assert_eq!(list(&conn, archived()), [""; 0]);
        }
    }

    #[test]
    fn test_archive_and_unarchive_with_an_unknown_item_change_nothing() {
        let mut conn = test_utils::test_conn();
        let queued = save(&mut conn, "queued", None, 1);
        let kept = save(&mut conn, "kept", None, 1);
        archive_items(&mut conn, &[kept]).unwrap();
        let unknown = SavedItemId::new(999);

        assert_names_unknown(archive_items(&mut conn, &[queued, unknown]), "s999");
        assert!(!item(&conn, queued).is_archived);
        assert_names_unknown(unarchive_items(&mut conn, &[kept, unknown]), "s999");
        assert!(item(&conn, kept).is_archived);
    }

    #[test]
    fn test_remove_items_with_their_copies_only() {
        let mut conn = test_utils::test_conn();
        let entry_id = insert_entry(&mut conn, "g", 100);
        let from_entry = save_entry(&mut conn, entry_id);
        let other = save(&mut conn, "other", None, 1);
        let kept = save(&mut conn, "kept", None, 1);
        insert_copy(&conn, from_entry);
        insert_copy(&conn, kept);

        let removed = remove_items(&mut conn, &[from_entry, other, from_entry]).unwrap();
        let removed: Vec<_> = removed
            .iter()
            .map(|info| (info.item.title.as_str(), info.cached))
            .collect();
        assert_eq!(removed, [("From entry", true), ("other", false)]);
        assert_eq!(list(&conn, ItemFilter::default()), ["kept"]);
        assert_eq!(test_utils::row_count(&conn, "saved_content"), 1);
        // The entry is still there.
        entries::get_entry(&conn, entry_id).unwrap();

        // The item is unknown from now on.
        assert_names_unknown(
            remove_items(&mut conn, &[from_entry]),
            &from_entry.to_string(),
        );
    }

    #[test]
    fn test_remove_with_an_unknown_item_removes_nothing() {
        let mut conn = test_utils::test_conn();
        let id = save(&mut conn, "a", None, 1);
        // The larger unknown ID comes first: the error follows the arguments.
        let ids = [id, SavedItemId::new(999), SavedItemId::new(998)];
        assert_names_unknown(remove_items(&mut conn, &ids), "s999");
        assert_eq!(list(&conn, ItemFilter::default()), ["a"]);
    }

    #[test]
    fn test_removed_link_is_saved_again_under_a_higher_id() {
        let mut conn = test_utils::test_conn();
        let first = save_as(&mut conn, LINK, "a", None, 1).unwrap();
        remove_items(&mut conn, &[first]).unwrap();
        let second = save_as(&mut conn, LINK, "a", None, 1).unwrap();
        assert!(second.inner() > first.inner(), "{second} after {first}");
    }

    #[test]
    fn test_mark_items_counts_the_changes_only() {
        let mut conn = test_utils::test_conn();
        let a = save(&mut conn, "a", None, 1);
        let b = save(&mut conn, "b", None, 1);
        let other = save(&mut conn, "other", None, 1);

        let selection = ItemSelection::Ids(&[a, b, a]);
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 2);
        assert!(item(&conn, a).is_read && item(&conn, b).is_read);
        assert!(!item(&conn, other).is_read);
        // Marking again succeeds and changes nothing.
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 0);

        let selection = ItemSelection::Ids(&[a]);
        assert_eq!(mark(&mut conn, selection, ReadState::Unread).unwrap(), 1);
        assert!(!item(&conn, a).is_read && item(&conn, b).is_read);

        let selection = ItemSelection::Ids(&[a, SavedItemId::new(999)]);
        assert_names_unknown(mark(&mut conn, selection, ReadState::Read), "s999");
        assert!(!item(&conn, a).is_read);
    }

    #[test]
    fn test_mark_folder_includes_archived_items() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        let queued = save(&mut conn, "queued", Some(later), 1);
        let kept = save(&mut conn, "kept", Some(later), 1);
        let elsewhere = save(&mut conn, "elsewhere", None, 1);
        archive_items(&mut conn, &[kept]).unwrap();

        let selection = ItemSelection::Folder(later);
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 2);
        assert!(item(&conn, queued).is_read && item(&conn, kept).is_read);
        assert!(!item(&conn, elsewhere).is_read);
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 0);

        let unknown = ItemSelection::Folder(FolderId::new(99));
        assert_names_unknown(mark(&mut conn, unknown, ReadState::Read), "fo99");
        let tech = feed_folder(&mut conn, "Tech");
        let error = mark(&mut conn, ItemSelection::Folder(tech), ReadState::Read).unwrap_err();
        assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
    }

    #[test]
    fn test_mark_entries_and_items_together() {
        let mut conn = test_utils::test_conn();
        let entry_id = insert_entry(&mut conn, "g", 100);
        let id = save_entry(&mut conn, entry_id);

        let mut mark_both = |state| mark_entries_and_items(&mut conn, &[entry_id], &[id], state);
        assert_eq!(mark_both(ReadState::Read).unwrap(), 2);
        assert_eq!(mark_both(ReadState::Read).unwrap(), 0);
        assert!(entry_is_read(&conn, entry_id) && item(&conn, id).is_read);
    }

    #[test]
    fn test_unknown_id_of_one_kind_leaves_the_other_unchanged() {
        let mut conn = test_utils::test_conn();
        let entry_id = insert_entry(&mut conn, "g", 100);
        let id = save(&mut conn, "a", None, 1);

        let unknown = [id, SavedItemId::new(999)];
        let result = mark_entries_and_items(&mut conn, &[entry_id], &unknown, ReadState::Read);
        assert_names_unknown(result, "s999");
        let unknown = [entry_id, EntryId::new(999)];
        let result = mark_entries_and_items(&mut conn, &unknown, &[id], ReadState::Read);
        assert_names_unknown(result, "e999");
        assert!(!entry_is_read(&conn, entry_id) && !item(&conn, id).is_read);
    }

    #[test]
    fn test_item_and_its_entry_have_separate_read_states() {
        let mut conn = test_utils::test_conn();
        let entry_id = insert_entry(&mut conn, "g", 100);
        let id = save_entry(&mut conn, entry_id);

        mark(&mut conn, ItemSelection::Ids(&[id]), ReadState::Read).unwrap();
        assert!(!entry_is_read(&conn, entry_id));

        mark(&mut conn, ItemSelection::Ids(&[id]), ReadState::Unread).unwrap();
        // Every entry, which leaves the items alone.
        let changed = entries::mark(&mut conn, EntrySelection::All, ReadState::Read).unwrap();
        assert_eq!(changed, 1);
        assert!(!item(&conn, id).is_read);
    }

    #[test]
    fn test_list_is_most_recently_saved_first() {
        let mut conn = test_utils::test_conn();
        save(&mut conn, "newest", None, 300);
        save(&mut conn, "oldest", None, 100);
        save(&mut conn, "same second", None, 200);
        // Same second, inserted later: ties by descending ID.
        let copied = save(&mut conn, "same second, later", None, 200);
        insert_copy(&conn, copied);

        let items = list_items(&conn, &ItemFilter::default()).unwrap();
        let rows: Vec<_> = items
            .iter()
            .map(|info| (info.item.title.as_str(), info.cached))
            .collect();
        assert_eq!(
            rows,
            [
                ("newest", false),
                ("same second, later", true),
                ("same second", false),
                ("oldest", false),
            ]
        );
        // Listing does not mark: a second list gives the same items, unread.
        assert_eq!(list_items(&conn, &ItemFilter::default()).unwrap(), items);
        assert!(items.iter().all(|info| !info.item.is_read), "{items:?}");
    }

    #[test]
    fn test_list_one_folder_and_scope() {
        let mut conn = test_utils::test_conn();
        let later = saved_folder(&mut conn, "Later");
        save(&mut conn, "default", None, 1);
        save(&mut conn, "zebra", Some(later), 2);
        save(&mut conn, "Apple", Some(later), 1);
        let kept = save(&mut conn, "kept", Some(later), 1);
        let kept_elsewhere = save(&mut conn, "kept elsewhere", None, 1);
        archive_items(&mut conn, &[kept, kept_elsewhere]).unwrap();

        let in_folder = |folder, filter| ItemFilter {
            folder: Some(folder),
            ..filter
        };
        assert_eq!(
            list(&conn, in_folder(later, by_title())),
            ["Apple", "zebra"]
        );
        assert_eq!(list(&conn, in_folder(later, archived())), ["kept"]);
        assert_eq!(list(&conn, archived()), ["kept elsewhere", "kept"]);
        // An unknown folder has no item, and is not an error.
        let unknown = in_folder(FolderId::new(99), ItemFilter::default());
        assert_eq!(list(&conn, unknown), [""; 0]);
    }

    #[test]
    fn test_list_by_title_ignores_case_and_accents() {
        let mut conn = test_utils::test_conn();
        save(&mut conn, "Zebra", None, 900);
        save(&mut conn, "Éclair", None, 500);
        save(&mut conn, "apple", None, 100);
        // Equal without case and accents: the most recently saved comes first.
        save(&mut conn, "ECLAIR", None, 600);
        save(&mut conn, "eclair", None, 400);
        assert_eq!(
            list(&conn, by_title()),
            ["apple", "ECLAIR", "Éclair", "eclair", "Zebra"]
        );
    }

    #[test]
    fn test_limit_keeps_the_most_recently_saved_items() {
        let mut conn = test_utils::test_conn();
        // The first items saved come first in the alphabet.
        for n in 0..30 {
            save(&mut conn, &format!("t{n:02}"), None, n);
        }
        assert_eq!(list(&conn, ItemFilter::default()).len(), 30);

        let ten = ItemFilter {
            limit: EntryLimit::AtMost(10),
            ..by_title()
        };
        let expected: Vec<_> = (20..30).map(|n| format!("t{n}")).collect();
        assert_eq!(list(&conn, ten), expected);

        let zero = ItemFilter {
            limit: EntryLimit::AtMost(0),
            ..ItemFilter::default()
        };
        let error = list_items(&conn, &zero).unwrap_err();
        assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
    }

    #[test]
    fn test_info_json_is_the_item_with_its_folder_and_copy() {
        let mut conn = test_utils::test_conn();
        let id = save(&mut conn, "a", None, 1);
        insert_copy(&conn, id);

        let info = get_item(&conn, id).unwrap();
        let mut expected = serde_json::to_value(&info.item).unwrap();
        expected["folder_name"] = json!("Saved");
        expected["cached"] = json!(true);
        assert_eq!(serde_json::to_value(&info).unwrap(), expected);
    }
}
