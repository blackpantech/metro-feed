//! Tests of the whole flow, with the requests that each case makes.

use rusqlite::{Connection, params};

use super::*;
use crate::{
    MetroError,
    db::{self, clock},
    http::page::Page,
    models::{EntryId, FolderId, FolderKind, SavedItem, SavedItemId, SavedKind},
    parse::FetchedEntry,
    reader,
    reading::test_support::{self, EARLIER},
    store::{
        content::{self, NewCopy, StoredCopy},
        entries::{self, ReadState},
        feeds, folders, prune,
        saved::{self, ItemSelection},
    },
    test_utils::{self, MockPages, MockVideoTitles, TempPath},
};

const LINK: &str = "https://example.com/post?utm_source=rss#part";
/// Another form of [`LINK`].
const SAME_LINK: &str = "https://EXAMPLE.com/post/";
/// Where [`LINK`] leads after a redirect.
const FINAL_URL: &str = "https://garden.example/2026/tomatoes";
const ARTICLE_TITLE: &str = "Growing tomatoes on a night train";
const VIDEO: &str = "https://youtu.be/abcdefghijk?t=120";
/// The URL that identifies [`VIDEO`].
const CANONICAL_VIDEO: &str = "https://www.youtube.com/watch?v=abcdefghijk";
const VIDEO_TITLE: &str = "A video";
const WIKIPEDIA: &str = "https://en.wikipedia.org/wiki/Currency";
const PLAYLIST: &str = "https://www.youtube.com/playlist?list=PL1";
const NO_NETWORK: &str = "no network in this test";
const NO_ARTICLE: &str = "the page holds no readable article";
const NO_TITLE: &str = "the page has no title";

/// The copy of an entry that was read.
const ENTRY_COPY: NewCopy<'static> = NewCopy {
    title: Some("Title on the page"),
    author: Some("Ada"),
    html: "<p>Text of the copy.</p>",
};

const COPY: SaveOptions<'static> = SaveOptions {
    title: None,
    folder_id: None,
    fetching: Fetching::Copy,
};
const NO_FETCH: SaveOptions<'static> = SaveOptions {
    fetching: Fetching::Nothing,
    ..COPY
};

/// What saving a link gave, and what it requested.
struct Saving {
    result: Result<SaveOutcome, MetroError>,
    pages: Vec<String>,
    videos: Vec<String>,
}

impl Saving {
    /// The outcome, after a check of the pages requested. No video was.
    #[track_caller]
    fn after_pages(self, pages: &[&str]) -> SaveOutcome {
        assert_eq!(self.pages, pages);
        assert!(self.videos.is_empty(), "{:?}", self.videos);
        self.result.unwrap()
    }

    /// The outcome, after a check that nothing was requested.
    #[track_caller]
    fn offline(self) -> SaveOutcome {
        self.after_pages(&[])
    }

    /// The outcome, after a check that only the title of [`VIDEO`] was
    /// requested.
    #[track_caller]
    fn after_video(self) -> SaveOutcome {
        assert!(self.pages.is_empty(), "{:?}", self.pages);
        assert_eq!(self.videos, [CANONICAL_VIDEO]);
        self.result.unwrap()
    }

    /// The error, after a check that nothing was requested.
    #[track_caller]
    fn refusal(self) -> MetroError {
        assert!(self.pages.is_empty(), "{:?}", self.pages);
        assert!(self.videos.is_empty(), "{:?}", self.videos);
        self.result.unwrap_err()
    }
}

/// Save with this answer for every page, and [`VIDEO_TITLE`] for every video.
fn save_from(
    conn: &mut Connection,
    target: SaveTarget<'_>,
    options: SaveOptions<'_>,
    respond: impl Fn() -> Result<Page, MetroError>,
) -> Saving {
    let pages = MockPages::new(|_| respond());
    let titles = MockVideoTitles::new(|_| Ok(VIDEO_TITLE.to_string()));
    let result = save(conn, &pages, &titles, target, options);
    Saving {
        result,
        pages: pages.urls(),
        videos: titles.urls(),
    }
}

/// Save with a network where every page holds `html`.
fn save_page(
    conn: &mut Connection,
    target: SaveTarget<'_>,
    options: SaveOptions<'_>,
    html: &str,
) -> Saving {
    save_from(conn, target, options, || Ok(page(html)))
}

/// Save a URL with a network where every page is [`blog_post`].
fn save_url(conn: &mut Connection, url: &str, options: SaveOptions<'_>) -> Saving {
    save_page(conn, SaveTarget::Url(url), options, &blog_post())
}

/// Save without network access.
fn save_offline(conn: &mut Connection, target: SaveTarget<'_>, options: SaveOptions<'_>) -> Saving {
    let no_network = || MetroError::Network(NO_NETWORK.to_string());
    let pages = MockPages::new(|_| Err(no_network()));
    let titles = MockVideoTitles::new(|_| Err(no_network()));
    let result = save(conn, &pages, &titles, target, options);
    Saving {
        result,
        pages: pages.urls(),
        videos: titles.urls(),
    }
}

fn page(html: &str) -> Page {
    Page {
        final_url: FINAL_URL.to_string(),
        html: html.to_string(),
    }
}

fn fixture(name: &str) -> String {
    String::from_utf8(test_utils::load_fixture(name).unwrap()).unwrap()
}

fn blog_post() -> String {
    fixture("reading/blog-post.html")
}

/// Entry e1 with this link and title, unread, the only one of its feed.
fn new_entry(conn: &mut Connection, link: Option<&str>, title: Option<&str>) -> EntryId {
    let entry = FetchedEntry {
        title: title.map(str::to_string),
        ..test_utils::entry("g1", link)
    };
    test_support::subscribe(conn, "https://example.com", &[entry]);
    EntryId::new(1)
}

fn copy_entry(conn: &mut Connection, id: EntryId, copy: &NewCopy<'_>) {
    let tx = conn.transaction().unwrap();
    content::store_entry_copy(&tx, id, copy, EARLIER).unwrap();
    tx.commit().unwrap();
}

fn saved_folder(conn: &mut Connection, name: &str) -> FolderId {
    folders::create_folder(conn, name, FolderKind::Saved).unwrap()
}

/// Names of the saved folders.
fn saved_folders(conn: &Connection) -> Vec<String> {
    folders::list_folders(conn, FolderKind::Saved)
        .unwrap()
        .into_iter()
        .map(|folder| folder.name)
        .collect()
}

fn item_copy(conn: &Connection, outcome: &SaveOutcome) -> Option<StoredCopy> {
    content::load_item_copy(conn, outcome.item.item.id).unwrap()
}

/// Assert that nothing was written: no item, and no folder for it.
#[track_caller]
fn assert_nothing_saved(conn: &Connection) {
    assert_eq!(test_utils::row_count(conn, "saved_items"), 0);
    assert_eq!(saved_folders(conn), [""; 0]);
}

#[test]
fn test_new_article_gets_the_title_of_its_page() {
    let mut conn = test_utils::test_conn();
    let before = clock::now_unix();

    let outcome = save_url(&mut conn, &format!(" {LINK} "), SaveOptions::default());
    let outcome = outcome.after_pages(&[LINK]);

    let saved_at = outcome.item.item.saved_at;
    let dates = before..=clock::now_unix();
    assert!(dates.contains(&i64::try_from(saved_at).unwrap()));
    let folder = folders::find_folder(&conn, "Saved", FolderKind::Saved).unwrap();
    assert_eq!(
        outcome,
        SaveOutcome {
            item: saved::SavedItemInfo {
                item: SavedItem {
                    id: SavedItemId::new(1),
                    url: LINK.to_string(),
                    title: ARTICLE_TITLE.to_string(),
                    kind: SavedKind::Article,
                    folder_id: folder.id(),
                    is_read: false,
                    is_archived: false,
                    saved_at,
                    source_entry_id: None,
                },
                folder_name: "Saved".to_string(),
                cached: false,
            },
            duplicate: false,
            moved: false,
            renamed: false,
            copy: CopyOutcome::NotRequested,
            fetch_error: None,
        }
    );
    assert_eq!(
        saved::get_item(&conn, SavedItemId::new(1)).unwrap(),
        outcome.item
    );
}

#[test]
fn test_new_video_gets_the_title_of_the_video() {
    let mut conn = test_utils::test_conn();
    let outcome = save_url(&mut conn, VIDEO, SaveOptions::default()).after_video();

    assert_eq!(outcome.item.item.kind, SavedKind::Video);
    assert_eq!(outcome.item.item.title, VIDEO_TITLE);
    assert_eq!(outcome.item.item.url, VIDEO);
    assert_eq!(outcome.fetch_error, None);
}

/// They open in the browser, but they are pages with a title and no video.
#[test]
fn test_wikipedia_and_playlists_are_articles_titled_by_their_page() {
    let mut conn = test_utils::test_conn();
    for link in [WIKIPEDIA, PLAYLIST] {
        let outcome = save_url(&mut conn, link, SaveOptions::default()).after_pages(&[link]);
        assert_eq!(outcome.item.item.kind, SavedKind::Article, "{link}");
        assert_eq!(outcome.item.item.title, ARTICLE_TITLE, "{link}");
    }
}

/// The consent page has a title, which is not that of the playlist.
#[test]
fn test_playlist_behind_the_consent_page_is_saved_under_its_url() {
    let mut conn = test_utils::test_conn();
    let reason = "YouTube asks for cookie consent";
    let target = SaveTarget::Url(PLAYLIST);
    let outcome = save_from(&mut conn, target, COPY, || {
        Err(MetroError::NotFound(reason.to_string()))
    })
    .after_pages(&[PLAYLIST]);
    assert_eq!(outcome.item.item.title, PLAYLIST);
    assert_eq!(outcome.copy, CopyOutcome::BrowserOnly);
    assert_eq!(outcome.fetch_error.as_deref(), Some(reason));
}

#[test]
fn test_page_without_an_article_gives_its_title() {
    let mut conn = test_utils::test_conn();
    let html = fixture("reading/script-shell.html");
    let outcome = save_page(
        &mut conn,
        SaveTarget::Url(LINK),
        SaveOptions::default(),
        &html,
    )
    .after_pages(&[LINK]);
    assert_eq!(outcome.item.item.title, "App");
    assert_eq!(outcome.fetch_error, None);
}

#[test]
fn test_title_given_by_the_user_wins_and_requests_nothing() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    let options = SaveOptions {
        title: Some(" To read "),
        ..SaveOptions::default()
    };
    for target in [
        SaveTarget::Entry(id),
        SaveTarget::Url("https://example.com/other"),
        SaveTarget::Url(VIDEO),
    ] {
        let outcome = save_page(&mut conn, target, options, &blog_post()).offline();
        assert!(!outcome.duplicate && !outcome.renamed);
        assert_eq!(outcome.item.item.title, "To read", "{target:?}");
        assert_eq!(outcome.fetch_error, None);
    }
}

#[test]
fn test_no_request_leaves_the_url_as_title() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some("https://example.com/entry"), None);
    for (target, url) in [
        (SaveTarget::Url(LINK), LINK),
        (SaveTarget::Url(VIDEO), VIDEO),
        (SaveTarget::Entry(id), "https://example.com/entry"),
    ] {
        let outcome = save_page(&mut conn, target, NO_FETCH, &blog_post()).offline();
        assert_eq!(outcome.item.item.title, url);
        assert_eq!(outcome.copy, CopyOutcome::NotRequested);
        // It was asked for, so nothing is missing.
        assert_eq!(outcome.fetch_error, None);
    }
}

#[test]
fn test_failed_request_saves_the_link_under_its_url_with_the_reason() {
    type Respond = fn() -> Result<Page, MetroError>;
    let cases: [(Respond, &str); 4] = [
        (
            || Err(MetroError::Network(NO_NETWORK.to_string())),
            NO_NETWORK,
        ),
        (
            || Err(MetroError::Generic("its type is application/pdf".into())),
            "its type is application/pdf",
        ),
        (|| Ok(page("<p>Loading...")), NO_TITLE),
        (
            || Ok(page(&"<div>".repeat(1_000))),
            "the HTML is not readable: its elements are nested more than 512 levels deep",
        ),
    ];
    for (respond, reason) in cases {
        let mut conn = test_utils::test_conn();
        let target = SaveTarget::Url(LINK);
        let outcome = save_from(&mut conn, target, SaveOptions::default(), respond);
        let outcome = outcome.after_pages(&[LINK]);
        assert!(!outcome.duplicate);
        assert_eq!(outcome.item.item.title, LINK);
        assert_eq!(outcome.copy, CopyOutcome::NotRequested);
        assert_eq!(outcome.fetch_error.as_deref(), Some(reason));
        assert_eq!(test_utils::row_count(&conn, "saved_items"), 1);
    }
}

#[test]
fn test_video_without_its_title_is_saved_under_its_url() {
    let mut conn = test_utils::test_conn();
    let target = SaveTarget::Url(VIDEO);
    let outcome = save_offline(&mut conn, target, SaveOptions::default()).after_video();
    assert_eq!(outcome.item.item.title, VIDEO);
    assert_eq!(outcome.item.item.kind, SavedKind::Video);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_NETWORK));
}

#[test]
fn test_entry_is_saved_with_its_title_and_keeps_its_state() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));

    let outcome = save_page(
        &mut conn,
        SaveTarget::Entry(id),
        SaveOptions::default(),
        &blog_post(),
    )
    .offline();

    assert_eq!(outcome.item.item.title, "Title of the entry");
    assert_eq!(outcome.item.item.url, LINK);
    assert_eq!(outcome.item.item.source_entry_id, Some(id));
    assert!(!outcome.item.item.is_read);
    assert!(!test_support::is_read(&conn, 1));

    // Each has a read state of its own, and the item outlives the entry.
    let item_id = outcome.item.item.id;
    saved::mark(&mut conn, ItemSelection::Ids(&[item_id]), ReadState::Read).unwrap();
    assert!(!test_support::is_read(&conn, 1));
    assert_eq!(prune::prune_before(&mut conn, i64::MAX).unwrap(), 1);
    assert_eq!(
        saved::get_item(&conn, item_id).unwrap().item,
        SavedItem {
            is_read: true,
            source_entry_id: None,
            ..outcome.item.item
        }
    );
}

#[test]
fn test_entry_without_a_title_gets_the_one_of_its_page() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), None);
    let outcome = save_page(
        &mut conn,
        SaveTarget::Entry(id),
        SaveOptions::default(),
        &blog_post(),
    )
    .after_pages(&[LINK]);
    assert_eq!(outcome.item.item.title, ARTICLE_TITLE);
    assert_eq!(outcome.item.item.source_entry_id, Some(id));
}

#[test]
fn test_unknown_entry_is_not_found() {
    let mut conn = test_utils::test_conn();
    let target = SaveTarget::Entry(EntryId::new(999));
    let error = save_page(&mut conn, target, COPY, &blog_post()).refusal();
    assert!(
        matches!(&error, MetroError::NotFound(message) if message.contains("e999")),
        "{error:?}"
    );
    assert_nothing_saved(&conn);
}

#[test]
fn test_entry_without_a_web_link_is_a_generic_error() {
    let not_a_web_address = "the link of entry e1 is not a web address: ";
    for (link, expected) in [
        (None, "entry e1 has no link"),
        (Some("/post"), not_a_web_address),
        (Some("ftp://example.com/post"), not_a_web_address),
        (Some("javascript:alert(1)"), not_a_web_address),
        // The parser of requests accepts it, but it has no key.
        (Some("https:example.com/post"), not_a_web_address),
    ] {
        let mut conn = test_utils::test_conn();
        let id = new_entry(&mut conn, link, None);
        let error = save_page(&mut conn, SaveTarget::Entry(id), COPY, &blog_post()).refusal();
        assert!(
            matches!(&error, MetroError::Generic(message) if message.starts_with(expected)),
            "{link:?}: {error:?}"
        );
        assert_nothing_saved(&conn);
    }
}

#[test]
fn test_invalid_input_is_a_usage_error() {
    let blank = SaveOptions {
        title: Some(" \t"),
        ..SaveOptions::default()
    };
    for (url, options) in [
        ("ftp://example.com/file", SaveOptions::default()),
        ("not a url", SaveOptions::default()),
        ("", SaveOptions::default()),
        (LINK, blank),
    ] {
        let target = SaveTarget::Url(url);
        let error = validate_save_input(target, options.title).unwrap_err();
        assert!(matches!(error, MetroError::Usage(_)), "{url:?}: {error:?}");

        let mut conn = test_utils::test_conn();
        let error = save_url(&mut conn, url, options).refusal();
        assert!(matches!(error, MetroError::Usage(_)), "{url:?}: {error:?}");
        assert_nothing_saved(&conn);
    }
    // The database tells whether an entry can be saved.
    for target in [SaveTarget::Url(LINK), SaveTarget::Entry(EntryId::new(999))] {
        validate_save_input(target, Some("To read")).unwrap();
        validate_save_input(target, None).unwrap();
    }
}

#[test]
fn test_folder_is_checked_before_any_request() {
    let mut conn = test_utils::test_conn();
    let tech = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
    let into = |folder_id| SaveOptions {
        folder_id: Some(folder_id),
        ..COPY
    };

    let error = save_url(&mut conn, LINK, into(FolderId::new(99))).refusal();
    assert!(
        matches!(&error, MetroError::NotFound(message) if message.contains("fo99")),
        "{error:?}"
    );
    let error = save_url(&mut conn, LINK, into(tech)).refusal();
    assert!(matches!(error, MetroError::Usage(_)), "{error:?}");
    assert_nothing_saved(&conn);

    // Neither is a duplicate moved there.
    save_url(&mut conn, LINK, NO_FETCH).offline();
    let error = save_url(&mut conn, LINK, into(FolderId::new(99))).refusal();
    assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
}

#[test]
fn test_new_item_goes_to_the_folder_asked_for() {
    let mut conn = test_utils::test_conn();
    let later = saved_folder(&mut conn, "Later");
    let options = SaveOptions {
        folder_id: Some(later),
        ..SaveOptions::default()
    };
    let outcome = save_url(&mut conn, LINK, options).after_pages(&[LINK]);
    assert_eq!(outcome.item.folder_name, "Later");
    assert!(!outcome.moved);
    // The default folder was not needed.
    assert_eq!(saved_folders(&conn), ["Later"]);
}

#[test]
fn test_default_folder_in_another_casing_is_used() {
    let mut conn = test_utils::test_conn();
    let folder_id = saved_folder(&mut conn, "saved");
    let outcome = save_url(&mut conn, LINK, NO_FETCH).offline();
    assert_eq!(outcome.item.item.folder_id, folder_id);
    assert_eq!(saved_folders(&conn), ["saved"]);
}

#[test]
fn test_default_folder_is_not_created_when_the_item_is_not_saved() {
    let mut conn = test_utils::test_conn();
    conn.execute_batch(
        "CREATE TRIGGER refuse BEFORE INSERT ON saved_items \
         BEGIN SELECT RAISE(ABORT, 'refused by the test'); END",
    )
    .unwrap();
    let error = save_url(&mut conn, LINK, NO_FETCH).refusal();
    assert!(
        matches!(&error, MetroError::Generic(message) if message.contains("refused by the test")),
        "{error:?}"
    );
    assert_nothing_saved(&conn);
}

#[test]
fn test_copy_is_the_article_of_the_page() {
    let mut conn = test_utils::test_conn();
    let before = clock::now_unix();
    let outcome = save_url(&mut conn, LINK, COPY).after_pages(&[LINK]);

    assert_eq!(outcome.copy, CopyOutcome::Stored);
    assert_eq!(outcome.fetch_error, None);
    assert!(outcome.item.cached);
    assert_eq!(outcome.item.item.title, ARTICLE_TITLE);

    let copy = item_copy(&conn, &outcome).unwrap();
    assert_eq!(copy.title.as_deref(), Some(ARTICLE_TITLE));
    assert_eq!(copy.author.as_deref(), Some("Odile Fixture"));
    assert!(copy.html.contains("six tomato plants"), "{}", copy.html);
    assert!(!copy.html.contains("Legal notice"), "{}", copy.html);
    // Relative links are resolved against the address after redirects.
    assert!(
        copy.html.contains("https://garden.example/2026/lamps"),
        "{}",
        copy.html
    );
    let dates = before..=clock::now_unix();
    assert!(dates.contains(&i64::try_from(copy.fetched_at).unwrap()));
}

#[test]
fn test_copy_is_requested_even_when_the_title_is_known() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    let outcome =
        save_page(&mut conn, SaveTarget::Entry(id), COPY, &blog_post()).after_pages(&[LINK]);

    assert_eq!(outcome.copy, CopyOutcome::Stored);
    assert_eq!(outcome.item.item.title, "Title of the entry");
    // The copy keeps what the page says.
    let copy = item_copy(&conn, &outcome).unwrap();
    assert_eq!(copy.title.as_deref(), Some(ARTICLE_TITLE));
    // The entry was not read, so it has no copy of its own.
    assert_eq!(content::load_entry_copy(&conn, id).unwrap(), None);
    assert!(!entries::get_entry(&conn, id).unwrap().is_read());
}

#[test]
fn test_copy_of_a_page_without_a_title_is_kept() {
    let html = blog_post()
        .replace(
            &format!("<title>{ARTICLE_TITLE} | The Rolling Garden</title>"),
            "",
        )
        .replace(&format!("<h1>{ARTICLE_TITLE}</h1>"), "");
    let titled = SaveOptions {
        title: Some("To read"),
        ..COPY
    };
    for (options, title, reason) in [(COPY, LINK, Some(NO_TITLE)), (titled, "To read", None)] {
        let mut conn = test_utils::test_conn();
        let outcome =
            save_page(&mut conn, SaveTarget::Url(LINK), options, &html).after_pages(&[LINK]);
        assert_eq!(outcome.copy, CopyOutcome::Stored);
        assert_eq!(outcome.item.item.title, title);
        assert_eq!(outcome.fetch_error.as_deref(), reason);
        assert_eq!(item_copy(&conn, &outcome).unwrap().title, None);
    }
}

#[test]
fn test_link_is_saved_without_the_copy_that_failed() {
    let mut conn = test_utils::test_conn();
    let outcome = save_offline(&mut conn, SaveTarget::Url(LINK), COPY).after_pages(&[LINK]);
    assert_eq!(outcome.copy, CopyOutcome::Failed);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_NETWORK));
    assert_eq!(outcome.item.item.title, LINK);
    assert!(!outcome.item.cached);

    // A page without an article still gives its title.
    let html = fixture("reading/script-shell.html");
    let target = SaveTarget::Url("https://example.com/app");
    let outcome =
        save_page(&mut conn, target, COPY, &html).after_pages(&["https://example.com/app"]);
    assert_eq!(outcome.copy, CopyOutcome::Failed);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_ARTICLE));
    assert_eq!(outcome.item.item.title, "App");
    assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
}

#[test]
fn test_article_that_cannot_be_shown_is_not_kept() {
    // The extraction finds a long text, which the rendering leaves out.
    let hidden = format!("<datalist>{}</datalist>", "tram ".repeat(200));
    let html =
        format!("<title>A page that shows nothing</title><article><p>{hidden}</p></article>");
    assert!(reader::extract_article(&html, FINAL_URL).is_ok());

    let mut conn = test_utils::test_conn();
    let outcome = save_page(&mut conn, SaveTarget::Url(LINK), COPY, &html).after_pages(&[LINK]);
    assert_eq!(outcome.copy, CopyOutcome::Failed);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_ARTICLE));
    assert_eq!(outcome.item.item.title, "A page that shows nothing");
    assert_eq!(item_copy(&conn, &outcome), None);
}

#[test]
fn test_sites_that_open_in_the_browser_have_no_copy() {
    let mut conn = test_utils::test_conn();
    let video = save_url(&mut conn, VIDEO, COPY).after_video();
    assert_eq!(video.item.item.title, VIDEO_TITLE);
    let wikipedia = save_url(&mut conn, WIKIPEDIA, COPY).after_pages(&[WIKIPEDIA]);
    assert_eq!(wikipedia.item.item.title, ARTICLE_TITLE);
    for outcome in [&video, &wikipedia] {
        assert_eq!(outcome.copy, CopyOutcome::BrowserOnly);
        assert_eq!(outcome.fetch_error, None);
        assert!(!outcome.item.cached);
    }

    // Nothing is left to request once the title is known.
    for url in [VIDEO, WIKIPEDIA] {
        let outcome = save_url(&mut conn, url, COPY).offline();
        assert!(outcome.duplicate);
        assert_eq!(outcome.copy, CopyOutcome::BrowserOnly);
    }
    assert_eq!(test_utils::row_count(&conn, "saved_content"), 0);
}

/// Only the title is missing: there was no copy to make.
#[test]
fn test_missing_title_is_no_failed_copy_in_the_browser() {
    let mut conn = test_utils::test_conn();
    let target = SaveTarget::Url(WIKIPEDIA);
    let outcome = save_page(&mut conn, target, COPY, "<p>Loading...").after_pages(&[WIKIPEDIA]);
    assert_eq!(outcome.copy, CopyOutcome::BrowserOnly);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_TITLE));
    assert_eq!(outcome.item.item.title, WIKIPEDIA);

    let outcome = save_offline(&mut conn, SaveTarget::Url(VIDEO), COPY).after_video();
    assert_eq!(outcome.copy, CopyOutcome::BrowserOnly);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_NETWORK));
    assert_eq!(outcome.item.item.title, VIDEO);
}

#[test]
fn test_duplicate_is_returned_as_it_is() {
    let mut conn = test_utils::test_conn();
    let later = saved_folder(&mut conn, "Later");
    let options = SaveOptions {
        folder_id: Some(later),
        ..SaveOptions::default()
    };
    let first = save_url(&mut conn, LINK, options).after_pages(&[LINK]);
    let id = first.item.item.id;
    saved::archive_items(&mut conn, &[id]).unwrap();
    saved::mark(&mut conn, ItemSelection::Ids(&[id]), ReadState::Read).unwrap();

    for options in [SaveOptions::default(), NO_FETCH] {
        let outcome = save_url(&mut conn, SAME_LINK, options).offline();
        assert!(outcome.duplicate);
        assert!(!outcome.moved && !outcome.renamed);
        assert_eq!(outcome.copy, CopyOutcome::NotRequested);
        assert_eq!(outcome.fetch_error, None);
        assert_eq!(
            outcome.item.item,
            SavedItem {
                is_read: true,
                is_archived: true,
                ..first.item.item.clone()
            }
        );
        assert_eq!(outcome.item.folder_name, "Later");
    }
    assert_eq!(test_utils::row_count(&conn, "saved_items"), 1);
    // A duplicate needs no default folder.
    assert_eq!(saved_folders(&conn), ["Later"]);
}

#[test]
fn test_forms_of_a_video_are_duplicates_and_the_first_url_stays() {
    let mut conn = test_utils::test_conn();
    let first = format!("{CANONICAL_VIDEO}&t=120");
    save_url(&mut conn, &first, SaveOptions::default()).after_video();
    let outcome = save_url(
        &mut conn,
        "https://youtu.be/abcdefghijk",
        SaveOptions::default(),
    )
    .offline();
    assert!(outcome.duplicate);
    assert_eq!(outcome.item.item.url, first);
}

#[test]
fn test_duplicate_gets_the_title_given_by_the_user() {
    let mut conn = test_utils::test_conn();
    let first = save_url(&mut conn, LINK, NO_FETCH).offline().item.item;
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    let options = SaveOptions {
        title: Some(" To read "),
        ..SaveOptions::default()
    };
    for (target, renamed) in [
        (SaveTarget::Url(SAME_LINK), true),
        // It has this title already.
        (SaveTarget::Url(SAME_LINK), false),
        (SaveTarget::Entry(id), false),
    ] {
        let outcome = save_page(&mut conn, target, options, &blog_post()).offline();
        assert!(outcome.duplicate && !outcome.moved);
        assert_eq!(outcome.renamed, renamed);
        assert_eq!(
            outcome.item.item,
            SavedItem {
                title: "To read".to_string(),
                ..first.clone()
            }
        );
    }

    // Without a title, it keeps the one it has.
    let outcome = save_url(&mut conn, LINK, SaveOptions::default()).offline();
    assert!(outcome.duplicate && !outcome.renamed);
    assert_eq!(outcome.item.item.title, "To read");
}

/// Neither the title of an entry nor that of a page replaces it.
#[test]
fn test_entry_whose_link_is_saved_is_a_duplicate() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    save_url(&mut conn, SAME_LINK, NO_FETCH).offline();
    let target = SaveTarget::Entry(id);
    let outcome = save_page(&mut conn, target, SaveOptions::default(), &blog_post()).offline();
    assert!(outcome.duplicate && !outcome.renamed);
    assert_eq!(outcome.item.item.title, SAME_LINK);
    assert_eq!(outcome.item.item.source_entry_id, None);
}

#[test]
fn test_duplicate_moves_to_the_folder_asked_for() {
    let mut conn = test_utils::test_conn();
    let later = saved_folder(&mut conn, "Later");
    save_url(&mut conn, LINK, NO_FETCH).offline();

    let options = SaveOptions {
        folder_id: Some(later),
        ..SaveOptions::default()
    };
    for moved in [true, false] {
        let outcome = save_url(&mut conn, SAME_LINK, options).offline();
        assert!(outcome.duplicate);
        assert_eq!(outcome.moved, moved);
        assert_eq!(outcome.item.folder_name, "Later");
        assert_eq!(outcome.item.item.folder_id, later);
    }
}

#[test]
fn test_duplicate_is_moved_and_given_a_copy() {
    let mut conn = test_utils::test_conn();
    let later = saved_folder(&mut conn, "Later");
    let first = save_url(&mut conn, LINK, NO_FETCH).offline();

    let options = SaveOptions {
        folder_id: Some(later),
        ..COPY
    };
    let outcome = save_url(&mut conn, SAME_LINK, options).after_pages(&[SAME_LINK]);
    assert!(outcome.duplicate && outcome.moved && !outcome.renamed);
    assert_eq!(outcome.copy, CopyOutcome::Stored);
    assert_eq!(outcome.fetch_error, None);
    assert!(outcome.item.cached);
    assert_eq!(outcome.item.folder_name, "Later");
    assert_eq!(outcome.item.item.id, first.item.item.id);
    // The page gave a title, but the item has one.
    assert_eq!(outcome.item.item.title, LINK);
    assert!(item_copy(&conn, &outcome).is_some());
}

/// The rest of what was asked for is done.
#[test]
fn test_duplicate_is_moved_and_renamed_although_its_copy_failed() {
    let mut conn = test_utils::test_conn();
    let later = saved_folder(&mut conn, "Later");
    save_url(&mut conn, LINK, NO_FETCH).offline();
    let options = SaveOptions {
        title: Some("To read"),
        folder_id: Some(later),
        ..COPY
    };
    let outcome = save_offline(&mut conn, SaveTarget::Url(LINK), options).after_pages(&[LINK]);
    assert!(outcome.duplicate && outcome.moved && outcome.renamed);
    assert_eq!(outcome.item.item.title, "To read");
    assert_eq!(outcome.copy, CopyOutcome::Failed);
    assert_eq!(outcome.fetch_error.as_deref(), Some(NO_NETWORK));
    assert_eq!(outcome.item.folder_name, "Later");
}

#[test]
fn test_existing_copy_is_kept_without_a_request() {
    let mut conn = test_utils::test_conn();
    let first = save_url(&mut conn, LINK, COPY).after_pages(&[LINK]);
    conn.execute("UPDATE saved_content SET fetched_at = ?1", params![EARLIER])
        .unwrap();
    let copy = item_copy(&conn, &first);

    let outcome = save_url(&mut conn, SAME_LINK, COPY).offline();
    assert!(outcome.duplicate);
    assert_eq!(outcome.copy, CopyOutcome::AlreadyStored);
    assert_eq!(outcome.fetch_error, None);
    assert!(outcome.item.cached);
    assert_eq!(item_copy(&conn, &outcome), copy);

    // A plain save neither uses it nor says anything about it.
    let outcome = save_url(&mut conn, LINK, SaveOptions::default()).offline();
    assert_eq!(outcome.copy, CopyOutcome::NotRequested);
    assert!(outcome.item.cached);
}

#[test]
fn test_copy_of_the_entry_is_reused_without_a_request() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    copy_entry(&mut conn, id, &ENTRY_COPY);

    let outcome = save_offline(&mut conn, SaveTarget::Entry(id), COPY).offline();
    assert_eq!(outcome.copy, CopyOutcome::Stored);
    assert_eq!(outcome.fetch_error, None);
    assert_eq!(outcome.item.item.title, "Title of the entry");
    let copy = item_copy(&conn, &outcome);
    assert_eq!(copy, content::load_entry_copy(&conn, id).unwrap());
    assert_eq!(copy.as_ref().unwrap().fetched_at, 1_000);

    assert_eq!(prune::prune_before(&mut conn, i64::MAX).unwrap(), 1);
    assert_eq!(item_copy(&conn, &outcome), copy);
}

/// Without the flag, the copy of the entry stays with the entry.
#[test]
fn test_copy_of_the_entry_is_not_given_when_none_is_asked_for() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    copy_entry(&mut conn, id, &ENTRY_COPY);
    let target = SaveTarget::Entry(id);
    let outcome = save_offline(&mut conn, target, SaveOptions::default()).offline();
    assert_eq!(outcome.copy, CopyOutcome::NotRequested);
    assert!(!outcome.item.cached);
}

#[test]
fn test_copy_of_the_entry_gives_the_title_that_the_entry_lacks() {
    let untitled = NewCopy {
        title: None,
        ..ENTRY_COPY
    };
    for (copy, title, reason) in [
        (ENTRY_COPY, "Title on the page", None),
        (untitled, LINK, Some(NO_TITLE)),
    ] {
        for (options, copied) in [
            (COPY, CopyOutcome::Stored),
            (SaveOptions::default(), CopyOutcome::NotRequested),
        ] {
            let mut conn = test_utils::test_conn();
            let id = new_entry(&mut conn, Some(LINK), None);
            copy_entry(&mut conn, id, &copy);
            let outcome = save_offline(&mut conn, SaveTarget::Entry(id), options).offline();
            assert_eq!(outcome.copy, copied);
            assert_eq!(outcome.item.item.title, title);
            assert_eq!(outcome.fetch_error.as_deref(), reason);
        }
    }
}

#[test]
fn test_duplicate_gets_the_copy_of_the_entry_unless_it_has_one() {
    let mut conn = test_utils::test_conn();
    let id = new_entry(&mut conn, Some(LINK), None);
    copy_entry(&mut conn, id, &ENTRY_COPY);
    save_url(&mut conn, LINK, NO_FETCH).offline();

    for copy in [CopyOutcome::Stored, CopyOutcome::AlreadyStored] {
        let outcome = save_offline(&mut conn, SaveTarget::Entry(id), COPY).offline();
        assert!(outcome.duplicate);
        assert_eq!(outcome.copy, copy);
        assert_eq!(item_copy(&conn, &outcome).unwrap().fetched_at, 1_000);
    }
}

/// Save on a database file while `meanwhile` runs on another connection during
/// the request. It could not write if a lock was held.
fn save_during(
    conn: &mut Connection,
    path: &TempPath,
    target: SaveTarget<'_>,
    options: SaveOptions<'_>,
    meanwhile: impl Fn(&mut Connection),
) -> Saving {
    save_from(conn, target, options, || {
        meanwhile(&mut db::open_migrated(path.path()).unwrap());
        Ok(page(&blog_post()))
    })
}

#[test]
fn test_link_saved_by_another_process_during_the_request_is_a_duplicate() {
    let titled = SaveOptions {
        title: Some("To read"),
        ..COPY
    };
    for (options, copy, title) in [
        (SaveOptions::default(), CopyOutcome::NotRequested, SAME_LINK),
        (COPY, CopyOutcome::Stored, SAME_LINK),
        (titled, CopyOutcome::Stored, "To read"),
    ] {
        let path = TempPath::new();
        let mut conn = db::open_migrated(path.path()).unwrap();
        let later = saved_folder(&mut conn, "Later");
        let options = SaveOptions {
            folder_id: Some(later),
            ..options
        };
        let saving = save_during(&mut conn, &path, SaveTarget::Url(LINK), options, |other| {
            let outcome = save_url(other, SAME_LINK, NO_FETCH).offline();
            assert!(!outcome.duplicate);
        });

        let outcome = saving.after_pages(&[LINK]);
        assert!(outcome.duplicate && outcome.moved);
        assert_eq!(outcome.renamed, options.title.is_some());
        assert_eq!(outcome.item.item.title, title);
        assert_eq!(outcome.copy, copy);
        assert_eq!(outcome.fetch_error, None);
        assert_eq!(outcome.item.item.url, SAME_LINK);
        assert_eq!(outcome.item.folder_name, "Later");
        assert_eq!(test_utils::row_count(&conn, "saved_items"), 1);
    }
}

/// The title that failed is not missing from the item of the other process.
#[test]
fn test_duplicate_found_after_a_failed_request_reports_no_missing_title() {
    let path = TempPath::new();
    let mut conn = db::open_migrated(path.path()).unwrap();
    let target = SaveTarget::Url(LINK);
    let saving = save_from(&mut conn, target, SaveOptions::default(), || {
        let mut other = db::open_migrated(path.path()).unwrap();
        save_url(&mut other, LINK, NO_FETCH).offline();
        Err(MetroError::Network(NO_NETWORK.to_string()))
    });
    let outcome = saving.after_pages(&[LINK]);
    assert!(outcome.duplicate);
    assert_eq!(outcome.fetch_error, None);
}

#[test]
fn test_item_removed_during_the_request_is_created_again() {
    let path = TempPath::new();
    let mut conn = db::open_migrated(path.path()).unwrap();
    let first = save_url(&mut conn, LINK, NO_FETCH).offline().item.item.id;
    let saving = save_during(&mut conn, &path, SaveTarget::Url(LINK), COPY, |other| {
        saved::remove_items(other, &[first]).unwrap();
    });
    let outcome = saving.after_pages(&[LINK]);
    assert!(!outcome.duplicate);
    assert_ne!(outcome.item.item.id, first);
    assert_eq!(outcome.item.item.title, ARTICLE_TITLE);
    assert_eq!(outcome.copy, CopyOutcome::Stored);
}

#[test]
fn test_entry_pruned_during_the_request_is_saved_without_a_source() {
    let path = TempPath::new();
    let mut conn = db::open_migrated(path.path()).unwrap();
    let id = new_entry(&mut conn, Some(LINK), Some("Title of the entry"));
    let saving = save_during(&mut conn, &path, SaveTarget::Entry(id), COPY, |other| {
        assert_eq!(prune::prune_before(other, i64::MAX).unwrap(), 1);
    });
    let outcome = saving.after_pages(&[LINK]);
    assert_eq!(outcome.item.item.source_entry_id, None);
    assert_eq!(outcome.item.item.title, "Title of the entry");
    assert_eq!(outcome.copy, CopyOutcome::Stored);
}

/// SQLite gives the ID of the last entry to the next one inserted, once the
/// last entry is gone. That one has a copy, which must not serve for the first.
#[test]
fn test_entry_that_took_the_id_during_the_request_is_not_mixed_up() {
    for (entry_title, options, title, copied) in [
        (
            Some("Title of the entry"),
            COPY,
            "Title of the entry",
            CopyOutcome::Stored,
        ),
        (None, COPY, ARTICLE_TITLE, CopyOutcome::Stored),
        (
            None,
            SaveOptions::default(),
            ARTICLE_TITLE,
            CopyOutcome::NotRequested,
        ),
    ] {
        let path = TempPath::new();
        let mut conn = db::open_migrated(path.path()).unwrap();
        let id = new_entry(&mut conn, Some(LINK), entry_title);
        let saving = save_during(&mut conn, &path, SaveTarget::Entry(id), options, |other| {
            let feed_id = entries::get_entry(other, id).unwrap().feed_id;
            feeds::remove_feed(other, feed_id).unwrap();
            let new_id = new_entry(other, Some("https://other.example/new"), None);
            assert_eq!(new_id, id);
            copy_entry(other, new_id, &ENTRY_COPY);
        });

        let outcome = saving.after_pages(&[LINK]);
        assert_eq!(outcome.item.item.url, LINK);
        assert_eq!(outcome.item.item.source_entry_id, None);
        assert_eq!(outcome.item.item.title, title);
        assert_eq!(outcome.copy, copied);
        if let Some(copy) = item_copy(&conn, &outcome) {
            assert!(copy.html.contains("six tomato plants"), "{}", copy.html);
        }
    }
}

#[test]
fn test_folder_removed_during_the_request_is_not_found() {
    let path = TempPath::new();
    let mut conn = db::open_migrated(path.path()).unwrap();
    let later = saved_folder(&mut conn, "Later");
    let options = SaveOptions {
        folder_id: Some(later),
        ..COPY
    };
    let saving = save_during(&mut conn, &path, SaveTarget::Url(LINK), options, |other| {
        folders::delete_folder(other, later).unwrap();
    });
    assert_eq!(saving.pages, [LINK]);
    let error = saving.result.unwrap_err();
    assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
    assert_nothing_saved(&conn);
}
