//! The title of a `YouTube` video, for a link that is saved without one.
//!
//! [`HttpVideoTitles`] asks `YouTube`'s oEmbed endpoint, which describes a
//! video in a JSON document of less than 1 KB, without a key, an account or a
//! cookie. That is **one** request, except for a video that the endpoint
//! refuses.
//!
//! # Videos that forbid embedding
//!
//! For a public video whose owner forbids embedding, as is common for music,
//! the endpoint answers `401`. The video still plays on its page, so after a
//! `401`, **and only then**, a second request downloads that page (more than
//! 1 MB) and [`crate::youtube`] reads the title in it. It is sent with the
//! consent cookie of [`crate::http::youtube`], for the same reason. After any
//! other failure, the reason is given at once.
//!
//! # Errors
//!
//! | Outcome | Error |
//! |---|---|
//! | transport failure, timeout, too many redirects, oversized body | [`MetroError::Network`] |
//! | oEmbed answers `404`: no such video | [`MetroError::NotFound`] |
//! | oEmbed answers any other status outside `2xx`, but `401` | [`MetroError::Network`] |
//! | the oEmbed document is not the expected JSON, or its title is missing or blank | [`MetroError::Generic`] |
//! | the page is answered with a status outside `2xx` | [`MetroError::Network`] |
//! | the request for the page ends on the consent site | [`MetroError::NotFound`] |
//! | the page has no title of a video | [`MetroError::NotFound`] |
//!
//! After a `401` the error is always that of the page. The status is read
//! before the body: the endpoint declares its errors as JSON, but they are
//! plain text.
//!
//! # Limits
//!
//! Those of autodiscovery ([`discovery::discovery_config`], 15 seconds overall)
//! for each request: somebody is waiting in front of a terminal.
//!
//! # Testing seam
//!
//! Callers depend on the [`VideoTitles`] trait, like
//! [`discovery::FeedDiscoverer`] for autodiscovery, so their tests inject
//! `test_utils::MockVideoTitles`. Tests of the implementation give
//! [`HttpVideoTitles::new`] the URL of a local server, and ask for a video on
//! that server.

use ::url::form_urlencoded;
use serde::Deserialize;

use crate::{
    MetroError,
    http::{
        self,
        client::{self, FetchConfig, Fetcher, HttpResponse},
        discovery,
        youtube::{CONSENT_COOKIE, STATUS_NOT_FOUND},
    },
    parse,
    youtube::{self, YOUTUBE_ORIGIN},
};

/// HTTP status code for `401 Unauthorized`, the answer for a video that forbids
/// embedding.
const STATUS_UNAUTHORIZED: u16 = 401;

/// Source of video titles, abstracted for dependency injection.
///
/// The contract is that of [`HttpVideoTitles`]: return the title, trimmed and
/// never blank, or the documented [`MetroError`] variants.
pub trait VideoTitles {
    /// Find the title of the video at `video_url`, the canonical URL of a
    /// `YouTube` video (`https://www.youtube.com/watch?v=ID`).
    ///
    /// # Errors
    ///
    /// See the [module documentation](self#errors).
    fn title(&self, video_url: &str) -> Result<String, MetroError>;
}

/// Production [`VideoTitles`]: one HTTP request through a [`Fetcher`], or two
/// for a video that forbids embedding.
#[derive(Debug)]
pub struct HttpVideoTitles {
    /// Fetcher performing the requests.
    fetcher: Fetcher,
    /// Origin of the oEmbed endpoint.
    oembed_origin: String,
}

impl Default for HttpVideoTitles {
    /// A source on the live site, using [`discovery::discovery_config`].
    fn default() -> Self {
        Self::new(discovery::discovery_config(), YOUTUBE_ORIGIN)
    }
}

impl HttpVideoTitles {
    /// Build a source with custom limits and another origin for the oEmbed
    /// endpoint, for tests with short timeouts and a local server.
    ///
    /// The page of a video is always requested at the URL of the video.
    #[must_use]
    pub fn new(config: FetchConfig, oembed_origin: impl Into<String>) -> Self {
        Self {
            fetcher: Fetcher::new(config),
            oembed_origin: oembed_origin.into(),
        }
    }
}

impl VideoTitles for HttpVideoTitles {
    fn title(&self, video_url: &str) -> Result<String, MetroError> {
        let oembed_url = oembed_url(&self.oembed_origin, video_url);
        let response = self.fetcher.get_with(&oembed_url, &[])?;
        match response.status {
            200..=299 => read_document(&response.body, video_url),
            STATUS_UNAUTHORIZED => {
                let page = self.fetcher.get_with(video_url, &[CONSENT_COOKIE])?;
                read_page(&page, video_url)
            }
            STATUS_NOT_FOUND => Err(MetroError::NotFound(format!(
                "no YouTube video at {video_url}"
            ))),
            status => Err(client::status_error(&oembed_url, status)),
        }
    }
}

/// The part of an oEmbed document that is used.
#[derive(Deserialize)]
struct OembedDocument {
    title: Option<String>,
}

/// URL of the oEmbed document of a video.
fn oembed_url(origin: &str, video_url: &str) -> String {
    let video_url: String = form_urlencoded::byte_serialize(video_url.as_bytes()).collect();
    format!("{origin}/oembed?url={video_url}&format=json")
}

/// Read the title in the oEmbed document of a video.
///
/// # Errors
///
/// [`MetroError::Generic`] when the document is not the expected JSON, or has
/// no title that says something.
fn read_document(body: &[u8], video_url: &str) -> Result<String, MetroError> {
    let document: OembedDocument = serde_json::from_slice(body).map_err(|error| {
        MetroError::Generic(format!(
            "cannot read what YouTube says about {video_url}: {error}"
        ))
    })?;
    parse::non_blank(document.title.as_deref())
        .map(str::to_owned)
        .ok_or_else(|| MetroError::Generic(format!("YouTube gives no title for {video_url}")))
}

/// Read the title in the answer to the request for the page of a video.
///
/// # Errors
///
/// See the [module documentation](self#errors).
fn read_page(response: &HttpResponse, video_url: &str) -> Result<String, MetroError> {
    if !matches!(response.status, 200..=299) {
        return Err(client::status_error(video_url, response.status));
    }
    if let Some(reason) = http::youtube::consent_wall(&response.final_url, video_url) {
        return Err(MetroError::NotFound(reason));
    }
    let html = String::from_utf8_lossy(&response.body);
    youtube::extract_video_title(&html)
        .ok_or_else(|| MetroError::NotFound(format!("no video title found in {video_url}")))
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc::Receiver, time::Duration};

    use super::*;
    use crate::test_server::{self, Reply};

    /// An oEmbed document with the escapes of a live one.
    const DOCUMENT: &str = r#"{"title":" Caf\u00e9 \u0026 \"tea\" ","author_name":"Someone","type":"video","width":200,"html":"\u003ciframe title=\u0022Decoy\u0022\u003e\u003c/iframe\u003e"}"#;

    /// A watch page whose `<title>` must not be used.
    const PAGE: &str = "<html><head><title>Decoy - YouTube</title>\
        <meta property=\"og:title\" content=\"Caf\u{e9} on its page\"></head></html>";

    /// Path of the video on the local servers.
    const VIDEO: &str = "/watch?v=abcdefghijk";

    /// Limits with short timeouts so failing tests finish quickly.
    fn test_config() -> FetchConfig {
        FetchConfig {
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(2),
            ..discovery::discovery_config()
        }
    }

    /// Ask a local server for the title of its video.
    fn title(base: &str) -> Result<String, MetroError> {
        HttpVideoTitles::new(test_config(), base).title(&format!("{base}{VIDEO}"))
    }

    /// A server that answers the oEmbed endpoint with `oembed`, and the page of
    /// the video with `page`.
    fn serve(
        oembed: impl Fn() -> Reply + Send + 'static,
        page: impl Fn() -> Reply + Send + 'static,
    ) -> (String, Receiver<String>) {
        test_server::serve(move |head| {
            if test_server::request_path(head) == VIDEO {
                page()
            } else {
                oembed()
            }
        })
    }

    /// The answer for a video that forbids embedding: text declared as JSON.
    fn refusal() -> Reply {
        Reply::new("401 Unauthorized", "Unauthorized")
            .header("Content-Type", "application/json; charset=UTF-8")
    }

    /// Assert that only the oEmbed endpoint was asked.
    fn assert_one_request(requests: &Receiver<String>) {
        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].starts_with("GET /oembed?"), "{requests:?}");
    }

    /// Assert that the page was asked for after the oEmbed endpoint.
    fn assert_two_requests(requests: &Receiver<String>) {
        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0].starts_with("GET /oembed?"), "{requests:?}");
        assert!(
            requests[1].starts_with("GET /watch?v=abcdefghijk "),
            "{requests:?}"
        );
    }

    #[test]
    fn test_title_comes_from_one_request_without_a_cookie() {
        let (base, requests) = serve(
            || Reply::new("200 OK", DOCUMENT).header("Content-Type", "application/json"),
            || Reply::new("200 OK", PAGE),
        );

        assert_eq!(title(&base).unwrap(), "Café & \"tea\"");

        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(!requests[0].contains("cookie:"), "{requests:?}");
    }

    #[test]
    fn test_default_source_asks_the_live_site() {
        let source = HttpVideoTitles::default();
        assert_eq!(
            oembed_url(
                &source.oembed_origin,
                "https://www.youtube.com/watch?v=abc-_fghijk"
            ),
            "https://www.youtube.com/oembed\
             ?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3Dabc-_fghijk&format=json"
        );
    }

    /// The limits cannot be read back from a fetcher, but its debug output
    /// shows them. The second assertion checks that it does.
    #[test]
    fn test_default_uses_the_limits_of_autodiscovery() {
        let limits = |source: HttpVideoTitles| format!("{source:?}");
        let default = limits(HttpVideoTitles::default());

        assert_eq!(
            default,
            limits(HttpVideoTitles::new(
                discovery::discovery_config(),
                YOUTUBE_ORIGIN
            ))
        );
        assert_ne!(
            default,
            limits(HttpVideoTitles::new(FetchConfig::default(), YOUTUBE_ORIGIN))
        );
    }

    #[test]
    fn test_unusable_documents_give_a_reason_and_no_second_request() {
        for (body, detail) in [
            (r#"{"title":""}"#, "no title"),
            (r#"{"title":" \n "}"#, "no title"),
            (r#"{"title":null}"#, "no title"),
            (r#"{"author_name":"Someone"}"#, "no title"),
            (r#"{"title":12}"#, "cannot read"),
            (r#"{"title":"Cut"#, "cannot read"),
            ("Not Found", "cannot read"),
            (PAGE, "cannot read"),
            ("", "cannot read"),
        ] {
            let (base, requests) = serve(
                move || Reply::new("200 OK", body),
                || Reply::new("200 OK", PAGE),
            );

            let error = title(&base).unwrap_err();

            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.contains(detail) && message.contains(&format!("{base}{VIDEO}"))),
                "{body:?}: {error:?}"
            );
            assert_one_request(&requests);
        }
    }

    #[test]
    fn test_unknown_video_is_not_found_without_a_second_request() {
        let (base, requests) = serve(
            || {
                Reply::new("404 Not Found", "Not Found")
                    .header("Content-Type", "application/json; charset=UTF-8")
            },
            || Reply::new("200 OK", PAGE),
        );

        let error = title(&base).unwrap_err();

        assert!(
            matches!(&error, MetroError::NotFound(message)
                if message.contains(&format!("{base}{VIDEO}"))),
            "{error:?}"
        );
        assert_one_request(&requests);
    }

    /// The document is ignored even if it holds a title.
    #[test]
    fn test_other_statuses_are_network_errors_without_a_second_request() {
        for (status, detail) in [
            ("400 Bad Request", "HTTP 400"),
            ("403 Forbidden", "HTTP 403"),
            ("429 Too Many Requests", "HTTP 429"),
            ("500 Internal Server Error", "HTTP 500"),
        ] {
            let (base, requests) = serve(
                move || Reply::new(status, DOCUMENT),
                || Reply::new("200 OK", PAGE),
            );

            let error = title(&base).unwrap_err();

            assert!(
                matches!(&error, MetroError::Network(message) if message.contains(detail)),
                "{error:?}"
            );
            assert_one_request(&requests);
        }
    }

    /// The page would be too slow as well, so the URL in the error is what
    /// tells that it was not requested.
    #[test]
    fn test_slow_endpoint_is_a_network_error_without_a_second_request() {
        let (base, _requests) = test_server::serve(|_| {
            Reply::new("200 OK", DOCUMENT).delayed(Duration::from_millis(1500))
        });
        let config = FetchConfig {
            total_timeout: Some(Duration::from_millis(200)),
            ..test_config()
        };

        let error = HttpVideoTitles::new(config, base.as_str())
            .title(&format!("{base}{VIDEO}"))
            .unwrap_err();

        assert!(
            matches!(&error, MetroError::Network(message)
                if message.contains("timed out") && message.contains("/oembed?")),
            "{error:?}"
        );
    }

    #[test]
    fn test_refused_video_gets_the_title_of_its_page() {
        let (base, requests) = serve(refusal, || Reply::new("200 OK", PAGE));

        assert_eq!(title(&base).unwrap(), "Café on its page");

        let heads: Vec<String> = requests.try_iter().collect();
        assert_eq!(heads.len(), 2, "{heads:?}");
        assert!(!heads[0].contains("cookie:"), "{heads:?}");
        assert!(
            heads[1].starts_with("GET /watch?v=abcdefghijk HTTP/1.1\r\n"),
            "{heads:?}"
        );
        assert!(heads[1].contains("\r\ncookie: SOCS=CAI\r\n"), "{heads:?}");
    }

    #[test]
    fn test_refused_video_whose_page_has_no_title_is_not_found() {
        for body in ["", "<title>Decoy - YouTube</title>"] {
            let (base, requests) = serve(refusal, move || Reply::new("200 OK", body));

            let error = title(&base).unwrap_err();

            assert!(
                matches!(&error, MetroError::NotFound(message)
                    if message.contains("no video title found")
                        && message.contains(&format!("{base}{VIDEO}"))),
                "{error:?}"
            );
            assert_two_requests(&requests);
        }
    }

    /// The reason is that of the page, not the refusal that came before. The
    /// page is ignored even if it holds a title.
    #[test]
    fn test_refused_video_whose_page_fails_is_a_network_error() {
        for (status, detail) in [
            ("401 Unauthorized", "HTTP 401"),
            ("404 Not Found", "HTTP 404"),
            ("500 Internal Server Error", "HTTP 500"),
        ] {
            let (base, requests) = serve(refusal, move || Reply::new(status, PAGE));

            let error = title(&base).unwrap_err();

            assert!(
                matches!(&error, MetroError::Network(message)
                    if message.contains(detail) && message.contains(&format!("{base}{VIDEO}"))),
                "{error:?}"
            );
            assert_two_requests(&requests);
        }
    }

    /// A local server cannot pose as the consent host, so the response is built
    /// by hand. The body is not read, whatever it holds.
    #[test]
    fn test_page_that_ends_on_the_consent_site_is_not_found() {
        let video_url = "https://www.youtube.com/watch?v=abcdefghijk";
        let response = HttpResponse {
            status: 200,
            final_url: "https://consent.youtube.com/m?continue=x".to_string(),
            body: PAGE.as_bytes().to_vec(),
        };

        let error = read_page(&response, video_url).unwrap_err();

        assert!(
            matches!(&error, MetroError::NotFound(message)
                if message.contains("consent") && message.contains(video_url)),
            "{error:?}"
        );
    }

    /// The shared page fixtures, served as `YouTube` would after a refusal.
    #[cfg(feature = "test-utils")]
    mod fixtures {
        use super::*;
        use crate::test_utils;

        /// The title of a refused video whose page is the given fixture.
        fn title_of_fixture(name: &'static str) -> Result<String, MetroError> {
            let (base, _requests) = serve(refusal, move || {
                let body = test_utils::load_fixture(name).unwrap();
                Reply::new("200 OK", String::from_utf8(body).unwrap())
            });
            title(&base)
        }

        #[test]
        fn test_watch_page_fixture_gives_its_title() {
            assert_eq!(
                title_of_fixture("youtube/watch-page.html").unwrap(),
                "Crème & sugar: a \"metro\" song"
            );
        }

        #[test]
        fn test_consent_page_fixture_is_not_found() {
            let error = title_of_fixture("youtube/consent-page.html").unwrap_err();
            assert!(matches!(error, MetroError::NotFound(_)), "{error:?}");
        }
    }
}
