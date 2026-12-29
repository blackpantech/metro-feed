//! The checked way to open a link.

use std::io;

use ::url::Url;

use crate::{MetroError, url};

/// A browser, abstracted for dependency injection.
///
/// It only receives `http` and `https` URLs, which `open_link` has checked.
pub trait Browser {
    /// Ask for `url` to be shown, without waiting for the browser to be closed.
    ///
    /// `Ok` means that a launcher took the URL and that no failure was noticed,
    /// not that the page is on screen.
    ///
    /// # Errors
    ///
    /// Returns the reason why no browser could be launched, worded for the
    /// user. It does not need to name the URL: `open_link` adds it.
    fn open(&self, url: &Url) -> io::Result<()>;
}

/// Open a link published by a feed, after checking that it is a web link.
///
/// `link` is the text as published: it can be blank, relative or of any scheme.
/// The browser receives that URL with its query and fragment, as the URL parser
/// writes it (a host in lower case, a space as `%20`). It must not go through
/// [`url::normalize_url`] before, which drops the fragment and some parameters.
///
/// # Errors
///
/// Returns [`MetroError::Generic`]:
///
/// - when `link` is not an absolute `http(s)` URL, and then nothing is
///   launched. The message quotes the link with its control characters escaped;
/// - when the browser cannot be launched. The message ends with the URL, so
///   that it can be opened by hand. The URL parser has already encoded any
///   control character in it.
#[cfg_attr(
    not(all(test, feature = "test-utils")),
    expect(dead_code, reason = "called once entries and feeds can be opened")
)]
pub(crate) fn open_link<B: Browser>(browser: &B, link: &str) -> Result<(), MetroError> {
    let url = url::parse_http_url(link).map_err(|error| {
        MetroError::Generic(format!("cannot open the link: {}", error.into_message()))
    })?;
    browser.open(&url).map_err(|error| {
        MetroError::Generic(format!(
            "cannot launch a browser: {error}; open this link by hand: {url}"
        ))
    })
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use super::*;
    use crate::test_utils::MockBrowser;

    #[test]
    fn test_web_links_reach_the_browser_as_published() {
        for link in [
            "https://example.com/post?id=1#part",
            "http://example.com/post/?utm_source=rss&b=2&a=1",
        ] {
            let browser = MockBrowser::new();
            open_link(&browser, link).unwrap();
            assert_eq!(browser.urls(), [link]);
        }
    }

    #[test]
    fn test_other_links_never_reach_the_browser() {
        for link in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            "javascript:alert(1)",
            " javascript:alert(1)",
            "java\nscript:alert(1)",
            "data:text/html,hello",
            "mailto:someone@example.com",
            "/post",
            "post.html",
            "//example.com/post",
            "#part",
            "--help",
            "https://",
            "",
            " ",
        ] {
            let browser = MockBrowser::new();
            let error = open_link(&browser, link).unwrap_err();
            assert!(matches!(error, MetroError::Generic(_)), "{link:?}: {error}");
            assert!(browser.urls().is_empty(), "{link:?}");
        }
    }

    #[test]
    fn test_a_refused_link_cannot_drive_the_terminal() {
        let link = "file:///\u{1b}[2J\u{9b}\r\n";
        let message = open_link(&MockBrowser::new(), link)
            .unwrap_err()
            .to_string();
        assert!(message.contains(r"file:///\u{1b}[2J\u{9b}"), "{message}");
        assert!(!message.contains(char::is_control), "{message:?}");
    }

    #[test]
    fn test_a_launch_failure_gives_the_url() {
        let browser = MockBrowser::missing();
        let error = open_link(&browser, "https://example.com/post?id=1#part").unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        let message = error.to_string();
        assert!(message.contains(MockBrowser::MISSING), "{message}");
        assert!(
            message.ends_with(" https://example.com/post?id=1#part"),
            "{message}"
        );
        assert_eq!(browser.urls(), ["https://example.com/post?id=1#part"]);
    }

    #[test]
    fn test_the_url_of_a_launch_failure_cannot_drive_the_terminal() {
        let link = "https://example.com/\u{1b}[2J\u{9b}?\u{1b}#\u{9b}\u{7f}";
        let message = open_link(&MockBrowser::missing(), link)
            .unwrap_err()
            .to_string();
        assert!(
            message.ends_with("https://example.com/%1B[2J%C2%9B?%1B#%C2%9B%7F"),
            "{message:?}"
        );
    }
}
