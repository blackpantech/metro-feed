//! `metro import` command.
//!
//! ```text
//! metro import <file> [--format auto|opml|newpipe|takeout] [--folder <name>] [--dry-run]
//! ```
//!
//! Subscribes to the feeds listed in a local file. This module reads the file
//! and renders the report; recognizing, parsing and importing are the job of
//! `metro_core::interchange`.
//!
//! - **File**: read whole into memory, as import files are small. It is read
//!   and parsed ([`read_import`]) before the database is opened and any
//!   request is made, so a bad file costs nothing and creates nothing.
//! - **`--format`**: `auto` recognizes the format by the content. A few valid
//!   files have nothing to recognize, such as a Takeout file with only a
//!   header or whose first channel id is damaged: they need the explicit
//!   format.
//! - **`--folder`**: puts every feed in that feed folder, whatever the file
//!   says. The folder is created if missing, unlike in `feeds add`: a
//!   migration should not need preparation. A saved folder of that name does
//!   not count. The core's rules on names are applied while the arguments are
//!   parsed, so a blank name is reported like any other bad flag.
//! - **`--dry-run`**: fetches the new feeds and prints the same report, but
//!   saves nothing.
//! - **Progress**: a `Fetching feeds: 10/50` line on stderr, under the same
//!   conditions as for `refresh`. It appears once the first feed is fetched,
//!   and not at all when there is nothing to fetch.
//!
//! # Output
//!
//! For people, one row per item that was not added, the skipped ones first:
//!
//! ```text
//! skipped  <url>  <id of the existing feed>  <its folder>
//! failed   <location in the file>  <url>  <reason>
//! ```
//!
//! A missing location or URL is shown as `-`. The summary follows, such as
//! `3 added, 1 skipped, 0 failed; 12 new entries`. Added feeds are only
//! counted, so a long import stays readable.
//!
//! **Note on quiet feeds.** Entries older than the retention window are not
//! stored, so a feed that has not published lately is added empty, which looks
//! like a failed import. When there are such feeds, a line after the summary
//! gives their number. It is a line of its own both on a terminal and in piped
//! output, exactly like the summary: scripts reading line by line can tell
//! both from the rows, which contain tabs. It does not affect the exit code.
//!
//! With `--json`, the output is the core's `ImportReport` as one object, and
//! there is no note: each added feed carries its `new_entries`.
//!
//! **Ids in a dry run.** The report of a dry run has the ids that the new
//! feeds would get, but no such feed exists afterwards. An item that repeats an
//! earlier new item of the file is skipped as a duplicate of such a feed, so
//! its row shows `-` instead of an id that cannot be used. Rows for feeds that
//! are already subscribed show their real id. The JSON report is not altered:
//! there, the id tells which added feed the item repeats.
//!
//! URLs, locations and reasons hold text from the file or from servers. They
//! are sanitized by the shared [`Output`], and errors by the caller that prints
//! them.
//!
//! # Exit codes
//!
//! The report is always printed before a failure of some items is returned.
//!
//! | Situation                                                   | Exit |
//! |-------------------------------------------------------------|------|
//! | every item was added or skipped (also: nothing to import)   | 0    |
//! | some items failed, unreachable feeds included, or all did   | 5    |
//! | the file does not exist                                     | 3    |
//! | the file cannot be read (a directory, no permission)        | 1    |
//! | the file is damaged, or is not in the given `--format`      | 1    |
//! | format not recognized or not supported, invalid `--folder`  | 2    |
//!
//! A dry run exits with the code the real import would.

use std::{
    collections::HashSet,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    str::FromStr,
};

use clap::Args;
use metro_core::{
    MetroError,
    feed_sync::FeedFetcher,
    http::client::Fetcher,
    interchange::{
        self, ImportFormat, ImportOptions, ImportProgress, ImportReport, ItemFailure, ParsedImport,
        SkippedItem,
    },
    models::FeedId,
    store::{folders, prune::DEFAULT_WINDOW_DAYS},
};
use rusqlite::Connection;

use crate::{
    output::{self, Output},
    progress::{self, Step},
};

/// Shown in place of a value that is missing.
const NO_VALUE: &str = "-";

/// Arguments of `metro import`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// File to import.
    // Explicit text: the backticks clippy's doc_markdown wants around
    // "NewPipe" would show in the help.
    #[arg(
        value_name = "FILE",
        help = "OPML file, NewPipe subscription export (JSON) or Google Takeout subscriptions.csv"
    )]
    pub file: PathBuf,
    /// Format of the file: auto (recognize it by its content), opml, newpipe or takeout
    #[arg(long, value_name = "FORMAT", default_value = "auto")]
    pub format: FormatChoice,
    /// Put every feed in this feed folder, created if missing, instead of the file's folders
    #[arg(long, value_name = "NAME", value_parser = parse_folder_name)]
    pub folder: Option<String>,
    /// Print the report without saving anything; makes as many requests as the real import
    #[arg(long)]
    pub dry_run: bool,
}

/// Check the value of `--folder` with the rules of the core.
///
/// # Errors
///
/// Only the message, as for [`FormatChoice`].
fn parse_folder_name(name: &str) -> Result<String, String> {
    folders::validated_name(name)
        .map(str::to_string)
        .map_err(MetroError::into_message)
}

/// Value of `--format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatChoice {
    /// Recognize the format by the content of the file.
    Auto,
    /// The format given by the user.
    Given(ImportFormat),
}

impl FromStr for FormatChoice {
    /// Only the message: clap introduces it and exits with the usage code.
    type Err = String;

    /// Parse `auto` or the name of an [`ImportFormat`], ignoring case.
    ///
    /// # Errors
    ///
    /// The message of [`ImportFormat`] for any other name.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto)
        } else {
            name.parse()
                .map(Self::Given)
                .map_err(MetroError::into_message)
        }
    }
}

/// Read and parse the file of `metro import`, in the given or detected format.
///
/// It needs no database, so that a bad file is reported before one is created.
///
/// # Errors
///
/// See the module's exit-code table: a file that cannot be read, is damaged, or
/// has no recognizable format.
pub fn read_import(args: &ImportArgs) -> Result<ParsedImport, MetroError> {
    let bytes = read_file(&args.file)?;
    let format = match args.format {
        FormatChoice::Auto => interchange::detect_format(&bytes)?,
        FormatChoice::Given(format) => format,
    };
    interchange::parse_import(&bytes, format)
}

/// Run `metro import` with the production HTTP fetcher, on the subscriptions
/// that [`read_import`] found in the file.
///
/// `progress` receives the progress line when set (the caller decides when
/// progress is appropriate: stderr is a terminal and `--json` is off).
///
/// # Errors
///
/// See the module's exit-code table. The report is written to `output` before
/// [`MetroError::PartialSuccess`] is returned.
pub fn run_import(
    args: &ImportArgs,
    parsed: ParsedImport,
    conn: &mut Connection,
    output: &mut Output<'_>,
    progress: Option<&mut (dyn Write + Send)>,
) -> Result<(), MetroError> {
    import(args, parsed, conn, output, &Fetcher::default(), progress)
}

/// `import` with an injected fetcher, so tests never reach the network.
fn import<F: FeedFetcher>(
    args: &ImportArgs,
    parsed: ParsedImport,
    conn: &mut Connection,
    output: &mut Output<'_>,
    fetcher: &F,
    progress: Option<&mut (dyn Write + Send)>,
) -> Result<(), MetroError> {
    let report = progress::run_with_line("Fetching feeds", progress, import_step, |events| {
        let options = ImportOptions {
            folder_override: args.folder.as_deref(),
            dry_run: args.dry_run,
            progress: events,
        };
        interchange::import_feeds(conn, fetcher, parsed, &options)
    })?;

    render_report(output, &report, args.dry_run)?;
    report.exit_status()
}

/// Read the whole import file.
///
/// # Errors
///
/// [`MetroError::NotFound`] if there is no such file, [`MetroError::Generic`]
/// if it cannot be read, a directory included. Both name the path.
fn read_file(path: &Path) -> Result<Vec<u8>, MetroError> {
    fs::read(path).map_err(|error| {
        let message = format!("cannot read {}: {error}", path.display());
        match error.kind() {
            ErrorKind::NotFound => MetroError::NotFound(message),
            _ => MetroError::Generic(message),
        }
    })
}

/// The numbers the progress line shows for an event of the core.
fn import_step(event: &ImportProgress) -> Step {
    Step {
        completed: event.completed,
        total: event.total,
    }
}

/// Write the import report: rows for the items that were not added, the
/// summary, then the note on added feeds without entries.
fn render_report(
    output: &mut Output<'_>,
    report: &ImportReport,
    dry_run: bool,
) -> Result<(), MetroError> {
    // The ids of the feeds that a dry run did not really create.
    let unusable_ids: HashSet<FeedId> = if dry_run {
        report.added.iter().map(|feed| feed.id).collect()
    } else {
        HashSet::new()
    };
    let rows: Vec<Vec<String>> = report
        .skipped
        .iter()
        .map(|item| skipped_row(item, &unusable_ids))
        .chain(report.failed.iter().map(failed_row))
        .collect();

    output.report(report, &rows, &summary_message(report))?;
    match quiet_feeds_note(report) {
        Some(note) => output.note(&note),
        None => Ok(()),
    }
}

/// Text columns of a duplicate: `skipped  url  id  folder`. An id listed in
/// `unusable_ids` is not shown.
fn skipped_row(item: &SkippedItem, unusable_ids: &HashSet<FeedId>) -> Vec<String> {
    let id = if unusable_ids.contains(&item.id) {
        NO_VALUE.to_string()
    } else {
        item.id.to_string()
    };
    ["skipped", &item.url, &id, &item.folder]
        .map(str::to_string)
        .to_vec()
}

/// Text columns of a failed item: `failed  location  url  reason`.
fn failed_row(item: &ItemFailure) -> Vec<String> {
    [
        "failed",
        item.location.as_deref().unwrap_or(NO_VALUE),
        item.url.as_deref().unwrap_or(NO_VALUE),
        &item.reason,
    ]
    .map(str::to_string)
    .to_vec()
}

/// The summary line, e.g. `3 added, 1 skipped, 0 failed; 12 new entries`.
fn summary_message(report: &ImportReport) -> String {
    let new_entries = report.new_entries();
    format!(
        "{} added, {} skipped, {} failed; {new_entries} new {}",
        report.added.len(),
        report.skipped.len(),
        report.failed.len(),
        output::plural(new_entries, "entry", "entries"),
    )
}

/// The note on the added feeds that stored no entry, e.g. `14 added feeds have
/// no entry from the last 30 days`; `None` when there is no such feed.
fn quiet_feeds_note(report: &ImportReport) -> Option<String> {
    let quiet = report
        .added
        .iter()
        .filter(|feed| feed.new_entries == 0)
        .count();
    (quiet > 0).then(|| {
        format!(
            "{quiet} added {} no entry from the last {DEFAULT_WINDOW_DAYS} days",
            output::plural(quiet, "feed has", "feeds have"),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::iter;

    use clap::{Parser, error::ErrorKind as ClapErrorKind};

    use super::*;
    use crate::{Cli, Commands};

    fn try_parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(iter::once("metro").chain(args.iter().copied()))
    }

    fn parse_import(args: &[&str]) -> ImportArgs {
        match try_parse(&[&["import"], args].concat()).unwrap().command {
            Some(Commands::Import(args)) => args,
            other => panic!("expected import, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_import_defaults() {
        let args = parse_import(&["subs.opml"]);
        assert_eq!(args.file, Path::new("subs.opml"));
        assert_eq!(args.format, FormatChoice::Auto);
        assert_eq!(args.folder, None);
        assert!(!args.dry_run);
    }

    #[test]
    fn test_parse_import_flags() {
        let args = parse_import(&[
            "subs.csv",
            "--format",
            "takeout",
            "--folder",
            "Videos",
            "--dry-run",
        ]);
        assert_eq!(args.format, FormatChoice::Given(ImportFormat::Takeout));
        assert_eq!(args.folder.as_deref(), Some("Videos"));
        assert!(args.dry_run);
    }

    #[test]
    fn test_parse_import_formats() {
        for (name, expected) in [
            ("auto", FormatChoice::Auto),
            ("AUTO", FormatChoice::Auto),
            ("opml", FormatChoice::Given(ImportFormat::Opml)),
            ("newpipe", FormatChoice::Given(ImportFormat::NewPipe)),
            ("takeout", FormatChoice::Given(ImportFormat::Takeout)),
        ] {
            let args = parse_import(&["subs", "--format", name]);
            assert_eq!(args.format, expected, "{name}");
        }
    }

    #[test]
    fn test_parse_import_usage_errors() {
        for (args, message) in [
            (&["import"][..], "<FILE>"),
            (&["import", "a", "b"][..], "'b'"),
            (
                &["import", "a", "--format", "pocket"][..],
                "not supported yet",
            ),
            (
                &["import", "a", "--format", "json"][..],
                "not supported yet",
            ),
            (
                &["import", "a", "--format", "csv"][..],
                "unknown import format",
            ),
            (
                &["import", "a", "--folder", " \t"][..],
                "'--folder <NAME>': folder name must not be empty",
            ),
        ] {
            let error = try_parse(args).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{args:?}");
            assert!(error.to_string().contains(message), "{args:?}: {error}");
            // Clap already says "error: invalid value".
            assert!(!error.to_string().contains("Usage error"), "{error}");
        }
    }

    #[test]
    fn test_import_help_describes_the_flags() {
        let error = try_parse(&["import", "--help"]).unwrap_err();
        assert_eq!(error.kind(), ClapErrorKind::DisplayHelp);
        assert_eq!(error.exit_code(), 0);
        let help = error.to_string();
        for text in [
            "<FILE>",
            "OPML file",
            "NewPipe",
            "Takeout",
            "--format",
            "opml, newpipe or takeout",
            "[default: auto]",
            "--folder",
            "--dry-run",
            "as many requests as the real import",
        ] {
            assert!(help.contains(text), "missing {text} in:\n{help}");
        }
    }
}

/// Command tests against an in-memory database with a mock fetcher (no test
/// reaches the network).
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use jiff::Timestamp;
    use metro_core::{
        http::client::{FetchResult, FetchStatus},
        models::{FeedKind, Folder, FolderKind},
        parse::{FeedMetadata, FetchedEntry},
        store::{feeds, folders},
        test_utils::{self, TempPath},
    };
    use serde_json::Value;

    use super::*;
    use crate::output::OutputFormat;

    const DAY: u64 = 24 * 60 * 60;

    /// The feeds of the `subscriptions.opml` fixture, in file order.
    const OPML_FEEDS: [&str; 5] = [
        "https://news.example.com/rss.xml",
        "https://qa.example.org/feed?format=atom&lang=en",
        "https://compilers.example.com/feed.xml",
        "https://cafe.example.net/atom.xml",
        "https://untitled.example.com/feed.json",
    ];

    /// Answer to a request for a URL.
    type Respond = fn(&str) -> Result<FetchResult, MetroError>;

    /// Fetcher answering from a function and counting the requests.
    struct MockFetcher {
        respond: Respond,
        calls: AtomicUsize,
    }

    impl MockFetcher {
        fn new(respond: Respond) -> Self {
            Self {
                respond,
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    impl FeedFetcher for MockFetcher {
        fn fetch(
            &self,
            url: &str,
            _etag: Option<&str>,
            _last_modified: Option<&str>,
        ) -> Result<FetchResult, MetroError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            (self.respond)(url)
        }
    }

    /// A feed with one entry per given age, in days.
    fn feed_with_ages(url: &str, ages: &[u64]) -> FetchResult {
        let now = u64::try_from(Timestamp::now().as_second()).unwrap();
        let entries = ages
            .iter()
            .map(|age| FetchedEntry {
                guid: format!("{url}#{age}"),
                url: Some(format!("{url}/{age}")),
                title: Some(format!("Entry {age}")),
                author: None,
                published: Some(now - age * DAY),
                summary: None,
                content: None,
            })
            .collect();
        FetchResult {
            status: FetchStatus::Modified,
            feed: Some(FeedMetadata {
                kind: FeedKind::Rss,
                title: Some("Remote title".to_string()),
                site_url: None,
            }),
            entries,
            etag: None,
            last_modified: None,
        }
    }

    /// Every feed is reachable and has two recent entries.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is that of `Respond`"
    )]
    fn all_recent(url: &str) -> Result<FetchResult, MetroError> {
        Ok(feed_with_ages(url, &[1, 2]))
    }

    /// The second feed of the fixture is unreachable.
    fn one_unreachable(url: &str) -> Result<FetchResult, MetroError> {
        if url == OPML_FEEDS[1] {
            Err(MetroError::Network("HTTP 500\u{1b}[31m".to_string()))
        } else {
            all_recent(url)
        }
    }

    /// Two feeds of the fixture only have old entries.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is that of `Respond`"
    )]
    fn two_quiet(url: &str) -> Result<FetchResult, MetroError> {
        let ages: &[u64] = if OPML_FEEDS[..2].contains(&url) {
            &[40, 400]
        } else {
            &[1, 40]
        };
        Ok(feed_with_ages(url, ages))
    }

    /// One feed of the fixture has no entry at all.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is that of `Respond`"
    )]
    fn one_quiet(url: &str) -> Result<FetchResult, MetroError> {
        let ages: &[u64] = if url == OPML_FEEDS[0] { &[] } else { &[1] };
        Ok(feed_with_ages(url, ages))
    }

    /// A temporary file holding `content`.
    fn temp_file(content: &str) -> TempPath {
        let file = TempPath::new();
        fs::write(file.path(), content).unwrap();
        file
    }

    fn args(file: &Path) -> ImportArgs {
        ImportArgs {
            file: file.to_path_buf(),
            format: FormatChoice::Auto,
            folder: None,
            dry_run: false,
        }
    }

    fn fixture(name: &str) -> ImportArgs {
        args(&test_utils::fixture_path(&format!("import/{name}")))
    }

    fn dry_run(args: ImportArgs) -> ImportArgs {
        ImportArgs {
            dry_run: true,
            ..args
        }
    }

    /// Run `import` and return (rendered stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        args: &ImportArgs,
        fetcher: &MockFetcher,
    ) -> (String, Result<(), MetroError>) {
        let mut buf = Vec::new();
        let result = read_import(args).and_then(|parsed| {
            let mut output = Output::new(&mut buf, format);
            import(args, parsed, conn, &mut output, fetcher, None)
        });
        (String::from_utf8(buf).unwrap(), result)
    }

    /// (folder, title, URL) of every subscription, sorted by folder and title.
    fn subscriptions(conn: &Connection) -> Vec<(String, String, String)> {
        feeds::list_feeds(conn, None)
            .unwrap()
            .iter()
            .map(|feed| {
                let info = feeds::get_feed_info(conn, feed.id()).unwrap();
                (info.folder_name, info.title, info.url)
            })
            .collect()
    }

    fn assert_nothing_written(conn: &Connection) {
        assert_eq!(subscriptions(conn), []);
        assert_eq!(folders::list_folders(conn, FolderKind::Feeds).unwrap(), []);
    }

    #[test]
    fn test_import_opml_creates_feeds_folders_and_entries() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(all_recent);

        let (out, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &fixture("subscriptions.opml"),
            &fetcher,
        );

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "5 added, 0 skipped, 0 failed; 10 new entries\n");
        assert_eq!(fetcher.calls(), 5);
        let subscriptions = subscriptions(&conn);
        for (folder, title, url) in [
            ("Unsorted", "Example News", OPML_FEEDS[0]),
            ("Tech", "Compilers Weekly", OPML_FEEDS[2]),
            ("Tech", "Remote title", OPML_FEEDS[4]),
        ] {
            let expected = (folder.to_string(), title.to_string(), url.to_string());
            assert!(subscriptions.contains(&expected), "{subscriptions:?}");
        }
        for feed in feeds::list_feeds(&conn, None).unwrap() {
            let info = feeds::get_feed_info(&conn, feed.id()).unwrap();
            assert_eq!(info.entry_count, 2, "{}", info.url);
        }
    }

    #[test]
    fn test_reimport_skips_everything_without_request() {
        let mut conn = test_utils::test_conn();
        let args = fixture("subscriptions.opml");
        let (_, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &args,
            &MockFetcher::new(all_recent),
        );
        assert!(result.is_ok(), "{result:?}");

        let fetcher = MockFetcher::new(all_recent);
        let (out, result) = exec(&mut conn, OutputFormat::Tabular, &args, &fetcher);

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fetcher.calls(), 0);
        assert_eq!(
            out,
            format!(
                "skipped\t{}\tf1\tUnsorted\n\
                 skipped\t{}\tf2\tUnsorted\n\
                 skipped\t{}\tf3\tTech\n\
                 skipped\t{}\tf4\tTech\n\
                 skipped\t{}\tf5\tTech\n\
                 0 added, 5 skipped, 0 failed; 0 new entries\n",
                OPML_FEEDS[0], OPML_FEEDS[1], OPML_FEEDS[2], OPML_FEEDS[3], OPML_FEEDS[4],
            )
        );
    }

    #[test]
    fn test_dry_run_prints_the_same_report_and_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(one_unreachable);
        let (dry, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &dry_run(fixture("subscriptions.opml")),
            &fetcher,
        );
        assert_eq!(result.unwrap_err().exit_code(), 5);
        assert_eq!(fetcher.calls(), 5);
        assert_nothing_written(&conn);

        let (real, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &fixture("subscriptions.opml"),
            &fetcher,
        );
        assert_eq!(result.unwrap_err().exit_code(), 5);
        assert_eq!(dry, real);
        assert_eq!(subscriptions(&conn).len(), 4);
    }

    /// The reason holds text from the server, whose control characters must
    /// not reach the terminal.
    #[test]
    fn test_unreachable_feed_is_reported_and_exits_5() {
        let mut conn = test_utils::test_conn();
        let (out, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &fixture("subscriptions.opml"),
            &MockFetcher::new(one_unreachable),
        );

        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 5);
        assert!(error.to_string().contains("1 of 5 items"), "{error}");
        assert_eq!(
            out,
            format!(
                "failed\t-\t{}\tNetwork error: HTTP 500 [31m\n\
                 4 added, 0 skipped, 1 failed; 8 new entries\n",
                OPML_FEEDS[1]
            )
        );
        assert_eq!(subscriptions(&conn).len(), 4);
    }

    #[test]
    fn test_invalid_items_are_reported_with_their_location() {
        let mut conn = test_utils::test_conn();
        let (out, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &fixture("newpipe.json"),
            &MockFetcher::new(all_recent),
        );

        assert_eq!(result.unwrap_err().exit_code(), 5);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "{out}");
        assert!(
            lines[0].starts_with(
                "failed\tsubscription 2\thttps://sounds.example.com/fixture-artist\t\
                 unsupported service 1"
            ),
            "{out}"
        );
        assert!(
            lines[1].starts_with(
                "failed\tsubscription 4\thttps://www.youtube.com/channel/UCtooShort\t"
            ),
            "{out}"
        );
        assert_eq!(lines[2], "3 added, 0 skipped, 2 failed; 6 new entries");
        assert_eq!(subscriptions(&conn).len(), 3);
    }

    #[test]
    fn test_takeout_is_detected_and_can_be_given() {
        for (name, format) in [
            ("takeout.csv", FormatChoice::Auto),
            ("takeout-fr.csv", FormatChoice::Auto),
            ("takeout.csv", FormatChoice::Given(ImportFormat::Takeout)),
        ] {
            let mut conn = test_utils::test_conn();
            let (out, result) = exec(
                &mut conn,
                OutputFormat::Tabular,
                &ImportArgs {
                    format,
                    ..fixture(name)
                },
                &MockFetcher::new(all_recent),
            );
            assert!(result.is_ok(), "{name}: {result:?}");
            assert_eq!(
                out, "3 added, 0 skipped, 0 failed; 6 new entries\n",
                "{name}"
            );
        }
    }

    #[test]
    fn test_human_output_aligns_the_rows_only() {
        let mut conn = test_utils::test_conn();
        feeds::add_feed(&mut conn, OPML_FEEDS[0], None, None).unwrap();
        let (out, result) = exec(
            &mut conn,
            OutputFormat::Human,
            &fixture("subscriptions.opml"),
            &MockFetcher::new(one_unreachable),
        );

        assert_eq!(result.unwrap_err().exit_code(), 5);
        assert_eq!(
            out,
            format!(
                "skipped  {}  f1{}  Unsorted\n\
                 failed   -{}  {}  Network error: HTTP 500 [31m\n\
                 3 added, 1 skipped, 1 failed; 6 new entries\n",
                OPML_FEEDS[0],
                " ".repeat(OPML_FEEDS[1].len() - "f1".len()),
                " ".repeat(OPML_FEEDS[0].len() - "-".len()),
                OPML_FEEDS[1],
            )
        );
    }

    #[test]
    fn test_json_output_is_one_report_object() {
        let mut conn = test_utils::test_conn();
        feeds::add_feed(&mut conn, OPML_FEEDS[0], None, None).unwrap();
        let (out, result) = exec(
            &mut conn,
            OutputFormat::Json,
            &fixture("subscriptions.opml"),
            &MockFetcher::new(one_unreachable),
        );

        assert_eq!(result.unwrap_err().exit_code(), 5);
        assert_eq!(out.lines().count(), 1, "{out}");
        let report: Value = serde_json::from_str(out.trim_end()).unwrap();
        let added = report["added"].as_array().unwrap();
        assert_eq!(added.len(), 3);
        assert_eq!(added[0]["id"], "f2");
        assert_eq!(added[0]["kind"], "rss");
        assert_eq!(added[0]["folder"], "Tech");
        assert_eq!(added[0]["new_entries"], 2);
        assert_eq!(report["skipped"][0]["id"], "f1");
        assert_eq!(report["skipped"][0]["folder"], "Unsorted");
        assert_eq!(report["failed"][0]["url"], OPML_FEEDS[1]);
        assert!(
            report["failed"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("HTTP 500"),
            "{out}"
        );
    }

    #[test]
    fn test_note_counts_added_feeds_without_recent_entries() {
        let cases: [(Respond, &str); 3] = [
            (
                two_quiet,
                "5 added, 0 skipped, 0 failed; 3 new entries\n\
                 2 added feeds have no entry from the last 30 days\n",
            ),
            (
                one_quiet,
                "5 added, 0 skipped, 0 failed; 4 new entries\n\
                 1 added feed has no entry from the last 30 days\n",
            ),
            (all_recent, "5 added, 0 skipped, 0 failed; 10 new entries\n"),
        ];
        let args = fixture("subscriptions.opml");
        for (respond, expected) in cases {
            for format in [OutputFormat::Human, OutputFormat::Tabular] {
                let mut conn = test_utils::test_conn();
                let fetcher = MockFetcher::new(respond);
                let dry_args = dry_run(fixture("subscriptions.opml"));
                let (out, result) = exec(&mut conn, format, &dry_args, &fetcher);
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(out, expected, "dry run, {format:?}");

                let (out, result) = exec(&mut conn, format, &args, &fetcher);
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(out, expected, "{format:?}");

                // The quiet feeds are now duplicates, not added feeds.
                let (out, _) = exec(&mut conn, format, &args, &fetcher);
                assert!(!out.contains("no entry"), "{out}");
            }
        }
    }

    #[test]
    fn test_note_is_absent_from_json() {
        let mut conn = test_utils::test_conn();
        let (out, result) = exec(
            &mut conn,
            OutputFormat::Json,
            &fixture("subscriptions.opml"),
            &MockFetcher::new(two_quiet),
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out.lines().count(), 1, "{out}");
        let report: Value = serde_json::from_str(out.trim_end()).unwrap();
        assert_eq!(report["added"][0]["new_entries"], 0);
    }

    #[test]
    fn test_dry_run_hides_the_ids_of_feeds_it_did_not_create() {
        let mut conn = test_utils::test_conn();
        let known = "https://known.example.com/rss";
        let new = "https://new.example.com/rss";
        feeds::add_feed(&mut conn, known, None, None).unwrap();
        let file = temp_file(&format!(
            "<opml version=\"2.0\"><body><outline xmlUrl=\"{new}\"/>\
             <outline xmlUrl=\"{new}\"/><outline xmlUrl=\"{known}\"/></body></opml>"
        ));
        let fetcher = MockFetcher::new(all_recent);
        let summary = "1 added, 2 skipped, 0 failed; 2 new entries";

        let dry_args = dry_run(args(file.path()));
        let (out, _) = exec(&mut conn, OutputFormat::Tabular, &dry_args, &fetcher);
        assert_eq!(
            out,
            format!("skipped\t{new}\t-\tUnsorted\nskipped\t{known}\tf1\tUnsorted\n{summary}\n")
        );

        // In JSON, the id links the repeated item to the added one.
        let (out, _) = exec(&mut conn, OutputFormat::Json, &dry_args, &fetcher);
        let report: Value = serde_json::from_str(out.trim_end()).unwrap();
        assert_eq!(report["skipped"][0]["id"], report["added"][0]["id"]);

        let (out, _) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &args(file.path()),
            &fetcher,
        );
        assert_eq!(
            out,
            format!("skipped\t{new}\tf2\tUnsorted\nskipped\t{known}\tf1\tUnsorted\n{summary}\n")
        );
    }

    #[test]
    fn test_folder_override_ignores_a_saved_folder() {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Reading", FolderKind::Saved).unwrap();
        let args = ImportArgs {
            folder: Some("Reading".to_string()),
            ..fixture("subscriptions.opml")
        };

        let (_, result) = exec(
            &mut conn,
            OutputFormat::Tabular,
            &args,
            &MockFetcher::new(all_recent),
        );

        assert!(result.is_ok(), "{result:?}");
        let feed_folders = folders::list_folders(&conn, FolderKind::Feeds).unwrap();
        let names: Vec<&str> = feed_folders.iter().map(Folder::name).collect();
        assert_eq!(names, ["Reading"]);
        assert_eq!(subscriptions(&conn).len(), 5);
    }

    /// No request is made and nothing is printed for errors about the command
    /// line or the file as a whole.
    #[test]
    fn test_errors_before_the_import_make_no_request() {
        let cases = [
            (fixture("no-such-file.opml"), 3, "no-such-file.opml"),
            (args(&test_utils::fixtures_dir()), 1, "test-fixtures"),
            (
                args(&test_utils::fixture_path("not-a-feed.html")),
                2,
                "--format",
            ),
            (
                ImportArgs {
                    format: FormatChoice::Given(ImportFormat::NewPipe),
                    ..fixture("subscriptions.opml")
                },
                1,
                "invalid JSON",
            ),
            (fixture("subscriptions-broken.opml"), 1, "invalid OPML"),
        ];
        for (args, exit_code, message) in cases {
            let mut conn = test_utils::test_conn();
            let fetcher = MockFetcher::new(all_recent);
            let (out, result) = exec(&mut conn, OutputFormat::Tabular, &args, &fetcher);
            let error = result.unwrap_err();
            assert_eq!(error.exit_code(), exit_code, "{args:?}: {error}");
            assert!(error.to_string().contains(message), "{args:?}: {error}");
            assert_eq!(out, "", "{args:?}");
            assert_eq!(fetcher.calls(), 0, "{args:?}");
            assert_nothing_written(&conn);
        }
    }

    #[test]
    fn test_text_from_the_file_is_sanitized() {
        let mut conn = test_utils::test_conn();
        let file = temp_file(
            r#"{"subscriptions": [
                {"service_id": 0, "url": "https://evil.example.com/\u001b[2J\ta\nb", "name": "A"}
            ]}"#,
        );
        for format in [OutputFormat::Human, OutputFormat::Tabular] {
            let (out, result) = exec(
                &mut conn,
                format,
                &args(file.path()),
                &MockFetcher::new(all_recent),
            );
            assert_eq!(result.unwrap_err().exit_code(), 5);
            assert_eq!(out.lines().count(), 2, "{out:?}");
            assert!(out.contains("https://evil.example.com/ [2J a b"), "{out:?}");
            assert!(!out.contains('\u{1b}'), "{out:?}");
        }
    }

    #[test]
    fn test_progress_goes_to_the_progress_sink_only() {
        let mut conn = test_utils::test_conn();
        let args = fixture("subscriptions.opml");
        let fetcher = MockFetcher::new(all_recent);

        let (mut out, mut progress) = (Vec::new(), Vec::new());
        let mut output = Output::new(&mut out, OutputFormat::Tabular);
        let parsed = read_import(&args).unwrap();
        import(
            &args,
            parsed,
            &mut conn,
            &mut output,
            &fetcher,
            Some(&mut progress),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "5 added, 0 skipped, 0 failed; 10 new entries\n"
        );
        assert_eq!(
            String::from_utf8(progress).unwrap(),
            "\rFetching feeds: 1/5\rFetching feeds: 2/5\rFetching feeds: 3/5\
             \rFetching feeds: 4/5\rFetching feeds: 5/5\n"
        );

        // Nothing to fetch the second time, so there is no line.
        let (mut out, mut progress) = (Vec::new(), Vec::new());
        let mut output = Output::new(&mut out, OutputFormat::Tabular);
        let parsed = read_import(&args).unwrap();
        import(
            &args,
            parsed,
            &mut conn,
            &mut output,
            &fetcher,
            Some(&mut progress),
        )
        .unwrap();
        assert_eq!(progress, b"");
    }
}
