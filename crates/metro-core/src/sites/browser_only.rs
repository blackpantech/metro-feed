//! Which links open in the browser.

use super::wikipedia;
use crate::{url, video};

/// Return `true` when the page of `link` is shown in the browser and never
/// rendered as text.
///
/// `link` is the text as a feed published it. The answer is `false` for text
/// that is not an `http(s)` URL: it is on none of these sites, and whether such
/// a link may be used at all is not decided here.
#[cfg_attr(not(test), expect(dead_code, reason = "used once entries can be read"))]
pub(crate) fn opens_in_browser(link: &str) -> bool {
    video::is_video_site(link)
        || url::parse_http_url(link).is_ok_and(|url| wikipedia::is_wikipedia_page(&url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_links_that_open_in_the_browser() {
        for link in [
            "https://wikipedia.org",
            "https://www.wikipedia.org/",
            "https://en.wikipedia.org/wiki/Currency",
            "http://en.wikipedia.org/wiki/Currency",
            "https://fr.m.wikipedia.org/wiki/Monnaie",
            "HTTPS://EN.Wikipedia.ORG/wiki/Currency",
            "https://www.youtube.com/watch?v=abc",
            "http://youtu.be/abc",
        ] {
            assert!(opens_in_browser(link), "{link}");
        }
    }

    #[test]
    fn test_links_that_do_not_open_in_the_browser() {
        for link in [
            "https://example.com/post",
            "https://notwikipedia.org/wiki/Currency",
            "https://wikipedia.org.example.com/wiki/Currency",
            "https://en.wikipedia.org@example.com/wiki/Currency",
            "https://example.com/en.wikipedia.org",
            "https://youtube.com.example.org/watch?v=abc",
            "ftp://en.wikipedia.org/wiki/Currency",
            "en.wikipedia.org/wiki/Currency",
            "not a URL",
            "",
        ] {
            assert!(!opens_in_browser(link), "{link:?}");
        }
    }
}
