//! Builders for what a fetch returns.

use std::sync::OnceLock;

use jiff::Timestamp;

use crate::{
    http::client::{FetchResult, FetchStatus},
    models::FeedKind,
    parse::{FeedMetadata, FetchedEntry},
};

/// A publication date (Unix seconds) one day before the first call, stable
/// for the whole test process.
///
/// Fixture entries must stay inside the pruning window, otherwise the
/// post-refresh prune would delete them; a fixed calendar date would expire
/// as the real clock advances. Being computed once keeps content hashes of
/// guidless fixture entries identical across calls.
///
/// # Panics
///
/// If the system clock is set before 1970.
#[must_use]
pub fn recent_published() -> u64 {
    static PUBLISHED: OnceLock<u64> = OnceLock::new();
    *PUBLISHED.get_or_init(|| u64::try_from(Timestamp::now().as_second() - 86_400).unwrap())
}

/// A fetched entry with a guid and optional URL, published recently (see
/// [`recent_published`]).
#[must_use]
pub fn entry(guid: &str, url: Option<&str>) -> FetchedEntry {
    FetchedEntry {
        guid: guid.to_string(),
        url: url.map(str::to_string),
        title: Some(format!("Entry {guid}")),
        author: None,
        published: Some(recent_published()),
        summary: None,
        content: None,
    }
}

/// A `200` result with the given metadata and entries, and no validators.
#[must_use]
pub fn modified(
    kind: FeedKind,
    title: Option<&str>,
    site_url: Option<&str>,
    entries: Vec<FetchedEntry>,
) -> FetchResult {
    FetchResult {
        status: FetchStatus::Modified,
        feed: Some(FeedMetadata {
            kind,
            title: title.map(str::to_string),
            site_url: site_url.map(str::to_string),
        }),
        entries,
        etag: None,
        last_modified: None,
    }
}

/// A `304` result carrying no validators.
#[must_use]
pub fn not_modified() -> FetchResult {
    FetchResult {
        status: FetchStatus::NotModified,
        feed: None,
        entries: Vec::new(),
        etag: None,
        last_modified: None,
    }
}

/// An Atom `200` result titled "Atom Blog" with two entries and validators.
#[must_use]
pub fn atom_result() -> FetchResult {
    let mut result = modified(
        FeedKind::Atom,
        Some("Atom Blog"),
        Some("https://atom.example.com/"),
        vec![
            entry("urn:uuid:entry-1", Some("https://atom.example.com/1")),
            entry("urn:uuid:entry-2", Some("https://atom.example.com/2")),
        ],
    );
    result.etag = Some("\"atom-v1\"".to_string());
    result.last_modified = Some("Fri, 02 Jan 2026 00:00:00 GMT".to_string());
    result
}
