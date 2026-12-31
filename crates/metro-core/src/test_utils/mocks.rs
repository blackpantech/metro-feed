//! Stand-ins for the network, answering from a closure, and for the browser.

use std::{
    io::{self, ErrorKind},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use ::url::Url;

use crate::{
    MetroError,
    browser::Browser,
    feed_sync::FeedFetcher,
    http::{
        client::FetchResult,
        page::{Page, PageFetcher},
        video_title::VideoTitles,
        youtube::ChannelResolver,
    },
    youtube::{self, ChannelId, ChannelPage},
};

/// One recorded call to [`MockFetcher::fetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchCall {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// A fetcher answering from a closure, recording calls and concurrency.
pub struct MockFetcher<R> {
    respond: R,
    delay: Duration,
    calls: Mutex<Vec<FetchCall>>,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
}

impl<R> MockFetcher<R>
where
    R: Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync,
{
    /// Build a mock answering every fetch with `respond(url, etag, lm)`.
    pub fn new(respond: R) -> Self {
        Self {
            respond,
            delay: Duration::ZERO,
            calls: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
        }
    }

    /// Sleep for `delay` inside each fetch, to make overlap observable.
    #[must_use]
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// All recorded calls, in call order.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn calls(&self) -> Vec<FetchCall> {
        self.calls.lock().unwrap().clone()
    }

    /// The URLs of the recorded calls, in call order.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn urls(&self) -> Vec<String> {
        self.calls().into_iter().map(|call| call.url).collect()
    }

    /// Highest number of fetches observed running at the same time.
    pub fn max_in_flight(&self) -> usize {
        self.max_in_flight.load(Ordering::SeqCst)
    }
}

impl<R> FeedFetcher for MockFetcher<R>
where
    R: Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync,
{
    fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<FetchResult, MetroError> {
        let running = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(running, Ordering::SeqCst);
        self.calls.lock().unwrap().push(FetchCall {
            url: url.to_string(),
            etag: etag.map(str::to_string),
            last_modified: last_modified.map(str::to_string),
        });
        if !self.delay.is_zero() {
            thread::sleep(self.delay);
        }
        let result = (self.respond)(url, etag, last_modified);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

/// A [`MockFetcher`] whose answers depend on nothing but the URL.
#[expect(
    clippy::type_complexity,
    reason = "a type alias cannot name the closure, and every caller infers the type"
)]
pub fn url_fetcher<R>(
    respond: R,
) -> MockFetcher<impl Fn(&str, Option<&str>, Option<&str>) -> Result<FetchResult, MetroError> + Sync>
where
    R: Fn(&str) -> Result<FetchResult, MetroError> + Sync,
{
    MockFetcher::new(move |url: &str, _: Option<&str>, _: Option<&str>| respond(url))
}

/// A channel resolver answering from a closure and recording its calls.
pub struct MockResolver<R> {
    respond: R,
    calls: Mutex<Vec<String>>,
}

impl<R> MockResolver<R>
where
    R: Fn(ChannelPage<'_>) -> Result<ChannelId, MetroError>,
{
    /// Build a mock answering every resolution with `respond(page)`.
    pub fn new(respond: R) -> Self {
        Self {
            respond,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Paths of the pages asked for (`/@foo`, `/c/foo`, `/user/foo`), in
    /// call order. Its length is the number of requests a real resolver would
    /// have made.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl<R> ChannelResolver for MockResolver<R>
where
    R: Fn(ChannelPage<'_>) -> Result<ChannelId, MetroError>,
{
    fn resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
        self.calls.lock().unwrap().push(youtube::page_url("", page));
        (self.respond)(page)
    }
}

/// A page fetcher answering from a closure and recording the requested URLs.
pub struct MockPages<R> {
    respond: R,
    urls: Mutex<Vec<String>>,
}

impl<R> MockPages<R>
where
    R: Fn(&str) -> Result<Page, MetroError>,
{
    /// Build a mock answering every request with `respond(url)`.
    pub fn new(respond: R) -> Self {
        Self {
            respond,
            urls: Mutex::new(Vec::new()),
        }
    }

    /// The URLs requested, in call order, those of failed requests included.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl<R> PageFetcher for MockPages<R>
where
    R: Fn(&str) -> Result<Page, MetroError>,
{
    fn fetch(&self, url: &str) -> Result<Page, MetroError> {
        self.urls.lock().unwrap().push(url.to_string());
        (self.respond)(url)
    }
}

/// A source of video titles answering from a closure and recording the URLs of
/// the videos.
pub struct MockVideoTitles<R> {
    respond: R,
    urls: Mutex<Vec<String>>,
}

impl<R> MockVideoTitles<R>
where
    R: Fn(&str) -> Result<String, MetroError>,
{
    /// Build a mock answering every question with `respond(video_url)`.
    pub fn new(respond: R) -> Self {
        Self {
            respond,
            urls: Mutex::new(Vec::new()),
        }
    }

    /// The URLs of the videos asked for, in call order, those of failures
    /// included.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl<R> VideoTitles for MockVideoTitles<R>
where
    R: Fn(&str) -> Result<String, MetroError>,
{
    fn title(&self, video_url: &str) -> Result<String, MetroError> {
        self.urls.lock().unwrap().push(video_url.to_string());
        (self.respond)(video_url)
    }
}

/// A browser that opens nothing and records the URLs it is given.
#[derive(Debug, Default)]
pub struct MockBrowser {
    missing: bool,
    urls: Mutex<Vec<String>>,
}

impl MockBrowser {
    /// Reason given by a browser built with [`MockBrowser::missing`].
    pub const MISSING: &str = "no browser in this test";

    /// Build a browser that opens every URL.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a browser that can never be launched, as on a remote session.
    #[must_use]
    pub fn missing() -> Self {
        Self {
            missing: true,
            ..Self::default()
        }
    }

    /// The URLs received, in call order, those of failed launches included.
    ///
    /// # Panics
    ///
    /// If another thread panicked while recording a call.
    pub fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl Browser for MockBrowser {
    fn open(&self, url: &Url) -> io::Result<()> {
        self.urls.lock().unwrap().push(url.to_string());
        if self.missing {
            return Err(io::Error::new(ErrorKind::NotFound, Self::MISSING));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::LegacyKind;

    #[test]
    fn test_mock_resolver_records_calls_and_answers() {
        let resolver = MockResolver::new(|page| match page {
            ChannelPage::Handle(_) => "UCmetroFixtureChannel001".parse(),
            ChannelPage::LegacyName { .. } => Err(MetroError::NotFound("gone".to_string())),
        });

        let found = resolver.resolve(ChannelPage::Handle("foo")).unwrap();
        let missing = resolver.resolve(ChannelPage::LegacyName {
            kind: LegacyKind::User,
            name: "bar",
        });

        assert_eq!(found.as_str(), "UCmetroFixtureChannel001");
        assert!(matches!(missing, Err(MetroError::NotFound(_))));
        assert_eq!(resolver.calls(), ["/@foo", "/user/bar"]);
    }

    #[test]
    fn test_mock_pages_records_urls_and_answers() {
        let page = Page {
            final_url: "https://blog.example.com/post".to_string(),
            html: "<p>Text</p>".to_string(),
        };
        let pages = MockPages::new(|url| match url {
            "https://blog.example.com/p1" => Ok(page.clone()),
            _ => Err(MetroError::Network("no network in this test".to_string())),
        });

        let found = pages.fetch("https://blog.example.com/p1");
        let failed = pages.fetch("https://blog.example.com/p2");

        assert_eq!(found.unwrap(), page);
        assert!(matches!(failed, Err(MetroError::Network(_))));
        assert_eq!(
            pages.urls(),
            ["https://blog.example.com/p1", "https://blog.example.com/p2"]
        );
    }

    #[test]
    fn test_mock_video_titles_records_urls_and_answers() {
        let known = "https://www.youtube.com/watch?v=abcdefghijk";
        let unknown = "https://www.youtube.com/watch?v=kjihgfedcba";
        let titles = MockVideoTitles::new(|url| {
            if url == known {
                Ok("A video".to_string())
            } else {
                Err(MetroError::NotFound("gone".to_string()))
            }
        });

        let found = titles.title(known);
        let missing = titles.title(unknown);

        assert_eq!(found.unwrap(), "A video");
        assert!(matches!(missing, Err(MetroError::NotFound(_))));
        assert_eq!(titles.urls(), [known, unknown]);
    }
}
