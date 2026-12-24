//! Database persistence of fetch results (the refresh "single writer").
//!
//! Worker threads never touch SQLite: they hand each [`FetchResult`] (or
//! error) to the thread that owns the [`Connection`], which calls the
//! functions below one feed at a time, so workers never compete for the write
//! lock. Each feed's update is one `IMMEDIATE` transaction, so a crash or a
//! concurrent `metro` process never observes half-applied entries and
//! validators.
//!
//! # Storing a newly fetched feed
//!
//! Every path that subscribes to a feed it has just fetched takes the same
//! two steps, so a feed is stored the same way wherever it comes from:
//!
//! 1. [`new_feed_metadata`] decides what the feed will be stored as, without
//!    touching the database:
//!    - URL: the one it was fetched from, except for a `YouTube` feed whose
//!      URL does not hold the channel id (`?user=name`) but whose alternate
//!      link does. It is stored under the channel's canonical URL, so that
//!      one channel is never two subscriptions. As that URL was not known
//!      before the fetch, the duplicate check must be made on the result;
//!    - title: the explicit one, else the one the feed declares, else the URL
//!      host;
//!    - site URL: the feed's alternate link, else the channel page for a
//!      `YouTube` channel feed, else the URL origin;
//!    - kind: `youtube` for a `YouTube` channel feed, else the parsed kind
//!      (the same rule as a refresh).
//! 2. [`insert_fetched_feed`] inserts the row and applies the fetch result
//!    exactly as a refresh would, inside the caller's transaction. The caller
//!    also looks for a duplicate and picks the folder in that transaction.
//!
//! # What a successful fetch records
//!
//! | Column | `200` (modified) | `304` (not modified) |
//! |---|---|---|
//! | `kind` | `youtube` when the feed's URL is a `YouTube` channel feed, else the parsed kind (the document is authoritative) | unchanged |
//! | `site_url` | parsed alternate link, kept when the feed declares none | unchanged |
//! | `title` | parsed title **only while `last_fetch IS NULL`** and non-blank, so user titles are never overwritten | unchanged |
//! | `etag`, `last_modified` | the response's validators (may become `NULL`) | the validators reported by the fetcher (cached ones preserved) |
//! | `last_fetch` | now | now |
//! | `error_state`, `last_error_at` | cleared | cleared |
//! | `consecutive_failures`, `next_retry` | reset to `0` / `NULL` | reset to `0` / `NULL` |
//! | entries | inserted with dedup, out-of-window ones skipped | none |
//!
//! `YouTube` serves channel feeds as plain Atom, so the document alone would
//! turn a `youtube` feed into an `atom` one. The URL decides instead
//! ([`feeds::feed_kind`]), which also corrects a channel feed stored with
//! another kind on its next `200`.
//!
//! # What a failed fetch records
//!
//! `error_state` receives the error message, `last_error_at` the failure
//! time (Unix seconds; `feed-fetching` spec), `consecutive_failures` is
//! incremented, and `next_retry` is set to that same failure time plus the
//! exponential backoff delay for the new counter value, computed by
//! [`backoff::next_retry_at`] (1m, 5m, 30m, 2h, 12h, then 24h for every further
//! failure; `backoff` spec). Until that deadline passes, the refresh
//! pipeline skips the feed (see `refresh::partition_by_backoff`).
//! `last_fetch` is never touched by a failure, so `last_fetch IS NULL`
//! keeps meaning "never fetched successfully".
//!
//! # Entry deduplication
//!
//! Deduplication is scoped **per feed**: two feeds that publish the same
//! guid or URL each keep their own entry. Each entry is inserted with
//! `INSERT OR IGNORE` keyed on [`dedup::dedup_key`] (guid → url → content hash)
//! through the `UNIQUE(feed_id, guid)` constraint. In addition, an entry
//! whose non-empty URL already exists **in the same feed** is skipped even
//! when its guid is new, which is the spec's "duplicate url is skipped" rule;
//! the guard is served by the `idx_entries_feed_url` index on
//! `entries(feed_id, url)`.
//!
//! # Out-of-window entries
//!
//! A fetched entry whose effective date (`published`, else now) is strictly
//! before the window cutoff is **not inserted** and not counted in the
//! returned number of new entries (`prune::is_outside_window`). The cutoff
//! is computed by the caller with `prune::window_cutoff` (the refresh
//! pipeline from its prune window, `subscribe_feed` from the default
//! window), so the skip and the post-refresh prune always agree: an entry
//! the prune would delete immediately is never stored, and
//! `RefreshReport::pruned` only counts entries that aged out. Undated
//! entries count as "now" and are always inserted; so are entries dated in
//! the future.
//!
//! New entries get `first_seen = now` (the pruning fallback when `published`
//! is missing), `is_read = 0`, and an empty `url` / `title` when the feed
//! omits them (both columns are `NOT NULL`).

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

use crate::{
    MetroError,
    feed_sync::{backoff, dedup},
    http::client::{FetchResult, FetchStatus},
    models::{FeedId, FeedKind, FolderId},
    parse::{self, FetchedEntry},
    store::{
        feeds::{self, NewFeed},
        prune,
    },
    youtube,
};

/// Insert one entry unless its key or (non-empty) URL is already stored for
/// the same feed.
///
/// `?1` (the feed) and `?3` (the URL) are reused in the `NOT EXISTS` guard,
/// so an identical URL in another feed never blocks the insert. The empty
/// string means "no URL" and never deduplicates. The key half of the dedup is
/// the `UNIQUE(feed_id, guid)` constraint behind `INSERT OR IGNORE`.
const INSERT_ENTRY_SQL: &str = "INSERT OR IGNORE INTO entries \
     (feed_id, guid, url, title, author, published, summary, content, first_seen) \
     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 \
     WHERE ?3 = '' \
        OR NOT EXISTS (SELECT 1 FROM entries WHERE feed_id = ?1 AND url = ?3)";

/// Metadata a newly fetched feed is stored with (or, in a dry run, would be),
/// computed by `new_feed_metadata`.
///
/// Serializable so frontends can emit it as is (`metro feeds add --dry-run
/// --json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeedPreview {
    /// Normalized feed URL. It differs from the fetched one when only the
    /// document told which `YouTube` channel the feed belongs to.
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

/// A feed row created by [`insert_fetched_feed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InsertedFeed {
    /// ID of the new feed.
    pub(crate) id: FeedId,
    /// Entries inserted with it (after deduplication, without the
    /// out-of-window ones).
    pub(crate) new_entries: usize,
}

/// Current time as Unix seconds, the unit of every timestamp column.
pub(crate) fn now_unix() -> i64 {
    Timestamp::now().as_second()
}

/// Compute the metadata a newly fetched feed is stored with.
///
/// `normalized_url` is the URL the feed was fetched from and `explicit_title`
/// an already validated title, which wins over the declared one. See the
/// [module documentation](self) for the rules. The feed may have to be stored
/// under another URL, so callers look for a duplicate of [`FeedPreview::url`].
///
/// # Errors
///
/// Returns [`MetroError::Network`] when the server answered `304` (or a
/// response without feed metadata) to a request that carried no validators,
/// which leaves nothing to subscribe to.
pub(crate) fn new_feed_metadata(
    normalized_url: String,
    explicit_title: Option<&str>,
    result: &FetchResult,
) -> Result<FeedPreview, MetroError> {
    // A `304` carries no feed either.
    let Some(metadata) = &result.feed else {
        return Err(MetroError::Network(format!(
            "failed to fetch {normalized_url}: server returned no feed content"
        )));
    };

    let declared_title = parse::non_blank(metadata.title.as_deref());
    let declared_site_url = parse::non_blank(metadata.site_url.as_deref());
    let url = declared_site_url
        .and_then(|site_url| youtube::channel_id_from_fetched_feed(&normalized_url, site_url))
        .map_or(normalized_url, |id| youtube::canonical_feed_url(&id));
    let placeholders = feeds::url_placeholders(&url)?;

    let title = explicit_title
        .or(declared_title)
        .map_or(placeholders.title, str::to_owned);
    let kind = feeds::feed_kind(&url, metadata.kind);
    let site_url = declared_site_url.map_or(placeholders.site_url, str::to_owned);

    Ok(FeedPreview {
        url,
        title,
        site_url,
        kind,
        entry_count: result.entries.len(),
    })
}

/// Insert a newly fetched feed and its entries inside `tx`.
///
/// `metadata` comes from [`new_feed_metadata`] for the same `result`. `now`
/// and `cutoff` have the same meaning as for [`apply_fetch_success`], which
/// stores the validators, `last_fetch` and the entries. The caller has
/// checked in `tx` that the feed is not subscribed yet, and commits.
///
/// # Errors
///
/// - [`MetroError::NotFound`] / [`MetroError::Usage`] if `folder_id` is not
///   an existing feed folder.
/// - [`MetroError::Generic`] if a database operation fails.
pub(crate) fn insert_fetched_feed(
    tx: &Transaction<'_>,
    metadata: &FeedPreview,
    folder_id: FolderId,
    result: &FetchResult,
    now: i64,
    cutoff: i64,
) -> Result<InsertedFeed, MetroError> {
    let id = feeds::insert_feed(
        tx,
        &NewFeed {
            url: &metadata.url,
            title: &metadata.title,
            site_url: &metadata.site_url,
            kind: metadata.kind,
            folder_id,
        },
    )?;
    // The final title is already stored, so no title candidate is offered.
    let new_entries = apply_fetch_success(tx, id, &metadata.url, result, None, now, cutoff)?;
    Ok(InsertedFeed { id, new_entries })
}

/// Persist a successful refresh fetch in its own `IMMEDIATE` transaction.
///
/// `feed_url` is the feed's stored URL, see [`apply_fetch_success`].
///
/// The parsed feed title (if any) is offered as the title candidate, so it
/// is applied only on the feed's first successful fetch: titles are user-editable and the schema has
/// no "custom title" flag, so a title is set once and never overwritten. Entries
/// dated before `cutoff` (Unix seconds, from `prune::window_cutoff`) are
/// skipped; see the module documentation.
///
/// Returns the number of new entries inserted.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if the feed row no longer exists (removed
///   while it was being fetched); nothing is written.
/// - [`MetroError::Generic`] if a database operation fails.
pub(crate) fn store_refresh_success(
    conn: &mut Connection,
    feed_id: FeedId,
    feed_url: &str,
    result: &FetchResult,
    cutoff: i64,
) -> Result<usize, MetroError> {
    let title_candidate = result.feed.as_ref().and_then(|feed| feed.title.as_deref());

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let new_entries = apply_fetch_success(
        &tx,
        feed_id,
        feed_url,
        result,
        title_candidate,
        now_unix(),
        cutoff,
    )?;
    tx.commit()?;
    Ok(new_entries)
}

/// Apply a successful fetch to an existing feed row inside `tx`.
///
/// Shared by the refresh writer and [`insert_fetched_feed`], so both store
/// metadata, validators, `last_fetch`, and entries identically. See the
/// module documentation for the exact column updates.
///
/// `feed_url` is the feed's stored (normalized) URL. It decides whether the
/// feed is a `YouTube` channel feed; both callers already hold it, which
/// saves reading it back for every feed.
///
/// `title_candidate` is written to `title` only while `last_fetch IS NULL`
/// and only when it is not blank. [`insert_fetched_feed`] passes `None`
/// because it already inserted the final title.
///
/// `now` (Unix seconds) is written to `last_fetch` and to the new entries'
/// `first_seen`, and is the effective date of undated entries. Entries whose
/// effective date is before `cutoff` (from `prune::window_cutoff`) are not
/// inserted.
///
/// Returns the number of new entries inserted. The caller commits.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no feed row has `feed_id`.
/// - [`MetroError::Generic`] if a database operation fails.
pub(crate) fn apply_fetch_success(
    tx: &Transaction<'_>,
    feed_id: FeedId,
    feed_url: &str,
    result: &FetchResult,
    title_candidate: Option<&str>,
    now: i64,
    cutoff: i64,
) -> Result<usize, MetroError> {
    let title_candidate = parse::non_blank(title_candidate);

    let updated = match (result.status, result.feed.as_ref()) {
        (FetchStatus::Modified, Some(metadata)) => {
            let site_url = parse::non_blank(metadata.site_url.as_deref());
            tx.execute(
                "UPDATE feeds SET \
                     kind = ?1, \
                     site_url = COALESCE(?2, site_url), \
                     title = CASE WHEN last_fetch IS NULL AND ?3 IS NOT NULL \
                                  THEN ?3 ELSE title END, \
                     etag = ?4, \
                     last_modified = ?5, \
                     last_fetch = ?6, \
                     error_state = NULL, \
                     last_error_at = NULL, \
                     consecutive_failures = 0, \
                     next_retry = NULL \
                 WHERE id = ?7",
                params![
                    feeds::feed_kind(feed_url, metadata.kind).as_str(),
                    site_url,
                    title_candidate,
                    result.etag.as_deref(),
                    result.last_modified.as_deref(),
                    now,
                    feed_id.inner()
                ],
            )?
        }
        // A 304, or (defensively) a 200 without feed metadata: record the
        // successful contact without touching kind, site URL, or title.
        _ => tx.execute(
            "UPDATE feeds SET \
                 etag = ?1, \
                 last_modified = ?2, \
                 last_fetch = ?3, \
                 error_state = NULL, \
                 last_error_at = NULL, \
                 consecutive_failures = 0, \
                 next_retry = NULL \
             WHERE id = ?4",
            params![
                result.etag.as_deref(),
                result.last_modified.as_deref(),
                now,
                feed_id.inner()
            ],
        )?,
    };

    if updated == 0 {
        return Err(MetroError::NotFound(format!(
            "feed {feed_id} was removed during refresh"
        )));
    }

    insert_entries(tx, feed_id, result, now, cutoff)
}

/// Insert the fetched entries with deduplication; returns how many were new.
///
/// Entries whose effective date (`published`, else `now`) is outside the
/// window ending at `cutoff` are skipped before reaching the database.
fn insert_entries(
    tx: &Transaction<'_>,
    feed_id: FeedId,
    result: &FetchResult,
    now: i64,
    cutoff: i64,
) -> Result<usize, MetroError> {
    let mut statement = tx.prepare_cached(INSERT_ENTRY_SQL)?;
    let mut inserted = 0;

    for entry in &result.entries {
        // Same rule as pruning: an entry the post-refresh prune would delete
        // right away is never stored, so it is not counted as new either.
        if is_entry_outside_window(entry, now, cutoff) {
            continue;
        }
        let published = storable_published(entry);

        let key = dedup::dedup_key(entry);
        inserted += statement.execute(params![
            feed_id.inner(),
            key.as_ref(),
            dedup::entry_url(entry),
            entry.title.as_deref().unwrap_or_default(),
            entry.author.as_deref(),
            published,
            entry.summary.as_deref(),
            entry.content.as_deref(),
            now
        ])?;
    }

    Ok(inserted)
}

/// The publication date of an entry as it is stored.
///
/// Timestamps beyond `i64` cannot be stored; they are treated as unknown, so
/// pruning falls back to `first_seen`.
fn storable_published(entry: &FetchedEntry) -> Option<i64> {
    entry
        .published
        .and_then(|seconds| i64::try_from(seconds).ok())
}

/// Whether an entry stored at `now` would be outside the window ending at
/// `cutoff`.
fn is_entry_outside_window(entry: &FetchedEntry, now: i64, cutoff: i64) -> bool {
    prune::is_outside_window(storable_published(entry).unwrap_or(now), cutoff)
}

/// Drop the entries of `result` that [`insert_fetched_feed`] would skip.
///
/// For callers that keep many results in memory before storing them: feeds can
/// list years of entries with their full content. What is stored does not
/// change, as the window only moves forward until then.
pub(crate) fn discard_entries_outside_window(result: &mut FetchResult, now: i64, cutoff: i64) {
    result
        .entries
        .retain(|entry| !is_entry_outside_window(entry, now, cutoff));
    result.entries.shrink_to_fit();
}

/// Record a failed fetch in its own `IMMEDIATE` transaction.
///
/// Sets `error_state` to `message` and `last_error_at` to the failure time
/// (now), increments `consecutive_failures`, and sets `next_retry` to the
/// backoff deadline from [`backoff::next_retry_at`] for the incremented counter,
/// relative to that same failure time. `last_fetch` is left
/// untouched (it is success-only). A feed that was removed meanwhile is silently ignored:
/// there is no row left to annotate.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database operation fails.
pub(crate) fn store_refresh_failure(
    conn: &mut Connection,
    feed_id: FeedId,
    message: &str,
) -> Result<(), MetroError> {
    let now = now_unix();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let previous: Option<Option<i64>> = tx
        .query_row(
            "SELECT consecutive_failures FROM feeds WHERE id = ?1",
            params![feed_id.inner()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(previous) = previous else {
        // The feed was removed while it was being fetched.
        return Ok(());
    };

    // The column is nullable with a default of 0; treat NULL and corrupt
    // negative values as "no previous failures".
    let failures = previous
        .and_then(|count| u32::try_from(count).ok())
        .unwrap_or_default()
        .saturating_add(1);
    let next_retry = backoff::next_retry_at(failures, now);

    tx.execute(
        "UPDATE feeds SET error_state = ?1, last_error_at = ?2, \
             consecutive_failures = ?3, next_retry = ?4 \
         WHERE id = ?5",
        params![message, now, failures, next_retry, feed_id.inner()],
    )?;
    tx.commit()?;
    Ok(())
}
