//! Reading an entry: its article as text, or its page in the browser.
//!
//! [`read_entry`] goes through these steps, and stops at the first that shows
//! the entry:
//!
//! 1. A link to a site that opens in the browser (a video, or Wikipedia) is
//!    opened there. Its page is never requested, not even with the raw option.
//! 2. With the raw option, the whole page is downloaded and rendered. No other
//!    step follows.
//! 3. The copy of the entry is rendered, unless a refresh is asked for.
//! 4. The page is downloaded, and its article is extracted and rendered. If it
//!    gives no text during a refresh, the copy is shown after all.
//! 5. The content that the feed gave is rendered, or else its summary.
//!
//! # The copy
//!
//! An article that step 4 shows is always stored as the copy of the entry, in
//! place of the one it had, even if the entry is not marked read. Nothing else
//! is stored: neither a whole page, nor the text of the feed. The copy and the
//! read state change together, in one transaction after the request. Neither
//! changes if the entry is gone by then, even if another entry has its ID.
//!
//! # When a step gives nothing
//!
//! - An entry without a link has no page, and a link that is not an absolute
//!   `http(s)` URL is refused. Nothing is requested in either case, and the
//!   feed's text is next, as after a failed download. Such an entry has no
//!   copy, since the link of an entry never changes.
//! - A text without anything to show, such as an image without alternative
//!   text, is no text: the next step takes over.
//! - A feed can hold HTML that the reader refuses. This is no text either, and
//!   it does not replace the error of the page, which is the one that the user
//!   can act upon.
//! - A copy that the reader refuses is never stored, but another version could
//!   have stored it. The feed's text is next, without a request: only a refresh
//!   replaces a copy.
//!
//! # Title, author and address
//!
//! The title is that of the extracted article, or else that of the entry. The
//! author is the one the feed gives, or else the one the extracted article
//! names: pages name theirs less reliably. A copy keeps what its page gave, so
//! both are the same when the entry is read again. The raw option and the
//! feed's text extract nothing, so both are then those of the entry. The
//! address is always the link that the feed published, not the one the page was
//! redirected to. The links of a copy to a part of the same page are resolved
//! against it.

use rusqlite::{Connection, TransactionBehavior};

use super::{
    open::{self, Marking, OpenedLink},
    text::{self, FoundText},
};
use crate::{
    MetroError,
    browser::Browser,
    db::clock,
    http::page::PageFetcher,
    models::{Entry, EntryId},
    reader::{self, RenderedText},
    sites,
    store::{
        content,
        entries::{self, EntrySelection, ReadState},
        feeds,
    },
    url,
};

/// How to read an entry or a saved item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOptions {
    /// Show the whole page instead of its article, and nothing else: neither
    /// the feed's text nor a copy, which is left as it is.
    pub raw: bool,
    /// Download the page again although there is a copy of its article, and
    /// replace that copy. This changes nothing without a copy, or with `raw`.
    pub refresh: bool,
    /// Number of columns of the text.
    pub width: usize,
    /// What happens to the read state of what is read.
    pub marking: Marking,
}

/// How an entry or a saved item was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    /// Its text is ready to be printed.
    Article(Article),
    /// Its site always opens in the browser, which was launched.
    Opened(OpenedLink),
}

/// The text of an entry or of a saved item, with what a frontend shows around
/// it.
///
/// `text` and `links` hold no control character other than the line breaks of
/// `text`. The other fields can hold some, since they are remote text as
/// received: a frontend must filter them before showing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    /// Title of the article, or that of the saved item. Empty for an entry when
    /// neither the page nor the feed gives one.
    pub title: String,
    /// The link of the entry as published, or that of the item as saved. Empty
    /// for an entry without one.
    pub url: String,
    /// Title of the feed of the entry. `None` for a saved item.
    pub feed_title: Option<String>,
    /// Who wrote the article, if the feed or the page says it.
    pub author: Option<String>,
    /// When the entry was published (Unix seconds), if the feed says it. `None`
    /// for a saved item.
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
    /// The page of the link, which has just been downloaded.
    Page,
    /// The copy that was kept of the article of the page.
    Copy {
        /// When the copy was made (Unix seconds).
        fetched_at: u64,
        /// Why the page was not used, if it was asked for
        /// ([`ReadOptions::refresh`]).
        reason: Option<String>,
    },
    /// The content or the summary that the feed gave.
    Feed {
        /// Why the page was not used.
        reason: String,
    },
}

/// Get the text of an entry, or open its page in the browser if its site always
/// opens there. Then keep a copy of an article that was downloaded, and mark
/// the entry as `options.marking` says.
///
/// The [module documentation](crate::reading) gives the order of the sources.
/// No lock is held on the database during the request or while the browser is
/// launched. An entry removed in the meantime is shown all the same, and gets
/// no copy. `conn` must be a migrated connection.
///
/// # Errors
///
/// The entry and its copy are unchanged in any of these cases:
///
/// - [`MetroError::NotFound`] if no entry exists with the given ID.
/// - [`MetroError::Network`] if the page cannot be downloaded, and there is
///   neither a copy nor a text of the feed to show.
/// - [`MetroError::Generic`] if the page is not HTML or holds no readable
///   article, if the entry has no link, or if its link is not an absolute
///   `http(s)` URL, and there is neither a copy nor a text of the feed to show.
/// - [`MetroError::Generic`] if the copy cannot be shown, no refresh is asked
///   for, and there is no text of the feed to show.
/// - [`MetroError::Generic`] if the site opens in the browser and no browser
///   can be launched. The message holds the URL.
/// - [`MetroError::Generic`] if a database operation fails.
///
/// With the raw option, the copy and the text of the feed do not count. The
/// message suggests `metro open` when the entry has a page that a browser may
/// show.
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
    let copy = if options.raw {
        None
    } else {
        content::load_entry_copy(conn, id)?
    };
    let found = match link.and_then(|link| text::copy_or_page(pages, link, copy, options)) {
        Ok(found) => found,
        Err(error) => match feed_text(&entry, options) {
            Some(rendered) => {
                let reason = error.into_message();
                FoundText::without_article(TextSource::Feed { reason }, rendered)
            }
            None if has_page => return Err(text::suggest_browser(error, id)),
            None => return Err(error),
        },
    };

    write_changes(conn, &entry, &found, options.marking)?;
    Ok(ReadOutcome::Article(Article {
        title: found.title.unwrap_or(entry.title),
        url: entry.url,
        feed_title: Some(feed_title),
        author: entry.author.or(found.byline),
        published: entry.published,
        source: found.source,
        text: found.rendered.text,
        links: found.rendered.links,
    }))
}

/// Store the copy of an article that has just been downloaded, and mark the
/// entry, in one transaction. An entry that is gone gets neither.
fn write_changes(
    conn: &mut Connection,
    entry: &Entry,
    found: &FoundText,
    marking: Marking,
) -> Result<(), MetroError> {
    let new_copy = found.new_copy();
    if new_copy.is_none() && marking == Marking::LeaveUnchanged {
        return Ok(());
    }
    // Returning early drops the transaction, which rolls it back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // The user has seen the entry all the same: this is no error.
    if !entries::is_still_stored(&tx, entry)? {
        return Ok(());
    }
    if let Some(copy) = new_copy {
        // The page has been downloaded by now: this is the date of the copy.
        content::store_entry_copy(&tx, entry.id, &copy, clock::now_unix())?;
    }
    if marking == Marking::MarkRead {
        entries::mark_in(&tx, EntrySelection::Ids(&[entry.id]), ReadState::Read)?;
    }
    tx.commit()?;
    Ok(())
}

/// The link of an entry, if its page can be requested.
fn web_link(entry: &Entry) -> Result<&str, MetroError> {
    let link = entry.link().ok_or_else(|| entries::no_link(entry.id))?;
    match url::parse_http_url(link) {
        Ok(_) => Ok(link),
        Err(error) => Err(entries::not_a_web_address(entry.id, error)),
    }
}

/// Render the content that the feed gave for an entry, or else its summary.
///
/// `None` with the raw option, and when neither shows anything or the reader
/// refuses them.
fn feed_text(entry: &Entry, options: ReadOptions) -> Option<RenderedText> {
    if options.raw {
        return None;
    }
    [entry.content(), entry.summary()]
        .into_iter()
        .flatten()
        .filter_map(|text| reader::render_feed_text(text, entry.link(), options.width).ok())
        .find(|rendered| !rendered.text.is_empty())
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::{
        db,
        http::page::Page,
        parse::FetchedEntry,
        reading::test_support::{self, COPY, EARLIER, OPTIONS, RAW, REFRESH},
        store::content::{NewCopy, StoredCopy},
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
        /// The copy that the entry has afterwards.
        copy: Option<StoredCopy>,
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

    /// A database whose only entry, e1, is this one, unread and without a copy.
    fn conn_with(entry: FetchedEntry) -> Connection {
        let mut conn = test_utils::test_conn();
        test_support::subscribe(&mut conn, "https://example.com", &[entry]);
        conn
    }

    /// The same, with this copy made at [`EARLIER`].
    fn conn_with_copy(entry: FetchedEntry, copy: &NewCopy<'_>) -> Connection {
        let mut conn = conn_with(entry);
        store_copy(&mut conn, copy);
        conn
    }

    fn store_copy(conn: &mut Connection, copy: &NewCopy<'_>) {
        let tx = conn.transaction().unwrap();
        content::store_entry_copy(&tx, EntryId::new(1), copy, EARLIER).unwrap();
        tx.commit().unwrap();
    }

    /// `copy` as [`store_copy`] stores it.
    fn stored(copy: &NewCopy<'_>) -> StoredCopy {
        StoredCopy {
            title: copy.title.map(str::to_string),
            author: copy.author.map(str::to_string),
            html: copy.html.to_string(),
            fetched_at: EARLIER.unsigned_abs(),
        }
    }

    /// Read e1 with these answers of the network.
    fn read(
        conn: &mut Connection,
        options: ReadOptions,
        respond: impl Fn() -> Result<Page, MetroError>,
    ) -> Reading {
        let id = EntryId::new(1);
        let pages = MockPages::new(|_| respond());
        let browser = MockBrowser::new();
        let result = read_entry(conn, &pages, &browser, id, options);
        Reading {
            result,
            requested: pages.urls(),
            opened: browser.urls(),
            is_read: test_support::is_read(conn, 1),
            copy: content::load_entry_copy(conn, id).unwrap(),
        }
    }

    fn page(html: &str) -> Page {
        Page {
            final_url: FINAL_URL.to_string(),
            html: html.to_string(),
        }
    }

    fn offline() -> Result<Page, MetroError> {
        Err(MetroError::Network(NO_NETWORK.to_string()))
    }

    /// Read `entry`, whose page holds `html`, for the first time.
    fn read_page(entry: FetchedEntry, options: ReadOptions, html: &str) -> Reading {
        read(&mut conn_with(entry), options, || Ok(page(html)))
    }

    /// Read `entry` for the first time, without network access.
    fn read_offline(entry: FetchedEntry, options: ReadOptions) -> Reading {
        read(&mut conn_with(entry), options, offline)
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
        assert_eq!(article.feed_title.as_deref(), Some("Blog"));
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
        assert_eq!(reading.copy, None);
        let article = reading.article();
        assert_eq!(article.source, from_feed(NO_NETWORK));
        assert_eq!(article.title, "Entry g1");
        assert_eq!(article.url, LINK);
        assert_eq!(article.feed_title.as_deref(), Some("Blog"));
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
            assert_eq!(reading.copy, None);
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

        let mut conn = conn_with(entry(Some(LINK), Some("Text of the feed"), None));
        let reading = read(&mut conn, OPTIONS, refuse);
        assert_eq!(reading.copy, None);
        let article = reading.article();
        assert_eq!(article.source, from_feed("its type is application/pdf"));

        let mut conn = conn_with(entry(Some(LINK), None, None));
        let error = read(&mut conn, OPTIONS, refuse).error();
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
        assert_eq!(reading.copy, None);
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
            for options in [OPTIONS, REFRESH, RAW] {
                let reading = read_page(
                    entry(Some(link), Some("Text of the feed"), None),
                    options,
                    &blog_post(),
                );
                assert!(reading.requested.is_empty(), "{:?}", reading.requested);
                assert_eq!(reading.opened, [link]);
                assert!(reading.is_read);
                assert_eq!(reading.copy, None);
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
    fn test_an_entry_removed_during_the_request_is_shown_and_gets_no_copy() {
        for (sql, options, copy) in [
            ("DELETE FROM entries", OPTIONS, None),
            ("DELETE FROM feeds", OPTIONS, None),
            ("DELETE FROM entries", REFRESH, Some(&COPY)),
        ] {
            let path = TempPath::new();
            let mut conn = db::open_migrated(path.path()).unwrap();
            test_support::subscribe(
                &mut conn,
                "https://example.com",
                &[entry(Some(LINK), None, None)],
            );
            if let Some(copy) = copy {
                store_copy(&mut conn, copy);
            }
            let pages = MockPages::new(|_| {
                let other = db::open_migrated(path.path()).unwrap();
                assert_eq!(other.execute(sql, []).unwrap(), 1);
                Ok(page(&blog_post()))
            });
            let browser = MockBrowser::new();

            let outcome =
                read_entry(&mut conn, &pages, &browser, EntryId::new(1), options).unwrap();

            assert!(
                matches!(&outcome, ReadOutcome::Article(article)
                    if article.title == ARTICLE_TITLE
                        && article.feed_title.as_deref() == Some("Blog")),
                "{outcome:?}"
            );
            assert_eq!(test_utils::row_count(&conn, "entry_content"), 0);
        }
    }

    /// SQLite gives the ID of the last entry to the next one inserted, once the
    /// last entry is gone.
    #[test]
    fn test_an_entry_that_took_the_id_during_the_request_is_left_alone() {
        const OTHER: &str = "https://other.example/new";
        let html = blog_post();
        let respond: [&dyn Fn() -> _; 2] = [&|| Ok(page(&html)), &offline];
        for (respond, options) in [
            (respond[0], OPTIONS),
            (respond[0], REFRESH),
            (respond[1], OPTIONS),
        ] {
            let path = TempPath::new();
            let mut conn = db::open_migrated(path.path()).unwrap();
            let first = entry(Some(LINK), Some("Text of the feed"), None);
            test_support::subscribe(&mut conn, "https://example.com", &[first]);

            let reading = read(&mut conn, options, || {
                let mut other = db::open_migrated(path.path()).unwrap();
                let feed_id = entries::get_entry(&other, EntryId::new(1)).unwrap().feed_id;
                feeds::remove_feed(&mut other, feed_id).unwrap();
                let second = entry(Some(OTHER), None, None);
                test_support::subscribe(&mut other, "https://other.example", &[second]);
                respond()
            });

            let stored = entries::get_entry(&conn, EntryId::new(1)).unwrap();
            assert_eq!(stored.url, OTHER);
            assert!(!reading.is_read, "the other entry was marked");
            assert_eq!(reading.copy, None);
            assert_eq!(reading.article().url, LINK);
        }
    }

    #[test]
    fn test_first_reading_stores_the_copy_that_the_second_one_shows() {
        let mut conn = conn_with(entry(Some(LINK), Some("Text of the feed"), None));
        let before = clock::now_unix();

        let reading = read(&mut conn, OPTIONS, || Ok(page(&blog_post())));

        assert_eq!(reading.requested, [LINK]);
        let copy = reading.copy.as_ref().unwrap();
        assert_eq!(copy.title.as_deref(), Some(ARTICLE_TITLE));
        assert_eq!(copy.author.as_deref(), Some("Odile Fixture"));
        assert!(copy.html.contains("six tomato plants"), "{}", copy.html);
        assert!(!copy.html.contains("Subscribe"), "{}", copy.html);
        let dates = before..=clock::now_unix();
        assert!(dates.contains(&i64::try_from(copy.fetched_at).unwrap()));

        let again = read(&mut conn, OPTIONS, offline);

        assert!(again.requested.is_empty(), "{:?}", again.requested);
        assert!(again.is_read);
        assert_eq!(again.copy, reading.copy);
        let fetched_at = copy.fetched_at;
        let (first, second) = (reading.article(), again.article());
        assert_eq!(first.source, TextSource::Page);
        // Only the source differs, and a link to a part of the same page: its
        // address starts from the published link.
        let mut links = first.links;
        assert_eq!(links[2], format!("{FINAL_URL}#watering"));
        links[2] = "https://example.com/post?utm_source=rss#watering".to_string();
        assert_eq!(
            second,
            Article {
                source: TextSource::Copy {
                    fetched_at,
                    reason: None,
                },
                links,
                ..first
            }
        );
        assert_eq!(second.title, ARTICLE_TITLE);
        assert_eq!(second.author.as_deref(), Some("Odile Fixture"));
    }

    /// Showing the copy is a reading like any other.
    #[test]
    fn test_copy_is_shown_without_any_request_and_marks_the_entry() {
        let mut conn = conn_with_copy(entry(Some(LINK), Some("Text of the feed"), None), &COPY);

        let reading = read(&mut conn, OPTIONS, || Ok(page(&blog_post())));

        assert!(reading.requested.is_empty(), "{:?}", reading.requested);
        assert!(reading.is_read);
        assert_eq!(reading.copy, Some(stored(&COPY)));
        let article = reading.article();
        assert_eq!(article.source, test_support::from_copy(None));
        assert!(article.text.starts_with("Text of the copy"));
        assert_eq!(article.links, ["https://example.com/wide"]);
        assert_eq!(article.url, LINK);
        assert_eq!(article.feed_title.as_deref(), Some("Blog"));
        assert_eq!(article.published, Some(test_utils::recent_published()));
    }

    #[test]
    fn test_title_and_author_of_a_copy_follow_the_rules_of_the_page() {
        let by_feed = || FetchedEntry {
            author: Some("Ann Feed".to_string()),
            ..entry(Some(LINK), None, None)
        };
        let unnamed = NewCopy {
            title: None,
            author: None,
            ..COPY
        };
        for (entry, copy, title, author) in [
            (
                entry(Some(LINK), None, None),
                COPY,
                "Title on the page",
                Some("Ada"),
            ),
            (by_feed(), COPY, "Title on the page", Some("Ann Feed")),
            (entry(Some(LINK), None, None), unnamed, "Entry g1", None),
        ] {
            let mut conn = conn_with_copy(entry, &copy);
            let article = read(&mut conn, OPTIONS, offline).article();
            assert_eq!(article.title, title);
            assert_eq!(article.author.as_deref(), author);
        }
    }

    #[test]
    fn test_copy_is_wrapped_to_each_width() {
        let mut conn = conn_with_copy(entry(Some(LINK), None, None), &COPY);
        let mut read_at = |width| {
            let options = ReadOptions { width, ..OPTIONS };
            let article = read(&mut conn, options, offline).article();
            assert!(widest_line(&article.text) <= width, "{}", article.text);
            article.text
        };
        let (narrow, wide) = (read_at(60), read_at(100));
        assert!(narrow.lines().count() > wide.lines().count(), "{narrow}");
        assert_eq!(narrow.replace('\n', " "), wide.replace('\n', " "));
    }

    #[test]
    fn test_copies_do_not_depend_on_the_marking() {
        let unmarked = |options| ReadOptions {
            marking: Marking::LeaveUnchanged,
            ..options
        };
        let mut conn = conn_with(entry(Some(LINK), None, None));

        let first = read(&mut conn, unmarked(OPTIONS), || Ok(page(&blog_post())));
        assert!(!first.is_read);
        assert!(first.copy.is_some());

        let second = read(&mut conn, unmarked(OPTIONS), offline);
        assert!(!second.is_read);
        assert_eq!(second.copy, first.copy);
        assert!(matches!(second.article().source, TextSource::Copy { .. }));

        store_copy(&mut conn, &COPY);
        let refreshed = read(&mut conn, unmarked(REFRESH), || Ok(page(&blog_post())));
        assert!(!refreshed.is_read);
        assert_eq!(refreshed.copy.unwrap().html, first.copy.unwrap().html);
    }

    #[test]
    fn test_refresh_shows_the_page_and_replaces_the_copy() {
        let mut conn = conn_with_copy(entry(Some(LINK), None, None), &COPY);
        let before = clock::now_unix();

        let reading = read(&mut conn, REFRESH, || Ok(page(&blog_post())));

        assert_eq!(reading.requested, [LINK]);
        assert!(reading.is_read);
        let copy = reading.copy.as_ref().unwrap();
        assert!(copy.html.contains("six tomato plants"), "{}", copy.html);
        assert_eq!(copy.title.as_deref(), Some(ARTICLE_TITLE));
        assert_eq!(copy.author.as_deref(), Some("Odile Fixture"));
        assert!(i64::try_from(copy.fetched_at).unwrap() >= before);
        let article = reading.article();
        assert_eq!(article.source, TextSource::Page);
        assert_eq!(article.title, ARTICLE_TITLE);
        assert!(article.text.contains("six tomato plants"));
    }

    /// The feed has a text too, but the copy is the article.
    #[test]
    fn test_refresh_that_fails_shows_the_old_copy_with_the_reason() {
        let shell = fixture("reading/script-shell.html");
        let respond: [(&dyn Fn() -> _, _); 2] =
            [(&offline, NO_NETWORK), (&|| Ok(page(&shell)), NO_ARTICLE)];
        for (respond, reason) in respond {
            let with_text = entry(Some(LINK), Some("Text of the feed"), None);
            let mut conn = conn_with_copy(with_text, &COPY);

            let reading = read(&mut conn, REFRESH, respond);

            assert_eq!(reading.requested, [LINK]);
            assert!(reading.is_read);
            assert_eq!(reading.copy, Some(stored(&COPY)));
            let article = reading.article();
            assert_eq!(article.source, test_support::from_copy(Some(reason)));
            assert_eq!(article.title, "Title on the page");
            assert_eq!(article.author.as_deref(), Some("Ada"));
            assert!(article.text.starts_with("Text of the copy"));
        }
    }

    #[test]
    fn test_refresh_without_a_copy_is_a_first_reading() {
        let with_text = || entry(Some(LINK), Some("Text of the feed"), None);

        let reading = read_page(with_text(), REFRESH, &blog_post());
        assert_eq!(reading.requested, [LINK]);
        assert!(reading.copy.is_some());
        assert_eq!(reading.article().source, TextSource::Page);

        let reading = read_offline(with_text(), REFRESH);
        assert_eq!(reading.requested, [LINK]);
        assert_eq!(reading.copy, None);
        assert_eq!(reading.article().source, from_feed(NO_NETWORK));
    }

    #[test]
    fn test_entry_read_from_the_feed_requests_its_page_the_next_time() {
        let mut conn = conn_with(entry(Some(LINK), Some("Text of the feed"), None));

        let first = read(&mut conn, OPTIONS, offline);
        assert_eq!(first.copy, None);
        assert_eq!(first.article().text, "Text of the feed");

        let second = read(&mut conn, OPTIONS, || Ok(page(&blog_post())));
        assert_eq!(second.requested, [LINK]);
        assert!(second.copy.is_some());
        assert_eq!(second.article().source, TextSource::Page);
    }

    #[test]
    fn test_raw_neither_uses_nor_changes_the_copy() {
        // Raw wins over a refresh.
        let both = ReadOptions {
            refresh: true,
            ..RAW
        };
        for options in [RAW, both] {
            let mut conn = conn_with_copy(entry(Some(LINK), None, None), &COPY);

            let failed = read(&mut conn, options, offline);
            assert_eq!(failed.requested, [LINK]);
            assert_eq!(failed.copy, Some(stored(&COPY)));
            let error = failed.error();
            assert!(matches!(error, MetroError::Network(_)), "{error:?}");

            let reading = read(&mut conn, options, || Ok(page(&blog_post())));
            assert_eq!(reading.requested, [LINK]);
            assert_eq!(reading.copy, Some(stored(&COPY)));
            let article = reading.article();
            assert_eq!(article.source, TextSource::Page);
            assert_eq!(article.title, "Entry g1");
            assert_eq!(article.author, None);
            assert!(article.text.contains("Subscribe"), "{}", article.text);
        }
    }

    /// Such a copy is never stored, but another version could have stored it.
    #[test]
    fn test_copy_that_shows_nothing_gives_way_to_the_feed_until_it_is_refreshed() {
        let broken = NewCopy {
            html: INVISIBLE,
            ..COPY
        };
        let with_text = entry(Some(LINK), Some("Text of the feed"), None);
        let mut conn = conn_with_copy(with_text, &broken);

        let reading = read(&mut conn, OPTIONS, || Ok(page(&blog_post())));
        assert!(reading.requested.is_empty(), "{:?}", reading.requested);
        assert_eq!(reading.copy, Some(stored(&broken)));
        assert_eq!(reading.article().source, from_feed(NO_ARTICLE));

        // The error of the page wins over that of the copy.
        let reading = read(&mut conn, REFRESH, offline);
        assert_eq!(reading.article().source, from_feed(NO_NETWORK));

        let reading = read(&mut conn, REFRESH, || Ok(page(&blog_post())));
        assert_ne!(reading.copy, Some(stored(&broken)));
        assert_eq!(reading.article().source, TextSource::Page);

        let mut conn = conn_with_copy(entry(Some(LINK), None, None), &broken);
        let error = read(&mut conn, OPTIONS, offline).error();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.starts_with(NO_ARTICLE) && message.contains("`metro open e1`")),
            "{error:?}"
        );
    }

    #[test]
    fn test_copy_is_not_stored_when_the_marking_fails() {
        let mut conn = conn_with(entry(Some(LINK), None, None));
        conn.execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON entries \
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();

        let reading = read(&mut conn, OPTIONS, || Ok(page(&blog_post())));

        assert_eq!(reading.copy, None);
        let error = reading.error();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
    }
}
