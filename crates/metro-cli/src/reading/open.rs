//! `metro open` command.
//!
//! ```text
//! metro open <e-id|f-id|s-id> [--no-mark]
//! ```
//!
//! Opens the link of an entry, the site of a feed or the URL of a saved item in
//! the default browser with `metro_core::reading`. The prefix of the ID tells
//! which of them. Opening an entry or an item marks it read, unless `--no-mark`
//! is given. Opening a feed marks nothing, so `--no-mark` changes nothing there.
//!
//! The ID is taken as text and parsed by [`check_open`], not by `clap`, so that
//! a bad one is reported like every other argument that a `check` refuses: in
//! the same `metro: Usage error: …` form, and covered by the same tests.
//!
//! The browser is injected ([`Browser`]), so that tests never launch one;
//! [`run_open`] uses the one of the system.
//!
//! # Output
//!
//! One status line, such as `Opened e12 "Title" in the browser: <url>`. With
//! `--json`, it is the object `{"id":"e12","url":"…"}`. The URL is always
//! shown, because a launcher can report a success without showing anything.
//! `render` prints both, for every command that opens the browser.
//!
//! # Exit codes
//!
//! | Situation                                                        | Exit |
//! |------------------------------------------------------------------|------|
//! | the browser was launched                                         | 0    |
//! | no link, not a web link, or no browser (the error holds the URL) | 1    |
//! | bare number, or ID of another kind                               | 2    |
//! | unknown entry, feed or saved item                                | 3    |

use std::{fmt::Display, str::FromStr};

use clap::Args;
use metro_core::{
    MetroError,
    browser::{Browser, SystemBrowser},
    models::{EntryId, FeedId, SavedItemId},
    reading::{self, Marking, OpenedLink},
};
use rusqlite::Connection;
use serde::Serialize;

use super::id::ReadingId;
use crate::output::Output;

/// Arguments of `metro open`.
#[derive(Debug, Args)]
pub struct OpenArgs {
    /// Entry (e.g. e4031), feed (e.g. f12) or saved item (e.g. s88) to open
    // Text rather than an `OpenTarget`: see the module documentation.
    #[arg(value_name = "ENTRY_ID|FEED_ID|ITEM_ID")]
    pub id: String,
    /// Do not mark the entry or the saved item read
    #[arg(long)]
    pub no_mark: bool,
}

/// What `metro open` can open, told apart by the prefix of the ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenTarget {
    /// The link of an entry or of a saved item.
    Reading(ReadingId),
    /// The site of a feed.
    Feed(FeedId),
}

impl FromStr for OpenTarget {
    type Err = MetroError;

    /// Parse an ID of any of the accepted kinds.
    ///
    /// # Errors
    ///
    /// [`MetroError::Usage`] that names the accepted forms.
    fn from_str(id: &str) -> Result<Self, Self::Err> {
        id.parse()
            .map(Self::Reading)
            .or_else(|_| id.parse().map(Self::Feed))
            .map_err(|_| {
                MetroError::Usage(format!(
                    "invalid ID {id:?}: expected an entry ({}<number>), a feed ({}<number>) or \
                     a saved item ({}<number>)",
                    EntryId::PREFIX,
                    FeedId::PREFIX,
                    SavedItemId::PREFIX
                ))
            })
    }
}

/// JSON object printed when a link was opened.
#[derive(Debug, Serialize)]
struct OpenRecord<'a, I> {
    /// ID of what was opened.
    id: &'a I,
    /// The link as stored, from the feed or as it was saved. The browser
    /// receives the same URL, as the URL parser writes it.
    url: &'a str,
}

/// Check the arguments of `metro open` without a database, so that a usage
/// error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for an ID that is not of an entry, a feed or a saved
/// item.
pub fn check_open(args: &OpenArgs) -> Result<(), MetroError> {
    args.id.parse::<OpenTarget>().map(|_| ())
}

/// Run `metro open` with the default browser of the system.
///
/// # Errors
///
/// See the module's exit-code table. [`MetroError::Generic`] is also returned
/// for database failures, or if the result cannot be written.
pub fn run_open(
    args: &OpenArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    open(args, conn, output, &SystemBrowser)
}

/// `open` with an injected browser, so tests never launch a real one.
fn open<B: Browser>(
    args: &OpenArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
    browser: &B,
) -> Result<(), MetroError> {
    let marking = marking(args.no_mark);
    match args.id.parse()? {
        OpenTarget::Reading(id) => {
            let opened = match id {
                ReadingId::Entry(id) => reading::open_entry(conn, browser, id, marking),
                ReadingId::Item(id) => reading::open_saved_item(conn, browser, id, marking),
            }?;
            render(output, &id, &opened)
        }
        OpenTarget::Feed(id) => {
            let opened = reading::open_feed_site(conn, browser, id)?;
            render(output, &id, &opened)
        }
    }
}

/// What `--no-mark` asks for, in every command that has it.
pub(super) fn marking(no_mark: bool) -> Marking {
    if no_mark {
        Marking::LeaveUnchanged
    } else {
        Marking::MarkRead
    }
}

/// Print what was opened: a status line, or an object with `id` and `url`.
///
/// `id` is the ID of the entry, saved item or feed. The title and the link are
/// remote text, which the shared [`Output`] sanitizes.
///
/// # Errors
///
/// [`MetroError::Generic`] if the result cannot be written.
pub(super) fn render<I: Display + Serialize>(
    output: &mut Output<'_>,
    id: &I,
    opened: &OpenedLink,
) -> Result<(), MetroError> {
    let OpenedLink { title, url } = opened;
    let message = if title.is_empty() {
        format!("Opened {id} in the browser: {url}")
    } else {
        format!("Opened {id} \"{title}\" in the browser: {url}")
    };
    output.outcome(&OpenRecord { id, url }, &message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commands, command_line};

    fn parse(args: &[&str]) -> OpenArgs {
        match command_line::try_parse(&[&["open"], args].concat())
            .unwrap()
            .command
        {
            Some(Commands::Open(args)) => args,
            other => panic!("expected open, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_flags() {
        let args = parse(&["e12"]);
        assert_eq!(args.id, "e12");
        assert!(!args.no_mark);
        assert!(parse(&["e12", "--no-mark"]).no_mark);

        for args in [&["open"][..], &["open", "e12", "e13"][..]] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_the_prefix_tells_what_to_open() {
        for (id, target) in [
            (
                "e12",
                OpenTarget::Reading(ReadingId::Entry(EntryId::new(12))),
            ),
            (
                "s12",
                OpenTarget::Reading(ReadingId::Item(SavedItemId::new(12))),
            ),
            ("f12", OpenTarget::Feed(FeedId::new(12))),
        ] {
            assert_eq!(id.parse::<OpenTarget>().unwrap(), target);
        }
    }

    #[test]
    fn test_other_ids_are_usage_errors_that_name_the_forms() {
        for id in ["12", "fo3", "e", "fx", "sx", "E12", "", "\u{1b}[2J\u{9b}"] {
            let error = check_open(&parse(&[id])).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{id:?}: {error:?}");
            let message = error.to_string();
            for form in ["e<number>", "f<number>", "s<number>"] {
                assert!(message.contains(form), "{id:?}: {message}");
            }
            assert!(!message.contains(char::is_control), "{message:?}");
        }
        for id in ["e12", "f12", "s12"] {
            assert!(check_open(&parse(&[id])).is_ok(), "{id}");
        }
    }
}

/// Command tests against an in-memory database, with a mock browser.
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{
        models::FolderKind,
        store::{
            entries::{self, EntryFilter},
            feeds, folders,
            saved::{self, ItemFilter},
        },
        test_utils::{self, MockBrowser},
    };
    use rusqlite::params;
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        Commands, command_line,
        output::{self, OutputFormat},
    };

    const LINK: &str = "https://example.com/post?id=1#part";
    const SITE: &str = "https://example.com/";
    const VIDEO: &str = "https://youtu.be/abcdefghijk?t=120";

    /// Feed f1, whose site is [`SITE`], with one unread entry e1, and the unread
    /// saved item s1 "A video", whose URL is [`VIDEO`].
    fn conn_with_entry(url: &str, title: &str) -> Connection {
        let mut conn = test_utils::test_conn();
        let feed = feeds::add_feed(&mut conn, "https://example.com/feed", Some("Blog"), None)
            .unwrap()
            .id;
        conn.execute("UPDATE feeds SET site_url = ?1", [SITE])
            .unwrap();
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title) VALUES (?1, 'g', ?2, ?3)",
            params![feed.inner(), url, title],
        )
        .unwrap();
        let folder = folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        conn.execute(
            "INSERT INTO saved_items (url_key, url, title, kind, folder_id, saved_at) \
             VALUES ('video', ?1, 'A video', 'video', ?2, 1)",
            params![VIDEO, folder.inner()],
        )
        .unwrap();
        conn
    }

    /// Run `metro open <args>` and return (rendered stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        browser: &MockBrowser,
        args: &[&str],
    ) -> (String, Result<(), MetroError>) {
        let cli = command_line::try_parse(&[&["open"], args].concat()).unwrap();
        let Some(Commands::Open(args)) = cli.command else {
            panic!("expected open, got {cli:?}");
        };
        output::capture(format, |output| open(&args, conn, output, browser))
    }

    fn unread_count(conn: &Connection) -> usize {
        entries::list_feed_entries(conn, FeedId::new(1), &EntryFilter::default())
            .unwrap()
            .iter()
            .filter(|entry| !entry.is_read())
            .count()
    }

    fn item_is_read(conn: &Connection) -> bool {
        let items = saved::list_items(conn, &ItemFilter::default()).unwrap();
        items[0].item.is_read
    }

    #[test]
    fn test_open_a_saved_item() {
        for (args, marked) in [(&["s1"][..], true), (&["s1", "--no-mark"][..], false)] {
            let mut conn = conn_with_entry(LINK, "A post");
            let browser = MockBrowser::new();
            let (out, result) = exec(&mut conn, OutputFormat::Human, &browser, args);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(
                out,
                format!("Opened s1 \"A video\" in the browser: {VIDEO}\n")
            );
            // With its start time.
            assert_eq!(browser.urls(), [VIDEO]);
            assert_eq!(item_is_read(&conn), marked, "{args:?}");
            assert_eq!(unread_count(&conn), 1);
        }
    }

    #[test]
    fn test_open_an_entry() {
        for format in [OutputFormat::Human, OutputFormat::Tabular] {
            let mut conn = conn_with_entry(LINK, "A post");
            let browser = MockBrowser::new();
            let (out, result) = exec(&mut conn, format, &browser, &["e1"]);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(
                out,
                format!("Opened e1 \"A post\" in the browser: {LINK}\n")
            );
            assert_eq!(browser.urls(), [LINK]);
            assert_eq!(unread_count(&conn), 0);
        }
    }

    #[test]
    fn test_no_mark_leaves_the_entry_unread() {
        let mut conn = conn_with_entry(LINK, "A post");
        let browser = MockBrowser::new();
        let args = ["e1", "--no-mark"];
        let (_, result) = exec(&mut conn, OutputFormat::Human, &browser, &args);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(browser.urls(), [LINK]);
        assert_eq!(unread_count(&conn), 1);
    }

    #[test]
    fn test_open_a_feed_marks_nothing() {
        let mut conn = conn_with_entry(LINK, "A post");
        let browser = MockBrowser::new();
        let (out, result) = exec(&mut conn, OutputFormat::Human, &browser, &["f1"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, format!("Opened f1 \"Blog\" in the browser: {SITE}\n"));
        assert_eq!(browser.urls(), [SITE]);
        assert_eq!(unread_count(&conn), 1);
    }

    #[test]
    fn test_json_object_holds_the_id_and_the_url() {
        let mut conn = conn_with_entry(LINK, "A post");
        for (id, url) in [("e1", LINK), ("f1", SITE), ("s1", VIDEO)] {
            let browser = MockBrowser::new();
            let (out, result) = exec(&mut conn, OutputFormat::Json, &browser, &[id]);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(out.lines().count(), 1, "{out}");
            let value: Value = serde_json::from_str(out.trim_end()).unwrap();
            assert_eq!(value, json!({"id": id, "url": url}));
        }
    }

    #[test]
    fn test_the_status_line_of_an_entry_without_a_title() {
        let mut conn = conn_with_entry(LINK, "");
        let (out, result) = exec(&mut conn, OutputFormat::Human, &MockBrowser::new(), &["e1"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, format!("Opened e1 in the browser: {LINK}\n"));
    }

    #[test]
    fn test_the_status_line_cannot_drive_the_terminal() {
        let mut conn = conn_with_entry("https://example.com/\u{1b}[2J\u{9b}", "a\u{1b}[2J\nb");
        for format in [OutputFormat::Human, OutputFormat::Tabular] {
            let (out, result) = exec(&mut conn, format, &MockBrowser::new(), &["e1"]);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(
                out,
                "Opened e1 \"a [2J b\" in the browser: https://example.com/ [2J \n"
            );
        }
    }

    #[test]
    fn test_failures_print_nothing_and_leave_the_entry_unread() {
        let (web, none, file) = (LINK, "", "file:///etc/passwd");
        for (link, browser, id, code, message) in [
            (web, MockBrowser::missing(), "e1", 1, LINK),
            (web, MockBrowser::missing(), "f1", 1, SITE),
            (web, MockBrowser::missing(), "s1", 1, VIDEO),
            (none, MockBrowser::new(), "e1", 1, "entry e1 has no link"),
            (file, MockBrowser::new(), "e1", 1, "only http and https"),
            (web, MockBrowser::new(), "e999", 3, "e999"),
            (web, MockBrowser::new(), "f999", 3, "f999"),
            (web, MockBrowser::new(), "s999", 3, "s999"),
            (web, MockBrowser::new(), "12", 2, "e<number>"),
            (web, MockBrowser::new(), "fo3", 2, "f<number>"),
        ] {
            for format in [OutputFormat::Human, OutputFormat::Json] {
                let mut conn = conn_with_entry(link, "A post");
                let (out, result) = exec(&mut conn, format, &browser, &[id]);
                let error = result.unwrap_err();
                assert_eq!(error.exit_code(), code, "{link:?} {id}: {error}");
                assert!(error.to_string().contains(message), "{id}: {error}");
                assert_eq!(out, "", "{link:?} {id}");
                assert_eq!(unread_count(&conn), 1, "{link:?} {id}");
                assert!(!item_is_read(&conn), "{link:?} {id}");
            }
        }
    }
}
