//! The pages of the `YouTube` site.

use ::url::Url;

/// Hosts whose pages are all `YouTube` pages.
///
/// The list is wider than the hosts that `input` accepts for a subscription: it
/// adds `YouTube` Music, short links and the player that other sites embed,
/// whose pages hold no article either.
const PAGE_HOSTS: &[&str] = &[
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtu.be",
    "www.youtube-nocookie.com",
];

/// Return `true` when `url`, an `http(s)` URL, is a page of `YouTube`.
///
/// Only the host counts, so a playlist or a channel is such a page, like a
/// video.
pub(crate) fn is_youtube_page(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| PAGE_HOSTS.contains(&host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_every_page_of_the_site_is_recognized() {
        for url in [
            "https://youtube.com/watch?v=abc",
            "https://www.youtube.com/watch?v=abc",
            "http://www.youtube.com/watch?v=abc",
            "https://m.youtube.com/watch?v=abc",
            "https://music.youtube.com/watch?v=abc",
            "https://youtu.be/abc",
            "http://youtu.be/abc?t=10",
            "https://www.youtube-nocookie.com/embed/abc",
            "HTTPS://WWW.YouTube.COM/watch?v=abc",
            "https://www.youtube.com/shorts/abc",
            "https://www.youtube.com/playlist?list=PLabc",
            "https://www.youtube.com/@name/videos",
            "https://www.youtube.com",
        ] {
            assert!(is_youtube_page(&Url::parse(url).unwrap()), "{url}");
        }
    }

    #[test]
    fn test_other_hosts_are_not_recognized() {
        for url in [
            "https://youtube.com.example.org/watch?v=abc",
            "https://notyoutube.com/watch?v=abc",
            "https://www.youtube.com@example.org/watch?v=abc",
            "https://example.org/www.youtube.com/watch?v=abc",
            "https://studio.youtube.com/",
        ] {
            assert!(!is_youtube_page(&Url::parse(url).unwrap()), "{url}");
        }
    }
}
