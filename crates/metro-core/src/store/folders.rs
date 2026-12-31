//! Folder CRUD API for Metro.
//!
//! This module implements the `folder-management` capability on top of the
//! `folders` table, and of the `feeds` and `saved_items` tables, whose rows are
//! in folders.
//!
//! # Semantics
//!
//! - **Flat namespace**: folders have no hierarchy. Feed folders and
//!   saved-item folders live in separate namespaces distinguished by
//!   [`FolderKind`], so a `Feeds` folder and a `Saved` folder may share the
//!   same name.
//! - **Case-insensitive names**: two folders of the same kind whose names
//!   differ only in ASCII casing are the same folder. The display casing of
//!   the first creation is preserved in the database; a later creation with
//!   different casing resolves to the existing folder.
//! - **Limited length**: a new name has at most [`MAX_FOLDER_NAME_BYTES`]
//!   bytes. Metro 0.1.0 had no limit, so a stored name can be longer: it can
//!   still be looked up, to rename or delete the folder.
//! - **Idempotent creation**: [`create_folder`] returns the existing folder's
//!   ID when a folder with the same (kind, name) already exists instead of
//!   creating a duplicate. This is what makes [`ensure_default`] safe to call
//!   repeatedly. [`create_new_folder`] is the strict variant for
//!   user-initiated creation (`metro folders add`), which must report a
//!   duplicate instead of silently reusing it.
//! - **Lookup by name**: frontends address folders by name; [`find_folder`]
//!   resolves a name to a [`Folder`] with the same trimming and
//!   case-insensitive rules as creation, so mutating functions keep taking
//!   typed [`FolderId`]s.
//! - **Safe deletion**: [`delete_folder`] refuses to delete a folder that
//!   still contains feeds or saved items, archived ones included. The schema
//!   cascades `folders` → `feeds` → `entries` deletions, so this guard is what
//!   prevents a folder deletion from silently destroying subscriptions and
//!   their entries. Saved items have no such cascade: without the guard, the
//!   foreign key would refuse the deletion, with a message about the schema.
//! - **Protected default folders**: each kind has one default folder
//!   ([`DefaultFolder`]), `Unsorted` for feeds and `Saved` for saved items. It
//!   is created on first use and can be neither deleted nor renamed, so what is
//!   added without an explicit folder always lands in the same, predictable
//!   place. [`delete_folder`] and [`rename_folder`] refuse it with the same
//!   error variant as a non-empty folder deletion. The name only counts within
//!   its kind: a feed folder named `Saved` and a saved folder named `Unsorted`
//!   are ordinary folders. Renaming *another* folder to the name of a default
//!   one is only governed by the usual name-conflict rule.
//!
//! # Case-insensitivity limitation
//!
//! Comparisons use SQLite's `lower()`, which lowercases ASCII characters
//! only. Names that differ solely by non-ASCII casing (for example `"Öl"`
//! vs `"öl"`) are treated as distinct. This is an accepted M1 limitation.
//!
//! # Concurrency
//!
//! Every mutating function runs inside an `IMMEDIATE` transaction: the write
//! lock is taken before the read, so each check-then-write sequence
//! (duplicate lookup → insert, conflict check → rename, emptiness check →
//! delete) is atomic with respect to other processes. Combined with the
//! 5-second busy timeout configured by [`crate::db::open`], concurrent
//! writers wait for each other instead of failing fast.
//!
//! A caller that creates a folder as one step of a larger write uses the
//! transaction-scoped forms, `find_or_create_feed_folder_in`,
//! `ensure_default_in` and `requested_or_default_in`. They run in the caller's
//! transaction, so a write that is rolled back leaves no empty folder behind.
//! The public functions are the same code in a transaction of their own.
//!
//! # Usage notes for callers
//!
//! Callers must pass a migrated connection (see
//! [`crate::db::migrations::run_migrations`]); the functions in this module
//! assume the `folders`, `feeds` and `saved_items` tables exist.

use std::str::FromStr;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{
    MetroError,
    db::rows,
    models::{Folder, FolderId, FolderKind},
};

/// The folder that receives what is added without an explicit folder.
///
/// There is one per [`FolderKind`]: [`DefaultFolder::FEEDS`] and
/// [`DefaultFolder::SAVED`]. It is created on first use like any other folder
/// of its kind, and it is protected: [`delete_folder`] and [`rename_folder`]
/// refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultFolder {
    /// The kind of folders this one is the default of.
    kind: FolderKind,
    /// Name given to the folder when it is created.
    name: &'static str,
    /// What the folder receives, for the error messages.
    contents: &'static str,
}

impl DefaultFolder {
    /// The default folder of feeds, `Unsorted`.
    pub const FEEDS: Self = Self {
        kind: FolderKind::Feeds,
        name: "Unsorted",
        contents: "feeds",
    };

    /// The default folder of saved items, `Saved`.
    pub const SAVED: Self = Self {
        kind: FolderKind::Saved,
        name: "Saved",
        contents: "saved items",
    };

    /// The default folder of the given kind.
    const fn of(kind: FolderKind) -> Self {
        match kind {
            FolderKind::Feeds => Self::FEEDS,
            FolderKind::Saved => Self::SAVED,
        }
    }

    /// The name the folder is created with. The stored one can have another
    /// casing, if the user created the folder first.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }
}

/// Longest name a folder can be given, in bytes of UTF-8.
///
/// An import copies the name of its folder for every feed, so without a limit
/// a 1 MB OPML file (one long name, many short feeds) could need gigabytes.
/// With it, the copies take less than 50 times the size of the file, as the
/// shortest feed outline has 21 bytes. The OPML parser refuses longer names, so
/// the same limit applies to every new folder: what Metro exports, it can
/// import. Names people give to folders are far shorter: there is room for 250
/// characters even if each takes 4 bytes.
pub const MAX_FOLDER_NAME_BYTES: usize = 1_000;

/// Whether `folder` is the protected default folder of the given kind.
///
/// This is the single definition of "the default folder", shared by the
/// deletion/rename guards and the export. The name is compared ASCII
/// case-insensitively, exactly like SQLite's `lower()` used by the creation
/// lookup, so whatever casing the stored row has (for example a user-created
/// `unsorted` that `ensure_default_in` later reused), it is recognized.
pub(crate) fn is_default_folder(folder: &Folder, kind: FolderKind) -> bool {
    let default = DefaultFolder::of(kind);
    folder.kind() == default.kind && folder.name().eq_ignore_ascii_case(default.name)
}

/// Refuse to change the default folder of any kind.
///
/// `verb` and `participle` say what is refused: "rename" and "renamed".
///
/// # Errors
///
/// [`MetroError::Generic`] if `folder` is the default folder of its kind.
fn ensure_not_default(folder: &Folder, verb: &str, participle: &str) -> Result<(), MetroError> {
    if is_default_folder(folder, folder.kind()) {
        return Err(MetroError::Generic(format!(
            "cannot {verb} folder {}: {:?} is the default folder for new {} and cannot be {participle}",
            folder.id(),
            folder.name(),
            DefaultFolder::of(folder.kind()).contents
        )));
    }
    Ok(())
}

/// Load a folder by ID, failing with [`MetroError::NotFound`] if it is absent.
///
/// Mutating functions call this inside their `IMMEDIATE` transaction (a
/// [`Transaction`] derefs to [`Connection`]) so the existence and
/// default-folder checks are atomic with the write that follows. So does the
/// check of the folder a feed or saved item is put in ([`ensure_folder_kind`]).
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no folder has the given ID.
/// - [`MetroError::Generic`] if the database query fails or the stored row is
///   invalid.
pub(crate) fn folder_by_id(conn: &Connection, id: FolderId) -> Result<Folder, MetroError> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, name, kind FROM folders WHERE id = ?1",
            params![id.inner()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    let (row_id, name, kind_text) =
        row.ok_or_else(|| MetroError::NotFound(format!("folder {id} not found")))?;
    folder_from_columns(row_id, name, &kind_text)
}

/// Verify that a folder exists and is of the given kind, before something is
/// put in it.
///
/// Writers call it inside their transaction, so that the check cannot race
/// with a concurrent folder deletion.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no folder has the given ID.
/// - [`MetroError::Usage`] if the folder is of the other kind.
/// - [`MetroError::Generic`] if the stored folder is invalid.
pub(crate) fn ensure_folder_kind(
    conn: &Connection,
    id: FolderId,
    kind: FolderKind,
) -> Result<(), MetroError> {
    let actual = folder_by_id(conn, id)?.kind();
    if actual != kind {
        return Err(MetroError::Usage(format!(
            "folder {id} is a {actual} folder; {} must belong to a {kind} folder",
            DefaultFolder::of(kind).contents
        )));
    }
    Ok(())
}

/// Build a [`Folder`] from its stored database columns.
///
/// Returns an error when the stored kind text is not a valid folder kind or
/// the stored row id is negative; both indicate a corrupted or unmigrated
/// database.
fn folder_from_columns(row_id: i64, name: String, kind_text: &str) -> Result<Folder, MetroError> {
    let kind = FolderKind::from_str(kind_text).map_err(|_| {
        MetroError::Generic(format!(
            "invalid folder kind {kind_text:?} stored in database"
        ))
    })?;
    let id = rows::folder_id_from_row_id(row_id)?;
    Ok(Folder::new(id, name, kind))
}

/// Look up a folder by kind and name, with the stored casing in the result.
///
/// The one definition of "the same folder name", shared by [`find_folder`],
/// [`rename_folder`] and every creation: names are compared ASCII
/// case-insensitively within a kind. `name` must already be trimmed.
///
/// # Errors
///
/// [`MetroError::Generic`] if the database query fails or the stored row is
/// invalid.
fn folder_by_name(
    conn: &Connection,
    name: &str,
    kind: FolderKind,
) -> Result<Option<Folder>, MetroError> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, name FROM folders WHERE kind = ?1 AND lower(name) = lower(?2)",
            params![kind.as_str(), name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(row_id, stored_name)| {
        Ok(Folder::new(
            rows::folder_id_from_row_id(row_id)?,
            stored_name,
            kind,
        ))
    })
    .transpose()
}

/// Insert a new folder row inside an open transaction and return its ID.
///
/// The name must already be trimmed and validated non-empty by the caller.
/// The caller owns the transaction: on error it rolls back and the row is
/// never persisted; on success the caller commits.
fn insert_folder(
    tx: &Transaction<'_>,
    name: &str,
    kind: FolderKind,
) -> Result<FolderId, MetroError> {
    tx.execute(
        "INSERT INTO folders (name, kind) VALUES (?1, ?2)",
        params![name, kind.as_str()],
    )?;
    rows::folder_id_from_row_id(tx.last_insert_rowid())
}

/// What a creation does when a folder with the same (kind, name) exists.
///
/// Shared by [`create_folder`] (idempotent, used by [`ensure_default`] and
/// feed subscription) and [`create_new_folder`] (strict, used by the
/// user-facing `folders add` command) so both run the exact same
/// validation, lookup and insert inside one `IMMEDIATE` transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnExisting {
    /// Return the existing folder's ID.
    Reuse,
    /// Fail with a conflict error.
    Reject,
}

/// Validate and trim the name of a folder to create, or the new name of one.
///
/// Every function that stores a folder name applies it. Callers that must
/// reject a bad name before doing anything else can call it up front.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty or longer than
///   [`MAX_FOLDER_NAME_BYTES`].
pub fn validated_name(name: &str) -> Result<&str, MetroError> {
    let name = trimmed_name(name)?;
    check_name_length(name).map_err(MetroError::Usage)?;
    Ok(name)
}

/// Check that a folder name is not longer than [`MAX_FOLDER_NAME_BYTES`].
///
/// The one definition of the limit, shared by [`validated_name`] and the OPML
/// parser. The caller picks the class of the error, and trims the name first
/// if the spaces around it do not count.
///
/// # Errors
///
/// Returns a description of the problem if the name is too long.
pub(crate) fn check_name_length(name: &str) -> Result<(), String> {
    if name.len() > MAX_FOLDER_NAME_BYTES {
        return Err(format!(
            "the folder name has {} bytes, more than the {MAX_FOLDER_NAME_BYTES} allowed",
            name.len()
        ));
    }
    Ok(())
}

/// Trim the name of a folder to look up. Its length does not matter, see the
/// module documentation.
///
/// [`find_folder`] applies it. Callers that must reject a blank name before
/// opening the database can call it up front.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty.
pub fn trimmed_name(name: &str) -> Result<&str, MetroError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(MetroError::Usage(
            "folder name must not be empty".to_string(),
        ));
    }
    Ok(name)
}

/// Look up or insert a folder inside the caller's write transaction.
///
/// The one implementation behind every folder creation. `name` must already
/// be validated with [`validated_name`]. Returns the stored folder, whose name
/// keeps the casing of its first creation. The caller commits.
///
/// # Errors
///
/// - [`MetroError::Generic`] if the folder exists and `on_existing` is
///   [`OnExisting::Reject`], or if the database lookup or insert fails.
fn create_folder_in(
    tx: &Transaction<'_>,
    name: &str,
    kind: FolderKind,
    on_existing: OnExisting,
) -> Result<Folder, MetroError> {
    match (folder_by_name(tx, name, kind)?, on_existing) {
        (None, _) => Ok(Folder::new(insert_folder(tx, name, kind)?, name, kind)),
        (Some(folder), OnExisting::Reuse) => Ok(folder),
        (Some(_), OnExisting::Reject) => Err(MetroError::Generic(format!(
            "a {kind} folder named {name:?} already exists"
        ))),
    }
}

/// Shared implementation of [`create_folder`] and [`create_new_folder`]:
/// [`create_folder_in`] in its own `IMMEDIATE` transaction.
fn create_folder_with(
    conn: &mut Connection,
    name: &str,
    kind: FolderKind,
    on_existing: OnExisting,
) -> Result<Folder, MetroError> {
    let name = validated_name(name)?;

    // IMMEDIATE takes the write lock up front so the duplicate check and the
    // insert are atomic with respect to other processes. An error drops the
    // transaction, which rolls it back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let folder = create_folder_in(&tx, name, kind, on_existing)?;
    tx.commit()?;
    Ok(folder)
}

/// Find the feed folder called `name`, or create it, inside the caller's
/// write transaction.
///
/// For callers that create folders as part of a larger write: if they roll
/// back, the folder disappears with the rest. Same name rules as
/// [`create_folder`] (trimmed, ASCII case-insensitive). A saved folder of the
/// same name is ignored, since the two namespaces are separate. Returns the
/// stored folder, whose name keeps the casing of its first creation.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty or too long.
/// - [`MetroError::Generic`] if the database lookup or insert fails.
pub(crate) fn find_or_create_feed_folder_in(
    tx: &Transaction<'_>,
    name: &str,
) -> Result<Folder, MetroError> {
    create_folder_in(
        tx,
        validated_name(name)?,
        FolderKind::Feeds,
        OnExisting::Reuse,
    )
}

/// Find the default folder of the given kind, or create it, inside the caller's
/// write transaction, so that a folder created for a write that is rolled back
/// does not outlive it.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database lookup or insert fails.
pub(crate) fn ensure_default_in(
    tx: &Transaction<'_>,
    kind: FolderKind,
) -> Result<Folder, MetroError> {
    create_folder_in(tx, DefaultFolder::of(kind).name, kind, OnExisting::Reuse)
}

/// The folder of a new feed or saved item: `requested`, or the default folder
/// of the given kind, created inside the caller's write transaction if needed.
///
/// Call it once the feed or item is known to be new, so that neither a
/// duplicate nor a failed insert leaves an empty folder. `requested` is not
/// checked here, not even its kind: the caller does it, or the insertion.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database lookup or insert fails.
pub(crate) fn requested_or_default_in(
    tx: &Transaction<'_>,
    requested: Option<FolderId>,
    kind: FolderKind,
) -> Result<FolderId, MetroError> {
    match requested {
        Some(id) => Ok(id),
        None => Ok(ensure_default_in(tx, kind)?.id()),
    }
}

/// Create a folder, or return the existing folder's ID if it already exists.
///
/// The name is trimmed before use, and must be neither empty nor longer than
/// [`MAX_FOLDER_NAME_BYTES`]. Names are compared case-insensitively (ASCII
/// only) within the given kind, so this function is idempotent: creating
/// `"Tech"` twice yields the same folder, and a `Feeds` folder never collides
/// with a `Saved` folder of the same name. The display casing of the first
/// creation is preserved for later listings.
///
/// Use [`create_new_folder`] instead when an existing folder must be
/// reported as an error (the `folders add` command).
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty or too long.
/// - [`MetroError::Generic`] if the database lookup or insert fails.
pub fn create_folder(
    conn: &mut Connection,
    name: &str,
    kind: FolderKind,
) -> Result<FolderId, MetroError> {
    create_folder_with(conn, name, kind, OnExisting::Reuse).map(|folder| folder.id())
}

/// Create a folder, failing if one with the same (kind, name) already exists,
/// and return the stored [`Folder`] (trimmed name, new ID).
///
/// Same name rules as [`create_folder`] (trimmed, neither empty nor too long,
/// ASCII case-insensitive within a kind), but strict: this is the user-facing
/// creation behind `metro folders add`, whose contract (`feeds-cli` spec,
/// "Duplicate folder name fails") is to report a duplicate instead of
/// silently succeeding. The duplicate check and the insert run in one
/// `IMMEDIATE` transaction, so two concurrent callers cannot both succeed.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty or too long.
/// - [`MetroError::Generic`] if a folder of the same kind already uses the
///   name (the same variant [`rename_folder`] uses for name conflicts), or
///   if the database lookup or insert fails.
pub fn create_new_folder(
    conn: &mut Connection,
    name: &str,
    kind: FolderKind,
) -> Result<Folder, MetroError> {
    create_folder_with(conn, name, kind, OnExisting::Reject)
}

/// Find a folder of the given kind by name.
///
/// The name is trimmed and compared case-insensitively (ASCII only), exactly
/// like the duplicate check of [`create_folder`], so any spelling a user
/// could have created the folder with resolves to it. This is how frontends
/// turn a user-supplied folder name (`metro folders rename Tech …`,
/// `--folder Tech`) into the [`FolderId`] the mutating functions take.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed name is empty.
/// - [`MetroError::NotFound`] if no folder of that kind uses the name.
/// - [`MetroError::Generic`] if the database query fails or the stored row
///   is invalid.
pub fn find_folder(conn: &Connection, name: &str, kind: FolderKind) -> Result<Folder, MetroError> {
    let name = trimmed_name(name)?;
    folder_by_name(conn, name, kind)?
        .ok_or_else(|| MetroError::NotFound(format!("no {kind} folder named {name:?}")))
}

/// List all folders of the given kind, sorted by name.
///
/// Sorting is alphabetical and case-insensitive (`ORDER BY lower(name)`),
/// with the stored display casing as a deterministic tie-breaker.
///
/// # Errors
///
/// - [`MetroError::Generic`] if the database query fails or a stored row is
///   invalid (unknown kind text or negative row id).
pub fn list_folders(conn: &Connection, kind: FolderKind) -> Result<Vec<Folder>, MetroError> {
    let mut stmt = conn
        .prepare("SELECT id, name, kind FROM folders WHERE kind = ?1 ORDER BY lower(name), name")?;
    let rows = stmt.query_map(params![kind.as_str()], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;

    let mut folders = Vec::new();
    for row in rows {
        let (row_id, name, kind_text) = row?;
        folders.push(folder_from_columns(row_id, name, &kind_text)?);
    }
    Ok(folders)
}

/// Rename a folder.
///
/// The new name is trimmed before use, and must be neither empty nor longer
/// than [`MAX_FOLDER_NAME_BYTES`]. Renaming to the folder's own name (including
/// a differently-cased variant of it) succeeds as a no-op. Renaming fails when
/// another folder of the same kind already uses the new name (compared
/// case-insensitively, ASCII only).
///
/// The default folder of each kind ([`DefaultFolder`]) cannot be renamed, not
/// even to a differently-cased spelling of its own name. Renaming another
/// folder to the name of a default one is only subject to the name-conflict
/// rule above.
///
/// # Errors
///
/// - [`MetroError::Usage`] if the trimmed new name is empty or too long.
/// - [`MetroError::NotFound`] if no folder exists with the given ID.
/// - [`MetroError::Generic`] if the folder is a default folder, if the new
///   name conflicts with an existing folder of the same kind, or if the
///   database update fails.
pub fn rename_folder(
    conn: &mut Connection,
    id: FolderId,
    new_name: &str,
) -> Result<(), MetroError> {
    let new_name = validated_name(new_name)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    // The default-folder guard and the conflict check need the folder's name
    // and kind; fetch them inside the transaction.
    let folder = folder_by_id(&tx, id)?;
    ensure_not_default(&folder, "rename", "renamed")?;

    // The folder itself may already have the name, in another casing.
    let same_name = folder_by_name(&tx, new_name, folder.kind())?;
    if same_name.is_some_and(|other| other.id() != id) {
        return Err(MetroError::Generic(format!(
            "cannot rename folder {id} to {new_name:?}: a folder of the same kind already uses that name"
        )));
    }

    tx.execute(
        "UPDATE folders SET name = ?1 WHERE id = ?2",
        params![new_name, id.inner()],
    )?;
    tx.commit()?;
    Ok(())
}

/// Delete a folder.
///
/// Deletion is refused while the folder still contains feeds, so the
/// schema's `ON DELETE CASCADE` never silently removes subscriptions or
/// their entries. It is refused too while the folder contains saved items.
/// Archived ones count: they are kept for good.
///
/// The default folder of each kind ([`DefaultFolder`]) is never deleted, even
/// when empty: it is where what is added without an explicit folder goes.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no folder exists with the given ID.
/// - [`MetroError::Generic`] if the folder is a default folder, if it still
///   contains feeds or saved items, or if the database delete fails.
pub fn delete_folder(conn: &mut Connection, id: FolderId) -> Result<(), MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let folder = folder_by_id(&tx, id)?;
    ensure_not_default(&folder, "delete", "deleted")?;

    let (feeds, items): (u64, u64) = tx.query_row(
        "SELECT (SELECT COUNT(*) FROM feeds WHERE folder_id = ?1),
                (SELECT COUNT(*) FROM saved_items WHERE folder_id = ?1)",
        params![id.inner()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    // Archived items are not in the list of the queue, so the message says that
    // they count.
    for (count, contents) in [
        (feeds, "feed(s)"),
        (items, "saved item(s), archived ones included"),
    ] {
        if count > 0 {
            return Err(MetroError::Generic(format!(
                "cannot delete folder {id}: it still contains {count} {contents}; move or remove them first"
            )));
        }
    }

    tx.execute("DELETE FROM folders WHERE id = ?1", params![id.inner()])?;
    tx.commit()?;
    Ok(())
}

/// Ensure the default feed folder `Unsorted` exists, returning its ID.
///
/// Creates [`DefaultFolder::FEEDS`] on first use and returns the existing
/// folder's ID on every subsequent call. The folder is committed at once: a
/// write that adds a feed to it uses `ensure_default_in` instead, so that the
/// folder is only created together with the feed. The folder is protected from
/// deletion and renaming (see [`delete_folder`] and [`rename_folder`]).
///
/// # Errors
///
/// Same as [`create_folder`].
pub fn ensure_default(conn: &mut Connection) -> Result<FolderId, MetroError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let folder = ensure_default_in(&tx, FolderKind::Feeds)?;
    tx.commit()?;
    Ok(folder.id())
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::test_utils;

    /// Insert a minimal feed row into the given folder using direct SQL.
    ///
    /// Folder deletion tests build the "non-empty folder" state directly so
    /// they stay focused on folder semantics instead of depending on the feed
    /// management API.
    fn insert_feed_row(conn: &Connection, folder_row_id: u64) {
        conn.execute(
            "INSERT INTO feeds (url, title, site_url, kind, folder_id) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                format!("https://example.com/feed/{folder_row_id}"),
                "Example Feed",
                "https://example.com",
                "rss",
                folder_row_id
            ],
        )
        .unwrap();
    }

    #[test]
    fn test_create_folder_returns_new_id() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        assert!(id.inner() > 0);

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].id(), id);
        assert_eq!(folders[0].name(), "Tech");
    }

    #[test]
    fn test_create_folder_duplicate_returns_existing_id() {
        let mut conn = test_utils::test_conn();
        let first = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let second = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        assert_eq!(first, second);

        // No duplicate row was created.
        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
    }

    #[test]
    fn test_create_folder_same_name_different_kinds_are_separate() {
        let mut conn = test_utils::test_conn();
        let feeds_id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let saved_id = create_folder(&mut conn, "Tech", FolderKind::Saved).unwrap();
        assert_ne!(feeds_id, saved_id);

        // Each namespace holds exactly one folder.
        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap().len(), 1);
        assert_eq!(list_folders(&conn, FolderKind::Saved).unwrap().len(), 1);
    }

    #[test]
    fn test_create_folder_case_insensitive_preserves_first_casing() {
        let mut conn = test_utils::test_conn();
        let first = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let second = create_folder(&mut conn, "TECH", FolderKind::Feeds).unwrap();
        assert_eq!(first, second);

        // The display casing of the first creation is preserved.
        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name(), "Tech");
    }

    #[test]
    fn test_create_folder_trims_surrounding_whitespace() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "  Tech  ", FolderKind::Feeds).unwrap();

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name(), "Tech");
        assert_eq!(folders[0].id(), id);
    }

    #[test]
    fn test_create_folder_empty_name_rejected() {
        let mut conn = test_utils::test_conn();
        assert!(matches!(
            create_folder(&mut conn, "", FolderKind::Feeds),
            Err(MetroError::Usage(_))
        ));
        assert!(matches!(
            create_folder(&mut conn, "   ", FolderKind::Feeds),
            Err(MetroError::Usage(_))
        ));
    }

    #[test]
    fn test_list_folders_sorted_case_insensitive() {
        let mut conn = test_utils::test_conn();
        create_folder(&mut conn, "banana", FolderKind::Feeds).unwrap();
        create_folder(&mut conn, "Apple", FolderKind::Feeds).unwrap();
        create_folder(&mut conn, "Cherry", FolderKind::Feeds).unwrap();

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        let names: Vec<&str> = folders.iter().map(Folder::name).collect();
        assert_eq!(names, vec!["Apple", "banana", "Cherry"]);
    }

    #[test]
    fn test_list_folders_empty() {
        let conn = test_utils::test_conn();
        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 0);
    }

    #[test]
    fn test_list_folders_filters_by_kind() {
        let mut conn = test_utils::test_conn();
        create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        create_folder(&mut conn, "Tech", FolderKind::Saved).unwrap();

        let feeds = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].kind(), FolderKind::Feeds);

        let saved = list_folders(&conn, FolderKind::Saved).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].kind(), FolderKind::Saved);
    }

    #[test]
    fn test_rename_folder_succeeds() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();

        rename_folder(&mut conn, id, "Technology").unwrap();

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name(), "Technology");
        assert_eq!(folders[0].id(), id);
    }

    #[test]
    fn test_rename_folder_to_duplicate_name_fails() {
        let mut conn = test_utils::test_conn();
        let tech_id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        create_folder(&mut conn, "News", FolderKind::Feeds).unwrap();

        // Renaming "Tech" to the existing "News" conflicts...
        assert!(matches!(
            rename_folder(&mut conn, tech_id, "News"),
            Err(MetroError::Generic(_))
        ));
        // ...including with different casing (case-insensitive names).
        assert!(matches!(
            rename_folder(&mut conn, tech_id, "NEWS"),
            Err(MetroError::Generic(_))
        ));

        // Both folders are untouched.
        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 2);
    }

    #[test]
    fn test_rename_folder_to_same_kind_name_in_other_namespace_ok() {
        // A Saved folder named "News" does not conflict with renaming a
        // Feeds folder to "News": separate namespaces.
        let mut conn = test_utils::test_conn();
        let feeds_id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        create_folder(&mut conn, "News", FolderKind::Saved).unwrap();

        rename_folder(&mut conn, feeds_id, "News").unwrap();

        let feeds = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].name(), "News");
    }

    #[test]
    fn test_rename_folder_to_own_name_is_noop() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();

        rename_folder(&mut conn, id, "tech").unwrap();

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].id(), id);
    }

    #[test]
    fn test_rename_folder_nonexistent_not_found() {
        let mut conn = test_utils::test_conn();
        assert!(matches!(
            rename_folder(&mut conn, FolderId::new(999), "Whatever"),
            Err(MetroError::NotFound(_))
        ));
    }

    #[test]
    fn test_rename_folder_empty_name_rejected() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        assert!(matches!(
            rename_folder(&mut conn, id, "   "),
            Err(MetroError::Usage(_))
        ));
    }

    #[test]
    fn test_delete_folder_empty_succeeds() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();

        delete_folder(&mut conn, id).unwrap();

        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap().len(), 0);
    }

    #[test]
    fn test_delete_folder_non_empty_fails() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        insert_feed_row(&conn, id.inner());

        let result = delete_folder(&mut conn, id);
        assert!(matches!(result, Err(MetroError::Generic(ref msg)) if msg.contains("feed")));

        // The folder and its feed are still there.
        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    #[test]
    fn test_delete_folder_nonexistent_not_found() {
        let mut conn = test_utils::test_conn();
        assert!(matches!(
            delete_folder(&mut conn, FolderId::new(999)),
            Err(MetroError::NotFound(_))
        ));
    }

    #[test]
    fn test_ensure_default_creates_unsorted_feeds_folder() {
        let mut conn = test_utils::test_conn();
        let id = ensure_default(&mut conn).unwrap();
        assert!(id.inner() > 0);

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name(), "Unsorted");
        assert_eq!(folders[0].kind(), FolderKind::Feeds);
        assert_eq!(folders[0].id(), id);
    }

    #[test]
    fn test_ensure_default_is_idempotent() {
        let mut conn = test_utils::test_conn();
        let first = ensure_default(&mut conn).unwrap();
        let second = ensure_default(&mut conn).unwrap();
        assert_eq!(first, second);

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
    }

    #[test]
    fn test_delete_default_folder_refused() {
        let mut conn = test_utils::test_conn();
        let id = ensure_default(&mut conn).unwrap();

        // Refused even though it is empty, with the non-empty-deletion variant.
        let err = delete_folder(&mut conn, id).unwrap_err();
        assert!(
            matches!(err, MetroError::Generic(ref msg) if msg.contains("default")),
            "got {err:?}"
        );
        assert_eq!(err.exit_code(), 1);

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].id(), id);
    }

    #[test]
    fn test_delete_default_folder_refused_with_other_casing() {
        // A user-created "unsorted" is reused by ensure_default, so it is the
        // default folder too.
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "unsorted", FolderKind::Feeds).unwrap();
        assert_eq!(ensure_default(&mut conn).unwrap(), id);

        assert!(matches!(
            delete_folder(&mut conn, id),
            Err(MetroError::Generic(_))
        ));
        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap().len(), 1);
    }

    #[test]
    fn test_rename_default_folder_refused() {
        let mut conn = test_utils::test_conn();
        let id = ensure_default(&mut conn).unwrap();

        // Neither a new name nor a re-casing of its own name is allowed.
        for new_name in ["Inbox", "UNSORTED"] {
            let err = rename_folder(&mut conn, id, new_name).unwrap_err();
            assert!(
                matches!(err, MetroError::Generic(ref msg) if msg.contains("default")),
                "{new_name}: got {err:?}"
            );
        }

        let folders = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name(), "Unsorted");
    }

    #[test]
    fn test_default_protection_leaves_other_folders_unaffected() {
        let mut conn = test_utils::test_conn();
        ensure_default(&mut conn).unwrap();
        let tech = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        // A saved folder named "Unsorted" is not the default folder.
        let saved = create_folder(&mut conn, "Unsorted", FolderKind::Saved).unwrap();

        rename_folder(&mut conn, tech, "Technology").unwrap();
        delete_folder(&mut conn, tech).unwrap();
        rename_folder(&mut conn, saved, "Later").unwrap();
        delete_folder(&mut conn, saved).unwrap();

        let feeds = list_folders(&conn, FolderKind::Feeds).unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].name(), "Unsorted");
        assert_eq!(list_folders(&conn, FolderKind::Saved).unwrap(), []);
    }

    #[test]
    fn test_rename_other_folder_to_default_name_conflicts() {
        let mut conn = test_utils::test_conn();
        ensure_default(&mut conn).unwrap();
        let tech = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();

        // Governed by the ordinary conflict rule, not the protection.
        let err = rename_folder(&mut conn, tech, "unsorted").unwrap_err();
        assert!(
            matches!(err, MetroError::Generic(ref msg) if msg.contains("already uses")),
            "got {err:?}"
        );
    }

    #[test]
    fn test_rename_other_folder_to_default_name_without_default_succeeds() {
        // Before the default exists, "Unsorted" is a free name; the renamed
        // folder then becomes the default that ensure_default reuses.
        let mut conn = test_utils::test_conn();
        let tech = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        rename_folder(&mut conn, tech, "Unsorted").unwrap();
        assert_eq!(ensure_default(&mut conn).unwrap(), tech);
    }

    /// The name of a default folder means nothing in the other kind.
    #[test]
    fn test_default_folder_is_recognized_within_its_kind() {
        for (name, kind, default_kind) in [
            ("unsorted", FolderKind::Feeds, Some(FolderKind::Feeds)),
            ("SAVED", FolderKind::Saved, Some(FolderKind::Saved)),
            ("Unsorted", FolderKind::Saved, None),
            ("Saved", FolderKind::Feeds, None),
            ("Tech", FolderKind::Feeds, None),
        ] {
            let folder = Folder::new(FolderId::new(1), name, kind);
            for &asked in FolderKind::ALL {
                assert_eq!(
                    is_default_folder(&folder, asked),
                    default_kind == Some(asked),
                    "{folder:?}, asked for {asked}"
                );
            }
        }
    }

    /// The default saved folder, created as a save without a folder does.
    fn default_saved_folder(conn: &mut Connection) -> Folder {
        let tx = write_transaction(conn);
        let folder = ensure_default_in(&tx, FolderKind::Saved).unwrap();
        tx.commit().unwrap();
        folder
    }

    #[test]
    fn test_default_saved_folder_is_created_once() {
        let mut conn = test_utils::test_conn();

        let folder = default_saved_folder(&mut conn);

        assert_eq!(folder.name(), "Saved");
        assert_eq!(folder.kind(), FolderKind::Saved);
        assert_eq!(default_saved_folder(&mut conn), folder);
        assert_eq!(list_folders(&conn, FolderKind::Saved).unwrap(), [folder]);
        // The two kinds do not share their default folder.
        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap(), []);
    }

    #[test]
    fn test_default_saved_folder_reuses_other_casing() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "saved", FolderKind::Saved).unwrap();

        let folder = default_saved_folder(&mut conn);

        assert_eq!(folder, Folder::new(id, "saved", FolderKind::Saved));
        assert_eq!(list_folders(&conn, FolderKind::Saved).unwrap().len(), 1);
    }

    #[test]
    fn test_requested_or_default_in_uses_the_default_of_the_kind() {
        let mut conn = test_utils::test_conn();
        let later = create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        let tx = write_transaction(&mut conn);

        // A requested folder creates no default one.
        assert_eq!(
            requested_or_default_in(&tx, Some(later), FolderKind::Saved).unwrap(),
            later
        );
        assert_eq!(list_folders(&tx, FolderKind::Saved).unwrap().len(), 1);

        let saved = requested_or_default_in(&tx, None, FolderKind::Saved).unwrap();
        let unsorted = requested_or_default_in(&tx, None, FolderKind::Feeds).unwrap();
        assert_eq!(
            folder_by_id(&tx, saved).unwrap(),
            Folder::new(saved, "Saved", FolderKind::Saved)
        );
        assert_eq!(
            folder_by_id(&tx, unsorted).unwrap(),
            Folder::new(unsorted, "Unsorted", FolderKind::Feeds)
        );
    }

    /// Whatever its casing, and even when it is empty.
    #[test]
    fn test_default_saved_folder_is_protected() {
        for name in ["Saved", "sAVED"] {
            let mut conn = test_utils::test_conn();
            let id = create_folder(&mut conn, name, FolderKind::Saved).unwrap();

            for error in [
                delete_folder(&mut conn, id).unwrap_err(),
                rename_folder(&mut conn, id, "Later").unwrap_err(),
                rename_folder(&mut conn, id, "SAVED").unwrap_err(),
            ] {
                assert_eq!(error.exit_code(), 1, "{error}");
                let expected = format!("{name:?} is the default folder for new saved items");
                assert!(error.to_string().contains(&expected), "{error}");
            }

            assert_eq!(
                list_folders(&conn, FolderKind::Saved).unwrap(),
                [Folder::new(id, name, FolderKind::Saved)]
            );
        }
    }

    #[test]
    fn test_feed_folder_named_saved_is_not_protected() {
        let mut conn = test_utils::test_conn();
        default_saved_folder(&mut conn);
        let renamed = create_folder(&mut conn, "Saved", FolderKind::Feeds).unwrap();
        rename_folder(&mut conn, renamed, "Tech").unwrap();
        let deleted = create_folder(&mut conn, "Saved", FolderKind::Feeds).unwrap();
        delete_folder(&mut conn, deleted).unwrap();

        assert_eq!(
            stored_folders(&conn),
            [
                ("Saved".to_string(), "saved".to_string()),
                ("Tech".to_string(), "feeds".to_string())
            ]
        );
    }

    #[test]
    fn test_rename_other_folder_to_default_saved_name() {
        let mut conn = test_utils::test_conn();
        let later = create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();

        // Before the default folder exists, its name is free. The renamed
        // folder becomes the default one.
        rename_folder(&mut conn, later, "saved").unwrap();
        assert_eq!(default_saved_folder(&mut conn).id(), later);

        let other = create_folder(&mut conn, "Other", FolderKind::Saved).unwrap();
        let error = rename_folder(&mut conn, other, "SAVED").unwrap_err();
        assert_eq!(error.exit_code(), 1, "{error}");
        assert!(error.to_string().contains("already uses"), "{error}");
    }

    #[test]
    fn test_delete_folder_with_saved_items_fails() {
        for is_archived in [false, true] {
            let mut conn = test_utils::test_conn();
            let id = create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
            test_utils::insert_saved_item(&conn, id, is_archived);

            let error = delete_folder(&mut conn, id).unwrap_err();

            // Our own message, and not the one of the foreign key.
            assert!(
                matches!(error, MetroError::Generic(ref message)
                    if message.contains("still contains 1 saved item(s)")),
                "archived: {is_archived}, got {error:?}"
            );
            assert_eq!(list_folders(&conn, FolderKind::Saved).unwrap().len(), 1);
            assert_eq!(test_utils::row_count(&conn, "saved_items"), 1);
        }
    }

    /// The items of another folder do not count.
    #[test]
    fn test_delete_empty_saved_folder_succeeds() {
        let mut conn = test_utils::test_conn();
        let later = create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        let empty = create_folder(&mut conn, "Empty", FolderKind::Saved).unwrap();
        test_utils::insert_saved_item(&conn, later, false);

        delete_folder(&mut conn, empty).unwrap();

        assert_eq!(
            list_folders(&conn, FolderKind::Saved).unwrap(),
            [Folder::new(later, "Later", FolderKind::Saved)]
        );
    }

    #[test]
    fn test_create_new_folder_creates() {
        let mut conn = test_utils::test_conn();
        let created = create_new_folder(&mut conn, "  Tech ", FolderKind::Feeds).unwrap();
        assert_eq!(created.name(), "Tech");
        assert_eq!(created.kind(), FolderKind::Feeds);
        let found = find_folder(&conn, "Tech", FolderKind::Feeds).unwrap();
        assert_eq!(found, created);
    }

    #[test]
    fn test_create_new_folder_duplicate_rejected_case_insensitive() {
        let mut conn = test_utils::test_conn();
        create_new_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let err = create_new_folder(&mut conn, " tech ", FolderKind::Feeds).unwrap_err();
        assert!(matches!(err, MetroError::Generic(_)), "got {err:?}");
        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap().len(), 1);
    }

    #[test]
    fn test_create_new_folder_other_kind_is_separate() {
        let mut conn = test_utils::test_conn();
        create_new_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        create_new_folder(&mut conn, "Tech", FolderKind::Saved).unwrap();
    }

    #[test]
    fn test_create_new_folder_empty_name_rejected() {
        let mut conn = test_utils::test_conn();
        let err = create_new_folder(&mut conn, "  ", FolderKind::Feeds).unwrap_err();
        assert!(matches!(err, MetroError::Usage(_)), "got {err:?}");
    }

    #[test]
    fn test_find_folder_case_insensitive_returns_stored_casing() {
        let mut conn = test_utils::test_conn();
        let id = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let folder = find_folder(&conn, "  TECH ", FolderKind::Feeds).unwrap();
        assert_eq!(folder.id(), id);
        assert_eq!(folder.name(), "Tech");
        assert_eq!(folder.kind(), FolderKind::Feeds);
    }

    #[test]
    fn test_find_folder_wrong_kind_not_found() {
        let mut conn = test_utils::test_conn();
        create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let err = find_folder(&conn, "Tech", FolderKind::Saved).unwrap_err();
        assert!(matches!(err, MetroError::NotFound(_)), "got {err:?}");
    }

    /// The limit is in bytes, after trimming.
    #[test]
    fn test_overlong_name_is_rejected_by_every_write() {
        let mut conn = test_utils::test_conn();
        let longest = "é".repeat(MAX_FOLDER_NAME_BYTES / 2);
        let id = create_folder(&mut conn, &format!("  {longest} "), FolderKind::Feeds).unwrap();

        let too_long = format!("{longest}x");
        for error in [
            create_folder(&mut conn, &too_long, FolderKind::Feeds).unwrap_err(),
            create_new_folder(&mut conn, &too_long, FolderKind::Saved).unwrap_err(),
            rename_folder(&mut conn, id, &too_long).unwrap_err(),
        ] {
            assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
            assert!(error.to_string().contains("1001 bytes"), "{error}");
        }
        assert_eq!(list_folders(&conn, FolderKind::Feeds).unwrap().len(), 1);
    }

    /// A folder that predates the limit can be found, to give it another name.
    #[test]
    fn test_stored_overlong_name_can_be_replaced() {
        let mut conn = test_utils::test_conn();
        let long = "x".repeat(MAX_FOLDER_NAME_BYTES + 1);
        conn.execute(
            "INSERT INTO folders (name, kind) VALUES (?1, 'feeds')",
            params![long],
        )
        .unwrap();

        let folder = find_folder(&conn, &long, FolderKind::Feeds).unwrap();
        rename_folder(&mut conn, folder.id(), "Short").unwrap();

        assert!(find_folder(&conn, "Short", FolderKind::Feeds).is_ok());
    }

    #[test]
    fn test_find_folder_empty_name_rejected() {
        let conn = test_utils::test_conn();
        let err = find_folder(&conn, "", FolderKind::Feeds).unwrap_err();
        assert!(matches!(err, MetroError::Usage(_)), "got {err:?}");
    }

    /// All stored folders as `(name, kind)`, in creation order.
    fn stored_folders(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare("SELECT name, kind FROM folders ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn write_transaction(conn: &mut Connection) -> Transaction<'_> {
        conn.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap()
    }

    #[test]
    fn test_scoped_helpers_leave_nothing_after_rollback() {
        let mut conn = test_utils::test_conn();

        let tx = write_transaction(&mut conn);
        ensure_default_in(&tx, FolderKind::Feeds).unwrap();
        ensure_default_in(&tx, FolderKind::Saved).unwrap();
        find_or_create_feed_folder_in(&tx, "Tech").unwrap();
        assert_eq!(stored_folders(&tx).len(), 3);
        tx.rollback().unwrap();

        assert_eq!(stored_folders(&conn), []);
    }

    #[test]
    fn test_scoped_helpers_are_stored_by_the_callers_commit() {
        let mut conn = test_utils::test_conn();

        let tx = write_transaction(&mut conn);
        let default = ensure_default_in(&tx, FolderKind::Feeds).unwrap();
        let tech = find_or_create_feed_folder_in(&tx, "  Tech ").unwrap();
        // Repeated calls in the same transaction find what it created.
        assert_eq!(ensure_default_in(&tx, FolderKind::Feeds).unwrap(), default);
        assert_eq!(find_or_create_feed_folder_in(&tx, "TECH").unwrap(), tech);
        tx.commit().unwrap();

        assert!(is_default_folder(&default, FolderKind::Feeds));
        assert_eq!(tech.name(), "Tech");
        assert_eq!(
            list_folders(&conn, FolderKind::Feeds).unwrap(),
            [tech, default]
        );
    }

    /// The returned folder carries the stored casing, not the requested one.
    #[test]
    fn test_scoped_helpers_reuse_existing_folders() {
        let mut conn = test_utils::test_conn();
        let default = create_folder(&mut conn, "unsorted", FolderKind::Feeds).unwrap();
        let tech = create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();

        let tx = write_transaction(&mut conn);

        assert_eq!(
            ensure_default_in(&tx, FolderKind::Feeds).unwrap(),
            Folder::new(default, "unsorted", FolderKind::Feeds)
        );
        assert_eq!(
            find_or_create_feed_folder_in(&tx, "tech").unwrap(),
            Folder::new(tech, "Tech", FolderKind::Feeds)
        );
    }

    #[test]
    fn test_find_or_create_feed_folder_in_ignores_saved_folder() {
        let mut conn = test_utils::test_conn();
        let saved = create_folder(&mut conn, "Reading", FolderKind::Saved).unwrap();

        let tx = write_transaction(&mut conn);
        let folder = find_or_create_feed_folder_in(&tx, "Reading").unwrap();

        assert_ne!(folder.id(), saved);
        assert_eq!(folder.kind(), FolderKind::Feeds);
    }

    #[test]
    fn test_find_or_create_feed_folder_in_rejects_blank_name() {
        let mut conn = test_utils::test_conn();
        let tx = write_transaction(&mut conn);

        for name in ["", "  \t"] {
            let error = find_or_create_feed_folder_in(&tx, name).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{name:?}: {error}");
        }

        assert_eq!(stored_folders(&tx), []);
    }
}
