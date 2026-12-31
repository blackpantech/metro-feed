//! Classification of what a user types for a `YouTube` channel.
//!
//! [`classify_input`] looks at the text only. Surrounding whitespace is
//! ignored, and the outcome is:
//!
//! | Input | Outcome |
//! |---|---|
//! | `UC…` | [`YoutubeInput::ChannelId`] |
//! | `/channel/UC…` | [`YoutubeInput::ChannelId`] |
//! | `/feeds/videos.xml?channel_id=UC…` | [`YoutubeInput::ChannelId`] |
//! | `@name`, `/@name` | [`YoutubeInput::Handle`] |
//! | `/c/name`, `/user/name`, `/name` | [`YoutubeInput::LegacyName`] |
//! | any other `/feeds/…` URL, such as a playlist feed | [`YoutubeInput::NotYoutube`] |
//! | any other page (video, Short, playlist, homepage, …), `youtu.be` | [`YoutubeInput::Unsupported`] |
//! | another host, text that is not a URL | [`YoutubeInput::NotYoutube`] |
//! | malformed channel input | [`MetroError::Usage`] |
//!
//! Paths stand for URLs on one of the [`CHANNEL_HOSTS`]. The scheme can be left
//! out, as in `youtube.com/@name`: `https` is assumed. Query parameters,
//! fragments, trailing slashes and extra path segments (`/@name/videos`) are
//! ignored.
//!
//! - **`NotYoutube` is not an error**: it hands the input to the regular feed
//!   path, which also reports text that is not an `http(s)` URL. Playlist
//!   feeds take that path because they are plain Atom feeds without a channel
//!   identity. So do the feeds of a username (`?user=name`), whose channel is
//!   only known once they are fetched
//!   ([`super::channel_id_from_fetched_feed`]).
//! - **`/name`** is the oldest form of a channel URL. Pages that are not channels
//!   look the same, so it is only taken for a name when nothing follows it but
//!   one of the [`CHANNEL_TABS`], and when it is none of the [`SITE_PAGES`]. The
//!   page then tells whether there is such a channel.
//! - **Malformed input** is input that is clearly meant as a channel but
//!   cannot be one: nothing at all, `@` alone, text starting with `UC` that
//!   is not a channel id, `/channel/` without a valid id, a channel feed URL
//!   with an invalid id, or a `YouTube` URL whose scheme is not `http(s)`.
//! - **Names are validated leniently** (not empty, no `/`, `?`, `#` or
//!   whitespace), because handles can be Unicode and only `YouTube` knows
//!   which ones exist. Names are percent-decoded, so `@café`, `/@caf%C3%A9` and
//!   `@caf%C3%A9`, copied from a URL, are the same handle.

use std::borrow::Cow;

use ::url::{Url, form_urlencoded};

use super::channel::ChannelId;
use crate::{MetroError, url};

/// Hosts that serve channel pages and channel feeds.
const CHANNEL_HOSTS: &[&str] = &["youtube.com", "www.youtube.com", "m.youtube.com"];

/// Host of the short video links.
pub(super) const SHORT_LINK_HOST: &str = "youtu.be";

/// Pages of a channel, which can follow its name in a URL.
const CHANNEL_TABS: &[&str] = &[
    "about",
    "channels",
    "community",
    "featured",
    "live",
    "playlists",
    "podcasts",
    "posts",
    "releases",
    "shorts",
    "store",
    "streams",
    "videos",
];

/// Pages of the site itself whose URL looks like that of a channel, `/<name>`.
///
/// The list need not be complete. Another such page is requested, and reported
/// as holding no channel id.
const SITE_PAGES: &[&str] = &["account", "feed", "premium", "results"];

/// Hint appended to messages about input that is not a channel.
const ACCEPTED_FORMS: &str = "use a channel URL, an @handle or a UC… channel id";

/// Which legacy namespace a [`YoutubeInput::LegacyName`] belongs to.
///
/// They are separate: `/c/foo` and `/user/foo` can be different channels, so the
/// namespace is needed to find the channel page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyKind {
    /// A custom URL, `/c/<name>`.
    Custom,
    /// A username, `/user/<name>`.
    User,
    /// A name directly after the host, `/<name>`.
    Root,
}

impl LegacyKind {
    /// The part of the path that precedes the name (`/c/`, `/user/` or `/`).
    #[must_use]
    pub fn path_prefix(self) -> &'static str {
        match self {
            Self::Custom => "/c/",
            Self::User => "/user/",
            Self::Root => "/",
        }
    }
}

/// What a user's input designates; see [`classify_input`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YoutubeInput {
    /// A channel whose id is known, so its feed URL is too.
    ChannelId(ChannelId),
    /// A handle, without its `@` and not percent-encoded.
    Handle(String),
    /// A pre-handle channel name, not percent-encoded.
    LegacyName {
        /// Namespace of the name.
        kind: LegacyKind,
        /// The name itself.
        name: String,
    },
    /// A `YouTube` page that does not designate a channel.
    Unsupported {
        /// User-facing explanation, including the accepted channel forms.
        reason: String,
    },
    /// Not `YouTube` channel input: left to the regular feed path.
    NotYoutube,
}

/// The channel `raw` designates by its id, read as [`classify_input`] does.
///
/// Returns `None` for everything else, including malformed input, as well as
/// handles and legacy names, whose id is not known.
pub(super) fn channel_id_from_input(raw: &str) -> Option<ChannelId> {
    match classify_input(raw) {
        Ok(YoutubeInput::ChannelId(id)) => Some(id),
        _ => None,
    }
}

/// Classify user input without network access.
///
/// The accepted forms are documented at the module level.
///
/// # Errors
///
/// Returns [`MetroError::Usage`] for malformed channel input.
pub fn classify_input(raw: &str) -> Result<YoutubeInput, MetroError> {
    let input = raw.trim();
    if input.is_empty() {
        return Err(MetroError::Usage(format!(
            "the input must not be empty: {ACCEPTED_FORMS}"
        )));
    }
    if let Some(handle) = input.strip_prefix('@') {
        return validate_name(decode_segment(handle), input).map(YoutubeInput::Handle);
    }
    // No supported URL scheme starts with `UC`, so this can only be an id.
    if input.starts_with("UC") {
        return input.parse().map(YoutubeInput::ChannelId);
    }

    let Ok(url) = Url::parse(&with_scheme(input)) else {
        return Ok(YoutubeInput::NotYoutube);
    };
    let is_short_link = url.host_str() == Some(SHORT_LINK_HOST);
    if !is_short_link && !has_channel_host(&url) {
        return Ok(YoutubeInput::NotYoutube);
    }
    if !url::is_http(&url) {
        return Err(MetroError::Usage(format!(
            "unsupported URL scheme {:?} in {input:?}: only http and https are supported",
            url.scheme()
        )));
    }
    if is_short_link {
        return Ok(unsupported("a youtu.be video link"));
    }
    classify_page(&url, input)
}

/// Put `https://` before text that starts with a known host, the way browsers
/// show and accept URLs. Any other text is returned unchanged.
fn with_scheme(input: &str) -> Cow<'_, str> {
    let host = input.split(['/', '?', '#']).next().unwrap_or_default();
    let is_known = CHANNEL_HOSTS
        .iter()
        .chain([&SHORT_LINK_HOST])
        .any(|known| host.eq_ignore_ascii_case(known));
    if is_known {
        Cow::Owned(format!("https://{input}"))
    } else {
        Cow::Borrowed(input)
    }
}

/// Classify an `http(s)` URL on one of the [`CHANNEL_HOSTS`].
///
/// `input` is the text the user typed, quoted in error messages.
fn classify_page(url: &Url, input: &str) -> Result<YoutubeInput, MetroError> {
    if let Some(id) = feed_channel_param(url) {
        return id.parse().map(YoutubeInput::ChannelId);
    }

    let mut segments = path_segments(url);
    let first = segments.next().unwrap_or_default();
    // A missing segment is an empty id or name, which validation rejects.
    let second = segments.next().unwrap_or_default();

    if let Some(handle) = decode_segment(first).strip_prefix('@') {
        return validate_name(handle.to_string(), input).map(YoutubeInput::Handle);
    }
    let legacy_name = |kind, segment| {
        validate_name(decode_segment(segment), input)
            .map(|name| YoutubeInput::LegacyName { kind, name })
    };
    match first {
        "channel" => second.parse().map(YoutubeInput::ChannelId),
        "c" => legacy_name(LegacyKind::Custom, second),
        "user" => legacy_name(LegacyKind::User, second),
        "feeds" => Ok(YoutubeInput::NotYoutube),
        "watch" => Ok(unsupported("a YouTube video page")),
        "shorts" => Ok(unsupported("a YouTube Short")),
        "playlist" => Ok(unsupported("a YouTube playlist page")),
        name if is_root_name(name, second) => legacy_name(LegacyKind::Root, name),
        _ => Ok(unsupported("this YouTube page")),
    }
}

/// Whether a path that starts with the segments `first` and `second` can be
/// that of a channel known by a name directly after the host. A missing segment
/// is empty.
fn is_root_name(first: &str, second: &str) -> bool {
    !first.is_empty()
        && !SITE_PAGES.contains(&first)
        && (second.is_empty() || CHANNEL_TABS.contains(&second))
}

/// Build [`YoutubeInput::Unsupported`] for `page`, a noun phrase.
fn unsupported(page: &str) -> YoutubeInput {
    YoutubeInput::Unsupported {
        reason: format!("{page} is not a channel: {ACCEPTED_FORMS}"),
    }
}

/// Check a decoded handle or legacy name, and return it unchanged.
fn validate_name(name: String, input: &str) -> Result<String, MetroError> {
    let is_forbidden = |c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace();
    if name.is_empty() || name.contains(is_forbidden) {
        return Err(MetroError::Usage(format!(
            "invalid YouTube channel name in {input:?}: {ACCEPTED_FORMS}"
        )));
    }
    Ok(name)
}

/// The raw `channel_id` parameter of a channel feed URL.
///
/// Returns `None` when `url` is not a feed on one of the [`CHANNEL_HOSTS`] or
/// has no such parameter (a playlist feed, or a channel feed that names the
/// channel by its username, `?user=`). The value is not validated, so
/// callers choose between rejecting and ignoring an invalid id. The scheme is
/// not checked either; see [`url::is_http`].
pub(super) fn feed_channel_param(url: &Url) -> Option<String> {
    if !is_video_feed(url) {
        return None;
    }
    url.query_pairs()
        .find(|(key, _)| key == "channel_id")
        .map(|(_, value)| value.into_owned())
}

/// Whether `url` is a video feed (of a channel or a playlist) on one of the
/// [`CHANNEL_HOSTS`]. The scheme is not checked; see [`url::is_http`].
pub(super) fn is_video_feed(url: &Url) -> bool {
    has_channel_host(url) && path_segments(url).eq(["feeds", "videos.xml"])
}

/// Return `true` when `url` is on one of the [`CHANNEL_HOSTS`].
fn has_channel_host(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| CHANNEL_HOSTS.contains(&host))
}

/// The non-empty path segments, so extra and trailing slashes don't matter.
pub(super) fn path_segments(url: &Url) -> impl Iterator<Item = &str> {
    url.path().split('/').filter(|segment| !segment.is_empty())
}

/// Percent-decode one path segment, or a handle typed on its own.
///
/// Reuses the form decoder of the `url` crate, which has no path decoder. The
/// three characters that are special in a form but literal in a path are
/// escaped first. Invalid UTF-8 becomes U+FFFD: such a name matches no
/// channel.
fn decode_segment(segment: &str) -> String {
    let escaped = segment
        .replace('+', "%2B")
        .replace('&', "%26")
        .replace('=', "%3D");
    form_urlencoded::parse(escaped.as_bytes())
        .next()
        .map(|(name, _)| name.into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "UCmetroFixtureChannel001";

    fn channel() -> YoutubeInput {
        YoutubeInput::ChannelId(ID.parse().unwrap())
    }

    fn handle(name: &str) -> YoutubeInput {
        YoutubeInput::Handle(name.to_string())
    }

    fn legacy(kind: LegacyKind, name: &str) -> YoutubeInput {
        YoutubeInput::LegacyName {
            kind,
            name: name.to_string(),
        }
    }

    /// Assert that every input is classified as `expected`.
    fn assert_all(inputs: &[&str], expected: &YoutubeInput) {
        for input in inputs {
            assert_eq!(&classify_input(input).unwrap(), expected, "{input:?}");
        }
    }

    /// Assert that every input is a usage error.
    fn assert_all_usage(inputs: &[&str]) {
        for input in inputs {
            let result = classify_input(input);
            assert!(
                matches!(result, Err(MetroError::Usage(_))),
                "{input:?}: {result:?}"
            );
        }
    }

    #[test]
    fn test_classify_channel_id_forms() {
        assert_all(
            &[
                "UCmetroFixtureChannel001",
                "  UCmetroFixtureChannel001\n",
                "https://www.youtube.com/channel/UCmetroFixtureChannel001",
                "http://youtube.com/channel/UCmetroFixtureChannel001",
                "https://m.youtube.com/channel/UCmetroFixtureChannel001/videos",
                "https://www.youtube.com/channel/UCmetroFixtureChannel001?si=x",
                "https://www.youtube.com/channel/UCmetroFixtureChannel001/",
                "https://www.youtube.com/channel/UCmetroFixtureChannel001#about",
                "https://www.youtube.com/channel/UCmetroFixtureChannel001/?utm_source=a&fbclid=b#c",
                "HTTPS://WWW.YouTube.COM/channel/UCmetroFixtureChannel001",
            ],
            &channel(),
        );
    }

    #[test]
    fn test_classify_channel_feed_url_as_channel_id() {
        assert_all(
            &[
                "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
                "http://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
                "https://m.youtube.com/feeds/videos.xml?a=1&channel_id=UCmetroFixtureChannel001&b=2",
            ],
            &channel(),
        );
    }

    #[test]
    fn test_classify_preserves_channel_id_case() {
        let input = "https://www.youtube.com/channel/UCMETROfixtureCHANNEL001";
        let YoutubeInput::ChannelId(id) = classify_input(input).unwrap() else {
            panic!("expected a channel id");
        };
        assert_eq!(id.as_str(), "UCMETROfixtureCHANNEL001");
    }

    #[test]
    fn test_classify_handles() {
        assert_all(
            &[
                "@foo",
                " @foo ",
                "https://www.youtube.com/@foo",
                "https://www.youtube.com/@foo/",
                "https://www.youtube.com/@foo/featured",
                "http://m.youtube.com/@foo?si=x&utm_source=y#z",
                "https://youtube.com/%40foo",
            ],
            &handle("foo"),
        );
        assert_all(&["@Foo.Bar-1_2"], &handle("Foo.Bar-1_2"));
    }

    #[test]
    fn test_classify_unicode_handles_are_decoded() {
        assert_all(
            &[
                "@café",
                "@caf%C3%A9",
                "https://www.youtube.com/@café",
                "https://www.youtube.com/@caf%C3%A9/videos",
            ],
            &handle("café"),
        );
        assert_all(
            &["@日本語", "https://www.youtube.com/@日本語"],
            &handle("日本語"),
        );
    }

    /// What looks like an escape but is not one is a part of the name.
    #[test]
    fn test_classify_typed_handle_keeps_other_characters() {
        assert_all(&["@a+b&c=d%", "@a%2Bb&c%3Dd%25"], &handle("a+b&c=d%"));
    }

    #[test]
    fn test_classify_url_name_keeps_form_characters() {
        assert_all(
            &[
                "https://www.youtube.com/c/a+b&c=d",
                "https://www.youtube.com/c/a%2Bb%26c%3Dd",
            ],
            &legacy(LegacyKind::Custom, "a+b&c=d"),
        );
    }

    #[test]
    fn test_classify_legacy_names() {
        assert_all(
            &[
                "https://www.youtube.com/c/foo",
                "http://youtube.com/c/foo/videos?si=x#y",
            ],
            &legacy(LegacyKind::Custom, "foo"),
        );
        assert_all(
            &[
                "https://www.youtube.com/user/foo",
                "https://m.youtube.com/user/foo/",
            ],
            &legacy(LegacyKind::User, "foo"),
        );
    }

    #[test]
    fn test_classify_names_directly_after_the_host() {
        assert_all(
            &[
                "https://www.youtube.com/foo",
                "https://youtube.com/foo/",
                "http://m.youtube.com/foo?si=x#y",
                "https://www.youtube.com/foo/videos",
                "https://www.youtube.com/foo/about/",
            ],
            &legacy(LegacyKind::Root, "foo"),
        );
        assert_all(
            &["https://www.youtube.com/caf%C3%A9"],
            &legacy(LegacyKind::Root, "café"),
        );
    }

    /// The tabs are written out rather than read from [`CHANNEL_TABS`], so that
    /// removing one from the constant fails the test.
    #[test]
    fn test_classify_root_name_followed_by_any_channel_tab() {
        for tab in [
            "about",
            "channels",
            "community",
            "featured",
            "live",
            "playlists",
            "podcasts",
            "posts",
            "releases",
            "shorts",
            "store",
            "streams",
            "videos",
        ] {
            let input = format!("https://www.youtube.com/foo/{tab}");
            assert_all(&[&input], &legacy(LegacyKind::Root, "foo"));
        }
    }

    #[test]
    fn test_classify_unsupported_pages() {
        for (input, page) in [
            ("https://www.youtube.com/watch?v=xyz", "video page"),
            ("https://m.youtube.com/watch?v=xyz&list=PL1", "video page"),
            ("https://youtu.be/xyz", "youtu.be"),
            ("http://youtu.be/xyz?t=10", "youtu.be"),
            ("https://www.youtube.com/shorts/xyz", "Short"),
            ("https://www.youtube.com/playlist?list=PL1", "playlist page"),
            ("https://www.youtube.com/", "this YouTube page"),
            (
                "https://www.youtube.com/feed/subscriptions",
                "this YouTube page",
            ),
            ("https://www.youtube.com/feed", "this YouTube page"),
            ("https://www.youtube.com/account", "this YouTube page"),
            ("https://www.youtube.com/premium", "this YouTube page"),
            (
                "https://www.youtube.com/results?search_query=foo",
                "this YouTube page",
            ),
            ("https://www.youtube.com/embed/xyz", "this YouTube page"),
            ("https://www.youtube.com/live/xyz", "this YouTube page"),
            ("https://www.youtube.com/hashtag/foo", "this YouTube page"),
        ] {
            let YoutubeInput::Unsupported { reason } = classify_input(input).unwrap() else {
                panic!("{input:?} should be unsupported");
            };
            assert!(reason.contains(page), "{input:?}: {reason}");
            assert!(reason.contains(ACCEPTED_FORMS), "{input:?}: {reason}");
        }
    }

    #[test]
    fn test_classify_known_hosts_without_a_scheme() {
        assert_all(
            &[
                "youtube.com/@foo",
                "www.youtube.com/@foo/videos",
                "  M.YouTube.com/@foo?si=x ",
            ],
            &handle("foo"),
        );
        assert_all(
            &[
                "www.youtube.com/channel/UCmetroFixtureChannel001",
                "youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            ],
            &channel(),
        );
        assert_all(&["youtube.com/foo"], &legacy(LegacyKind::Root, "foo"));
        for input in ["youtu.be/xyz", "youtube.com", "youtube.com/watch?v=xyz"] {
            let result = classify_input(input).unwrap();
            assert!(
                matches!(result, YoutubeInput::Unsupported { .. }),
                "{input:?}: {result:?}"
            );
        }
        assert_all_usage(&["youtube.com/channel/UCshort", "youtube.com/@"]);
        // Only the exact hosts are recognized.
        assert_all(
            &[
                "notyoutube.com/@foo",
                "youtube.com.example.com/@foo",
                "youtube.com@example.com/@foo",
                "youtube.community/@foo",
            ],
            &YoutubeInput::NotYoutube,
        );
    }

    #[test]
    fn test_classify_non_youtube_input() {
        assert_all(
            &[
                "https://example.com",
                "https://example.com/feed.xml",
                "https://example.com/channel/UCmetroFixtureChannel001",
                "https://example.com/@foo",
                // Look-alike hosts.
                "https://notyoutube.com/@foo",
                "https://youtube.com.example.com/@foo",
                "https://example.com/?u=https://www.youtube.com/@foo",
                "https://www.youtube.com@example.com/@foo",
                // Left to the regular path, which reports invalid URLs.
                "example.com/@foo",
                "foo",
                "ftp://example.com/feed.xml",
            ],
            &YoutubeInput::NotYoutube,
        );
    }

    #[test]
    fn test_classify_feeds_without_channel_are_regular_feeds() {
        assert_all(
            &[
                "https://www.youtube.com/feeds/videos.xml?playlist_id=PL1",
                "https://www.youtube.com/feeds/videos.xml?user=foo",
                "https://www.youtube.com/feeds/videos.xml",
            ],
            &YoutubeInput::NotYoutube,
        );
    }

    #[test]
    fn test_classify_malformed_ids_are_usage_errors() {
        assert_all_usage(&[
            "UC",
            // 23 and 25 characters, then a bad character.
            "UCmetroFixtureChannel01",
            "UCmetroFixtureChannel0001",
            "UCmetroFixtureChannel0.1",
            "https://youtube.com/channel",
            "https://youtube.com/channel/",
            "https://youtube.com/channel/UCshort",
            "https://youtube.com/channel/foo",
            "https://youtube.com/feeds/videos.xml?channel_id=",
            "https://youtube.com/feeds/videos.xml?channel_id=UCshort",
        ]);
    }

    #[test]
    fn test_classify_malformed_names_are_usage_errors() {
        assert_all_usage(&[
            "",
            "   ",
            "@",
            "@foo bar",
            "@foo/videos",
            "@foo?si=x",
            "@foo#x",
            "@foo%2Fvideos",
            "@foo%20bar",
            "https://youtube.com/@",
            "https://youtube.com/@/videos",
            "https://youtube.com/@foo%2Fbar",
            "https://youtube.com/c/",
            "https://youtube.com/user",
            "https://youtube.com/c/foo%20bar",
        ]);
    }

    #[test]
    fn test_classify_non_http_youtube_url_is_usage_error() {
        assert_all_usage(&[
            "ftp://www.youtube.com/channel/UCmetroFixtureChannel001",
            "ftp://youtube.com/@foo",
            "ftp://youtu.be/xyz",
        ]);
    }
}
