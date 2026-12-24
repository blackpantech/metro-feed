//! End-to-end tests of moving to Metro: import a subscription list, refresh
//! it, export it again.
//!
//! The unit tests cover each step and its edge cases. These tests check that
//! the steps work together, on lists as long as real ones: [`LIST_LEN`]
//! channels in a `NewPipe` export and as many in a Google Takeout one.
//!
//! # What is exercised
//!
//! Only the **public** `metro-core` API is used, in the order a frontend calls
//! it ([`interchange::detect_format`], [`interchange::parse_import`],
//! [`interchange::import_feeds`]), on a real on-disk database opened with
//! [`db::open_migrated`].
//!
//! The network is replaced by [`ChannelServer`], a [`FeedFetcher`] that records
//! the requests. It answers with `test-fixtures/youtube/videos.xml`, parsed by
//! the production parser, so the feeds have the shape of the real ones: plain
//! Atom, which must be stored as `youtube`. HTTP itself is covered by
//! `refresh_integration.rs`.
//!
//! # Generated data
//!
//! - The lists are generated ([`newpipe_file`], [`takeout_file`]) rather than
//!   committed. Channel ids and names are synthetic. Some names need escaping
//!   in JSON, CSV or XML ([`channel`]).
//! - The videos of the fixture have fixed dates, and entries older than 30 days
//!   are never stored. [`channel_document`] makes them a few days old, so that
//!   the tests do not start failing as time passes. It also gives each channel
//!   its own video ids.
//! - Every channel declares another title than the one in the list
//!   ([`declared_title`]), which shows which of the two was stored.
//!
//! # Feature gate
//!
//! The temp-database and fixture helpers live behind the `test-utils` feature,
//! so this target declares `required-features = ["test-utils"]` in
//! `crates/metro-core/Cargo.toml`.
//!
//! ```sh
//! cargo test -p metro-core --features test-utils --test import_integration
//! ```
//!
//! # Duration
//!
//! Each import prints how long it took (visible with `-- --nocapture`). There
//! is no limit to compare it with: the time of a real import depends on the
//! servers, and the product spec sets no budget for it.

use std::{
    collections::{HashMap, HashSet},
    fs, mem,
    ops::Range,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use csv::Writer;
use jiff::Timestamp;
use metro_core::{
    MetroError, db,
    feed_sync::{self, FeedFetcher, FeedOutcome, RefreshOptions, RefreshReport, RefreshTarget},
    http::client::{FetchResult, FetchStatus},
    interchange::{self, AddedFeed, ExportSummary, ImportFormat, ImportOptions, ImportReport},
    models::{Entry, Feed, FeedId, FeedKind, FolderId, FolderKind},
    parse,
    store::{
        entries::{self, EntryFilter, EntryLimit, ReadFilter},
        feeds,
        folders::{self, DEFAULT_FOLDER_NAME},
    },
    test_utils,
    youtube::{self, ChannelId},
};
use rusqlite::Connection;
use serde_json::Value;

/// Number of channels in each generated list.
const LIST_LEN: usize = 200;

/// Prefix of the video ids of a channel, for each video of the fixture. The
/// channel's number completes them to the 11 characters of a real id.
const VIDEO_PREFIXES: [(&str, &str); 3] = [
    ("mfShort0001", "mfS"),
    ("mfVideo0001", "mfA"),
    ("mfVideo0002", "mfB"),
];

/// Prefix of the id of the video added by [`ChannelServer::publish_video`].
const NEW_VIDEO_PREFIX: &str = "mfN";

/// The dates of the fixture, and the age in hours each one is replaced with.
/// As in the fixture, videos are updated after they are published.
const FIXTURE_DATES: [(&str, i64); 6] = [
    ("2026-12-23T18:00:30+00:00", 30),
    ("2026-12-23T18:11:16+00:00", 29),
    ("2026-12-22T17:00:20+00:00", 54),
    ("2026-12-23T02:40:05+00:00", 44),
    ("2026-12-20T21:00:32+00:00", 101),
    ("2026-12-21T08:12:44+00:00", 90),
];

/// A feed that is not a `YouTube` channel, answered with the RSS fixture.
const BLOG_URL: &str = "https://rss.example.com/feed.xml";

// ---------------------------------------------------------------------------
// Channels and subscription lists
// ---------------------------------------------------------------------------

/// A channel of a generated list.
struct Channel {
    id: ChannelId,
    /// Its name in the list.
    title: String,
}

impl Channel {
    /// The URL its feed must be stored and requested under.
    fn feed_url(&self) -> String {
        youtube::canonical_feed_url(&self.id)
    }

    /// The guids of its videos, for the given id prefixes.
    fn guids<'a>(&self, prefixes: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
        let number = channel_number(&self.id);
        prefixes
            .into_iter()
            .map(|prefix| format!("yt:video:{prefix}{number}"))
            .collect()
    }
}

/// Synthetic channel number `index`.
fn channel(index: usize) -> Channel {
    let title = match index % 4 {
        0 => format!("Fixture Channel {index}"),
        1 => format!("Trains, trams & \"more\" {index}"),
        2 => format!("Café réseau 🚇 {index}"),
        _ => format!("Q&A: feeds <3 terminals {index}"),
    };
    Channel {
        id: format!("UCmetroMigration{index:08}").parse().unwrap(),
        title,
    }
}

/// Synthetic channels numbered by `range`.
fn channels(range: Range<usize>) -> Vec<Channel> {
    range.map(channel).collect()
}

/// The 8 digits a synthetic channel id ends with.
fn channel_number(id: &ChannelId) -> &str {
    let id = id.as_str();
    &id[id.len() - 8..]
}

/// One subscription of a `NewPipe` export.
fn newpipe_entry(service_id: u32, url: &str, name: &str) -> Value {
    serde_json::json!({ "service_id": service_id, "url": url, "name": name })
}

/// The subscription a `NewPipe` export holds for `channel`.
fn newpipe_channel(channel: &Channel) -> Value {
    newpipe_entry(0, &youtube::channel_url(&channel.id), &channel.title)
}

/// A `NewPipe` export with the given subscriptions.
fn newpipe_file(subscriptions: &[Value]) -> Vec<u8> {
    let document = serde_json::json!({
        "app_version": "0.27.6",
        "app_version_int": 1003,
        "subscriptions": subscriptions,
    });
    serde_json::to_vec(&document).unwrap()
}

/// The cells a Takeout file holds for `channel`. Takeout writes `http` URLs.
fn takeout_channel(channel: &Channel) -> [String; 3] {
    [
        channel.id.to_string(),
        format!("http://www.youtube.com/channel/{}", channel.id),
        channel.title.clone(),
    ]
}

/// A Google Takeout `subscriptions.csv` with the given rows after the header.
fn takeout_file(rows: &[[String; 3]]) -> Vec<u8> {
    let mut writer = Writer::from_writer(Vec::new());
    writer
        .write_record(["Channel Id", "Channel Url", "Channel Title"])
        .unwrap();
    for row in rows {
        writer.write_record(row).unwrap();
    }
    writer.into_inner().unwrap()
}

/// A `NewPipe` export of `channels`.
fn newpipe_list(channels: &[Channel]) -> Vec<u8> {
    let subscriptions: Vec<Value> = channels.iter().map(newpipe_channel).collect();
    newpipe_file(&subscriptions)
}

/// A Google Takeout list of `channels`.
fn takeout_list(channels: &[Channel]) -> Vec<u8> {
    let rows: Vec<[String; 3]> = channels.iter().map(takeout_channel).collect();
    takeout_file(&rows)
}

// ---------------------------------------------------------------------------
// Mock server
// ---------------------------------------------------------------------------

/// Answers feed requests in place of the network, and records them.
///
/// It sends no validators, so every refresh downloads the same videos again
/// and has to recognize them.
struct ChannelServer {
    /// The channel feed fixture, as committed.
    template: String,
    /// "Now" for the dates of the videos. Fixed, so that a video keeps its
    /// date from one request to the next.
    now: i64,
    /// Feed URLs that cannot be reached.
    unreachable: HashSet<String>,
    /// Whether every channel has published one more video.
    has_new_video: AtomicBool,
    /// URLs requested since the last [`ChannelServer::take_requests`].
    requests: Mutex<Vec<String>>,
}

impl ChannelServer {
    /// A server that can reach every channel.
    fn new() -> Self {
        Self::with_unreachable(&[])
    }

    /// A server that can reach every channel except the given ones.
    fn with_unreachable(channels: &[&Channel]) -> Self {
        let template = test_utils::load_fixture("youtube/videos.xml").unwrap();
        Self {
            template: String::from_utf8(template).unwrap(),
            now: Timestamp::now().as_second(),
            unreachable: channels.iter().map(|channel| channel.feed_url()).collect(),
            has_new_video: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// Make every channel publish one more video.
    fn publish_video(&self) {
        self.has_new_video.store(true, Ordering::SeqCst);
    }

    /// The URLs requested since the last call, sorted.
    fn take_requests(&self) -> Vec<String> {
        let mut requests = mem::take(&mut *self.requests.lock().unwrap());
        requests.sort_unstable();
        requests
    }

    /// The body served at `url`.
    fn document(&self, url: &str) -> Vec<u8> {
        if url == BLOG_URL {
            return test_utils::load_fixture("rss2.xml").unwrap();
        }
        let id = youtube::channel_id_from_feed_url(url)
            .unwrap_or_else(|| panic!("unexpected request to {url}"));
        let has_new_video = self.has_new_video.load(Ordering::SeqCst);
        channel_document(&self.template, &id, self.now, has_new_video).into_bytes()
    }
}

impl FeedFetcher for ChannelServer {
    fn fetch(
        &self,
        url: &str,
        _etag: Option<&str>,
        _last_modified: Option<&str>,
    ) -> Result<FetchResult, MetroError> {
        self.requests.lock().unwrap().push(url.to_owned());
        if self.unreachable.contains(url) {
            return Err(MetroError::Network(format!(
                "failed to fetch {url}: server returned HTTP 404"
            )));
        }
        let (feed, entries) = parse::parse_feed(&self.document(url), Some(url))?;
        Ok(FetchResult {
            status: FetchStatus::Modified,
            feed: Some(feed),
            entries,
            etag: None,
            last_modified: None,
        })
    }
}

/// The title a channel gives itself in its feed.
fn declared_title(id: &ChannelId) -> String {
    format!("Declared title {}", channel_number(id))
}

/// Turn the channel feed fixture into the feed of channel `id`, with videos a
/// few days older than `now`. With `has_new_video`, it starts with one more
/// video.
fn channel_document(template: &str, id: &ChannelId, now: i64, has_new_video: bool) -> String {
    let number = channel_number(id);
    // Some places of a real feed hold the id without its `UC` prefix.
    let bare_id = id.as_str().trim_start_matches("UC");

    let mut document = replace(template, "metroFixtureChannel001", bare_id);
    document = replace(&document, "Metro Fixture Channel", &declared_title(id));
    for (date, age_hours) in FIXTURE_DATES {
        let recent = Timestamp::from_second(now - age_hours * 3600).unwrap();
        document = replace(&document, date, &recent.to_string());
    }

    if has_new_video {
        let start = document.find("<entry>").unwrap();
        let end = document.find("</entry>").unwrap() + "</entry>".len();
        let (fixture_id, _) = VIDEO_PREFIXES[0];
        let video = replace(
            &document[start..end],
            fixture_id,
            &format!("{NEW_VIDEO_PREFIX}{number}"),
        );
        document.insert_str(start, &video);
    }
    for (fixture_id, prefix) in VIDEO_PREFIXES {
        document = replace(&document, fixture_id, &format!("{prefix}{number}"));
    }
    document
}

/// Replace every occurrence of a text the fixture must hold. Should the fixture
/// change, this fails here rather than leaving, say, an old date in place.
fn replace(document: &str, from: &str, to: &str) -> String {
    assert!(document.contains(from), "the fixture has no {from:?}");
    document.replace(from, to)
}

// ---------------------------------------------------------------------------
// Test harness
// ---------------------------------------------------------------------------

/// Deletes a temp database and its WAL sidecar files on drop.
struct TempDb(PathBuf);

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut file = self.0.as_os_str().to_owned();
            file.push(suffix);
            let _ = fs::remove_file(file);
        }
    }
}

/// What a user sees of a subscription, and expects to find again after moving.
#[derive(Debug, PartialEq, Eq)]
struct Subscription {
    url: String,
    title: String,
    kind: FeedKind,
    folder: String,
}

/// An empty, migrated temp database.
///
/// Field order matters: the connection is dropped before the database files
/// are removed (required on Windows).
struct Library {
    conn: Connection,
    _db: TempDb,
}

impl Library {
    fn new() -> Self {
        let path = test_utils::temp_db_path();
        let conn = db::open_migrated(&path).unwrap();
        Self {
            conn,
            _db: TempDb(path),
        }
    }

    /// Import a file as `metro import <file>` does, and print how long it took.
    fn import(
        &mut self,
        server: &ChannelServer,
        file: &[u8],
        folder_override: Option<&str>,
    ) -> ImportReport {
        let options = ImportOptions {
            folder_override,
            ..ImportOptions::default()
        };

        let started = Instant::now();
        let format = interchange::detect_format(file).unwrap();
        let parsed = interchange::parse_import(file, format).unwrap();
        let report =
            interchange::import_feeds(&mut self.conn, server, parsed, &options, None).unwrap();
        println!(
            "{format:?} import: {} added, {} skipped, {} failed in {:?}",
            report.added.len(),
            report.skipped.len(),
            report.failed.len(),
            started.elapsed()
        );
        report
    }

    /// Refresh every feed with the default options.
    fn refresh(&mut self, server: &ChannelServer) -> RefreshReport {
        feed_sync::refresh_feeds(
            &mut self.conn,
            server,
            RefreshTarget::All,
            &RefreshOptions::default(),
        )
        .unwrap()
    }

    /// Export the subscriptions as OPML.
    fn export(&mut self) -> (ExportSummary, Vec<u8>) {
        let mut document = Vec::new();
        let summary = interchange::export_feeds_opml(&mut self.conn, &mut document).unwrap();
        (summary, document)
    }

    /// Every feed, with all its entries.
    fn feeds(&self) -> Vec<(Feed, Vec<Entry>)> {
        feeds::list_feeds(&self.conn, None)
            .unwrap()
            .into_iter()
            .map(|feed| {
                let entries = self.entries(feed.id());
                (feed, entries)
            })
            .collect()
    }

    /// Every entry of a feed.
    fn entries(&self, feed_id: FeedId) -> Vec<Entry> {
        let filter = EntryFilter {
            read: ReadFilter::Any,
            limit: EntryLimit::Unlimited,
        };
        entries::list_feed_entries(&self.conn, feed_id, &filter).unwrap()
    }

    /// Every subscription, sorted by URL.
    fn subscriptions(&self) -> Vec<Subscription> {
        let folders: HashMap<FolderId, String> =
            folders::list_folders(&self.conn, FolderKind::Feeds)
                .unwrap()
                .into_iter()
                .map(|folder| (folder.id(), folder.name().to_owned()))
                .collect();
        let mut subscriptions: Vec<Subscription> = feeds::list_feeds(&self.conn, None)
            .unwrap()
            .into_iter()
            .map(|feed| Subscription {
                url: feed.url().to_owned(),
                title: feed.title().to_owned(),
                kind: feed.kind(),
                folder: folders[&feed.folder_id()].clone(),
            })
            .collect();
        subscriptions.sort_unstable_by(|a, b| a.url.cmp(&b.url));
        subscriptions
    }
}

/// The subscriptions expected for `channels` in `folder`, sorted by URL.
fn expected_subscriptions<'a>(
    channels: impl IntoIterator<Item = &'a Channel>,
    folder: &str,
) -> Vec<Subscription> {
    let mut subscriptions: Vec<Subscription> = channels
        .into_iter()
        .map(|channel| Subscription {
            url: channel.feed_url(),
            title: channel.title.clone(),
            kind: FeedKind::Youtube,
            folder: folder.to_owned(),
        })
        .collect();
    subscriptions.sort_unstable_by(|a, b| a.url.cmp(&b.url));
    subscriptions
}

/// The subscriptions an import reports as added, sorted by URL.
fn reported_subscriptions(added: Vec<AddedFeed>) -> Vec<Subscription> {
    let mut subscriptions: Vec<Subscription> = added
        .into_iter()
        .map(|feed| Subscription {
            url: feed.url,
            title: feed.title,
            kind: feed.kind,
            folder: feed.folder,
        })
        .collect();
    subscriptions.sort_unstable_by(|a, b| a.url.cmp(&b.url));
    subscriptions
}

/// The feed URLs of `channels`, sorted: the requests expected when each one is
/// fetched exactly once.
fn feed_urls(channels: &[Channel]) -> Vec<String> {
    let mut urls: Vec<String> = channels.iter().map(Channel::feed_url).collect();
    urls.sort_unstable();
    urls
}

/// The guids of `entries`, checking that there is no duplicate among them, by
/// guid or by URL.
fn distinct_guids(entries: &[Entry]) -> HashSet<String> {
    let guids: HashSet<String> = entries
        .iter()
        .map(|entry| entry.guid().to_owned())
        .collect();
    let urls: HashSet<&str> = entries.iter().map(Entry::url).collect();
    assert_eq!(guids.len(), entries.len(), "duplicate guid in {entries:?}");
    assert_eq!(urls.len(), entries.len(), "duplicate URL in {entries:?}");
    guids
}

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

/// Import a list of `channels` into an empty database, then import it again.
fn assert_list_migrates(file: &[u8], channels: &[Channel]) {
    let server = ChannelServer::new();
    let mut library = Library::new();

    let report = library.import(&server, file, None);

    assert!(report.exit_status().is_ok(), "failed: {:?}", report.failed);
    assert_eq!(report.added.len(), channels.len());
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    assert_eq!(report.new_entries(), channels.len() * VIDEO_PREFIXES.len());
    assert_eq!(server.take_requests(), feed_urls(channels));

    let expected = expected_subscriptions(channels, DEFAULT_FOLDER_NAME);
    assert_eq!(reported_subscriptions(report.added), expected);
    assert_eq!(library.subscriptions(), expected);
    let imported = library.feeds();
    let by_url: HashMap<&str, &(Feed, Vec<Entry>)> = imported
        .iter()
        .map(|stored| (stored.0.url(), stored))
        .collect();
    for channel in channels {
        let (feed, entries) = by_url[channel.feed_url().as_str()];
        assert!(feed.last_fetch().is_some(), "{} not fetched", feed.url());
        assert_eq!(feed.site_url(), youtube::channel_url(&channel.id));
        assert_eq!(
            distinct_guids(entries),
            channel.guids(VIDEO_PREFIXES.map(|(_, prefix)| prefix))
        );
    }

    let report = library.import(&server, file, None);

    assert!(report.exit_status().is_ok(), "failed: {:?}", report.failed);
    assert!(report.added.is_empty(), "added: {:?}", report.added);
    assert_eq!(report.skipped.len(), channels.len());
    assert_eq!(server.take_requests(), Vec::<String>::new());
    assert_eq!(library.feeds(), imported);
}

/// A failure an import must report: its location, its URL, and a part of its
/// reason.
///
/// The URL is the one written in the file when the parser rejects the item,
/// and the canonical feed URL when the fetch of the feed fails: the parsers
/// replace the channel page URL of the file with it. Only the first case has a
/// location.
type ExpectedFailure<'a> = (Option<&'a str>, &'a str, &'a str);

/// Import a file holding `reachable` channels, one of them twice, among items
/// that fail.
fn assert_mixed_file_imports_the_rest(
    file: &[u8],
    server: &ChannelServer,
    reachable: &[&Channel],
    failures: &[ExpectedFailure<'_>],
) {
    let mut library = Library::new();

    let report = library.import(server, file, None);

    assert_eq!(report.added.len(), reachable.len());
    assert_eq!(report.skipped.len(), 1, "skipped: {:?}", report.skipped);
    assert_eq!(report.failed.len(), failures.len(), "{:?}", report.failed);
    for (failure, (location, url, reason)) in report.failed.iter().zip(failures) {
        assert_eq!(failure.location.as_deref(), *location, "{failure:?}");
        assert_eq!(failure.url.as_deref(), Some(*url), "{failure:?}");
        assert!(failure.reason.contains(reason), "{failure:?}");
    }

    let error = report.exit_status().unwrap_err();
    assert_eq!(error.exit_code(), 5, "{error}");

    // Nothing is stored for the items that failed.
    let expected = expected_subscriptions(reachable.iter().copied(), DEFAULT_FOLDER_NAME);
    assert_eq!(reported_subscriptions(report.added), expected);
    assert_eq!(library.subscriptions(), expected);
    for (feed, entries) in library.feeds() {
        assert_eq!(entries.len(), VIDEO_PREFIXES.len(), "{}", feed.url());
    }
}

/// Check that a refresh fetched `count` feeds, and found `new_entries` new
/// entries in each.
fn assert_all_updated(report: &RefreshReport, count: usize, new_entries: usize) {
    assert_eq!(report.results.len(), count);
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    for result in &report.results {
        assert!(
            matches!(result.outcome, FeedOutcome::Updated { new_entries: found } if found == new_entries),
            "feed {} had outcome {:?}",
            result.feed_id,
            result.outcome
        );
    }
    assert_eq!(report.pruned, 0);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn newpipe_list_migrates_in_one_import() {
    let channels = channels(0..LIST_LEN);
    let file = newpipe_list(&channels);
    assert_eq!(
        interchange::detect_format(&file).unwrap(),
        ImportFormat::NewPipe
    );

    assert_list_migrates(&file, &channels);
}

#[test]
fn takeout_list_migrates_in_one_import() {
    let channels = channels(0..LIST_LEN);
    let file = takeout_list(&channels);
    assert_eq!(
        interchange::detect_format(&file).unwrap(),
        ImportFormat::Takeout
    );

    assert_list_migrates(&file, &channels);
}

#[test]
fn newpipe_file_with_failures_imports_the_rest() {
    let channels = channels(0..6);
    let [a, b, dead, c, gone, d] = channels.as_slice() else {
        unreachable!("6 channels were asked for");
    };
    let file = newpipe_file(&[
        newpipe_channel(a),
        newpipe_entry(1, "https://sounds.example.com/artist", "Other service"),
        newpipe_channel(b),
        newpipe_channel(dead),
        newpipe_entry(0, "https://www.youtube.com/@metrofixture", "Handle"),
        newpipe_channel(c),
        newpipe_channel(a),
        newpipe_entry(0, "https://www.youtube.com/channel/UCtooShort", "Broken id"),
        newpipe_channel(gone),
        newpipe_channel(d),
    ]);

    assert_mixed_file_imports_the_rest(
        &file,
        &ChannelServer::with_unreachable(&[dead, gone]),
        &[a, b, c, d],
        &[
            (
                Some("subscription 2"),
                "https://sounds.example.com/artist",
                "unsupported service",
            ),
            (
                Some("subscription 5"),
                "https://www.youtube.com/@metrofixture",
                "metro feeds add",
            ),
            (
                Some("subscription 8"),
                "https://www.youtube.com/channel/UCtooShort",
                "metro feeds add",
            ),
            (None, &dead.feed_url(), "Network error"),
            (None, &gone.feed_url(), "Network error"),
        ],
    );
}

#[test]
fn takeout_file_with_failures_imports_the_rest() {
    let channels = channels(0..6);
    let [a, b, dead, c, gone, d] = channels.as_slice() else {
        unreachable!("6 channels were asked for");
    };
    let invalid_row = |url: &str| ["UCtooShort", url, "Broken"].map(str::to_owned);
    let file = takeout_file(&[
        takeout_channel(a),
        takeout_channel(dead),
        invalid_row("http://www.youtube.com/channel/UCtooShort"),
        takeout_channel(b),
        takeout_channel(a),
        takeout_channel(c),
        invalid_row("http://www.youtube.com/@metrofixture"),
        takeout_channel(gone),
        takeout_channel(d),
    ]);

    // The header is row 1.
    assert_mixed_file_imports_the_rest(
        &file,
        &ChannelServer::with_unreachable(&[dead, gone]),
        &[a, b, c, d],
        &[
            (
                Some("row 4"),
                "http://www.youtube.com/channel/UCtooShort",
                "invalid channel id",
            ),
            (
                Some("row 8"),
                "http://www.youtube.com/@metrofixture",
                "metro feeds add",
            ),
            (None, &dead.feed_url(), "Network error"),
            (None, &gone.feed_url(), "Network error"),
        ],
    );
}

/// Nothing holds back a refresh that follows an import: only a failure delays
/// the next fetch of a feed, and there is no minimum time between two fetches.
/// The refreshes here therefore download every feed again.
#[test]
fn refresh_after_import_keeps_kinds_and_adds_no_duplicate() {
    let channels = channels(0..LIST_LEN);
    let server = ChannelServer::new();
    let mut library = Library::new();
    library.import(&server, &newpipe_list(&channels), None);
    server.take_requests();
    let imported = library.feeds();
    // Built from the list rather than read after the import, so that a kind
    // that is wrong from the start is noticed too.
    let subscriptions = expected_subscriptions(&channels, DEFAULT_FOLDER_NAME);

    // The channels still have the same videos.
    let report = library.refresh(&server);

    assert_all_updated(&report, LIST_LEN, 0);
    assert_eq!(server.take_requests(), feed_urls(&channels));
    assert_eq!(library.subscriptions(), subscriptions);
    for ((feed, entries), (_, before)) in library.feeds().iter().zip(&imported) {
        assert_eq!(entries, before, "entries of {} changed", feed.url());
    }

    // Each channel has one more video, which is the only one added.
    server.publish_video();
    let report = library.refresh(&server);

    assert_all_updated(&report, LIST_LEN, 1);
    assert_eq!(library.subscriptions(), subscriptions);
    let by_url: HashMap<String, &Channel> = channels
        .iter()
        .map(|channel| (channel.feed_url(), channel))
        .collect();
    for (feed, entries) in library.feeds() {
        let prefixes = VIDEO_PREFIXES.map(|(_, prefix)| prefix);
        assert_eq!(
            distinct_guids(&entries),
            by_url[feed.url()].guids(prefixes.into_iter().chain([NEW_VIDEO_PREFIX]))
        );
    }
}

/// Neither `NewPipe` nor Takeout files have folders, so the test sorts the
/// feeds into some: one list is imported into a folder, and a part of the other
/// one is moved to a second folder. A blog makes sure that not every feed has
/// the same kind.
#[test]
fn opml_round_trip_recreates_the_subscriptions() {
    const NEWPIPE_FOLDER: &str = "From my phone";
    const MOVED_FOLDER: &str = "Trains & trams";
    const MOVED: usize = 50;

    let phone = channels(0..LIST_LEN);
    let browser = channels(LIST_LEN..2 * LIST_LEN);
    let server = ChannelServer::new();
    let mut original = Library::new();
    original.import(&server, &newpipe_list(&phone), Some(NEWPIPE_FOLDER));
    let report = original.import(&server, &takeout_list(&browser), None);
    let folder =
        folders::create_folder(&mut original.conn, MOVED_FOLDER, FolderKind::Feeds).unwrap();
    let moved: Vec<FeedId> = report.added[..MOVED].iter().map(|feed| feed.id).collect();
    feeds::move_feeds(&mut original.conn, &moved, folder).unwrap();
    feed_sync::subscribe_feed(
        &mut original.conn,
        &server,
        BLOG_URL,
        None,
        Some(folder),
        false,
    )
    .unwrap();
    server.take_requests();

    let (summary, document) = original.export();

    let feed_count = 2 * LIST_LEN + 1;
    assert_eq!(
        summary,
        ExportSummary {
            feeds: feed_count,
            folders: 2,
        }
    );
    assert_eq!(
        interchange::detect_format(&document).unwrap(),
        ImportFormat::Opml
    );

    let mut copy = Library::new();
    let report = copy.import(&server, &document, None);

    assert!(report.exit_status().is_ok(), "failed: {:?}", report.failed);
    assert_eq!(report.added.len(), feed_count);
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    assert_eq!(server.take_requests().len(), feed_count);

    // First what the original holds, so that the comparison proves something.
    let mut expected = expected_subscriptions(&phone, NEWPIPE_FOLDER);
    expected.extend(expected_subscriptions(&browser[..MOVED], MOVED_FOLDER));
    expected.extend(expected_subscriptions(
        &browser[MOVED..],
        DEFAULT_FOLDER_NAME,
    ));
    expected.push(Subscription {
        url: BLOG_URL.to_owned(),
        title: "Metro Fixture RSS".to_owned(),
        kind: FeedKind::Rss,
        folder: MOVED_FOLDER.to_owned(),
    });
    expected.sort_unstable_by(|a, b| a.url.cmp(&b.url));
    assert_eq!(original.subscriptions(), expected);
    assert_eq!(copy.subscriptions(), expected);
}
