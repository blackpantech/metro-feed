//! Subscribe-time first fetch: subscribing fetches the feed before writing,
//! so the real kind and title are stored at once and dead URLs fail fast.
//!
//! [`subscribe_feed`] subscribes to a known feed URL; `metro feeds add` goes
//! through [`subscribe_url`], which adds autodiscovery and shares the same
//! storage steps. Unlike the network-free [`crate::store::feeds::add_feed`], both
//! fetch the feed **before** writing anything, so:
//!
//! - typos and dead URLs fail fast and leave the database untouched;
//! - the stored `kind`, `site_url`, and title are the real ones from the
//!   first response instead of placeholders;
//! - the initial entries, validators (`etag` / `last_modified`), and
//!   `last_fetch` are stored together with the feed row in **one**
//!   transaction, through the same writer path as a refresh
//!   (`writer::apply_fetch_success`). Storing validators without entries
//!   would make the next refresh receive a `304` and never insert them.
//!   Like a refresh, entries already outside the **default** pruning window
//!   ([`DEFAULT_WINDOW_DAYS`]) are not inserted, so a feed with an old
//!   archive does not start with entries the next prune would delete; an
//!   undated entry is always inserted. [`FeedPreview::entry_count`] still
//!   counts every entry of the fetched document.
//!
//! # Flow
//!
//! 1. Normalize the URL (any variant of a `YouTube` channel feed becomes the
//!    channel's canonical URL) and validate an explicit title (blank is a
//!    usage error).
//! 2. If the normalized URL is already subscribed, return
//!    [`SubscribeOutcome::Duplicate`] **without fetching**. A `YouTube`
//!    channel is also recognized when an older database holds it under a
//!    non-canonical URL. Every duplicate check of this module, including the
//!    one of step 7, is the store's `find_feed_by_url`.
//! 3. If a folder was given, check it exists and is a feed folder (read-only)
//!    so a bad `--folder` fails before any network access.
//! 4. Fetch unconditionally. A fetch error is returned as is
//!    ([`MetroError::Network`] → exit 4, [`MetroError::Generic`] for a parse
//!    error → exit 1) and nothing is written.
//! 5. Compute the final metadata ([`FeedPreview`]): title = explicit title,
//!    else the feed's declared title, else the URL host; site URL = the
//!    feed's alternate link, else the channel page for a `YouTube` channel
//!    feed, else the URL origin; kind = `youtube` for a `YouTube` channel
//!    feed, else the parsed kind (the same rule as a refresh).
//! 6. With `dry_run`, return [`SubscribeOutcome::DryRun`] without writing
//!    (not even the default `Unsorted` folder).
//! 7. Otherwise resolve the folder (default `Unsorted`), then in one
//!    `IMMEDIATE` transaction re-check for a concurrent duplicate, insert the
//!    feed row, and apply the fetch result exactly as a refresh would.
//!
//! # Subscribing from user input
//!
//! [`subscribe_url`] is the entry point for frontends (`metro feeds add`,
//! later the TUI): it accepts what the user typed, which may be a feed URL
//! or a blog homepage, and combines autodiscovery with the steps above:
//!
//! 1. Normalize the URL and validate the explicit title, return
//!    [`SubscribeOutcome::Duplicate`] when the normalized input URL is
//!    already subscribed, then validate the folder: all **before** any
//!    network access.
//! 2. Request the normalized URL **once** through a [`FeedDiscoverer`],
//!    which classifies the response by its body, whatever its
//!    `Content-Type` (see [`crate::http::discovery`]). Discovery errors are
//!    returned as is (`Network` → exit 4, `NotFound` when the body is neither
//!    a feed nor a page advertising one → exit 3, `Generic` when a response
//!    served as a feed does not parse → exit 1).
//! 3. [`Discovery::Feed`]: the URL is a direct feed and its parsed first
//!    response **is** the subscription fetch: no second request is made. The
//!    feed is stored under the normalized input URL with the response
//!    validators, exactly as steps 5–7 above.
//! 4. [`Discovery::Link`]: the URL is a page advertising a feed, and
//!    [`subscribe_feed`] is called with the discovered URL, which re-checks
//!    duplicates (a homepage may advertise an already-subscribed feed)
//!    before fetching it.

use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;

use crate::{
    MetroError,
    feed_sync::{FeedFetcher, writer},
    http::{
        client::FetchResult,
        discovery::{Discovery, FeedDiscoverer},
    },
    models::{FeedId, FeedKind, FolderId},
    store::{
        feeds::{self, NewFeed},
        folders,
        prune::{self, DEFAULT_WINDOW_DAYS},
    },
};

/// Metadata [`subscribe_feed`] stores (or, in dry-run mode, would store).
///
/// Serializable so frontends can emit it as is (`metro feeds add --dry-run
/// --json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeedPreview {
    /// Normalized feed URL.
    pub url: String,
    /// Final display title.
    pub title: String,
    /// Site URL declared by the feed, else the `YouTube` channel page or the
    /// URL origin.
    pub site_url: String,
    /// Feed format inferred from the parsed document, or
    /// [`FeedKind::Youtube`] for a `YouTube` channel feed.
    pub kind: FeedKind,
    /// Number of entries in the fetched document (before deduplication).
    pub entry_count: usize,
}

/// Result of [`subscribe_feed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscribeOutcome {
    /// The feed was fetched and subscribed.
    Subscribed {
        /// ID of the new feed.
        id: FeedId,
        /// The stored metadata.
        feed: FeedPreview,
        /// Entries inserted (after deduplication against existing entries;
        /// entries outside the default pruning window are not inserted).
        new_entries: usize,
    },
    /// The normalized URL was already subscribed; nothing was fetched or
    /// written.
    Duplicate {
        /// ID of the existing feed.
        id: FeedId,
    },
    /// Dry run: the feed was fetched and nothing was written.
    DryRun {
        /// The metadata that would be stored.
        feed: FeedPreview,
    },
}

/// Fetch a feed and subscribe to it in one transaction.
///
/// See the [module documentation](self) for the exact flow. `folder_id`
/// `None` means the default `Unsorted` folder. `title` overrides the feed's
/// declared title.
///
/// # Errors
///
/// - [`MetroError::Usage`] for an invalid URL, a blank explicit title, or a
///   folder that is not a feed folder.
/// - [`MetroError::NotFound`] when the given folder does not exist.
/// - [`MetroError::Network`] when the feed cannot be downloaded (including a
///   `304` answer to the unconditional request).
/// - [`MetroError::Generic`] when the body is not a feed, or a database
///   operation fails.
///
/// On any error, nothing is written.
pub fn subscribe_feed<F: FeedFetcher>(
    conn: &mut Connection,
    fetcher: &F,
    url: &str,
    title: Option<&str>,
    folder_id: Option<FolderId>,
    dry_run: bool,
) -> Result<SubscribeOutcome, MetroError> {
    let normalized = feeds::normalize_feed_url(url)?;
    let explicit_title = feeds::validate_explicit_title(title)?;

    if let Some(id) = feeds::find_feed_by_url(conn, &normalized)? {
        return Ok(SubscribeOutcome::Duplicate { id });
    }
    if let Some(folder_id) = folder_id {
        feeds::ensure_feed_folder(conn, folder_id)?;
    }

    let result = fetcher.fetch(&normalized, None, None)?;
    store_subscription(
        conn,
        normalized,
        explicit_title,
        folder_id,
        dry_run,
        &result,
    )
}

/// Steps 5–7 of the [flow](self#flow): turn an already fetched feed into the
/// preview and, unless `dry_run`, store the subscription.
///
/// Shared by [`subscribe_feed`] (after its own fetch) and [`subscribe_url`]
/// (with the first response of a direct feed URL). `normalized_url` is the
/// URL the feed is stored under, `explicit_title` an already validated
/// title, and `folder_id` an already validated feed folder.
///
/// # Errors
///
/// [`MetroError::Network`] when `result` carries no feed content (see
/// `preview`), [`MetroError::Generic`] when a database operation fails.
/// Nothing is written on error.
fn store_subscription(
    conn: &mut Connection,
    normalized_url: String,
    explicit_title: Option<&str>,
    folder_id: Option<FolderId>,
    dry_run: bool,
    result: &FetchResult,
) -> Result<SubscribeOutcome, MetroError> {
    let feed = preview(normalized_url, explicit_title, result)?;

    if dry_run {
        return Ok(SubscribeOutcome::DryRun { feed });
    }

    // Default-folder creation runs in its own (idempotent) transaction, so
    // resolve it before taking the write lock, as `add_feed` does.
    let target_folder = match folder_id {
        Some(folder_id) => folder_id,
        None => folders::ensure_default(conn)?,
    };

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(id) = feeds::find_feed_by_url(&tx, &feed.url)? {
        // Another process subscribed the same URL while we were fetching.
        tx.rollback()?;
        return Ok(SubscribeOutcome::Duplicate { id });
    }

    let id = feeds::insert_feed(
        &tx,
        &NewFeed {
            url: &feed.url,
            title: &feed.title,
            site_url: &feed.site_url,
            kind: feed.kind,
            folder_id: target_folder,
        },
    )?;
    // The final title is already stored, so no title candidate is offered.
    // Entries outside the default window are skipped, as a refresh would.
    let now = writer::now_unix();
    let cutoff = prune::window_cutoff(DEFAULT_WINDOW_DAYS, now)?;
    let new_entries = writer::apply_fetch_success(&tx, id, &feed.url, result, None, now, cutoff)?;
    tx.commit()?;

    Ok(SubscribeOutcome::Subscribed {
        id,
        feed,
        new_entries,
    })
}

/// Subscribe to a feed given as a feed URL or a homepage URL.
///
/// Validates the input, short-circuits an already-subscribed input URL,
/// then makes one request through `discoverer`: a direct feed is stored
/// from that response, a page's advertised feed is handed to
/// [`subscribe_feed`] (and fetched with `fetcher`); see the
/// [module documentation](self#subscribing-from-user-input) for the flow.
/// `folder_id`, `title`, and `dry_run` have the same meaning as for
/// [`subscribe_feed`]. A dry run performs the requests but writes nothing.
///
/// # Errors
///
/// - [`MetroError::Usage`] for an invalid URL, a blank explicit title, or a
///   folder that is not a feed folder (all before any network access).
/// - [`MetroError::NotFound`] when the given folder does not exist (before
///   any network access), or when the response is neither a feed nor a page
///   advertising one.
/// - [`MetroError::Network`] when discovery or the feed download fails.
/// - [`MetroError::Generic`] when a body served as a feed (or the
///   discovered feed) does not parse, or a database operation fails.
///
/// On any error, nothing is written.
pub fn subscribe_url<D: FeedDiscoverer, F: FeedFetcher>(
    conn: &mut Connection,
    discoverer: &D,
    fetcher: &F,
    url: &str,
    title: Option<&str>,
    folder_id: Option<FolderId>,
    dry_run: bool,
) -> Result<SubscribeOutcome, MetroError> {
    let normalized = feeds::normalize_feed_url(url)?;
    let explicit_title = feeds::validate_explicit_title(title)?;
    // Same order of checks as `subscribe_feed`: a duplicate wins over folder
    // validation.
    if let Some(id) = feeds::find_feed_by_url(conn, &normalized)? {
        return Ok(SubscribeOutcome::Duplicate { id });
    }
    if let Some(folder_id) = folder_id {
        feeds::ensure_feed_folder(conn, folder_id)?;
    }

    // The normalized URL is requested so a direct feed's response is the one
    // of the URL it is stored under (and later refreshed from).
    match discoverer.discover(&normalized)? {
        Discovery::Feed(result) => store_subscription(
            conn,
            normalized,
            explicit_title,
            folder_id,
            dry_run,
            &result,
        ),
        Discovery::Link(feed_url) => {
            subscribe_feed(conn, fetcher, &feed_url, title, folder_id, dry_run)
        }
    }
}

/// Compute the metadata to store from the fetch result.
///
/// # Errors
///
/// Returns [`MetroError::Network`] when the server answered `304` (or a
/// response without feed metadata) to a request that carried no validators,
/// which leaves nothing to subscribe to.
fn preview(
    normalized_url: String,
    explicit_title: Option<&str>,
    result: &FetchResult,
) -> Result<FeedPreview, MetroError> {
    let Some(metadata) = result.feed.as_ref().filter(|_| !result.is_not_modified()) else {
        return Err(MetroError::Network(format!(
            "failed to fetch {normalized_url}: server returned no feed content"
        )));
    };

    let placeholders = feeds::url_placeholders(&normalized_url)?;
    let declared_title = metadata
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let declared_site_url = metadata
        .site_url
        .as_deref()
        .map(str::trim)
        .filter(|site_url| !site_url.is_empty());

    let title = explicit_title
        .or(declared_title)
        .map_or(placeholders.title, str::to_owned);
    let kind = feeds::feed_kind(&normalized_url, metadata.kind);
    let site_url = declared_site_url.map_or(placeholders.site_url, str::to_owned);

    Ok(FeedPreview {
        url: normalized_url,
        title,
        site_url,
        kind,
        entry_count: result.entries.len(),
    })
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::sync::Mutex;

    use rusqlite::params;

    use super::*;
    use crate::{
        feed_sync::test_support::{self, MockFetcher},
        models::FolderKind,
    };

    const ATOM_URL: &str = "https://atom.example.com/atom.xml";
    const CHANNEL_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
    const CHANNEL_FEED_VARIANT: &str =
        "http://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001&foo=1";
    /// The channel's feed under a URL that Metro 0.1.0 stored as is.
    const LEGACY_CHANNEL_FEED: &str =
        "https://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
    const CHANNEL_PAGE: &str = "https://www.youtube.com/channel/UCmetroFixtureChannel001";
    const SHORT_URL: &str = "https://www.youtube.com/shorts/mfShort0001";

    /// The Atom document of a channel feed, holding one Short.
    fn channel_result(site_url: Option<&str>) -> FetchResult {
        test_support::modified(
            FeedKind::Atom,
            Some("Metro Fixture Channel"),
            site_url,
            vec![test_support::entry("yt:video:mfShort0001", Some(SHORT_URL))],
        )
    }

    /// Store the channel's feed under [`LEGACY_CHANNEL_FEED`], bypassing the
    /// normalization, as a database written by Metro 0.1.0 holds it.
    fn insert_legacy_channel_feed(conn: &mut Connection) -> FeedId {
        let id = feeds::add_feed(conn, CHANNEL_FEED, None, None).unwrap().id;
        conn.execute(
            "UPDATE feeds SET url = ?1, kind = 'atom' WHERE id = ?2",
            params![LEGACY_CHANNEL_FEED, id.inner()],
        )
        .unwrap();
        id
    }

    /// The stored `(url, kind, site_url)` of a feed.
    fn stored_feed(conn: &Connection, id: FeedId) -> (String, String, String) {
        conn.query_row(
            "SELECT url, kind, site_url FROM feeds WHERE id = ?1",
            params![id.inner()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn test_subscribe_stores_real_metadata_and_entries() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap();

        let SubscribeOutcome::Subscribed {
            id,
            feed,
            new_entries,
        } = outcome
        else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.kind, FeedKind::Atom);
        assert_eq!(feed.title, "Atom Blog");
        assert_eq!(feed.site_url, "https://atom.example.com/");
        assert_eq!(new_entries, 2);

        let (kind, title, site_url, etag, last_modified, last_fetch): (
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT kind, title, site_url, etag, last_modified, last_fetch \
                 FROM feeds WHERE id = ?1",
                params![id.inner()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(kind, "atom");
        assert_eq!(title, "Atom Blog");
        assert_eq!(site_url, "https://atom.example.com/");
        assert_eq!(etag.as_deref(), Some("\"atom-v1\""));
        assert_eq!(
            last_modified.as_deref(),
            Some("Fri, 02 Jan 2026 00:00:00 GMT")
        );
        assert!(last_fetch.is_some());
        assert_eq!(test_support::row_count(&conn, "entries"), 2);

        // The fetch was unconditional and used the normalized URL.
        let calls = fetcher.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, ATOM_URL);
        assert_eq!(calls[0].etag, None);
        assert_eq!(calls[0].last_modified, None);
    }

    /// Subscribing applies the default pruning window: an entry already
    /// outside it is not inserted, recent and undated entries are.
    #[test]
    fn test_subscribe_skips_entries_outside_default_window() {
        let mut conn = test_support::test_conn();
        let now = writer::now_unix();
        let fetcher = MockFetcher::new(move |_, _, _| {
            let mut old = test_support::entry("old", None);
            old.published = u64::try_from(now - i64::from(DEFAULT_WINDOW_DAYS + 1) * 86_400).ok();
            let mut undated = test_support::entry("undated", None);
            undated.published = None;
            Ok(test_support::modified(
                FeedKind::Rss,
                None,
                None,
                vec![old, test_support::entry("recent", None), undated],
            ))
        });

        let outcome = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap();

        let SubscribeOutcome::Subscribed {
            feed, new_entries, ..
        } = outcome
        else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        // The preview describes the fetched document, skipped entries included.
        assert_eq!(feed.entry_count, 3);
        assert_eq!(new_entries, 2);
        let mut statement = conn
            .prepare("SELECT guid FROM entries ORDER BY guid")
            .unwrap();
        let guids: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(guids, vec!["recent", "undated"]);
    }

    #[test]
    fn test_subscribe_explicit_title_wins() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            Some(" My Blog "),
            None,
            false,
        )
        .unwrap();

        let SubscribeOutcome::Subscribed { id, feed, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.title, "My Blog");
        let title: String = conn
            .query_row(
                "SELECT title FROM feeds WHERE id = ?1",
                params![id.inner()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(title, "My Blog");
    }

    #[test]
    fn test_subscribe_falls_back_to_placeholders() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| {
            Ok(test_support::modified(
                FeedKind::Rss,
                None,
                None,
                vec![test_support::entry("g1", None)],
            ))
        });

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            "https://Blog.Example.com/feed.xml",
            None,
            None,
            false,
        )
        .unwrap();

        let SubscribeOutcome::Subscribed { feed, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.url, "https://blog.example.com/feed.xml");
        assert_eq!(feed.title, "blog.example.com");
        assert_eq!(feed.site_url, "https://blog.example.com");
        assert_eq!(feed.kind, FeedKind::Rss);
    }

    #[test]
    fn test_subscribe_uses_given_folder() {
        let mut conn = test_support::test_conn();
        let folder = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, Some(folder), false).unwrap();

        let SubscribeOutcome::Subscribed { id, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        let folder_id: i64 = conn
            .query_row(
                "SELECT folder_id FROM feeds WHERE id = ?1",
                params![id.inner()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(u64::try_from(folder_id).unwrap(), folder.inner());
    }

    #[test]
    fn test_subscribe_network_failure_writes_nothing() {
        let mut conn = test_support::test_conn();
        let fetcher =
            MockFetcher::new(|_, _, _| Err(MetroError::Network("connection refused".to_string())));

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap_err();

        assert!(matches!(error, MetroError::Network(_)));
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "entries"), 0);
        // Not even the default folder is created.
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_parse_failure_writes_nothing() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| {
            Err(MetroError::Generic("failed to parse feed".to_string()))
        });

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap_err();

        assert!(matches!(error, MetroError::Generic(_)));
        assert_eq!(error.exit_code(), 1);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_unexpected_not_modified_is_network_error() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::not_modified()));

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap_err();

        assert!(matches!(error, MetroError::Network(_)));
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
    }

    #[test]
    fn test_subscribe_duplicate_is_returned_without_fetching() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));
        let first = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };

        let second = subscribe_feed(
            &mut conn,
            &fetcher,
            "https://ATOM.example.com/atom.xml?utm_source=x",
            None,
            None,
            false,
        )
        .unwrap();

        assert_eq!(second, SubscribeOutcome::Duplicate { id });
        assert_eq!(fetcher.calls().len(), 1, "duplicate must not be fetched");
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
    }

    /// A channel feed is served as Atom but stored as `youtube`, under its
    /// canonical URL, with the channel page as site URL even when the
    /// document declares none.
    #[test]
    fn test_subscribe_youtube_variant_stores_canonical_feed() {
        for declared_site_url in [Some(CHANNEL_PAGE), None] {
            let mut conn = test_support::test_conn();
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(declared_site_url)));

            let outcome =
                subscribe_feed(&mut conn, &fetcher, CHANNEL_FEED_VARIANT, None, None, false)
                    .unwrap();

            let SubscribeOutcome::Subscribed { id, feed, .. } = outcome else {
                panic!("expected Subscribed, got {outcome:?}");
            };
            assert_eq!(feed.kind, FeedKind::Youtube);
            assert_eq!(feed.title, "Metro Fixture Channel");
            assert_eq!(
                stored_feed(&conn, id),
                (
                    CHANNEL_FEED.to_string(),
                    "youtube".to_string(),
                    CHANNEL_PAGE.to_string()
                )
            );
            let calls = fetcher.calls();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].url, CHANNEL_FEED);

            // The link of a Short is stored as published.
            let entry_url: String = conn
                .query_row("SELECT url FROM entries", [], |row| row.get(0))
                .unwrap();
            assert_eq!(entry_url, SHORT_URL);
        }
    }

    #[test]
    fn test_subscribe_youtube_variant_of_subscribed_feed_is_duplicate() {
        let mut conn = test_support::test_conn();
        let id = feeds::add_feed(&mut conn, CHANNEL_FEED, None, None)
            .unwrap()
            .id;
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome =
            subscribe_feed(&mut conn, &fetcher, CHANNEL_FEED_VARIANT, None, None, false).unwrap();

        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
    }

    /// A channel stored under a non-canonical URL is a duplicate for every
    /// variant, without any request, and keeps its stored URL.
    #[test]
    fn test_subscribe_channel_stored_under_another_url_is_duplicate() {
        let mut conn = test_support::test_conn();
        let id = insert_legacy_channel_feed(&mut conn);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for url in [LEGACY_CHANNEL_FEED, CHANNEL_FEED, CHANNEL_FEED_VARIANT] {
            let outcome = subscribe_feed(&mut conn, &fetcher, url, None, None, false).unwrap();
            assert_eq!(outcome, SubscribeOutcome::Duplicate { id }, "{url}");
        }

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
        assert_eq!(stored_feed(&conn, id).0, LEGACY_CHANNEL_FEED);
    }

    /// The re-check inside the write transaction uses the same rule: a
    /// channel that appeared under another URL during the fetch is a
    /// duplicate.
    #[test]
    fn test_store_subscription_rechecks_channel_stored_under_another_url() {
        let mut conn = test_support::test_conn();
        let id = insert_legacy_channel_feed(&mut conn);

        let outcome = store_subscription(
            &mut conn,
            CHANNEL_FEED.to_string(),
            None,
            None,
            false,
            &channel_result(None),
        )
        .unwrap();

        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
        assert_eq!(test_support::row_count(&conn, "entries"), 0);
    }

    #[test]
    fn test_subscribe_youtube_dry_run_reports_youtube_kind() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome =
            subscribe_feed(&mut conn, &fetcher, CHANNEL_FEED_VARIANT, None, None, true).unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.url, CHANNEL_FEED);
        assert_eq!(feed.kind, FeedKind::Youtube);
        assert_eq!(feed.site_url, CHANNEL_PAGE);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
    }

    /// A playlist feed has no channel: it is a regular feed.
    #[test]
    fn test_subscribe_youtube_playlist_keeps_parsed_kind() {
        let mut conn = test_support::test_conn();
        let playlist = "https://www.youtube.com/feeds/videos.xml?playlist_id=PLfixture01";
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome = subscribe_feed(&mut conn, &fetcher, playlist, None, None, false).unwrap();

        let SubscribeOutcome::Subscribed { id, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(
            stored_feed(&conn, id),
            (
                playlist.to_string(),
                "atom".to_string(),
                "https://www.youtube.com".to_string()
            )
        );
    }

    #[test]
    fn test_subscribe_dry_run_writes_nothing() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, true).unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.kind, FeedKind::Atom);
        assert_eq!(feed.title, "Atom Blog");
        assert_eq!(feed.entry_count, 2);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "entries"), 0);
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_unknown_folder_fails_before_fetching() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let error = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            None,
            Some(FolderId::new(999)),
            false,
        )
        .unwrap_err();

        assert!(matches!(error, MetroError::NotFound(_)));
        assert_eq!(fetcher.calls(), []);
    }

    #[test]
    fn test_subscribe_rejects_blank_title_and_bad_url() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let blank = subscribe_feed(&mut conn, &fetcher, ATOM_URL, Some("  "), None, false);
        assert!(matches!(blank, Err(MetroError::Usage(_))));
        let bad_url = subscribe_feed(&mut conn, &fetcher, "ftp://x", None, None, false);
        assert!(matches!(bad_url, Err(MetroError::Usage(_))));
        assert_eq!(fetcher.calls(), []);
    }

    /// A discoverer answering from a closure and recording its inputs.
    struct MockDiscoverer<R> {
        respond: R,
        calls: Mutex<Vec<String>>,
    }

    /// Discovery result of a direct feed URL serving [`atom_result`].
    #[expect(
        clippy::unnecessary_wraps,
        reason = "mock responder: must match the fallible `Fn(&str) -> Result<_, MetroError>` signature the mock takes"
    )]
    fn direct_feed(_url: &str) -> Result<Discovery, MetroError> {
        Ok(Discovery::Feed(test_support::atom_result()))
    }

    /// Discovery result of a page advertising [`ATOM_URL`].
    #[expect(
        clippy::unnecessary_wraps,
        reason = "mock responder: must match the fallible `Fn(&str) -> Result<_, MetroError>` signature the mock takes"
    )]
    fn page_linking_atom(_url: &str) -> Result<Discovery, MetroError> {
        Ok(Discovery::Link(ATOM_URL.to_string()))
    }

    impl<R: Fn(&str) -> Result<Discovery, MetroError>> MockDiscoverer<R> {
        fn new(respond: R) -> Self {
            Self {
                respond,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl<R: Fn(&str) -> Result<Discovery, MetroError>> FeedDiscoverer for MockDiscoverer<R> {
        fn discover(&self, url: &str) -> Result<Discovery, MetroError> {
            self.calls.lock().unwrap().push(url.to_string());
            (self.respond)(url)
        }
    }

    #[test]
    fn test_subscribe_url_discovers_then_subscribes() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(page_linking_atom);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            "https://Atom.example.com/?utm_source=x",
            None,
            None,
            false,
        )
        .unwrap();

        let SubscribeOutcome::Subscribed { feed, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.url, ATOM_URL);
        // Discovery requests the normalized input URL.
        assert_eq!(discoverer.calls(), vec!["https://atom.example.com"]);
        // The page's advertised feed is then fetched once.
        let calls = fetcher.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, ATOM_URL);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
    }

    /// A direct feed URL is stored from discovery's single response: the
    /// fetcher is never called, and the response validators are kept.
    #[test]
    fn test_subscribe_url_direct_feed_reuses_first_response() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            "https://ATOM.example.com/atom.xml#top",
            Some("Mine"),
            None,
            false,
        )
        .unwrap();

        let SubscribeOutcome::Subscribed {
            id,
            feed,
            new_entries,
        } = outcome
        else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.url, ATOM_URL);
        assert_eq!(feed.title, "Mine");
        assert_eq!(feed.kind, FeedKind::Atom);
        assert_eq!(new_entries, 2);
        assert_eq!(discoverer.calls(), vec![ATOM_URL]);
        assert!(
            fetcher.calls().is_empty(),
            "a direct feed is requested once"
        );

        let (url, etag, last_modified, last_fetch): (
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT url, etag, last_modified, last_fetch FROM feeds WHERE id = ?1",
                params![id.inner()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(url, ATOM_URL);
        assert_eq!(etag.as_deref(), Some("\"atom-v1\""));
        assert_eq!(
            last_modified.as_deref(),
            Some("Fri, 02 Jan 2026 00:00:00 GMT")
        );
        assert!(last_fetch.is_some());
        assert_eq!(test_support::row_count(&conn, "entries"), 2);
    }

    #[test]
    fn test_subscribe_url_direct_feed_dry_run_writes_nothing() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome =
            subscribe_url(&mut conn, &discoverer, &fetcher, ATOM_URL, None, None, true).unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.url, ATOM_URL);
        assert_eq!(feed.entry_count, 2);
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_url_duplicate_input_skips_network() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));
        let first = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            ATOM_URL,
            None,
            None,
            false,
        )
        .unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };

        let second = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            ATOM_URL,
            None,
            None,
            false,
        )
        .unwrap();

        assert_eq!(second, SubscribeOutcome::Duplicate { id });
        assert_eq!(
            discoverer.calls().len(),
            1,
            "duplicate must not be requested"
        );
        assert_eq!(fetcher.calls(), []);
    }

    #[test]
    fn test_subscribe_url_discovered_duplicate_is_reported() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));
        let first = subscribe_feed(&mut conn, &fetcher, ATOM_URL, None, None, false).unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };
        let discoverer = MockDiscoverer::new(page_linking_atom);

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            "https://atom.example.com",
            None,
            None,
            false,
        )
        .unwrap();

        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        assert_eq!(discoverer.calls().len(), 1);
        assert_eq!(fetcher.calls().len(), 1, "duplicate must not be fetched");
    }

    /// Both ways to reach a channel feed, typed or advertised by a page,
    /// recognize a variant of an already-subscribed one.
    #[test]
    fn test_subscribe_url_youtube_variant_is_duplicate() {
        let mut conn = test_support::test_conn();
        let id = feeds::add_feed(&mut conn, CHANNEL_FEED, None, None)
            .unwrap()
            .id;
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer =
            MockDiscoverer::new(|_| Ok(Discovery::Link(CHANNEL_FEED_VARIANT.to_string())));

        let typed = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            CHANNEL_FEED_VARIANT,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(typed, SubscribeOutcome::Duplicate { id });
        assert_eq!(discoverer.calls(), Vec::<String>::new());

        let advertised = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            "https://blog.example.com",
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(advertised, SubscribeOutcome::Duplicate { id });
        assert_eq!(discoverer.calls(), vec!["https://blog.example.com"]);

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
    }

    /// Same for a channel stored under a non-canonical URL.
    #[test]
    fn test_subscribe_url_channel_stored_under_another_url_is_duplicate() {
        let mut conn = test_support::test_conn();
        let id = insert_legacy_channel_feed(&mut conn);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer = MockDiscoverer::new(|_| Ok(Discovery::Link(CHANNEL_FEED.to_string())));

        for url in [
            LEGACY_CHANNEL_FEED,
            CHANNEL_FEED,
            "https://blog.example.com",
        ] {
            let outcome =
                subscribe_url(&mut conn, &discoverer, &fetcher, url, None, None, false).unwrap();
            assert_eq!(outcome, SubscribeOutcome::Duplicate { id }, "{url}");
        }

        // Only the page had to be requested, to find its feed.
        assert_eq!(discoverer.calls(), vec!["https://blog.example.com"]);
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 1);
    }

    /// A new channel feed typed as a variant is requested and stored under
    /// its canonical URL.
    #[test]
    fn test_subscribe_url_youtube_variant_stores_canonical_feed() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer = MockDiscoverer::new(|_| Ok(Discovery::Feed(channel_result(None))));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            CHANNEL_FEED_VARIANT,
            None,
            None,
            false,
        )
        .unwrap();

        let SubscribeOutcome::Subscribed { id, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(discoverer.calls(), vec![CHANNEL_FEED]);
        assert_eq!(
            stored_feed(&conn, id),
            (
                CHANNEL_FEED.to_string(),
                "youtube".to_string(),
                CHANNEL_PAGE.to_string()
            )
        );
    }

    #[test]
    fn test_subscribe_url_validates_before_network() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let bad_url = subscribe_url(&mut conn, &discoverer, &fetcher, "nope", None, None, false);
        assert!(matches!(bad_url, Err(MetroError::Usage(_))));
        let blank = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            ATOM_URL,
            Some(" "),
            None,
            false,
        );
        assert!(matches!(blank, Err(MetroError::Usage(_))));
        let folder = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            ATOM_URL,
            None,
            Some(FolderId::new(999)),
            false,
        );
        assert!(matches!(folder, Err(MetroError::NotFound(_))));

        assert_eq!(discoverer.calls(), Vec::<String>::new());
        assert_eq!(fetcher.calls(), []);
    }

    #[test]
    fn test_subscribe_url_discovery_errors_write_nothing() {
        let mut conn = test_support::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));
        let offline = MockDiscoverer::new(|_| Err(MetroError::Network("timed out".to_string())));
        let no_feed = MockDiscoverer::new(|_| Err(MetroError::NotFound("no feed".to_string())));
        let homepage = "https://blog.example.com";

        let network = subscribe_url(&mut conn, &offline, &fetcher, homepage, None, None, false);
        assert_eq!(network.unwrap_err().exit_code(), 4);
        let missing = subscribe_url(&mut conn, &no_feed, &fetcher, homepage, None, None, false);
        assert_eq!(missing.unwrap_err().exit_code(), 3);

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_url_dry_run_writes_nothing() {
        let mut conn = test_support::test_conn();
        let discoverer = MockDiscoverer::new(page_linking_atom);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &fetcher,
            "https://atom.example.com",
            None,
            None,
            true,
        )
        .unwrap();

        assert!(matches!(outcome, SubscribeOutcome::DryRun { .. }));
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
        assert_eq!(test_support::row_count(&conn, "folders"), 0);
    }
}
