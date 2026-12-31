//! `metro save` command.
//!
//! ```text
//! metro save <url|e-id> [--folder <name>] [--title <t>] [--cache] [--no-fetch]
//! ```
//!
//! Saves a link, or the link of an entry, with `metro_core::saving`, which has
//! the rules on titles, duplicates, requests and copies. An argument that is
//! the ID of an entry (`e12`) means that entry, and any other must be a URL.
//!
//! - `--folder` names a **saved** folder that exists. It is looked up before
//!   any request.
//! - `--cache` also keeps a copy of the article, and `--no-fetch` makes no
//!   request. They contradict each other, so [`check_save`] refuses the pair.
//!
//! The argument is taken as text and parsed here, not by `clap`, so that a bad
//! one is reported like every other argument that a `check` refuses.
//!
//! The network is injected ([`PageFetcher`], [`VideoTitles`]), so that tests do
//! not use it; [`run_save`] uses the real one.
//!
//! # Output
//!
//! A status line, for a new item and for a link that is already saved:
//!
//! ```text
//! Saved s88 "A post" (article, with a copy) in folder "Saved"
//! Already saved: s88 "A post" (article, unread, not archived) in folder "Later"; moved to "Later"
//! ```
//!
//! What was changed on an existing item follows the semicolon, if anything was.
//! Notes on lines of their own say why the title of a new item is missing, and
//! that `--cache` keeps nothing of a site that opens in the browser.
//!
//! With `--json`, it is one object in both cases ([`SaveRecord`]).
//!
//! # Exit codes
//!
//! The result is printed before the failure of a copy is returned.
//!
//! | Situation                                                         | Exit |
//! |-------------------------------------------------------------------|------|
//! | saved, or already saved (also: without its title)                 | 0    |
//! | the entry has no link, or one that is not a web address           | 1    |
//! | bad URL or ID, blank `--title` or `--folder`                      | 2    |
//! | `--cache` with `--no-fetch`                                       | 2    |
//! | unknown entry or saved folder                                     | 3    |
//! | saved, but the copy asked for could not be made                   | 5    |

use clap::Args;
use metro_core::{
    MetroError,
    http::{
        page::{HttpPages, PageFetcher},
        video_title::{HttpVideoTitles, VideoTitles},
    },
    models::{EntryId, Folder, FolderKind},
    saving::{self, CopyOutcome, Fetching, SaveOptions, SaveOutcome, SaveTarget},
    store::saved::SavedItemInfo,
};
use rusqlite::Connection;
use serde::Serialize;

use crate::{
    folder_flag,
    output::{self, Output},
};

/// Arguments of `metro save`.
#[derive(Debug, Args)]
pub struct SaveArgs {
    /// Link to save, or entry (e.g. e4031) whose link to save
    // Text rather than a parsed target: see the module documentation.
    #[arg(value_name = "URL|ENTRY_ID")]
    pub target: String,
    /// Saved folder to put the link in [default: Saved], or to move it to if it
    /// is already saved
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// Title to use instead of the one of the page; renames a link that is
    /// already saved
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Also keep a copy of the article, to read it offline
    #[arg(long)]
    pub cache: bool,
    /// Make no request: without --title, the title of a link is its URL
    #[arg(long)]
    pub no_fetch: bool,
}

impl SaveArgs {
    /// What to save: the entry whose ID was typed, or else a URL, right or
    /// wrong.
    fn target(&self) -> SaveTarget<'_> {
        self.target
            .parse()
            .map_or(SaveTarget::Url(&self.target), SaveTarget::Entry)
    }

    /// What the two flags allow to request.
    ///
    /// # Errors
    ///
    /// [`MetroError::Usage`] if both are given.
    fn fetching(&self) -> Result<Fetching, MetroError> {
        match (self.cache, self.no_fetch) {
            (true, true) => Err(MetroError::Usage(
                "--cache cannot be used with --no-fetch: a copy is made from the page".to_string(),
            )),
            (true, false) => Ok(Fetching::Copy),
            (false, true) => Ok(Fetching::Nothing),
            (false, false) => Ok(Fetching::Title),
        }
    }
}

/// JSON object printed by `metro save`: the item as it is now, with its
/// `folder_name` and whether it is `cached`, then what happened.
#[derive(Debug, Serialize)]
struct SaveRecord<'a> {
    /// The item, new or not.
    #[serde(flatten)]
    item: &'a SavedItemInfo,
    /// Whether the link was already saved.
    duplicate: bool,
    /// Whether the existing item was moved to another folder.
    moved: bool,
    /// Whether the existing item was given another title.
    renamed: bool,
    /// Why the copy asked for, or else the title of a new item, is missing.
    /// `null` when nothing is. A site that opens in the browser never has a
    /// copy, which is no error, so only a missing title is reported for it.
    fetch_error: Option<&'a str>,
}

/// Check the arguments of `metro save` without a database, so that a usage
/// error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for an argument that is neither a web address nor the
/// ID of an entry, a blank `--title` or `--folder`, or `--cache` with
/// `--no-fetch`.
pub fn check_save(args: &SaveArgs) -> Result<(), MetroError> {
    args.fetching()?;
    folder_flag::check(args.folder.as_deref())?;
    let target = args.target();
    // Without the title first, so that only a refused link gets the hint: the
    // core cannot know that it may be an ID that was mistyped, or one of
    // another kind.
    saving::validate_save_input(target, None).map_err(|error| {
        MetroError::Usage(format!(
            "{}; to save an entry, give its ID ({}<number>)",
            error.into_message(),
            EntryId::PREFIX
        ))
    })?;
    saving::validate_save_input(target, args.title.as_deref())
}

/// Run `metro save`, whose arguments passed [`check_save`], with the network.
///
/// # Errors
///
/// See the module's exit-code table. [`MetroError::Generic`] is also returned
/// for database failures, or if the result cannot be written.
pub fn run_save(
    args: &SaveArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let (pages, video_titles) = (HttpPages::default(), HttpVideoTitles::default());
    save(args, conn, output, &pages, &video_titles)
}

/// `save` with an injected network, so tests never use the real one.
fn save<P: PageFetcher, V: VideoTitles>(
    args: &SaveArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
    pages: &P,
    video_titles: &V,
) -> Result<(), MetroError> {
    let folder = folder_flag::find(conn, args.folder.as_deref(), FolderKind::Saved)?;
    let options = SaveOptions {
        title: args.title.as_deref(),
        folder_id: folder.as_ref().map(Folder::id),
        fetching: args.fetching()?,
    };
    let outcome = saving::save(conn, pages, video_titles, args.target(), options)?;
    render(output, &outcome)
}

/// Print the result, as the module documentation shows, then return the failure
/// of the copy, if it failed.
fn render(output: &mut Output<'_>, outcome: &SaveOutcome) -> Result<(), MetroError> {
    let fetch_error = outcome.fetch_error.as_deref();
    let record = SaveRecord {
        item: &outcome.item,
        duplicate: outcome.duplicate,
        moved: outcome.moved,
        renamed: outcome.renamed,
        fetch_error,
    };
    output.outcome(&record, &status_line(outcome))?;

    if outcome.copy == CopyOutcome::Failed {
        let reason = fetch_error.map_or_else(String::new, |reason| format!(": {reason}"));
        return Err(MetroError::PartialSuccess(format!(
            "{} is saved, but no copy was made{reason}",
            outcome.item.item.id
        )));
    }
    if let Some(reason) = fetch_error {
        output.note(&format!("Its title is missing: {reason}"))?;
    }
    if outcome.copy == CopyOutcome::BrowserOnly {
        output.note(
            "No copy was made: this site opens in the browser, so Metro keeps no text of it",
        )?;
    }
    Ok(())
}

/// The line that says what was saved, or what was already.
fn status_line(outcome: &SaveOutcome) -> String {
    let SavedItemInfo {
        item,
        folder_name,
        cached,
    } = &outcome.item;

    let mut state = vec![item.kind.as_str()];
    if outcome.duplicate {
        state.push(output::read_state(item.is_read));
        state.push(if item.is_archived {
            "archived"
        } else {
            "not archived"
        });
    }
    if *cached {
        state.push("with a copy");
    }
    let start = if outcome.duplicate {
        "Already saved:"
    } else {
        "Saved"
    };
    let mut line = format!(
        "{start} {} \"{}\" ({}) in folder \"{folder_name}\"",
        item.id,
        item.title,
        state.join(", ")
    );

    if outcome.duplicate {
        let changes: Vec<String> = [
            outcome.moved.then(|| format!("moved to \"{folder_name}\"")),
            outcome.renamed.then(|| "renamed".to_string()),
            (outcome.copy == CopyOutcome::Stored).then(|| "copy added".to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !changes.is_empty() {
            line.push_str("; ");
            line.push_str(&changes.join(", "));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commands, command_line};

    fn parse(args: &[&str]) -> SaveArgs {
        match command_line::try_parse(&[&["save"], args].concat())
            .unwrap()
            .command
        {
            Some(Commands::Save(args)) => args,
            other => panic!("expected save, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_flags() {
        let args = parse(&["https://example.com/post"]);
        assert_eq!(args.target(), SaveTarget::Url("https://example.com/post"));
        assert_eq!(args.folder, None);
        assert_eq!(args.title, None);

        let args = parse(&["e34", "--folder", "Later", "--title", "To read"]);
        assert_eq!(args.target(), SaveTarget::Entry(EntryId::new(34)));
        assert_eq!(args.folder.as_deref(), Some("Later"));
        assert_eq!(args.title.as_deref(), Some("To read"));

        for args in [&["save"][..], &["save", "e1", "e2"][..]] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_flags_say_what_may_be_requested() {
        for (flags, fetching) in [
            (&[][..], Fetching::Title),
            (&["--cache"][..], Fetching::Copy),
            (&["--no-fetch"][..], Fetching::Nothing),
        ] {
            let args = parse(&[&["e1"], flags].concat());
            assert_eq!(args.fetching().unwrap(), fetching, "{flags:?}");
        }
    }

    #[test]
    fn test_check_refuses_what_needs_no_database() {
        let url = "https://example.com/post";
        for (args, message) in [
            (&["ftp://example.com/x"][..], "only http and https"),
            (&["https://"][..], "no host"),
            (&["not a url"][..], "e<number>"),
            (&["12"][..], "e<number>"),
            (&["s88"][..], "e<number>"),
            (&["f12"][..], "e<number>"),
            (&[""][..], "e<number>"),
            (&["\u{1b}[2J\u{9b}"][..], "e<number>"),
            (&[url, "--title", " "][..], "title"),
            (&["e1", "--title", " "][..], "title"),
            (&[url, "--folder", " "][..], "name"),
            (&[url, "--cache", "--no-fetch"][..], "--no-fetch"),
            (&["e1", "--cache", "--no-fetch"][..], "--no-fetch"),
        ] {
            let error = check_save(&parse(args)).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{args:?}: {error:?}");
            let error = error.to_string();
            assert!(error.contains(message), "{args:?}: {error}");
            assert!(!error.contains(char::is_control), "{error:?}");
            // The hint on IDs is for a refused link, not for another argument.
            let about_the_link = args.len() == 1;
            assert_eq!(error.contains("e<number>"), about_the_link, "{error}");
        }
        for args in [
            &[url][..],
            &["e1"][..],
            &[url, "--cache", "--title", "T", "--folder", "Later"][..],
            &["e1", "--no-fetch"][..],
        ] {
            assert!(check_save(&parse(args)).is_ok(), "{args:?}");
        }
    }
}

/// Command tests against an in-memory database, with a mock network.
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{
        http::page::Page,
        models::SavedItemId,
        store::{
            entries::{self, ReadState},
            feeds, folders,
            saved::{self, ItemFilter, ItemSelection},
        },
        test_utils::{self, MockPages, MockVideoTitles},
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::{Commands, command_line, output::OutputFormat};

    const LINK: &str = "https://example.com/post";
    const VIDEO: &str = "https://youtu.be/abcdefghijk?t=120";
    const WIKIPEDIA: &str = "https://en.wikipedia.org/wiki/Currency";
    /// Title of the synthetic page of the reader tests.
    const PAGE_TITLE: &str = "Growing tomatoes on a night train";

    /// Whether the mock network answers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Network {
        /// Every page is the synthetic one of the reader tests, and every video
        /// is called "A video".
        Up,
        Down,
    }

    /// What `metro save` did.
    struct Run {
        out: String,
        result: Result<(), MetroError>,
        /// Number of pages and video titles that were asked for.
        requests: usize,
    }

    impl Run {
        fn code(&self) -> i32 {
            self.result
                .as_ref()
                .map_or_else(MetroError::exit_code, |()| 0)
        }
    }

    /// Run `metro save <args>`.
    fn exec(conn: &mut Connection, format: OutputFormat, network: Network, args: &[&str]) -> Run {
        let cli = command_line::try_parse(&[&["save"], args].concat()).unwrap();
        let Some(Commands::Save(args)) = cli.command else {
            panic!("expected save, got {cli:?}");
        };
        let offline = || MetroError::Network("no network in this test".to_string());
        let pages = MockPages::new(|url| match network {
            Network::Up => Ok(Page {
                final_url: url.to_string(),
                html: String::from_utf8(
                    test_utils::load_fixture("reading/blog-post.html").unwrap(),
                )
                .unwrap(),
            }),
            Network::Down => Err(offline()),
        });
        let titles = MockVideoTitles::new(|_| match network {
            Network::Up => Ok("A video".to_string()),
            Network::Down => Err(offline()),
        });
        let (out, result) =
            output::capture(format, |output| save(&args, conn, output, &pages, &titles));
        Run {
            out,
            result,
            requests: pages.urls().len() + titles.urls().len(),
        }
    }

    /// Run `metro save <args>` with the network up, for people: it must
    /// succeed.
    fn save_ok(conn: &mut Connection, args: &[&str]) -> String {
        let run = exec(conn, OutputFormat::Human, Network::Up, args);
        assert!(run.result.is_ok(), "{args:?}: {:?}", run.result);
        run.out
    }

    /// A database with the empty saved folder "Later", the empty feed folder
    /// "Tech", and the unread entry e1 "An entry" whose link is `link`.
    fn conn_with(link: &str) -> Connection {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        feeds::add_feed(&mut conn, "https://example.com/feed", None, None).unwrap();
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title) VALUES (1, 'g', ?1, 'An entry')",
            [link],
        )
        .unwrap();
        conn
    }

    fn items(conn: &Connection) -> Vec<SavedItemInfo> {
        saved::list_items(conn, &ItemFilter::default()).unwrap()
    }

    #[test]
    fn test_status_line_of_a_new_item() {
        for (args, line) in [
            (
                &[LINK][..],
                "Saved s1 \"Growing tomatoes on a night train\" (article) in folder \"Saved\"\n",
            ),
            (
                &[LINK, "--folder", "later", "--title", "To read"][..],
                "Saved s1 \"To read\" (article) in folder \"Later\"\n",
            ),
            (
                &[VIDEO][..],
                "Saved s1 \"A video\" (video) in folder \"Saved\"\n",
            ),
            (
                &["e1"][..],
                "Saved s1 \"An entry\" (article) in folder \"Saved\"\n",
            ),
            (
                &["e1", "--cache"][..],
                "Saved s1 \"An entry\" (article, with a copy) in folder \"Saved\"\n",
            ),
            (
                &[LINK, "--no-fetch"][..],
                "Saved s1 \"https://example.com/post\" (article) in folder \"Saved\"\n",
            ),
        ] {
            for format in [OutputFormat::Human, OutputFormat::Tabular] {
                let mut conn = conn_with(LINK);
                let run = exec(&mut conn, format, Network::Up, args);
                assert!(run.result.is_ok(), "{args:?}: {:?}", run.result);
                assert_eq!(run.out, line, "{args:?}");
                let item = items(&conn).remove(0);
                assert_eq!(item.cached, args.contains(&"--cache"), "{args:?}");
                let entry = entries::get_entry(&conn, EntryId::new(1)).unwrap();
                assert!(!entry.is_read(), "{args:?}");
            }
        }
    }

    #[test]
    fn test_missing_title_is_a_note_and_a_success() {
        let mut conn = conn_with(LINK);
        let run = exec(&mut conn, OutputFormat::Human, Network::Down, &[LINK]);
        assert_eq!(run.code(), 0);
        assert_eq!(
            run.out,
            "Saved s1 \"https://example.com/post\" (article) in folder \"Saved\"\n\
             Its title is missing: no network in this test\n"
        );
    }

    #[test]
    fn test_no_fetch_requests_nothing_and_misses_nothing() {
        let mut conn = conn_with(LINK);
        let args = [LINK, "--no-fetch"];
        let run = exec(&mut conn, OutputFormat::Human, Network::Down, &args);
        assert_eq!(run.code(), 0);
        assert_eq!(run.requests, 0);
        assert_eq!(run.out.lines().count(), 1, "{}", run.out);
    }

    /// For a new item and for one that exists, in text and in JSON.
    #[test]
    fn test_failed_copy_is_printed_then_exits_5() {
        for format in [OutputFormat::Human, OutputFormat::Json] {
            let mut conn = conn_with(LINK);
            for duplicate in [false, true] {
                let run = exec(&mut conn, format, Network::Down, &[LINK, "--cache"]);
                assert_eq!(run.code(), 5);
                assert_eq!(
                    run.result.unwrap_err().to_string(),
                    "Partial success: s1 is saved, but no copy was made: no network in this test"
                );
                assert_eq!(run.out.lines().count(), 1, "{}", run.out);
                assert!(run.out.contains("s1"), "{}", run.out);
                if format == OutputFormat::Json {
                    let value: Value = serde_json::from_str(&run.out).unwrap();
                    assert_eq!(value["duplicate"], duplicate);
                    assert_eq!(value["cached"], false);
                    assert_eq!(value["fetch_error"], "no network in this test");
                }
                assert_eq!(items(&conn).len(), 1);
            }
        }
    }

    #[test]
    fn test_copy_of_a_site_that_opens_in_the_browser_is_a_success() {
        for (link, title, kind) in [
            (VIDEO, "A video", "video"),
            (WIKIPEDIA, PAGE_TITLE, "article"),
        ] {
            let mut conn = conn_with(LINK);
            let out = save_ok(&mut conn, &[link, "--cache"]);
            assert_eq!(
                out,
                format!(
                    "Saved s1 \"{title}\" ({kind}) in folder \"Saved\"\n\
                     No copy was made: this site opens in the browser, so Metro keeps no text \
                     of it\n"
                )
            );
            assert!(!items(&conn)[0].cached);
        }
    }

    #[test]
    fn test_status_line_of_a_duplicate() {
        let duplicate = "https://EXAMPLE.com/post/?utm_source=rss#top";
        for (args, line) in [
            (
                &[duplicate][..],
                "Already saved: s1 \"First\" (article, unread, not archived) in folder \"Saved\"\n",
            ),
            // The item of an entry is found by its link.
            (
                &["e1"][..],
                "Already saved: s1 \"First\" (article, unread, not archived) in folder \"Saved\"\n",
            ),
            (
                &[LINK, "--folder", "later"][..],
                "Already saved: s1 \"First\" (article, unread, not archived) in folder \"Later\"; \
                 moved to \"Later\"\n",
            ),
            // Already there, already called that: nothing changed.
            (
                &[LINK, "--folder", "Saved", "--title", "First"][..],
                "Already saved: s1 \"First\" (article, unread, not archived) in folder \"Saved\"\n",
            ),
            (
                &[LINK, "--title", "To read"][..],
                "Already saved: s1 \"To read\" (article, unread, not archived) in folder \
                 \"Saved\"; renamed\n",
            ),
            (
                &[LINK, "--folder", "Later", "--title", "To read", "--cache"][..],
                "Already saved: s1 \"To read\" (article, unread, not archived, with a copy) in \
                 folder \"Later\"; moved to \"Later\", renamed, copy added\n",
            ),
        ] {
            let mut conn = conn_with(LINK);
            save_ok(&mut conn, &[LINK, "--title", "First"]);
            assert_eq!(save_ok(&mut conn, args), line, "{args:?}");
            assert_eq!(items(&conn).len(), 1, "{args:?}");
        }
    }

    #[test]
    fn test_status_line_gives_the_state_of_a_duplicate() {
        let mut conn = conn_with(LINK);
        save_ok(&mut conn, &[LINK, "--cache", "--title", "First"]);
        let ids = [SavedItemId::new(1)];
        saved::mark(&mut conn, ItemSelection::Ids(&ids), ReadState::Read).unwrap();
        saved::archive_items(&mut conn, &ids).unwrap();

        // The copy that exists is kept, and not said to be added.
        assert_eq!(
            save_ok(&mut conn, &[LINK, "--cache"]),
            "Already saved: s1 \"First\" (article, read, archived, with a copy) in folder \
             \"Saved\"\n"
        );
    }

    #[test]
    fn test_json_object_of_a_new_item_and_of_a_duplicate() {
        let mut conn = conn_with(LINK);
        for (args, network, expected) in [
            (
                &["e1"][..],
                Network::Up,
                json!({
                    "title": "An entry", "folder_id": "fo1", "folder_name": "Later",
                    "duplicate": false, "moved": false, "renamed": false,
                    "cached": false, "fetch_error": null,
                }),
            ),
            (
                &[LINK, "--title", "To read", "--cache"][..],
                Network::Up,
                json!({
                    "title": "To read", "folder_id": "fo1", "folder_name": "Later",
                    "duplicate": true, "moved": false, "renamed": true,
                    "cached": true, "fetch_error": null,
                }),
            ),
        ] {
            let args = [args, &["--folder", "Later"]].concat();
            let run = exec(&mut conn, OutputFormat::Json, network, &args);
            assert_eq!(run.code(), 0, "{args:?}");
            assert_eq!(run.out.lines().count(), 1, "{}", run.out);
            let mut value: Value = serde_json::from_str(&run.out).unwrap();
            assert!(value["saved_at"].take().is_u64(), "{}", run.out);
            let mut expected = expected;
            for (field, common) in [
                ("id", json!("s1")),
                ("url", json!(LINK)),
                ("kind", json!("article")),
                ("is_read", json!(false)),
                ("is_archived", json!(false)),
                ("saved_at", json!(null)),
                ("source_entry_id", json!("e1")),
            ] {
                expected[field] = common;
            }
            assert_eq!(value, expected);
        }

        let run = exec(&mut conn, OutputFormat::Json, Network::Down, &[WIKIPEDIA]);
        assert_eq!(run.code(), 0);
        assert_eq!(run.out.lines().count(), 1, "{}", run.out);
        let value: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(value["title"], WIKIPEDIA);
        assert_eq!(value["fetch_error"], "no network in this test");
    }

    /// The missing copy is not reported, but a missing title still is.
    #[test]
    fn test_json_object_of_a_site_that_opens_in_the_browser() {
        for (network, fetch_error) in [
            (Network::Up, json!(null)),
            (Network::Down, json!("no network in this test")),
        ] {
            let mut conn = conn_with(LINK);
            let run = exec(&mut conn, OutputFormat::Json, network, &[VIDEO, "--cache"]);
            assert_eq!(run.code(), 0, "{network:?}");
            assert_eq!(run.out.lines().count(), 1, "{}", run.out);
            let value: Value = serde_json::from_str(&run.out).unwrap();
            assert_eq!(value["cached"], false, "{network:?}");
            assert_eq!(value.get("fetch_error"), Some(&fetch_error), "{network:?}");
        }
    }

    #[test]
    fn test_json_object_of_a_moved_duplicate() {
        let mut conn = conn_with(LINK);
        save_ok(&mut conn, &[LINK]);
        let args = [LINK, "--folder", "Later"];
        let run = exec(&mut conn, OutputFormat::Json, Network::Up, &args);
        let value: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(value["moved"], true);
        assert_eq!(value["renamed"], false);
        assert_eq!(value["folder_name"], "Later");
    }

    #[test]
    fn test_failures_request_and_save_nothing() {
        for (link, args, code, message) in [
            (LINK, &[LINK, "--folder", "Missing"][..], 3, "Missing"),
            // A folder of feeds is not a saved folder.
            (LINK, &[LINK, "--folder", "Tech"][..], 3, "Tech"),
            (LINK, &["e999"][..], 3, "e999"),
            ("", &["e1"][..], 1, "entry e1 has no link"),
            ("file:///etc/passwd", &["e1"][..], 1, "e1"),
        ] {
            for format in [OutputFormat::Human, OutputFormat::Json] {
                let mut conn = conn_with(link);
                let run = exec(&mut conn, format, Network::Up, args);
                let error = run.result.unwrap_err();
                assert_eq!(error.exit_code(), code, "{args:?}: {error}");
                assert!(error.to_string().contains(message), "{args:?}: {error}");
                assert_eq!(run.out, "", "{args:?}");
                assert_eq!(run.requests, 0, "{args:?}");
                assert!(items(&conn).is_empty(), "{args:?}");
            }
        }
    }

    #[test]
    fn test_the_status_line_cannot_drive_the_terminal() {
        let mut conn = conn_with(LINK);
        conn.execute("UPDATE entries SET title = ?1", ["a\u{1b}[2J\nb\u{9b}"])
            .unwrap();
        let out = save_ok(&mut conn, &["e1"]);
        assert_eq!(out, "Saved s1 \"a [2J b \" (article) in folder \"Saved\"\n");
    }
}
