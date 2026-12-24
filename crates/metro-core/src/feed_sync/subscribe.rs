//! Subscribe-time first fetch: subscribing fetches the feed before writing,
//! so the real kind and title are stored at once and dead URLs fail fast.
//!
//! [`subscribe_feed`] subscribes to a known feed URL; `metro feeds add` goes
//! through [`subscribe_url`], which adds `YouTube` channel input and
//! autodiscovery, and shares the same storage steps. Unlike the network-free
//! [`crate::store::feeds::add_feed`], both fetch the feed **before** writing
//! anything, so:
//!
//! - typos and dead URLs fail fast and leave the database untouched;
//! - the stored `kind`, `site_url`, and title are the real ones from the
//!   first response instead of placeholders;
//! - the initial entries, validators (`etag` / `last_modified`), and
//!   `last_fetch` are stored together with the feed row in **one**
//!   transaction, through the write path every newly fetched feed takes
//!   (`writer::insert_fetched_feed`), which ends like a refresh. Storing
//!   validators without entries would make the next refresh receive a `304`
//!   and never insert them.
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
//! 5. Compute the final metadata ([`FeedPreview`]) with
//!    `writer::new_feed_metadata`: the explicit title, else the declared one,
//!    else the URL host; the real kind and site URL. The feed of a `YouTube`
//!    username (`?user=name`) gets the canonical URL of its channel here,
//!    since only the document names the channel.
//! 6. With `dry_run`, return [`SubscribeOutcome::DryRun`] without writing
//!    (not even the default `Unsorted` folder), or
//!    [`SubscribeOutcome::Duplicate`] when the final URL is subscribed.
//! 7. Otherwise, in one `IMMEDIATE` transaction, re-check for a duplicate
//!    (a concurrent one, or one that only the final URL reveals), resolve the folder (creating the default `Unsorted` if
//!    needed), insert the feed row, and apply the fetch result exactly as a
//!    refresh would. A duplicate found here or a database error rolls all of
//!    it back, the default folder included.
//!
//! # Subscribing from user input
//!
//! [`subscribe_url`] is the entry point for frontends (`metro feeds add`,
//! later the TUI): it accepts what the user typed, which may be a feed URL,
//! a blog homepage or a `YouTube` channel. [`youtube::classify_input`] picks
//! the path from the text alone:
//!
//! | Input | Path | Requests |
//! |---|---|---|
//! | `UC…` id, `/channel/UC…` URL, channel feed URL | [channel](self#youtube-channels) | the feed |
//! | `@handle`, `/c/`, `/user/` or `/` name | [channel](self#youtube-channels) | the channel page, then the feed |
//! | any other `YouTube` page (video, playlist, …) | [`MetroError::Usage`] | none |
//! | anything else, including a playlist feed or a `?user=` channel feed | [autodiscovery](self#autodiscovery) | the URL, then the feed it advertises, if any |
//!
//! Malformed channel input (such as `@` alone) is a usage error too, without
//! any request.
//!
//! ## `YouTube` channels
//!
//! A channel is always subscribed through its canonical feed URL, so no
//! autodiscovery is needed:
//!
//! 1. A handle or legacy name must first be turned into a channel id by a
//!    [`ChannelResolver`], which requests the channel page. The explicit
//!    title and the folder are validated **before** that request. Resolution
//!    errors are returned as is (`NotFound` → exit 3, `Network` → exit 4)
//!    and nothing is written.
//! 2. [`subscribe_feed`] is called with the canonical feed URL of the id. It
//!    checks for a duplicate before fetching, so an already-subscribed
//!    channel costs no request when its id was given, and only the channel
//!    page when a name was: a name alone does not tell which channel it is.
//!
//! ## Autodiscovery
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
//!    validators, exactly as steps 5–7 of the [flow](self#flow).
//! 4. [`Discovery::Link`]: the URL is a page advertising a feed, and
//!    [`subscribe_feed`] is called with the discovered URL, which re-checks
//!    duplicates (a homepage may advertise an already-subscribed feed)
//!    before fetching it.

use rusqlite::{Connection, TransactionBehavior};

use crate::{
    MetroError,
    feed_sync::{
        FeedFetcher,
        writer::{self, FeedPreview, InsertedFeed},
    },
    http::{
        client::FetchResult,
        discovery::{Discovery, FeedDiscoverer},
        youtube::ChannelResolver,
    },
    models::{FeedId, FolderId},
    store::{
        feeds, folders,
        prune::{DEFAULT_WINDOW_DAYS, EntryWindow},
    },
    youtube::{self, ChannelId, ChannelPage, YoutubeInput},
};

/// Options of [`subscribe_feed`] and [`subscribe_url`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SubscribeOptions<'a> {
    /// Title that overrides the one the feed declares. It must not be blank.
    pub title: Option<&'a str>,
    /// Feed folder to put the feed in; `None` for the default `Unsorted` one.
    pub folder_id: Option<FolderId>,
    /// Make the requests and return what would be stored, but write nothing.
    pub dry_run: bool,
}

/// Result of [`subscribe_feed`] and [`subscribe_url`].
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
    /// The feed was already subscribed; nothing was written.
    ///
    /// The feed itself was not fetched, unless another process subscribed to
    /// it during the fetch, or only its document told which `YouTube` channel
    /// it belongs to. [`subscribe_url`] may still have requested the
    /// page that led to it (a channel page or a homepage).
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
/// See the [module documentation](self) for the exact flow.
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
    options: &SubscribeOptions<'_>,
) -> Result<SubscribeOutcome, MetroError> {
    let subscription = match check_subscription(conn, url, options)? {
        Checked::New(subscription) => subscription,
        Checked::Duplicate(id) => return Ok(SubscribeOutcome::Duplicate { id }),
    };
    let result = fetcher.fetch(&subscription.url, None, None)?;
    store_subscription(conn, subscription, options.dry_run, &result)
}

/// A subscription that passed the checks of [`check_subscription`].
struct NewSubscription<'a> {
    /// Normalized URL the feed is stored under.
    url: String,
    /// Title given by the user, trimmed and not blank.
    explicit_title: Option<&'a str>,
    /// Existing feed folder; `None` for the default one.
    folder_id: Option<FolderId>,
}

/// Result of [`check_subscription`].
enum Checked<'a> {
    /// The feed can be fetched.
    New(NewSubscription<'a>),
    /// The feed is already subscribed, with this ID.
    Duplicate(FeedId),
}

/// Steps 1–3 of the [flow](self#flow): everything that can be checked before
/// any network access.
///
/// A duplicate wins over an invalid folder, which would not be used.
///
/// # Errors
///
/// - [`MetroError::Usage`] for an invalid URL, a blank explicit title, or a
///   folder that is not a feed folder.
/// - [`MetroError::NotFound`] when the given folder does not exist.
/// - [`MetroError::Generic`] when a database query fails.
fn check_subscription<'a>(
    conn: &Connection,
    url: &str,
    options: &SubscribeOptions<'a>,
) -> Result<Checked<'a>, MetroError> {
    let url = feeds::normalize_feed_url(url)?;
    let explicit_title = feeds::validate_explicit_title(options.title)?;
    if let Some(id) = feeds::find_feed_by_url(conn, &url)? {
        return Ok(Checked::Duplicate(id));
    }
    if let Some(folder_id) = options.folder_id {
        feeds::ensure_feed_folder(conn, folder_id)?;
    }
    Ok(Checked::New(NewSubscription {
        url,
        explicit_title,
        folder_id: options.folder_id,
    }))
}

/// Steps 5–7 of the [flow](self#flow): turn an already fetched feed into the
/// preview and, unless `dry_run`, store the subscription.
///
/// Shared by [`subscribe_feed`] (after its own fetch) and
/// [`subscribe_discovered`] (with the first response of a direct feed URL).
///
/// # Errors
///
/// [`MetroError::Network`] when `result` carries no feed content (see
/// [`writer::new_feed_metadata`]), [`MetroError::Generic`] when a database
/// operation fails. Nothing is written on error.
fn store_subscription(
    conn: &mut Connection,
    subscription: NewSubscription<'_>,
    dry_run: bool,
    result: &FetchResult,
) -> Result<SubscribeOutcome, MetroError> {
    let NewSubscription {
        url,
        explicit_title,
        folder_id,
    } = subscription;
    let feed = writer::new_feed_metadata(url, explicit_title, result)?;

    if dry_run {
        return Ok(match feeds::find_feed_by_url(conn, &feed.url)? {
            Some(id) => SubscribeOutcome::Duplicate { id },
            None => SubscribeOutcome::DryRun { feed },
        });
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(id) = feeds::find_feed_by_url(&tx, &feed.url)? {
        // Another process subscribed the same URL while we were fetching, or
        // the document revealed an already subscribed channel.
        tx.rollback()?;
        return Ok(SubscribeOutcome::Duplicate { id });
    }

    // Created in this transaction and only once the feed is known to be new,
    // so neither a duplicate nor a failed insert leaves an empty folder.
    let folder_id = folders::requested_or_default_in(&tx, folder_id)?;
    let window = EntryWindow::new(DEFAULT_WINDOW_DAYS, writer::now_unix())?;
    let InsertedFeed { id, new_entries } =
        writer::insert_fetched_feed(&tx, &feed, folder_id, result, window)?;
    tx.commit()?;

    Ok(SubscribeOutcome::Subscribed {
        id,
        feed,
        new_entries,
    })
}

/// Check the input of [`subscribe_url`] without a database or the network.
///
/// It runs the checks [`subscribe_url`] makes on the text it is given, so what
/// passes here is only refused there for another reason. Callers that must
/// reject bad input before opening the database can call it up front;
/// [`subscribe_url`] does not rely on it.
///
/// # Errors
///
/// [`MetroError::Usage`] for an invalid URL, malformed channel input, a
/// `YouTube` page that is not a channel, or a blank explicit title.
pub fn validate_subscribe_input(url: &str, title: Option<&str>) -> Result<(), MetroError> {
    match youtube::classify_input(url)? {
        YoutubeInput::Unsupported { reason } => return Err(MetroError::Usage(reason)),
        YoutubeInput::NotYoutube => {
            feeds::normalize_feed_url(url)?;
        }
        YoutubeInput::ChannelId(_) | YoutubeInput::Handle(_) | YoutubeInput::LegacyName { .. } => {}
    }
    feeds::validate_explicit_title(title)?;
    Ok(())
}

/// Subscribe to a feed given as a feed URL, a homepage URL or a `YouTube`
/// channel.
///
/// A channel is subscribed through its canonical feed URL (fetched with
/// `fetcher`), after `resolver` has found the channel id when only a handle
/// or legacy name was given. Any other input is requested once through
/// `discoverer`: a direct feed is stored from that response, a page's
/// advertised feed is handed to [`subscribe_feed`] (and fetched with
/// `fetcher`). See the
/// [module documentation](self#subscribing-from-user-input) for the flow.
/// `options` are those of [`subscribe_feed`].
///
/// # Errors
///
/// - [`MetroError::Usage`] for an invalid URL, malformed channel input, a
///   `YouTube` page that is not a channel, a blank explicit title, or a
///   folder that is not a feed folder (all before any network access).
/// - [`MetroError::NotFound`] when the given folder does not exist (before
///   any network access), when a handle or legacy name cannot be resolved to
///   a channel, or when the response is neither a feed nor a page advertising
///   one.
/// - [`MetroError::Network`] when channel resolution, discovery or the feed
///   download fails.
/// - [`MetroError::Generic`] when a body served as a feed (or the
///   discovered feed) does not parse, or a database operation fails.
///
/// On any error, nothing is written.
pub fn subscribe_url<D: FeedDiscoverer, R: ChannelResolver, F: FeedFetcher>(
    conn: &mut Connection,
    discoverer: &D,
    resolver: &R,
    fetcher: &F,
    url: &str,
    options: &SubscribeOptions<'_>,
) -> Result<SubscribeOutcome, MetroError> {
    let channel_id = match youtube::classify_input(url)? {
        YoutubeInput::ChannelId(id) => id,
        YoutubeInput::Handle(handle) => {
            let page = ChannelPage::Handle(&handle);
            resolve_channel(conn, resolver, page, options)?
        }
        YoutubeInput::LegacyName { kind, name } => {
            let page = ChannelPage::LegacyName { kind, name: &name };
            resolve_channel(conn, resolver, page, options)?
        }
        YoutubeInput::Unsupported { reason } => return Err(MetroError::Usage(reason)),
        YoutubeInput::NotYoutube => {
            return subscribe_discovered(conn, discoverer, fetcher, url, options);
        }
    };

    let feed_url = youtube::canonical_feed_url(&channel_id);
    subscribe_feed(conn, fetcher, &feed_url, options)
}

/// Find the id of a channel known by name, after the checks that need no
/// network.
///
/// [`subscribe_feed`] repeats these checks, but only once the channel page
/// has been requested, which is too late to fail fast.
///
/// # Errors
///
/// [`MetroError::Usage`] or [`MetroError::NotFound`] for an invalid title or
/// folder, before any request; otherwise the resolver's error, unchanged.
fn resolve_channel<R: ChannelResolver>(
    conn: &Connection,
    resolver: &R,
    page: ChannelPage<'_>,
    options: &SubscribeOptions<'_>,
) -> Result<ChannelId, MetroError> {
    feeds::validate_explicit_title(options.title)?;
    if let Some(folder_id) = options.folder_id {
        feeds::ensure_feed_folder(conn, folder_id)?;
    }
    resolver.resolve(page)
}

/// The [autodiscovery](self#autodiscovery) path of [`subscribe_url`], for
/// input that is not a `YouTube` channel.
///
/// # Errors
///
/// See [`subscribe_url`].
fn subscribe_discovered<D: FeedDiscoverer, F: FeedFetcher>(
    conn: &mut Connection,
    discoverer: &D,
    fetcher: &F,
    url: &str,
    options: &SubscribeOptions<'_>,
) -> Result<SubscribeOutcome, MetroError> {
    let subscription = match check_subscription(conn, url, options)? {
        Checked::New(subscription) => subscription,
        Checked::Duplicate(id) => return Ok(SubscribeOutcome::Duplicate { id }),
    };

    // The normalized URL is requested so a direct feed's response is the one
    // of the URL it is stored under (and later refreshed from).
    match discoverer.discover(&subscription.url)? {
        Discovery::Feed(result) => store_subscription(conn, subscription, options.dry_run, &result),
        Discovery::Link(feed_url) => subscribe_feed(conn, fetcher, &feed_url, options),
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::sync::Mutex;

    use rusqlite::params;

    use super::*;
    use crate::{
        db,
        models::{FeedKind, FolderKind},
        test_utils::{self, MockFetcher, MockResolver, TempPath},
        youtube::samples::{
            CHANNEL_FEED, CHANNEL_FEED_VARIANT, CHANNEL_ID, CHANNEL_PAGE, LEGACY_CHANNEL_FEED,
        },
    };

    const ATOM_URL: &str = "https://atom.example.com/atom.xml";
    /// The channel's feed under its username, which does not tell the id.
    const USERNAME_FEED: &str = "https://www.youtube.com/feeds/videos.xml?user=metro";
    const SHORT_URL: &str = "https://www.youtube.com/shorts/mfShort0001";

    /// The Atom document of a channel feed, holding one Short.
    fn channel_result(site_url: Option<&str>) -> FetchResult {
        test_utils::modified(
            FeedKind::Atom,
            Some("Metro Fixture Channel"),
            site_url,
            vec![test_utils::entry("yt:video:mfShort0001", Some(SHORT_URL))],
        )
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
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default()).unwrap();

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
        assert_eq!(test_utils::row_count(&conn, "entries"), 2);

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
        let mut conn = test_utils::test_conn();
        let now = writer::now_unix();
        let fetcher = MockFetcher::new(move |_, _, _| {
            let mut old = test_utils::entry("old", None);
            old.published = u64::try_from(now - i64::from(DEFAULT_WINDOW_DAYS + 1) * 86_400).ok();
            let mut undated = test_utils::entry("undated", None);
            undated.published = None;
            Ok(test_utils::modified(
                FeedKind::Rss,
                None,
                None,
                vec![old, test_utils::entry("recent", None), undated],
            ))
        });

        let outcome =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default()).unwrap();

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
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                title: Some(" My Blog "),
                ..SubscribeOptions::default()
            },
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
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| {
            Ok(test_utils::modified(
                FeedKind::Rss,
                None,
                None,
                vec![test_utils::entry("g1", None)],
            ))
        });

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            "https://Blog.Example.com/feed.xml",
            &SubscribeOptions::default(),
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
        let mut conn = test_utils::test_conn();
        let folder = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                folder_id: Some(folder),
                ..SubscribeOptions::default()
            },
        )
        .unwrap();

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
        let mut conn = test_utils::test_conn();
        let fetcher =
            MockFetcher::new(|_, _, _| Err(MetroError::Network("connection refused".to_string())));

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default())
            .unwrap_err();

        assert!(matches!(error, MetroError::Network(_)));
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "entries"), 0);
        // Not even the default folder is created.
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_parse_failure_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| {
            Err(MetroError::Generic("failed to parse feed".to_string()))
        });

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default())
            .unwrap_err();

        assert!(matches!(error, MetroError::Generic(_)));
        assert_eq!(error.exit_code(), 1);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_unexpected_not_modified_is_network_error() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default())
            .unwrap_err();

        assert!(matches!(error, MetroError::Network(_)));
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
    }

    #[test]
    fn test_subscribe_duplicate_is_returned_without_fetching() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));
        let first =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default()).unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };

        let second = subscribe_feed(
            &mut conn,
            &fetcher,
            "https://ATOM.example.com/atom.xml?utm_source=x",
            &SubscribeOptions::default(),
        )
        .unwrap();

        assert_eq!(second, SubscribeOutcome::Duplicate { id });
        assert_eq!(fetcher.calls().len(), 1, "duplicate must not be fetched");
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    /// A channel feed is served as Atom but stored as `youtube`, under its
    /// canonical URL, with the channel page as site URL even when the
    /// document declares none.
    #[test]
    fn test_subscribe_youtube_variant_stores_canonical_feed() {
        for declared_site_url in [Some(CHANNEL_PAGE), None] {
            let mut conn = test_utils::test_conn();
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(declared_site_url)));

            let outcome = subscribe_feed(
                &mut conn,
                &fetcher,
                CHANNEL_FEED_VARIANT,
                &SubscribeOptions::default(),
            )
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
        let mut conn = test_utils::test_conn();
        let id = feeds::add_feed(&mut conn, CHANNEL_FEED, None, None)
            .unwrap()
            .id;
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            CHANNEL_FEED_VARIANT,
            &SubscribeOptions::default(),
        )
        .unwrap();

        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    /// A channel stored under a non-canonical URL is a duplicate for every
    /// variant, without any request, and keeps its stored URL.
    #[test]
    fn test_subscribe_channel_stored_under_another_url_is_duplicate() {
        let mut conn = test_utils::test_conn();
        let id = test_utils::insert_legacy_channel_feed(&mut conn);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for url in [LEGACY_CHANNEL_FEED, CHANNEL_FEED, CHANNEL_FEED_VARIANT] {
            let outcome =
                subscribe_feed(&mut conn, &fetcher, url, &SubscribeOptions::default()).unwrap();
            assert_eq!(outcome, SubscribeOutcome::Duplicate { id }, "{url}");
        }

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
        assert_eq!(stored_feed(&conn, id).0, LEGACY_CHANNEL_FEED);
    }

    /// The re-check inside the write transaction uses the same rule: a
    /// channel that appeared under another URL during the fetch is a
    /// duplicate.
    #[test]
    fn test_store_subscription_rechecks_channel_stored_under_another_url() {
        let mut conn = test_utils::test_conn();
        let id = test_utils::insert_legacy_channel_feed(&mut conn);

        let outcome = store_subscription(
            &mut conn,
            NewSubscription {
                url: CHANNEL_FEED.to_string(),
                explicit_title: None,
                folder_id: None,
            },
            false,
            &channel_result(None),
        )
        .unwrap();

        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
        assert_eq!(test_utils::row_count(&conn, "entries"), 0);
    }

    /// Another process subscribes the same feed, in its own folder, while the
    /// feed is being fetched. The late subscription is a duplicate and leaves
    /// nothing behind, not even the default folder it no longer needs.
    #[test]
    fn test_subscribe_losing_a_race_leaves_no_default_folder() {
        let file = TempPath::new();
        let mut conn = db::open_migrated(file.path()).unwrap();
        let fetcher = MockFetcher::new(|url, _, _| {
            let mut other = db::open(file.path())?;
            let folder = folders::create_folder(&mut other, "Elsewhere", FolderKind::Feeds)?;
            feeds::add_feed(&mut other, url, None, Some(folder))?;
            Ok(test_utils::atom_result())
        });

        let outcome =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default()).unwrap();

        assert_eq!(fetcher.calls().len(), 1);
        let id = feeds::find_feed_by_url(&conn, ATOM_URL).unwrap().unwrap();
        assert_eq!(outcome, SubscribeOutcome::Duplicate { id });
        let folder_names: Vec<String> = folders::list_folders(&conn, FolderKind::Feeds)
            .unwrap()
            .into_iter()
            .map(|folder| folder.name)
            .collect();
        assert_eq!(folder_names, ["Elsewhere"]);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
        assert_eq!(test_utils::row_count(&conn, "entries"), 0);
    }

    #[test]
    fn test_subscribe_database_error_writes_nothing() {
        let mut conn = test_utils::test_conn();
        conn.execute_batch(
            "CREATE TRIGGER refuse_entries BEFORE INSERT ON entries \
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END",
        )
        .unwrap();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let error = subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default())
            .unwrap_err();

        assert!(matches!(error, MetroError::Generic(message) if message.contains("refused")));
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        // Not even the default folder is created.
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_youtube_dry_run_reports_youtube_kind() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            CHANNEL_FEED_VARIANT,
            &SubscribeOptions {
                dry_run: true,
                ..SubscribeOptions::default()
            },
        )
        .unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.url, CHANNEL_FEED);
        assert_eq!(feed.kind, FeedKind::Youtube);
        assert_eq!(feed.site_url, CHANNEL_PAGE);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
    }

    /// Subscribe with [`subscribe_url`] to a URL that serves the channel's
    /// feed, declaring the channel page.
    fn subscribe_direct_channel_feed(
        conn: &mut Connection,
        url: &str,
        dry_run: bool,
    ) -> SubscribeOutcome {
        let discoverer =
            MockDiscoverer::new(|_| Ok(Discovery::Feed(channel_result(Some(CHANNEL_PAGE)))));
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(Some(CHANNEL_PAGE))));
        subscribe_url(
            conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            url,
            &SubscribeOptions {
                dry_run,
                ..SubscribeOptions::default()
            },
        )
        .unwrap()
    }

    /// The feed of a username is the feed of a channel: whichever comes first,
    /// the other one is a duplicate.
    #[test]
    fn test_subscribe_url_username_feed_is_stored_as_its_channel() {
        let mut conn = test_utils::test_conn();

        let preview = subscribe_direct_channel_feed(&mut conn, USERNAME_FEED, true);
        let SubscribeOutcome::DryRun { feed } = preview else {
            panic!("expected DryRun, got {preview:?}");
        };
        assert_eq!(feed.url, CHANNEL_FEED);
        assert_eq!(feed.kind, FeedKind::Youtube);

        let outcome = subscribe_direct_channel_feed(&mut conn, USERNAME_FEED, false);
        let SubscribeOutcome::Subscribed { id, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(
            stored_feed(&conn, id),
            (
                CHANNEL_FEED.to_string(),
                "youtube".to_string(),
                CHANNEL_PAGE.to_string()
            )
        );

        for url in [CHANNEL_ID, USERNAME_FEED] {
            for dry_run in [true, false] {
                assert_eq!(
                    subscribe_direct_channel_feed(&mut conn, url, dry_run),
                    SubscribeOutcome::Duplicate { id },
                    "{url} {dry_run}"
                );
            }
        }
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
        assert_eq!(test_utils::entry_count(&conn, id), 1);
    }

    /// A playlist feed is not the feed of the channel it may link to.
    #[test]
    fn test_subscribe_url_playlist_linking_a_channel_stays_a_regular_feed() {
        let mut conn = test_utils::test_conn();
        let playlist = "https://www.youtube.com/feeds/videos.xml?playlist_id=PLfixture01";

        let outcome = subscribe_direct_channel_feed(&mut conn, playlist, false);

        let SubscribeOutcome::Subscribed { feed, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(feed.url, playlist);
        assert_eq!(feed.kind, FeedKind::Atom);
    }

    /// A playlist feed has no channel: it is a regular feed.
    #[test]
    fn test_subscribe_youtube_playlist_keeps_parsed_kind() {
        let mut conn = test_utils::test_conn();
        let playlist = "https://www.youtube.com/feeds/videos.xml?playlist_id=PLfixture01";
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        let outcome =
            subscribe_feed(&mut conn, &fetcher, playlist, &SubscribeOptions::default()).unwrap();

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
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                dry_run: true,
                ..SubscribeOptions::default()
            },
        )
        .unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.kind, FeedKind::Atom);
        assert_eq!(feed.title, "Atom Blog");
        assert_eq!(feed.entry_count, 2);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "entries"), 0);
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_unknown_folder_fails_before_fetching() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let error = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                folder_id: Some(FolderId::new(999)),
                ..SubscribeOptions::default()
            },
        )
        .unwrap_err();

        assert!(matches!(error, MetroError::NotFound(_)));
        assert_eq!(fetcher.calls(), []);
    }

    #[test]
    fn test_subscribe_rejects_blank_title_and_bad_url() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let blank = subscribe_feed(
            &mut conn,
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                title: Some("  "),
                ..SubscribeOptions::default()
            },
        );
        assert!(matches!(blank, Err(MetroError::Usage(_))));
        let bad_url = subscribe_feed(&mut conn, &fetcher, "ftp://x", &SubscribeOptions::default());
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
        Ok(Discovery::Feed(test_utils::atom_result()))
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

    /// A resolver for input that must not need one: any call fails the test.
    fn unused_resolver() -> impl ChannelResolver {
        MockResolver::new(|page| panic!("unexpected channel resolution: {page:?}"))
    }

    #[test]
    fn test_subscribe_url_discovers_then_subscribes() {
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(page_linking_atom);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "https://Atom.example.com/?utm_source=x",
            &SubscribeOptions::default(),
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
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    /// A direct feed URL is stored from discovery's single response: the
    /// fetcher is never called, and the response validators are kept.
    #[test]
    fn test_subscribe_url_direct_feed_reuses_first_response() {
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "https://ATOM.example.com/atom.xml#top",
            &SubscribeOptions {
                title: Some("Mine"),
                ..SubscribeOptions::default()
            },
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
        assert_eq!(test_utils::row_count(&conn, "entries"), 2);
    }

    #[test]
    fn test_subscribe_url_direct_feed_dry_run_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                dry_run: true,
                ..SubscribeOptions::default()
            },
        )
        .unwrap();

        let SubscribeOutcome::DryRun { feed } = outcome else {
            panic!("expected DryRun, got {outcome:?}");
        };
        assert_eq!(feed.url, ATOM_URL);
        assert_eq!(feed.entry_count, 2);
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_url_duplicate_input_skips_network() {
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));
        let first = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            ATOM_URL,
            &SubscribeOptions::default(),
        )
        .unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };

        let second = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            ATOM_URL,
            &SubscribeOptions::default(),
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
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));
        let first =
            subscribe_feed(&mut conn, &fetcher, ATOM_URL, &SubscribeOptions::default()).unwrap();
        let SubscribeOutcome::Subscribed { id, .. } = first else {
            panic!("expected Subscribed, got {first:?}");
        };
        let discoverer = MockDiscoverer::new(page_linking_atom);

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "https://atom.example.com",
            &SubscribeOptions::default(),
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
        let mut conn = test_utils::test_conn();
        let id = feeds::add_feed(&mut conn, CHANNEL_FEED, None, None)
            .unwrap()
            .id;
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer =
            MockDiscoverer::new(|_| Ok(Discovery::Link(CHANNEL_FEED_VARIANT.to_string())));

        let typed = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            CHANNEL_FEED_VARIANT,
            &SubscribeOptions::default(),
        )
        .unwrap();
        assert_eq!(typed, SubscribeOutcome::Duplicate { id });
        assert_eq!(discoverer.calls(), Vec::<String>::new());

        let advertised = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "https://blog.example.com",
            &SubscribeOptions::default(),
        )
        .unwrap();
        assert_eq!(advertised, SubscribeOutcome::Duplicate { id });
        assert_eq!(discoverer.calls(), vec!["https://blog.example.com"]);

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    /// Same for a channel stored under a non-canonical URL.
    #[test]
    fn test_subscribe_url_channel_stored_under_another_url_is_duplicate() {
        let mut conn = test_utils::test_conn();
        let id = test_utils::insert_legacy_channel_feed(&mut conn);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer = MockDiscoverer::new(|_| Ok(Discovery::Link(CHANNEL_FEED.to_string())));

        for url in [
            LEGACY_CHANNEL_FEED,
            CHANNEL_FEED,
            "https://blog.example.com",
        ] {
            let outcome = subscribe_url(
                &mut conn,
                &discoverer,
                &unused_resolver(),
                &fetcher,
                url,
                &SubscribeOptions::default(),
            )
            .unwrap();
            assert_eq!(outcome, SubscribeOutcome::Duplicate { id }, "{url}");
        }

        // Only the page had to be requested, to find its feed.
        assert_eq!(discoverer.calls(), vec!["https://blog.example.com"]);
        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    }

    /// A new channel feed typed as a variant is requested once and stored,
    /// under its canonical URL.
    #[test]
    fn test_subscribe_url_youtube_variant_stores_canonical_feed() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let discoverer = MockDiscoverer::new(|_| Ok(Discovery::Feed(channel_result(None))));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            CHANNEL_FEED_VARIANT,
            &SubscribeOptions::default(),
        )
        .unwrap();

        let SubscribeOutcome::Subscribed { id, .. } = outcome else {
            panic!("expected Subscribed, got {outcome:?}");
        };
        assert_eq!(discoverer.calls(), Vec::<String>::new());
        assert_eq!(fetched_urls(&fetcher), [CHANNEL_FEED]);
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
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(direct_feed);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let bad_url = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "nope",
            &SubscribeOptions::default(),
        );
        assert!(matches!(bad_url, Err(MetroError::Usage(_))));
        let blank = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                title: Some(" "),
                ..SubscribeOptions::default()
            },
        );
        assert!(matches!(blank, Err(MetroError::Usage(_))));
        let folder = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            ATOM_URL,
            &SubscribeOptions {
                folder_id: Some(FolderId::new(999)),
                ..SubscribeOptions::default()
            },
        );
        assert!(matches!(folder, Err(MetroError::NotFound(_))));

        assert_eq!(discoverer.calls(), Vec::<String>::new());
        assert_eq!(fetcher.calls(), []);
    }

    #[test]
    fn test_subscribe_url_discovery_errors_write_nothing() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));
        let offline = MockDiscoverer::new(|_| Err(MetroError::Network("timed out".to_string())));
        let no_feed = MockDiscoverer::new(|_| Err(MetroError::NotFound("no feed".to_string())));
        let homepage = "https://blog.example.com";

        let network = subscribe_url(
            &mut conn,
            &offline,
            &unused_resolver(),
            &fetcher,
            homepage,
            &SubscribeOptions::default(),
        );
        assert_eq!(network.unwrap_err().exit_code(), 4);
        let missing = subscribe_url(
            &mut conn,
            &no_feed,
            &unused_resolver(),
            &fetcher,
            homepage,
            &SubscribeOptions::default(),
        );
        assert_eq!(missing.unwrap_err().exit_code(), 3);

        assert_eq!(fetcher.calls(), []);
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    #[test]
    fn test_subscribe_url_dry_run_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let discoverer = MockDiscoverer::new(page_linking_atom);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::atom_result()));

        let outcome = subscribe_url(
            &mut conn,
            &discoverer,
            &unused_resolver(),
            &fetcher,
            "https://atom.example.com",
            &SubscribeOptions {
                dry_run: true,
                ..SubscribeOptions::default()
            },
        )
        .unwrap();

        assert!(matches!(outcome, SubscribeOutcome::DryRun { .. }));
        assert_eq!(test_utils::row_count(&conn, "feeds"), 0);
        assert_eq!(test_utils::row_count(&conn, "folders"), 0);
    }

    /// Answer every resolution with the fixture channel.
    fn fixture_channel(_page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
        CHANNEL_ID.parse()
    }

    /// URLs requested through `fetcher`, in order.
    fn fetched_urls<R>(fetcher: &MockFetcher<R>) -> Vec<String>
    where
        R: Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync,
    {
        fetcher.calls().into_iter().map(|call| call.url).collect()
    }

    /// Call [`subscribe_url`] with `YouTube` input, checking that it never
    /// goes through autodiscovery.
    fn subscribe_youtube<R: ChannelResolver, F: FeedFetcher>(
        conn: &mut Connection,
        resolver: &R,
        fetcher: &F,
        input: &str,
        title: Option<&str>,
        folder_id: Option<FolderId>,
        dry_run: bool,
    ) -> Result<SubscribeOutcome, MetroError> {
        let discoverer = MockDiscoverer::new(direct_feed);
        let outcome = subscribe_url(
            conn,
            &discoverer,
            resolver,
            fetcher,
            input,
            &SubscribeOptions {
                title,
                folder_id,
                dry_run,
            },
        );
        assert_eq!(discoverer.calls(), Vec::<String>::new(), "{input}");
        outcome
    }

    /// Check that no feed, entry or folder (not even the default one) exists.
    fn assert_nothing_written(conn: &Connection) {
        for table in ["feeds", "entries", "folders"] {
            assert_eq!(test_utils::row_count(conn, table), 0, "{table}");
        }
    }

    #[test]
    fn test_subscribe_url_channel_id_fetches_canonical_feed_once() {
        for input in [CHANNEL_ID, CHANNEL_PAGE] {
            let mut conn = test_utils::test_conn();
            let resolver = MockResolver::new(fixture_channel);
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

            let outcome =
                subscribe_youtube(&mut conn, &resolver, &fetcher, input, None, None, false)
                    .unwrap();

            let SubscribeOutcome::Subscribed {
                id,
                feed,
                new_entries,
            } = outcome
            else {
                panic!("expected Subscribed, got {outcome:?}");
            };
            assert_eq!(feed.title, "Metro Fixture Channel");
            assert_eq!(new_entries, 1);
            assert_eq!(
                stored_feed(&conn, id),
                (
                    CHANNEL_FEED.to_string(),
                    "youtube".to_string(),
                    CHANNEL_PAGE.to_string()
                )
            );
            assert_eq!(resolver.calls(), Vec::<String>::new(), "{input}");
            assert_eq!(fetched_urls(&fetcher), [CHANNEL_FEED], "{input}");
        }
    }

    #[test]
    fn test_subscribe_url_channel_name_is_resolved_once() {
        for (input, page) in [
            ("@metrofixture", "/@metrofixture"),
            (
                "https://www.youtube.com/@metrofixture/videos",
                "/@metrofixture",
            ),
            ("https://www.youtube.com/c/metrofixture", "/c/metrofixture"),
            (
                "https://www.youtube.com/metrofixture/videos",
                "/metrofixture",
            ),
            (
                "https://www.youtube.com/user/metrofixture",
                "/user/metrofixture",
            ),
        ] {
            let mut conn = test_utils::test_conn();
            let resolver = MockResolver::new(fixture_channel);
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

            let outcome =
                subscribe_youtube(&mut conn, &resolver, &fetcher, input, None, None, false)
                    .unwrap();

            let SubscribeOutcome::Subscribed { id, feed, .. } = outcome else {
                panic!("expected Subscribed, got {outcome:?}");
            };
            assert_eq!(feed.title, "Metro Fixture Channel");
            let (url, kind, _) = stored_feed(&conn, id);
            assert_eq!((url.as_str(), kind.as_str()), (CHANNEL_FEED, "youtube"));
            assert_eq!(resolver.calls(), [page]);
            assert_eq!(fetched_urls(&fetcher), [CHANNEL_FEED], "{input}");
        }
    }

    /// A known id needs no request to be recognized as a duplicate; a name
    /// needs its channel page.
    #[test]
    fn test_subscribe_url_subscribed_channel_is_duplicate() {
        let mut canonical = test_utils::test_conn();
        let canonical_id = feeds::add_feed(&mut canonical, CHANNEL_FEED, None, None)
            .unwrap()
            .id;
        let mut legacy = test_utils::test_conn();
        let legacy_id = test_utils::insert_legacy_channel_feed(&mut legacy);

        for (conn, id) in [(&mut canonical, canonical_id), (&mut legacy, legacy_id)] {
            for (input, pages) in [
                (CHANNEL_ID, vec![]),
                (CHANNEL_PAGE, vec![]),
                ("@metrofixture", vec!["/@metrofixture"]),
                (
                    "https://www.youtube.com/user/metrofixture",
                    vec!["/user/metrofixture"],
                ),
            ] {
                let resolver = MockResolver::new(fixture_channel);
                let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

                let outcome =
                    subscribe_youtube(conn, &resolver, &fetcher, input, None, None, false).unwrap();

                assert_eq!(outcome, SubscribeOutcome::Duplicate { id }, "{input}");
                assert_eq!(resolver.calls(), pages, "{input}");
                assert_eq!(fetcher.calls(), [], "{input}");
            }
            assert_eq!(test_utils::row_count(conn, "feeds"), 1);
        }
    }

    #[test]
    fn test_subscribe_url_unsupported_youtube_page_is_usage_error() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(fixture_channel);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for input in [
            "https://www.youtube.com/watch?v=mfVideo0001",
            "https://youtu.be/mfVideo0001",
            SHORT_URL,
            "https://www.youtube.com/playlist?list=PLfixture01",
        ] {
            let error = subscribe_youtube(&mut conn, &resolver, &fetcher, input, None, None, false)
                .unwrap_err();

            assert!(matches!(error, MetroError::Usage(_)), "{input}: {error:?}");
            assert_eq!(error.exit_code(), 2);
            assert!(error.to_string().contains("@handle"), "{input}: {error}");
        }

        assert_eq!(resolver.calls(), Vec::<String>::new());
        assert_eq!(fetcher.calls(), []);
        assert_nothing_written(&conn);
    }

    /// Input that is clearly a channel but malformed is not handed to
    /// autodiscovery.
    #[test]
    fn test_subscribe_url_malformed_channel_input_is_usage_error() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(fixture_channel);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for input in ["", "@", "UCtooShort", "https://www.youtube.com/channel/"] {
            let error = subscribe_youtube(&mut conn, &resolver, &fetcher, input, None, None, false)
                .unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{input}: {error:?}");
        }

        assert_eq!(resolver.calls(), Vec::<String>::new());
        assert_eq!(fetcher.calls(), []);
        assert_nothing_written(&conn);
    }

    /// The check made without a database refuses what `subscribe_url` refuses,
    /// with the same message, and accepts every supported kind of input.
    #[test]
    fn test_validate_subscribe_input_agrees_with_subscribe_url() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(fixture_channel);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for (input, title) in [
            ("", None),
            ("@", None),
            ("UCtooShort", None),
            ("not a url", None),
            ("ftp://example.com/feed", None),
            (SHORT_URL, None),
            (ATOM_URL, Some(" ")),
            (CHANNEL_ID, Some(" ")),
            ("@name", Some(" ")),
        ] {
            let refused =
                subscribe_youtube(&mut conn, &resolver, &fetcher, input, title, None, false)
                    .unwrap_err();
            let error = validate_subscribe_input(input, title).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{input}: {error:?}");
            assert_eq!(error.to_string(), refused.to_string(), "{input}");
        }

        for input in [
            ATOM_URL,
            USERNAME_FEED,
            CHANNEL_ID,
            CHANNEL_FEED,
            "@name",
            "https://www.youtube.com/c/Name",
        ] {
            validate_subscribe_input(input, None).unwrap();
            validate_subscribe_input(input, Some("Title")).unwrap();
        }
    }

    #[test]
    fn test_subscribe_url_resolution_errors_are_returned_unchanged() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));
        let missing = MockResolver::new(|_| Err(MetroError::NotFound("no channel".to_string())));
        let offline = MockResolver::new(|_| Err(MetroError::Network("timed out".to_string())));

        let error = subscribe_youtube(&mut conn, &missing, &fetcher, "@gone", None, None, false)
            .unwrap_err();
        assert!(matches!(error, MetroError::NotFound(message) if message == "no channel"));
        let error = subscribe_youtube(&mut conn, &offline, &fetcher, "@gone", None, None, false)
            .unwrap_err();
        assert!(matches!(error, MetroError::Network(message) if message == "timed out"));

        assert_eq!(missing.calls(), ["/@gone"]);
        assert_eq!(offline.calls(), ["/@gone"]);
        assert_eq!(fetcher.calls(), []);
        assert_nothing_written(&conn);
    }

    #[test]
    fn test_subscribe_url_fetch_failure_after_resolution_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(fixture_channel);
        let fetcher = MockFetcher::new(|_, _, _| Err(MetroError::Network("refused".to_string())));

        let error = subscribe_youtube(
            &mut conn,
            &resolver,
            &fetcher,
            "@metrofixture",
            None,
            None,
            false,
        )
        .unwrap_err();

        assert!(matches!(error, MetroError::Network(message) if message == "refused"));
        assert_eq!(resolver.calls(), ["/@metrofixture"]);
        assert_eq!(fetched_urls(&fetcher), [CHANNEL_FEED]);
        assert_nothing_written(&conn);
    }

    /// Whatever the form of the input, a bad folder or title costs no
    /// request.
    #[test]
    fn test_subscribe_url_validates_folder_and_title_before_resolution() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(fixture_channel);
        let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

        for input in [
            CHANNEL_ID,
            "@metrofixture",
            "https://www.youtube.com/c/metrofixture",
        ] {
            let folder = subscribe_youtube(
                &mut conn,
                &resolver,
                &fetcher,
                input,
                None,
                Some(FolderId::new(999)),
                false,
            );
            assert!(matches!(folder, Err(MetroError::NotFound(_))), "{input}");
            let blank = subscribe_youtube(
                &mut conn,
                &resolver,
                &fetcher,
                input,
                Some("  "),
                None,
                false,
            );
            assert!(matches!(blank, Err(MetroError::Usage(_))), "{input}");
        }

        assert_eq!(resolver.calls(), Vec::<String>::new());
        assert_eq!(fetcher.calls(), []);
        assert_nothing_written(&conn);
    }

    #[test]
    fn test_subscribe_url_youtube_dry_run_writes_nothing() {
        for (input, pages) in [
            (CHANNEL_ID, vec![]),
            ("@metrofixture", vec!["/@metrofixture"]),
        ] {
            let mut conn = test_utils::test_conn();
            let resolver = MockResolver::new(fixture_channel);
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

            let outcome =
                subscribe_youtube(&mut conn, &resolver, &fetcher, input, None, None, true).unwrap();

            let SubscribeOutcome::DryRun { feed } = outcome else {
                panic!("expected DryRun, got {outcome:?}");
            };
            assert_eq!(feed.url, CHANNEL_FEED);
            assert_eq!(feed.title, "Metro Fixture Channel");
            assert_eq!(feed.kind, FeedKind::Youtube);
            assert_eq!(resolver.calls(), pages, "{input}");
            assert_eq!(fetched_urls(&fetcher), [CHANNEL_FEED], "{input}");
            assert_nothing_written(&conn);
        }
    }

    #[test]
    fn test_subscribe_url_youtube_uses_explicit_title_and_folder() {
        for input in [CHANNEL_ID, "@metrofixture"] {
            let mut conn = test_utils::test_conn();
            let folder = folders::create_folder(&mut conn, "Videos", FolderKind::Feeds).unwrap();
            let fetcher = MockFetcher::new(|_, _, _| Ok(channel_result(None)));

            let outcome = subscribe_youtube(
                &mut conn,
                &MockResolver::new(fixture_channel),
                &fetcher,
                input,
                Some(" Mine "),
                Some(folder),
                false,
            )
            .unwrap();

            let SubscribeOutcome::Subscribed { id, .. } = outcome else {
                panic!("expected Subscribed, got {outcome:?}");
            };
            let info = feeds::get_feed_info(&conn, id).unwrap();
            assert_eq!(info.title, "Mine", "{input}");
            assert_eq!(info.folder_name, "Videos", "{input}");
        }
    }
}
