//! Which video a link shows.

use crate::{url, youtube::VideoId};

/// A video of a known video site.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Video {
    /// The one URL of the video: two links show the same video exactly when
    /// this is equal. It holds none of their other parameters, such as a start
    /// time, so it identifies the video and does not replace the link.
    pub(crate) canonical_url: String,
}

/// Recognize the video that `link` shows, from the text of the link alone.
///
/// Returns `None` for text that is not an `http(s)` URL, and for a page that is
/// not that of a video. Such a page can still be on a video site, like a
/// playlist or a channel: `is_video_site` answers that other question.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the storage of saved items")
)]
pub(crate) fn recognize(link: &str) -> Option<Video> {
    let url = url::parse_http_url(link).ok()?;
    let id = VideoId::from_url(&url)?;
    Some(Video {
        canonical_url: id.canonical_url(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_links_of_one_video_have_one_canonical_url() {
        for link in [
            "https://www.youtube.com/watch?v=abcdefghijk&t=120",
            "https://youtu.be/abcdefghijk",
            " HTTP://M.YOUTUBE.COM/shorts/abcdefghijk ",
        ] {
            assert_eq!(
                recognize(link),
                Some(Video {
                    canonical_url: "https://www.youtube.com/watch?v=abcdefghijk".to_string()
                }),
                "{link:?}"
            );
        }
    }

    #[test]
    fn test_other_links_show_no_video() {
        for link in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@name",
            "https://en.wikipedia.org/wiki/Currency",
            "https://youtube.com.example.org/watch?v=abcdefghijk",
            "ftp://www.youtube.com/watch?v=abcdefghijk",
            "www.youtube.com/watch?v=abcdefghijk",
            "not a URL",
            "",
        ] {
            assert_eq!(recognize(link), None, "{link:?}");
        }
    }
}
