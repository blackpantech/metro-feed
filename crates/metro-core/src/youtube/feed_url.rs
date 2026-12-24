//! `YouTube` channel URLs.
//!
//! The same channel feed can be written in many ways (scheme, host, extra
//! parameters). Subscriptions are deduplicated by URL, so each channel has
//! exactly one canonical feed URL ([`canonical_feed_url`]), and any variant
//! leads back to its id ([`channel_id_from_feed_url`]). "Same channel" then
//! means "same canonical URL".
//!
//! Playlist feeds share the `/feeds/videos.xml` path but have no channel id.
//! They are not recognized here and stay regular feeds.
//!
//! `YouTube` still serves channel feeds under a username
//! (`/feeds/videos.xml?user=name`). Only the fetched document tells which
//! channel that is: see [`channel_id_from_fetched_feed`].
//!
//! Page URLs come in two sorts: [`channel_url`] is the stable page of a known
//! channel, used as its site URL, while [`page_url`] is the page to read when
//! only a handle or legacy name is known.

use ::url::{Url, form_urlencoded};

use super::{
    channel::ChannelId,
    input::{self, LegacyKind, YoutubeInput},
};

/// Origin of every canonical `YouTube` URL, and the site that serves the channel
/// pages.
pub(crate) const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";

/// A channel page known by name only; see [`page_url`].
///
/// Names are not percent-encoded, as in [`super::YoutubeInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPage<'a> {
    /// The page of a handle, given without its `@`.
    Handle(&'a str),
    /// The page of a legacy name.
    LegacyName {
        /// Namespace of the name.
        kind: LegacyKind,
        /// The name itself.
        name: &'a str,
    },
}

/// The one feed URL under which a channel is stored.
#[must_use]
pub fn canonical_feed_url(id: &ChannelId) -> String {
    format!("{YOUTUBE_ORIGIN}/feeds/videos.xml?channel_id={id}")
}

/// The channel a feed URL belongs to.
///
/// Accepts any `http(s)` variant of a channel feed URL. Returns `None` for
/// every other text, including playlist feeds and channel pages, and for an
/// invalid `channel_id`.
#[must_use]
pub fn channel_id_from_feed_url(feed_url: &str) -> Option<ChannelId> {
    let url = Url::parse(feed_url).ok()?;
    if !input::has_http_scheme(&url) {
        return None;
    }
    input::feed_channel_param(&url)?.parse().ok()
}

/// The channel a fetched feed belongs to, when its URL does not hold the id.
///
/// `site_url` is the alternate link the document declares: the page of the
/// channel, for the feed of a username (`?user=name`).
///
/// Returns `None` for a URL that holds a valid id, which is the identity of the
/// feed whatever the document says ([`channel_id_from_feed_url`]).
///
/// Also returns `None` for a playlist feed, whatever it links to, since it does not
/// hold the videos of a channel, and for a feed that `YouTube` does not serve:
/// a third-party feed about a channel is a subscription of its own.
#[must_use]
pub fn channel_id_from_fetched_feed(feed_url: &str, site_url: &str) -> Option<ChannelId> {
    let url = Url::parse(feed_url).ok()?;
    if !input::has_http_scheme(&url) || !input::is_video_feed(&url) {
        return None;
    }
    let is_playlist = url.query_pairs().any(|(key, _)| key == "playlist_id");
    if is_playlist || channel_id_from_feed_url(feed_url).is_some() {
        return None;
    }
    match input::classify_input(site_url) {
        Ok(YoutubeInput::ChannelId(id)) => Some(id),
        _ => None,
    }
}

/// The public page of a channel, used as the site URL of its feed.
#[must_use]
pub fn channel_url(id: &ChannelId) -> String {
    format!("{YOUTUBE_ORIGIN}/channel/{id}")
}

/// The page to read to resolve a handle or legacy name to a channel id.
///
/// `base_url` is the site's origin (`https://www.youtube.com`, or a local
/// server in tests). The name is percent-encoded, since handles can be
/// Unicode.
#[must_use]
pub fn page_url(base_url: &str, page: ChannelPage<'_>) -> String {
    let base_url = base_url.trim_end_matches('/');
    match page {
        ChannelPage::Handle(handle) => format!("{base_url}/@{}", encode_segment(handle)),
        ChannelPage::LegacyName { kind, name } => {
            format!("{base_url}{}{}", kind.path_prefix(), encode_segment(name))
        }
    }
}

/// Percent-encode a name as one path segment.
///
/// The form encoder of the `url` crate escapes everything that matters in a
/// path. It writes a space as `+`, which is literal in a path; an original
/// `+` is already escaped by then, so the replacement is unambiguous.
fn encode_segment(name: &str) -> String {
    form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "UCmetroFixtureChannel001";
    const CANONICAL: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

    fn id() -> ChannelId {
        ID.parse().unwrap()
    }

    #[test]
    fn test_canonical_feed_url_round_trips() {
        assert_eq!(canonical_feed_url(&id()), CANONICAL);
        assert_eq!(channel_id_from_feed_url(CANONICAL), Some(id()));
    }

    #[test]
    fn test_feed_url_variants_canonicalize() {
        for variant in [
            "http://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "http://youtube.com/feeds/videos.xml?foo=1&channel_id=UCmetroFixtureChannel001",
            "https://m.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001&foo=1",
            "HTTPS://WWW.YOUTUBE.COM/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "https://youtube.com/feeds/videos.xml/?channel_id=UCmetroFixtureChannel001#top",
        ] {
            let id = channel_id_from_feed_url(variant).unwrap();
            assert_eq!(canonical_feed_url(&id), CANONICAL, "{variant}");
        }
    }

    #[test]
    fn test_channel_id_from_feed_url_ignores_other_urls() {
        for url in [
            "",
            "UCmetroFixtureChannel001",
            "https://www.youtube.com/feeds/videos.xml?playlist_id=PL1",
            "https://www.youtube.com/feeds/videos.xml",
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCshort",
            "https://www.youtube.com/feeds/other.xml?channel_id=UCmetroFixtureChannel001",
            "https://www.youtube.com/channel/UCmetroFixtureChannel001",
            "https://example.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "ftp://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
        ] {
            assert_eq!(channel_id_from_feed_url(url), None, "{url:?}");
        }
    }

    #[test]
    fn test_channel_id_from_fetched_feed() {
        let page = channel_url(&id());
        for feed_url in [
            "https://www.youtube.com/feeds/videos.xml?user=metro",
            "http://youtube.com/feeds/videos.xml?foo=1&user=metro",
        ] {
            assert_eq!(
                channel_id_from_fetched_feed(feed_url, &page),
                Some(id()),
                "{feed_url}"
            );
            // Pages that do not hold the id of a channel.
            for other in ["", "https://www.youtube.com/@metro", "https://example.com/"] {
                assert_eq!(
                    channel_id_from_fetched_feed(feed_url, other),
                    None,
                    "{other:?}"
                );
            }
        }
        for feed_url in [
            "https://www.youtube.com/feeds/videos.xml?playlist_id=PL1",
            "https://www.youtube.com/feeds/videos.xml?user=metro&playlist_id=PL1",
            // The URL already tells the channel, be it another one.
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel002",
            "https://www.youtube.com/feeds/other.xml?user=metro",
            "https://bridge.example.com/feeds/videos.xml?user=metro",
            "ftp://www.youtube.com/feeds/videos.xml?user=metro",
            "not a URL",
        ] {
            assert_eq!(
                channel_id_from_fetched_feed(feed_url, &page),
                None,
                "{feed_url}"
            );
        }
    }

    #[test]
    fn test_channel_url() {
        assert_eq!(
            channel_url(&id()),
            "https://www.youtube.com/channel/UCmetroFixtureChannel001"
        );
    }

    #[test]
    fn test_page_url_forms() {
        let custom = ChannelPage::LegacyName {
            kind: LegacyKind::Custom,
            name: "foo",
        };
        let user = ChannelPage::LegacyName {
            kind: LegacyKind::User,
            name: "foo",
        };
        assert_eq!(
            page_url(YOUTUBE_ORIGIN, ChannelPage::Handle("foo")),
            "https://www.youtube.com/@foo"
        );
        assert_eq!(
            page_url(YOUTUBE_ORIGIN, custom),
            "https://www.youtube.com/c/foo"
        );
        assert_eq!(
            page_url(YOUTUBE_ORIGIN, user),
            "https://www.youtube.com/user/foo"
        );
        assert_eq!(
            page_url("http://127.0.0.1:8080/", ChannelPage::Handle("foo")),
            "http://127.0.0.1:8080/@foo"
        );
    }

    #[test]
    fn test_page_url_percent_encodes_names() {
        for (name, encoded) in [
            ("café", "caf%C3%A9"),
            ("日本", "%E6%97%A5%E6%9C%AC"),
            ("a+b c", "a%2Bb%20c"),
            ("a/b?c#d%", "a%2Fb%3Fc%23d%25"),
            ("Foo.Bar-1_2", "Foo.Bar-1_2"),
        ] {
            assert_eq!(
                page_url(YOUTUBE_ORIGIN, ChannelPage::Handle(name)),
                format!("{YOUTUBE_ORIGIN}/@{encoded}")
            );
            for (kind, prefix) in [
                (LegacyKind::Custom, "/c/"),
                (LegacyKind::User, "/user/"),
                (LegacyKind::Root, "/"),
            ] {
                assert_eq!(
                    page_url(YOUTUBE_ORIGIN, ChannelPage::LegacyName { kind, name }),
                    format!("{YOUTUBE_ORIGIN}{prefix}{encoded}")
                );
            }
        }
    }

    #[test]
    fn test_page_url_is_classified_back_to_the_same_name() {
        for name in ["foo", "café", "日本語", "a+b&c=d%"] {
            assert_eq!(
                input::classify_input(&page_url(YOUTUBE_ORIGIN, ChannelPage::Handle(name)))
                    .unwrap(),
                YoutubeInput::Handle(name.to_string())
            );
            for kind in [LegacyKind::Custom, LegacyKind::User, LegacyKind::Root] {
                let page = page_url(YOUTUBE_ORIGIN, ChannelPage::LegacyName { kind, name });
                assert_eq!(
                    input::classify_input(&page).unwrap(),
                    YoutubeInput::LegacyName {
                        kind,
                        name: name.to_string()
                    }
                );
            }
        }
    }
}
