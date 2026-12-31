//! The identity of a `YouTube` video.
//!
//! The same video has many links, and its id is the only thing they share. An
//! id is exactly 11 characters from `[A-Za-z0-9_-]`, and it is case-sensitive.
//! [`VideoId::from_url`] finds it in these forms:
//!
//! | Form | Where |
//! |---|---|
//! | `/watch?v=ID` | any host of the site |
//! | `/shorts/ID`, `/live/ID`, `/embed/ID` | any host of the site |
//! | `/ID` | [`SHORT_LINK_HOST`] only |
//!
//! The hosts are those of `is_youtube_page`. Other parameters, such as a start
//! time or the playlist the video is played from, fragments and extra slashes
//! are ignored.
//!
//! - **No guess**: any other URL holds no video, so a form that is missing here
//!   makes two items of one video, and never one item of two videos. For the
//!   same reason the path must match entirely, and an id of another length is
//!   no id.
//! - **`/ID` on the other hosts** is the oldest form of a channel URL, and a
//!   channel name can have 11 characters too.
//! - **The embedded player** also plays playlists and the current live stream
//!   of a channel. The word that takes the place of the id then looks like one:
//!   see [`EMBED_PAGES`].

use ::url::Url;

use super::{
    channel,
    feed_url::YOUTUBE_ORIGIN,
    input::{self, SHORT_LINK_HOST},
    site,
};

/// Number of characters of a video id.
const LEN: usize = 11;

/// What follows `/embed/` when the player shows no given video: a playlist
/// (`/embed/videoseries?list=…`) or the live stream of a channel
/// (`/embed/live_stream?channel=…`).
///
/// Both words have the form of a video id. Taken for one, they would make a
/// single video of all the playlists, and another of all the channels.
const EMBED_PAGES: &[&str] = &["videoseries", "live_stream"];

/// A valid `YouTube` video id, such as `abcdefghijk`.
///
/// Can only be built from the URL of a video, so holding one proves that the
/// text is well-formed (not that the video exists). Every character is
/// URL-safe: the id needs no escaping in a path or query.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VideoId(String);

impl VideoId {
    /// The video that `url`, an `http(s)` URL, shows.
    ///
    /// The accepted forms are documented at the module level. Returns `None`
    /// for every other URL, such as a playlist, a channel or another site.
    pub(crate) fn from_url(url: &Url) -> Option<Self> {
        if !site::is_youtube_page(url) {
            return None;
        }
        let mut segments = input::path_segments(url);
        match (segments.next()?, segments.next(), segments.next()) {
            ("watch", None, None) => url
                .query_pairs()
                .find(|(key, _)| key == "v")
                .and_then(|(_, id)| Self::parse(&id)),
            ("embed", Some(page), None) if EMBED_PAGES.contains(&page) => None,
            ("shorts" | "live" | "embed", Some(id), None) => Self::parse(id),
            (id, None, None) if url.host_str() == Some(SHORT_LINK_HOST) => Self::parse(id),
            _ => None,
        }
    }

    /// The one URL that stands for the video, whatever the link it came from.
    pub(crate) fn canonical_url(&self) -> String {
        format!("{YOUTUBE_ORIGIN}/watch?v={}", self.0)
    }

    /// Read `text` as an id, exactly as given.
    fn parse(text: &str) -> Option<Self> {
        channel::is_id(text, LEN).then(|| Self(text.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANONICAL: &str = "https://www.youtube.com/watch?v=abcdefghijk";

    /// The canonical URL of the video in `url`, if there is one.
    fn canonical(url: &str) -> Option<String> {
        VideoId::from_url(&Url::parse(url).unwrap()).map(|id| id.canonical_url())
    }

    /// The hosts are written out rather than read from the list of `site`, so
    /// that removing one from it fails the test.
    #[test]
    fn test_every_form_on_every_host_is_the_same_video() {
        for host in [
            "youtube.com",
            "www.youtube.com",
            "m.youtube.com",
            "music.youtube.com",
            "youtu.be",
            "www.youtube-nocookie.com",
        ] {
            for path in [
                "watch?v=abcdefghijk",
                "shorts/abcdefghijk",
                "live/abcdefghijk",
                "embed/abcdefghijk",
            ] {
                for scheme in ["http", "https"] {
                    let url = format!("{scheme}://{host}/{path}");
                    assert_eq!(canonical(&url).as_deref(), Some(CANONICAL), "{url}");
                }
            }
        }
        for url in [
            "https://youtu.be/abcdefghijk",
            "http://youtu.be/abcdefghijk",
        ] {
            assert_eq!(canonical(url).as_deref(), Some(CANONICAL), "{url}");
        }
    }

    #[test]
    fn test_the_rest_of_the_url_is_ignored() {
        for url in [
            CANONICAL,
            "https://www.youtube.com/watch?v=abcdefghijk&t=120",
            "https://www.youtube.com/watch?app=desktop&v=abcdefghijk",
            "https://www.youtube.com/watch?list=PL1&index=2&v=abcdefghijk#comments",
            "https://www.youtube.com/watch/?v=abcdefghijk",
            "https://www.youtube.com//watch?v=abcdefghijk",
            "https://youtu.be/abcdefghijk?si=x&t=10",
            "https://youtu.be/abcdefghijk/#top",
            "https://www.youtube.com/shorts/abcdefghijk/?feature=share",
            "https://www.youtube.com/live/abcdefghijk?si=x",
            "https://www.youtube-nocookie.com/embed/abcdefghijk?start=10&list=PL1",
            "HTTPS://WWW.YouTube.COM/watch?v=abcdefghijk",
        ] {
            assert_eq!(canonical(url).as_deref(), Some(CANONICAL), "{url}");
        }
    }

    #[test]
    fn test_every_character_of_an_id_is_kept() {
        for id in ["ABCdefGHIjk", "abcDEFghiJK", "-_0123456-_", "___________"] {
            for url in [
                format!("https://www.youtube.com/watch?v={id}"),
                format!("https://youtu.be/{id}"),
            ] {
                assert_eq!(
                    canonical(&url),
                    Some(format!("https://www.youtube.com/watch?v={id}")),
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn test_invalid_ids_are_no_videos() {
        for id in [
            "",
            // 10 and 12 characters.
            "abcdefghij",
            "abcdefghijkl",
            // Characters outside the alphabet.
            "abcdefghij.",
            "abcde%20ghijk",
            // 11 bytes, but not 11 ASCII characters.
            "abcdefghi%C3%A9",
        ] {
            for url in [
                format!("https://www.youtube.com/watch?v={id}"),
                format!("https://www.youtube.com/shorts/{id}"),
                format!("https://www.youtube.com/live/{id}"),
                format!("https://www.youtube.com/embed/{id}"),
                format!("https://youtu.be/{id}"),
            ] {
                assert_eq!(canonical(&url), None, "{url}");
            }
        }
    }

    #[test]
    fn test_other_pages_of_the_site_are_no_videos() {
        for url in [
            "https://www.youtube.com",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/watch?list=PL1",
            "https://www.youtube.com/watch?V=abcdefghijk",
            // Playlists, in the embedded player too.
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/playlist?list=PL1&v=abcdefghijk",
            "https://www.youtube.com/embed/videoseries?list=PL1",
            // Channels, one of which has a name as long as an id.
            "https://www.youtube.com/channel/UCmetroFixtureChannel001",
            "https://www.youtube.com/embed/live_stream?channel=UCmetroFixtureChannel001",
            "https://www.youtube.com/@abcdefghijk",
            "https://www.youtube.com/c/abcdefghijk",
            "https://www.youtube.com/user/abcdefghijk",
            "https://www.youtube.com/abcdefghijk",
            "https://www.youtube.com/abcdefghijk/live",
            // Something follows the id.
            "https://www.youtube.com/watch/abcdefghijk?v=abcdefghijk",
            "https://www.youtube.com/shorts/abcdefghijk/comments",
            "https://youtu.be/abcdefghijk/comments",
        ] {
            assert_eq!(canonical(url), None, "{url}");
        }
    }

    #[test]
    fn test_other_hosts_hold_no_video() {
        for url in [
            "https://example.org/watch?v=abcdefghijk",
            "https://youtube.com.example.org/watch?v=abcdefghijk",
            "https://notyoutube.com/watch?v=abcdefghijk",
            "https://www.youtube.com@example.org/watch?v=abcdefghijk",
            "https://youtu.be.example.org/abcdefghijk",
            "https://notyoutu.be/abcdefghijk",
        ] {
            assert_eq!(canonical(url), None, "{url}");
        }
    }
}
