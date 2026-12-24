//! `metro export` command.
//!
//! ```text
//! metro export [feeds] [--format opml] [-o <file>]
//! ```
//!
//! Exports every feed subscription with its folder. This module maps the flags
//! and decides where the document goes; what it holds, and how a file is
//! replaced safely, is the job of `metro_core::interchange`.
//!
//! - **Scope and `--format`**: `feeds` and `opml` are the only values, and the
//!   defaults. They exist so that commands written today keep their meaning
//!   once there is something else to export.
//! - **Without `-o`**, stdout gets the document and nothing else, byte for
//!   byte. `--json` does not change it: that flag selects how Metro renders its
//!   own results, while the format of an export is the one of `--format`.
//! - **With `-o`**, the document goes to the file and stdout gets one line that
//!   says what the file holds, such as `Wrote subs.opml with 12 feeds and 3
//!   folders`. With `--json`, it is the object
//!   `{"feeds":12,"folders":3,"path":"subs.opml"}`. The folders are those of
//!   the document: feeds of `Unsorted` are written outside of any folder, and
//!   empty folders are left out, so neither is counted. In both forms, what is
//!   not Unicode in the path is shown as U+FFFD: failing would be wrong once
//!   the file is written.
//! - **Existing file**: replaced without asking, as with a shell redirection.
//!   The core refuses some targets, such as the database in use, and leaves the
//!   file as it was when anything fails
//!   (`metro_core::interchange::export_feeds_to_file`).
//!
//! # Exit codes
//!
//! | Situation                                                  | Exit |
//! |------------------------------------------------------------|------|
//! | exported (also: no feed, which gives an empty document)    | 0    |
//! | the file cannot be written, or the database cannot be read | 1    |
//! | unknown scope or format                                    | 2    |

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use metro_core::{
    MetroError,
    interchange::{self, ExportSummary},
};
use rusqlite::Connection;
use serde::Serialize;

use crate::output::{self, Output};

/// Arguments of `metro export`.
#[derive(Debug, Args)]
pub struct ExportArgs {
    /// What to export
    #[arg(value_enum, default_value_t = ExportScope::Feeds)]
    pub scope: ExportScope,
    /// Format of the document, which --json does not change
    #[arg(long, value_enum, ignore_case = true, default_value_t = ExportFormat::Opml)]
    pub format: ExportFormat,
    /// Write the document to this file, replacing it if it exists, instead of stdout
    #[arg(short = 'o', value_name = "FILE")]
    pub file: Option<PathBuf>,
}

/// What `metro export` can export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportScope {
    /// Feed subscriptions and their folders
    Feeds,
}

/// The formats `metro export` can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    /// OPML 2.0, which most feed readers can import
    Opml,
}

/// JSON object printed after writing a file.
#[derive(Debug, Serialize)]
struct WrittenFile {
    #[serde(flatten)]
    summary: ExportSummary,
    /// The path as given by the user. Characters that are not Unicode are
    /// replaced, as JSON cannot hold them.
    path: String,
}

/// Run `metro export`.
///
/// # Errors
///
/// [`MetroError::Generic`] if the database cannot be read or the document
/// cannot be written. An error on the file names its path, and leaves an
/// existing file as it was.
pub fn run_export(
    args: &ExportArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    // The only values so far. This stops compiling when one is added, so that
    // it cannot be accepted and then ignored.
    let (ExportScope::Feeds, ExportFormat::Opml) = (args.scope, args.format);

    let Some(path) = &args.file else {
        // In memory first, so that a database error leaves stdout empty.
        let mut document = Vec::new();
        interchange::export_feeds_opml(conn, &mut document)?;
        return output.document(&document);
    };
    let summary = interchange::export_feeds_to_file(conn, path)?;

    let written = WrittenFile {
        summary,
        path: path.display().to_string(),
    };
    output.outcome(&written, &written_message(&written))
}

/// The status line, e.g. `Wrote subs.opml with 12 feeds and 1 folder`.
fn written_message(written: &WrittenFile) -> String {
    let ExportSummary { feeds, folders } = written.summary;
    format!(
        "Wrote {} with {feeds} {} and {folders} {}",
        written.path,
        output::plural(feeds, "feed", "feeds"),
        output::plural(folders, "folder", "folders"),
    )
}

#[cfg(test)]
mod tests {
    use std::{iter, path::Path};

    use clap::{Parser, error::ErrorKind as ClapErrorKind};

    use super::*;
    use crate::{Cli, Commands};

    fn try_parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(iter::once("metro").chain(args.iter().copied()))
    }

    fn parse_export(args: &[&str]) -> ExportArgs {
        match try_parse(&[&["export"], args].concat()).unwrap().command {
            Some(Commands::Export(args)) => args,
            other => panic!("expected export, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_export_defaults() {
        let args = parse_export(&[]);
        assert_eq!(args.scope, ExportScope::Feeds);
        assert_eq!(args.format, ExportFormat::Opml);
        assert_eq!(args.file, None);
    }

    #[test]
    fn test_parse_export_flags() {
        for format in ["opml", "OPML"] {
            let args = parse_export(&["feeds", "--format", format, "-o", "subs.opml"]);
            assert_eq!(args.scope, ExportScope::Feeds);
            assert_eq!(args.format, ExportFormat::Opml);
            assert_eq!(args.file.as_deref(), Some(Path::new("subs.opml")));
        }
    }

    #[test]
    fn test_parse_export_usage_errors() {
        for (args, message) in [
            (&["export", "saved"][..], "'saved'"),
            (&["export", "all"][..], "'all'"),
            (&["export", "feeds", "feeds"][..], "'feeds'"),
            (&["export", "--format", "json"][..], "'json'"),
            (&["export", "--format", "newpipe"][..], "'newpipe'"),
            (&["export", "-o"][..], "-o <FILE>"),
            (&["export", "-o", ""][..], "-o <FILE>"),
        ] {
            let error = try_parse(args).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{args:?}");
            assert!(error.to_string().contains(message), "{args:?}: {error}");
        }
    }

    /// The help shows the flags, and no scope or format that is refused.
    #[test]
    fn test_export_help_describes_the_flags() {
        let error = try_parse(&["export", "--help"]).unwrap_err();
        assert_eq!(error.kind(), ClapErrorKind::DisplayHelp);
        assert_eq!(error.exit_code(), 0);
        let help = error.to_string();
        for text in [
            "OPML",
            "[SCOPE]",
            "[default: feeds]",
            "--format",
            "[default: opml]",
            "--json does not change",
            "-o <FILE>",
            "instead of stdout",
        ] {
            assert!(help.contains(text), "missing {text} in:\n{help}");
        }
        for text in ["saved", "json]", "json,"] {
            assert!(!help.contains(text), "unexpected {text} in:\n{help}");
        }
    }
}

/// Command tests against in-memory databases and temporary directories (no
/// test reaches the network).
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use std::{fs, path::Path};

    use metro_core::{
        feed_sync::{self, FeedFetcher, SubscribeOptions},
        http::client::{FetchResult, FetchStatus},
        interchange::{ImportFormat, ImportOptions},
        models::{FeedKind, FolderKind},
        parse::FeedMetadata,
        store::{feeds, folders},
        test_utils::{self, TempDir},
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::output::OutputFormat;

    /// (URL, title, folder) of the feeds of [`sample_conn`].
    const FEEDS: [(&str, &str, Option<&str>); 4] = [
        ("https://news.example.com/rss.xml", "Q&A <daily>", None),
        ("https://blog.example.com/atom.xml", "Café", Some("Tech")),
        (
            "https://notes.example.com/feed.json",
            "Notes",
            Some("R&D \"lab\""),
        ),
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "Channel",
            Some("Tech"),
        ),
    ];

    /// Every feed is reachable and empty. Its kind follows from the URL.
    struct MockFetcher;

    impl FeedFetcher for MockFetcher {
        fn fetch(
            &self,
            url: &str,
            _etag: Option<&str>,
            _last_modified: Option<&str>,
        ) -> Result<FetchResult, MetroError> {
            let kind = if url.ends_with("rss.xml") {
                FeedKind::Rss
            } else if url.ends_with("feed.json") {
                FeedKind::Json
            } else {
                FeedKind::Atom
            };
            Ok(FetchResult {
                status: FetchStatus::Modified,
                feed: Some(FeedMetadata {
                    kind,
                    title: Some("Remote title".to_string()),
                    site_url: None,
                }),
                entries: Vec::new(),
                etag: None,
                last_modified: None,
            })
        }
    }

    /// A database subscribed to [`FEEDS`], with an empty folder besides.
    fn sample_conn() -> Connection {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Empty", FolderKind::Feeds).unwrap();
        for (url, title, folder) in FEEDS {
            let folder = folder
                .map(|name| folders::create_folder(&mut conn, name, FolderKind::Feeds).unwrap());
            feed_sync::subscribe_feed(
                &mut conn,
                &MockFetcher,
                url,
                &SubscribeOptions {
                    title: Some(title),
                    folder_id: folder,
                    ..SubscribeOptions::default()
                },
            )
            .unwrap();
        }
        conn
    }

    /// (URL, title, kind, folder) of every subscription, sorted by URL.
    fn subscriptions(conn: &Connection) -> Vec<(String, String, FeedKind, String)> {
        let mut subscriptions: Vec<_> = feeds::list_feeds(conn, None)
            .unwrap()
            .iter()
            .map(|feed| {
                let info = feeds::get_feed_info(conn, feed.id()).unwrap();
                (info.url, info.title, info.kind, info.folder_name)
            })
            .collect();
        subscriptions.sort_by(|a, b| a.0.cmp(&b.0));
        subscriptions
    }

    /// Run `export` and return (stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        file: Option<&Path>,
    ) -> (String, Result<(), MetroError>) {
        let args = ExportArgs {
            scope: ExportScope::Feeds,
            format: ExportFormat::Opml,
            file: file.map(Path::to_path_buf),
        };
        let mut buf = Vec::new();
        let result = run_export(&args, conn, &mut Output::new(&mut buf, format));
        (String::from_utf8(buf).unwrap(), result)
    }

    /// The document without its date, the only part that changes from one
    /// export to the next.
    fn undated(document: &str) -> String {
        let (before, rest) = document.split_once("<dateCreated>").unwrap();
        let (_, after) = rest.split_once("</dateCreated>").unwrap();
        format!("{before}{after}")
    }

    /// What the core exports, undated.
    fn expected_document(conn: &mut Connection) -> String {
        let mut document = Vec::new();
        interchange::export_feeds_opml(conn, &mut document).unwrap();
        undated(&String::from_utf8(document).unwrap())
    }

    /// Export to `file`, which must fail, and return the error message.
    fn failure(file: &Path) -> String {
        let (out, result) = exec(&mut sample_conn(), OutputFormat::Tabular, Some(file));
        assert_eq!(out, "");
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 1, "{error}");
        let message = error.to_string();
        let path = file.display().to_string();
        assert!(message.contains(&path), "missing {path} in: {message}");
        message
    }

    #[test]
    fn test_stdout_gets_the_exact_document_in_every_format() {
        let mut conn = sample_conn();
        let expected = expected_document(&mut conn);
        assert!(expected.starts_with("<?xml"), "{expected}");
        assert!(expected.ends_with("</opml>\n"), "{expected}");

        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            let (out, result) = exec(&mut conn, format, None);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(undated(&out), expected, "{format:?}");
        }
    }

    /// `Unsorted` and the empty folder are not in the count of folders.
    #[test]
    fn test_file_gets_the_document_and_stdout_a_status_line() {
        let mut conn = sample_conn();
        let dir = TempDir::new();
        let file = dir.join("subs.opml");

        let (out, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            out,
            format!("Wrote {} with 4 feeds and 2 folders\n", file.display())
        );
        let document = fs::read_to_string(&file).unwrap();
        assert_eq!(undated(&document), expected_document(&mut conn));
        assert_eq!(dir.names(), ["subs.opml"]);
    }

    #[test]
    fn test_file_export_with_json_prints_one_object() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");

        let (out, result) = exec(&mut sample_conn(), OutputFormat::Json, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out.lines().count(), 1, "{out}");
        let value: Value = serde_json::from_str(out.trim_end()).unwrap();
        let path = file.display().to_string();
        assert_eq!(value, json!({ "feeds": 4, "folders": 2, "path": path }));
        assert!(fs::read_to_string(&file).unwrap().starts_with("<?xml"));
    }

    #[test]
    fn test_export_without_feeds_writes_an_empty_document() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let (out, result) = exec(
            &mut test_utils::test_conn(),
            OutputFormat::Tabular,
            Some(&file),
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(out.ends_with(" with 0 feeds and 0 folders\n"), "{out}");
        let bytes = fs::read(&file).unwrap();
        let parsed = interchange::parse_import(&bytes, ImportFormat::Opml).unwrap();
        assert_eq!(parsed.items.len(), 0);
    }

    #[test]
    fn test_status_line_uses_singular_nouns() {
        let written = WrittenFile {
            summary: ExportSummary {
                feeds: 1,
                folders: 1,
            },
            path: "subs.opml".to_string(),
        };
        assert_eq!(
            written_message(&written),
            "Wrote subs.opml with 1 feed and 1 folder"
        );
    }

    #[test]
    fn test_export_then_import_gives_the_same_subscriptions() {
        let mut source = sample_conn();
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let (_, result) = exec(&mut source, OutputFormat::Tabular, Some(&file));
        assert!(result.is_ok(), "{result:?}");

        let mut target = test_utils::test_conn();
        let bytes = fs::read(&file).unwrap();
        let format = interchange::detect_format(&bytes).unwrap();
        let parsed = interchange::parse_import(&bytes, format).unwrap();
        let options = ImportOptions::default();
        let report =
            interchange::import_feeds(&mut target, &MockFetcher, parsed, &options).unwrap();

        assert_eq!(report.added.len(), FEEDS.len());
        let imported = subscriptions(&target);
        assert_eq!(imported, subscriptions(&source));
        let kinds: Vec<FeedKind> = imported.iter().map(|feed| feed.2).collect();
        assert_eq!(
            kinds,
            [
                FeedKind::Atom,
                FeedKind::Rss,
                FeedKind::Json,
                FeedKind::Youtube
            ]
        );
    }

    /// The rules for the target are tested in the core.
    #[test]
    fn test_refused_target_is_an_error_without_output() {
        let dir = TempDir::new();
        let message = failure(dir.path());
        assert!(message.contains("cannot write"), "{message}");
    }
}
