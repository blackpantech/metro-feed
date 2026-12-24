//! Reading the channel id from a `YouTube` channel page.
//!
//! The page of a handle or legacy name states the id of its channel in
//! several places. [`extract_channel_id`] tries these markers in order, and
//! the first one that holds a valid id wins:
//!
//! 1. `<link rel="canonical">`, whose `href` is the `/channel/UC…` page.
//! 2. `<meta itemprop="identifier">`, whose `content` is the id.
//! 3. `<link rel="alternate" type="application/rss+xml">`, whose `href` is
//!    the channel feed, with the id in its `channel_id` parameter.
//! 4. The `"externalId"` key of the inline JSON page data.
//!
//! They normally all agree. Having four means that the loss of one, or an
//! invalid value in it, does not break resolution: that marker is skipped.
//! The standard HTML markers come first because they are the least likely to
//! change meaning; the undocumented JSON is the last resort.
//!
//! # Ids that are never used
//!
//! A channel page also names many **other** channels, and using one of those
//! ids would silently subscribe to the wrong channel:
//!
//! - `"browseId"` holds the ids of featured and related channels, often
//!   before the page's own.
//! - `"channelId"` is absent from channel pages; where it appears, nothing
//!   says that it is the page's own channel.
//! - Free text matching `UC…` can be garbage, such as a part of an encoded
//!   blob.
//!
//! # Page layout
//!
//! The whole page is examined. The HTML markers sit after the end of the
//! `<head>`, and the JSON key is near the end of a page of up to 2.5 MB, so
//! looking only at the head or at the first bytes would miss them.

use scraper::{ElementRef, Html, node::Element};

use super::{
    channel::ChannelId,
    feed_url,
    input::{self, YoutubeInput},
};

/// Media type of the link to the channel feed.
const RSS_MEDIA_TYPE: &str = "application/rss+xml";

/// Text that precedes the page's own id in the inline JSON.
const EXTERNAL_ID_KEY: &str = r#""externalId":""#;

/// Find the id of the channel a page belongs to.
///
/// The markers and their order are documented at the module level. Returns
/// `None` when no marker holds a valid id, as on a consent page.
#[must_use]
pub fn extract_channel_id(html: &str) -> Option<ChannelId> {
    let document = Html::parse_document(html);
    let find = |marker: fn(&Element) -> Option<ChannelId>| {
        document
            .tree
            .root()
            .descendants()
            .filter_map(ElementRef::wrap)
            .find_map(|element| marker(element.value()))
    };

    find(canonical_link_id)
        .or_else(|| find(identifier_meta_id))
        .or_else(|| find(rss_link_id))
        .or_else(|| external_id(html))
}

/// The id in a canonical link to a channel page.
fn canonical_link_id(element: &Element) -> Option<ChannelId> {
    if element.name() != "link" || !has_token(element, "rel", "canonical") {
        return None;
    }
    // A canonical link to a handle page is valid too, but holds no id.
    match input::classify_input(element.attr("href")?) {
        Ok(YoutubeInput::ChannelId(id)) => Some(id),
        _ => None,
    }
}

/// The id in an `itemprop="identifier"` meta.
fn identifier_meta_id(element: &Element) -> Option<ChannelId> {
    if element.name() != "meta" || !has_token(element, "itemprop", "identifier") {
        return None;
    }
    element.attr("content")?.parse().ok()
}

/// The id in a link to the channel's RSS feed.
fn rss_link_id(element: &Element) -> Option<ChannelId> {
    let is_rss = element
        .attr("type")
        .is_some_and(|value| value.eq_ignore_ascii_case(RSS_MEDIA_TYPE));
    if element.name() != "link" || !has_token(element, "rel", "alternate") || !is_rss {
        return None;
    }
    feed_url::channel_id_from_feed_url(element.attr("href")?)
}

/// The id under the `externalId` key of the inline JSON.
///
/// A plain text scan: the JSON is embedded in a script, and parsing megabytes
/// of undocumented structure to reach one key would only add ways to fail.
fn external_id(html: &str) -> Option<ChannelId> {
    html.split(EXTERNAL_ID_KEY)
        .skip(1)
        .find_map(|rest| rest.split_once('"')?.0.parse().ok())
}

/// Return `true` when a space-separated attribute contains `token`.
fn has_token(element: &Element, attribute: &str, token: &str) -> bool {
    element.attr(attribute).is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|candidate| candidate.eq_ignore_ascii_case(token))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANONICAL: &str =
        r#"<link rel="canonical" href="https://www.youtube.com/channel/UCcanonicalLinkChannel01">"#;
    const IDENTIFIER: &str = r#"<meta itemprop="identifier" content="UCidentifierMetaChannel1">"#;
    const RSS: &str = r#"<link rel="alternate" type="application/rss+xml" title="RSS" href="https://www.youtube.com/feeds/videos.xml?channel_id=UCrssAlternateChannel001">"#;
    const EXTERNAL: &str =
        r#"<script>var ytInitialData = {"externalId":"UCexternalIdKeyChannel01"};</script>"#;

    /// Ids that must never be returned: other channels and look-alikes.
    const DECOYS: &str = concat!(
        r#"<link rel="alternate" media="handheld" href="https://m.youtube.com/@foo">"#,
        r#"<link itemprop="url" href="https://www.youtube.com/channel/UCdecoyItempropUrl000001">"#,
        r#"<a href="https://www.youtube.com/channel/UCdecoyAnchorChannel0001">Related</a>"#,
        "<p>UCdecoyPlainTextChannel1</p>",
        r#"<script>var data = {"browseId":"UCdecoyBrowseIdChannel01","#,
        r#""channelId":"UCdecoyChannelIdKey00001","#,
        r#""visitor":"CgtmaXh0UCx9QmFzZTY0QmxvYkRlY295MAA"};</script>"#,
    );

    /// A page with a closed head and `markers` in its body.
    fn page(markers: &[&str]) -> String {
        format!(
            "<!DOCTYPE html><html><head><title>t</title></head><body>{}</body></html>",
            markers.concat()
        )
    }

    /// The id extracted from a page with `markers`, as text.
    fn extract(markers: &[&str]) -> Option<String> {
        extract_channel_id(&page(markers)).map(|id| id.to_string())
    }

    #[test]
    fn test_each_marker_is_enough_alone() {
        for (marker, id) in [
            (CANONICAL, "UCcanonicalLinkChannel01"),
            (IDENTIFIER, "UCidentifierMetaChannel1"),
            (RSS, "UCrssAlternateChannel001"),
            (EXTERNAL, "UCexternalIdKeyChannel01"),
        ] {
            assert_eq!(extract(&[marker]).as_deref(), Some(id));
            assert_eq!(extract(&[DECOYS, marker, DECOYS]).as_deref(), Some(id));
        }
    }

    /// The documented order decides, not the position in the page.
    #[test]
    fn test_first_marker_in_documented_order_wins() {
        for (markers, id) in [
            (
                &[EXTERNAL, RSS, IDENTIFIER, CANONICAL][..],
                "UCcanonicalLinkChannel01",
            ),
            (&[EXTERNAL, RSS, IDENTIFIER], "UCidentifierMetaChannel1"),
            (&[EXTERNAL, RSS], "UCrssAlternateChannel001"),
        ] {
            assert_eq!(extract(markers).as_deref(), Some(id));
        }
    }

    #[test]
    fn test_invalid_marker_values_are_skipped() {
        let invalid = [
            r#"<link rel="canonical" href="https://www.youtube.com/channel/UCshort">"#,
            r#"<link rel="canonical" href="https://www.youtube.com/@foo">"#,
            r#"<link rel="canonical" href="https://example.com/channel/UCotherSiteChannel000001">"#,
            r#"<link rel="canonical" href="">"#,
            r#"<link rel="canonical">"#,
            r#"<meta itemprop="identifier" content="PLnotAChannelId000000001">"#,
            r#"<meta itemprop="identifier">"#,
            r#"<link rel="alternate" type="application/rss+xml" href="https://www.youtube.com/feeds/videos.xml?playlist_id=PL1">"#,
            r#"<link rel="alternate" type="application/rss+xml">"#,
            r#"<script>var a = {"externalId":"","b":{"externalId":"UCshort"}};</script>"#,
        ]
        .concat();

        assert_eq!(extract(&[&invalid]), None);
        for (marker, id) in [
            (CANONICAL, "UCcanonicalLinkChannel01"),
            (IDENTIFIER, "UCidentifierMetaChannel1"),
            (RSS, "UCrssAlternateChannel001"),
            (EXTERNAL, "UCexternalIdKeyChannel01"),
        ] {
            assert_eq!(extract(&[&invalid, marker]).as_deref(), Some(id));
        }
    }

    #[test]
    fn test_attributes_are_matched_leniently() {
        assert_eq!(
            extract(&[
                r#"<LINK REL="Canonical nofollow" HREF="https://m.youtube.com/channel/UCcanonicalLinkChannel01/">"#
            ])
            .as_deref(),
            Some("UCcanonicalLinkChannel01")
        );
        // `&amp;` is decoded by the HTML parser.
        assert_eq!(
            extract(&[
                r#"<link rel="alternate" type="Application/RSS+XML" href="https://www.youtube.com/feeds/videos.xml?a=1&amp;channel_id=UCrssAlternateChannel001">"#
            ])
            .as_deref(),
            Some("UCrssAlternateChannel001")
        );
    }

    #[test]
    fn test_other_ids_are_never_used() {
        assert_eq!(extract(&[DECOYS]), None);
    }

    #[test]
    fn test_pages_without_markers() {
        for html in ["", "   ", "not html", "<html></html>"] {
            assert_eq!(extract_channel_id(html), None, "{html:?}");
        }
        // Cut in the middle of the value.
        assert_eq!(
            extract_channel_id(r#"{"externalId":"UCexternalIdKeyChannel01"#),
            None
        );
    }

    /// Nothing limits the search to the head or to a prefix of the page.
    #[test]
    fn test_markers_deep_in_a_large_page_are_found() {
        let filler = format!("<script>var a = \"{}\";</script>", "x".repeat(3_000_000));
        for (marker, id) in [
            (CANONICAL, "UCcanonicalLinkChannel01"),
            (IDENTIFIER, "UCidentifierMetaChannel1"),
            (RSS, "UCrssAlternateChannel001"),
            (EXTERNAL, "UCexternalIdKeyChannel01"),
        ] {
            assert_eq!(extract(&[DECOYS, &filler, marker]).as_deref(), Some(id));
        }
    }
}

/// Tests on the shared pages, which keep the layout of live ones.
#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use super::*;
    use crate::test_utils;

    const ID: &str = "UCmetroFixtureChannel001";

    fn load(name: &str) -> String {
        String::from_utf8(test_utils::load_fixture(name).unwrap()).unwrap()
    }

    /// Remove the one occurrence of `marker` from `html`.
    fn remove(html: &str, marker: &str) -> String {
        assert_eq!(html.matches(marker).count(), 1, "{marker}");
        html.replace(marker, "")
    }

    /// The id is found whichever markers are left, down to the last one, and
    /// the related channels are not used once all are gone.
    #[test]
    fn test_channel_page_with_markers_removed_one_by_one() {
        let mut html = load("youtube/channel-page.html");
        for marker in [
            r#"<link rel="canonical" href="https://www.youtube.com/channel/UCmetroFixtureChannel001">"#,
            r#"<meta itemprop="identifier" content="UCmetroFixtureChannel001">"#,
            r#"<link rel="alternate" type="application/rss+xml" title="RSS" href="https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001">"#,
            r#""externalId":"UCmetroFixtureChannel001","#,
        ] {
            assert_eq!(
                extract_channel_id(&html)
                    .map(|id| id.to_string())
                    .as_deref(),
                Some(ID)
            );
            html = remove(&html, marker);
        }
        assert!(html.contains(r#""browseId":"UC"#));
        assert_eq!(extract_channel_id(&html), None);
    }

    #[test]
    fn test_consent_page_has_no_channel_id() {
        assert_eq!(extract_channel_id(&load("youtube/consent-page.html")), None);
    }
}
