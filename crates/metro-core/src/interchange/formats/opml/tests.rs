//! Exports read back through the import engine. They are here, and not next to
//! the export, because the parser and the writer have to agree.

use rusqlite::Connection;

use crate::{
    feed_sync::test_support::{self, MockFetcher},
    http::client::FetchResult,
    interchange::{self, ExportSummary, ImportItem, ImportOptions, ParsedImport, formats::opml},
    models::{FeedKind, FolderKind},
    store::{feeds, folders},
    test_utils,
};

const CHANNEL_FEED: &str =
    "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

/// Answer any URL with a feed whose format depends on the URL.
fn serve(url: &str) -> FetchResult {
    let kind = if url.contains("atom") || url.contains("youtube") {
        FeedKind::Atom
    } else if url.contains("json") {
        FeedKind::Json
    } else {
        FeedKind::Rss
    };
    test_support::modified(
        kind,
        Some("Declared Title"),
        None,
        vec![test_support::entry(&format!("{url}#1"), None)],
    )
}

fn import(conn: &mut Connection, parsed: ParsedImport) {
    let fetcher = MockFetcher::new(|url, _, _| Ok(serve(url)));
    let options = ImportOptions::default();
    let report = interchange::import_feeds(conn, &fetcher, parsed, &options).unwrap();
    assert_eq!(report.failed, []);
    assert_eq!(report.skipped, []);
}

/// URL, title, kind and folder of every feed.
fn subscriptions(conn: &Connection) -> Vec<(String, String, FeedKind, String)> {
    feeds::list_feeds(conn, None)
        .unwrap()
        .into_iter()
        .map(|feed| {
            let info = feeds::get_feed_info(conn, feed.id).unwrap();
            (info.url, info.title, info.kind, info.folder_name)
        })
        .collect()
}

#[test]
fn test_export_imports_into_the_same_subscriptions() {
    let items = [
        (
            "https://rss.example.com/feed?a=1&b=2",
            "Q & A: <\"it's\">",
            None,
        ),
        (
            "https://atom.example.com/feed",
            "Two\nlines\tand a tab",
            None,
        ),
        (
            "https://json.example.com/feed",
            "Café 日本 🚇",
            Some("Tech"),
        ),
        (CHANNEL_FEED, "A channel", Some("Vidéos & <co>")),
        ("https://tab.example.com/feed", "tech", Some("With\ttab")),
    ];
    let mut original = test_utils::test_conn();
    import(
        &mut original,
        ParsedImport {
            items: items
                .into_iter()
                .map(|(url, title, folder)| ImportItem {
                    url: url.to_string(),
                    title: Some(title.to_string()),
                    folder: folder.map(str::to_string),
                })
                .collect(),
            failures: Vec::new(),
        },
    );
    folders::create_folder(&mut original, "Empty", FolderKind::Feeds).unwrap();

    let mut document = Vec::new();
    let summary = interchange::export_feeds_opml(&mut original, &mut document).unwrap();
    let mut copy = test_utils::test_conn();
    import(&mut copy, opml::parse_opml(&document).unwrap());

    assert_eq!(
        summary,
        ExportSummary {
            feeds: 5,
            folders: 3
        }
    );
    let expected = subscriptions(&original);
    assert_eq!(expected.len(), 5);
    let kinds: Vec<FeedKind> = expected.iter().map(|(_, _, kind, _)| *kind).collect();
    for kind in [
        FeedKind::Rss,
        FeedKind::Atom,
        FeedKind::Json,
        FeedKind::Youtube,
    ] {
        assert!(kinds.contains(&kind), "{kind:?}");
    }
    assert_eq!(subscriptions(&copy), expected);
}
