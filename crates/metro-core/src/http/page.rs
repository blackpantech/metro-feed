//! Download of a web page: that of an entry, for `metro read`, or that of any
//! link, for `metro save`, which needs its title and sometimes its article.
//!
//! [`HttpPages`] makes **one** request (redirects aside), checks that the
//! answer is a web page, and decodes it. Finding the title or the article in
//! the [`Page`] is not done here: nothing in this module reads the markup,
//! apart from the encoding it declares.
//!
//! # What counts as a page
//!
//! The `Content-Type` decides: `text/html` and `application/xhtml+xml` are
//! pages, whatever their parameters. A response that names no type is read as
//! HTML, since old or badly configured servers send none. Any other type (a PDF
//! document, an image, plain text) is refused, and the error names it.
//!
//! # Pages of `YouTube`
//!
//! A playlist or a channel is requested with the consent cookie of
//! [`crate::http::youtube`], for the same reason. No other site receives it.
//! The consent page is a page with a title of its own, so a request that ends
//! on it is a failure, wherever it started: an item must not be named after it.
//!
//! # Errors
//!
//! | Outcome | Error |
//! |---|---|
//! | empty or non-`http(s)` URL, before any request | [`MetroError::Usage`] |
//! | transport failure, timeout, too many redirects, oversized page | [`MetroError::Network`] |
//! | any status outside `2xx` | [`MetroError::Network`] |
//! | the request ends on the consent site of `YouTube` | [`MetroError::NotFound`] |
//! | a `Content-Type` other than HTML or XHTML | [`MetroError::Generic`] |
//!
//! The status is checked first, then the site and the type, and only then is
//! the body downloaded. A large PDF document is therefore refused at once, for
//! its type and not for its size. Decoding never fails: the bytes that are
//! wrong for the encoding become replacement characters.
//!
//! # Limits
//!
//! The same as autodiscovery ([`discovery::discovery_config`], 15 seconds
//! overall): somebody is waiting for the page in front of a terminal.
//!
//! # Testing seam
//!
//! Callers depend on the [`PageFetcher`] trait, like
//! [`discovery::FeedDiscoverer`] for autodiscovery, so their tests inject
//! `test_utils::MockPages`. Tests of the fetcher itself give [`HttpPages::new`]
//! short timeouts and request a local server, which stands for `YouTube` when
//! `HttpPages::is_youtube_page` says so.

use ::url::Url;

use crate::{
    MetroError, html,
    http::{
        self,
        client::{FetchConfig, Fetcher},
        discovery,
        youtube::CONSENT_COOKIE,
    },
    url, youtube,
};

/// Media types of the responses that are read as a page.
const PAGE_CONTENT_TYPES: &[&str] = &["text/html", "application/xhtml+xml"];

/// A downloaded web page, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// URL of the page after redirects; its relative links resolve against it.
    pub final_url: String,
    /// The whole markup of the page, as text.
    pub html: String,
}

/// Source of web pages, abstracted for dependency injection.
///
/// The contract is that of [`HttpPages`]: return the decoded page, or the
/// documented [`MetroError`] variants.
pub trait PageFetcher {
    /// Download the web page at `url`.
    ///
    /// # Errors
    ///
    /// See the [module documentation](self#errors).
    fn fetch(&self, url: &str) -> Result<Page, MetroError>;
}

/// Production [`PageFetcher`]: one HTTP request through a [`Fetcher`].
#[derive(Debug)]
pub struct HttpPages {
    /// Fetcher performing the single page request.
    fetcher: Fetcher,
    /// Tells the pages to request with the consent cookie.
    is_youtube_page: fn(&Url) -> bool,
}

impl Default for HttpPages {
    /// A page fetcher using [`discovery::discovery_config`].
    fn default() -> Self {
        Self::new(discovery::discovery_config())
    }
}

impl HttpPages {
    /// Build a page fetcher with custom limits (tests use short timeouts).
    #[must_use]
    pub fn new(config: FetchConfig) -> Self {
        Self {
            fetcher: Fetcher::new(config),
            is_youtube_page: youtube::is_youtube_page,
        }
    }
}

impl PageFetcher for HttpPages {
    fn fetch(&self, url: &str) -> Result<Page, MetroError> {
        let headers: &[_] = if (self.is_youtube_page)(&url::parse_http_url(url)?) {
            &[CONSENT_COOKIE]
        } else {
            &[]
        };
        let document = self
            .fetcher
            .get_checked(url, headers, |final_url, content_type| {
                check_response(url, final_url, content_type)
            })?;
        let html = html::decode_page(&document.body, document.content_type.as_deref()).into_owned();
        Ok(Page {
            final_url: document.final_url,
            html,
        })
    }
}

/// Refuse the response from `final_url` when it is not the page requested at
/// `url`, but the consent page of `YouTube`, or when its type is not that of a
/// page. One without a type is accepted.
fn check_response(
    url: &str,
    final_url: &str,
    content_type: Option<&str>,
) -> Result<(), MetroError> {
    if let Some(reason) = http::youtube::consent_wall(final_url, url) {
        return Err(MetroError::NotFound(reason));
    }
    match content_type {
        Some(other) if !html::matches_media_type(other, PAGE_CONTENT_TYPES) => {
            Err(MetroError::Generic(format!(
                "{final_url} is not a web page: its type is {other}"
            )))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{
        http::client::USER_AGENT,
        test_server::{self, Reply},
    };

    const PAGE: &str = "<!doctype html><title>Post</title><p>Some café</p>";

    /// The limits of a page with short timeouts, so failing tests finish
    /// quickly.
    fn test_config() -> FetchConfig {
        FetchConfig {
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(2),
            ..discovery::discovery_config()
        }
    }

    /// Fetch a page with the limits of [`test_config`].
    fn fetch(url: &str) -> Result<Page, MetroError> {
        HttpPages::new(test_config()).fetch(url)
    }

    /// Assert a network error (exit code 4) that names `url` and `detail`.
    fn assert_network(error: &MetroError, url: &str, detail: &str) {
        assert!(
            matches!(error, MetroError::Network(message)
                if message.contains(url) && message.contains(detail)),
            "{error:?}"
        );
        assert_eq!(error.exit_code(), 4);
    }

    #[test]
    fn test_page_is_downloaded_with_one_request() {
        let (base, requests) = test_server::serve(|_| {
            Reply::new("200 OK", PAGE).header("Content-Type", "text/html; charset=utf-8")
        });
        let url = format!("{base}/post?id=1");

        let page = fetch(&url).unwrap();

        assert_eq!(page.final_url, url);
        assert_eq!(page.html, PAGE);
        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 1, "{requests:?}");
        let head = &requests[0];
        assert!(head.starts_with("GET /post?id=1 HTTP/1.1\r\n"), "{head}");
        assert!(
            head.contains(&format!("\r\nuser-agent: {USER_AGENT}\r\n")),
            "{head}"
        );
    }

    #[test]
    fn test_redirect_gives_the_final_url() {
        let (base, _requests) = test_server::serve(|head| match test_server::request_path(head) {
            "/short" => Reply::new("302 Found", "").header("Location", "/2026/post"),
            _ => Reply::new("200 OK", PAGE).header("Content-Type", "text/html"),
        });

        let page = fetch(&format!("{base}/short")).unwrap();

        assert_eq!(page.final_url, format!("{base}/2026/post"));
        assert_eq!(page.html, PAGE);
    }

    #[test]
    fn test_html_and_xhtml_are_pages() {
        for content_type in [
            "text/html",
            "Text/HTML;charset=utf-8",
            "application/xhtml+xml; charset=utf-8",
        ] {
            let (base, _requests) = test_server::serve(move |_| {
                Reply::new("200 OK", PAGE).header("Content-Type", content_type)
            });

            assert_eq!(fetch(&base).unwrap().html, PAGE, "{content_type}");
        }
    }

    #[test]
    fn test_missing_content_type_is_read_as_html() {
        let (base, _requests) = test_server::serve(|_| Reply::new("200 OK", PAGE));

        assert_eq!(fetch(&base).unwrap().html, PAGE);
    }

    /// The page is UTF-8, so only the header can have it read as something
    /// else.
    #[test]
    fn test_page_is_decoded_with_the_charset_of_the_header() {
        let (base, _requests) = test_server::serve(|_| {
            Reply::new("200 OK", PAGE).header("Content-Type", "text/html; charset=iso-8859-1")
        });

        let page = fetch(&base).unwrap();

        assert!(page.html.contains("Some cafÃ©"), "{}", page.html);
    }

    /// The type decides, even when the body looks like HTML.
    #[test]
    fn test_other_types_are_refused_by_name() {
        for content_type in ["application/pdf", "text/plain", "application/xml"] {
            let (base, _requests) = test_server::serve(move |_| {
                Reply::new("200 OK", PAGE).header("Content-Type", content_type)
            });

            let error = fetch(&format!("{base}/paper")).unwrap_err();

            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.contains(&format!("{base}/paper"))
                        && message.contains(content_type)),
                "{error:?}"
            );
            assert_eq!(error.exit_code(), 1);
        }
    }

    /// The refused document is the one at the end of the redirect, so the error
    /// names its URL and not the requested one.
    #[test]
    fn test_refusal_after_a_redirect_names_the_final_url() {
        let (base, _requests) = test_server::serve(|head| match test_server::request_path(head) {
            "/short" => Reply::new("302 Found", "").header("Location", "/files/paper.pdf"),
            _ => Reply::new("200 OK", PAGE).header("Content-Type", "application/pdf"),
        });

        let error = fetch(&format!("{base}/short")).unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains(&format!("{base}/files/paper.pdf"))),
            "{error:?}"
        );
    }

    #[test]
    fn test_other_type_over_the_size_limit_is_refused_by_name() {
        let (base, _requests) = test_server::serve(|_| {
            Reply::new("200 OK", PAGE).header("Content-Type", "application/pdf")
        });
        let config = FetchConfig {
            max_body_bytes: 16,
            ..test_config()
        };

        let error = HttpPages::new(config).fetch(&base).unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message) if message.contains("application/pdf")),
            "{error:?}"
        );
    }

    /// The body never arrives, so waiting for it would be a network error.
    #[test]
    fn test_other_type_is_refused_without_its_body() {
        let (base, _requests) = test_server::serve(|_| {
            Reply::new("200 OK", PAGE)
                .header("Content-Type", "application/pdf")
                .without_body()
        });

        let error = fetch(&base).unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message) if message.contains("application/pdf")),
            "{error:?}"
        );
    }

    /// The status wins over the type, and a page is ignored even if it could
    /// be read.
    #[test]
    fn test_error_statuses_are_network_errors() {
        for (status, content_type, detail) in [
            ("404 Not Found", "text/html", "HTTP 404"),
            ("404 Not Found", "application/pdf", "HTTP 404"),
            ("500 Internal Server Error", "text/html", "HTTP 500"),
        ] {
            let (base, _requests) = test_server::serve(move |_| {
                Reply::new(status, PAGE).header("Content-Type", content_type)
            });

            assert_network(&fetch(&base).unwrap_err(), &base, detail);
        }
    }

    #[test]
    fn test_server_that_does_not_answer_is_a_network_error() {
        let (base, _requests) =
            test_server::serve(|_| Reply::new("200 OK", PAGE).delayed(Duration::from_millis(1500)));
        let config = FetchConfig {
            total_timeout: Some(Duration::from_millis(200)),
            ..test_config()
        };

        let error = HttpPages::new(config).fetch(&base).unwrap_err();

        assert_network(&error, &base, "timed out");
    }

    #[test]
    fn test_oversized_page_is_a_network_error() {
        let (base, _requests) =
            test_server::serve(|_| Reply::new("200 OK", PAGE).header("Content-Type", "text/html"));
        let config = FetchConfig {
            max_body_bytes: 16,
            ..test_config()
        };

        let error = HttpPages::new(config).fetch(&base).unwrap_err();

        assert_network(&error, &base, "16-byte limit");
    }

    /// The local server is not on a host of `YouTube`, so the test says which
    /// pages are.
    #[test]
    fn test_consent_cookie_is_sent_to_youtube_only() {
        let respond = |head: &str| match test_server::request_path(head) {
            "/playlist?list=PL1" => Reply::new("302 Found", "").header("Location", "/elsewhere"),
            _ => Reply::new("200 OK", PAGE),
        };
        let cookies = |is_youtube_page| {
            let (base, requests) = test_server::serve(respond);
            let pages = HttpPages {
                is_youtube_page,
                ..HttpPages::new(test_config())
            };
            pages.fetch(&format!("{base}/playlist?list=PL1")).unwrap();
            requests
                .try_iter()
                .map(|head| head.contains("\r\ncookie: SOCS=CAI\r\n"))
                .collect::<Vec<_>>()
        };

        // It is not repeated after a redirect, which can leave the site.
        assert_eq!(
            cookies(|url| url.path() == "/playlist" && url.query() == Some("list=PL1")),
            [true, false]
        );
        assert_eq!(cookies(|_| false), [false, false]);
    }

    #[test]
    fn test_default_recognizes_the_pages_of_youtube() {
        let pages = HttpPages::default();
        for (url, expected) in [
            ("https://www.youtube.com/playlist?list=PL1", true),
            ("https://m.youtube.com/@name", true),
            ("https://example.com/www.youtube.com", false),
            ("https://www.youtube.com.example.com/", false),
        ] {
            let url = Url::parse(url).unwrap();
            assert_eq!((pages.is_youtube_page)(&url), expected, "{url}");
        }
    }

    /// A local server cannot pose as the consent host. The type is not looked
    /// at, whatever it is.
    #[test]
    fn test_ending_on_the_consent_site_is_not_found() {
        let playlist = "https://www.youtube.com/playlist?list=PL1";
        for content_type in [Some("text/html; charset=utf-8"), Some("text/plain"), None] {
            let error = check_response(
                playlist,
                "https://consent.youtube.com/m?continue=x",
                content_type,
            )
            .unwrap_err();

            assert!(
                matches!(&error, MetroError::NotFound(message)
                    if message.contains("consent") && message.contains(playlist)),
                "{error:?}"
            );
        }
        assert!(check_response(playlist, playlist, Some("text/html")).is_ok());
    }

    #[test]
    fn test_invalid_urls_are_usage_errors() {
        for url in ["", "example.com", "file:///etc/passwd"] {
            let result = HttpPages::default().fetch(url);
            assert!(matches!(result, Err(MetroError::Usage(_))), "{result:?}");
        }
    }

    /// The limits cannot be read back from a fetcher, but its debug output
    /// shows them. The second assertion checks that it does.
    #[test]
    fn test_default_uses_the_limits_of_autodiscovery() {
        let limits = |pages: HttpPages| format!("{pages:?}");
        let default = limits(HttpPages::default());

        assert_eq!(
            default,
            limits(HttpPages::new(discovery::discovery_config()))
        );
        assert_ne!(default, limits(HttpPages::new(FetchConfig::default())));
    }
}
