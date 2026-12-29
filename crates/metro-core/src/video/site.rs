//! Which links are on a video site.

use crate::{url, youtube};

/// Return `true` when `link` is an `http(s)` URL on a video site.
///
/// `link` is the text as a feed published it. Text that is not an `http(s)` URL
/// is on no site. Any page of a video site counts, such as a playlist or a
/// channel: it holds no article either.
pub(crate) fn is_video_site(link: &str) -> bool {
    url::parse_http_url(link).is_ok_and(|url| youtube::is_youtube_page(&url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_links_on_a_video_site() {
        for link in [
            "https://www.youtube.com/watch?v=abc",
            "http://youtu.be/abc",
            "HTTPS://WWW.YOUTUBE.COM/shorts/abc",
            "https://www.youtube.com/playlist?list=PLabc",
            "https://www.youtube.com/@name",
        ] {
            assert!(is_video_site(link), "{link}");
        }
    }

    #[test]
    fn test_other_links() {
        for link in [
            "https://example.org/watch?v=abc",
            "https://youtube.com.example.org/watch?v=abc",
            "ftp://www.youtube.com/watch?v=abc",
            "www.youtube.com/watch?v=abc",
            "not a URL",
            "",
        ] {
            assert!(!is_video_site(link), "{link:?}");
        }
    }
}
