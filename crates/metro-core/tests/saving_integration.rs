//! End-to-end test of the reading queue: save the link of an entry with a copy
//! of its article, read it offline, archive it, and read it again a year later,
//! long after its entry was pruned.
//!
//! The unit tests cover each step and its edge cases. This test checks that the
//! steps work together on the database of a user who upgrades: the file is
//! created at version 1 of the schema, the one of Metro 0.2.0, and holds a feed
//! and an entry before it is upgraded.
//!
//! # What is exercised
//!
//! Only the **public** `metro-core` API is used, in the order a frontend calls
//! it, on a database file opened with [`db::open_migrated`]. Feeds and pages go
//! through the production HTTP clients. Two local servers answer them:
//!
//! - the **blog** serves the article once, then stops. Everything after the
//!   saving is therefore offline as far as the article is concerned;
//! - the **feed** server answers until the end, so that the refresh succeeds.
//!   Its feed never changes.
//!
//! # Whose copy is read
//!
//! An entry can have a copy of its own, which goes with it. The entry is never
//! read here, so the only copy is that of the saved item.
//!
//! # A year later
//!
//! The clock cannot be moved, so [`move_dates_back`] makes everything a year
//! older instead, with direct SQL. This is more than the 30 days of an entry and
//! the 90 days of the copy of an item that was read: the copy is only still
//! there because the item is archived.
//!
//! # Feature gate
//!
//! The temp-database helpers and the local server live behind the `test-utils`
//! feature, so this target declares `required-features = ["test-utils"]` in
//! `crates/metro-core/Cargo.toml`.
//!
//! ```sh
//! cargo test -p metro-core --features test-utils --test saving_integration
//! ```
//!
//! # Size of a copy
//!
//! The size of the copy is printed next to that of the page (visible with
//! `-- --nocapture`). There is no limit to compare it with: it only depends on
//! the article.

use std::path::Path;

use jiff::Timestamp;
use metro_core::{
    MetroError,
    db::{self, migrations},
    feed_sync::{self, FeedOutcome, RefreshOptions, RefreshTarget},
    http::{
        client::{FetchConfig, Fetcher},
        page::{HttpPages, PageFetcher},
        video_title::HttpVideoTitles,
    },
    models::{EntryId, FeedId, SavedItemId},
    reading::{self, Article, Marking, ReadOptions, ReadOutcome, TextSource},
    saving::{self, CopyOutcome, Fetching, SaveOptions, SaveTarget},
    store::{entries, saved},
    test_server::{self, Reply},
    test_utils::{self, MockBrowser, TempPath},
};
use rusqlite::{Connection, params};

/// Seconds in one day.
const DAY: i64 = 86_400;

/// Seconds in one year.
const YEAR: i64 = 365 * DAY;

/// The feed and the entry of the version 1 database.
const FEED: FeedId = FeedId(1);
const ENTRY: EntryId = EntryId(1);

/// Title of the entry, which is not the one of its page.
const ENTRY_TITLE: &str = "Tomatoes on rails";

/// Validator of the feed, stored since its last refresh.
const FEED_ETAG: &str = "\"v1\"";

/// The path of the article on the blog.
const POST_PATH: &str = "/2026/tomatoes";

/// The first and the last words of the article.
const ARTICLE_PARTS: [&str; 2] = ["Last spring I put six tomato plants", "of iron and of sun"];

/// Every column that holds a date, by table.
const DATE_COLUMNS: [(&str, &[&str]); 5] = [
    ("feeds", &["last_fetch", "last_error_at", "next_retry"]),
    ("entries", &["published", "first_seen"]),
    ("saved_items", &["saved_at"]),
    ("saved_content", &["fetched_at", "expires_from"]),
    ("entry_content", &["fetched_at"]),
];

/// Create the database that Metro 0.2.0 leaves after a refresh: one feed, with
/// one unread entry published yesterday.
fn create_version_1(path: &Path, feed_url: &str, post_url: &str) {
    let conn = test_utils::open_version_1(path);
    assert_eq!(migrations::get_version(&conn).unwrap(), 1);
    let now = Timestamp::now().as_second();
    conn.execute(
        "INSERT INTO folders (id, name, kind) VALUES (1, 'Unsorted', 'feeds')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO feeds (id, url, title, site_url, kind, folder_id, etag, last_fetch) \
         VALUES (?1, ?2, 'The Rolling Garden', ?2, 'atom', 1, ?3, ?4)",
        params![FEED.inner(), feed_url, FEED_ETAG, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entries (id, feed_id, guid, url, title, published, first_seen) \
         VALUES (?1, ?2, 'post-1', ?3, ?4, ?5, ?6)",
        params![
            ENTRY.inner(),
            FEED.inner(),
            post_url,
            ENTRY_TITLE,
            now - DAY,
            now
        ],
    )
    .unwrap();
}

/// Make everything in the database a year older. A date that is not set stays
/// so.
fn move_dates_back(conn: &Connection) {
    for (table, columns) in DATE_COLUMNS {
        for column in columns {
            conn.execute(
                &format!("UPDATE {table} SET {column} = {column} - ?1"),
                [YEAR],
            )
            .unwrap();
        }
    }
}

/// Read a saved item as `metro read` does, and check that the whole article
/// comes from its copy. Returns the article and the date of the copy.
fn read_copy(conn: &mut Connection, id: SavedItemId) -> (Article, u64) {
    let browser = MockBrowser::new();
    let options = ReadOptions {
        raw: false,
        refresh: false,
        width: 80,
        marking: Marking::MarkRead,
    };

    let outcome =
        reading::read_saved_item(conn, &HttpPages::default(), &browser, id, options).unwrap();

    assert!(browser.urls().is_empty(), "opened {:?}", browser.urls());
    let ReadOutcome::Article(article) = outcome else {
        panic!("the item was not read as text: {outcome:?}");
    };
    let TextSource::Copy {
        fetched_at,
        reason: None,
    } = article.source
    else {
        panic!("the text is not that of the copy: {:?}", article.source);
    };
    for part in ARTICLE_PARTS {
        assert!(article.text.contains(part), "{part:?} is not in the text");
    }
    (article, fetched_at)
}

/// The number of bytes of the only copy of a saved item.
fn copy_size(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT LENGTH(CAST(html AS BLOB)) FROM saved_content",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn archived_copy_outlives_its_pruned_entry() {
    let page = test_utils::load_fixture("reading/blog-post.html").unwrap();
    let page = String::from_utf8(page).unwrap();
    let page_size = page.len();
    let (blog, blog_requests) = test_server::serve_times(1, move |_| {
        Reply::new("200 OK", page.as_str()).header("Content-Type", "text/html; charset=utf-8")
    });
    let (feed_server, feed_requests) =
        test_server::serve(|_| Reply::new("304 Not Modified", "").header("ETag", FEED_ETAG));
    let post_url = format!("{blog}{POST_PATH}");
    let file = TempPath::new();
    create_version_1(file.path(), &format!("{feed_server}/feed.xml"), &post_url);

    // Upgrade.
    let mut conn = db::open_migrated(file.path()).unwrap();
    assert_eq!(migrations::get_version(&conn).unwrap(), 2);

    // Save the entry with a copy, which requests the page once.
    let saved = saving::save(
        &mut conn,
        &HttpPages::default(),
        &HttpVideoTitles::default(),
        SaveTarget::Entry(ENTRY),
        SaveOptions {
            fetching: Fetching::Copy,
            ..SaveOptions::default()
        },
    )
    .unwrap();
    assert_eq!(saved.copy, CopyOutcome::Stored, "{:?}", saved.fetch_error);
    assert!(!saved.duplicate);
    assert_eq!(saved.item.item.title, ENTRY_TITLE);
    assert_eq!(saved.item.item.url, post_url);
    assert_eq!(saved.item.item.source_entry_id, Some(ENTRY));
    let id = saved.item.item.id;
    println!(
        "copy of the article: {} bytes, from a page of {page_size} bytes",
        copy_size(&conn)
    );

    // The blog stops after its only answer, which ends the list of requests.
    let requests: Vec<String> = blog_requests.iter().collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(test_server::request_path(&requests[0]), POST_PATH);
    let error = HttpPages::default().fetch(&post_url).unwrap_err();
    assert!(matches!(error, MetroError::Network(_)), "{error:?}");

    // Read offline, from the copy of the item: the entry has none.
    assert_eq!(test_utils::row_count(&conn, "entry_content"), 0);
    let (article, fetched_at) = read_copy(&mut conn, id);
    assert_eq!(article.title, ENTRY_TITLE);
    assert_eq!(article.author.as_deref(), Some("Odile Fixture"));
    assert!(saved::get_item(&conn, id).unwrap().item.is_read);
    assert!(!entries::get_entry(&conn, ENTRY).unwrap().is_read);

    // Archive, then let a year pass.
    let archived = saved::archive_items(&mut conn, &[id]).unwrap();
    assert!(archived[0].item.is_archived);
    move_dates_back(&conn);

    // Refresh, which prunes the entry.
    let report = feed_sync::refresh_feeds(
        &mut conn,
        &Fetcher::new(FetchConfig::default()),
        RefreshTarget::All,
        &RefreshOptions::default(),
    )
    .unwrap();
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].feed_id, FEED);
    assert!(
        matches!(report.results[0].outcome, FeedOutcome::NotModified),
        "{:?}",
        report.results[0].outcome
    );
    assert_eq!(feed_requests.try_iter().count(), 1);
    assert_eq!(report.pruned, 1);
    let error = entries::get_entry(&conn, ENTRY).unwrap_err();
    assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");

    // The item is still there, and reads as it did a year ago.
    let stored = saved::get_item(&conn, id).unwrap();
    assert!(stored.cached);
    assert!(stored.item.is_archived);
    assert_eq!(stored.item.source_entry_id, None);
    let (later, later_fetched_at) = read_copy(&mut conn, id);
    assert_eq!(later.text, article.text);
    assert_eq!(later.links, article.links);
    assert_eq!(later.title, article.title);
    assert_eq!(later.author, article.author);
    assert_eq!(
        later_fetched_at.checked_add_signed(YEAR),
        Some(fetched_at),
        "the copy is not the one of a year ago"
    );
}
