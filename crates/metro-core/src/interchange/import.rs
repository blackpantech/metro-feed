//! The format-agnostic subscription import engine.
//!
//! [`import_feeds`] takes the items a parser read from a file and subscribes
//! to them the way `metro feeds add` would: every new feed is fetched first,
//! then stored with its real kind, title and entries. It never sees the file
//! itself.
//!
//! # Phases
//!
//! 1. **Plan** (reads only). Each item's URL is normalized as a feed URL and
//!    its folder name is picked. An invalid URL fails the item. A URL that is
//!    already subscribed, or repeats an earlier item, is a duplicate.
//! 2. **Fetch** (no database access). The new feeds are requested
//!    concurrently by the worker pool that refresh uses, without validators.
//!    Duplicates and invalid items cost no request. A fetch that fails, for
//!    any reason including a panic in the fetcher, fails its item.
//! 3. **Write**. The fetched feeds are stored in file order in **one**
//!    `IMMEDIATE` transaction. Any database error rolls all of it back and is
//!    returned.
//!
//! All requests are made before the write lock is taken, so a slow server
//! never blocks another `metro` process. The price is that another process
//! can subscribe to one of the feeds in the meantime, so the write phase
//! checks for duplicates again. That check also finds the `YouTube` channels
//! that only the fetched document identifies (`?user=name` feeds). When no feed was fetched, there is nothing to
//! write and the lock is not taken at all.
//!
//! # Dry run
//!
//! A dry run goes through the same three phases and rolls the transaction
//! back instead of committing it. Its report is therefore the one a real
//! import would give at that moment, down to the IDs of the feeds it would
//! create. It makes the same requests and briefly takes the write lock.
//!
//! # Rules
//!
//! - **Title**: the file's title wins over the title the feed declares, like
//!   an explicit `--title`, because it is the name the user knows. A blank one
//!   counts as no title. The URL host is the last resort. Imported feeds have
//!   a `last_fetch`, so later refreshes do not replace the title.
//! - **Folder**: the override, else the item's folder, else the default
//!   `Unsorted`. Only feed folders are considered; a missing one is created
//!   with the first feed stored in it, so a folder whose feeds are all
//!   duplicates or failures is not. Control characters in the item's folder,
//!   such as a line break, are replaced by spaces: listings show them that way,
//!   and the name must be one the user can type back. A name left blank counts
//!   as no folder, like a blank title. A bad override is an error before any
//!   request, since it is what the user asked for and not a flaw of the file.
//! - **Duplicates** are skipped and reported with the feed they duplicate.
//!   That feed is neither moved nor renamed. The database is always asked
//!   through `store::feeds::find_feed_by_url`, which also recognizes a
//!   `YouTube` channel stored under a non-canonical URL. A repeat of a feed
//!   that could not be imported fails for the same reason, since there is no
//!   feed to point to.
//! - **Entries** outside the default prune window are not stored, as for any
//!   other subscription. They are dropped as soon as their feed is fetched,
//!   since the results of all feeds stay in memory until the write phase.

use std::{borrow::Cow, sync::mpsc::Sender};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::{
    MetroError,
    feed_sync::{self, DEFAULT_CONCURRENCY, FeedFetcher, FeedPreview, FetchRequest, InsertedFeed},
    http::client::FetchResult,
    interchange::model::{
        AddedFeed, ImportItem, ImportOptions, ImportProgress, ImportReport, ItemFailure,
        ParsedImport, SkippedItem,
    },
    models::FeedId,
    parse,
    store::{
        feeds,
        folders::{self, DEFAULT_FOLDER_NAME},
        prune::{DEFAULT_WINDOW_DAYS, EntryWindow},
    },
};

/// Import the subscriptions of a parsed file.
///
/// See the module documentation for the phases and the rules. `conn` must be a
/// migrated connection; only the calling thread uses it.
///
/// Items that cannot be imported do not stop the others: they are listed in
/// [`ImportReport::failed`], after the failures already found by the parser.
///
/// # Errors
///
/// - [`MetroError::Usage`] if [`ImportOptions::folder_override`] is not a valid
///   folder name ([`folders::validated_name`]).
/// - [`MetroError::Generic`] if a database operation fails or a worker thread
///   cannot be spawned.
///
/// Nothing is written then.
pub fn import_feeds<F: FeedFetcher>(
    conn: &mut Connection,
    fetcher: &F,
    parsed: ParsedImport,
    options: &ImportOptions<'_>,
) -> Result<ImportReport, MetroError> {
    let folder_override = options
        .folder_override
        .map(folders::validated_name)
        .transpose()?;
    let ParsedImport { items, failures } = parsed;

    let Plan {
        decisions,
        new_feeds,
    } = {
        // One read transaction, so that every lookup sees the same database.
        // It ends with this block, before any request is made.
        let snapshot = conn.transaction()?;
        plan_items(&snapshot, &items, folder_override)?
    };
    let downloads = fetch_new_feeds(fetcher, new_feeds, options.progress)?;
    let outcomes = store_feeds(conn, downloads, options.dry_run)?;

    Ok(build_report(items, failures, decisions, outcomes))
}

/// Result of the plan phase.
struct Plan<'a> {
    /// What to do with each item, in file order.
    decisions: Vec<Decision>,
    /// The distinct feeds to fetch, in file order.
    new_feeds: Vec<NewFeed<'a>>,
}

/// What the plan phase decided for one item.
enum Decision {
    /// The item is invalid.
    Fail(String),
    /// The item is already subscribed.
    Skip(ExistingFeed),
    /// The item is the new feed at this position in [`Plan::new_feeds`].
    Import(usize),
    /// The item repeats an earlier one, the new feed at this position.
    Repeat(usize),
}

/// A subscribed feed that an item duplicates.
struct ExistingFeed {
    id: FeedId,
    folder: String,
}

/// A feed to fetch.
struct NewFeed<'a> {
    /// Normalized feed URL.
    url: String,
    /// The file's title, trimmed and not blank.
    title: Option<&'a str>,
    /// Name of the target folder, trimmed and not blank; `None` for the
    /// default one.
    folder: Option<Cow<'a, str>>,
}

/// Decide what to do with each item, without writing anything.
///
/// `folder_override` is already validated.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database query fails. Invalid items
/// are decisions, not errors.
fn plan_items<'a>(
    conn: &Connection,
    items: &'a [ImportItem],
    folder_override: Option<&'a str>,
) -> Result<Plan<'a>, MetroError> {
    let mut decisions = Vec::with_capacity(items.len());
    let mut new_feeds: Vec<NewFeed<'a>> = Vec::new();

    for item in items {
        let feed = match validate_item(item, folder_override) {
            Ok(feed) => feed,
            Err(error) => {
                // Without the error class: what is wrong is in the file, not in
                // the way the command was used.
                decisions.push(Decision::Fail(error.into_message()));
                continue;
            }
        };
        if let Some(id) = feeds::find_feed_by_url(conn, &feed.url)? {
            decisions.push(Decision::Skip(existing_feed(conn, id)?));
            continue;
        }
        // A linear search is negligible next to one request per new feed.
        let earlier = new_feeds.iter().position(|new| new.url == feed.url);
        if let Some(position) = earlier {
            decisions.push(Decision::Repeat(position));
        } else {
            decisions.push(Decision::Import(new_feeds.len()));
            new_feeds.push(feed);
        }
    }

    Ok(Plan {
        decisions,
        new_feeds,
    })
}

/// Apply the URL, title and folder rules to one item.
///
/// # Errors
///
/// Returns [`MetroError::Usage`] for an invalid URL or an overlong folder name.
fn validate_item<'a>(
    item: &'a ImportItem,
    folder_override: Option<&'a str>,
) -> Result<NewFeed<'a>, MetroError> {
    let folder = match (folder_override, item.folder.as_deref()) {
        (Some(name), _) => Some(Cow::Borrowed(name)),
        (None, Some(name)) => item_folder_name(name)?,
        (None, None) => None,
    };
    Ok(NewFeed {
        url: feeds::normalize_feed_url(&item.url)?,
        title: parse::non_blank(item.title.as_deref()),
        folder,
    })
}

/// The name of the folder that a file calls `name`, trimmed and with its
/// control characters replaced by spaces; `None` if nothing visible is left.
///
/// # Errors
///
/// Returns [`MetroError::Usage`] if the name is too long.
fn item_folder_name(name: &str) -> Result<Option<Cow<'_, str>>, MetroError> {
    if name.chars().all(|c| c.is_whitespace() || c.is_control()) {
        return Ok(None);
    }
    if !name.contains(char::is_control) {
        return folders::validated_name(name).map(|name| Some(Cow::Borrowed(name)));
    }
    let printable = name.replace(char::is_control, " ");
    folders::validated_name(&printable).map(|name| Some(Cow::Owned(name.to_string())))
}

/// Describe the subscribed feed an item duplicates.
fn existing_feed(conn: &Connection, id: FeedId) -> Result<ExistingFeed, MetroError> {
    let info = feeds::get_feed_info(conn, id)?;
    Ok(ExistingFeed {
        id,
        folder: info.folder_name,
    })
}

/// A new feed whose document has been downloaded.
struct FetchedFeed<'a> {
    /// What the feed will be stored as.
    metadata: FeedPreview,
    /// The fetched document.
    result: FetchResult,
    /// See [`NewFeed::folder`].
    folder: Option<Cow<'a, str>>,
}

/// Fetch the new feeds, [`DEFAULT_CONCURRENCY`] at a time. Returns one outcome per feed, in the
/// same order, where `Err` holds the reason of a failed fetch. Entries that are
/// too old to be stored are left out.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a worker thread cannot be spawned.
fn fetch_new_feeds<'a, F: FeedFetcher>(
    fetcher: &F,
    new_feeds: Vec<NewFeed<'a>>,
    progress: Option<&Sender<ImportProgress>>,
) -> Result<Vec<Result<FetchedFeed<'a>, String>>, MetroError> {
    let requests: Vec<FetchRequest<'_>> = new_feeds
        .iter()
        .map(|feed| FetchRequest {
            url: &feed.url,
            etag: None,
            last_modified: None,
        })
        .collect();
    let total = requests.len();
    let mut results = Vec::with_capacity(total);
    let window = EntryWindow::new(DEFAULT_WINDOW_DAYS, feed_sync::now_unix())?;

    feed_sync::fetch_concurrently(
        fetcher,
        &requests,
        DEFAULT_CONCURRENCY,
        |index, mut result| {
            if let Ok(fetched) = &mut result {
                feed_sync::discard_entries_outside_window(fetched, window);
            }
            results.push((index, result));
            if let Some(sender) = progress {
                // Progress is advisory; a caller that stopped listening must not
                // abort the import.
                let _ = sender.send(ImportProgress {
                    completed: results.len(),
                    total,
                });
            }
            Ok(())
        },
    )?;

    // Results arrive in completion order, exactly one per request.
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(new_feeds
        .into_iter()
        .zip(results)
        .map(|(feed, (_, result))| fetched_feed(feed, result).map_err(|error| error.to_string()))
        .collect())
}

/// Combine a feed and the outcome of its fetch.
///
/// # Errors
///
/// The fetch error, or [`MetroError::Network`] when the response holds no feed.
fn fetched_feed(
    feed: NewFeed<'_>,
    result: Result<FetchResult, MetroError>,
) -> Result<FetchedFeed<'_>, MetroError> {
    let result = result?;
    Ok(FetchedFeed {
        metadata: feed_sync::new_feed_metadata(feed.url, feed.title, &result)?,
        result,
        folder: feed.folder,
    })
}

/// What became of one new feed.
enum NewFeedOutcome {
    /// It was stored.
    Added(AddedFeed),
    /// It turned out to be subscribed: by another process during the fetch
    /// phase, or as a `YouTube` channel that only its document identifies.
    Existing(ExistingFeed),
    /// It could not be fetched.
    Failed(String),
}

/// Store the fetched feeds in one transaction, rolled back for a dry run.
/// Returns one outcome per feed, in the same order.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails; nothing is
/// written.
fn store_feeds(
    conn: &mut Connection,
    fetched: Vec<Result<FetchedFeed<'_>, String>>,
    dry_run: bool,
) -> Result<Vec<NewFeedOutcome>, MetroError> {
    if fetched.iter().all(Result::is_err) {
        // Nothing to write: do not wait for the write lock.
        return Ok(fetched
            .into_iter()
            .filter_map(Result::err)
            .map(NewFeedOutcome::Failed)
            .collect());
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let window = EntryWindow::new(DEFAULT_WINDOW_DAYS, feed_sync::now_unix())?;
    // An error drops the transaction, which rolls it back.
    let outcomes = fetched
        .into_iter()
        .map(|feed| match feed {
            Ok(feed) => store_feed(&tx, feed, window),
            Err(reason) => Ok(NewFeedOutcome::Failed(reason)),
        })
        .collect::<Result<Vec<_>, _>>()?;

    if dry_run {
        tx.rollback()?;
    } else {
        tx.commit()?;
    }
    Ok(outcomes)
}

/// Store one fetched feed inside `tx`, creating its folder if needed.
///
/// `window` is that of `feed_sync::insert_fetched_feed`.
fn store_feed(
    tx: &Transaction<'_>,
    feed: FetchedFeed<'_>,
    window: EntryWindow,
) -> Result<NewFeedOutcome, MetroError> {
    let FetchedFeed {
        metadata,
        result,
        folder,
    } = feed;

    if let Some(id) = feeds::find_feed_by_url(tx, &metadata.url)? {
        return existing_feed(tx, id).map(NewFeedOutcome::Existing);
    }

    let folder_name = folder.as_deref().unwrap_or(DEFAULT_FOLDER_NAME);
    let folder = folders::find_or_create_feed_folder_in(tx, folder_name)?;
    let InsertedFeed { id, new_entries } =
        feed_sync::insert_fetched_feed(tx, &metadata, folder.id(), &result, window)?;

    Ok(NewFeedOutcome::Added(AddedFeed {
        id,
        url: metadata.url,
        title: metadata.title,
        kind: metadata.kind,
        folder: folder.name,
        new_entries,
    }))
}

/// Combine the plan and the outcomes of the new feeds into the report.
///
/// `failed` holds the failures of the parser. This runs after the commit, so it
/// cannot fail.
fn build_report(
    items: Vec<ImportItem>,
    mut failed: Vec<ItemFailure>,
    decisions: Vec<Decision>,
    outcomes: Vec<NewFeedOutcome>,
) -> ImportReport {
    let mut skipped = Vec::new();

    for (item, decision) in items.into_iter().zip(decisions) {
        let resolved = match decision {
            Decision::Fail(reason) => Err(reason),
            Decision::Skip(existing) => Ok(existing),
            Decision::Import(position) => match outcomes.get(position) {
                // Reported below, from the outcome itself.
                Some(NewFeedOutcome::Added(_)) => continue,
                outcome => as_duplicate(outcome),
            },
            Decision::Repeat(position) => as_duplicate(outcomes.get(position)),
        };
        match resolved {
            Ok(ExistingFeed { id, folder }) => skipped.push(SkippedItem {
                id,
                url: item.url,
                folder,
            }),
            Err(reason) => failed.push(ItemFailure {
                location: None,
                url: Some(item.url),
                reason,
            }),
        }
    }

    let added = outcomes
        .into_iter()
        .filter_map(|outcome| match outcome {
            NewFeedOutcome::Added(feed) => Some(feed),
            NewFeedOutcome::Existing(_) | NewFeedOutcome::Failed(_) => None,
        })
        .collect();

    ImportReport {
        added,
        skipped,
        failed,
    }
}

/// How to report an item that duplicates a new feed: the feed it duplicates,
/// or the reason why there is none.
///
/// Every position the plan hands out has an outcome. A missing one would be a
/// bug, reported on the item rather than by a panic.
fn as_duplicate(outcome: Option<&NewFeedOutcome>) -> Result<ExistingFeed, String> {
    let (id, folder) = match outcome {
        Some(NewFeedOutcome::Added(feed)) => (feed.id, &feed.folder),
        Some(NewFeedOutcome::Existing(feed)) => (feed.id, &feed.folder),
        Some(NewFeedOutcome::Failed(reason)) => return Err(reason.to_owned()),
        None => return Err("internal error: the import lost track of this feed".to_owned()),
    };
    Ok(ExistingFeed {
        id,
        folder: folder.to_owned(),
    })
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::{collections::HashSet, path::Path, sync::mpsc, time::Duration};

    use super::*;
    use crate::{
        db,
        feed_sync::{
            RefreshOptions, RefreshTarget,
            test_support::{self, MockFetcher},
        },
        models::{FeedKind, FolderKind},
        store::folders::MAX_FOLDER_NAME_BYTES,
        test_utils::{self, TempPath},
    };

    const RSS_URL: &str = "https://rss.example.com/feed.xml";
    const ATOM_URL: &str = "https://atom.example.com/atom.xml";
    const OTHER_URL: &str = "https://other.example.com/feed.xml";
    const CHANNEL_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
    const CHANNEL_FEED_VARIANT: &str =
        "http://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001&foo=1";
    /// The channel's feed under a URL that Metro 0.1.0 stored as is.
    const LEGACY_CHANNEL_FEED: &str =
        "https://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

    const DRY_RUN: ImportOptions<'static> = ImportOptions {
        folder_override: None,
        dry_run: true,
        progress: None,
    };

    fn item(url: &str) -> ImportItem {
        ImportItem {
            url: url.to_string(),
            title: None,
            folder: None,
        }
    }

    fn titled(url: &str, title: &str) -> ImportItem {
        ImportItem {
            title: Some(title.to_string()),
            ..item(url)
        }
    }

    fn in_folder(url: &str, folder: &str) -> ImportItem {
        ImportItem {
            folder: Some(folder.to_string()),
            ..item(url)
        }
    }

    /// Answer any URL with a feed of its own: Atom for [`ATOM_URL`] and for
    /// `YouTube` (as the real one does), else RSS, titled "Feed Name" and
    /// holding one entry. URLs containing `missing`, `page` and `panic` fail.
    fn serve(
        url: &str,
        _etag: Option<&str>,
        _last_modified: Option<&str>,
    ) -> Result<FetchResult, MetroError> {
        assert!(!url.contains("panic"), "boom");
        if url.contains("missing") {
            return Err(MetroError::Network(format!("{url}: HTTP status 404")));
        }
        if url.contains("page") {
            return Err(MetroError::Generic("failed to parse feed".to_string()));
        }
        if url == ATOM_URL {
            return Ok(test_support::atom_result());
        }
        let kind = if url.contains("youtube.com") {
            FeedKind::Atom
        } else {
            FeedKind::Rss
        };
        Ok(test_support::modified(
            kind,
            Some("Feed Name"),
            None,
            vec![test_support::entry(&format!("{url}#1"), None)],
        ))
    }

    /// Import `items` and return the report.
    fn import<F: FeedFetcher>(
        conn: &mut Connection,
        fetcher: &F,
        items: Vec<ImportItem>,
        options: &ImportOptions<'_>,
    ) -> ImportReport {
        let parsed = ParsedImport {
            items,
            failures: Vec::new(),
        };
        import_feeds(conn, fetcher, parsed, options).unwrap()
    }

    /// Everything an import can write: folders, feeds and entries, as text.
    fn contents(conn: &Connection) -> Vec<String> {
        [
            "SELECT format('folder %d %s %s', id, name, kind) FROM folders ORDER BY id",
            "SELECT format('feed %d %s %s %s folder %d %s %s %d', id, url, title, kind, \
                    folder_id, etag, last_modified, last_fetch) FROM feeds ORDER BY id",
            "SELECT format('entry %d %d %s', id, feed_id, guid) FROM entries ORDER BY id",
        ]
        .into_iter()
        .flat_map(|sql| {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<String>>()
        })
        .collect()
    }

    /// Names of the stored feed folders, sorted.
    fn feed_folders(conn: &Connection) -> Vec<String> {
        folders::list_folders(conn, FolderKind::Feeds)
            .unwrap()
            .into_iter()
            .map(|folder| folder.name)
            .collect()
    }

    fn stored_title(conn: &Connection, id: FeedId) -> String {
        feeds::get_feed_info(conn, id).unwrap().title
    }

    /// Subscribe to `url` in the feed folder `folder` through a second
    /// connection, as another `metro` process would.
    fn subscribe_elsewhere(path: &Path, url: &str, folder: &str) -> Result<FeedId, MetroError> {
        let mut other = db::open(path)?;
        let folder_id = folders::create_folder(&mut other, folder, FolderKind::Feeds)?;
        Ok(feeds::add_feed(&mut other, url, None, Some(folder_id))?.id)
    }

    // -----------------------------------------------------------------------
    // Fetching and storing
    // -----------------------------------------------------------------------

    #[test]
    fn test_new_feeds_are_fetched_and_stored_with_real_metadata() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                item(ATOM_URL),
                in_folder("https://RSS.example.com/feed.xml?utm_source=x", "Tech"),
                item(CHANNEL_FEED),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(report.skipped, []);
        assert_eq!(report.failed, []);
        assert_eq!(report.new_entries(), 4);
        assert!(report.exit_status().is_ok());
        let added: Vec<_> = report
            .added
            .iter()
            .map(|feed| {
                (
                    feed.url.as_str(),
                    feed.title.as_str(),
                    feed.kind,
                    feed.folder.as_str(),
                    feed.new_entries,
                )
            })
            .collect();
        assert_eq!(
            added,
            [
                (ATOM_URL, "Atom Blog", FeedKind::Atom, "Unsorted", 2),
                (RSS_URL, "Feed Name", FeedKind::Rss, "Tech", 1),
                (CHANNEL_FEED, "Feed Name", FeedKind::Youtube, "Unsorted", 1),
            ]
        );

        // The report describes what is stored.
        assert_eq!(test_support::row_count(&conn, "feeds"), 3);
        for feed in &report.added {
            let info = feeds::get_feed_info(&conn, feed.id).unwrap();
            assert_eq!(info.url, feed.url);
            assert_eq!(info.title, feed.title);
            assert_eq!(info.kind, feed.kind);
            assert_eq!(info.folder_name, feed.folder);
            assert_eq!(usize::try_from(info.entry_count).unwrap(), feed.new_entries);
            assert!(info.last_fetch.is_some());
        }
        let atom = feeds::list_feeds(&conn, None)
            .unwrap()
            .into_iter()
            .find(|feed| feed.url == ATOM_URL)
            .unwrap();
        assert_eq!(atom.site_url, "https://atom.example.com/");
        assert_eq!(atom.etag.as_deref(), Some("\"atom-v1\""));
        assert!(atom.last_modified.is_some());

        // One unconditional request per feed, to its normalized URL.
        let calls = fetcher.calls();
        assert_eq!(calls.len(), 3);
        assert!(
            calls
                .iter()
                .all(|call| call.etag.is_none() && call.last_modified.is_none())
        );
        let requested: HashSet<&str> = calls.iter().map(|call| call.url.as_str()).collect();
        assert_eq!(requested, HashSet::from([ATOM_URL, RSS_URL, CHANNEL_FEED]));
    }

    #[test]
    fn test_entries_outside_the_default_window_are_not_stored() {
        let mut conn = test_utils::test_conn();
        let old = feed_sync::now_unix() - i64::from(DEFAULT_WINDOW_DAYS + 1) * 86_400;
        let fetcher = MockFetcher::new(move |_, _, _| {
            let mut entry = test_support::entry("old", None);
            entry.published = u64::try_from(old).ok();
            Ok(test_support::modified(
                FeedKind::Rss,
                None,
                None,
                vec![entry, test_support::entry("recent", None)],
            ))
        });

        let report = import(
            &mut conn,
            &fetcher,
            vec![item(RSS_URL)],
            &ImportOptions::default(),
        );

        assert_eq!(report.new_entries(), 1);
        assert_eq!(test_support::row_count(&conn, "entries"), 1);
    }

    /// All results are in memory at the same time, so what is not going to be
    /// stored must not be a part of them.
    #[test]
    fn test_old_entries_are_not_kept_until_the_write_phase() {
        let fetcher = MockFetcher::new(|_, _, _| {
            let mut old = test_support::entry("old", None);
            old.published = Some(0);
            let mut undated = test_support::entry("undated", None);
            undated.published = None;
            let entries = vec![old, undated, test_support::entry("recent", None)];
            Ok(test_support::modified(FeedKind::Rss, None, None, entries))
        });
        let new_feeds = vec![NewFeed {
            url: RSS_URL.to_string(),
            title: None,
            folder: None,
        }];

        let fetched = fetch_new_feeds(&fetcher, new_feeds, None).unwrap();

        let feed = fetched[0]
            .as_ref()
            .unwrap_or_else(|reason| panic!("{reason}"));
        let kept: Vec<&str> = feed
            .result
            .entries
            .iter()
            .map(|entry| entry.guid.as_str())
            .collect();
        assert_eq!(kept, ["undated", "recent"]);
    }

    #[test]
    fn test_empty_import_does_nothing() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        for options in [ImportOptions::default(), DRY_RUN] {
            let report = import(&mut conn, &fetcher, Vec::new(), &options);

            assert_eq!(report, ImportReport::default());
            assert!(report.exit_status().is_ok());
        }

        assert_eq!(fetcher.calls(), []);
        assert_eq!(contents(&conn), [""; 0]);
    }

    #[test]
    fn test_fetches_run_concurrently_within_the_limit() {
        let items: Vec<ImportItem> = (0..20)
            .map(|index| item(&format!("https://feed{index:02}.example.com/rss")))
            .collect();
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve).with_delay(Duration::from_millis(5));

        let report = import(&mut conn, &fetcher, items, &ImportOptions::default());

        // Completion order varies; the report and the IDs follow the file.
        assert_eq!(report.added.len(), 20);
        assert!(report.added.is_sorted_by_key(|feed| feed.url.as_str()));
        assert!(report.added.is_sorted_by_key(|feed| feed.id.inner()));
        assert_eq!(fetcher.calls().len(), 20);
        assert!((2..=DEFAULT_CONCURRENCY).contains(&fetcher.max_in_flight()));
    }

    /// Only the feeds that are fetched count, whether or not they succeed.
    #[test]
    fn test_progress_counts_fetched_feeds() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let (sender, receiver) = mpsc::channel();
        let parsed = ParsedImport {
            items: vec![
                item(RSS_URL),
                item(RSS_URL),
                item("not a url"),
                item("https://missing.example.com/rss"),
                item(ATOM_URL),
            ],
            failures: Vec::new(),
        };

        import_feeds(
            &mut conn,
            &fetcher,
            parsed,
            &ImportOptions {
                progress: Some(&sender),
                ..ImportOptions::default()
            },
        )
        .unwrap();
        drop(sender);

        let events: Vec<ImportProgress> = receiver.into_iter().collect();
        assert_eq!(
            events,
            [1, 2, 3].map(|completed| ImportProgress {
                completed,
                total: 3
            })
        );
    }

    #[test]
    fn test_dropped_progress_receiver_does_not_fail_the_import() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let (sender, receiver) = mpsc::channel();
        drop(receiver);
        let parsed = ParsedImport {
            items: vec![item(RSS_URL)],
            failures: Vec::new(),
        };

        let report = import_feeds(
            &mut conn,
            &fetcher,
            parsed,
            &ImportOptions {
                progress: Some(&sender),
                ..ImportOptions::default()
            },
        )
        .unwrap();

        assert_eq!(report.added.len(), 1);
    }

    // -----------------------------------------------------------------------
    // Titles
    // -----------------------------------------------------------------------

    #[test]
    fn test_file_title_wins_then_declared_title_then_host() {
        for (file_title, declared_title, expected) in [
            (Some("My Name"), Some("Feed Name"), "My Name"),
            (Some("  My Name "), None, "My Name"),
            (None, Some("Feed Name"), "Feed Name"),
            // A blank title in the file is no title.
            (Some(""), Some("Feed Name"), "Feed Name"),
            (Some(" \t"), Some("Feed Name"), "Feed Name"),
            (None, None, "rss.example.com"),
            (Some(" "), Some(" "), "rss.example.com"),
        ] {
            let mut conn = test_utils::test_conn();
            let fetcher = MockFetcher::new(|_, _, _| {
                Ok(test_support::modified(
                    FeedKind::Rss,
                    declared_title,
                    None,
                    Vec::new(),
                ))
            });
            let file_item =
                file_title.map_or_else(|| item(RSS_URL), |title| titled(RSS_URL, title));

            let report = import(
                &mut conn,
                &fetcher,
                vec![file_item],
                &ImportOptions::default(),
            );

            let context = format!("{file_title:?} / {declared_title:?}");
            assert_eq!(report.failed, [], "{context}");
            assert_eq!(report.added[0].title, expected, "{context}");
            assert_eq!(stored_title(&conn, report.added[0].id), expected);
        }
    }

    #[test]
    fn test_file_title_survives_a_refresh() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let report = import(
            &mut conn,
            &fetcher,
            vec![titled(RSS_URL, "My Name")],
            &ImportOptions::default(),
        );

        feed_sync::refresh_feeds(
            &mut conn,
            &fetcher,
            RefreshTarget::All,
            &RefreshOptions::default(),
        )
        .unwrap();

        assert_eq!(fetcher.calls().len(), 2);
        assert_eq!(stored_title(&conn, report.added[0].id), "My Name");
    }

    // -----------------------------------------------------------------------
    // Failed items
    // -----------------------------------------------------------------------

    #[test]
    fn test_invalid_urls_fail_without_stopping_the_others() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                item("not a url"),
                item(RSS_URL),
                item("ftp://example.com/feed.xml"),
                item(""),
                item(ATOM_URL),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(report.added.len(), 2);
        assert_eq!(fetcher.calls().len(), 2);
        let failed: Vec<Option<&str>> = report
            .failed
            .iter()
            .map(|failure| failure.url.as_deref())
            .collect();
        assert_eq!(
            failed,
            [
                Some("not a url"),
                Some("ftp://example.com/feed.xml"),
                Some("")
            ]
        );
        for failure in &report.failed {
            assert!(!failure.reason.is_empty(), "{failure:?}");
            // The user made no mistake in the command.
            assert!(!failure.reason.contains("Usage error"), "{failure:?}");
        }
        assert_eq!(report.exit_status().unwrap_err().exit_code(), 5);
    }

    #[test]
    fn test_parser_failures_are_reported_first() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let rejected = || ItemFailure {
            location: Some("row 7".to_string()),
            url: None,
            reason: "unsupported service".to_string(),
        };
        let parsed = ParsedImport {
            items: vec![item("not a url"), item(RSS_URL)],
            failures: vec![rejected()],
        };

        let report = import_feeds(&mut conn, &fetcher, parsed, &ImportOptions::default()).unwrap();

        assert_eq!(report.added.len(), 1);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.failed[0], rejected());
        assert_eq!(report.failed[1].url.as_deref(), Some("not a url"));
        assert!(report.exit_status().is_err());
    }

    #[test]
    fn test_unfetchable_feeds_are_rejected() {
        let mut conn = test_utils::test_conn();
        let empty = "https://empty.example.com/rss";
        let fetcher = MockFetcher::new(|url, etag, last_modified| {
            if url == empty {
                // Not an answer to an unconditional request: there is no feed.
                return Ok(test_support::not_modified());
            }
            serve(url, etag, last_modified)
        });

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder("https://missing.example.com/rss", "Dead"),
                item(RSS_URL),
                item("https://page.example.com/"),
                item("https://panic.example.com/rss"),
                item(empty),
                item(ATOM_URL),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(fetcher.calls().len(), 6);
        let added: Vec<&str> = report.added.iter().map(|feed| feed.url.as_str()).collect();
        assert_eq!(added, [RSS_URL, ATOM_URL]);
        let failed: Vec<(Option<&str>, &str)> = report
            .failed
            .iter()
            .map(|failure| (failure.url.as_deref(), failure.reason.as_str()))
            .collect();
        assert_eq!(
            failed,
            [
                (
                    Some("https://missing.example.com/rss"),
                    "Network error: https://missing.example.com/rss: HTTP status 404"
                ),
                (
                    Some("https://page.example.com/"),
                    "Generic error: failed to parse feed"
                ),
                (
                    Some("https://panic.example.com/rss"),
                    "Generic error: fetching https://panic.example.com/rss panicked: boom"
                ),
                (
                    Some(empty),
                    "Network error: failed to fetch https://empty.example.com/rss: \
                     server returned no feed content"
                ),
            ]
        );
        assert_eq!(test_support::row_count(&conn, "feeds"), 2);
        // The folder of the dead feed is not created either.
        assert_eq!(feed_folders(&conn), ["Unsorted"]);
        assert_eq!(report.exit_status().unwrap_err().exit_code(), 5);
    }

    #[test]
    fn test_repeat_of_an_unfetchable_feed_fails_too() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                item("https://missing.example.com/rss"),
                item("https://missing.example.com/rss#again"),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(fetcher.calls().len(), 1);
        assert_eq!(report.skipped, []);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.failed[0].reason, report.failed[1].reason);
        assert_eq!(contents(&conn), [""; 0]);
    }

    // -----------------------------------------------------------------------
    // Duplicates
    // -----------------------------------------------------------------------

    #[test]
    fn test_reimport_is_idempotent() {
        let mut conn = test_utils::test_conn();
        let items = || {
            vec![
                in_folder(RSS_URL, "Tech"),
                titled(ATOM_URL, "My Name"),
                item(CHANNEL_FEED_VARIANT),
            ]
        };
        let first = import(
            &mut conn,
            &MockFetcher::new(serve),
            items(),
            &ImportOptions::default(),
        );
        assert_eq!(first.added.len(), 3);
        let before = contents(&conn);

        let fetcher = MockFetcher::new(serve);
        let second = import(&mut conn, &fetcher, items(), &ImportOptions::default());

        assert_eq!(fetcher.calls(), []);
        assert_eq!(second.added, []);
        assert_eq!(second.failed, []);
        assert!(second.exit_status().is_ok());
        let expected: Vec<SkippedItem> = first
            .added
            .into_iter()
            .zip(items())
            .map(|(feed, item)| SkippedItem {
                id: feed.id,
                url: item.url,
                folder: feed.folder,
            })
            .collect();
        assert_eq!(second.skipped, expected);
        assert_eq!(contents(&conn), before);
    }

    /// The first item wins; the others are reported against its feed.
    #[test]
    fn test_duplicates_within_the_file_are_skipped() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(CHANNEL_FEED_VARIANT, "Videos"),
                in_folder(RSS_URL, "Tech"),
                in_folder(CHANNEL_FEED, "Other"),
                item("https://RSS.example.com/feed.xml/#top"),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(fetcher.calls().len(), 2);
        assert_eq!(report.added.len(), 2);
        assert_eq!(report.added[0].url, CHANNEL_FEED);
        assert_eq!(
            report.skipped,
            [
                SkippedItem {
                    id: report.added[0].id,
                    url: CHANNEL_FEED.to_string(),
                    folder: "Videos".to_string(),
                },
                SkippedItem {
                    id: report.added[1].id,
                    url: "https://RSS.example.com/feed.xml/#top".to_string(),
                    folder: "Tech".to_string(),
                },
            ]
        );
        assert_eq!(test_support::row_count(&conn, "feeds"), 2);
        assert_eq!(feed_folders(&conn), ["Tech", "Videos"]);
    }

    /// The feed of a `YouTube` username is stored as the feed of its channel,
    /// so it is a duplicate of the channel, in the file or in the database.
    #[test]
    fn test_username_feed_is_the_feed_of_its_channel() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| {
            Ok(test_support::modified(
                FeedKind::Atom,
                Some("Feed Name"),
                Some("https://www.youtube.com/channel/UCmetroFixtureChannel001"),
                vec![test_support::entry("yt:video:1", None)],
            ))
        });
        let username_feed = "https://www.youtube.com/feeds/videos.xml?user=metro";
        let items = || vec![item(username_feed), item(CHANNEL_FEED)];

        let preview = import(&mut conn, &fetcher, items(), &DRY_RUN);
        let first = import(&mut conn, &fetcher, items(), &ImportOptions::default());
        assert_eq!(preview, first);
        assert_eq!(first.failed, []);
        assert_eq!(first.added.len(), 1);
        assert_eq!(first.added[0].url, CHANNEL_FEED);
        assert_eq!(first.added[0].kind, FeedKind::Youtube);
        assert_eq!(first.skipped.len(), 1);
        assert_eq!(first.skipped[0].id, first.added[0].id);
        let before = contents(&conn);

        let second = import(&mut conn, &fetcher, items(), &ImportOptions::default());
        assert_eq!(second.added, []);
        assert_eq!(second.failed, []);
        assert_eq!(second.skipped.len(), 2);
        assert_eq!(contents(&conn), before);
    }

    #[test]
    fn test_existing_feed_is_not_moved() {
        let mut conn = test_utils::test_conn();
        let news = folders::create_folder(&mut conn, "News", FolderKind::Feeds).unwrap();
        let id = feeds::add_feed(&mut conn, RSS_URL, Some("Kept"), Some(news))
            .unwrap()
            .id;
        let before = contents(&conn);
        let fetcher = MockFetcher::new(serve);
        let into_override = ImportOptions {
            folder_override: Some("Imported"),
            ..ImportOptions::default()
        };

        for options in [ImportOptions::default(), into_override] {
            let mut duplicate = in_folder(RSS_URL, "Tech");
            duplicate.title = Some("Renamed".to_string());
            let report = import(&mut conn, &fetcher, vec![duplicate], &options);

            assert_eq!(
                report.skipped,
                [SkippedItem {
                    id,
                    url: RSS_URL.to_string(),
                    folder: "News".to_string(),
                }]
            );
        }

        assert_eq!(fetcher.calls(), []);
        // No folder was created for the duplicate either.
        assert_eq!(contents(&conn), before);
    }

    /// Store the channel's feed under [`LEGACY_CHANNEL_FEED`], bypassing the
    /// normalization, as a database written by Metro 0.1.0 holds it.
    fn insert_legacy_channel_feed(conn: &mut Connection) -> Result<FeedId, MetroError> {
        let id = feeds::add_feed(conn, CHANNEL_FEED, None, None)?.id;
        conn.execute(
            "UPDATE feeds SET url = ?1, kind = 'atom' WHERE id = ?2",
            (LEGACY_CHANNEL_FEED, id.inner()),
        )?;
        Ok(id)
    }

    #[test]
    fn test_channel_stored_under_another_url_is_a_duplicate() {
        let mut conn = test_utils::test_conn();
        let id = insert_legacy_channel_feed(&mut conn).unwrap();
        let before = contents(&conn);
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                item(CHANNEL_FEED),
                item(LEGACY_CHANNEL_FEED),
                item(CHANNEL_FEED_VARIANT),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(fetcher.calls(), []);
        assert_eq!(report.added, []);
        assert_eq!(report.skipped.len(), 3);
        assert!(report.skipped.iter().all(|skipped| skipped.id == id));
        assert_eq!(contents(&conn), before);
    }

    /// Another process subscribes to a feed while it is being fetched. That
    /// it can write at all also shows that no lock is held during the fetch.
    #[test]
    fn test_feed_subscribed_during_the_fetch_is_skipped() {
        let file = TempPath::new();
        let mut conn = db::open_migrated(file.path()).unwrap();
        let fetcher = MockFetcher::new(|url, etag, last_modified| {
            if url == RSS_URL {
                subscribe_elsewhere(file.path(), url, "Elsewhere")?;
            }
            serve(url, etag, last_modified)
        });

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(RSS_URL, "Tech"),
                item(RSS_URL),
                in_folder(ATOM_URL, "Atom"),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(fetcher.calls().len(), 2);
        assert_eq!(report.failed, []);
        assert_eq!(report.added.len(), 1);
        assert_eq!(report.added[0].url, ATOM_URL);
        let id = feeds::find_feed_by_url(&conn, RSS_URL).unwrap().unwrap();
        let skipped = || SkippedItem {
            id,
            url: RSS_URL.to_string(),
            folder: "Elsewhere".to_string(),
        };
        assert_eq!(report.skipped, [skipped(), skipped()]);
        // Neither the item's folder nor the default one is created for it.
        assert_eq!(feed_folders(&conn), ["Atom", "Elsewhere"]);
        assert_eq!(test_support::entry_count(&conn, id), 0);
    }

    #[test]
    fn test_channel_subscribed_under_another_url_during_the_fetch_is_skipped() {
        let file = TempPath::new();
        let mut conn = db::open_migrated(file.path()).unwrap();
        let fetcher = MockFetcher::new(|url, etag, last_modified| {
            insert_legacy_channel_feed(&mut db::open(file.path())?)?;
            serve(url, etag, last_modified)
        });

        let report = import(
            &mut conn,
            &fetcher,
            vec![item(CHANNEL_FEED)],
            &ImportOptions::default(),
        );

        assert_eq!(report.added, []);
        assert_eq!(report.failed, []);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
        assert_eq!(test_support::row_count(&conn, "entries"), 0);
    }

    /// With nothing to store, an import does not compete for the write lock.
    #[test]
    fn test_import_without_new_feeds_does_not_need_the_write_lock() {
        let file = TempPath::new();
        let mut conn = db::open_migrated(file.path()).unwrap();
        subscribe_elsewhere(file.path(), RSS_URL, "News").unwrap();
        conn.busy_timeout(Duration::ZERO).unwrap();
        let mut other = db::open(file.path()).unwrap();
        let _lock = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![item(RSS_URL), item("https://missing.example.com/rss")],
            &ImportOptions::default(),
        );

        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.failed.len(), 1);
    }

    // -----------------------------------------------------------------------
    // Folders
    // -----------------------------------------------------------------------

    #[test]
    fn test_folders_are_reused_case_insensitively() {
        let mut conn = test_utils::test_conn();
        let tech = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(RSS_URL, "tech"),
                in_folder(ATOM_URL, "News"),
                in_folder(OTHER_URL, " NEWS "),
                in_folder(CHANNEL_FEED, "unsorted"),
            ],
            &ImportOptions::default(),
        );

        // Reported under the stored spelling.
        let used: Vec<&str> = report
            .added
            .iter()
            .map(|feed| feed.folder.as_str())
            .collect();
        assert_eq!(used, ["Tech", "News", "News", "unsorted"]);
        assert_eq!(feed_folders(&conn), ["News", "Tech", "unsorted"]);
        assert_eq!(feeds::list_feeds(&conn, Some(tech)).unwrap().len(), 1);
    }

    /// The stored name is the one listings show, so it can be typed back.
    #[test]
    fn test_control_characters_in_folder_names_become_spaces() {
        let mut conn = test_utils::test_conn();
        let news = folders::create_folder(&mut conn, "My News", FolderKind::Feeds).unwrap();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(RSS_URL, "My\nNews"),
                in_folder(ATOM_URL, "\u{9b}Tech\tBlogs\r\n"),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(feed_folders(&conn), ["My News", "Tech Blogs"]);
        assert_eq!(feeds::list_feeds(&conn, Some(news)).unwrap().len(), 1);
        assert_eq!(report.failed, []);
    }

    #[test]
    fn test_folder_override_wins_over_item_folders() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let options = ImportOptions {
            folder_override: Some(" Imported "),
            ..ImportOptions::default()
        };

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(RSS_URL, "Tech"),
                item(ATOM_URL),
                // The item's own folder is ignored, so it cannot be invalid.
                in_folder(OTHER_URL, "  "),
            ],
            &options,
        );

        assert_eq!(report.failed, []);
        assert_eq!(report.added.len(), 3);
        assert!(report.added.iter().all(|feed| feed.folder == "Imported"));
        assert_eq!(feed_folders(&conn), ["Imported"]);
    }

    #[test]
    fn test_saved_folder_of_the_same_name_is_not_used() {
        let mut conn = test_utils::test_conn();
        let saved = folders::create_folder(&mut conn, "Reading", FolderKind::Saved).unwrap();
        let fetcher = MockFetcher::new(serve);
        let options = ImportOptions {
            folder_override: Some("Reading"),
            ..ImportOptions::default()
        };

        let report = import(&mut conn, &fetcher, vec![item(RSS_URL)], &options);

        assert_eq!(report.added[0].folder, "Reading");
        let reading = folders::find_folder(&conn, "Reading", FolderKind::Feeds).unwrap();
        assert_ne!(reading.id(), saved);
        assert_eq!(
            feeds::list_feeds(&conn, Some(reading.id())).unwrap().len(),
            1
        );
        assert_eq!(feeds::list_feeds(&conn, Some(saved)).unwrap(), []);
    }

    #[test]
    fn test_blank_folder_name_is_no_folder() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);

        let report = import(
            &mut conn,
            &fetcher,
            vec![
                in_folder(RSS_URL, ""),
                in_folder(ATOM_URL, " \t"),
                in_folder(OTHER_URL, "\u{9b}\n"),
            ],
            &ImportOptions::default(),
        );

        assert_eq!(report.failed, []);
        assert_eq!(report.added.len(), 3);
        assert_eq!(feed_folders(&conn), ["Unsorted"]);
    }

    /// It is an error of the caller, even when there is nothing to import.
    #[test]
    fn test_invalid_folder_override_is_one_usage_error() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(serve);
        let too_long = "x".repeat(MAX_FOLDER_NAME_BYTES + 1);

        for name in [" ", &too_long] {
            for items in [vec![in_folder(RSS_URL, "Tech"), item(ATOM_URL)], Vec::new()] {
                let parsed = ParsedImport {
                    items,
                    failures: Vec::new(),
                };
                let options = ImportOptions {
                    folder_override: Some(name),
                    ..ImportOptions::default()
                };
                let error = import_feeds(&mut conn, &fetcher, parsed, &options).unwrap_err();
                assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
            }
        }

        assert_eq!(fetcher.calls(), []);
        assert_eq!(contents(&conn), [""; 0]);
    }

    // -----------------------------------------------------------------------
    // Atomicity and dry run
    // -----------------------------------------------------------------------

    /// The file covers every outcome: added in a new, an existing and the
    /// default folder, skipped, repeated, invalid and unfetchable.
    #[test]
    fn test_dry_run_reports_the_real_import_and_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let news = folders::create_folder(&mut conn, "News", FolderKind::Feeds).unwrap();
        feeds::add_feed(&mut conn, OTHER_URL, None, Some(news)).unwrap();
        let before = contents(&conn);
        let items = || {
            vec![
                in_folder(RSS_URL, "Tech"),
                in_folder(ATOM_URL, "news"),
                titled(CHANNEL_FEED_VARIANT, "My Channel"),
                item(CHANNEL_FEED),
                item(OTHER_URL),
                item("not a url"),
                item("https://missing.example.com/rss"),
            ]
        };

        let dry_fetcher = MockFetcher::new(serve);
        let dry = import(&mut conn, &dry_fetcher, items(), &DRY_RUN);

        assert_eq!(contents(&conn), before);
        assert_eq!(dry.added.len(), 3);
        assert_eq!(dry.skipped.len(), 2);
        assert_eq!(dry.failed.len(), 2);
        assert_eq!(dry.exit_status().unwrap_err().exit_code(), 5);

        let real_fetcher = MockFetcher::new(serve);
        let real = import(&mut conn, &real_fetcher, items(), &ImportOptions::default());

        assert_eq!(dry, real);
        assert_eq!(dry_fetcher.calls().len(), 4);
        assert_eq!(real_fetcher.calls().len(), 4);
        assert_eq!(test_support::row_count(&conn, "feeds"), 4);
        assert_eq!(feed_folders(&conn), ["News", "Tech", "Unsorted"]);
    }

    #[test]
    fn test_database_error_rolls_back_the_whole_import() {
        let mut conn = test_utils::test_conn();
        conn.execute_batch(
            "CREATE TRIGGER refuse_feed BEFORE INSERT ON feeds \
             WHEN NEW.url LIKE '%other.example.com%' \
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END",
        )
        .unwrap();
        let fetcher = MockFetcher::new(serve);
        let parsed = ParsedImport {
            items: vec![in_folder(RSS_URL, "Tech"), item(ATOM_URL), item(OTHER_URL)],
            failures: Vec::new(),
        };

        let error =
            import_feeds(&mut conn, &fetcher, parsed, &ImportOptions::default()).unwrap_err();

        assert!(matches!(error, MetroError::Generic(message) if message.contains("refused")));
        assert_eq!(fetcher.calls().len(), 3);
        assert_eq!(contents(&conn), [""; 0]);
    }
}
