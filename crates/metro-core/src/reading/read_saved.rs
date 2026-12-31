//! Reading a saved item: its article as text, or its page in the browser.
//!
//! [`read_saved_item`] goes through these steps, and stops at the first that
//! shows the item:
//!
//! 1. A link to a site that opens in the browser is opened there, as for an
//!    entry. This only depends on the URL. An item that was given a copy before
//!    its site was one of them is opened too.
//! 2. With the raw option, the whole page is downloaded and rendered. No other
//!    step follows.
//! 3. The copy of the item is rendered, unless a refresh is asked for.
//! 4. The page is downloaded, and its article is extracted and rendered. If it
//!    gives no text during a refresh, the copy is shown after all.
//!
//! # Refresh
//!
//! The new article replaces the copy that the item has, with its title, its
//! author and its date, once it has been rendered without an error. The copy is
//! looked for again in the transaction that replaces it: it can have expired
//! during the request, and a refresh gives no copy to an item without one. The
//! copy and the read state change together.
//!
//! # Title, author and address
//!
//! The title is always that of the item, which the user may have chosen. The
//! author is the one the extracted article names, so there is none with the raw
//! option. The address is the URL as it was saved. The relative links of a copy
//! are absolute already, but for those to a part of the same page, which are
//! resolved against that URL.

use rusqlite::{Connection, TransactionBehavior};

use super::{
    open::{self, Marking},
    read::{Article, ReadOptions, ReadOutcome},
    text::{self, FoundText},
};
use crate::{
    MetroError,
    browser::Browser,
    db::clock,
    http::page::PageFetcher,
    models::SavedItemId,
    sites,
    store::{
        content,
        entries::ReadState,
        saved::{self, ItemSelection, SavedItemInfo},
    },
};

/// Get the text of a saved item, or open its URL in the browser if its site
/// always opens there. Then mark the item as `options.marking` says.
///
/// The [module documentation](crate::reading) gives the order of the sources.
/// No lock is held on the database during the request or while the browser is
/// launched. An item removed in the meantime is shown all the same. The entry
/// that the item was saved from does not change. `conn` must be a migrated
/// connection.
///
/// # Errors
///
/// The item and its copy are unchanged in any of these cases:
///
/// - [`MetroError::NotFound`] if no item exists with the given ID.
/// - [`MetroError::Network`] if the page cannot be downloaded, and there is no
///   copy to show. For an item without a copy, the message also suggests asking
///   for one when saving.
/// - [`MetroError::Generic`] if the page is not HTML or holds no readable
///   article, and there is no copy to show.
/// - [`MetroError::Generic`] if the copy cannot be shown.
/// - [`MetroError::Generic`] if the site opens in the browser and no browser
///   can be launched. The message holds the URL.
/// - [`MetroError::Generic`] if a database operation fails.
///
/// With the raw option, the copy does not count. The message of a page or a
/// copy that cannot be shown suggests `metro open`.
pub fn read_saved_item<P: PageFetcher, B: Browser>(
    conn: &mut Connection,
    pages: &P,
    browser: &B,
    id: SavedItemId,
    options: ReadOptions,
) -> Result<ReadOutcome, MetroError> {
    let SavedItemInfo { item, cached, .. } = saved::get_item(conn, id)?;
    if sites::opens_in_browser(&item.url) {
        return open::open_saved_item(conn, browser, id, options.marking).map(ReadOutcome::Opened);
    }

    let copy = if options.raw {
        None
    } else {
        content::load_item_copy(conn, id)?
    };
    let found = text::copy_or_page(pages, &item.url, copy, options)
        .map_err(|error| suggest_other_ways(error, id, cached))?;

    write_changes(conn, id, &found, options)?;
    Ok(ReadOutcome::Article(Article {
        title: item.title,
        url: item.url,
        feed_title: None,
        author: found.byline,
        published: None,
        source: found.source,
        text: found.rendered.text,
        links: found.rendered.links,
    }))
}

/// Replace the copy of an item that was refreshed, and mark the item, in one
/// transaction.
fn write_changes(
    conn: &mut Connection,
    id: SavedItemId,
    found: &FoundText,
    options: ReadOptions,
) -> Result<(), MetroError> {
    let new_copy = found.new_copy().filter(|_| options.refresh);
    if new_copy.is_none() && options.marking == Marking::LeaveUnchanged {
        return Ok(());
    }
    // Returning early drops the transaction, which rolls it back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(copy) = new_copy
        && content::load_item_copy(&tx, id)?.is_some()
    {
        // The page has been downloaded by now: this is the date of the copy.
        content::store_item_copy(&tx, id, &copy, clock::now_unix())?;
    }
    if options.marking == Marking::MarkRead {
        open::unless_removed(saved::mark_in(
            &tx,
            ItemSelection::Ids(&[id]),
            ReadState::Read,
        ))?;
    }
    tx.commit()?;
    Ok(())
}

/// Add to the error of an item how to read it all the same: in the browser,
/// and next time from a copy.
///
/// A copy is only suggested for an item without one whose page could not be
/// downloaded. It would not help with a page that holds no article, since none
/// could be made.
fn suggest_other_ways(error: MetroError, id: SavedItemId, cached: bool) -> MetroError {
    match text::suggest_browser(error, id) {
        MetroError::Network(message) if !cached => MetroError::Network(format!(
            "{message}; to keep a copy for offline reading, save its link with \
             `metro save --cache`"
        )),
        error => error,
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::{
        db,
        http::page::Page,
        models::EntryId,
        parse::FetchedEntry,
        reading::{OpenedLink, TextSource, test_support},
        store::content::{NewCopy, StoredCopy},
        test_utils::{self, MockBrowser, MockPages, TempPath},
    };

    const LINK: &str = "https://example.com/post?utm_source=rss#part";
    /// Where [`LINK`] leads after a redirect.
    const FINAL_URL: &str = "https://garden.example/2026/tomatoes";
    const VIDEO: &str = "https://youtu.be/abcdefghijk?t=120";
    const WIKIPEDIA: &str = "https://en.wikipedia.org/wiki/Currency";
    const TITLE: &str = "To read";
    const NO_ARTICLE: &str = "the page holds no readable article";
    const NO_NETWORK: &str = "no network in this test";
    /// A date that no test gets from the clock.
    const EARLIER: i64 = 1_000;

    const COPY: NewCopy<'static> = NewCopy {
        title: Some("Title on the page"),
        author: Some("Ada"),
        html: "<p>Text of the copy, which is long enough to take several lines in a narrow \
               terminal, and fewer lines in a <a href=\"https://example.com/wide\">wide</a> \
               one, because it goes on for some time without saying anything else.</p>",
    };

    const OPTIONS: ReadOptions = ReadOptions {
        raw: false,
        refresh: false,
        width: 60,
        marking: Marking::MarkRead,
    };
    const REFRESH: ReadOptions = ReadOptions {
        refresh: true,
        ..OPTIONS
    };
    const RAW: ReadOptions = ReadOptions {
        raw: true,
        ..OPTIONS
    };

    fn fixture(name: &str) -> String {
        String::from_utf8(test_utils::load_fixture(name).unwrap()).unwrap()
    }

    fn blog_post() -> Page {
        page(&fixture("reading/blog-post.html"))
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

    /// A database whose only item, s1, has this URL, the title [`TITLE`] and no
    /// copy.
    fn conn_with_item(url: &str) -> (Connection, SavedItemId) {
        let mut conn = test_utils::test_conn();
        let id = test_support::save_item(&mut conn, url, TITLE, None);
        (conn, id)
    }

    /// The same, with the copy [`COPY`] made at [`EARLIER`].
    fn conn_with_copy(url: &str) -> (Connection, SavedItemId) {
        let (mut conn, id) = conn_with_item(url);
        store_copy(&mut conn, id, &COPY);
        (conn, id)
    }

    fn store_copy(conn: &mut Connection, id: SavedItemId, copy: &NewCopy<'_>) {
        let tx = conn.transaction().unwrap();
        content::store_item_copy(&tx, id, copy, EARLIER).unwrap();
        tx.commit().unwrap();
    }

    fn stored_copy(conn: &Connection, id: SavedItemId) -> Option<StoredCopy> {
        content::load_item_copy(conn, id).unwrap()
    }

    /// Assert that the item still has the copy of [`conn_with_copy`].
    #[track_caller]
    fn assert_copy_unchanged(conn: &Connection, id: SavedItemId) {
        let copy = stored_copy(conn, id).unwrap();
        assert_eq!(copy.html, COPY.html);
        assert_eq!(copy.title.as_deref(), COPY.title);
        assert_eq!(copy.author.as_deref(), COPY.author);
        assert_eq!(copy.fetched_at, EARLIER.unsigned_abs());
    }

    /// When the delay of the copy of an item started.
    fn expires_from(conn: &Connection, id: SavedItemId) -> Option<i64> {
        conn.query_row(
            "SELECT expires_from FROM saved_content WHERE saved_item_id = ?1",
            params![id.inner()],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn from_copy(reason: Option<&str>) -> TextSource {
        TextSource::Copy {
            fetched_at: EARLIER.unsigned_abs(),
            reason: reason.map(str::to_string),
        }
    }

    /// What reading an item gave, and what it did.
    struct Reading {
        result: Result<ReadOutcome, MetroError>,
        requested: Vec<String>,
        opened: Vec<String>,
        is_read: bool,
    }

    impl Reading {
        /// The article, after a check of the pages requested, and that the item
        /// was marked and the browser not launched.
        #[track_caller]
        fn article(self, requested: &[&str]) -> Article {
            assert_eq!(self.requested, requested);
            assert!(self.opened.is_empty(), "{:?}", self.opened);
            assert!(self.is_read, "not marked");
            match self.result.unwrap() {
                ReadOutcome::Article(article) => article,
                ReadOutcome::Opened(link) => panic!("opened {link:?}"),
            }
        }

        /// The error, after a check that the page of [`LINK`] was requested, and
        /// that nothing was shown nor marked.
        #[track_caller]
        fn error(self) -> MetroError {
            assert_eq!(self.requested, [LINK]);
            assert!(self.opened.is_empty(), "{:?}", self.opened);
            assert!(!self.is_read, "marked although nothing was shown");
            self.result.unwrap_err()
        }
    }

    /// Read an item with these answers of the network.
    fn read(
        conn: &mut Connection,
        id: SavedItemId,
        options: ReadOptions,
        respond: impl Fn() -> Result<Page, MetroError>,
    ) -> Reading {
        let pages = MockPages::new(|_| respond());
        let browser = MockBrowser::new();
        let result = read_saved_item(conn, &pages, &browser, id, options);
        Reading {
            result,
            requested: pages.urls(),
            opened: browser.urls(),
            is_read: test_support::is_item_read(conn, id),
        }
    }

    #[test]
    fn test_copy_is_shown_without_any_request() {
        let (mut conn, id) = conn_with_copy(LINK);

        let article = read(&mut conn, id, OPTIONS, || Ok(blog_post())).article(&[]);

        assert_eq!(article.source, from_copy(None));
        assert!(article.text.starts_with("Text of the copy"));
        assert_eq!(article.links, ["https://example.com/wide"]);
        // The title is that of the item, not the one of the copy.
        assert_eq!(article.title, TITLE);
        assert_eq!(article.author.as_deref(), Some("Ada"));
        assert_eq!(article.url, LINK);
        assert_eq!(article.feed_title, None);
        assert_eq!(article.published, None);
        assert_copy_unchanged(&conn, id);
    }

    #[test]
    fn test_copy_is_wrapped_to_each_width() {
        let (mut conn, id) = conn_with_copy(LINK);
        let mut read_at = |width| {
            let options = ReadOptions { width, ..OPTIONS };
            let article = read(&mut conn, id, options, offline).article(&[]);
            let widest = article.text.lines().map(|line| line.chars().count()).max();
            assert!(widest <= Some(width), "{}", article.text);
            article.text
        };
        let (narrow, wide) = (read_at(60), read_at(100));
        assert!(narrow.lines().count() > wide.lines().count(), "{narrow}");
        assert_eq!(narrow.replace('\n', " "), wide.replace('\n', " "));
    }

    /// Links to a part of the same page are the only relative ones of a copy.
    #[test]
    fn test_relative_links_of_a_copy_start_from_the_saved_url() {
        let (mut conn, id) = conn_with_item("https://example.com/post");
        let html = "<p>See <a href=\"#notes\">the notes</a>.</p>";
        store_copy(&mut conn, id, &NewCopy { html, ..COPY });
        let article = read(&mut conn, id, OPTIONS, offline).article(&[]);
        assert_eq!(article.links, ["https://example.com/post#notes"]);
    }

    #[test]
    fn test_item_without_a_copy_is_read_from_its_page_and_gets_none() {
        for options in [OPTIONS, REFRESH] {
            let (mut conn, id) = conn_with_item(LINK);
            let article = read(&mut conn, id, options, || Ok(blog_post())).article(&[LINK]);

            assert_eq!(article.source, TextSource::Page);
            assert_eq!(article.title, TITLE);
            assert_eq!(article.url, LINK);
            assert_eq!(article.author.as_deref(), Some("Odile Fixture"));
            assert_eq!(article.feed_title, None);
            assert_eq!(article.published, None);
            assert!(article.text.contains("six tomato plants"));
            assert!(!article.text.contains("Subscribe"), "{}", article.text);
            assert_eq!(article.links[0], "https://garden.example/2026/lamps");
            assert_eq!(stored_copy(&conn, id), None);
        }
    }

    #[test]
    fn test_unavailable_page_without_a_copy_suggests_the_browser_and_a_copy() {
        for options in [OPTIONS, REFRESH, RAW] {
            let (mut conn, id) = conn_with_item(LINK);
            let error = read(&mut conn, id, options, offline).error();
            assert!(
                matches!(&error, MetroError::Network(message)
                    if message.starts_with(NO_NETWORK)
                        && message.contains("`metro open s1`")
                        && message.contains("`metro save --cache`")),
                "{error:?}"
            );
        }
    }

    /// No copy could be made of these pages, so none is suggested.
    #[test]
    fn test_page_without_an_article_suggests_the_browser_only() {
        let shell = fixture("reading/script-shell.html");
        let not_html = "its type is application/pdf";
        for options in [OPTIONS, REFRESH] {
            let (mut conn, id) = conn_with_item(LINK);
            for (error, reason) in [
                (
                    read(&mut conn, id, options, || Ok(page(&shell))).error(),
                    NO_ARTICLE,
                ),
                (
                    read(&mut conn, id, options, || {
                        Err(MetroError::Generic(not_html.to_string()))
                    })
                    .error(),
                    not_html,
                ),
            ] {
                assert!(
                    matches!(&error, MetroError::Generic(message)
                        if message.starts_with(reason)
                            && message.contains("`metro open s1`")
                            && !message.contains("--cache")),
                    "{error:?}"
                );
            }
        }
    }

    #[test]
    fn test_refresh_shows_the_page_and_replaces_the_copy() {
        let (mut conn, id) = conn_with_copy(LINK);
        let before = clock::now_unix();

        let article = read(&mut conn, id, REFRESH, || Ok(blog_post())).article(&[LINK]);

        assert_eq!(article.source, TextSource::Page);
        assert_eq!(article.title, TITLE);
        assert_eq!(article.author.as_deref(), Some("Odile Fixture"));
        assert!(article.text.contains("six tomato plants"));

        let copy = stored_copy(&conn, id).unwrap();
        assert!(copy.html.contains("six tomato plants"), "{}", copy.html);
        assert!(!copy.html.contains("Subscribe"), "{}", copy.html);
        assert_eq!(
            copy.title.as_deref(),
            Some("Growing tomatoes on a night train")
        );
        assert_eq!(copy.author.as_deref(), Some("Odile Fixture"));
        let dates = before..=clock::now_unix();
        assert!(dates.contains(&i64::try_from(copy.fetched_at).unwrap()));

        // The next reading shows the new copy, as the page was shown.
        let again = read(&mut conn, id, OPTIONS, offline).article(&[]);
        assert_eq!(again.text, article.text);
        assert_eq!(again.author, article.author);
    }

    #[test]
    fn test_refresh_that_fails_shows_the_old_copy_with_the_reason() {
        let shell = fixture("reading/script-shell.html");
        let (mut conn, id) = conn_with_copy(LINK);
        for (reading, reason) in [
            (read(&mut conn, id, REFRESH, offline), NO_NETWORK),
            (
                read(&mut conn, id, REFRESH, || Ok(page(&shell))),
                NO_ARTICLE,
            ),
        ] {
            let article = reading.article(&[LINK]);
            assert_eq!(article.source, from_copy(Some(reason)));
            assert_eq!(article.author.as_deref(), Some("Ada"));
            assert!(article.text.starts_with("Text of the copy"));
        }
        assert_copy_unchanged(&conn, id);
    }

    /// Such a copy is never stored, but another version could refuse one.
    #[test]
    fn test_copy_that_shows_nothing_is_an_error_until_it_is_refreshed() {
        let (mut conn, id) = conn_with_item(LINK);
        let html = "<p><img src=/pixel.png></p>";
        store_copy(&mut conn, id, &NewCopy { html, ..COPY });

        let pages = MockPages::new(|_| Ok(blog_post()));
        let error =
            read_saved_item(&mut conn, &pages, &MockBrowser::new(), id, OPTIONS).unwrap_err();
        assert!(pages.urls().is_empty(), "{:?}", pages.urls());
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.starts_with(NO_ARTICLE) && message.contains("`metro open s1`")),
            "{error:?}"
        );
        // The error of the page wins over that of the copy.
        let error = read(&mut conn, id, REFRESH, offline).error();
        assert!(
            matches!(&error, MetroError::Network(message)
                if message.starts_with(NO_NETWORK) && !message.contains("--cache")),
            "{error:?}"
        );

        let article = read(&mut conn, id, REFRESH, || Ok(blog_post())).article(&[LINK]);
        assert_eq!(article.source, TextSource::Page);
    }

    #[test]
    fn test_raw_shows_the_whole_page_and_leaves_the_copy_alone() {
        // Raw wins over a refresh.
        let both = ReadOptions {
            refresh: true,
            ..RAW
        };
        for options in [RAW, both] {
            let (mut conn, id) = conn_with_copy(LINK);

            let error = read(&mut conn, id, options, offline).error();
            assert!(
                matches!(&error, MetroError::Network(message)
                    if message.contains("`metro open s1`") && !message.contains("--cache")),
                "{error:?}"
            );

            let article = read(&mut conn, id, options, || Ok(blog_post())).article(&[LINK]);
            assert_eq!(article.source, TextSource::Page);
            assert_eq!(article.title, TITLE);
            assert_eq!(article.author, None);
            for part in ["Subscribe", "six tomato plants", "Legal notice"] {
                assert!(article.text.contains(part), "{part}");
            }
            assert_copy_unchanged(&conn, id);
        }
    }

    /// The copy of these items was made before their site opened in the
    /// browser.
    #[test]
    fn test_videos_and_wikipedia_open_in_the_browser() {
        for url in [VIDEO, WIKIPEDIA] {
            for options in [OPTIONS, REFRESH, RAW] {
                let (mut conn, id) = conn_with_copy(url);
                let reading = read(&mut conn, id, options, || Ok(blog_post()));
                assert!(reading.requested.is_empty(), "{:?}", reading.requested);
                assert_eq!(reading.opened, [url]);
                assert!(reading.is_read);
                assert_eq!(
                    reading.result.unwrap(),
                    ReadOutcome::Opened(OpenedLink {
                        title: TITLE.to_string(),
                        url: url.to_string(),
                    })
                );
                assert_copy_unchanged(&conn, id);
            }
        }
    }

    #[test]
    fn test_item_can_keep_its_state() {
        for (url, options) in [(LINK, OPTIONS), (LINK, REFRESH), (LINK, RAW), (VIDEO, RAW)] {
            let unmarked = ReadOptions {
                marking: Marking::LeaveUnchanged,
                ..options
            };
            let (mut conn, id) = conn_with_copy(url);
            let reading = read(&mut conn, id, unmarked, || Ok(blog_post()));
            reading.result.unwrap();
            assert!(!reading.is_read, "{url} {options:?}");
            assert_eq!(expires_from(&conn, id), None);
            // A refresh replaces the copy all the same.
            let replaced = stored_copy(&conn, id).unwrap().html != COPY.html;
            assert_eq!(replaced, options.refresh, "{url} {options:?}");
        }
    }

    #[test]
    fn test_first_reading_starts_the_delay_and_the_next_ones_do_not_restart_it() {
        for options in [OPTIONS, REFRESH] {
            let (mut conn, id) = conn_with_copy(LINK);
            let before = clock::now_unix();
            read(&mut conn, id, options, || Ok(blog_post())).article(&requests_of(options));
            let started = expires_from(&conn, id);
            assert!(started >= Some(before), "{started:?}");

            conn.execute("UPDATE saved_content SET expires_from = ?1", [EARLIER])
                .unwrap();
            for again in [OPTIONS, REFRESH] {
                read(&mut conn, id, again, || Ok(blog_post())).article(&requests_of(again));
                assert_eq!(expires_from(&conn, id), Some(EARLIER), "{again:?}");
            }
        }
    }

    /// The pages requested to read an item with a copy.
    fn requests_of(options: ReadOptions) -> Vec<&'static str> {
        if options.refresh { vec![LINK] } else { vec![] }
    }

    /// The feed has a text and an unread entry: neither plays a part.
    #[test]
    fn test_item_saved_from_an_entry_has_its_own_text_and_state() {
        let mut conn = test_utils::test_conn();
        let entry = FetchedEntry {
            content: Some("Text of the feed".to_string()),
            ..test_utils::entry("g1", Some(LINK))
        };
        test_support::subscribe(&mut conn, "https://example.com", &[entry]);
        let id = test_support::save_item(&mut conn, LINK, TITLE, Some(EntryId::new(1)));

        let error = read(&mut conn, id, OPTIONS, offline).error();
        assert!(matches!(error, MetroError::Network(_)), "{error:?}");

        let article = read(&mut conn, id, OPTIONS, || Ok(blog_post())).article(&[LINK]);
        assert_eq!(article.feed_title, None);
        assert_eq!(article.published, None);
        assert!(!test_support::is_read(&conn, 1));
    }

    #[test]
    fn test_unknown_item_is_not_found_and_requests_nothing() {
        let (mut conn, _) = conn_with_item(LINK);
        let pages = MockPages::new(|_| Ok(blog_post()));
        let browser = MockBrowser::new();

        let error = read_saved_item(&mut conn, &pages, &browser, SavedItemId::new(999), OPTIONS)
            .unwrap_err();

        assert!(
            matches!(&error, MetroError::NotFound(message) if message.contains("s999")),
            "{error:?}"
        );
        assert!(pages.urls().is_empty(), "a page was requested");
        assert!(browser.urls().is_empty(), "a browser was launched");
    }

    /// Read the only item of a database while another process runs `sql`, which
    /// changes one row. It could not write if the reader held a lock during the
    /// request.
    fn read_during(
        options: ReadOptions,
        copy: Option<&NewCopy<'_>>,
        sql: &str,
    ) -> (Connection, TempPath, Article) {
        let path = TempPath::new();
        let mut conn = db::open_migrated(path.path()).unwrap();
        let id = test_support::save_item(&mut conn, LINK, TITLE, None);
        if let Some(copy) = copy {
            store_copy(&mut conn, id, copy);
        }
        let pages = MockPages::new(|_| {
            let other = db::open_migrated(path.path()).unwrap();
            assert_eq!(other.execute(sql, []).unwrap(), 1);
            Ok(blog_post())
        });
        let outcome = read_saved_item(&mut conn, &pages, &MockBrowser::new(), id, options);
        match outcome.unwrap() {
            ReadOutcome::Article(article) => (conn, path, article),
            ReadOutcome::Opened(link) => panic!("opened {link:?}"),
        }
    }

    #[test]
    fn test_item_removed_during_the_request_is_still_shown() {
        let sql = "DELETE FROM saved_items";
        for (options, copy) in [(OPTIONS, None), (REFRESH, Some(&COPY))] {
            let (conn, _path, article) = read_during(options, copy, sql);
            assert_eq!(article.title, TITLE);
            assert_eq!(article.source, TextSource::Page);
            assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
        }
    }

    #[test]
    fn test_copy_that_expires_during_the_request_is_not_made_again() {
        let sql = "DELETE FROM saved_content";
        let (conn, _path, article) = read_during(REFRESH, Some(&COPY), sql);
        assert_eq!(article.source, TextSource::Page);
        assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
        assert!(test_support::is_item_read(&conn, SavedItemId::new(1)));
    }

    #[test]
    fn test_copy_made_during_the_request_is_only_replaced_by_a_refresh() {
        let sql = "INSERT INTO saved_content (saved_item_id, html, fetched_at) \
                   VALUES (1, '<p>Copy of another process</p>', 1000)";
        for (options, replaced) in [(OPTIONS, false), (REFRESH, true)] {
            let (conn, _path, article) = read_during(options, None, sql);
            assert_eq!(article.source, TextSource::Page);
            let copy = stored_copy(&conn, SavedItemId::new(1)).unwrap();
            assert_eq!(copy.html.contains("six tomato plants"), replaced);
        }
    }
}
