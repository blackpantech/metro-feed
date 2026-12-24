//! Export of the subscriptions to a file other readers can import.
//!
//! [`export_feeds_opml`] reads the feeds and their folders, decides what is
//! exported and in which order, and leaves the document itself to the writer
//! in `formats`.
//!
//! # Rules
//!
//! - **Folders**: only feed folders that hold a feed are exported. The feeds of
//!   the default `Unsorted` folder are written outside of any folder: an import
//!   puts such feeds back in `Unsorted`, and other readers do not get a folder
//!   that means "no folder".
//! - **Order**: folders by name, then feeds by title, both ASCII
//!   case-insensitively as in the listings, then by URL. Row ids play no part,
//!   so two databases with the same subscriptions give the same document.
//! - **`YouTube`**: a channel feed is exported under its canonical URL. Metro
//!   0.1.0 could store it under another one, which an import would replace
//!   anyway. It could also store the same channel twice, under two URLs: both
//!   feeds are exported, with the same URL, because dropping one would lose its
//!   title or its folder without a word. An import keeps the first one in the
//!   document and reports the other as a duplicate.
//! - **Metadata**: a feed that was never fetched is exported with its
//!   placeholder title and site URL.

use std::{collections::HashMap, io::Write};

use jiff::Timestamp;
use rusqlite::Connection;

use crate::{
    MetroError,
    interchange::{
        formats,
        model::{ExportFeed, ExportFolder, ExportSummary, ExportTree},
    },
    models::{Feed, FolderId, FolderKind},
    store::{
        feeds,
        folders::{self, DEFAULT_FOLDER_KIND, DEFAULT_FOLDER_NAME},
    },
    youtube,
};

/// Export every feed subscription as an OPML 2.0 document.
///
/// See the module documentation for the rules. `conn` must be a migrated
/// connection; the database is only read. `out` is flushed at the end.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database query fails, in which case
/// nothing is written, or if writing to `out` fails, which may leave a part of
/// the document in it.
pub fn export_feeds_opml(
    conn: &mut Connection,
    out: &mut dyn Write,
) -> Result<ExportSummary, MetroError> {
    export_dated(conn, out, Timestamp::now())
}

/// [`export_feeds_opml`] with the date to write in the document.
fn export_dated(
    conn: &mut Connection,
    out: &mut dyn Write,
    created: Timestamp,
) -> Result<ExportSummary, MetroError> {
    let tree = {
        // One read transaction, so that feeds and folders are those of the same
        // moment even if another process is writing. It ends with this block:
        // `out` may be slow.
        let snapshot = conn.transaction()?;
        read_tree(&snapshot, created)?
    };
    formats::write_opml(&tree, out)?;

    let in_folders: usize = tree.folders.iter().map(|folder| folder.feeds.len()).sum();
    Ok(ExportSummary {
        feeds: tree.unsorted.len() + in_folders,
        folders: tree.folders.len(),
    })
}

/// Read the subscriptions, applying the folder and order rules.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if a database query fails or a stored row
/// is invalid.
fn read_tree(conn: &Connection, created: Timestamp) -> Result<ExportTree, MetroError> {
    let mut feeds_by_folder: HashMap<FolderId, Vec<ExportFeed>> = HashMap::new();
    for feed in feeds::list_feeds(conn, None)? {
        feeds_by_folder
            .entry(feed.folder_id)
            .or_default()
            .push(export_feed(feed));
    }

    let default_folder = find_default_folder(conn)?;
    let mut folders = Vec::new();
    for folder in folders::list_folders(conn, FolderKind::Feeds)? {
        if Some(folder.id()) == default_folder {
            continue;
        }
        if let Some(mut feeds) = feeds_by_folder.remove(&folder.id()) {
            sort_feeds(&mut feeds);
            folders.push(ExportFolder {
                name: folder.name,
                feeds,
            });
        }
    }

    // Only the feeds of the default folder are left. Taking all that is left,
    // rather than that folder, makes sure that no feed is ever dropped.
    let mut unsorted: Vec<ExportFeed> = feeds_by_folder.into_values().flatten().collect();
    sort_feeds(&mut unsorted);

    Ok(ExportTree {
        created,
        unsorted,
        folders,
    })
}

/// The ID of the default feed folder, or `None` if it was never created.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the database query fails.
fn find_default_folder(conn: &Connection) -> Result<Option<FolderId>, MetroError> {
    match folders::find_folder(conn, DEFAULT_FOLDER_NAME, DEFAULT_FOLDER_KIND) {
        Ok(folder) => Ok(Some(folder.id())),
        Err(MetroError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Keep what is exported of a feed.
fn export_feed(feed: Feed) -> ExportFeed {
    let channel = youtube::channel_id_from_feed_url(&feed.url);
    ExportFeed {
        title: feed.title,
        url: channel.map_or(feed.url, |id| youtube::canonical_feed_url(&id)),
        site_url: Some(feed.site_url).filter(|site_url| !site_url.trim().is_empty()),
    }
}

/// Sort feeds by title without ASCII case, then by URL.
fn sort_feeds(feeds: &mut [ExportFeed]) {
    feeds.sort_by(|a, b| {
        let titles = a
            .title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase());
        titles.then_with(|| a.url.cmp(&b.url))
    });
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use jiff::fmt::rfc2822;
    use rusqlite::params;

    use super::*;
    use crate::feed_sync::test_support;

    /// Subscribe to a feed without fetching it, in a folder created if needed.
    fn add_feed(conn: &mut Connection, url: &str, title: &str, folder: Option<&str>) {
        let folder =
            folder.map(|name| folders::create_folder(conn, name, FolderKind::Feeds).unwrap());
        assert!(
            feeds::add_feed(conn, url, Some(title), folder)
                .unwrap()
                .is_new()
        );
    }

    /// Export with a fixed date, 2 January 2026.
    fn export(conn: &mut Connection) -> (String, ExportSummary) {
        let mut bytes = Vec::new();
        let created = Timestamp::from_second(1_767_312_000).unwrap();
        let summary = export_dated(conn, &mut bytes, created).unwrap();
        (String::from_utf8(bytes).unwrap(), summary)
    }

    /// The names of the folders and the titles of the feeds, in tree order.
    fn outline(conn: &Connection) -> Vec<String> {
        let tree = read_tree(conn, Timestamp::UNIX_EPOCH).unwrap();
        let unsorted = tree.unsorted.into_iter().map(|feed| feed.title);
        let folders = tree.folders.into_iter().flat_map(|folder| {
            let name = folder.name;
            let feeds = folder.feeds.into_iter();
            feeds
                .map(|feed| format!("{name}/{}", feed.title))
                .collect::<Vec<_>>()
        });
        unsorted.chain(folders).collect()
    }

    #[test]
    fn test_unsorted_feeds_are_top_level_and_others_in_their_folder() {
        let mut conn = test_support::test_conn();
        add_feed(
            &mut conn,
            "https://b.example.com/rss",
            "Compilers",
            Some("Tech"),
        );
        add_feed(&mut conn, "https://a.example.com/rss", "News", None);
        folders::create_folder(&mut conn, "Empty", FolderKind::Feeds).unwrap();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();

        let (document, summary) = export(&mut conn);

        assert_eq!(
            document,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head>
    <title>Metro subscriptions</title>
    <dateCreated>Fri, 02 Jan 2026 00:00:00 GMT</dateCreated>
  </head>
  <body>
    <outline type="rss" text="News" title="News" xmlUrl="https://a.example.com/rss" htmlUrl="https://a.example.com"/>
    <outline text="Tech" title="Tech">
      <outline type="rss" text="Compilers" title="Compilers" xmlUrl="https://b.example.com/rss" htmlUrl="https://b.example.com"/>
    </outline>
  </body>
</opml>
"#
        );
        assert_eq!(
            summary,
            ExportSummary {
                feeds: 2,
                folders: 1
            }
        );
    }

    #[test]
    fn test_empty_database_gives_an_empty_body() {
        let mut conn = test_support::test_conn();

        let (document, summary) = export(&mut conn);

        assert!(document.contains(r#"<opml version="2.0">"#), "{document}");
        assert!(document.contains("<body>\n  </body>"), "{document}");
        assert_eq!(summary, ExportSummary::default());
    }

    /// The order must not come from the order of creation, so the same feeds
    /// are added in two orders.
    #[test]
    fn test_same_subscriptions_give_the_same_document() {
        let mut feeds = [
            ("https://z.example.com/rss", "alpha", Some("zoo")),
            ("https://2.example.com/rss", "Same", Some("Art")),
            ("https://1.example.com/rss", "same", Some("Art")),
            ("https://y.example.com/rss", "Beta", None),
            ("https://x.example.com/rss", "alpha", None),
        ];
        let mut first = test_support::test_conn();
        let mut second = test_support::test_conn();
        for (url, title, folder) in feeds {
            add_feed(&mut first, url, title, folder);
        }
        feeds.reverse();
        for (url, title, folder) in feeds {
            add_feed(&mut second, url, title, folder);
        }

        assert_eq!(
            outline(&first),
            ["alpha", "Beta", "Art/same", "Art/Same", "zoo/alpha"]
        );
        let document = export(&mut first);
        assert_eq!(export(&mut first), document);
        assert_eq!(export(&mut second), document);
    }

    /// A folder the user created as `unsorted` becomes the default one.
    #[test]
    fn test_default_folder_is_recognized_in_any_case() {
        let mut conn = test_support::test_conn();
        add_feed(
            &mut conn,
            "https://example.com/rss",
            "Blog",
            Some("unsorted"),
        );

        assert_eq!(outline(&conn), ["Blog"]);
    }

    #[test]
    fn test_channel_feeds_are_exported_under_their_canonical_url() {
        let mut conn = test_support::test_conn();
        add_feed(&mut conn, "https://example.com/rss", "Channel", None);
        // Such a URL can only come from an old version.
        conn.execute(
            "UPDATE feeds SET url = ?1",
            params![
                "https://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001&foo=1"
            ],
        )
        .unwrap();

        let (document, _) = export(&mut conn);

        assert!(
            document.contains(
                r#"<outline type="rss" text="Channel" title="Channel" xmlUrl="https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001""#
            ),
            "{document}"
        );
    }

    #[test]
    fn test_channel_stored_under_two_urls_is_exported_twice() {
        let mut conn = test_support::test_conn();
        add_feed(
            &mut conn,
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "Canonical",
            None,
        );
        add_feed(&mut conn, "https://example.com/rss", "Old", Some("Videos"));
        // Such a second URL can only come from an old version.
        conn.execute(
            "UPDATE feeds SET url = ?1 WHERE title = 'Old'",
            params!["http://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001"],
        )
        .unwrap();

        let (document, summary) = export(&mut conn);

        let url = r#"xmlUrl="https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001""#;
        assert_eq!(document.matches(url).count(), 2, "{document}");
        assert_eq!(outline(&conn), ["Canonical", "Videos/Old"]);
        assert_eq!(
            summary,
            ExportSummary {
                feeds: 2,
                folders: 1
            }
        );
    }

    #[test]
    fn test_unknown_site_url_is_left_out() {
        let mut conn = test_support::test_conn();
        add_feed(&mut conn, "https://example.com/rss", "Blog", None);
        conn.execute("UPDATE feeds SET site_url = ''", []).unwrap();

        let (document, _) = export(&mut conn);

        assert!(
            document.contains(r#"xmlUrl="https://example.com/rss"/>"#),
            "{document}"
        );
    }

    #[test]
    fn test_document_is_dated_now() {
        let mut conn = test_support::test_conn();
        let mut bytes = Vec::new();

        let before = Timestamp::now().as_second();
        export_feeds_opml(&mut conn, &mut bytes).unwrap();
        let after = Timestamp::now().as_second();

        let document = String::from_utf8(bytes).unwrap();
        let (_, rest) = document.split_once("<dateCreated>").unwrap();
        let (date, _) = rest.split_once("</dateCreated>").unwrap();
        let created = rfc2822::parse(date).unwrap().timestamp().as_second();
        assert!((before..=after).contains(&created), "{date}");
    }

    #[test]
    fn test_write_failure_is_a_generic_error() {
        let mut conn = test_support::test_conn();
        let mut space = [0; 10];

        let error = export_feeds_opml(&mut conn, &mut space.as_mut_slice()).unwrap_err();

        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
    }
}
