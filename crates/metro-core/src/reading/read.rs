//! Reading an entry: its article as text, or its page in the browser.
//!
//! [`read_entry`] goes through these steps, and stops at the first that shows
//! the entry:
//!
//! 1. A link to a site that opens in the browser (a video, or Wikipedia) is
//!    opened there. Its page is never requested, not even with the raw option.
//! 2. The page of the link is downloaded, and its article is extracted and
//!    rendered. With the raw option, the whole page is rendered instead.
//! 3. The content that the feed gave is rendered, or else its summary. The raw
//!    option skips this step: it asks for the page, and nothing else.
//!
//! # When a step gives nothing
//!
//! - An entry without a link has no page, and a link that is not an absolute
//!   `http(s)` URL is refused. Nothing is requested in either case, and the
//!   feed's text is next, as after a failed download.
//! - A text without anything to show, such as an image without alternative
//!   text, is no text: the next step takes over.
//! - A feed can hold HTML that the reader refuses. This is no text either, and
//!   it does not replace the error of the page, which is the one that the user
//!   can act upon.
//!
//! # Title, author and address
//!
//! The title is that of the extracted article, or else that of the entry. The
//! author is the one the feed gives, or else the one the extracted article
//! names: pages name theirs less reliably. The raw option and the feed's text
//! extract nothing, so both are then those of the entry. The address is always
//! the link that the feed published, not the one the page was redirected to.

use rusqlite::Connection;

use super::open::{self, Marking, OpenedLink};
use crate::{
    MetroError,
    browser::Browser,
    http::page::PageFetcher,
    models::{Entry, EntryId},
    reader::{self, RenderedText},
    sites,
    store::{entries, feeds},
    url,
};

/// How to read an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOptions {
    /// Show the whole page instead of its article, and never the feed's text.
    pub raw: bool,
    /// Number of columns of the text.
    pub width: usize,
    /// What happens to the read state of the entry.
    pub marking: Marking,
}

/// How an entry was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    /// Its text is ready to be printed.
    Article(Article),
    /// Its site always opens in the browser, which was launched.
    Opened(OpenedLink),
}

/// The text of an entry, with what a frontend shows around it.
///
/// `text` and `links` hold no control character other than the line breaks of
/// `text`. The other fields can hold some, since they are remote text as
/// received: a frontend must filter them before showing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    /// Title of the article. Empty when neither the page nor the feed gives
    /// one.
    pub title: String,
    /// The link of the entry as published. Empty for an entry without one.
    pub url: String,
    /// Title of the feed of the entry.
    pub feed_title: String,
    /// Who wrote the article, if the feed or the page says it.
    pub author: Option<String>,
    /// When the entry was published (Unix seconds), if the feed says it.
    pub published: Option<u64>,
    /// Where the text comes from.
    pub source: TextSource,
    /// The text, in lines of the width asked for. Never empty.
    pub text: String,
    /// The absolute address of each numbered link of the text: the first is
    /// that of `[1]`. Any scheme is possible.
    pub links: Vec<String>,
}

/// Where the text of an [`Article`] comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextSource {
    /// The page of the entry.
    Page,
    /// The content or the summary that the feed gave.
    Feed {
        /// Why the page was not used.
        reason: String,
    },
}

/// A text to show, with what the page says about it.
struct FoundText {
    /// Title of the extracted article.
    title: Option<String>,
    /// Author named by the extracted article.
    byline: Option<String>,
    /// The text, which is not empty.
    rendered: RenderedText,
}

/// Get the text of an entry, or open its page in the browser if its site always
/// opens there. Then mark the entry as `options.marking` says.
///
/// The [module documentation](crate::reading) gives the order of the sources.
/// No lock is held on the database during the request or while the browser is
/// launched. An entry removed in the meantime is shown all the same. `conn`
/// must be a migrated connection.
///
/// # Errors
///
/// The entry is unchanged in any of these cases:
///
/// - [`MetroError::NotFound`] if no entry exists with the given ID.
/// - [`MetroError::Network`] if the page cannot be downloaded and the feed gave
///   no text.
/// - [`MetroError::Generic`] if the page is not HTML or holds no readable
///   article, if the entry has no link, or if its link is not an absolute
///   `http(s)` URL, and the feed gave no text.
/// - [`MetroError::Generic`] if the site opens in the browser and no browser
///   can be launched. The message holds the URL.
/// - [`MetroError::Generic`] if a database operation fails.
///
/// With the raw option, the text of the feed does not count. The message
/// suggests `metro open` when the entry has a page that a browser may show.
pub fn read_entry<P: PageFetcher, B: Browser>(
    conn: &mut Connection,
    pages: &P,
    browser: &B,
    id: EntryId,
    options: ReadOptions,
) -> Result<ReadOutcome, MetroError> {
    let entry = entries::get_entry(conn, id)?;
    if entry.link().is_some_and(sites::opens_in_browser) {
        return open::open_entry(conn, browser, id, options.marking).map(ReadOutcome::Opened);
    }
    let feed_title = feeds::get_feed_info(conn, entry.feed_id)?.title;

    let link = web_link(&entry);
    let has_page = link.is_ok();
    let (source, found) = match link.and_then(|link| page_text(pages, link, options)) {
        Ok(found) => (TextSource::Page, found),
        Err(error) => match feed_text(&entry, options) {
            Some(found) => {
                let reason = error.into_message();
                (TextSource::Feed { reason }, found)
            }
            None if has_page => return Err(suggest_browser(error, id)),
            None => return Err(error),
        },
    };

    open::mark(conn, id, options.marking)?;
    Ok(ReadOutcome::Article(Article {
        title: found.title.unwrap_or(entry.title),
        url: entry.url,
        feed_title,
        author: entry.author.or(found.byline),
        published: entry.published,
        source,
        text: found.rendered.text,
        links: found.rendered.links,
    }))
}

/// The link of an entry, if its page can be requested.
///
/// A link that is not a web address is no usage error: the user typed the ID of
/// the entry, not the link.
fn web_link(entry: &Entry) -> Result<&str, MetroError> {
    let link = entry.link().ok_or_else(|| open::no_link(entry.id))?;
    match url::parse_http_url(link) {
        Ok(_) => Ok(link),
        Err(error) => Err(MetroError::Generic(format!(
            "the link of entry {} is not a web address: {}",
            entry.id,
            error.into_message()
        ))),
    }
}

/// Download the page at `link` and render its article, or all of it.
fn page_text<P: PageFetcher>(
    pages: &P,
    link: &str,
    options: ReadOptions,
) -> Result<FoundText, MetroError> {
    let page = pages.fetch(link)?;
    let base_url = Some(page.final_url.as_str());
    let found = if options.raw {
        FoundText {
            title: None,
            byline: None,
            rendered: reader::render(&page.html, base_url, options.width)?,
        }
    } else {
        let article = reader::extract_article(&page.html, &page.final_url)?;
        FoundText {
            title: article.title,
            byline: article.byline,
            rendered: reader::render(&article.html, base_url, options.width)?,
        }
    };
    if found.rendered.text.is_empty() {
        return Err(reader::no_article());
    }
    Ok(found)
}

/// Render the content that the feed gave for an entry, or else its summary.
///
/// `None` with the raw option, and when neither shows anything or the reader
/// refuses them.
fn feed_text(entry: &Entry, options: ReadOptions) -> Option<FoundText> {
    if options.raw {
        return None;
    }
    [entry.content(), entry.summary()]
        .into_iter()
        .flatten()
        .filter_map(|text| reader::render_feed_text(text, entry.link(), options.width).ok())
        .find(|rendered| !rendered.text.is_empty())
        .map(|rendered| FoundText {
            title: None,
            byline: None,
            rendered,
        })
}

/// Add to the error of a page how to open it in the browser, which may show
/// what Metro cannot.
fn suggest_browser(error: MetroError, id: EntryId) -> MetroError {
    let class = match error {
        MetroError::Network(_) => MetroError::Network,
        _ => MetroError::Generic,
    };
    class(format!(
        "{}; to open it in the browser, run `metro open {id}`",
        error.into_message()
    ))
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::{
        db,
        http::page::Page,
        parse::FetchedEntry,
        reading::test_support,
        test_utils::{self, MockBrowser, MockPages, TempPath},
    };

    const LINK: &str = "https://example.com/post?utm_source=rss#part";
    /// Where [`LINK`] leads after a redirect.
    const FINAL_URL: &str = "https://garden.example/2026/tomatoes";
    const ARTICLE_TITLE: &str = "Growing tomatoes on a night train";
    const NO_ARTICLE: &str = "the page holds no readable article";
    const NO_NETWORK: &str = "no network in this test";
    /// HTML that shows nothing.
    const INVISIBLE: &str = "<p><img src=/pixel.png></p>";

    const OPTIONS: ReadOptions = ReadOptions {
        raw: false,
        width: 60,
        marking: Marking::MarkRead,
    };
    const RAW: ReadOptions = ReadOptions {
        raw: true,
        ..OPTIONS
    };

    /// The entry titled "Entry g1", with this link, content and summary.
    fn entry(link: Option<&str>, content: Option<&str>, summary: Option<&str>) -> FetchedEntry {
        FetchedEntry {
            content: content.map(str::to_string),
            summary: summary.map(str::to_string),
            ..test_utils::entry("g1", link)
        }
    }

    fn fixture(name: &str) -> String {
        String::from_utf8(test_utils::load_fixture(name).unwrap()).unwrap()
    }

    fn blog_post() -> String {
        fixture("reading/blog-post.html")
    }

    /// What reading one entry gave, and what it did.
    struct Reading {
        result: Result<ReadOutcome, MetroError>,
        requested: Vec<String>,
        opened: Vec<String>,
        is_read: bool,
    }

    impl Reading {
        /// The article, after a check that the browser was not launched.
        fn article(self) -> Article {
            assert!(self.opened.is_empty(), "{:?}", self.opened);
            match self.result.unwrap() {
                ReadOutcome::Article(article) => article,
                ReadOutcome::Opened(link) => panic!("opened {link:?}"),
            }
        }

        /// The error, after a check that nothing was shown nor marked.
        fn error(self) -> MetroError {
            assert!(self.opened.is_empty(), "{:?}", self.opened);
            assert!(!self.is_read, "marked although nothing was shown");
            self.result.unwrap_err()
        }
    }

    /// Read `entry`, the only one of its feed, with these answers of the
    /// network.
    fn read_from(
        entry: FetchedEntry,
        options: ReadOptions,
        respond: impl Fn() -> Result<Page, MetroError>,
    ) -> Reading {
        let mut conn = test_utils::test_conn();
        test_support::subscribe(&mut conn, "https://example.com", &[entry]);
        let pages = MockPages::new(|_| respond());
        let browser = MockBrowser::new();
        let result = read_entry(&mut conn, &pages, &browser, EntryId::new(1), options);
        Reading {
            result,
            requested: pages.urls(),
            opened: browser.urls(),
            is_read: test_support::is_read(&conn, 1),
        }
    }

    /// Read `entry`, whose page holds `html`.
    fn read_page(entry: FetchedEntry, options: ReadOptions, html: &str) -> Reading {
        read_from(entry, options, || {
            Ok(Page {
                final_url: FINAL_URL.to_string(),
                html: html.to_string(),
            })
        })
    }

    /// Read `entry` without network access.
    fn read_offline(entry: FetchedEntry, options: ReadOptions) -> Reading {
        read_from(entry, options, || {
            Err(MetroError::Network(NO_NETWORK.to_string()))
        })
    }

    fn from_feed(reason: &str) -> TextSource {
        TextSource::Feed {
            reason: reason.to_string(),
        }
    }

    fn widest_line(text: &str) -> usize {
        text.lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or_default()
    }

    #[test]
    fn test_article_of_the_page_is_shown_and_marks_the_entry() {
        let reading = read_page(
            entry(Some(LINK), Some("Text of the feed"), None),
            OPTIONS,
            &blog_post(),
        );

        assert_eq!(reading.requested, [LINK]);
        assert!(reading.is_read);
        let article = reading.article();
        assert_eq!(article.source, TextSource::Page);
        assert_eq!(article.title, ARTICLE_TITLE);
        assert_eq!(article.url, LINK);
        assert_eq!(article.feed_title, "Blog");
        assert_eq!(article.published, Some(test_utils::recent_published()));
        assert!(
            article.text.contains("six tomato plants"),
            "{}",
            article.text
        );
        for left_out in ["Subscribe", "Popular posts", "Legal notice", "of the feed"] {
            assert!(!article.text.contains(left_out), "{left_out}");
        }
        assert!(widest_line(&article.text) <= OPTIONS.width);
        assert_eq!(
            article.links,
            [
                "https://garden.example/2026/lamps",
                "https://gravel.example/sizes",
                "https://garden.example/2026/tomatoes#watering",
            ]
        );
    }

    #[test]
    fn test_title_is_the_one_of_the_page_then_of_the_entry() {
        let without_title = blog_post().replace(
            &format!("<title>{ARTICLE_TITLE} | The Rolling Garden</title>"),
            "",
        );
        assert!(!without_title.contains("<title>"));
        let without_heading = without_title.replace(&format!("<h1>{ARTICLE_TITLE}</h1>"), "");
        for (html, title) in [
            (&without_title, ARTICLE_TITLE),
            (&without_heading, "Entry g1"),
        ] {
            let article = read_page(entry(Some(LINK), None, None), OPTIONS, html).article();
            assert_eq!(article.source, TextSource::Page);
            assert_eq!(article.title, title);
        }
    }

    #[test]
    fn test_author_is_the_one_of_the_feed_then_of_the_page() {
        let by_feed = || FetchedEntry {
            author: Some("Ann Feed".to_string()),
            ..entry(Some(LINK), Some("Text of the feed"), None)
        };
        let unnamed = || entry(Some(LINK), Some("Text of the feed"), None);
        let html = blog_post();

        for (entry, options, author) in [
            (by_feed(), OPTIONS, Some("Ann Feed")),
            (unnamed(), OPTIONS, Some("Odile Fixture")),
            (by_feed(), RAW, Some("Ann Feed")),
            (unnamed(), RAW, None),
        ] {
            let article = read_page(entry, options, &html).article();
            assert_eq!(article.author.as_deref(), author, "{options:?}");
        }
        let article = read_offline(by_feed(), OPTIONS).article();
        assert_eq!(article.author.as_deref(), Some("Ann Feed"));
    }

    #[test]
    fn test_content_of_the_feed_replaces_an_unavailable_page() {
        let content = format!("<p>{}<a href=/lamps>lamps</a></p>", "word ".repeat(30));
        let reading = read_offline(
            entry(Some(LINK), Some(&content), Some("A summary")),
            OPTIONS,
        );

        assert_eq!(reading.requested, [LINK]);
        assert!(reading.is_read);
        let article = reading.article();
        assert_eq!(article.source, from_feed(NO_NETWORK));
        assert_eq!(article.title, "Entry g1");
        assert_eq!(article.url, LINK);
        assert_eq!(article.feed_title, "Blog");
        assert!(article.text.starts_with("word word"), "{}", article.text);
        assert!(!article.text.contains("A summary"), "{}", article.text);
        assert!(widest_line(&article.text) <= OPTIONS.width);
        assert_eq!(article.links, ["https://example.com/lamps"]);
    }

    #[test]
    fn test_summary_replaces_a_content_that_shows_nothing() {
        let refused = "<div>".repeat(1_000) + "Hostile";
        for content in [None, Some(INVISIBLE), Some(&refused)] {
            let reading = read_offline(
                entry(Some(LINK), content, Some("One line\nand another")),
                OPTIONS,
            );

            assert!(reading.is_read);
            let article = reading.article();
            assert_eq!(article.text, "One line\nand another");
            assert_eq!(article.source, from_feed(NO_NETWORK));
        }
    }

    #[test]
    fn test_page_without_an_article_gives_way_to_the_feed() {
        let empty_article = "<title>Empty</title>".to_string();
        for html in [fixture("reading/script-shell.html"), empty_article] {
            let reading = read_page(
                entry(Some(LINK), Some("Text of the feed"), None),
                OPTIONS,
                &html,
            );
            assert_eq!(reading.requested, [LINK]);
            assert!(reading.is_read);
            let article = reading.article();
            assert_eq!(article.text, "Text of the feed");
            assert_eq!(article.title, "Entry g1");
            assert_eq!(article.source, from_feed(NO_ARTICLE));

            let error = read_page(entry(Some(LINK), None, None), OPTIONS, &html).error();
            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.starts_with(NO_ARTICLE) && message.contains("`metro open e1`")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn test_page_that_is_not_html_gives_way_to_the_feed() {
        let refuse = || Err(MetroError::Generic("its type is application/pdf".into()));

        let article = read_from(
            entry(Some(LINK), Some("Text of the feed"), None),
            OPTIONS,
            refuse,
        )
        .article();
        assert_eq!(article.source, from_feed("its type is application/pdf"));

        let error = read_from(entry(Some(LINK), None, None), OPTIONS, refuse).error();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains("application/pdf") && message.contains("`metro open e1`")),
            "{error:?}"
        );
    }

    /// Text that the reader refuses must not replace the error of the page.
    #[test]
    fn test_no_text_at_all_is_the_error_of_the_page() {
        let refused = "<div>".repeat(1_000) + "Hostile";
        for text in [None, Some(INVISIBLE), Some(&refused)] {
            let reading = read_offline(entry(Some(LINK), text, text), OPTIONS);
            assert_eq!(reading.requested, [LINK]);
            let error = reading.error();
            assert!(
                matches!(&error, MetroError::Network(message)
                    if message.starts_with(NO_NETWORK) && message.contains("`metro open e1`")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn test_entry_without_a_link_is_read_from_the_feed() {
        for link in [None, Some(" \n")] {
            let reading = read_page(entry(link, None, Some("A summary")), OPTIONS, &blog_post());
            assert!(reading.requested.is_empty(), "{:?}", reading.requested);
            assert!(reading.is_read);
            let article = reading.article();
            assert_eq!(article.text, "A summary");
            assert_eq!(article.url, "");
            assert_eq!(article.source, from_feed("entry e1 has no link"));
        }
    }

    #[test]
    fn test_entry_without_a_link_nor_a_text_is_a_generic_error() {
        for (content, options) in [(None, OPTIONS), (Some("Text of the feed"), RAW)] {
            let reading = read_page(entry(Some(" "), content, None), options, &blog_post());
            assert!(reading.requested.is_empty(), "{:?}", reading.requested);
            let error = reading.error();
            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message == "entry e1 has no link"),
                "{error:?}"
            );
        }
    }

    #[test]
    fn test_link_that_is_not_a_web_address_is_never_requested() {
        let refusal = "the link of entry e1 is not a web address: ";
        for link in ["file:///etc/passwd", "javascript:alert(1)", "/post"] {
            let with_text = || entry(Some(link), Some("Text of the feed"), None);

            let reading = read_page(with_text(), OPTIONS, &blog_post());
            assert!(reading.requested.is_empty(), "{:?}", reading.requested);
            assert!(reading.is_read);
            let article = reading.article();
            assert_eq!(article.text, "Text of the feed");
            assert!(
                matches!(&article.source, TextSource::Feed { reason }
                    if reason.starts_with(refusal) && reason.contains(link)),
                "{:?}",
                article.source
            );

            for (entry, options) in [(entry(Some(link), None, None), OPTIONS), (with_text(), RAW)] {
                let reading = read_page(entry, options, &blog_post());
                assert!(reading.requested.is_empty(), "{:?}", reading.requested);
                let error = reading.error();
                assert!(
                    matches!(&error, MetroError::Generic(message)
                        if message.starts_with(refusal) && !message.contains("metro open")),
                    "{error:?}"
                );
            }
        }
    }

    #[test]
    fn test_raw_shows_the_whole_page_under_the_title_of_the_entry() {
        let reading = read_page(entry(Some(LINK), None, None), RAW, &blog_post());

        assert_eq!(reading.requested, [LINK]);
        assert!(reading.is_read);
        let article = reading.article();
        assert_eq!(article.source, TextSource::Page);
        assert_eq!(article.title, "Entry g1");
        for part in ["Subscribe", "six tomato plants", "Legal notice"] {
            assert!(article.text.contains(part), "{part}");
        }
        assert!(widest_line(&article.text) <= RAW.width);
        assert_eq!(article.links[0], "https://garden.example/");
    }

    #[test]
    fn test_raw_never_falls_back_to_the_feed() {
        let with_text = || entry(Some(LINK), Some("Text of the feed"), None);

        let error = read_offline(with_text(), RAW).error();
        assert!(
            matches!(&error, MetroError::Network(message)
                if message.starts_with(NO_NETWORK) && message.contains("`metro open e1`")),
            "{error:?}"
        );
        let error = read_page(with_text(), RAW, INVISIBLE).error();
        assert!(
            matches!(&error, MetroError::Generic(message) if message.starts_with(NO_ARTICLE)),
            "{error:?}"
        );
    }

    #[test]
    fn test_videos_and_wikipedia_open_in_the_browser() {
        for link in [
            "https://www.youtube.com/watch?v=abc",
            "https://www.youtube.com/shorts/abc",
            "https://fr.m.wikipedia.org/wiki/Monnaie",
        ] {
            for options in [OPTIONS, RAW] {
                let reading = read_page(
                    entry(Some(link), Some("Text of the feed"), None),
                    options,
                    &blog_post(),
                );
                assert!(reading.requested.is_empty(), "{:?}", reading.requested);
                assert_eq!(reading.opened, [link]);
                assert!(reading.is_read);
                assert_eq!(
                    reading.result.unwrap(),
                    ReadOutcome::Opened(OpenedLink {
                        title: "Entry g1".to_string(),
                        url: link.to_string(),
                    })
                );
            }
        }
    }

    #[test]
    fn test_look_alike_hosts_are_rendered() {
        for link in [
            "https://youtube.com.example.org/watch?v=abc",
            "https://notwikipedia.org/wiki/Currency",
        ] {
            let reading = read_page(entry(Some(link), None, None), OPTIONS, &blog_post());
            assert_eq!(reading.requested, [link]);
            assert_eq!(reading.article().source, TextSource::Page);
        }
    }

    /// Only the link of the entry counts, not what its page shows.
    #[test]
    fn test_article_with_an_embedded_video_is_rendered() {
        let video = "<iframe src=\"https://www.youtube.com/embed/abc\"></iframe>";
        let start = "<p>Last spring";
        let html = blog_post().replace(start, &format!("{video}{start}"));
        assert!(html.contains(video));

        let reading = read_page(entry(Some(LINK), None, None), OPTIONS, &html);

        assert_eq!(reading.requested, [LINK]);
        let article = reading.article();
        assert_eq!(article.source, TextSource::Page);
        assert!(
            article.text.contains("six tomato plants"),
            "{}",
            article.text
        );
    }

    #[test]
    fn test_video_without_a_browser_gives_the_url_and_marks_nothing() {
        let link = "https://www.youtube.com/watch?v=abc";
        let mut conn = test_utils::test_conn();
        let video = entry(Some(link), Some("Text of the feed"), None);
        test_support::subscribe(&mut conn, "https://example.com", &[video]);
        let pages = MockPages::new(|_| Err(MetroError::Network(NO_NETWORK.to_string())));
        let browser = MockBrowser::missing();

        let error = read_entry(&mut conn, &pages, &browser, EntryId::new(1), OPTIONS).unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message) if message.contains(link)),
            "{error:?}"
        );
        assert!(!test_support::is_read(&conn, 1));
    }

    #[test]
    fn test_the_entry_can_keep_its_state() {
        let unmarked = ReadOptions {
            marking: Marking::LeaveUnchanged,
            ..OPTIONS
        };
        let html = blog_post();
        let text = Some("Text of the feed");
        for reading in [
            read_page(entry(Some(LINK), None, None), unmarked, &html),
            read_offline(entry(Some(LINK), text, None), unmarked),
            read_page(
                entry(Some("https://youtu.be/abc"), None, None),
                unmarked,
                &html,
            ),
        ] {
            assert!(!reading.is_read);
            reading.result.unwrap();
        }
    }

    #[test]
    fn test_unknown_entry_is_not_found_and_requests_nothing() {
        let mut conn = test_utils::test_conn();
        let pages = MockPages::new(|_| Err(MetroError::Network(NO_NETWORK.to_string())));
        let browser = MockBrowser::new();

        let error =
            read_entry(&mut conn, &pages, &browser, EntryId::new(999), OPTIONS).unwrap_err();

        assert!(
            matches!(&error, MetroError::NotFound(message) if message.contains("e999")),
            "{error:?}"
        );
        assert!(pages.urls().is_empty(), "a page was requested");
        assert!(browser.urls().is_empty(), "a browser was launched");
    }

    /// The other connection could not write if the reader held a lock during
    /// the request.
    #[test]
    fn test_an_entry_removed_during_the_request_is_still_shown() {
        let path = TempPath::new();
        let mut conn = db::open_migrated(path.path()).unwrap();
        test_support::subscribe(
            &mut conn,
            "https://example.com",
            &[entry(Some(LINK), None, None)],
        );
        let pages = MockPages::new(|_| {
            let other = db::open_migrated(path.path()).unwrap();
            assert_eq!(other.execute("DELETE FROM feeds", []).unwrap(), 1);
            Ok(Page {
                final_url: FINAL_URL.to_string(),
                html: blog_post(),
            })
        });

        let outcome = read_entry(
            &mut conn,
            &pages,
            &MockBrowser::new(),
            EntryId::new(1),
            OPTIONS,
        )
        .unwrap();

        assert!(
            matches!(&outcome, ReadOutcome::Article(article)
                if article.title == ARTICLE_TITLE && article.feed_title == "Blog"),
            "{outcome:?}"
        );
    }
}
