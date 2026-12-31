//! Entry API for Metro: finding, listing and marking the entries of feeds.
//!
//! The frontends only translate their arguments into the types of this module
//! and render the results, so the CLI and the TUI follow exactly the same
//! rules:
//!
//! - [`get_entry`] finds one entry by ID.
//! - [`list_feed_entries`] lists the entries of one feed (`metro view`).
//! - [`list_unread_entries`] lists the unread entries of all feeds, or of one
//!   feed folder, each with the title of its feed.
//! - [`mark`] makes entries read or unread, by ID or in bulk.
//!
//! # Lists
//!
//! - **Scope**: listing an unknown feed is [`MetroError::NotFound`] (exit 3),
//!   because the caller named the feed explicitly. A folder only filters the
//!   unread list: like the other folder-scoped read APIs, an ID that is not a
//!   feed folder gives an empty list. Frontends resolve the name of a folder
//!   with [`crate::store::folders::find_folder`], which reports an unknown one.
//! - **Read state** ([`ReadFilter`]): `metro view` lists every entry
//!   ([`ReadFilter::Any`], the default) or unread entries only
//!   ([`ReadFilter::Unread`], `--unread`).
//! - **Ordering: newest first.** Entries are sorted by their *effective date*,
//!   descending: the feed's `published` date, or the `first_seen` insertion
//!   time when the feed omitted it. This is the same date
//!   [`crate::store::prune`] uses to measure an entry's age, so the list order
//!   and the pruning order agree. Entries with no known date at all
//!   (`published` missing and `first_seen` unset, `0`) come last. Ties (same
//!   second) are broken by entry ID, descending, so the most recently inserted
//!   entry comes first and the order is deterministic. The unread list can be
//!   sorted by title instead ([`EntrySort::Title`]), ignoring case and
//!   accents; entries whose titles are then equal stay newest first.
//! - **Size** ([`EntryLimit`]): every matching entry is returned by default
//!   ([`EntryLimit::Unlimited`]): the prune after each refresh deletes old
//!   entries, so there is no other cap. [`EntryLimit::AtMost`]
//!   (`--limit <n>`) returns at most the `n` newest. The limit applies after
//!   the other filters, so `--unread --limit 5` yields the 5 newest unread
//!   entries. It keeps the newest entries whatever the sort, so that a limit
//!   means the same in every list: the title sort only orders the entries
//!   kept, and never selects the first titles of the alphabet.
//!
//! Reads never write: neither finding nor listing entries marks them read.
//!
//! # Marking
//!
//! `mark_in` is the only function that changes the read state of a stored
//! entry. [`mark`] runs it in one `IMMEDIATE` transaction, and
//! [`crate::store::saved::mark_entries_and_items`] in the one that marks saved
//! items too. It takes an [`EntrySelection`]:
//!
//! - **All or nothing**: if one ID is unknown, no entry changes.
//! - **Only real changes count**: an entry that already has the wanted state
//!   is left alone, which is not an error, and the returned count does not
//!   include it.
//! - **An unknown feed or folder is an error**, unlike in the unread list:
//!   reporting "0 entries changed" would hide the mistake.
//! - **Feed entries only**: [`EntrySelection::All`] covers the entries of every
//!   feed and nothing else. Saved items have a read state of their own.

use icu_normalizer::DecomposingNormalizerBorrowed;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;

use crate::{
    MetroError,
    db::rows,
    models::{Entry, EntryId, FeedId, FolderId},
    store::feeds,
};

/// Which entries of a feed to list, by read state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadFilter {
    /// Read and unread entries.
    #[default]
    Any,
    /// Unread entries only.
    Unread,
}

/// How many entries, or saved items, to list at most.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EntryLimit {
    /// Every matching entry.
    #[default]
    Unlimited,
    /// At most this many entries; `0` is a usage error.
    AtMost(usize),
}

impl EntryLimit {
    /// Check the limit without a database.
    ///
    /// Every list that takes a limit applies the same check. Callers that must
    /// reject a bad limit before opening the database can call it up front.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Usage`] for [`EntryLimit::AtMost`]`(0)`.
    pub fn validate(self) -> Result<(), MetroError> {
        self.sql_limit().map(|_| ())
    }

    /// The SQL `LIMIT` value, where `-1` means "no limit" in SQLite.
    pub(super) fn sql_limit(self) -> Result<i64, MetroError> {
        match self {
            EntryLimit::Unlimited => Ok(-1),
            EntryLimit::AtMost(0) => Err(MetroError::Usage(
                "the limit must be at least 1".to_string(),
            )),
            // A limit beyond i64::MAX cannot be reached anyway: treat it as
            // unlimited rather than failing.
            EntryLimit::AtMost(count) => Ok(i64::try_from(count).unwrap_or(-1)),
        }
    }
}

/// An optional count, such as the value of a `--limit <n>` flag: without one,
/// the default limit applies.
///
/// `Some(0)` converts too, and is refused by [`EntryLimit::validate`] and by
/// the lists.
impl From<Option<usize>> for EntryLimit {
    fn from(count: Option<usize>) -> Self {
        count.map_or_else(Self::default, Self::AtMost)
    }
}

/// How to order the entries of [`list_unread_entries`], or the saved items of
/// [`crate::store::saved::list_items`].
///
/// The sort never changes which ones a limit keeps: always the newest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EntrySort {
    /// Newest first.
    #[default]
    Date,
    /// By title, ignoring case and accents ("Éclair" sorts like "eclair"), then
    /// newest first.
    Title,
}

/// Filter for [`list_feed_entries`]. The default lists every entry, read or
/// unread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntryFilter {
    /// Read-state filter.
    pub read: ReadFilter,
    /// Maximum number of entries.
    pub limit: EntryLimit,
}

/// Filter for [`list_unread_entries`]. The default lists the unread entries of
/// every feed, newest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnreadFilter {
    /// Only list the entries of the feeds in this feed folder.
    pub folder: Option<FolderId>,
    /// Maximum number of entries.
    pub limit: EntryLimit,
    /// Order of the entries.
    pub sort: EntrySort,
}

/// An unread entry with the title of its feed, for lists that mix feeds.
///
/// In JSON it is the object of its [`Entry`] with one more field,
/// `feed_title`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnreadEntry {
    /// The entry.
    #[serde(flatten)]
    pub entry: Entry,
    /// Title of the feed the entry belongs to.
    pub feed_title: String,
}

/// The read state that marking gives to entries, and to saved items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadState {
    /// The user has read it.
    Read,
    /// The user has not read it, like anything newly fetched or saved.
    Unread,
}

impl ReadState {
    /// The value of the `is_read` column.
    pub(super) fn is_read(self) -> bool {
        self == ReadState::Read
    }
}

/// Which entries [`mark`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySelection<'a> {
    /// These entries, which must all exist. An ID can be repeated, and an
    /// empty slice selects nothing.
    Ids(&'a [EntryId]),
    /// Every entry of this feed.
    Feed(FeedId),
    /// Every entry of the feeds in this feed folder.
    Folder(FolderId),
    /// Every entry of every feed.
    All,
}

/// Columns of an entry, in [`StoredEntry::from_row`] order, shared by every
/// query of this module. `e` is the `entries` table.
const ENTRY_COLUMNS: &str = "e.id, e.feed_id, e.guid, e.url, e.title, e.author, e.published, \
                             e.summary, e.content, e.is_read";

/// Condition that keeps the unread entries only.
const UNREAD_CONDITION: &str = "e.is_read = 0";

/// Newest first by effective date (`published`, else a set `first_seen`),
/// undated entries last, ties by descending ID. SQLite sorts `NULL` lowest,
/// so `DESC` already puts undated entries last.
const ENTRY_ORDER: &str = "ORDER BY COALESCE(e.published, NULLIF(e.first_seen, 0)) DESC, e.id DESC";

/// The error for an entry ID that is not in the database.
fn entry_not_found(id: EntryId) -> MetroError {
    MetroError::NotFound(format!("entry {id} not found"))
}

/// The error of an entry that has no link, and so no page to open, to read or
/// to save.
pub(crate) fn no_link(id: EntryId) -> MetroError {
    MetroError::Generic(format!("entry {id} has no link"))
}

/// The error of an entry whose link cannot be requested, for the reason that
/// `error` gives.
///
/// It is no usage error: the user typed the ID of the entry, not the link.
pub(crate) fn not_a_web_address(id: EntryId, error: MetroError) -> MetroError {
    MetroError::Generic(format!(
        "the link of entry {id} is not a web address: {}",
        error.into_message()
    ))
}

/// Find one entry by ID.
///
/// `conn` must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no entry exists with the given ID.
/// - [`MetroError::Generic`] if the database query fails or the stored row is
///   invalid (negative id or timestamp).
pub fn get_entry(conn: &Connection, id: EntryId) -> Result<Entry, MetroError> {
    conn.query_row(
        &format!("SELECT {ENTRY_COLUMNS} FROM entries AS e WHERE e.id = ?1"),
        params![id.inner()],
        StoredEntry::from_row,
    )
    .optional()?
    .ok_or_else(|| entry_not_found(id))?
    .into_entry()
}

/// List the entries of one feed, newest first, filtered by `filter`.
///
/// See the [module documentation](self) for ordering and limits. `conn`
/// must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the limit is [`EntryLimit::AtMost`]`(0)`.
/// - [`MetroError::NotFound`] if no feed exists with the given ID.
/// - [`MetroError::Generic`] if the database query fails or a stored row is
///   invalid (negative id or timestamp).
pub fn list_feed_entries(
    conn: &Connection,
    feed_id: FeedId,
    filter: &EntryFilter,
) -> Result<Vec<Entry>, MetroError> {
    let limit = filter.limit.sql_limit()?;
    feeds::ensure_feed_exists(conn, feed_id)?;

    let read_condition = match filter.read {
        ReadFilter::Any => "TRUE",
        ReadFilter::Unread => UNREAD_CONDITION,
    };
    let sql = format!(
        "SELECT {ENTRY_COLUMNS} FROM entries AS e \
         WHERE e.feed_id = ?1 AND {read_condition} {ENTRY_ORDER} LIMIT ?2"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params![feed_id.inner(), limit], StoredEntry::from_row)?;

    let mut entries = Vec::new();
    for row in rows {
        entries.push(row?.into_entry()?);
    }
    Ok(entries)
}

/// List the unread entries of all feeds, or of one feed folder, in the order
/// of `filter.sort`.
///
/// See the [module documentation](self) for ordering, limits and unknown
/// folders. `conn` must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the limit is [`EntryLimit::AtMost`]`(0)`.
/// - [`MetroError::Generic`] if the database query fails or a stored row is
///   invalid (negative id or timestamp).
pub fn list_unread_entries(
    conn: &Connection,
    filter: &UnreadFilter,
) -> Result<Vec<UnreadEntry>, MetroError> {
    let limit = filter.limit.sql_limit()?;
    let folder_row_id = filter.folder.map(|id| id.inner());

    let sql = format!(
        "SELECT {ENTRY_COLUMNS}, f.title AS feed_title \
         FROM entries AS e JOIN feeds AS f ON f.id = e.feed_id \
         WHERE {UNREAD_CONDITION} AND (?1 IS NULL OR f.folder_id = ?1) \
         {ENTRY_ORDER} LIMIT ?2"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params![folder_row_id, limit], |row| {
        Ok((
            StoredEntry::from_row(row)?,
            row.get::<_, String>("feed_title")?,
        ))
    })?;

    let mut entries = Vec::new();
    for row in rows {
        let (entry, feed_title) = row?;
        entries.push(UnreadEntry {
            entry: entry.into_entry()?,
            feed_title,
        });
    }
    // Sorting here rather than in SQL makes the limit keep the newest entries.
    // The sort is stable, so titles with equal keys stay newest first.
    if filter.sort == EntrySort::Title {
        entries.sort_by_cached_key(|unread| title_sort_key(unread.entry.title()));
    }
    Ok(entries)
}

/// The key that orders titles: lower case, without accents.
///
/// The title is decomposed (Unicode NFD), which splits "é" into "e" and a
/// combining accent, then the combining diacritical marks (U+0300 to U+036F)
/// are dropped. "Éclair" thus sorts with the letter E rather than after Z,
/// whether its accent is part of the letter or a separate character. A letter
/// without a decomposition, such as "ø", keeps its own place, after Z.
///
/// The key is only for sorting: two different titles can have the same one.
pub(super) fn title_sort_key(title: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize_iter(title.to_lowercase().chars())
        .filter(|c| !matches!(c, '\u{300}'..='\u{36F}'))
        .collect()
}

/// Mark the selected entries read or unread, all or nothing.
///
/// Returns the number of entries whose state changed: those that already had
/// it are not counted. See the [module documentation](self). `conn` must be a
/// migrated connection.
///
/// # Errors
///
/// Nothing changes in any of these cases:
///
/// - [`MetroError::NotFound`] for the first ID (in argument order) that does
///   not exist, or for an unknown feed or folder.
/// - [`MetroError::Usage`] if the folder is not a feed folder.
/// - [`MetroError::Generic`] if a database operation fails.
pub fn mark(
    conn: &mut Connection,
    selection: EntrySelection<'_>,
    state: ReadState,
) -> Result<usize, MetroError> {
    // Returning early drops the transaction, which rolls it back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = mark_in(&tx, selection, state)?;
    tx.commit()?;
    Ok(changed)
}

/// [`mark`] inside the caller's write transaction, for a caller that writes
/// something else with it.
///
/// # Errors
///
/// Those of [`mark`]. Some entries can be changed already: the caller must then
/// roll back.
pub(crate) fn mark_in(
    tx: &Transaction<'_>,
    selection: EntrySelection<'_>,
    state: ReadState,
) -> Result<usize, MetroError> {
    // Only the rows in the other state are touched, so the number of updated
    // rows is the number of changes.
    const MARK_SQL: &str = "UPDATE entries SET is_read = ?1 WHERE is_read <> ?1";

    let is_read = state.is_read();
    let changed = match selection {
        EntrySelection::Ids(ids) => {
            for id in ids {
                ensure_entry_exists(tx, *id)?;
            }
            let sql = format!("{MARK_SQL} AND id = ?2");
            let mut changed = 0;
            for id in ids {
                changed += tx.execute(&sql, params![is_read, id.inner()])?;
            }
            changed
        }
        EntrySelection::Feed(feed_id) => {
            feeds::ensure_feed_exists(tx, feed_id)?;
            tx.execute(
                &format!("{MARK_SQL} AND feed_id = ?2"),
                params![is_read, feed_id.inner()],
            )?
        }
        EntrySelection::Folder(folder_id) => {
            feeds::ensure_feed_folder(tx, folder_id)?;
            tx.execute(
                &format!("{MARK_SQL} AND feed_id IN (SELECT id FROM feeds WHERE folder_id = ?2)"),
                params![is_read, folder_id.inner()],
            )?
        }
        EntrySelection::All => tx.execute(MARK_SQL, params![is_read])?,
    };
    Ok(changed)
}

/// Tell whether `entry`, loaded earlier, is still in the database.
///
/// Its ID alone does not tell: SQLite gives the ID of the last entry to the
/// next one inserted, once the last entry is gone. The feed, the GUID and the
/// URL of an entry never change, so another value means another entry. Whoever
/// loads an entry, then waits for the network, must call this in the
/// transaction that writes the result, and treat `false` as a removed entry.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database query fails.
pub(crate) fn is_still_stored(tx: &Transaction<'_>, entry: &Entry) -> Result<bool, MetroError> {
    let stored = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM entries \
         WHERE id = ?1 AND feed_id = ?2 AND guid = ?3 AND url = ?4)",
        params![
            entry.id.inner(),
            entry.feed_id.inner(),
            entry.guid,
            entry.url
        ],
        |row| row.get(0),
    )?;
    Ok(stored)
}

/// Verify that an entry exists, without loading its content.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no entry has the given ID.
/// - [`MetroError::Generic`] if the database query fails.
fn ensure_entry_exists(conn: &Connection, id: EntryId) -> Result<(), MetroError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM entries WHERE id = ?1)",
        params![id.inner()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(entry_not_found(id))
    }
}

/// Raw entry columns as stored in SQLite, before conversion to [`Entry`].
struct StoredEntry {
    id: i64,
    feed_id: i64,
    guid: String,
    url: String,
    title: String,
    author: Option<String>,
    published: Option<i64>,
    summary: Option<String>,
    content: Option<String>,
    is_read: bool,
}

impl StoredEntry {
    /// Read the [`ENTRY_COLUMNS`] of one row.
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            feed_id: row.get(1)?,
            guid: row.get(2)?,
            url: row.get(3)?,
            title: row.get(4)?,
            author: row.get(5)?,
            published: row.get(6)?,
            summary: row.get(7)?,
            content: row.get(8)?,
            is_read: row.get(9)?,
        })
    }

    /// Convert to the typed model, rejecting out-of-range stored values.
    fn into_entry(self) -> Result<Entry, MetroError> {
        Ok(Entry {
            id: rows::entry_id_from_row_id(self.id)?,
            feed_id: rows::feed_id_from_row_id(self.feed_id)?,
            guid: self.guid,
            url: self.url,
            title: self.title,
            author: self.author,
            published: rows::timestamp_from_row(self.published)?,
            summary: self.summary,
            content: self.content,
            is_read: self.is_read,
        })
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn test_sql_limit_values() {
        assert_eq!(EntryLimit::Unlimited.sql_limit().unwrap(), -1);
        assert_eq!(EntryLimit::AtMost(3).sql_limit().unwrap(), 3);
        assert_eq!(EntryLimit::AtMost(usize::MAX).sql_limit().unwrap(), -1);
        assert!(matches!(
            EntryLimit::AtMost(0).sql_limit(),
            Err(MetroError::Usage(_))
        ));
    }

    #[test]
    fn test_limit_from_an_optional_count() {
        assert_eq!(EntryLimit::from(None), EntryLimit::Unlimited);
        assert_eq!(EntryLimit::from(Some(3)), EntryLimit::AtMost(3));
        // Zero is not taken for "no limit": it stays a usage error.
        assert!(matches!(
            EntryLimit::from(Some(0)).validate(),
            Err(MetroError::Usage(_))
        ));
    }

    #[test]
    fn test_default_filter_is_every_entry() {
        let filter = EntryFilter::default();
        assert_eq!(filter.read, ReadFilter::Any);
        assert_eq!(filter.limit, EntryLimit::Unlimited);
    }
}

#[cfg(test)]
mod title_sort_key_tests {
    use super::*;

    #[test]
    fn test_case_and_accents_are_ignored() {
        for title in [
            "eclair",
            "ECLAIR",
            "éclair",
            "Éclair",
            // The accent as a separate combining character.
            "e\u{301}clair",
            "E\u{301}clair",
        ] {
            assert_eq!(title_sort_key(title), "eclair", "{title:?}");
        }
        // Several marks on one letter, and the two ends of the dropped range.
        assert_eq!(title_sort_key("Ệ"), "e");
        assert_eq!(title_sort_key("a\u{300}b\u{36F}c"), "abc");
    }

    #[test]
    fn test_only_combining_diacritical_marks_are_dropped() {
        // "ø" has no decomposition, so it is not an "o".
        assert_eq!(title_sort_key("Øre"), "øre");
        // The neighbours of the range; the second one is a capital letter.
        assert_eq!(title_sort_key("a\u{2FF}"), "a\u{2FF}");
        assert_eq!(title_sort_key("a\u{370}"), "a\u{371}");
        // A mark of another script stays: with the Japanese voiced sound mark,
        // "か" is another letter.
        assert_eq!(title_sort_key("が"), "か\u{3099}");
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::{models::FolderKind, store::folders, test_utils};

    fn folder(conn: &mut Connection, name: &str, kind: FolderKind) -> FolderId {
        folders::create_folder(conn, name, kind).unwrap()
    }

    /// Add a feed with this title to a folder.
    fn feed_in(conn: &mut Connection, title: &str, folder_id: FolderId) -> FeedId {
        let url = format!("https://{title}.example.com/feed.xml");
        feeds::add_feed(conn, &url, Some(title), Some(folder_id))
            .unwrap()
            .id
    }

    /// IDs of the entries that are read, in ascending order.
    fn read_ids(conn: &Connection) -> Vec<EntryId> {
        let mut statement = conn
            .prepare("SELECT id FROM entries WHERE is_read = 1 ORDER BY id")
            .unwrap();
        let ids = statement.query_map([], |row| row.get(0)).unwrap();
        ids.map(|id| EntryId::new(id.unwrap())).collect()
    }

    fn unread_guids(entries: &[UnreadEntry]) -> Vec<&str> {
        entries.iter().map(|unread| unread.entry.guid()).collect()
    }

    fn feed(conn: &mut Connection, url: &str) -> FeedId {
        feeds::add_feed(conn, url, None, None).unwrap().id
    }

    /// Insert an entry with explicit dates and read state; returns its ID.
    fn insert(
        conn: &Connection,
        feed_id: FeedId,
        guid: &str,
        published: Option<i64>,
        first_seen: i64,
        is_read: bool,
    ) -> EntryId {
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, published, first_seen, is_read) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                feed_id.inner(),
                guid,
                format!("https://example.com/{guid}"),
                format!("Entry {guid}"),
                published,
                first_seen,
                is_read
            ],
        )
        .unwrap();
        EntryId::new(u64::try_from(conn.last_insert_rowid()).unwrap())
    }

    fn guids(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(Entry::guid).collect()
    }

    #[test]
    fn test_entries_are_newest_first_by_effective_date() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        insert(&conn, id, "old", Some(100), 999, false);
        insert(&conn, id, "undated", None, 0, false);
        insert(&conn, id, "seen", None, 300, false);
        insert(&conn, id, "new", Some(500), 1, false);
        // Same second as "new", inserted later: ties by descending ID.
        insert(&conn, id, "new-later", Some(500), 1, false);

        let entries = list_feed_entries(&conn, id, &EntryFilter::default()).unwrap();
        assert_eq!(
            guids(&entries),
            ["new-later", "new", "seen", "old", "undated"]
        );
    }

    #[test]
    fn test_entry_fields_round_trip() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        let entry_id = insert(&conn, id, "g", Some(42), 7, true);

        let entries = list_feed_entries(&conn, id, &EntryFilter::default()).unwrap();
        let [entry] = entries.as_slice() else {
            panic!("expected one entry, got {entries:?}");
        };
        assert_eq!(entry.id(), entry_id);
        assert_eq!(entry.feed_id(), id);
        assert_eq!(entry.url(), "https://example.com/g");
        assert_eq!(entry.title(), "Entry g");
        assert_eq!(entry.published(), Some(42));
        assert!(entry.is_read());
    }

    #[test]
    fn test_unread_filter() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        insert(&conn, id, "read", Some(300), 1, true);
        insert(&conn, id, "unread-old", Some(100), 1, false);
        insert(&conn, id, "unread-new", Some(200), 1, false);

        let filter = EntryFilter {
            read: ReadFilter::Unread,
            ..EntryFilter::default()
        };
        let entries = list_feed_entries(&conn, id, &filter).unwrap();
        assert_eq!(guids(&entries), ["unread-new", "unread-old"]);
    }

    #[test]
    fn test_every_entry_is_listed_unless_limited() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        for n in 0..25 {
            insert(&conn, id, &format!("g{n:02}"), Some(n), 1, n % 2 == 0);
        }

        let entries = list_feed_entries(&conn, id, &EntryFilter::default()).unwrap();
        assert_eq!(entries.len(), 25);
        assert_eq!(entries.iter().filter(|entry| !entry.is_read()).count(), 12);
        assert_eq!(entries.first().map(Entry::guid), Some("g24"));

        // The limit applies after the unread filter.
        let unread_three = EntryFilter {
            read: ReadFilter::Unread,
            limit: EntryLimit::AtMost(3),
        };
        let entries = list_feed_entries(&conn, id, &unread_three).unwrap();
        assert_eq!(guids(&entries), ["g23", "g21", "g19"]);
    }

    #[test]
    fn test_every_unread_entry_is_listed_unless_limited() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        for n in 0..25 {
            insert(&conn, id, &format!("unread{n:02}"), Some(n), 1, false);
        }
        insert(&conn, id, "read", Some(99), 1, true);

        let filter = EntryFilter {
            read: ReadFilter::Unread,
            ..EntryFilter::default()
        };
        let entries = list_feed_entries(&conn, id, &filter).unwrap();
        assert_eq!(entries.len(), 25);
        assert!(entries.iter().all(|entry| !entry.is_read()), "{entries:?}");
    }

    #[test]
    fn test_only_the_requested_feed_is_listed() {
        let mut conn = test_utils::test_conn();
        let first = feed(&mut conn, "https://one.example.com/feed.xml");
        let second = feed(&mut conn, "https://two.example.com/feed.xml");
        insert(&conn, first, "a", Some(1), 1, false);
        insert(&conn, second, "b", Some(2), 1, false);

        let entries = list_feed_entries(&conn, first, &EntryFilter::default()).unwrap();
        assert_eq!(guids(&entries), ["a"]);
        // A feed without entries is an empty list, not an error.
        let empty = feed(&mut conn, "https://three.example.com/feed.xml");
        assert_eq!(
            list_feed_entries(&conn, empty, &EntryFilter::default()).unwrap(),
            []
        );
    }

    #[test]
    fn test_unknown_feed_is_not_found() {
        let conn = test_utils::test_conn();
        let err = list_feed_entries(&conn, FeedId::new(9), &EntryFilter::default()).unwrap_err();
        assert!(matches!(err, MetroError::NotFound(_)), "{err:?}");
    }

    #[test]
    fn test_zero_limit_is_usage_error_before_lookup() {
        let conn = test_utils::test_conn();
        let filter = EntryFilter {
            limit: EntryLimit::AtMost(0),
            ..EntryFilter::default()
        };
        let err = list_feed_entries(&conn, FeedId::new(9), &filter).unwrap_err();
        assert!(matches!(err, MetroError::Usage(_)), "{err:?}");
    }

    #[test]
    fn test_get_entry_finds_the_entry_with_the_id() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        insert(&conn, id, "other", Some(1), 1, false);
        let wanted = insert(&conn, id, "wanted", Some(42), 1, false);

        let entry = get_entry(&conn, wanted).unwrap();
        assert_eq!(entry.id(), wanted);
        assert_eq!(entry.feed_id(), id);
        assert_eq!(entry.guid(), "wanted");
        assert_eq!(entry.published(), Some(42));
        // Finding an entry does not mark it.
        assert!(!get_entry(&conn, wanted).unwrap().is_read());
    }

    #[test]
    fn test_get_unknown_entry_is_not_found() {
        let conn = test_utils::test_conn();
        let err = get_entry(&conn, EntryId::new(999)).unwrap_err();
        assert!(matches!(err, MetroError::NotFound(_)), "{err:?}");
        assert!(err.to_string().contains("e999"), "{err}");
    }

    #[test]
    fn test_another_entry_with_the_same_id_is_not_the_one_loaded() {
        let mut conn = test_utils::test_conn();
        let feed_id = feed(&mut conn, "https://example.com/feed.xml");
        feed(&mut conn, "https://other.example.com/feed.xml");
        let id = insert(&conn, feed_id, "g", None, 1, false);
        let entry = get_entry(&conn, id).unwrap();
        let mut is_stored_after = |change: &str| {
            // Dropping the transaction undoes the change.
            let tx = conn.transaction().unwrap();
            assert_eq!(tx.execute(change, []).unwrap(), 1, "{change}");
            is_still_stored(&tx, &entry).unwrap()
        };

        assert!(is_stored_after("UPDATE entries SET is_read = 1"));
        for change in [
            "DELETE FROM entries",
            "UPDATE entries SET id = 2",
            "UPDATE entries SET feed_id = 2",
            "UPDATE entries SET guid = 'other'",
            "UPDATE entries SET url = 'https://example.com/other'",
        ] {
            assert!(!is_stored_after(change), "{change}");
        }
    }

    #[test]
    fn test_mark_ids_counts_the_changes_only() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        let first = insert(&conn, id, "first", None, 1, false);
        let second = insert(&conn, id, "second", None, 1, false);
        let already_read = insert(&conn, id, "read", None, 1, true);
        insert(&conn, id, "not selected", None, 1, false);

        let ids = [first, second, already_read];
        let changed = mark(&mut conn, EntrySelection::Ids(&ids), ReadState::Read).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(read_ids(&conn), ids);

        // Marking again succeeds and changes nothing.
        let changed = mark(&mut conn, EntrySelection::Ids(&ids), ReadState::Read).unwrap();
        assert_eq!(changed, 0);

        let ids = [first, already_read];
        let changed = mark(&mut conn, EntrySelection::Ids(&ids), ReadState::Unread).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(read_ids(&conn), [second]);
    }

    #[test]
    fn test_mark_repeated_id_counts_once_and_no_id_changes_nothing() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        let entry_id = insert(&conn, id, "g", None, 1, false);

        let changed = mark(&mut conn, EntrySelection::Ids(&[]), ReadState::Read).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(read_ids(&conn), []);

        let repeated = [entry_id, entry_id];
        let changed = mark(&mut conn, EntrySelection::Ids(&repeated), ReadState::Read).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(read_ids(&conn), [entry_id]);
    }

    #[test]
    fn test_mark_with_an_unknown_id_changes_nothing() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        let existing = insert(&conn, id, "g", None, 1, false);

        // The larger unknown ID comes first: the error follows the order of the
        // arguments, not that of the IDs.
        let ids = [existing, EntryId::new(999), EntryId::new(998)];
        let err = mark(&mut conn, EntrySelection::Ids(&ids), ReadState::Read).unwrap_err();
        assert!(matches!(err, MetroError::NotFound(_)), "{err:?}");
        assert!(err.to_string().contains("e999"), "{err}");
        assert_eq!(read_ids(&conn), []);
    }

    #[test]
    fn test_mark_feed_folder_and_all() {
        let mut conn = test_utils::test_conn();
        let tech = folder(&mut conn, "Tech", FolderKind::Feeds);
        let news = folder(&mut conn, "News", FolderKind::Feeds);
        let first_feed = feed_in(&mut conn, "first", tech);
        let second_feed = feed_in(&mut conn, "second", tech);
        let other_feed = feed_in(&mut conn, "other", news);
        let first = insert(&conn, first_feed, "first", None, 1, false);
        let second = insert(&conn, second_feed, "second", None, 1, false);
        let other = insert(&conn, other_feed, "other", None, 1, false);

        let selection = EntrySelection::Feed(first_feed);
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 1);
        assert_eq!(read_ids(&conn), [first]);

        // The first entry is already read, so one change is left.
        let selection = EntrySelection::Folder(tech);
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 1);
        assert_eq!(read_ids(&conn), [first, second]);

        let selection = EntrySelection::All;
        assert_eq!(mark(&mut conn, selection, ReadState::Read).unwrap(), 1);
        assert_eq!(read_ids(&conn), [first, second, other]);
        let unread = list_unread_entries(&conn, &UnreadFilter::default()).unwrap();
        assert!(unread.is_empty(), "{unread:?}");

        // The same selections, back to unread.
        let selection = EntrySelection::Feed(first_feed);
        assert_eq!(mark(&mut conn, selection, ReadState::Unread).unwrap(), 1);
        assert_eq!(read_ids(&conn), [second, other]);
        let selection = EntrySelection::Folder(tech);
        assert_eq!(mark(&mut conn, selection, ReadState::Unread).unwrap(), 1);
        assert_eq!(read_ids(&conn), [other]);
        let selection = EntrySelection::All;
        assert_eq!(mark(&mut conn, selection, ReadState::Unread).unwrap(), 1);
        assert_eq!(read_ids(&conn), []);
    }

    #[test]
    fn test_mark_unknown_feed_or_folder_is_not_found() {
        let mut conn = test_utils::test_conn();
        for selection in [
            EntrySelection::Feed(FeedId::new(99)),
            EntrySelection::Folder(FolderId::new(99)),
        ] {
            let err = mark(&mut conn, selection, ReadState::Read).unwrap_err();
            assert!(matches!(err, MetroError::NotFound(_)), "{err:?}");
        }
    }

    #[test]
    fn test_mark_saved_folder_is_usage_error() {
        let mut conn = test_utils::test_conn();
        let saved = folder(&mut conn, "Later", FolderKind::Saved);
        let err = mark(&mut conn, EntrySelection::Folder(saved), ReadState::Read).unwrap_err();
        assert!(matches!(err, MetroError::Usage(_)), "{err:?}");
    }

    #[test]
    fn test_unread_entries_of_all_feeds_are_newest_first() {
        let mut conn = test_utils::test_conn();
        let tech = folder(&mut conn, "Tech", FolderKind::Feeds);
        let first = feed_in(&mut conn, "first", tech);
        let second = feed_in(&mut conn, "second", tech);
        insert(&conn, first, "undated", None, 0, false);
        insert(&conn, first, "old", Some(100), 999, false);
        insert(&conn, first, "read", Some(400), 1, true);
        insert(&conn, first, "new", Some(500), 1, false);
        insert(&conn, second, "seen", None, 300, false);
        // Same second as "new", inserted later: ties by descending ID.
        insert(&conn, second, "new-later", Some(500), 1, false);

        let entries = list_unread_entries(&conn, &UnreadFilter::default()).unwrap();
        let rows: Vec<_> = entries
            .iter()
            .map(|unread| (unread.entry.guid(), unread.feed_title.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("new-later", "second"),
                ("new", "first"),
                ("seen", "second"),
                ("old", "first"),
                ("undated", "first"),
            ]
        );

        // Listing does not mark: a second list gives the same entries.
        let again = list_unread_entries(&conn, &UnreadFilter::default()).unwrap();
        assert_eq!(again, entries);
    }

    #[test]
    fn test_unread_entries_of_one_folder() {
        let mut conn = test_utils::test_conn();
        let tech = folder(&mut conn, "Tech", FolderKind::Feeds);
        let news = folder(&mut conn, "News", FolderKind::Feeds);
        let tech_feed = feed_in(&mut conn, "tech", tech);
        let news_feed = feed_in(&mut conn, "news", news);
        insert(&conn, tech_feed, "a", Some(1), 1, false);
        insert(&conn, news_feed, "b", Some(2), 1, false);

        let in_folder = |folder| UnreadFilter {
            folder: Some(folder),
            ..UnreadFilter::default()
        };
        let entries = list_unread_entries(&conn, &in_folder(tech)).unwrap();
        assert_eq!(unread_guids(&entries), ["a"]);
        // An unknown folder has no entry, and is not an error.
        let entries = list_unread_entries(&conn, &in_folder(FolderId::new(99))).unwrap();
        assert!(entries.is_empty(), "{entries:?}");
    }

    #[test]
    fn test_unread_entries_are_all_listed_unless_limited() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        for n in 0..30 {
            insert(&conn, id, &format!("g{n:02}"), Some(n), 1, false);
        }
        // Newer than the others: the limit must count unread entries only.
        insert(&conn, id, "read", Some(99), 1, true);

        let entries = list_unread_entries(&conn, &UnreadFilter::default()).unwrap();
        assert_eq!(entries.len(), 30);

        let ten = UnreadFilter {
            limit: EntryLimit::AtMost(10),
            ..UnreadFilter::default()
        };
        let entries = list_unread_entries(&conn, &ten).unwrap();
        assert_eq!(
            unread_guids(&entries),
            [
                "g29", "g28", "g27", "g26", "g25", "g24", "g23", "g22", "g21", "g20"
            ]
        );

        let zero = UnreadFilter {
            limit: EntryLimit::AtMost(0),
            ..UnreadFilter::default()
        };
        let err = list_unread_entries(&conn, &zero).unwrap_err();
        assert!(matches!(err, MetroError::Usage(_)), "{err:?}");
    }

    #[test]
    fn test_unread_entries_by_title_ignore_case_then_newest_first() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        // The title of an entry is made from its GUID.
        insert(&conn, id, "cherry", Some(600), 1, false);
        insert(&conn, id, "Éclair", Some(500), 1, false);
        insert(&conn, id, "éa", Some(100), 1, false);
        insert(&conn, id, "APPLE", Some(200), 1, false);
        insert(&conn, id, "Apple", Some(400), 1, false);
        insert(&conn, id, "apple", Some(300), 1, false);
        insert(&conn, id, "Banana", Some(50), 1, false);

        let by_title = UnreadFilter {
            sort: EntrySort::Title,
            ..UnreadFilter::default()
        };
        let entries = list_unread_entries(&conn, &by_title).unwrap();
        assert_eq!(
            unread_guids(&entries),
            [
                "Apple", "apple", "APPLE", "Banana", "cherry", "éa", "Éclair"
            ]
        );
    }

    #[test]
    fn test_unread_entries_by_title_ignore_accents_then_newest_first() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        // The title of an entry is made from its GUID.
        insert(&conn, id, "Zebra", Some(900), 1, false);
        insert(&conn, id, "øre", Some(800), 1, false);
        insert(&conn, id, "fig", Some(700), 1, false);
        insert(&conn, id, "apple", Some(100), 1, false);
        // The same word four times: only the date orders them.
        insert(&conn, id, "eclair", Some(300), 1, false);
        insert(&conn, id, "Éclair", Some(500), 1, false);
        insert(&conn, id, "éclair", Some(200), 1, false);
        insert(&conn, id, "E\u{301}clair", Some(400), 1, false);

        let by_title = UnreadFilter {
            sort: EntrySort::Title,
            ..UnreadFilter::default()
        };
        let entries = list_unread_entries(&conn, &by_title).unwrap();
        assert_eq!(
            unread_guids(&entries),
            [
                "apple",
                "Éclair",
                "E\u{301}clair",
                "eclair",
                "éclair",
                "fig",
                "Zebra",
                "øre"
            ]
        );
    }

    #[test]
    fn test_limit_keeps_the_newest_entries_when_sorted_by_title() {
        let mut conn = test_utils::test_conn();
        let id = feed(&mut conn, "https://example.com/feed.xml");
        // The oldest entries come first in the alphabet.
        for n in 0..30 {
            insert(&conn, id, &format!("g{n:02}"), Some(n), 1, false);
        }

        let ten_by_title = UnreadFilter {
            limit: EntryLimit::AtMost(10),
            sort: EntrySort::Title,
            ..UnreadFilter::default()
        };
        let entries = list_unread_entries(&conn, &ten_by_title).unwrap();
        assert_eq!(
            unread_guids(&entries),
            [
                "g20", "g21", "g22", "g23", "g24", "g25", "g26", "g27", "g28", "g29"
            ]
        );
    }

    #[test]
    fn test_unread_entry_json_is_the_entry_with_its_feed_title() {
        let mut conn = test_utils::test_conn();
        let tech = folder(&mut conn, "Tech", FolderKind::Feeds);
        let id = feed_in(&mut conn, "first", tech);
        let entry_id = insert(&conn, id, "g", Some(42), 1, false);

        let entries = list_unread_entries(&conn, &UnreadFilter::default()).unwrap();
        let mut expected = serde_json::to_value(get_entry(&conn, entry_id).unwrap()).unwrap();
        expected["feed_title"] = "first".into();
        assert_eq!(
            serde_json::to_value(entries).unwrap(),
            serde_json::json!([expected])
        );
    }
}
