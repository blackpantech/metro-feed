//! `metro read` command.
//!
//! ```text
//! metro read <e-id|s-id> [--refresh] [--raw] [--width <n>] [--no-mark]
//! ```
//!
//! Prints the article of an entry or of a saved item with
//! `metro_core::reading`, which finds the text (in its copy, in its page, or
//! else in the feed of the entry) and marks what was read, unless `--no-mark`
//! is given. What is on a site that always opens in the browser is opened there
//! instead. `terminal` has the rules on the width of the text.
//!
//! `--refresh` asks for the page although there is a copy, which it replaces.
//! `--raw` asks for the whole page, and neither uses nor changes the copy, so
//! [`check_read`] refuses the two together.
//!
//! The network and the browser are injected ([`PageFetcher`], [`Browser`]), so
//! that tests use neither; [`run_read`] uses the real ones.
//!
//! # Output
//!
//! A header, the text, then the address of each numbered link:
//!
//! ```text
//! Title   Growing tomatoes on a night train
//! Feed    The Rolling Garden
//! Author  Odile Fixture
//! Date    2026-01-02T00:00:00Z
//! URL     https://garden.example/tomatoes
//!
//! Last spring I put six tomato plants in the [luggage rack][1] of a sleeping
//! car, and asked the conductor to water them.
//!
//! [1] https://garden.example/rack
//! ```
//!
//! What is not known has no line in the header, and a saved item has neither a
//! feed nor a date of publication. When the text comes from a copy, the line
//! `Copy` gives the date on which it was made. A note between the header and the
//! text says why the page was not used, when the text comes from the feed or
//! when a refresh failed.
//!
//! With `--json`, it is one object ([`ArticleRecord`]). When the browser was
//! opened, the output is that of `metro open`, in both forms.
//!
//! # Exit codes
//!
//! | Situation                                                          | Exit |
//! |--------------------------------------------------------------------|------|
//! | article printed, whatever its source, or browser launched          | 0    |
//! | no text: no article in the page, or no web link; or no browser     | 1    |
//! | `--width` below the minimum, `--raw` with `--refresh`              | 2    |
//! | ID that is neither of an entry nor of a saved item                 | 2    |
//! | unknown entry or saved item                                        | 3    |
//! | page that cannot be downloaded, no copy, and no text in the feed   | 4    |

use std::borrow::Cow;

use clap::Args;
use metro_core::{
    MetroError,
    browser::{Browser, SystemBrowser},
    http::page::{HttpPages, PageFetcher},
    reading::{self, Article, ReadOptions, ReadOutcome, TextSource},
};
use rusqlite::Connection;
use serde::Serialize;

use super::{id::ReadingId, open};
use crate::{
    output::{self, Output},
    terminal,
};

/// Arguments of `metro read`.
#[derive(Debug, Args)]
pub struct ReadArgs {
    /// Entry (e.g. e4031) or saved item (e.g. s88) to read
    #[arg(value_name = "ENTRY_ID|ITEM_ID")]
    pub id: ReadingId,
    /// Download the page again and replace the copy, if there is one. Beware: a
    /// page that now shows a paywall instead of its article can replace a good
    /// copy
    #[arg(long)]
    pub refresh: bool,
    /// Print the whole page, not only its article
    #[arg(long)]
    pub raw: bool,
    /// Columns of the text, at least 20 [default: those of the terminal, up to
    /// 100, or 80 when piped]
    #[arg(long, value_name = "N")]
    pub width: Option<usize>,
    /// Do not mark the entry or the saved item read
    #[arg(long)]
    pub no_mark: bool,
}

/// JSON object printed by `metro read`.
#[derive(Debug, Serialize)]
struct ArticleRecord<'a> {
    /// The entry or the saved item.
    id: ReadingId,
    /// Title of the article. Empty when there is none, as in the entries of
    /// `metro view --json`; the same goes for `url`.
    title: &'a str,
    /// The link of the entry, as published, or of the item, as saved.
    url: &'a str,
    /// Title of the feed of the entry. `null` for a saved item.
    feed_title: Option<&'a str>,
    /// Who wrote the article, if known.
    author: Option<&'a str>,
    /// When the entry was published (Unix seconds), if known. `null` for a
    /// saved item.
    published: Option<u64>,
    /// Where the text comes from: `page`, `copy` or `feed`.
    source: &'static str,
    /// When the copy was made (Unix seconds), if the text comes from one.
    copied_at: Option<u64>,
    /// Why the page was not used, when the text comes from the feed or when a
    /// refresh failed.
    fallback_reason: Option<&'a str>,
    /// The text, with its line breaks.
    text: &'a str,
    /// The address of each numbered link of the text: the first is that of
    /// `[1]`.
    links: &'a [String],
}

/// Check the arguments of `metro read` without a database, so that a usage
/// error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for a `--width` that is too small, or `--raw` with
/// `--refresh`.
pub fn check_read(args: &ReadArgs) -> Result<(), MetroError> {
    if args.raw && args.refresh {
        return Err(MetroError::Usage(
            "--refresh cannot be used with --raw, which neither uses nor changes the copy"
                .to_string(),
        ));
    }
    terminal::check_width(args.width)
}

/// Run `metro read`, whose arguments passed [`check_read`], with the network
/// and the default browser of the system.
///
/// # Errors
///
/// See the module's exit-code table. [`MetroError::Generic`] is also returned
/// for database failures, or if the result cannot be written.
pub fn run_read(
    args: &ReadArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    read(args, conn, output, &HttpPages::default(), &SystemBrowser)
}

/// `read` with injected pages and browser, so tests never use the real ones.
fn read<P: PageFetcher, B: Browser>(
    args: &ReadArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
    pages: &P,
    browser: &B,
) -> Result<(), MetroError> {
    let options = ReadOptions {
        raw: args.raw,
        refresh: args.refresh,
        width: terminal::text_width(args.width),
        marking: open::marking(args.no_mark),
    };
    let outcome = match args.id {
        ReadingId::Entry(id) => reading::read_entry(conn, pages, browser, id, options),
        ReadingId::Item(id) => reading::read_saved_item(conn, pages, browser, id, options),
    }?;
    match outcome {
        ReadOutcome::Article(article) => render(output, args.id, &article),
        ReadOutcome::Opened(opened) => open::render(output, &args.id, &opened),
    }
}

/// Print an article, as the module documentation shows.
fn render(output: &mut Output<'_>, id: ReadingId, article: &Article) -> Result<(), MetroError> {
    let (source, copied_at, fallback_reason) = match &article.source {
        TextSource::Page => ("page", None, None),
        TextSource::Copy { fetched_at, reason } => ("copy", Some(*fetched_at), reason.as_deref()),
        TextSource::Feed { reason } => ("feed", None, Some(reason.as_str())),
    };
    let record = ArticleRecord {
        id,
        title: &article.title,
        url: &article.url,
        feed_title: article.feed_title.as_deref(),
        author: article.author.as_deref(),
        published: article.published,
        source,
        copied_at,
        fallback_reason,
        text: &article.text,
        links: &article.links,
    };

    // With `--json`, this prints the record, and the rest prints nothing.
    output.details(&record, &header(article, copied_at))?;
    if let Some(reason) = fallback_reason {
        let origin = if copied_at.is_some() {
            "the copy"
        } else {
            "the feed"
        };
        output.text("")?;
        output.note(&format!(
            "This text comes from {origin}, not from the page: {reason}"
        ))?;
    }
    output.text("")?;
    output.text(&article.text)?;
    if !article.links.is_empty() {
        output.text("")?;
    }
    for (number, link) in (1..).zip(&article.links) {
        output.note(&format!("[{number}] {link}"))?;
    }
    Ok(())
}

/// The labelled lines above the text, without those that are not known.
/// `copied_at` is the date of the copy, if the text comes from one.
fn header(article: &Article, copied_at: Option<u64>) -> Vec<(&'static str, Cow<'_, str>)> {
    let feed = article.feed_title.as_deref().unwrap_or_default();
    let author = article.author.as_deref().unwrap_or_default();
    let date = article.published.map(output::format_timestamp);
    let copied = copied_at.map(output::format_timestamp);
    let mut header = vec![
        ("Title", Cow::Borrowed(article.title.as_str())),
        ("Feed", Cow::Borrowed(feed)),
        ("Author", Cow::Borrowed(author)),
        ("Date", Cow::Owned(date.unwrap_or_default())),
        ("URL", Cow::Borrowed(article.url.as_str())),
        ("Copy", Cow::Owned(copied.unwrap_or_default())),
    ];
    header.retain(|(_, value)| !value.is_empty());
    header
}

#[cfg(test)]
mod tests {
    use metro_core::models::{EntryId, SavedItemId};

    use super::*;
    use crate::{Commands, command_line};

    fn parse(args: &[&str]) -> ReadArgs {
        match command_line::try_parse(&[&["read"], args].concat())
            .unwrap()
            .command
        {
            Some(Commands::Read(args)) => args,
            other => panic!("expected read, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_flags() {
        let args = parse(&["e12"]);
        assert_eq!(args.id, ReadingId::Entry(EntryId::new(12)));
        assert_eq!(args.width, None);
        assert!(!args.raw);
        assert!(!args.refresh);
        assert!(!args.no_mark);

        let args = parse(&["e12", "--raw", "--width", "60", "--no-mark"]);
        assert_eq!(args.width, Some(60));
        assert!(args.raw);
        assert!(args.no_mark);

        let args = parse(&["s88", "--refresh"]);
        assert_eq!(args.id, ReadingId::Item(SavedItemId::new(88)));
        assert!(args.refresh);
    }

    #[test]
    fn test_parse_usage_errors() {
        for args in [
            &["read"][..],
            &["read", "12"][..],
            &["read", "f12"][..],
            &["read", "e12", "e13"][..],
            &["read", "e12", "--width", "wide"][..],
            &["read", "e12", "--width", "-1"][..],
        ] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_narrow_widths_are_usage_errors() {
        for width in ["0", "10", "19"] {
            let error = check_read(&parse(&["e12", "--width", width])).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{width}: {error}");
        }
        assert!(check_read(&parse(&["e12", "--width", "20"])).is_ok());
        assert!(check_read(&parse(&["e12"])).is_ok());
    }

    #[test]
    fn test_refresh_and_raw_are_a_usage_error_together() {
        for id in ["e12", "s88"] {
            let error = check_read(&parse(&[id, "--raw", "--refresh"])).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{error}");
            assert!(error.to_string().contains("--raw"), "{error}");
            for flag in ["--raw", "--refresh"] {
                assert!(check_read(&parse(&[id, flag])).is_ok(), "{id} {flag}");
            }
        }
    }

    /// A copy can be lost to a paywall page, which cannot be told in general.
    #[test]
    fn test_help_of_refresh_warns_about_paywalls() {
        let help = command_line::try_parse(&["read", "--help"])
            .unwrap_err()
            .to_string();
        assert!(help.contains("paywall"), "{help}");
    }
}

/// Command tests against an in-memory database, with mock pages and browser.
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{
        http::page::Page,
        models::{EntryId, SavedItemId},
        saving::{self, Fetching, SaveOptions, SaveTarget},
        store::{entries, feeds, saved},
        test_utils::{self, MockBrowser, MockPages, MockVideoTitles},
    };
    use rusqlite::params;
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        Commands, command_line,
        output::{self, OutputFormat},
    };

    const LINK: &str = "https://example.com/post";
    const VIDEO: &str = "https://www.youtube.com/watch?v=abc";
    const PEOPLE: [OutputFormat; 2] = [OutputFormat::Human, OutputFormat::Tabular];

    /// How the mock network answers the request of a page.
    type Respond = fn(&str) -> Result<Page, MetroError>;

    /// What a test puts in the entry e1, of the feed "Blog".
    struct Stored {
        url: &'static str,
        title: &'static str,
        author: Option<&'static str>,
        published: Option<u64>,
        content: Option<&'static str>,
    }

    /// An entry with everything.
    const FULL: Stored = Stored {
        url: LINK,
        title: "A post",
        author: Some("Ann"),
        published: Some(1_767_312_000),
        content: Some("<p>From the <a href=\"/about\">feed</a>.</p><p>Second line.</p>"),
    };

    fn conn_with(entry: &Stored) -> Connection {
        let mut conn = test_utils::test_conn();
        feeds::add_feed(&mut conn, "https://example.com/feed", Some("Blog"), None).unwrap();
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, author, published, content) \
             VALUES (1, 'g', ?1, ?2, ?3, ?4, ?5)",
            params![
                entry.url,
                entry.title,
                entry.author,
                entry.published,
                entry.content
            ],
        )
        .unwrap();
        conn
    }

    /// The synthetic page of the reader tests, at the address asked for.
    fn blog_post(url: &str) -> Page {
        let html = test_utils::load_fixture("reading/blog-post.html").unwrap();
        Page {
            final_url: url.to_string(),
            html: String::from_utf8(html).unwrap(),
        }
    }

    fn offline(_: &str) -> Result<Page, MetroError> {
        Err(MetroError::Network("no network in this test".to_string()))
    }

    /// Run `metro read <args>` and return (rendered stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        respond: Respond,
        browser: &MockBrowser,
        args: &[&str],
    ) -> (String, Result<(), MetroError>) {
        let cli = command_line::try_parse(&[&["read"], args].concat()).unwrap();
        let Some(Commands::Read(args)) = cli.command else {
            panic!("expected read, got {cli:?}");
        };
        let pages = MockPages::new(respond);
        output::capture(format, |output| read(&args, conn, output, &pages, browser))
    }

    /// Read e1, 60 columns wide, without a browser: it must succeed.
    fn read_e1(entry: &Stored, format: OutputFormat, respond: Respond, flags: &[&str]) -> String {
        let args = [&["e1", "--width", "60"], flags].concat();
        let browser = MockBrowser::missing();
        let (out, result) = exec(&mut conn_with(entry), format, respond, &browser, &args);
        assert!(result.is_ok(), "{args:?}: {result:?}");
        assert_eq!(browser.urls().len(), 0);
        out
    }

    fn is_read(conn: &Connection) -> bool {
        entries::get_entry(conn, EntryId::new(1)).unwrap().is_read()
    }

    #[test]
    fn test_header_text_and_links_of_a_page() {
        for (format, gap) in [(OutputFormat::Human, true), (OutputFormat::Tabular, false)] {
            let out = read_e1(&FULL, format, |url| Ok(blog_post(url)), &[]);
            let header = if gap {
                "Title   Growing tomatoes on a night train\n\
                 Feed    Blog\n\
                 Author  Ann\n\
                 Date    2026-01-02T00:00:00Z\n\
                 URL     https://example.com/post\n\n"
            } else {
                "Title\tGrowing tomatoes on a night train\n\
                 Feed\tBlog\n\
                 Author\tAnn\n\
                 Date\t2026-01-02T00:00:00Z\n\
                 URL\thttps://example.com/post\n\n"
            };
            let body = out.strip_prefix(header).unwrap_or_else(|| panic!("{out}"));
            assert!(body.starts_with("Last spring I put six"), "{out}");
            assert!(!body.contains("comes from the feed"), "{out}");
            let (text, links) = body.split_once("\n\n[1] ").unwrap();
            assert!(text.lines().count() > 10, "{text}");
            assert!(
                text.lines().all(|line| line.chars().count() <= 60),
                "{text}"
            );
            assert!(
                links.starts_with(
                    "https://example.com/2026/lamps\n[2] https://gravel.example/sizes\n"
                ),
                "{links}"
            );
        }
    }

    #[test]
    fn test_text_of_the_feed_follows_a_note_with_the_reason() {
        let out = read_e1(&FULL, OutputFormat::Tabular, offline, &[]);
        assert_eq!(
            out,
            "Title\tA post\n\
             Feed\tBlog\n\
             Author\tAnn\n\
             Date\t2026-01-02T00:00:00Z\n\
             URL\thttps://example.com/post\n\
             \n\
             This text comes from the feed, not from the page: no network in this test\n\
             \n\
             From the [feed][1].\n\
             \n\
             Second line.\n\
             \n\
             [1] https://example.com/about\n"
        );
    }

    #[test]
    fn test_what_is_missing_has_no_line() {
        let entry = Stored {
            url: "",
            title: "",
            author: None,
            published: None,
            content: Some("Only a text."),
        };
        let out = read_e1(&entry, OutputFormat::Human, offline, &[]);
        assert_eq!(
            out,
            "Feed  Blog\n\
             \n\
             This text comes from the feed, not from the page: entry e1 has no link\n\
             \n\
             Only a text.\n"
        );
    }

    #[test]
    fn test_remote_text_cannot_drive_the_terminal() {
        fn hostile(_: &str) -> Result<Page, MetroError> {
            Err(MetroError::Network("re\u{1b}[2J\nason\u{9b}".to_string()))
        }
        let entry = Stored {
            url: "https://example.com/\u{1b}[2J\nx",
            title: "ti\u{1b}[2J\ntle",
            author: Some("au\u{1b}[2J\r\nthor"),
            content: Some("<p>te\u{1b}[2Jxt&#27;&#155;<br>two</p>"),
            ..FULL
        };
        for format in PEOPLE {
            let mut conn = conn_with(&entry);
            conn.execute("UPDATE feeds SET title = ?1", ["fe\u{1b}[2J\ned"])
                .unwrap();
            let args = ["e1", "--width", "60"];
            let (out, result) = exec(&mut conn, format, hostile, &MockBrowser::missing(), &args);
            assert!(result.is_ok(), "{result:?}");
            let shown = out.replace(['\n', '\t'], "");
            assert!(!shown.contains(char::is_control), "{out:?}");
            for line in [
                "ti [2J tle",
                "fe [2J ed",
                "au [2J  thor",
                "https://example.com/ [2J x",
                "the page: re [2J ason ",
            ] {
                assert!(out.lines().any(|l| l.ends_with(line)), "{line}: {out:?}");
            }
        }
    }

    #[test]
    fn test_json_object_of_a_page() {
        let out = read_e1(&FULL, OutputFormat::Json, |url| Ok(blog_post(url)), &[]);
        assert_eq!(out.lines().count(), 1, "{out}");
        let mut value: Value = serde_json::from_str(&out).unwrap();
        let text = value["text"].take();
        assert!(text.as_str().unwrap().lines().count() > 10, "{text}");
        assert_eq!(value["links"].as_array().unwrap().len(), 3, "{value}");
        assert_eq!(value["links"][0], "https://example.com/2026/lamps");
        value["links"].take();
        assert_eq!(
            value,
            json!({
                "id": "e1",
                "title": "Growing tomatoes on a night train",
                "url": LINK,
                "feed_title": "Blog",
                "author": "Ann",
                "published": 1_767_312_000,
                "source": "page",
                "copied_at": null,
                "fallback_reason": null,
                "text": null,
                "links": null,
            })
        );
    }

    #[test]
    fn test_json_object_of_a_text_from_the_feed() {
        let entry = Stored {
            author: None,
            published: None,
            ..FULL
        };
        let out = read_e1(&entry, OutputFormat::Json, offline, &[]);
        assert_eq!(out.lines().count(), 1, "{out}");
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            value,
            json!({
                "id": "e1",
                "title": "A post",
                "url": LINK,
                "feed_title": "Blog",
                "author": null,
                "published": null,
                "source": "feed",
                "copied_at": null,
                "fallback_reason": "no network in this test",
                "text": "From the [feed][1].\n\nSecond line.",
                "links": ["https://example.com/about"],
            })
        );
    }

    #[test]
    fn test_raw_prints_the_whole_page_under_the_title_of_the_entry() {
        let menu = "All the posts";
        let article = read_e1(&FULL, OutputFormat::Human, |url| Ok(blog_post(url)), &[]);
        assert!(!article.contains(menu), "{article}");
        let page = read_e1(
            &FULL,
            OutputFormat::Human,
            |url| Ok(blog_post(url)),
            &["--raw"],
        );
        assert!(page.contains(menu), "{page}");
        assert!(page.starts_with("Title   A post\n"), "{page}");
    }

    #[test]
    fn test_reading_marks_the_entry_unless_told_otherwise() {
        for (url, respond) in [
            (LINK, (|url| Ok(blog_post(url))) as Respond),
            (LINK, offline),
            (VIDEO, offline),
        ] {
            for (args, marked) in [(&["e1"][..], true), (&["e1", "--no-mark"][..], false)] {
                let mut conn = conn_with(&Stored { url, ..FULL });
                let browser = MockBrowser::new();
                let (_, result) = exec(&mut conn, OutputFormat::Human, respond, &browser, args);
                assert!(result.is_ok(), "{url} {args:?}: {result:?}");
                assert_eq!(is_read(&conn), marked, "{url} {args:?}");
            }
        }
    }

    #[test]
    fn test_a_video_opens_in_the_browser_like_metro_open() {
        let video = Stored { url: VIDEO, ..FULL };
        let status = format!("Opened e1 \"A post\" in the browser: {VIDEO}\n");
        let object = format!("{{\"id\":\"e1\",\"url\":\"{VIDEO}\"}}\n");
        for (format, expected) in [
            (OutputFormat::Human, &status),
            (OutputFormat::Tabular, &status),
            (OutputFormat::Json, &object),
        ] {
            let mut conn = conn_with(&video);
            let browser = MockBrowser::new();
            let (out, result) = exec(&mut conn, format, offline, &browser, &["e1"]);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(&out, expected);
            assert_eq!(browser.urls(), [VIDEO]);
        }
    }

    #[test]
    fn test_failures_print_nothing_and_leave_the_entry_unread() {
        let shell: Respond = |url| {
            Ok(Page {
                final_url: url.to_string(),
                html: "<title>App</title><p>Loading...</p>".to_string(),
            })
        };
        for (url, respond, args, code, message) in [
            (LINK, offline as Respond, &["e1"][..], 4, "metro open e1"),
            (LINK, shell, &["e1"][..], 1, "no readable article"),
            ("", offline, &["e1"][..], 1, "entry e1 has no link"),
            (VIDEO, offline, &["e1"][..], 1, VIDEO),
            (LINK, offline, &["e999"][..], 3, "e999"),
        ] {
            for format in [OutputFormat::Human, OutputFormat::Json] {
                let entry = Stored {
                    url,
                    content: None,
                    ..FULL
                };
                let mut conn = conn_with(&entry);
                let (out, result) = exec(&mut conn, format, respond, &MockBrowser::missing(), args);
                let error = result.unwrap_err();
                assert_eq!(error.exit_code(), code, "{url} {args:?}: {error}");
                assert!(error.to_string().contains(message), "{error}");
                assert_eq!(out, "", "{url} {args:?}");
                assert!(!is_read(&conn), "{url} {args:?}");
            }
        }
    }

    /// Save `url` as s1 "To read", with a copy or without a request.
    fn save_item(conn: &mut Connection, url: &str, fetching: Fetching) {
        let titles = MockVideoTitles::new(|_| panic!("the title is given"));
        let pages = MockPages::new(|url| Ok(blog_post(url)));
        let options = SaveOptions {
            title: Some("To read"),
            folder_id: None,
            fetching,
        };
        saving::save(conn, &pages, &titles, SaveTarget::Url(url), options).unwrap();
    }

    /// Give a known date to every copy: 2026-01-02 at midnight.
    fn date_copies(conn: &Connection) {
        for table in ["entry_content", "saved_content"] {
            conn.execute(&format!("UPDATE {table} SET fetched_at = 1767312000"), [])
                .unwrap();
        }
    }

    /// Run `metro read <args>` without a browser: it must succeed.
    fn read_ok(
        conn: &mut Connection,
        format: OutputFormat,
        respond: Respond,
        args: &[&str],
    ) -> String {
        let (out, result) = exec(conn, format, respond, &MockBrowser::missing(), args);
        assert!(result.is_ok(), "{args:?}: {result:?}");
        out
    }

    fn item_is_read(conn: &Connection) -> bool {
        let info = saved::get_item(conn, SavedItemId::new(1)).unwrap();
        info.item.is_read
    }

    /// The page, once it has been rewritten.
    fn edited_post(url: &str) -> Page {
        let mut page = blog_post(url);
        page.html = page.html.replace("Last spring", "Last autumn");
        page
    }

    /// The header of the copy of an entry is that of its page, with the date of
    /// the copy.
    #[test]
    fn test_an_entry_is_read_again_from_its_copy() {
        for format in PEOPLE {
            let mut conn = conn_with(&FULL);
            let first = read_ok(&mut conn, format, |url| Ok(blog_post(url)), &["e1"]);
            assert!(!first.contains("Copy"), "{first}");
            date_copies(&conn);

            let second = read_ok(&mut conn, format, offline, &["e1"]);
            let (header, text) = first.split_once("\n\n").unwrap();
            let gap = if format == OutputFormat::Human {
                "    "
            } else {
                "\t"
            };
            assert_eq!(
                second,
                format!("{header}\nCopy{gap}2026-01-02T00:00:00Z\n\n{text}")
            );
        }
    }

    #[test]
    fn test_refresh_prints_the_page_and_replaces_the_copy() {
        let edited: Respond = |url| Ok(edited_post(url));
        let mut conn = conn_with(&FULL);
        save_item(&mut conn, "https://example.com/other", Fetching::Copy);
        read_ok(
            &mut conn,
            OutputFormat::Human,
            |url| Ok(blog_post(url)),
            &["e1"],
        );
        for id in ["e1", "s1"] {
            let out = read_ok(&mut conn, OutputFormat::Human, edited, &[id]);
            assert!(out.contains("\n\nLast spring"), "{id}: {out}");

            let args = [id, "--refresh"];
            let out = read_ok(&mut conn, OutputFormat::Human, edited, &args);
            assert!(out.contains("\n\nLast autumn"), "{id}: {out}");
            assert!(!out.contains("\nCopy"), "{id}: {out}");

            let out = read_ok(&mut conn, OutputFormat::Human, offline, &[id]);
            assert!(out.contains("\n\nLast autumn"), "{id}: {out}");
            assert!(out.contains("\nCopy"), "{id}: {out}");
        }
    }

    #[test]
    fn test_refresh_that_fails_prints_the_copy_after_a_note() {
        let mut conn = conn_with(&FULL);
        save_item(&mut conn, "https://example.com/other", Fetching::Copy);
        read_ok(
            &mut conn,
            OutputFormat::Human,
            |url| Ok(blog_post(url)),
            &["e1"],
        );
        date_copies(&conn);
        for id in ["e1", "s1"] {
            let args = [id, "--refresh"];
            let out = read_ok(&mut conn, OutputFormat::Tabular, offline, &args);
            let expected = "\nCopy\t2026-01-02T00:00:00Z\n\n\
                            This text comes from the copy, not from the page: no network in \
                            this test\n\nLast spring";
            assert!(out.contains(expected), "{id}: {out}");

            let out = read_ok(&mut conn, OutputFormat::Json, offline, &args);
            assert_eq!(out.lines().count(), 1, "{out}");
            let value: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(value["source"], "copy", "{id}");
            assert_eq!(value["copied_at"], 1_767_312_000, "{id}");
            assert_eq!(value["fallback_reason"], "no network in this test", "{id}");
        }
    }

    /// The title is that of the item, and there is neither a feed nor a date of
    /// publication.
    #[test]
    fn test_header_of_a_saved_item() {
        let mut conn = conn_with(&FULL);
        save_item(&mut conn, LINK, Fetching::Copy);
        date_copies(&conn);
        // The entry has the same link, and names an author: not the item.
        let out = read_ok(&mut conn, OutputFormat::Tabular, offline, &["s1"]);
        let (header, text) = out.split_once("\n\n").unwrap();
        assert_eq!(
            header,
            "Title\tTo read\n\
             Author\tOdile Fixture\n\
             URL\thttps://example.com/post\n\
             Copy\t2026-01-02T00:00:00Z"
        );
        assert!(text.starts_with("Last spring"), "{text}");
        assert!(item_is_read(&conn));
        assert!(!is_read(&conn));
    }

    #[test]
    fn test_json_object_of_a_saved_item() {
        for (fetching, respond, source, copied_at) in [
            (
                Fetching::Copy,
                offline as Respond,
                "copy",
                json!(1_767_312_000),
            ),
            (
                Fetching::Nothing,
                |url| Ok(blog_post(url)),
                "page",
                json!(null),
            ),
        ] {
            let mut conn = conn_with(&FULL);
            save_item(&mut conn, LINK, fetching);
            date_copies(&conn);
            let args = ["s1", "--no-mark"];
            let out = read_ok(&mut conn, OutputFormat::Json, respond, &args);
            assert_eq!(out.lines().count(), 1, "{out}");
            let mut value: Value = serde_json::from_str(&out).unwrap();
            assert!(value["text"].take().is_string(), "{out}");
            assert!(value["links"].take().is_array(), "{out}");
            assert_eq!(
                value,
                json!({
                    "id": "s1",
                    "title": "To read",
                    "url": LINK,
                    "feed_title": null,
                    "author": "Odile Fixture",
                    "published": null,
                    "source": source,
                    "copied_at": copied_at,
                    "fallback_reason": null,
                    "text": null,
                    "links": null,
                })
            );
            assert!(!item_is_read(&conn));
        }
    }

    #[test]
    fn test_a_saved_video_opens_in_the_browser_like_metro_open() {
        let mut conn = conn_with(&FULL);
        save_item(&mut conn, VIDEO, Fetching::Nothing);
        let browser = MockBrowser::new();
        let (out, result) = exec(&mut conn, OutputFormat::Human, offline, &browser, &["s1"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            out,
            format!("Opened s1 \"To read\" in the browser: {VIDEO}\n")
        );
        assert_eq!(browser.urls(), [VIDEO]);
        assert!(item_is_read(&conn));
    }

    /// The text that the feed gave for the same link does not serve.
    #[test]
    fn test_failures_of_a_saved_item_print_nothing_and_leave_it_unread() {
        let mut conn = conn_with(&FULL);
        save_item(&mut conn, LINK, Fetching::Nothing);
        for (id, code, message) in [("s1", 4, "metro save --cache"), ("s999", 3, "s999")] {
            for format in [OutputFormat::Human, OutputFormat::Json] {
                let browser = MockBrowser::missing();
                let (out, result) = exec(&mut conn, format, offline, &browser, &[id]);
                let error = result.unwrap_err();
                assert_eq!(error.exit_code(), code, "{id}: {error}");
                assert!(error.to_string().contains(message), "{error}");
                assert_eq!(out, "", "{id}");
                assert!(!item_is_read(&conn), "{id}");
            }
        }
    }
}
