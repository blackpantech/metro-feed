//! Types shared by the import parsers, the import engine, the export and the
//! frontends.
//!
//! A parser produces a [`ParsedImport`], the engine turns it into an
//! [`ImportReport`]. The report is serializable, so frontends can emit it as
//! is (`metro import --json`).
//!
//! An export goes the other way: the database is read into an [`ExportTree`],
//! which a writer turns into a document, and the caller gets an
//! [`ExportSummary`], serializable too.

use std::{str::FromStr, sync::mpsc::Sender};

use jiff::Timestamp;
use serde::Serialize;

use crate::{
    MetroError,
    models::{FeedId, FeedKind},
};

/// A file format subscriptions can be imported from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    /// OPML 1.0 or 2.0, the format most feed readers export.
    Opml,
    /// `NewPipe` subscription export (JSON).
    NewPipe,
    /// Google Takeout `subscriptions.csv` (`YouTube`).
    Takeout,
}

impl FromStr for ImportFormat {
    type Err = MetroError;

    /// Parse a format name, ignoring case.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Usage`] for an unknown name. The formats planned
    /// for saved items (`pocket`, `json`) get a message saying that they are
    /// not supported yet.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        const SUPPORTED: &str = "expected opml, newpipe or takeout";
        match name.to_lowercase().as_str() {
            "opml" => Ok(ImportFormat::Opml),
            "newpipe" => Ok(ImportFormat::NewPipe),
            "takeout" => Ok(ImportFormat::Takeout),
            planned @ ("pocket" | "json") => Err(MetroError::Usage(format!(
                "import format {planned:?} is not supported yet; {SUPPORTED}"
            ))),
            _ => Err(MetroError::Usage(format!(
                "unknown import format {name:?}; {SUPPORTED}"
            ))),
        }
    }
}

/// One subscription read from an import file, exactly as the file gives it.
///
/// The engine normalizes the URL and applies the title and folder rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItem {
    /// Feed URL.
    pub url: String,
    /// Title the subscription has in the file, if any.
    pub title: Option<String>,
    /// Name of the folder the file puts the subscription in, if any.
    pub folder: Option<String>,
}

/// An item that could not be imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemFailure {
    /// Where the item is in the file (such as a row number), when known. Only
    /// parsers know it.
    pub location: Option<String>,
    /// The item's URL as written in the file, when it has one.
    pub url: Option<String>,
    /// Why the item was not imported.
    pub reason: String,
}

/// What a parser read from an import file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedImport {
    /// The subscriptions, in file order.
    pub items: Vec<ImportItem>,
    /// The entries the parser had to reject. They end up in
    /// [`ImportReport::failed`].
    pub failures: Vec<ItemFailure>,
}

/// Options of [`import_feeds`](crate::interchange::import_feeds).
#[derive(Debug, Default, Clone, Copy)]
pub struct ImportOptions<'a> {
    /// Name of the feed folder receiving every item, whatever folder the file
    /// gives. It is created when missing.
    pub folder_override: Option<&'a str>,
    /// Fetch the feeds and compute the report, but write nothing.
    pub dry_run: bool,
    /// Optional channel receiving one [`ImportProgress`] per fetched feed.
    /// Progress is advisory: a dropped receiver never fails the import.
    pub progress: Option<&'a Sender<ImportProgress>>,
}

/// Progress of the fetch phase, sent each time a feed has been fetched
/// (successfully or not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportProgress {
    /// How many feeds have been fetched so far, including this one.
    pub completed: usize,
    /// Number of feeds to fetch. Duplicates and invalid items are not
    /// fetched, so this can be less than the number of items.
    pub total: usize,
}

/// A feed created by an import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddedFeed {
    /// ID of the new feed. In a dry run, the ID the import would give it now;
    /// no such feed exists afterwards.
    pub id: FeedId,
    /// Stored (normalized) feed URL.
    pub url: String,
    /// Stored title.
    pub title: String,
    /// Stored kind.
    pub kind: FeedKind,
    /// Name of the folder the feed was put in.
    pub folder: String,
    /// Number of entries stored with the feed.
    pub new_entries: usize,
}

/// An item that is already subscribed, or repeats an earlier item of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedItem {
    /// ID of the feed the item duplicates. As for [`AddedFeed::id`], a dry
    /// run may name a feed that only the real import would create.
    pub id: FeedId,
    /// The item's URL as written in the file, which may be another spelling
    /// of the feed's URL.
    pub url: String,
    /// Name of the folder that feed is in. It is not moved.
    pub folder: String,
}

/// Outcome of an import. Each list is in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// Feeds created by the import.
    pub added: Vec<AddedFeed>,
    /// Duplicates, left untouched.
    pub skipped: Vec<SkippedItem>,
    /// Items that were not imported: first those the parser rejected, then
    /// those the engine did.
    pub failed: Vec<ItemFailure>,
}

impl ImportReport {
    /// Total number of entries stored with the added feeds.
    #[must_use]
    pub fn new_entries(&self) -> usize {
        self.added.iter().map(|feed| feed.new_entries).sum()
    }

    /// Map the report to the import exit-code contract.
    ///
    /// - `Ok(())` (exit 0) when no item failed, including when there was
    ///   nothing to import.
    /// - [`MetroError::PartialSuccess`] (exit 5) when any item failed, even if
    ///   all did: the file itself was read and processed.
    ///
    /// # Errors
    ///
    /// Returns the error variant listed above.
    pub fn exit_status(&self) -> Result<(), MetroError> {
        if self.failed.is_empty() {
            return Ok(());
        }
        let failed = self.failed.len();
        let total = self.added.len() + self.skipped.len() + failed;
        Err(MetroError::PartialSuccess(format!(
            "{failed} of {total} items failed to import"
        )))
    }
}

/// The subscriptions to export, in the order they are written.
///
/// It holds everything a writer needs, including the date, so the same tree
/// always gives the same document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportTree {
    /// When the export was made.
    pub created: Timestamp,
    /// The feeds of the default folder. They are written outside of any
    /// folder, which is also how an import recognizes them.
    pub unsorted: Vec<ExportFeed>,
    /// The other folders, without the empty ones.
    pub folders: Vec<ExportFolder>,
}

/// A folder of an [`ExportTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFolder {
    /// The folder's name.
    pub name: String,
    /// Its feeds.
    pub feeds: Vec<ExportFeed>,
}

/// A feed of an [`ExportTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFeed {
    /// The feed's title.
    pub title: String,
    /// Feed URL.
    pub url: String,
    /// URL of the feed's site, when known.
    pub site_url: Option<String>,
}

/// What an export wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ExportSummary {
    /// Number of feeds, in any folder.
    pub feeds: usize,
    /// Number of folders in the document. `Unsorted` is not counted, since its
    /// feeds are written outside of any folder, and neither are empty folders,
    /// which are not exported.
    pub folders: usize,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn added(id: u64, new_entries: usize) -> AddedFeed {
        AddedFeed {
            id: FeedId(id),
            url: format!("https://feed{id}.example.com/rss"),
            title: "Feed".to_string(),
            kind: FeedKind::Rss,
            folder: "Tech".to_string(),
            new_entries,
        }
    }

    fn failure() -> ItemFailure {
        ItemFailure {
            location: Some("row 4".to_string()),
            url: None,
            reason: "no usable URL".to_string(),
        }
    }

    #[test]
    fn test_exit_status_without_failure_is_ok() {
        assert!(ImportReport::default().exit_status().is_ok());

        let report = ImportReport {
            added: vec![added(1, 2)],
            ..ImportReport::default()
        };
        assert!(report.exit_status().is_ok());
    }

    #[test]
    fn test_exit_status_with_some_failures_is_partial_success() {
        let report = ImportReport {
            added: vec![added(1, 2), added(2, 0)],
            skipped: Vec::new(),
            failed: vec![failure()],
        };

        let error = report.exit_status().unwrap_err();

        assert_eq!(error.exit_code(), 5);
        assert!(error.to_string().contains("1 of 3 items"), "{error}");
    }

    #[test]
    fn test_exit_status_with_only_failures_is_partial_success() {
        let report = ImportReport {
            failed: vec![failure(), failure()],
            ..ImportReport::default()
        };

        assert!(matches!(
            report.exit_status(),
            Err(MetroError::PartialSuccess(_))
        ));
    }

    #[test]
    fn test_new_entries_sums_added_feeds() {
        let report = ImportReport {
            added: vec![added(1, 2), added(2, 0), added(3, 5)],
            ..ImportReport::default()
        };

        assert_eq!(report.new_entries(), 7);
    }

    #[test]
    fn test_report_serializes_prefixed_ids() {
        let report = ImportReport {
            added: vec![added(12, 2)],
            skipped: vec![SkippedItem {
                id: FeedId(3),
                url: "https://example.com/rss".to_string(),
                folder: "News".to_string(),
            }],
            failed: vec![failure()],
        };

        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({
                "added": [{
                    "id": "f12",
                    "url": "https://feed12.example.com/rss",
                    "title": "Feed",
                    "kind": "rss",
                    "folder": "Tech",
                    "new_entries": 2
                }],
                "skipped": [{
                    "id": "f3",
                    "url": "https://example.com/rss",
                    "folder": "News"
                }],
                "failed": [{
                    "location": "row 4",
                    "url": null,
                    "reason": "no usable URL"
                }]
            })
        );
    }

    #[test]
    fn test_export_summary_serializes_its_counts() {
        let summary = ExportSummary {
            feeds: 12,
            folders: 3,
        };

        assert_eq!(
            serde_json::to_value(summary).unwrap(),
            json!({ "feeds": 12, "folders": 3 })
        );
    }

    #[test]
    fn test_import_format_from_str() {
        for (name, expected) in [
            ("opml", ImportFormat::Opml),
            ("OPML", ImportFormat::Opml),
            ("newpipe", ImportFormat::NewPipe),
            ("NewPipe", ImportFormat::NewPipe),
            ("takeout", ImportFormat::Takeout),
        ] {
            assert_eq!(name.parse::<ImportFormat>().unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn test_import_format_rejects_other_names() {
        for (name, expected) in [
            ("pocket", "not supported yet"),
            ("json", "not supported yet"),
            ("csv", "unknown import format"),
            ("", "unknown import format"),
        ] {
            let error = name.parse::<ImportFormat>().unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{name:?}");
            assert!(error.to_string().contains(expected), "{name:?}: {error}");
        }
    }
}
