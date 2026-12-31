//! Feed document parsing for Metro.
//!
//! This module turns the bytes of a feed document into format-independent
//! [`FeedMetadata`] and [`FetchedEntry`] values with [`feed_rs`]. It performs
//! no I/O: the HTTP client ([`crate::http::client`]) feeds it response
//! bodies, and tests and fixtures can call [`parse_feed`] on bytes directly.
//!
//! # Parsed fields
//!
//! [`feed_rs`] handles RSS 0.9x/1.0/2.0, Atom, and JSON Feed. Each entry is
//! normalized as follows:
//!
//! - `guid`: the entry id from the feed. `feed-rs` synthesizes a stable id
//!   when the feed omits one, so this is never empty in practice.
//! - `url`: the first of these that the entry has:
//!   1. its `alternate` link;
//!   2. its first link without a `rel`, which is how `feed-rs` reports the
//!      `<link>` of an RSS item and the URL of a JSON Feed item;
//!   3. its first link of any other kind;
//!   4. for an RSS item only, its guid, when it is an absolute `http(s)` URL.
//!
//!   The addresses of the comments (`<comments>` for a page, `wfw:commentRss`
//!   for a feed) are left out before this choice. `feed-rs` lists them among
//!   the links, without a `rel`, so they would pass for the link of the item.
//!   An entry that has nothing else has no `url`: opening or reading its
//!   comments as if they were the article would be worse.
//!
//!   The guid is a source because RSS says that it is a permalink unless
//!   `isPermaLink="false"`. `feed-rs` drops that attribute, so this module
//!   cannot know it, and a guid that is a web address is used whatever the
//!   attribute says: a link that may fail is more useful than none. Atom and
//!   JSON Feed IDs are never used: they identify an entry and promise no page,
//!   even when they look like a URL. The `guid` field itself does not change.
//!
//!   Relative links are resolved against the final URL. The link is otherwise
//!   kept as published. In particular, a `YouTube` Short keeps its
//!   `/shorts/<id>` link and is not rewritten to `watch?v=<id>`: the link is
//!   the only sign in the feed that a video is a Short. Deduplication does not
//!   need the rewrite, since it looks at the guid first.
//! - `title`, `author`, `summary`, `content`: trimmed text, with blank values
//!   mapped to `None`. The author is the first named author; the RSS
//!   `email (Name)` convention yields `Name` without the parentheses.
//! - `summary` falls back to the entry's first non-blank media description
//!   when the entry has no summary of its own. Video feeds often carry their
//!   only text there (Media RSS `media:description`), and so do some podcasts
//!   (`feed-rs` reads `itunes:summary` into the same field). `content` has no
//!   such fallback. `feed-rs` only reports a `media:description` that comes
//!   with a media content or thumbnail; a lone one is lost before this module.
//! - `published`: Unix seconds of the published date, falling back to the
//!   updated date (Atom feeds often only carry `<updated>`). Dates before the
//!   Unix epoch are dropped.
//!
//! The feed kind is inferred from the parsed format, not from the URL or the
//! response `Content-Type`: the content is authoritative, which avoids
//! misclassifying feeds that claim one type but deliver another. `YouTube`
//! channel feeds are plain Atom here; the store gives them their own kind.
//!
//! # Errors
//!
//! [`parse_feed`] returns [`MetroError::Generic`] when the body is not a
//! parsable feed.

use feed_rs::{
    model::{Entry as ParsedEntry, Feed as ParsedFeed, FeedType, Link, LinkTarget, Text},
    parser::Builder as ParserBuilder,
};

use crate::{MetroError, models::FeedKind, url};

/// Feed-level metadata extracted from a parsed response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedMetadata {
    /// Format of the feed, inferred from the parsed document.
    pub kind: FeedKind,
    /// Feed title, if the feed declares one.
    pub title: Option<String>,
    /// Website the feed belongs to (its `alternate` link), if declared. Never
    /// blank: the refresh writer stores it as is.
    pub site_url: Option<String>,
}

/// A feed entry normalized from RSS, Atom, or JSON Feed.
///
/// Unlike [`crate::models::Entry`], this carries no database identifiers: the
/// refresh pipeline assigns the feed and entry IDs when it stores the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedEntry {
    /// Entry identifier from the feed (synthesized by `feed-rs` if absent).
    pub guid: String,
    /// Link to the entry, resolved to an absolute URL when possible. The
    /// [module docs](self) give the order of its sources. Never blank, and
    /// never taken from the addresses of the entry's comments.
    pub url: Option<String>,
    /// Entry title.
    pub title: Option<String>,
    /// Name of the first named author.
    pub author: Option<String>,
    /// Unix timestamp of publication (or last update as a fallback).
    pub published: Option<u64>,
    /// Summary or excerpt, or the media description when there is none.
    pub summary: Option<String>,
    /// Full content body.
    pub content: Option<String>,
}

/// Parse a feed document into metadata and normalized entries.
///
/// `base_uri` resolves relative links; pass the URL the document came from.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the bytes are not a supported feed.
pub fn parse_feed(
    body: &[u8],
    base_uri: Option<&str>,
) -> Result<(FeedMetadata, Vec<FetchedEntry>), MetroError> {
    let parsed = ParserBuilder::new()
        .base_uri(base_uri)
        .build()
        .parse(body)
        .map_err(|error| MetroError::Generic(format!("failed to parse feed: {error}")))?;

    let metadata = feed_metadata(&parsed);
    let entries = parsed
        .entries
        .into_iter()
        .map(|entry| fetched_entry(entry, metadata.kind))
        .collect();
    Ok((metadata, entries))
}

/// Extract feed-level metadata from a parsed feed.
fn feed_metadata(feed: &ParsedFeed) -> FeedMetadata {
    FeedMetadata {
        kind: feed_kind(&feed.feed_type),
        title: text_content(feed.title.as_ref()),
        site_url: link_url(alternate_link(&feed.links)),
    }
}

/// Map a `feed-rs` format to Metro's [`FeedKind`].
fn feed_kind(feed_type: &FeedType) -> FeedKind {
    match feed_type {
        FeedType::Atom => FeedKind::Atom,
        FeedType::JSON => FeedKind::Json,
        FeedType::RSS0 | FeedType::RSS1 | FeedType::RSS2 => FeedKind::Rss,
    }
}

/// Normalize one parsed entry, consuming it to avoid copying its strings.
///
/// `kind` is the format of its feed: only an RSS guid can stand for a link.
fn fetched_entry(mut entry: ParsedEntry, kind: FeedKind) -> FetchedEntry {
    entry.links.retain(|link| !is_comments_link(link));
    let link = alternate_link(&entry.links).or_else(|| entry.links.first());
    let url = link_url(link).or_else(|| match kind {
        FeedKind::Rss => guid_url(&entry.id),
        FeedKind::Atom | FeedKind::Json | FeedKind::Youtube => None,
    });

    let author = entry
        .authors
        .into_iter()
        .filter_map(|person| person.name)
        .map(|name| author_name(&name).to_owned())
        .find(|name| !name.is_empty());

    let published = entry
        .published
        .or(entry.updated)
        // Whole Unix seconds; pre-1970 dates do not fit in `u64` and become `None`.
        .and_then(|date| u64::try_from(date.timestamp().as_second()).ok());

    let summary = text_content(entry.summary.as_ref()).or_else(|| {
        entry
            .media
            .iter()
            .find_map(|media| text_content(media.description.as_ref()))
    });

    FetchedEntry {
        guid: entry.id,
        url,
        title: text_content(entry.title.as_ref()),
        author,
        published,
        summary,
        content: entry
            .content
            .and_then(|content| content.body)
            .and_then(|body| non_blank(Some(&body)).map(str::to_owned)),
    }
}

/// Return `true` when `link` leads to the comments of an entry, as a page or as
/// a feed.
///
/// `feed-rs` only sets these targets on the links of entries, never on those of
/// the feed itself.
fn is_comments_link(link: &Link) -> bool {
    matches!(
        link.target,
        Some(LinkTarget::Comments | LinkTarget::CommentsFeed)
    )
}

/// Pick the link pointing at the human-readable page of a feed or an entry.
///
/// Prefers `rel="alternate"`, then a link without `rel` (RSS `<link>` and JSON
/// Feed URLs carry none). `self`, `hub`, and other relations are skipped. The
/// links to the comments of an entry carry no `rel` either: the caller removes
/// them first.
fn alternate_link(links: &[Link]) -> Option<&Link> {
    links
        .iter()
        .find(|link| {
            link.rel
                .as_deref()
                .is_some_and(|rel| rel.eq_ignore_ascii_case("alternate"))
        })
        .or_else(|| links.iter().find(|link| link.rel.is_none()))
}

/// Return the trimmed URL of a link, or `None` when absent or blank.
fn link_url(link: Option<&Link>) -> Option<String> {
    non_blank(link.map(|link| link.href.as_str())).map(str::to_owned)
}

/// Return the URL an RSS guid holds, or `None` when it is no web address.
///
/// A guid such as `post-1` is not an error: it only identifies the item. A URL
/// is written as `feed-rs` writes the links it parses (`https://host` becomes
/// `https://host/`), so that both compare equal.
fn guid_url(guid: &str) -> Option<String> {
    url::parse_http_url(guid).ok().map(String::from)
}

/// Return trimmed text content, or `None` when absent or blank.
fn text_content(text: Option<&Text>) -> Option<String> {
    non_blank(text.map(|text| text.content.as_str())).map(str::to_owned)
}

/// Clean an author name.
///
/// RSS `<author>` holds `email (Name)`; `feed-rs` splits off the email but
/// keeps the parentheses around the name, so they are removed here.
fn author_name(raw: &str) -> &str {
    let name = raw.trim();
    name.strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .map_or(name, str::trim)
}

/// Trim an optional text, mapping blank ones to `None`.
///
/// The one rule for texts that come from outside (documents, headers, files):
/// one that is blank says nothing, so it is the same as a missing one.
pub(crate) fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Sample feed documents shared by the parser and HTTP client tests.
#[cfg(test)]
pub(crate) mod samples {
    pub(crate) const RSS_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Example Blog</title>
    <link>https://blog.example.com/</link>
    <description>Posts</description>
    <item>
      <title>  First Post  </title>
      <link>https://blog.example.com/posts/1</link>
      <guid>post-1</guid>
      <author>jane@example.com (Jane Doe)</author>
      <pubDate>Thu, 01 Jan 2026 00:00:00 GMT</pubDate>
      <description>Summary of the first post</description>
    </item>
    <item>
      <title>Second Post</title>
      <link>/posts/2</link>
      <guid>post-2</guid>
      <description>   </description>
    </item>
  </channel>
</rss>"#;

    pub(crate) const ATOM_FEED: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Blog</title>
  <link rel="self" href="https://atom.example.com/atom.xml"/>
  <link rel="alternate" href="https://atom.example.com/"/>
  <id>urn:uuid:feed</id>
  <updated>2026-01-02T00:00:00Z</updated>
  <entry>
    <title>Atom Entry</title>
    <link rel="alternate" href="https://atom.example.com/entry"/>
    <id>urn:uuid:entry-1</id>
    <updated>2026-01-02T00:00:00Z</updated>
    <author><name>John Roe</name></author>
    <summary>Atom summary</summary>
    <content type="html">&lt;p&gt;Atom content&lt;/p&gt;</content>
  </entry>
</feed>"#;

    pub(crate) const JSON_FEED: &str = r#"{
  "version": "https://jsonfeed.org/version/1.1",
  "title": "JSON Blog",
  "home_page_url": "https://json.example.com/",
  "feed_url": "https://json.example.com/feed.json",
  "items": [
    {
      "id": "json-1",
      "url": "https://json.example.com/posts/1",
      "title": "JSON Item",
      "summary": "JSON summary",
      "content_text": "JSON content",
      "date_published": "2026-01-01T00:00:00Z",
      "authors": [{ "name": "Ada" }]
    }
  ]
}"#;

    /// 2026-01-01T00:00:00Z as Unix seconds.
    pub(crate) const JAN_1_2026: u64 = 1_767_225_600;
    /// 2026-01-02T00:00:00Z as Unix seconds.
    pub(crate) const JAN_2_2026: u64 = JAN_1_2026 + 86_400;
}

#[cfg(test)]
mod tests {
    use super::{
        samples::{ATOM_FEED, JAN_1_2026, JAN_2_2026, JSON_FEED, RSS_FEED},
        *,
    };

    #[test]
    fn test_parse_rss_feed() {
        let (feed, entries) = parse_feed(RSS_FEED.as_bytes(), None).unwrap();

        assert_eq!(feed.kind, FeedKind::Rss);
        assert_eq!(feed.title.as_deref(), Some("Example Blog"));
        assert_eq!(feed.site_url.as_deref(), Some("https://blog.example.com/"));

        let first = &entries[0];
        assert_eq!(first.guid, "post-1");
        assert_eq!(
            first.url.as_deref(),
            Some("https://blog.example.com/posts/1")
        );
        assert_eq!(first.title.as_deref(), Some("First Post"));
        assert_eq!(first.author.as_deref(), Some("Jane Doe"));
        assert_eq!(first.published, Some(JAN_1_2026));
        assert_eq!(first.summary.as_deref(), Some("Summary of the first post"));

        // Blank descriptions are normalized away.
        assert_eq!(entries[1].summary, None);
        assert_eq!(entries[1].published, None);
    }

    #[test]
    fn test_parse_atom_feed() {
        let (feed, entries) = parse_feed(ATOM_FEED.as_bytes(), None).unwrap();

        assert_eq!(feed.kind, FeedKind::Atom);
        assert_eq!(feed.title.as_deref(), Some("Atom Blog"));
        // The `self` link is skipped in favour of `alternate`.
        assert_eq!(feed.site_url.as_deref(), Some("https://atom.example.com/"));

        let entry = &entries[0];
        assert_eq!(entry.guid, "urn:uuid:entry-1");
        assert_eq!(entry.url.as_deref(), Some("https://atom.example.com/entry"));
        assert_eq!(entry.title.as_deref(), Some("Atom Entry"));
        assert_eq!(entry.author.as_deref(), Some("John Roe"));
        // No <published>: the updated date is used instead.
        assert_eq!(entry.published, Some(JAN_2_2026));
        assert_eq!(entry.summary.as_deref(), Some("Atom summary"));
        assert!(
            entry
                .content
                .as_deref()
                .is_some_and(|c| c.contains("Atom content"))
        );
    }

    #[test]
    fn test_parse_json_feed() {
        let (feed, entries) = parse_feed(JSON_FEED.as_bytes(), None).unwrap();

        assert_eq!(feed.kind, FeedKind::Json);
        assert_eq!(feed.title.as_deref(), Some("JSON Blog"));

        let entry = &entries[0];
        assert_eq!(entry.guid, "json-1");
        assert_eq!(
            entry.url.as_deref(),
            Some("https://json.example.com/posts/1")
        );
        assert_eq!(entry.title.as_deref(), Some("JSON Item"));
        assert_eq!(entry.author.as_deref(), Some("Ada"));
        assert_eq!(entry.published, Some(JAN_1_2026));
        assert_eq!(entry.summary.as_deref(), Some("JSON summary"));
        assert_eq!(entry.content.as_deref(), Some("JSON content"));
    }

    /// An empty `home_page_url` is the same as a missing one, with or without
    /// a base URL to resolve it against.
    #[test]
    fn test_blank_site_url_is_none() {
        for home_page_url in ["", "  "] {
            let document =
                JSON_FEED.replace("https://json.example.com/\"", &format!("{home_page_url}\""));
            assert_ne!(document, JSON_FEED);
            for base in [None, Some("https://json.example.com/feed.json")] {
                let (feed, _) = parse_feed(document.as_bytes(), base).unwrap();
                assert_eq!(feed.site_url, None, "{home_page_url:?}, {base:?}");
            }
        }
    }

    /// Parse an Atom feed whose single entry holds `entry_xml`.
    fn parse_atom_entry(entry_xml: &str) -> FetchedEntry {
        let atom = format!(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"
                    xmlns:media="http://search.yahoo.com/mrss/">
                <title>Channel</title><id>feed</id>
                <entry><id>entry</id><title>Video</title>{entry_xml}</entry>
            </feed>"#
        );
        let (_, mut entries) = parse_feed(atom.as_bytes(), None).unwrap();
        assert_eq!(entries.len(), 1);
        entries.remove(0)
    }

    /// A `media:group` as in a `YouTube` entry, holding `description_xml`.
    ///
    /// The `media:content` matters: `feed-rs` drops a group without media.
    fn media_group(description_xml: &str) -> String {
        format!(
            r#"<media:group>
                <media:content url="https://example.com/v.mp4" type="video/mp4"/>
                {description_xml}
            </media:group>"#
        )
    }

    #[test]
    fn test_summary_falls_back_to_media_description() {
        let entry = parse_atom_entry(&media_group(
            "<media:description>\n  About the video \n</media:description>",
        ));
        assert_eq!(entry.summary.as_deref(), Some("About the video"));
        assert_eq!(entry.content, None);
    }

    #[test]
    fn test_blank_media_description_stays_absent() {
        for description in [
            "<media:description/>",
            "<media:description></media:description>",
            "<media:description>  \n </media:description>",
        ] {
            let entry = parse_atom_entry(&media_group(description));
            assert_eq!(entry.summary, None, "{description}");
            assert_eq!(entry.content, None, "{description}");
        }
    }

    #[test]
    fn test_first_non_blank_media_description_is_used() {
        let groups = [" ", "Second", "Third"]
            .map(|text| media_group(&format!("<media:description>{text}</media:description>")));
        let entry = parse_atom_entry(&groups.concat());
        assert_eq!(entry.summary.as_deref(), Some("Second"));
    }

    #[test]
    fn test_summary_wins_over_media_description() {
        let group = media_group("<media:description>Media text</media:description>");
        let entry = parse_atom_entry(&format!("{group}<summary>Entry text</summary>"));
        assert_eq!(entry.summary.as_deref(), Some("Entry text"));
    }

    /// The fallback belongs to entry normalization, not to one feed format.
    #[test]
    fn test_media_description_fallback_in_rss() {
        let rss = r#"<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/"
                 xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
            <channel><title>Videos</title>
            <item><guid>media</guid>
              <media:content url="https://example.com/a.mp4" type="video/mp4"/>
              <media:description>From media</media:description></item>
            <item><guid>blank</guid><description>  </description>
              <media:content url="https://example.com/b.mp4" type="video/mp4"/>
              <media:description>From media too</media:description></item>
            <item><guid>both</guid><description>From item</description>
              <media:content url="https://example.com/c.mp4" type="video/mp4"/>
              <media:description>From media</media:description></item>
            <item><guid>podcast</guid><itunes:summary>From iTunes</itunes:summary></item>
            </channel></rss>"#;
        let (feed, entries) = parse_feed(rss.as_bytes(), None).unwrap();

        assert_eq!(feed.kind, FeedKind::Rss);
        let summaries: Vec<Option<&str>> = entries
            .iter()
            .map(|entry| entry.summary.as_deref())
            .collect();
        assert_eq!(
            summaries,
            [
                Some("From media"),
                Some("From media too"),
                Some("From item"),
                Some("From iTunes")
            ]
        );
    }

    #[test]
    fn test_shorts_link_is_kept() {
        let entry = parse_atom_entry(
            r#"<link rel="alternate" href="https://www.youtube.com/shorts/mfShort0001"/>"#,
        );
        assert_eq!(
            entry.url.as_deref(),
            Some("https://www.youtube.com/shorts/mfShort0001")
        );
    }

    /// Parse an RSS feed, served from `https://example.com/feed.xml`, whose
    /// single item holds `item_xml`.
    fn parse_rss_item(item_xml: &str) -> FetchedEntry {
        let rss = format!(
            r#"<rss version="2.0" xmlns:wfw="http://wellformedweb.org/CommentAPI/">
                <channel><title>Blog</title>
                <item><title>Post</title>{item_xml}</item>
            </channel></rss>"#
        );
        let (feed, mut entries) =
            parse_feed(rss.as_bytes(), Some("https://example.com/feed.xml")).unwrap();
        assert_eq!(feed.kind, FeedKind::Rss);
        assert_eq!(entries.len(), 1);
        entries.remove(0)
    }

    #[test]
    fn test_rss_guid_is_the_link_of_an_item_without_one() {
        for (item, guid, url) in [
            (
                "<guid>https://example.com/post</guid>",
                "https://example.com/post",
                Some("https://example.com/post"),
            ),
            (
                r#"<guid isPermaLink="true">http://example.com/post</guid>"#,
                "http://example.com/post",
                Some("http://example.com/post"),
            ),
            (
                r#"<guid isPermaLink="false">https://example.com/?p=12</guid>"#,
                "https://example.com/?p=12",
                Some("https://example.com/?p=12"),
            ),
            // An empty link is the same as no link.
            (
                "<link></link><guid>https://example.com/post</guid>",
                "https://example.com/post",
                Some("https://example.com/post"),
            ),
            // The link is written like a parsed one, the guid stays as it is.
            (
                "<guid>https://EXAMPLE.com</guid>",
                "https://EXAMPLE.com",
                Some("https://example.com/"),
            ),
            ("<guid>post-1</guid>", "post-1", None),
            (
                "<guid>tag:example.com,2026:1</guid>",
                "tag:example.com,2026:1",
                None,
            ),
            (
                "<guid>file:///etc/passwd</guid>",
                "file:///etc/passwd",
                None,
            ),
            ("<guid>/posts/1</guid>", "/posts/1", None),
        ] {
            let entry = parse_rss_item(item);
            assert_eq!(entry.guid, guid, "{item}");
            assert_eq!(entry.url.as_deref(), url, "{item}");
        }
    }

    /// The id that `feed-rs` makes up for an item without a guid is no link.
    #[test]
    fn test_rss_item_without_guid_or_link_has_no_url() {
        let entry = parse_rss_item("");
        assert_ne!(entry.guid, "");
        assert_eq!(entry.url, None);
    }

    #[test]
    fn test_rss_link_wins_over_the_guid() {
        for item in [
            "<link>https://example.com/link</link><guid>https://example.com/guid</guid>",
            "<guid>https://example.com/guid</guid><link>https://example.com/link</link>",
        ] {
            let entry = parse_rss_item(item);
            assert_eq!(entry.guid, "https://example.com/guid", "{item}");
            assert_eq!(entry.url.as_deref(), Some("https://example.com/link"));
        }
    }

    #[test]
    fn test_comments_are_never_the_link_of_an_rss_item() {
        let page = "<comments>https://example.com/post/comments</comments>";
        let feed = "<wfw:commentRss>https://example.com/post/feed</wfw:commentRss>";
        for comments in [page, feed, &format!("{page}{feed}")] {
            for (rest, url) in [
                (
                    "<link>https://example.com/post</link><guid>post-1</guid>",
                    Some("https://example.com/post"),
                ),
                (
                    "<guid>https://example.com/guid</guid>",
                    Some("https://example.com/guid"),
                ),
                ("<guid>post-1</guid>", None),
            ] {
                let item = format!("{comments}{rest}");
                assert_eq!(parse_rss_item(&item).url.as_deref(), url, "{item}");
            }
        }
    }

    /// `feed-rs` also reads `wfw:commentRss` in Atom entries.
    #[test]
    fn test_comments_are_never_the_link_of_an_atom_entry() {
        let entry = parse_atom_entry(
            r#"<wfw:commentRss xmlns:wfw="http://wellformedweb.org/CommentAPI/"
                >https://example.com/post/feed</wfw:commentRss>"#,
        );
        assert_eq!(entry.url, None);
    }

    #[test]
    fn test_atom_and_json_ids_are_never_links() {
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <title>Blog</title><id>feed</id>
            <entry><id>https://example.com/post</id><title>Post</title></entry>
        </feed>"#;
        let json = r#"{
            "version": "https://jsonfeed.org/version/1.1",
            "title": "Blog",
            "items": [{ "id": "https://example.com/post", "content_text": "Post" }]
        }"#;
        for (document, kind) in [(atom, FeedKind::Atom), (json, FeedKind::Json)] {
            let (feed, entries) = parse_feed(document.as_bytes(), None).unwrap();
            assert_eq!(feed.kind, kind);
            assert_eq!(entries.len(), 1, "{kind:?}");
            assert_eq!(entries[0].guid, "https://example.com/post", "{kind:?}");
            assert_eq!(entries[0].url, None, "{kind:?}");
        }
    }

    #[test]
    fn test_parse_invalid_documents_fail() {
        for body in ["", "not xml at all", "<html><body>page</body></html>", "{}"] {
            assert!(
                matches!(
                    parse_feed(body.as_bytes(), None),
                    Err(MetroError::Generic(_))
                ),
                "expected parse error for {body:?}"
            );
        }
    }

    #[test]
    fn test_author_name_strips_rss_parentheses() {
        assert_eq!(author_name("(Jane Doe)"), "Jane Doe");
        assert_eq!(author_name("  ( Jane Doe )  "), "Jane Doe");
        assert_eq!(author_name("Jane Doe"), "Jane Doe");
        assert_eq!(author_name("Jane (JD) Doe"), "Jane (JD) Doe");
        assert_eq!(author_name("()"), "");
    }

    #[test]
    fn test_parse_feed_generates_missing_guid() {
        let rss = r#"<rss version="2.0"><channel><title>t</title>
            <item><title>No guid</title><link>https://example.com/a</link></item>
            </channel></rss>"#;
        let (_, entries) = parse_feed(rss.as_bytes(), None).unwrap();
        assert_ne!(entries[0].guid, "");
    }
}
