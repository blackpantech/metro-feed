//! Unit tests for the refresh worker pool and writer (mock fetcher, in-memory
//! database).

use std::{sync::mpsc, time::Duration};

use rusqlite::{Connection, params};

use super::*;
use crate::{
    MetroError,
    db::{self, clock},
    http::client::{FetchResult, FetchedDocument},
    models::{EntryId, FeedId, FeedKind, FolderKind, SavedItemId},
    parse::FetchedEntry,
    store::{
        content::{self, NewCopy},
        entries::{self, EntrySelection, ReadState},
        feeds, folders,
        prune::DEFAULT_WINDOW_DAYS,
        saved::{self, ItemSelection},
    },
    test_utils::{self, MockFetcher, TempPath},
};

/// Subscribe `count` feeds with provisional metadata; returns their IDs.
fn add_feeds(conn: &mut Connection, count: usize) -> Vec<FeedId> {
    (0..count)
        .map(|index| {
            feeds::add_feed(
                conn,
                &format!("https://feed{index}.example.com/rss"),
                None,
                None,
            )
            .unwrap()
            .id
        })
        .collect()
}

/// Run a refresh of every feed with default options.
fn refresh_all<F: FeedFetcher>(conn: &mut Connection, fetcher: &F) -> RefreshReport {
    refresh_feeds(
        conn,
        fetcher,
        RefreshTarget::All,
        &RefreshOptions::default(),
    )
    .unwrap()
}

/// Feed columns written by the refresh writer.
#[derive(Debug)]
struct FeedState {
    title: String,
    site_url: String,
    kind: String,
    etag: Option<String>,
    last_modified: Option<String>,
    last_fetch: Option<i64>,
    error_state: Option<String>,
    last_error_at: Option<i64>,
    consecutive_failures: Option<i64>,
    next_retry: Option<i64>,
}

fn feed_state(conn: &Connection, id: FeedId) -> FeedState {
    conn.query_row(
        "SELECT title, site_url, kind, etag, last_modified, last_fetch, error_state, \
                last_error_at, consecutive_failures, next_retry FROM feeds WHERE id = ?1",
        params![id.inner()],
        |row| {
            Ok(FeedState {
                title: row.get(0)?,
                site_url: row.get(1)?,
                kind: row.get(2)?,
                etag: row.get(3)?,
                last_modified: row.get(4)?,
                last_fetch: row.get(5)?,
                error_state: row.get(6)?,
                last_error_at: row.get(7)?,
                consecutive_failures: row.get(8)?,
                next_retry: row.get(9)?,
            })
        },
    )
    .unwrap()
}

fn set_column(conn: &Connection, id: FeedId, column: &str, value: Option<i64>) {
    conn.execute(
        &format!("UPDATE feeds SET {column} = ?1 WHERE id = ?2"),
        params![value, id.inner()],
    )
    .unwrap();
}

/// Shorthand for the closure type a [`MockFetcher`] wraps (keeps
/// `clippy::type_complexity` quiet on helper return types).
trait FetchFn: Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync {}

impl<T> FetchFn for T where
    T: Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync
{
}

/// A fetcher answering every feed with an RSS document containing one entry
/// whose guid is unique per feed URL.
fn per_feed_entry_fetcher() -> MockFetcher<impl FetchFn> {
    MockFetcher::new(|url, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            Some("Feed"),
            None,
            vec![test_utils::entry(
                &format!("{url}#1"),
                Some(&format!("{url}/1")),
            )],
        ))
    })
}

// ---------------------------------------------------------------------------
// Worker pool, parallelism, dedup, progress, last_fetch
// ---------------------------------------------------------------------------

#[test]
fn test_default_concurrency_is_eight() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 12);
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(DEFAULT_CONCURRENCY, 8);
    assert_eq!(report.workers, 8);
    assert_eq!(report.results.len(), 12);
}

#[test]
fn test_custom_concurrency_bounds_parallel_fetches() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 12);
    let fetcher = per_feed_entry_fetcher().with_delay(Duration::from_millis(40));

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: Some(4),
            progress: None,
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    assert_eq!(report.workers, 4);
    assert!(fetcher.max_in_flight() <= 4, "pool exceeded its size");
    assert!(fetcher.max_in_flight() > 1, "fetches did not overlap");
    assert_eq!(fetcher.calls().len(), 12);
}

#[test]
fn test_pool_is_capped_by_number_of_feeds() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 3);
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.workers, 3);
}

#[test]
fn test_zero_concurrency_is_usage_error() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let fetcher = per_feed_entry_fetcher();

    let error = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: Some(0),
            progress: None,
            ..RefreshOptions::default()
        },
    )
    .unwrap_err();

    assert!(matches!(error, MetroError::Usage(_)));
    assert_eq!(fetcher.calls(), []);
}

#[test]
fn test_no_feeds_is_a_successful_noop() {
    let mut conn = test_utils::test_conn();
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.workers, 0);
    assert!(report.results.is_empty());
    assert!(report.exit_status().is_ok());
}

#[test]
fn test_fifty_feeds_are_all_fetched_and_stored() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 50);
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.workers, 8);
    assert_eq!(fetcher.calls().len(), 50);
    assert_eq!(report.succeeded(), 50);
    assert_eq!(report.new_entries(), 50);
    assert_eq!(test_utils::row_count(&conn, "entries"), 50);
    // Results are sorted by feed ID.
    let result_ids: Vec<FeedId> = report.results.iter().map(|r| r.feed_id).collect();
    assert_eq!(result_ids, ids);
}

#[test]
fn test_cached_validators_are_sent() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    conn.execute(
        "UPDATE feeds SET etag = '\"v1\"', last_modified = 'Thu, 01 Jan 2026 00:00:00 GMT' \
         WHERE id = ?1",
        params![id.inner()],
    )
    .unwrap();
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    refresh_all(&mut conn, &fetcher);

    let calls = fetcher.calls();
    assert_eq!(calls[0].url, "https://feed0.example.com/rss");
    assert_eq!(calls[0].etag.as_deref(), Some("\"v1\""));
    assert_eq!(
        calls[0].last_modified.as_deref(),
        Some("Thu, 01 Jan 2026 00:00:00 GMT")
    );
}

#[test]
fn test_duplicate_guid_is_skipped() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![
                test_utils::entry("guid-1", Some("https://example.com/1")),
                test_utils::entry("guid-2", Some("https://example.com/2")),
            ],
        ))
    });

    let first = refresh_all(&mut conn, &fetcher);
    let second = refresh_all(&mut conn, &fetcher);

    assert_eq!(first.new_entries(), 2);
    assert_eq!(second.new_entries(), 0);
    assert!(matches!(
        second.results[0].outcome,
        FeedOutcome::Updated { new_entries: 0 }
    ));
    assert_eq!(test_utils::entry_count(&conn, id), 2);
}

#[test]
fn test_duplicate_url_with_different_guid_is_skipped() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![
                test_utils::entry("guid-1", Some("https://example.com/post")),
                test_utils::entry("guid-2", Some("https://example.com/post")),
            ],
        ))
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 1);
    assert_eq!(test_utils::entry_count(&conn, id), 1);
}

/// Dedup is scoped per feed: the same guid published by two feeds is
/// two entries, one per feed.
#[test]
fn test_same_guid_in_two_feeds_stores_two_entries() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    let fetcher = MockFetcher::new(|url, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![test_utils::entry(
                "shared-guid",
                Some(&format!("{url}/post")),
            )],
        ))
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 2);
    assert_eq!(test_utils::entry_count(&conn, ids[0]), 1);
    assert_eq!(test_utils::entry_count(&conn, ids[1]), 1);
}

/// The URL guard is scoped per feed too: the same article URL in two feeds
/// (with distinct guids) is two entries.
#[test]
fn test_same_url_in_two_feeds_stores_two_entries() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    let fetcher = MockFetcher::new(|url, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![test_utils::entry(
                &format!("{url}#post"),
                Some("https://example.com/post"),
            )],
        ))
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 2);
    assert_eq!(test_utils::entry_count(&conn, ids[0]), 1);
    assert_eq!(test_utils::entry_count(&conn, ids[1]), 1);
}

/// Sharing a guid and a URL with another feed does not weaken dedup inside
/// each feed: a repeated guid or URL within one feed is still skipped, on
/// the same fetch and on the next refresh.
#[test]
fn test_duplicate_within_one_feed_is_still_skipped_when_shared_across_feeds() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![
                test_utils::entry("shared-guid", Some("https://example.com/post")),
                // Same guid, new URL: skipped by UNIQUE(feed_id, guid).
                test_utils::entry("shared-guid", Some("https://example.com/other")),
                // New guid, same URL: skipped by the per-feed URL guard.
                test_utils::entry("another-guid", Some("https://example.com/post")),
            ],
        ))
    });

    let first = refresh_all(&mut conn, &fetcher);
    let second = refresh_all(&mut conn, &fetcher);

    assert_eq!(first.new_entries(), 2);
    assert_eq!(second.new_entries(), 0);
    assert_eq!(test_utils::entry_count(&conn, ids[0]), 1);
    assert_eq!(test_utils::entry_count(&conn, ids[1]), 1);
}

#[test]
fn test_entries_without_url_are_not_deduplicated_by_url() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![
                test_utils::entry("guid-1", None),
                test_utils::entry("guid-2", None),
            ],
        ))
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 2);
    assert_eq!(test_utils::entry_count(&conn, id), 2);
}

#[test]
fn test_guidless_entries_fall_back_to_url_then_content_hash() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        let mut hashed = test_utils::entry("", None);
        hashed.title = Some("Only a title".to_string());
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![test_utils::entry("", Some("https://example.com/a")), hashed],
        ))
    });

    let first = refresh_all(&mut conn, &fetcher);
    let second = refresh_all(&mut conn, &fetcher);

    assert_eq!(first.new_entries(), 2);
    assert_eq!(second.new_entries(), 0);
    let keys: Vec<String> = conn
        .prepare("SELECT guid FROM entries ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(keys[0], "https://example.com/a");
    assert!(keys[1].starts_with("hash:"));
    assert_eq!(test_utils::entry_count(&conn, id), 2);
}

#[test]
fn test_new_entries_are_unread_with_first_seen() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let before = clock::now_unix();
    let fetcher = per_feed_entry_fetcher();

    refresh_all(&mut conn, &fetcher);

    let (is_read, first_seen, published): (i64, i64, Option<i64>) = conn
        .query_row(
            "SELECT is_read, first_seen, published FROM entries",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(is_read, 0);
    assert!(first_seen >= before);
    assert_eq!(
        published,
        Some(i64::try_from(test_utils::recent_published()).unwrap())
    );
}

#[test]
fn test_success_sets_last_fetch_and_validators() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let before = clock::now_unix();
    let fetcher = MockFetcher::new(|_, _, _| {
        let mut result = test_utils::modified(FeedKind::Rss, None, None, Vec::new());
        result.etag = Some("\"v2\"".to_string());
        result.last_modified = Some("Sat, 03 Jan 2026 00:00:00 GMT".to_string());
        Ok(result)
    });

    refresh_all(&mut conn, &fetcher);

    let state = feed_state(&conn, id);
    assert!(state.last_fetch.unwrap() >= before);
    assert_eq!(state.etag.as_deref(), Some("\"v2\""));
    assert_eq!(
        state.last_modified.as_deref(),
        Some("Sat, 03 Jan 2026 00:00:00 GMT")
    );
}

#[test]
fn test_progress_events_are_sent() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 5);
    let fetcher = per_feed_entry_fetcher();
    let (sender, receiver) = mpsc::channel();

    refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: Some(2),
            progress: Some(&sender),
            ..RefreshOptions::default()
        },
    )
    .unwrap();
    drop(sender);
    let events: Vec<RefreshEvent> = receiver.iter().collect();

    assert_eq!(
        events[0],
        RefreshEvent::Started {
            total: 5,
            skipped: 0,
            workers: 2
        }
    );
    assert_eq!(events.len(), 6);
    for (index, event) in events[1..].iter().enumerate() {
        let RefreshEvent::FeedFinished {
            completed,
            total,
            status,
            ..
        } = *event
        else {
            panic!("unexpected event {event:?}");
        };
        assert_eq!(completed, index + 1);
        assert_eq!(total, 5);
        assert_eq!(status, FeedStatus::Updated { new_entries: 1 });
    }
}

#[test]
fn test_dropped_progress_receiver_does_not_fail_refresh() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 3);
    let fetcher = per_feed_entry_fetcher();
    let (sender, receiver) = mpsc::channel();
    drop(receiver);

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: None,
            progress: Some(&sender),
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    assert_eq!(report.succeeded(), 3);
}

#[test]
fn test_failure_records_error_and_keeps_last_fetch() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    set_column(&conn, id, "last_fetch", Some(1_000));
    let fetcher =
        MockFetcher::new(|_, _, _| Err(MetroError::Network("connection refused".to_string())));

    let before = clock::now_unix();
    let report = refresh_all(&mut conn, &fetcher);
    let after = clock::now_unix();

    let state = feed_state(&conn, id);
    assert_eq!(
        state.last_fetch,
        Some(1_000),
        "failure must not touch last_fetch"
    );
    assert!(state.error_state.unwrap().contains("connection refused"));
    let last_error_at = state.last_error_at.unwrap();
    assert!(
        (before..=after).contains(&last_error_at),
        "last_error_at {last_error_at} should be the failure time ({before}..={after})"
    );
    // The backoff deadline is computed from the same failure time.
    assert_eq!(state.next_retry, Some(last_error_at + 60));
    assert_eq!(state.consecutive_failures, Some(1));
    let failures: Vec<(FeedId, &MetroError)> = report.failures().collect();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0, id);
    assert!(matches!(failures[0].1, MetroError::Network(_)));
}

#[test]
fn test_repeated_failures_increment_and_success_resets() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    refresh_all(&mut conn, &failing);
    // Leave backoff so the second refresh fetches (and fails) again.
    set_column(&conn, id, "next_retry", Some(clock::now_unix() - 1));
    refresh_all(&mut conn, &failing);
    assert_eq!(feed_state(&conn, id).consecutive_failures, Some(2));

    set_column(&conn, id, "next_retry", Some(clock::now_unix() - 1));
    refresh_all(&mut conn, &per_feed_entry_fetcher());

    let state = feed_state(&conn, id);
    assert_eq!(state.consecutive_failures, Some(0));
    assert_eq!(state.next_retry, None);
    assert_eq!(state.error_state, None);
    assert_eq!(state.last_error_at, None, "a 200 clears last_error_at");
    assert!(state.last_fetch.is_some());
}

#[test]
fn test_not_modified_clears_error_state_and_last_error_at() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));
    refresh_all(&mut conn, &failing);
    let failed = feed_state(&conn, id);
    assert!(failed.error_state.is_some());
    assert!(failed.last_error_at.is_some());

    set_column(&conn, id, "next_retry", Some(clock::now_unix() - 1));
    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| Ok(test_utils::not_modified())),
    );

    let state = feed_state(&conn, id);
    assert_eq!(state.error_state, None);
    assert_eq!(state.last_error_at, None, "a 304 clears last_error_at");
    assert_eq!(state.consecutive_failures, Some(0));
    assert!(state.last_fetch.is_some());
}

#[test]
fn test_partial_failure_continues_and_reports() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 10);
    let fetcher = MockFetcher::new(|url, _, _| {
        if url.contains("feed3.") || url.contains("feed5.") || url.contains("feed7.") {
            Err(MetroError::Network(format!("{url} is down")))
        } else {
            Ok(test_utils::modified(
                FeedKind::Rss,
                None,
                None,
                vec![test_utils::entry(url, Some(&format!("{url}/1")))],
            ))
        }
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(fetcher.calls().len(), 10);
    assert_eq!(report.succeeded(), 7);
    let failed: Vec<FeedId> = report.failures().map(|(id, _)| id).collect();
    assert_eq!(failed, vec![ids[3], ids[5], ids[7]]);
    let error = report.exit_status().unwrap_err();
    assert!(matches!(error, MetroError::PartialSuccess(_)));
    assert_eq!(error.exit_code(), 5);
}

#[test]
fn test_exit_status_all_ok_and_all_failed() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 2);

    let ok = refresh_all(&mut conn, &per_feed_entry_fetcher());
    assert!(ok.exit_status().is_ok());

    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));
    let failed = refresh_all(&mut conn, &failing);
    let error = failed.exit_status().unwrap_err();
    assert!(matches!(error, MetroError::Generic(_)));
    assert_eq!(error.exit_code(), 1);
}

#[test]
fn test_panicking_fetcher_is_isolated() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 4);
    let fetcher = MockFetcher::new(|url, _, _| {
        assert!(!url.contains("feed1."), "boom");
        Ok(test_utils::not_modified())
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.results.len(), 4);
    assert_eq!(report.succeeded(), 3);
    let (_, error) = report.failures().next().unwrap();
    assert!(error.to_string().contains("panicked"));
}

/// Refresh three feeds, the first of which another process removes while it is
/// being fetched. That fetch ends with `answer`, the others succeed.
///
/// Checks that the two other feeds are stored as usual and that nothing is left
/// of the removed one, then returns the error reported for it.
fn refresh_while_a_feed_is_removed(
    answer: impl Fn() -> Result<FetchResult, MetroError> + Sync,
) -> MetroError {
    let file = TempPath::new();
    let mut conn = db::open_migrated(file.path()).unwrap();
    let ids = add_feeds(&mut conn, 3);
    let removed = ids[0];
    let fetcher = MockFetcher::new(|url, _, _| {
        if url.contains("feed0.") {
            let mut other = db::open(file.path())?;
            feeds::remove_feed(&mut other, removed)?;
            return answer();
        }
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            vec![test_utils::entry(url, None)],
        ))
    });

    // With one worker, the removed feed is written before the others.
    let mut report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: Some(1),
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    assert_eq!(report.results.len(), 3);
    assert_eq!(report.succeeded(), 2);
    assert_eq!(test_utils::row_count(&conn, "feeds"), 2);
    assert_eq!(test_utils::row_count(&conn, "entries"), 2);
    for id in &ids[1..] {
        assert_eq!(test_utils::entry_count(&conn, *id), 1);
        assert!(feed_state(&conn, *id).last_fetch.is_some());
    }

    let first = report.results.remove(0);
    assert_eq!(first.feed_id, removed);
    match first.outcome {
        FeedOutcome::Failed { error } => error,
        outcome => panic!("the removed feed should have failed: {outcome:?}"),
    }
}

#[test]
fn test_feed_removed_during_a_successful_fetch_only_fails_that_feed() {
    let error = refresh_while_a_feed_is_removed(|| Ok(test_utils::atom_result()));

    assert!(
        matches!(&error, MetroError::NotFound(message) if message.contains("removed during refresh")),
        "{error:?}"
    );
}

#[test]
fn test_feed_removed_during_a_failed_fetch_only_fails_that_feed() {
    let error =
        refresh_while_a_feed_is_removed(|| Err(MetroError::Network("feed is down".to_string())));

    assert!(
        matches!(&error, MetroError::Network(message) if message == "feed is down"),
        "{error:?}"
    );
}

#[test]
fn test_target_specific_feeds_and_folder() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 3);
    let folder = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
    feeds::move_feed(&mut conn, ids[2], folder).unwrap();
    let fetcher = per_feed_entry_fetcher();

    let picked = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::Feeds(&[ids[1], ids[0], ids[1]]),
        &RefreshOptions::default(),
    )
    .unwrap();
    let picked_ids: Vec<FeedId> = picked.results.iter().map(|r| r.feed_id).collect();
    assert_eq!(picked_ids, vec![ids[0], ids[1]]);

    let in_folder = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::Folder(folder),
        &RefreshOptions::default(),
    )
    .unwrap();
    let folder_ids: Vec<FeedId> = in_folder.results.iter().map(|r| r.feed_id).collect();
    assert_eq!(folder_ids, vec![ids[2]]);
}

#[test]
fn test_unknown_target_feed_is_not_found() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let fetcher = per_feed_entry_fetcher();

    let error = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::Feeds(&[FeedId::new(999)]),
        &RefreshOptions::default(),
    )
    .unwrap_err();

    assert!(matches!(error, MetroError::NotFound(_)));
    assert_eq!(fetcher.calls(), []);
}

// ---------------------------------------------------------------------------
// Feed metadata persistence
// ---------------------------------------------------------------------------

#[test]
fn test_kind_and_site_url_follow_the_feed() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    assert_eq!(feed_state(&conn, id).kind, "rss");
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Atom,
            None,
            Some("https://atom.example.com/"),
            Vec::new(),
        ))
    });

    refresh_all(&mut conn, &fetcher);

    let state = feed_state(&conn, id);
    assert_eq!(state.kind, "atom");
    assert_eq!(state.site_url, "https://atom.example.com/");
}

#[test]
fn test_kind_updates_on_every_200() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];

    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| {
            Ok(test_utils::modified(FeedKind::Atom, None, None, Vec::new()))
        }),
    );
    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| {
            Ok(test_utils::modified(FeedKind::Json, None, None, Vec::new()))
        }),
    );

    assert_eq!(feed_state(&conn, id).kind, "json");
}

/// A fetcher answering with an Atom document, as `YouTube` does.
fn atom_fetcher() -> MockFetcher<impl FetchFn> {
    MockFetcher::new(|_, _, _| Ok(test_utils::modified(FeedKind::Atom, None, None, Vec::new())))
}

/// A channel feed stays `youtube` although its document is Atom, and one
/// stored as `atom` is corrected.
#[test]
fn test_youtube_channel_feed_kind_is_kept_or_corrected() {
    for stored_kind in ["youtube", "atom"] {
        let mut conn = test_utils::test_conn();
        let id = feeds::add_feed(
            &mut conn,
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            None,
            None,
        )
        .unwrap()
        .id;
        conn.execute(
            "UPDATE feeds SET kind = ?1 WHERE id = ?2",
            params![stored_kind, id.inner()],
        )
        .unwrap();

        refresh_all(&mut conn, &atom_fetcher());

        let state = feed_state(&conn, id);
        assert_eq!(state.kind, "youtube", "stored as {stored_kind}");
        assert_eq!(
            state.site_url,
            "https://www.youtube.com/channel/UCmetroFixtureChannel001"
        );
        assert!(state.last_fetch.is_some());
    }
}

/// A playlist feed has no channel, so its document decides as for any feed.
#[test]
fn test_youtube_playlist_feed_kind_follows_the_feed() {
    let mut conn = test_utils::test_conn();
    let id = feeds::add_feed(
        &mut conn,
        "https://www.youtube.com/feeds/videos.xml?playlist_id=PLfixture01",
        None,
        None,
    )
    .unwrap()
    .id;

    refresh_all(&mut conn, &atom_fetcher());

    assert_eq!(feed_state(&conn, id).kind, "atom");
}

#[test]
fn test_missing_site_url_keeps_stored_value() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher =
        MockFetcher::new(|_, _, _| Ok(test_utils::modified(FeedKind::Rss, None, None, Vec::new())));

    refresh_all(&mut conn, &fetcher);

    assert_eq!(feed_state(&conn, id).site_url, "https://feed0.example.com");
}

/// The fetch result of a JSON Feed whose site URL is empty, parsed as in
/// production.
fn blank_site_url_result() -> FetchResult {
    let body = r#"{"version": "https://jsonfeed.org/version/1.1", "title": "Blank",
        "home_page_url": "", "items": []}"#;
    FetchedDocument {
        final_url: "https://blank.example.com/feed.json".to_string(),
        content_type: None,
        etag: None,
        last_modified: None,
        body: body.as_bytes().to_vec(),
    }
    .into_feed()
    .unwrap()
}

#[test]
fn test_blank_site_url_is_not_stored_when_subscribing() {
    let mut conn = test_utils::test_conn();
    let fetcher = MockFetcher::new(|_, _, _| Ok(blank_site_url_result()));

    let outcome = subscribe_feed(
        &mut conn,
        &fetcher,
        "https://blank.example.com/feed.json",
        &SubscribeOptions::default(),
    )
    .unwrap();

    let SubscribeOutcome::Subscribed { id, .. } = outcome else {
        panic!("expected Subscribed, got {outcome:?}");
    };
    let state = feed_state(&conn, id);
    assert_eq!(state.title, "Blank");
    assert_eq!(state.site_url, "https://blank.example.com");
}

#[test]
fn test_blank_site_url_keeps_stored_value() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| Ok(blank_site_url_result()));

    refresh_all(&mut conn, &fetcher);

    let state = feed_state(&conn, id);
    assert_eq!(state.kind, "json");
    assert_eq!(state.site_url, "https://feed0.example.com");
}

#[test]
fn test_title_filled_on_first_successful_fetch() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    assert_eq!(feed_state(&conn, id).title, "feed0.example.com");
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            Some("Real Title"),
            None,
            Vec::new(),
        ))
    });

    refresh_all(&mut conn, &fetcher);

    assert_eq!(feed_state(&conn, id).title, "Real Title");
}

#[test]
fn test_blank_feed_title_is_not_applied() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            Some("   "),
            None,
            Vec::new(),
        ))
    });

    refresh_all(&mut conn, &fetcher);

    assert_eq!(feed_state(&conn, id).title, "feed0.example.com");
}

#[test]
fn test_custom_title_is_preserved_after_first_fetch() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = MockFetcher::new(|_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            Some("Feed Title"),
            None,
            Vec::new(),
        ))
    });
    refresh_all(&mut conn, &fetcher);
    feeds::rename_feed(&mut conn, id, "My Name").unwrap();

    refresh_all(&mut conn, &fetcher);

    assert_eq!(feed_state(&conn, id).title, "My Name");
}

#[test]
fn test_failed_first_fetch_keeps_title_eligible() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string()))),
    );
    assert_eq!(feed_state(&conn, id).last_fetch, None);
    // Leave the backoff started by the failure so the next refresh fetches.
    set_column(&conn, id, "next_retry", None);

    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| {
            Ok(test_utils::modified(
                FeedKind::Rss,
                Some("Later"),
                None,
                Vec::new(),
            ))
        }),
    );

    assert_eq!(feed_state(&conn, id).title, "Later");
}

#[test]
fn test_not_modified_updates_last_fetch_only() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    refresh_all(
        &mut conn,
        &MockFetcher::new(|_, _, _| {
            let mut result = test_utils::modified(
                FeedKind::Atom,
                Some("Atom Title"),
                Some("https://site.example.com/"),
                Vec::new(),
            );
            result.etag = Some("\"v1\"".to_string());
            Ok(result)
        }),
    );
    set_column(&conn, id, "last_fetch", Some(1_000));

    let report = refresh_all(
        &mut conn,
        &MockFetcher::new(|_, etag, _| {
            let mut result = test_utils::not_modified();
            // Like the real fetcher, a 304 preserves the cached validators.
            result.etag = etag.map(str::to_string);
            Ok(result)
        }),
    );

    assert!(matches!(
        report.results[0].outcome,
        FeedOutcome::NotModified
    ));
    let state = feed_state(&conn, id);
    assert_eq!(state.kind, "atom");
    assert_eq!(state.title, "Atom Title");
    assert_eq!(state.site_url, "https://site.example.com/");
    assert_eq!(state.etag.as_deref(), Some("\"v1\""));
    assert!(state.last_fetch.unwrap() > 1_000);
}

// ---------------------------------------------------------------------------
// Backoff skip
// ---------------------------------------------------------------------------

#[test]
fn test_feed_in_backoff_is_skipped() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    let deadline = clock::now_unix() + 3_600;
    set_column(&conn, ids[0], "next_retry", Some(deadline));
    let fetcher = per_feed_entry_fetcher();
    let (sender, receiver) = mpsc::channel();

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            concurrency: None,
            progress: Some(&sender),
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    let calls = fetcher.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url, "https://feed1.example.com/rss");
    assert_eq!(
        report.skipped,
        vec![SkippedFeed {
            feed_id: ids[0],
            next_retry: u64::try_from(deadline).unwrap(),
        }]
    );
    assert_eq!(report.results.len(), 1);
    assert_eq!(
        receiver.try_recv().unwrap(),
        RefreshEvent::Started {
            total: 1,
            skipped: 1,
            workers: 1
        }
    );
    // A skipped feed is neither a success nor a failure.
    assert!(report.exit_status().is_ok());
}

#[test]
fn test_explicitly_targeted_feed_in_backoff_is_skipped() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    set_column(&conn, id, "next_retry", Some(clock::now_unix() + 3_600));
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::Feeds(&[id]),
        &RefreshOptions::default(),
    )
    .unwrap();

    assert_eq!(fetcher.calls(), []);
    assert_eq!(report.skipped.len(), 1);
}

/// Targeted feeds are loaded in the order of the request, so only the sort
/// puts the skipped ones in the order of their IDs.
#[test]
fn test_skipped_feeds_are_sorted_by_id() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 3);
    let deadline = clock::now_unix() + 3_600;
    for id in &ids {
        set_column(&conn, *id, "next_retry", Some(deadline));
    }

    let report = refresh_feeds(
        &mut conn,
        &per_feed_entry_fetcher(),
        RefreshTarget::Feeds(&[ids[2], ids[0], ids[1]]),
        &RefreshOptions::default(),
    )
    .unwrap();

    let skipped_ids: Vec<FeedId> = report.skipped.iter().map(|s| s.feed_id).collect();
    assert_eq!(skipped_ids, ids);
}

#[test]
fn test_feed_past_backoff_is_fetched() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    set_column(&conn, id, "next_retry", Some(clock::now_unix() - 60));
    let fetcher = per_feed_entry_fetcher();

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(fetcher.calls().len(), 1);
    assert_eq!(report.skipped, []);
    assert_eq!(feed_state(&conn, id).next_retry, None);
}

#[test]
fn test_first_failure_sets_one_minute_backoff() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    let before = clock::now_unix();
    refresh_all(&mut conn, &failing);
    let after = clock::now_unix();

    let state = feed_state(&conn, id);
    assert_eq!(state.consecutive_failures, Some(1));
    let next_retry = state.next_retry.unwrap();
    assert!(
        (before + 60..=after + 60).contains(&next_retry),
        "next_retry {next_retry} should be one minute after the failure ({before}..={after})"
    );
}

#[test]
fn test_failure_backoff_follows_schedule_and_caps() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));
    let expected_delays = [60, 300, 1_800, 7_200, 43_200, 86_400, 86_400, 86_400];

    for (index, delay) in expected_delays.into_iter().enumerate() {
        // Leave the previous backoff so the feed is fetched (and fails) again.
        set_column(&conn, id, "next_retry", None);
        let before = clock::now_unix();
        let report = refresh_all(&mut conn, &failing);
        let after = clock::now_unix();

        assert_eq!(report.skipped, []);
        let state = feed_state(&conn, id);
        assert_eq!(
            state.consecutive_failures,
            Some(i64::try_from(index).unwrap() + 1)
        );
        let next_retry = state.next_retry.unwrap();
        assert!(
            (before + delay..=after + delay).contains(&next_retry),
            "failure #{}: next_retry {next_retry} not {delay}s after {before}..={after}",
            index + 1
        );
    }
}

#[test]
fn test_failed_feed_is_skipped_by_next_refresh() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    refresh_all(&mut conn, &failing);
    let report = refresh_all(&mut conn, &failing);

    assert!(
        report.results.is_empty(),
        "feed in backoff must not be fetched"
    );
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].feed_id, id);
    assert_eq!(feed_state(&conn, id).consecutive_failures, Some(1));
}

#[test]
fn test_failing_feed_is_never_deleted() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    for _ in 0..10 {
        set_column(&conn, id, "next_retry", None);
        refresh_all(&mut conn, &failing);
    }

    assert_eq!(test_utils::row_count(&conn, "feeds"), 1);
    assert_eq!(feed_state(&conn, id).consecutive_failures, Some(10));
}

// ---------------------------------------------------------------------------
// Post-refresh pruning (pruning spec)
// ---------------------------------------------------------------------------

/// Unix seconds `days` days before now.
fn days_ago(days: i64) -> i64 {
    clock::now_unix() - days * 86_400
}

/// Insert a stored entry with an explicit publication date.
fn insert_dated_entry(conn: &Connection, feed_id: FeedId, guid: &str, published: Option<i64>) {
    conn.execute(
        "INSERT INTO entries (feed_id, guid, url, title, published, first_seen) \
         VALUES (?1, ?2, '', ?2, ?3, ?4)",
        params![feed_id.inner(), guid, published, clock::now_unix()],
    )
    .unwrap();
}

/// Stored entry guids, sorted.
fn entry_guids(conn: &Connection) -> Vec<String> {
    let mut statement = conn
        .prepare("SELECT guid FROM entries ORDER BY guid")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// A fetched entry with an explicit publication date (`None` = omitted).
fn dated_entry(guid: &str, published: Option<i64>) -> FetchedEntry {
    let mut fetched = test_utils::entry(guid, None);
    fetched.published = published.map(|seconds| u64::try_from(seconds).unwrap());
    fetched
}

/// A mock fetcher answering every feed with the given dated entries.
fn dated_fetcher(entries: Vec<(&'static str, Option<i64>)>) -> MockFetcher<impl FetchFn> {
    MockFetcher::new(move |_, _, _| {
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            entries
                .iter()
                .map(|(guid, published)| dated_entry(guid, *published))
                .collect(),
        ))
    })
}

/// Entries already outside the window are never inserted: they are neither
/// counted as new nor reported as pruned.
#[test]
fn test_refresh_skips_entries_older_than_default_window() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let fetcher = dated_fetcher(vec![
        ("old", Some(days_ago(DEFAULT_WINDOW_DAYS.into()) - 60)),
        ("recent", Some(days_ago(2))),
        // No published date: counts as "now", so it is inserted.
        ("undated", None),
    ]);

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 2);
    assert_eq!(report.pruned, 0);
    assert_eq!(entry_guids(&conn), vec!["recent", "undated"]);

    // The feed keeps serving the old entry: it never churns.
    let again = refresh_all(&mut conn, &fetcher);
    assert_eq!(again.new_entries(), 0);
    assert_eq!(again.pruned, 0);
    assert_eq!(entry_guids(&conn), vec!["recent", "undated"]);
}

#[test]
fn test_refresh_inserts_recent_and_undated_entries() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    let fetcher = dated_fetcher(vec![
        ("recent", Some(days_ago(1))),
        ("undated", None),
        ("future", Some(days_ago(-1))),
    ]);

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 3);
    assert_eq!(report.pruned, 0);
    assert_eq!(test_utils::entry_count(&conn, id), 3);
}

/// The insert-time skip uses the refresh's prune window, not the default.
#[test]
fn test_refresh_skip_uses_custom_prune_window() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let fetcher = dated_fetcher(vec![
        ("ten-days", Some(days_ago(10))),
        ("two-days", Some(days_ago(2))),
    ]);

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            prune_window_days: Some(7),
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    assert_eq!(report.new_entries(), 1);
    assert_eq!(report.pruned, 0);
    assert_eq!(entry_guids(&conn), vec!["two-days"]);
}

/// Stored entries that age out are still pruned, and only they are counted.
#[test]
fn test_refresh_prunes_only_aged_out_entries() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, id, "aged-out", Some(days_ago(40)));
    let fetcher = dated_fetcher(vec![
        ("old", Some(days_ago(50))),
        ("recent", Some(days_ago(1))),
    ]);

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 1);
    assert_eq!(report.pruned, 1);
    assert_eq!(entry_guids(&conn), vec!["recent"]);
}

#[test]
fn test_refresh_prunes_all_feeds_even_when_not_refreshed() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    insert_dated_entry(&conn, ids[0], "old-0", Some(days_ago(40)));
    insert_dated_entry(&conn, ids[1], "old-1", Some(days_ago(40)));
    insert_dated_entry(&conn, ids[1], "new-1", Some(days_ago(1)));
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    let targets = [ids[0]];
    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::Feeds(&targets),
        &RefreshOptions::default(),
    )
    .unwrap();

    assert_eq!(report.pruned, 2);
    assert_eq!(entry_guids(&conn), vec!["new-1"]);
}

#[test]
fn test_refresh_prunes_after_partial_failure() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    insert_dated_entry(&conn, ids[1], "old", Some(days_ago(90)));
    let fetcher = MockFetcher::new(|url, _, _| {
        if url.contains("feed1.") {
            Err(MetroError::Network(format!("{url} is down")))
        } else {
            Ok(test_utils::not_modified())
        }
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert!(matches!(
        report.exit_status(),
        Err(MetroError::PartialSuccess(_))
    ));
    assert_eq!(report.pruned, 1);
    assert_eq!(test_utils::row_count(&conn, "entries"), 0);
}

#[test]
fn test_refresh_prunes_when_every_feed_fails_or_is_skipped() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, id, "old-a", Some(days_ago(31)));
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    let failed = refresh_all(&mut conn, &failing);
    assert_eq!(failed.pruned, 1);

    // The feed is now in backoff: nothing is fetched, pruning still runs.
    insert_dated_entry(&conn, id, "old-b", Some(days_ago(31)));
    let skipped = refresh_all(&mut conn, &failing);
    assert!(skipped.results.is_empty());
    assert_eq!(skipped.pruned, 1);
    assert_eq!(test_utils::row_count(&conn, "entries"), 0);
}

#[test]
fn test_refresh_prunes_unread_entries() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, id, "unread-old", Some(days_ago(45)));
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.pruned, 1);
    assert_eq!(test_utils::row_count(&conn, "entries"), 0);
}

#[test]
fn test_refresh_respects_custom_prune_window() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, id, "ten-days", Some(days_ago(10)));
    insert_dated_entry(&conn, id, "two-days", Some(days_ago(2)));
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    let report = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            prune_window_days: Some(7),
            ..RefreshOptions::default()
        },
    )
    .unwrap();

    assert_eq!(report.pruned, 1);
    assert_eq!(entry_guids(&conn), vec!["two-days"]);
}

#[test]
fn test_zero_prune_window_is_usage_error_before_fetching() {
    let mut conn = test_utils::test_conn();
    let id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, id, "old", Some(days_ago(90)));
    let expired = read_item_with_copy(&mut conn, days_ago(91));
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    let error = refresh_feeds(
        &mut conn,
        &fetcher,
        RefreshTarget::All,
        &RefreshOptions {
            prune_window_days: Some(0),
            ..RefreshOptions::default()
        },
    )
    .unwrap_err();

    assert!(matches!(error, MetroError::Usage(_)));
    assert_eq!(fetcher.calls(), []);
    assert_eq!(test_utils::row_count(&conn, "entries"), 1);
    assert!(has_copy(&conn, expired));
}

#[test]
fn test_nothing_to_prune_reports_zero() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);

    let report = refresh_all(&mut conn, &per_feed_entry_fetcher());

    assert_eq!(report.pruned, 0);
    assert_eq!(test_utils::row_count(&conn, "entries"), 1);
}

// ---------------------------------------------------------------------------
// Post-refresh expiry of the copies of saved items (content cache spec)
// ---------------------------------------------------------------------------

/// Save an unread article without a copy.
fn new_item(conn: &mut Connection) -> SavedItemId {
    let folder_id = folders::create_folder(conn, "Later", FolderKind::Saved).unwrap();
    test_utils::insert_saved_item(conn, folder_id, false)
}

const COPY: NewCopy<'static> = NewCopy {
    title: None,
    author: None,
    html: "<p>Text.</p>",
};

/// Give an item a copy made at `date`. If the item is read, its delay starts
/// then.
fn store_copy(conn: &mut Connection, id: SavedItemId, date: i64) {
    let tx = conn.transaction().unwrap();
    content::store_item_copy(&tx, id, &COPY, date).unwrap();
    tx.commit().unwrap();
}

/// Save a read article whose copy started its delay at `date`.
fn read_item_with_copy(conn: &mut Connection, date: i64) -> SavedItemId {
    let id = new_item(conn);
    saved::mark(conn, ItemSelection::Ids(&[id]), ReadState::Read).unwrap();
    store_copy(conn, id, date);
    id
}

/// Whether an item, which must still exist, has a copy.
fn has_copy(conn: &Connection, id: SavedItemId) -> bool {
    saved::get_item(conn, id).unwrap().cached
}

#[test]
fn test_refresh_without_feeds_removes_expired_copies() {
    let mut conn = test_utils::test_conn();
    let expired = read_item_with_copy(&mut conn, days_ago(91));
    assert!(has_copy(&conn, expired));

    let report = refresh_all(&mut conn, &per_feed_entry_fetcher());

    assert!(report.results.is_empty());
    assert_eq!(report.pruned, 0);
    assert!(!has_copy(&conn, expired));
}

/// The delay of the copies is not the window of the entries: a copy much older
/// than the window stays.
#[test]
fn test_refresh_keeps_the_copies_that_have_not_expired() {
    let mut conn = test_utils::test_conn();
    let year_ago = days_ago(365);
    let unread = new_item(&mut conn);
    store_copy(&mut conn, unread, year_ago);
    let archived = read_item_with_copy(&mut conn, year_ago);
    let unarchived = read_item_with_copy(&mut conn, year_ago);
    saved::archive_items(&mut conn, &[archived, unarchived]).unwrap();
    saved::unarchive_items(&mut conn, &[unarchived]).unwrap();
    // One minute before the end of its delay, so that a slow test cannot reach
    // it.
    let almost_expired = read_item_with_copy(&mut conn, days_ago(90) + 60);

    let report = refresh_all(&mut conn, &per_feed_entry_fetcher());

    assert_eq!(report.pruned, 0);
    for id in [unread, archived, unarchived, almost_expired] {
        assert!(has_copy(&conn, id), "{id}");
    }
}

/// Copies expire whenever entries are pruned, even if no feed can be fetched,
/// and only the entries are counted.
#[test]
fn test_refresh_does_not_count_expired_copies_as_pruned() {
    let mut conn = test_utils::test_conn();
    let feed_id = add_feeds(&mut conn, 1)[0];
    insert_dated_entry(&conn, feed_id, "old", Some(days_ago(31)));
    let expired = [91, 200].map(|days| read_item_with_copy(&mut conn, days_ago(days)));
    let failing = MockFetcher::new(|_, _, _| Err(MetroError::Network("down".to_string())));

    let report = refresh_all(&mut conn, &failing);

    assert_eq!(report.pruned, 1);
    for id in expired {
        assert!(!has_copy(&conn, id), "{id}");
    }
}

// ---------------------------------------------------------------------------
// Copies of entries (content cache spec)
// ---------------------------------------------------------------------------

/// Store an entry published `days` days ago, whose copy was made a year ago. It
/// was read, then marked as `state` says.
fn entry_with_copy(conn: &mut Connection, feed_id: FeedId, days: i64, state: ReadState) -> EntryId {
    let guid = format!("{days} days, {state:?}");
    insert_dated_entry(conn, feed_id, &guid, Some(days_ago(days)));
    let id = EntryId::new(conn.last_insert_rowid().unsigned_abs());
    let tx = conn.transaction().unwrap();
    content::store_entry_copy(&tx, id, &COPY, days_ago(365)).unwrap();
    tx.commit().unwrap();
    for state in [ReadState::Read, state] {
        entries::mark(conn, EntrySelection::Ids(&[id]), state).unwrap();
    }
    id
}

/// Whether an entry, which may be gone, has a copy.
fn entry_has_copy(conn: &Connection, id: EntryId) -> bool {
    content::load_entry_copy(conn, id).unwrap().is_some()
}

/// Only the documents of the feeds are requested, whatever the new entries link
/// to.
#[test]
fn test_refresh_requests_no_article_and_stores_no_copy() {
    let mut conn = test_utils::test_conn();
    add_feeds(&mut conn, 1);
    let fetcher = test_utils::url_fetcher(|_| {
        let entries = ["g1", "g2"]
            .map(|guid| test_utils::entry(guid, Some(&format!("https://example.com/{guid}"))));
        Ok(test_utils::modified(
            FeedKind::Rss,
            None,
            None,
            entries.to_vec(),
        ))
    });

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.new_entries(), 2);
    assert_eq!(fetcher.urls(), ["https://feed0.example.com/rss"]);
    assert_eq!(test_utils::row_count(&conn, "entry_content"), 0);
}

/// The copy neither keeps its entry nor leaves before it, whatever its own age
/// and the read state.
#[test]
fn test_copy_of_an_entry_is_pruned_with_it_and_not_before() {
    let mut conn = test_utils::test_conn();
    let feed_id = add_feeds(&mut conn, 1)[0];
    let states = [ReadState::Read, ReadState::Unread];
    let old = states.map(|state| entry_with_copy(&mut conn, feed_id, 31, state));
    let recent = states.map(|state| entry_with_copy(&mut conn, feed_id, 29, state));
    let fetcher = MockFetcher::new(|_, _, _| Ok(test_utils::not_modified()));

    let report = refresh_all(&mut conn, &fetcher);

    assert_eq!(report.pruned, 2);
    for id in old {
        assert!(!entry_has_copy(&conn, id), "{id}");
    }
    for id in recent {
        assert!(entry_has_copy(&conn, id), "{id}");
    }
    assert_eq!(test_utils::row_count(&conn, "entry_content"), 2);
}

#[test]
fn test_removing_a_feed_removes_the_copies_of_its_entries() {
    let mut conn = test_utils::test_conn();
    let ids = add_feeds(&mut conn, 2);
    let [removed, kept] =
        [ids[0], ids[1]].map(|id| entry_with_copy(&mut conn, id, 1, ReadState::Read));

    feeds::remove_feed(&mut conn, ids[0]).unwrap();

    assert!(!entry_has_copy(&conn, removed));
    assert!(entry_has_copy(&conn, kept));
    assert_eq!(test_utils::row_count(&conn, "entry_content"), 1);
}
