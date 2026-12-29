//! Opening an entry or the site of a feed in the browser.

use rusqlite::Connection;

use crate::{
    MetroError,
    browser::{self, Browser},
    models::{EntryId, FeedId},
    store::{
        entries::{self, EntrySelection, ReadState},
        feeds,
    },
};

/// What happens to the read state of an entry once it has been shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Marking {
    /// The entry becomes read.
    #[default]
    MarkRead,
    /// The entry keeps its state.
    LeaveUnchanged,
}

/// A link that the browser was launched with.
///
/// Both fields are remote text, as stored: a frontend must filter their control
/// characters before showing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedLink {
    /// Title of the entry or of the feed. Empty for an entry without one.
    pub title: String,
    /// The link as published.
    pub url: String,
}

/// Open the link of an entry in the browser, then mark the entry as `marking`
/// says.
///
/// The browser receives the published link with its query and fragment, as the
/// URL parser writes it. No lock is held on the database while the browser is
/// launched. `conn` must be a migrated connection.
///
/// # Errors
///
/// The entry is unchanged in any of these cases:
///
/// - [`MetroError::NotFound`] if no entry exists with the given ID.
/// - [`MetroError::Generic`] if the entry has no link, if its link is not an
///   absolute `http(s)` URL, or if no browser can be launched. That last
///   message holds the URL.
/// - [`MetroError::Generic`] if a database operation fails. When it is the
///   marking, the browser has already been launched.
pub fn open_entry<B: Browser>(
    conn: &mut Connection,
    browser: &B,
    id: EntryId,
    marking: Marking,
) -> Result<OpenedLink, MetroError> {
    let entry = entries::get_entry(conn, id)?;
    let link = entry
        .link()
        .ok_or_else(|| MetroError::Generic(format!("entry {id} has no link")))?;
    browser::open_link(browser, link)?;
    if marking == Marking::MarkRead {
        mark_read(conn, id)?;
    }
    Ok(OpenedLink {
        title: entry.title,
        url: entry.url,
    })
}

/// Open the site of a feed in the browser. No entry changes.
///
/// `conn` must be a migrated connection.
///
/// # Errors
///
/// - [`MetroError::NotFound`] if no feed exists with the given ID.
/// - [`MetroError::Generic`] if the feed's site is not an absolute `http(s)`
///   URL, if no browser can be launched (the message holds the URL), or if the
///   database query fails.
pub fn open_feed_site<B: Browser>(
    conn: &Connection,
    browser: &B,
    id: FeedId,
) -> Result<OpenedLink, MetroError> {
    let feed = feeds::get_feed_info(conn, id)?;
    browser::open_link(browser, &feed.site_url)?;
    Ok(OpenedLink {
        title: feed.title,
        url: feed.site_url,
    })
}

/// Mark an entry that has just been shown as read.
///
/// Another process can prune the entry or remove its feed in the meantime. The
/// user has seen it all the same, so there is nothing left to mark and no
/// error to report.
fn mark_read(conn: &mut Connection, id: EntryId) -> Result<(), MetroError> {
    match entries::mark(conn, EntrySelection::Ids(&[id]), ReadState::Read) {
        Ok(_) | Err(MetroError::NotFound(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::io;

    use ::url::Url;

    use super::*;
    use crate::{
        db,
        feed_sync::{self, SubscribeOptions},
        models::FeedKind,
        test_utils::{self, MockBrowser, TempPath},
    };

    const LINK: &str = "https://example.com/post?id=1&utm_source=rss#part";
    const SITE: &str = "https://example.com/blog/?lang=en";

    /// Subscribe to feed f1, whose entries e1, e2… have these links. They are
    /// stored by the code that stores every fetched entry.
    fn subscribe(conn: &mut Connection, site_url: &str, links: &[Option<&str>]) {
        let fetcher = test_utils::url_fetcher(|_| {
            let entries = links
                .iter()
                .enumerate()
                .map(|(index, link)| test_utils::entry(&format!("g{}", index + 1), *link))
                .collect();
            Ok(test_utils::modified(
                FeedKind::Rss,
                Some("Blog"),
                Some(site_url),
                entries,
            ))
        });
        feed_sync::subscribe_feed(
            conn,
            &fetcher,
            "https://example.com/feed.xml",
            &SubscribeOptions::default(),
        )
        .unwrap();
    }

    fn conn_with_links(links: &[Option<&str>]) -> Connection {
        let mut conn = test_utils::test_conn();
        subscribe(&mut conn, SITE, links);
        conn
    }

    fn is_read(conn: &Connection, id: u64) -> bool {
        entries::get_entry(conn, EntryId::new(id))
            .unwrap()
            .is_read()
    }

    #[test]
    fn test_an_entry_opens_at_its_exact_link_and_becomes_read() {
        let mut conn = conn_with_links(&[Some("https://example.com/other"), Some(LINK)]);
        let browser = MockBrowser::new();

        let opened = open_entry(&mut conn, &browser, EntryId::new(2), Marking::default()).unwrap();

        assert_eq!(browser.urls(), [LINK]);
        assert_eq!(opened.title, "Entry g2");
        assert_eq!(opened.url, LINK);
        assert!(is_read(&conn, 2));
        assert!(!is_read(&conn, 1));
    }

    #[test]
    fn test_an_entry_can_keep_its_state() {
        let mut conn = conn_with_links(&[Some(LINK)]);
        let browser = MockBrowser::new();
        let id = EntryId::new(1);

        open_entry(&mut conn, &browser, id, Marking::LeaveUnchanged).unwrap();
        assert_eq!(browser.urls(), [LINK]);
        assert!(!is_read(&conn, 1));

        // It does not make a read entry unread either.
        open_entry(&mut conn, &browser, id, Marking::MarkRead).unwrap();
        open_entry(&mut conn, &browser, id, Marking::LeaveUnchanged).unwrap();
        assert!(is_read(&conn, 1));
    }

    #[test]
    fn test_an_entry_without_a_link_is_a_generic_error() {
        let mut conn = conn_with_links(&[None, Some(" \n")]);
        for id in [1, 2] {
            let browser = MockBrowser::new();
            let error =
                open_entry(&mut conn, &browser, EntryId::new(id), Marking::MarkRead).unwrap_err();
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
            assert_eq!(error.into_message(), format!("entry e{id} has no link"));
            assert!(browser.urls().is_empty(), "a browser was launched");
            assert!(!is_read(&conn, id));
        }
    }

    #[test]
    fn test_other_schemes_are_refused_and_mark_nothing() {
        let mut conn = conn_with_links(&[Some("file:///etc/passwd"), Some("javascript:alert(1)")]);
        for id in [1, 2] {
            let browser = MockBrowser::new();
            let error =
                open_entry(&mut conn, &browser, EntryId::new(id), Marking::MarkRead).unwrap_err();
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
            assert!(browser.urls().is_empty(), "e{id}");
            assert!(!is_read(&conn, id), "e{id}");
        }
    }

    #[test]
    fn test_a_missing_browser_gives_the_url_and_marks_nothing() {
        let mut conn = conn_with_links(&[Some(LINK)]);
        let browser = MockBrowser::missing();

        let error =
            open_entry(&mut conn, &browser, EntryId::new(1), Marking::MarkRead).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(error.to_string().contains(LINK), "{error}");
        assert!(!is_read(&conn, 1));

        let error = open_feed_site(&conn, &browser, FeedId::new(1)).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(error.to_string().contains(SITE), "{error}");
    }

    #[test]
    fn test_unknown_ids_are_not_found() {
        let mut conn = conn_with_links(&[Some(LINK)]);
        let browser = MockBrowser::new();

        let error =
            open_entry(&mut conn, &browser, EntryId::new(999), Marking::MarkRead).unwrap_err();
        assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
        assert!(error.to_string().contains("e999"), "{error}");

        let error = open_feed_site(&conn, &browser, FeedId::new(999)).unwrap_err();
        assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
        assert!(error.to_string().contains("f999"), "{error}");
        assert!(browser.urls().is_empty(), "a browser was launched");
    }

    #[test]
    fn test_a_feed_opens_at_its_site_and_marks_nothing() {
        let conn = conn_with_links(&[Some(LINK)]);
        let browser = MockBrowser::new();

        let opened = open_feed_site(&conn, &browser, FeedId::new(1)).unwrap();

        assert_eq!(browser.urls(), [SITE]);
        assert_eq!(opened.title, "Blog");
        assert_eq!(opened.url, SITE);
        assert!(!is_read(&conn, 1));
    }

    #[test]
    fn test_the_site_of_a_feed_must_be_a_web_link() {
        let mut conn = test_utils::test_conn();
        subscribe(&mut conn, "file:///etc/passwd", &[]);
        let browser = MockBrowser::new();

        let error = open_feed_site(&conn, &browser, FeedId::new(1)).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(browser.urls().is_empty(), "a browser was launched");
    }

    /// A browser that takes so long to start that another process removes every
    /// entry before it is launched.
    struct SlowBrowser<'a>(&'a TempPath);

    impl Browser for SlowBrowser<'_> {
        fn open(&self, _: &Url) -> io::Result<()> {
            let conn = db::open_migrated(self.0.path()).unwrap();
            assert_eq!(conn.execute("DELETE FROM entries", []).unwrap(), 1);
            Ok(())
        }
    }

    #[test]
    fn test_an_entry_removed_during_the_launch_is_still_opened() {
        let path = TempPath::new();
        let mut conn = db::open_migrated(path.path()).unwrap();
        subscribe(&mut conn, SITE, &[Some(LINK)]);

        let browser = SlowBrowser(&path);
        let opened = open_entry(&mut conn, &browser, EntryId::new(1), Marking::MarkRead).unwrap();
        assert_eq!(opened.url, LINK);
    }
}
