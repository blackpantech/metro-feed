//! Resolution of `YouTube` handles and legacy names to channel ids.
//!
//! A channel feed URL needs the channel's `UC…` id, but users know channels
//! by handle (`@name`) or by an older `/c/`, `/user/` or plain `/` name. The public
//! channel page is the only place that links the two without an API key.
//! [`HttpChannelResolver`] downloads that page with **one** request and hands
//! the HTML to [`youtube::extract_channel_id`], which documents the markers
//! it reads, their order, and the ids it never uses (`browseId`,
//! `channelId`).
//!
//! # Consent cookie
//!
//! From the EU, a request without cookies is redirected to
//! `consent.youtube.com`, which has so far redirected straight back to the
//! page. Sending `Cookie: SOCS=CAI` skips these two hops. It is a fixed value
//! that identifies nobody. Resolution also works without it, as long as the
//! round trip ends on the channel page; redirects are followed within the
//! usual limit, and the cookie is not repeated on them.
//!
//! # Errors
//!
//! The first matching row applies:
//!
//! | Outcome | Error |
//! |---|---|
//! | transport failure, timeout, too many redirects, oversized page | [`MetroError::Network`] |
//! | HTTP `404`: no such handle or name | [`MetroError::NotFound`] |
//! | any other status outside `2xx` | [`MetroError::Network`] |
//! | the final URL is on `consent.youtube.com` | [`MetroError::NotFound`] |
//! | no valid channel id in the page | [`MetroError::NotFound`] |
//!
//! Every `NotFound` message suggests passing the `UC…` id instead. That input
//! needs no resolution, so it still works if `YouTube` changes its pages or
//! stops accepting the cookie.
//!
//! # Limits
//!
//! The same as autodiscovery ([`discovery::discovery_config`], 15 seconds
//! overall): both are the interactive first step of adding a feed. Channel
//! pages weigh 1 to 2.5 MB, well under the body cap.
//!
//! # Testing seam
//!
//! Callers depend on the [`ChannelResolver`] trait, like
//! [`discovery::FeedDiscoverer`] for autodiscovery, so their tests inject a
//! mock. Tests of the resolver itself give [`HttpChannelResolver::new`] the
//! URL of a local server.

use ::url::Url;

use crate::{
    MetroError,
    http::{
        client::{FetchConfig, Fetcher, HttpResponse},
        discovery,
    },
    youtube::{self, ChannelId, ChannelPage},
};

/// Site that serves the channel pages.
const BASE_URL: &str = "https://www.youtube.com";

/// Host of the cookie consent form.
const CONSENT_HOST: &str = "consent.youtube.com";

/// Cookie header that skips the consent round trip.
const CONSENT_COOKIE: (&str, &str) = ("Cookie", "SOCS=CAI");

/// HTTP status code for `404 Not Found`.
const STATUS_NOT_FOUND: u16 = 404;

/// Way out suggested by every "not found" message.
const CHANNEL_ID_HINT: &str = "pass the channel's UC… id instead";

/// Source of channel ids, abstracted for dependency injection.
///
/// The contract is that of [`HttpChannelResolver`]: return the id of the
/// channel, or the documented [`MetroError`] variants. The query is a
/// [`ChannelPage`], which covers exactly the names that need resolving (a
/// handle or a legacy name); a channel whose id is known has no use for a
/// resolver.
pub trait ChannelResolver {
    /// Find the id of the channel known by a handle or legacy name.
    ///
    /// # Errors
    ///
    /// See the [module documentation](self#errors).
    fn resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError>;
}

/// Production [`ChannelResolver`]: one HTTP request through a [`Fetcher`].
#[derive(Debug)]
pub struct HttpChannelResolver {
    /// Fetcher performing the single channel page request.
    fetcher: Fetcher,
    /// Origin of the channel pages.
    base_url: String,
}

impl Default for HttpChannelResolver {
    /// A resolver for the live site, using [`discovery::discovery_config`].
    fn default() -> Self {
        Self::new(discovery::discovery_config(), BASE_URL)
    }
}

impl HttpChannelResolver {
    /// Build a resolver with custom limits and site origin, for tests with
    /// short timeouts and a local server.
    #[must_use]
    pub fn new(config: FetchConfig, base_url: impl Into<String>) -> Self {
        Self {
            fetcher: Fetcher::new(config),
            base_url: base_url.into(),
        }
    }
}

impl ChannelResolver for HttpChannelResolver {
    fn resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
        let page_url = youtube::page_url(&self.base_url, page);
        let response = self.fetcher.get_with(&page_url, &[CONSENT_COOKIE])?;
        read_channel_id(&response, &page_url)
    }
}

/// Turn the response for `page_url` into the channel id it states.
///
/// # Errors
///
/// See the [module documentation](self#errors).
fn read_channel_id(response: &HttpResponse, page_url: &str) -> Result<ChannelId, MetroError> {
    match response.status {
        200..=299 => {}
        STATUS_NOT_FOUND => {
            return Err(not_found(&format!("no YouTube channel at {page_url}")));
        }
        status => {
            return Err(MetroError::Network(format!(
                "failed to fetch {page_url}: server returned HTTP {status}"
            )));
        }
    }
    if is_consent_url(&response.final_url) {
        return Err(not_found(&format!(
            "YouTube asks for cookie consent before showing {page_url}"
        )));
    }

    let html = String::from_utf8_lossy(&response.body);
    youtube::extract_channel_id(&html)
        .ok_or_else(|| not_found(&format!("no channel id found in {page_url}")))
}

/// Build the "not found" error for `reason`, with the `UC…` hint.
fn not_found(reason: &str) -> MetroError {
    MetroError::NotFound(format!("{reason}: {CHANNEL_ID_HINT}"))
}

/// Return `true` when `url` is on the consent site.
fn is_consent_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| url.host_str() == Some(CONSENT_HOST))
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::mpsc::{self, Receiver},
        thread,
        time::Duration,
    };

    use super::*;
    use crate::{http::client::USER_AGENT, youtube::LegacyKind};

    const ID: &str = "UCmetroFixtureChannel001";

    /// A page whose only marker is the canonical link of [`ID`].
    const PAGE: &str = "<html><head></head><body><link rel=\"canonical\" \
        href=\"https://www.youtube.com/channel/UCmetroFixtureChannel001\"></body></html>";

    const HANDLE: ChannelPage<'_> = ChannelPage::Handle("foo");

    /// A canned response: status line, `Location` header, body.
    type Reply = (&'static str, Option<&'static str>, String);

    /// Spawn a local HTTP server answering every request with
    /// `respond(path)`, after `delay`.
    ///
    /// Returns the base URL and the received request heads, in order.
    fn serve_after<F>(delay: Duration, respond: F) -> (String, Receiver<String>)
    where
        F: Fn(&str) -> Reply + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(&stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap_or(0) == 0 {
                        break;
                    }
                }
                let path = head.split(' ').nth(1).unwrap_or_default();
                let (status, location, body) = respond(path);
                let _ = sender.send(head);
                thread::sleep(delay);
                let location = location
                    .map(|url| format!("Location: {url}\r\n"))
                    .unwrap_or_default();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{location}Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (base, receiver)
    }

    /// [`serve_after`] without delay.
    fn serve<F>(respond: F) -> (String, Receiver<String>)
    where
        F: Fn(&str) -> Reply + Send + 'static,
    {
        serve_after(Duration::ZERO, respond)
    }

    /// Limits with short timeouts so failing tests finish quickly.
    fn test_config() -> FetchConfig {
        FetchConfig {
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(2),
            ..discovery::discovery_config()
        }
    }

    /// Resolve `page` against a local server.
    fn resolve(base: &str, page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
        HttpChannelResolver::new(test_config(), base).resolve(page)
    }

    /// Assert a "not found" error (exit code 3) that suggests the `UC…` id.
    fn assert_not_found_with_hint(error: &MetroError) {
        assert!(
            matches!(error, MetroError::NotFound(message) if message.contains(CHANNEL_ID_HINT)),
            "{error:?}"
        );
        assert_eq!(error.exit_code(), 3);
    }

    /// Assert a network error (exit code 4) mentioning `detail`.
    fn assert_network(error: &MetroError, detail: &str) {
        assert!(
            matches!(error, MetroError::Network(message) if message.contains(detail)),
            "{error:?}"
        );
        assert_eq!(error.exit_code(), 4);
    }

    #[test]
    fn test_resolve_makes_one_request_with_the_consent_cookie() {
        let (base, requests) = serve(|_| ("200 OK", None, PAGE.to_string()));

        let id = resolve(&base, HANDLE).unwrap();

        assert_eq!(id.as_str(), ID);
        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 1, "{requests:?}");
        let head = requests[0].to_ascii_lowercase();
        assert!(head.starts_with("get /@foo http/1.1\r\n"), "{head}");
        assert!(head.contains("\r\ncookie: socs=cai\r\n"), "{head}");
        assert!(
            head.contains(&format!("\r\nuser-agent: {USER_AGENT}\r\n")),
            "{head}"
        );
        // The value is case-sensitive.
        assert!(requests[0].contains("SOCS=CAI"));
    }

    #[test]
    fn test_resolve_requests_the_page_of_the_name() {
        let legacy = |kind| ChannelPage::LegacyName { kind, name: "foo" };
        for (page, path) in [
            (ChannelPage::Handle("café"), "GET /@caf%C3%A9 "),
            (legacy(LegacyKind::Custom), "GET /c/foo "),
            (legacy(LegacyKind::User), "GET /user/foo "),
            (legacy(LegacyKind::Root), "GET /foo "),
        ] {
            let (base, requests) = serve(|_| ("200 OK", None, PAGE.to_string()));

            assert_eq!(resolve(&base, page).unwrap().as_str(), ID);

            let request = requests.recv().unwrap();
            assert!(request.starts_with(path), "{request}");
        }
    }

    /// What happens in the EU when the cookie is missing or ignored: a `302`
    /// to the consent site, then a `303` back to the page.
    #[test]
    fn test_resolve_follows_the_consent_round_trip() {
        let (base, requests) = serve(|path| match path {
            "/@foo" => ("302 Found", Some("/m?continue=x"), String::new()),
            "/m?continue=x" => ("303 See Other", Some("/@foo?cbrd=1&ucbcb=1"), String::new()),
            _ => ("200 OK", None, PAGE.to_string()),
        });

        assert_eq!(resolve(&base, HANDLE).unwrap().as_str(), ID);

        assert_eq!(requests.try_iter().count(), 3);
    }

    #[test]
    fn test_unknown_name_is_not_found() {
        let (base, _requests) = serve(|_| ("404 Not Found", None, "404 Not Found".to_string()));

        let error = resolve(&base, HANDLE).unwrap_err();

        assert_not_found_with_hint(&error);
        assert!(error.to_string().contains("/@foo"), "{error}");
    }

    #[test]
    fn test_other_error_statuses_are_network_errors() {
        for (status, detail) in [
            ("500 Internal Server Error", "HTTP 500"),
            ("429 Too Many Requests", "HTTP 429"),
        ] {
            // The page is ignored even if it holds an id.
            let (base, _requests) = serve(move |_| (status, None, PAGE.to_string()));

            assert_network(&resolve(&base, HANDLE).unwrap_err(), detail);
        }
    }

    #[test]
    fn test_slow_response_is_a_network_error() {
        let (base, _requests) = serve_after(Duration::from_millis(1500), |_| {
            ("200 OK", None, PAGE.to_string())
        });
        let config = FetchConfig {
            total_timeout: Some(Duration::from_millis(200)),
            ..test_config()
        };

        let error = HttpChannelResolver::new(config, base)
            .resolve(HANDLE)
            .unwrap_err();

        assert_network(&error, "timed out");
    }

    #[test]
    fn test_page_without_channel_id_is_not_found() {
        for body in [
            "",
            r#"<script>var a = {"browseId":"UCdecoyBrowseIdChannel01","channelId":"UCdecoyChannelIdKey00001"};</script>"#,
        ] {
            let (base, _requests) = serve(move |_| ("200 OK", None, body.to_string()));

            assert_not_found_with_hint(&resolve(&base, HANDLE).unwrap_err());
        }
    }

    #[test]
    fn test_oversized_page_is_a_network_error() {
        let (base, _requests) = serve(|_| ("200 OK", None, PAGE.to_string()));
        let config = FetchConfig {
            max_body_bytes: 64,
            ..test_config()
        };

        let error = HttpChannelResolver::new(config, base)
            .resolve(HANDLE)
            .unwrap_err();

        assert_network(&error, "limit");
    }

    #[test]
    fn test_page_that_is_not_utf8_is_still_read() {
        let response = HttpResponse {
            status: 200,
            final_url: "https://www.youtube.com/@foo".to_string(),
            content_type: None,
            body: [b"\xff\xfe", PAGE.as_bytes()].concat(),
        };

        let id = read_channel_id(&response, "https://www.youtube.com/@foo").unwrap();

        assert_eq!(id.as_str(), ID);
    }

    /// A local server cannot pose as the consent host, so the response is
    /// built by hand. The body is not read, whatever it holds.
    #[test]
    fn test_ending_on_the_consent_site_is_not_found() {
        let response = HttpResponse {
            status: 200,
            final_url: "https://consent.youtube.com/m?continue=x".to_string(),
            content_type: Some("text/html".to_string()),
            body: PAGE.as_bytes().to_vec(),
        };

        let error = read_channel_id(&response, "https://www.youtube.com/@foo").unwrap_err();

        assert_not_found_with_hint(&error);
        assert!(error.to_string().contains("consent"), "{error}");
    }

    /// The status is checked before the final URL: a failing consent site is
    /// an outage, not a missing channel.
    #[test]
    fn test_error_status_on_the_consent_site_is_a_network_error() {
        let response = HttpResponse {
            status: 503,
            final_url: "https://consent.youtube.com/m?continue=x".to_string(),
            content_type: Some("text/html".to_string()),
            body: PAGE.as_bytes().to_vec(),
        };

        let error = read_channel_id(&response, "https://www.youtube.com/@foo").unwrap_err();

        assert_network(&error, "HTTP 503");
    }

    #[test]
    fn test_is_consent_url() {
        for url in [
            "https://consent.youtube.com/m?continue=https://www.youtube.com/@foo",
            "https://CONSENT.youtube.com/",
        ] {
            assert!(is_consent_url(url), "{url}");
        }
        for url in [
            "https://www.youtube.com/@foo?cbrd=1&ucbcb=1",
            "https://www.youtube.com/@consent.youtube.com",
            "https://consent.youtube.com.example.com/m",
            "not a url",
        ] {
            assert!(!is_consent_url(url), "{url}");
        }
    }

    #[test]
    fn test_default_resolver_targets_the_live_site() {
        let resolver = HttpChannelResolver::default();
        assert_eq!(
            youtube::page_url(&resolver.base_url, HANDLE),
            "https://www.youtube.com/@foo"
        );
    }

    /// The shared page fixtures, served as `YouTube` would.
    #[cfg(feature = "test-utils")]
    mod fixtures {
        use super::*;
        use crate::test_utils;

        /// Resolve a handle whose page is the given fixture.
        fn resolve_fixture(name: &'static str) -> Result<ChannelId, MetroError> {
            let (base, _requests) = serve(move |_| {
                let body = test_utils::load_fixture(name).unwrap();
                ("200 OK", None, String::from_utf8(body).unwrap())
            });
            resolve(&base, HANDLE)
        }

        #[test]
        fn test_channel_page_fixture_is_resolved() {
            let id = resolve_fixture("youtube/channel-page.html").unwrap();
            assert_eq!(id.as_str(), ID);
        }

        #[test]
        fn test_consent_page_fixture_is_not_found() {
            let error = resolve_fixture("youtube/consent-page.html").unwrap_err();
            assert_not_found_with_hint(&error);
        }
    }
}
