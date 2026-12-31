//! The steps of saving a link, and what they give.

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::lookup::{self, Answer};
use crate::{
    MetroError,
    db::clock,
    http::{page::PageFetcher, video_title::VideoTitles},
    models::{Entry, EntryId, FolderId, FolderKind},
    sites,
    store::{
        content, entries, feeds, folders,
        saved::{self, NewSavedItem, SavedItemInfo, SavedLink},
    },
};

/// What to save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveTarget<'a> {
    /// The link that the user gave.
    Url(&'a str),
    /// The link of this entry. The item is linked to the entry, whose read
    /// state does not change.
    Entry(EntryId),
}

/// What may be requested to save a link.
///
/// Asking for a copy and for no request at once has no meaning, and cannot be
/// expressed: a frontend with a flag for each refuses them together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fetching {
    /// The title, if it is not known.
    #[default]
    Title,
    /// The title, if it is not known, and the article, to keep a copy of it.
    Copy,
    /// Nothing at all.
    Nothing,
}

/// Options of [`save`]. The default saves to the default folder, without a
/// copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SaveOptions<'a> {
    /// Title of the item, which wins over any other. It must not be blank. An
    /// item that exists is renamed, and keeps its title with `None`.
    pub title: Option<&'a str>,
    /// Saved folder to put the item in, or to move it to if it exists. `None`
    /// puts a new item in the default folder, `Saved`, and leaves an existing
    /// one where it is.
    pub folder_id: Option<FolderId>,
    /// What may be requested.
    pub fetching: Fetching,
}

/// What happened to the copy of the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOutcome {
    /// No copy was asked for. An item that exists can have one all the same.
    NotRequested,
    /// The item has just been given its copy.
    Stored,
    /// The item already had a copy, which was kept as it is.
    AlreadyStored,
    /// The link opens in the browser: Metro keeps no text of its site. This is
    /// a success.
    BrowserOnly,
    /// The copy could not be made, for the reason in
    /// [`SaveOutcome::fetch_error`]. The link is saved: this is a partial
    /// success.
    Failed,
}

/// Result of [`save`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveOutcome {
    /// The item as it is now, with its folder and whether it has a copy.
    pub item: SavedItemInfo,
    /// Whether the link was already saved. No item was created then.
    pub duplicate: bool,
    /// Whether the item was moved to the folder asked for. `false` for a new
    /// item, and for one that was already there.
    pub moved: bool,
    /// Whether the item was given the title asked for. `false` for a new item,
    /// and for one that already had this title.
    pub renamed: bool,
    /// What happened to the copy of the item.
    pub copy: CopyOutcome,
    /// Why something that was looked for is missing: the copy when `copy` is
    /// [`CopyOutcome::Failed`], or else the title of a new item, which is then
    /// its URL.
    ///
    /// It can quote remote text, whose control characters a frontend must
    /// filter.
    pub fetch_error: Option<String>,
}

/// A link to save, once checked.
struct Request<'a> {
    link: SavedLink<'a>,
    /// Title given by the user. Never blank.
    given_title: Option<&'a str>,
    /// Title of the entry, for a new item only. Never blank.
    entry_title: Option<&'a str>,
    /// The entry the link comes from, as it was before any request.
    entry: Option<&'a Entry>,
    /// The folder asked for.
    folder_id: Option<FolderId>,
    fetching: Fetching,
    /// Whether a copy of the link would never be shown.
    browser_only: bool,
}

impl Request<'_> {
    /// Whether the item must have a copy.
    fn wants_copy(&self) -> bool {
        self.fetching == Fetching::Copy && !self.browser_only
    }
}

/// The title of a new item.
struct NewTitle {
    text: String,
    /// Why it is the URL of the item, if a better one was looked for.
    missing: Option<String>,
}

/// Check the input of [`save`] without a database or the network.
///
/// It runs the checks that [`save`] makes on what the user typed, so what
/// passes here is only refused there for another reason. Callers that must
/// reject bad input before opening the database can call it up front; [`save`]
/// does not rely on it.
///
/// # Errors
///
/// [`MetroError::Usage`] for a URL that is not an absolute `http(s)` one, or a
/// blank title.
pub fn validate_save_input(target: SaveTarget<'_>, title: Option<&str>) -> Result<(), MetroError> {
    feeds::validate_explicit_title(title)?;
    if let SaveTarget::Url(url) = target {
        saved::normalize_saved_url(url)?;
    }
    Ok(())
}

/// Save a link or the link of an entry, or find the item that has it.
///
/// See the [module documentation](crate::saving) for the steps, the title, and
/// when something is requested. A new item is unread and not archived. An item
/// that exists keeps its URL and state: it is only moved if a folder is given,
/// renamed if a title is given, and given a copy if one is asked for and it has
/// none. `conn` must be a migrated connection.
///
/// # Errors
///
/// Nothing is saved nor changed in any of these cases. All but the last two are
/// found before any request.
///
/// - [`MetroError::Usage`] for a URL that is not an absolute `http(s)` one, a
///   blank title, or a folder that is not a saved folder.
/// - [`MetroError::NotFound`] if the entry does not exist.
/// - [`MetroError::Generic`] if the entry has no link, or one that is not an
///   absolute `http(s)` URL.
/// - [`MetroError::NotFound`] if the folder does not exist. It can also be
///   removed during the request.
/// - [`MetroError::Generic`] if a database operation fails.
pub fn save<P: PageFetcher, V: VideoTitles>(
    conn: &mut Connection,
    pages: &P,
    video_titles: &V,
    target: SaveTarget<'_>,
    options: SaveOptions<'_>,
) -> Result<SaveOutcome, MetroError> {
    let given_title = feeds::validate_explicit_title(options.title)?;
    let entry;
    let (link, entry_title, source) = match target {
        SaveTarget::Url(url) => (saved::normalize_saved_url(url)?, None, None),
        SaveTarget::Entry(id) => {
            entry = entries::get_entry(conn, id)?;
            let title = (!entry.title.is_empty()).then_some(entry.title.as_str());
            (entry_link(&entry)?, title, Some(&entry))
        }
    };
    let request = Request {
        browser_only: sites::opens_in_browser(link.url),
        link,
        given_title,
        entry_title,
        entry: source,
        folder_id: options.folder_id,
        fetching: options.fetching,
    };

    let mut answer = None;
    loop {
        if let Some(outcome) = store(conn, &request, answer.as_ref())? {
            return Ok(outcome);
        }
        // With an answer, nothing is missing any more: this runs once at most.
        answer = Some(lookup::ask(
            pages,
            video_titles,
            &request.link,
            request.wants_copy(),
        ));
    }
}

/// The link of an entry, as a link to save.
fn entry_link(entry: &Entry) -> Result<SavedLink<'_>, MetroError> {
    let link = entry.link().ok_or_else(|| entries::no_link(entry.id))?;
    saved::normalize_saved_url(link).map_err(|error| entries::not_a_web_address(entry.id, error))
}

/// Create the item or change the one that exists, in one transaction, with what
/// is known of the link: `answer` is that of the network, if it was asked.
///
/// Returns `None`, and changes nothing, if the network must be asked first.
/// That never happens with an `answer`.
fn store(
    conn: &mut Connection,
    request: &Request<'_>,
    answer: Option<&Answer>,
) -> Result<Option<SaveOutcome>, MetroError> {
    // Returning early drops the transaction, which rolls it back, the default
    // folder included.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // The date of the copy too: the page has been downloaded by now.
    let now = clock::now_unix();
    if let Some(folder_id) = request.folder_id {
        folders::ensure_folder_kind(&tx, folder_id, FolderKind::Saved)?;
    }

    // An entry that is gone gives neither its copy nor its ID, which another
    // entry can have by now.
    let entry_id = match request.entry {
        Some(entry) if entries::is_still_stored(&tx, entry)? => Some(entry.id),
        _ => None,
    };

    let existing = saved::find_item_by_key(&tx, &request.link.key)?;
    let duplicate = existing.is_some();
    let mut moved = false;
    let mut renamed = false;
    let mut fetch_error = None;
    let item = if let Some(existing) = existing {
        if let Some(folder_id) = request.folder_id
            && folder_id != existing.item.folder_id
        {
            saved::move_items_in(&tx, &[existing.item.id], folder_id)?;
            moved = true;
        }
        if let Some(title) = request.given_title
            && title != existing.item.title
        {
            saved::rename_item_in(&tx, existing.item.id, title)?;
            renamed = true;
        }
        existing
    } else {
        let Some(title) = new_title(&tx, request, entry_id, answer)? else {
            return Ok(None);
        };
        fetch_error = title.missing;
        let id = saved::insert_item(
            &tx,
            &NewSavedItem {
                link: &request.link,
                title: &title.text,
                folder_id: request.folder_id,
                source_entry_id: entry_id,
                saved_at: now,
            },
        )?;
        saved::get_item(&tx, id)?
    };

    let Some(copy) = give_copy(&tx, request, entry_id, &item, answer, now)? else {
        return Ok(None);
    };
    if copy == CopyOutcome::Failed {
        fetch_error = answer.and_then(|answer| answer.reason.as_deref().map(str::to_owned));
    }
    let item = saved::get_item(&tx, item.item.id)?;
    tx.commit()?;
    Ok(Some(SaveOutcome {
        item,
        duplicate,
        moved,
        renamed,
        copy,
        fetch_error,
    }))
}

/// Choose the title of a new item, or return `None` if the network must be
/// asked for it. `entry_id` is the entry the link comes from, if it still
/// exists.
fn new_title(
    tx: &Transaction<'_>,
    request: &Request<'_>,
    entry_id: Option<EntryId>,
    answer: Option<&Answer>,
) -> Result<Option<NewTitle>, MetroError> {
    let known = |text: &str| NewTitle {
        text: text.to_owned(),
        missing: None,
    };
    let url_because = |missing: Option<String>| NewTitle {
        text: request.link.url.to_owned(),
        missing,
    };

    if let Some(title) = request.given_title.or(request.entry_title) {
        return Ok(Some(known(title)));
    }
    if request.fetching == Fetching::Nothing {
        return Ok(Some(url_because(None)));
    }
    // The copy of the entry holds the title of its page, if the page has one:
    // there is nothing left to request.
    if let Some(entry_id) = entry_id
        && let Some(copy) = content::load_entry_copy(tx, entry_id)?
    {
        return Ok(Some(copy.title.as_deref().map_or_else(
            || url_because(Some(lookup::no_title().into_message())),
            known,
        )));
    }
    Ok(answer.map(|answer| {
        answer.title.as_deref().map_or_else(
            || url_because(answer.reason.as_deref().map(str::to_owned)),
            known,
        )
    }))
}

/// Give the item the copy asked for, or return `None` if the network must be
/// asked for the article. `entry_id` is the entry the link comes from, if it
/// still exists.
fn give_copy(
    tx: &Transaction<'_>,
    request: &Request<'_>,
    entry_id: Option<EntryId>,
    item: &SavedItemInfo,
    answer: Option<&Answer>,
    now: i64,
) -> Result<Option<CopyOutcome>, MetroError> {
    if request.fetching != Fetching::Copy {
        return Ok(Some(CopyOutcome::NotRequested));
    }
    if request.browser_only {
        return Ok(Some(CopyOutcome::BrowserOnly));
    }
    if item.cached {
        return Ok(Some(CopyOutcome::AlreadyStored));
    }
    let id = item.item.id;
    if let Some(entry_id) = entry_id
        && content::copy_entry_to_item(tx, entry_id, id, now)?
    {
        return Ok(Some(CopyOutcome::Stored));
    }
    let Some(answer) = answer else {
        return Ok(None);
    };
    let Some(copy) = answer.copy() else {
        return Ok(Some(CopyOutcome::Failed));
    };
    content::store_item_copy(tx, id, &copy, now)?;
    Ok(Some(CopyOutcome::Stored))
}
