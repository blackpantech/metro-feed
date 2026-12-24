//! Worker pool fetching many feeds at once.
//!
//! [`fetch_concurrently`] runs a [`FeedFetcher`] on plain `std::thread`
//! scoped threads and hands every outcome to a callback on the **calling**
//! thread. Callers differ only in what that callback does, so the
//! concurrency rules live here once:
//!
//! - **No async runtime**: the HTTP client is blocking and fetches come in
//!   infrequent batches, so an async runtime would only double the dependency
//!   surface.
//! - **Work sharing**: workers pull the next request from a shared atomic
//!   index, so a slow feed never blocks the others.
//! - **Single writer**: workers only touch the network. The callback runs on
//!   the thread that owns the database connection, one outcome at a time, in
//!   completion order. Nothing here knows about the database.
//! - **Panic isolation**: a panic inside the fetcher becomes a
//!   [`MetroError::Generic`] for that request only.
//! - **Early stop**: when the callback fails, no further request is started.
//!   Fetches already in flight finish and their outcomes are discarded.

use std::{
    any::Any,
    panic::{self, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, Builder as ThreadBuilder},
};

use crate::{MetroError, feed_sync::FeedFetcher, http::client::FetchResult};

/// One feed to fetch: the arguments of [`FeedFetcher::fetch`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct FetchRequest<'a> {
    /// Normalized feed URL.
    pub(crate) url: &'a str,
    /// Cached `ETag` for a conditional GET.
    pub(crate) etag: Option<&'a str>,
    /// Cached `Last-Modified` for a conditional GET.
    pub(crate) last_modified: Option<&'a str>,
}

/// A fetch outcome handed from a worker to the calling thread.
struct FetchMessage {
    /// Index of the request in the caller's slice.
    index: usize,
    /// The fetch outcome (panics already converted to errors).
    outcome: Result<FetchResult, MetroError>,
}

/// Fetch every request on at most `workers` threads, calling
/// `on_result(index, outcome)` on the calling thread as each one finishes.
///
/// `index` is the position in `requests`. Outcomes arrive in completion
/// order. When this function returns `Ok`, `on_result` has been called
/// exactly once per request. The pool never has more threads than requests,
/// and has at least one when there is something to fetch.
///
/// A failed fetch is not an error of the pool: it is an outcome for
/// `on_result` to handle.
///
/// # Errors
///
/// - The error of `on_result`, unchanged. It stops the pool (see the
///   [module documentation](self)) and `on_result` is not called again.
/// - [`MetroError::Generic`] if a worker thread cannot be spawned.
pub(crate) fn fetch_concurrently<F, H>(
    fetcher: &F,
    requests: &[FetchRequest<'_>],
    workers: usize,
    mut on_result: H,
) -> Result<(), MetroError>
where
    F: FeedFetcher,
    H: FnMut(usize, Result<FetchResult, MetroError>) -> Result<(), MetroError>,
{
    if requests.is_empty() {
        return Ok(());
    }

    let next_request = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel::<FetchMessage>();

    thread::scope(|scope| {
        for worker in 0..workers.clamp(1, requests.len()) {
            // mpsc is multi-producer by cloning the sender; there is no
            // borrow-based alternative for handing one to each thread.
            let sender = sender.clone();
            let (next_request, stop) = (&next_request, &stop);
            let spawned = ThreadBuilder::new()
                .name(format!("metro-fetch-{worker}"))
                .spawn_scoped(scope, move || {
                    worker_loop(fetcher, requests, next_request, stop, &sender);
                });
            if let Err(error) = spawned {
                stop.store(true, Ordering::Relaxed);
                return Err(MetroError::Generic(format!(
                    "failed to spawn fetch worker: {error}"
                )));
            }
        }
        // Only worker-owned senders remain, so the receiver ends once every
        // worker has finished.
        drop(sender);

        let handled = receiver
            .iter()
            .try_for_each(|message| on_result(message.index, message.outcome));
        if handled.is_err() {
            // Stop handing out requests; in-flight fetches finish and are
            // discarded when the scope joins the workers.
            stop.store(true, Ordering::Relaxed);
        }
        handled
    })
}

/// Worker body: fetch requests until none remain or the pool is stopped.
fn worker_loop<F: FeedFetcher>(
    fetcher: &F,
    requests: &[FetchRequest<'_>],
    next_request: &AtomicUsize,
    stop: &AtomicBool,
    results: &Sender<FetchMessage>,
) {
    while !stop.load(Ordering::Relaxed) {
        let index = next_request.fetch_add(1, Ordering::Relaxed);
        let Some(request) = requests.get(index) else {
            return;
        };
        let outcome = fetch_isolated(fetcher, request);
        if results.send(FetchMessage { index, outcome }).is_err() {
            // The calling thread no longer listens.
            return;
        }
    }
}

/// Fetch one feed, converting a panic in the fetcher into an error so a
/// single misbehaving feed cannot take down the whole batch.
fn fetch_isolated<F: FeedFetcher>(
    fetcher: &F,
    request: &FetchRequest<'_>,
) -> Result<FetchResult, MetroError> {
    panic::catch_unwind(AssertUnwindSafe(|| {
        fetcher.fetch(request.url, request.etag, request.last_modified)
    }))
    .unwrap_or_else(|payload| {
        Err(MetroError::Generic(format!(
            "fetching {} panicked: {}",
            request.url,
            panic_message(payload.as_ref())
        )))
    })
}

/// Best-effort extraction of a panic payload's message.
fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

#[cfg(all(test, feature = "test-utils"))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::feed_sync::test_support::{self, MockFetcher};

    /// `count` distinct feed URLs.
    fn urls(count: usize) -> Vec<String> {
        (0..count)
            .map(|index| format!("https://feed{index}.example.com/rss"))
            .collect()
    }

    /// Unconditional requests for `urls`.
    fn requests(urls: &[String]) -> Vec<FetchRequest<'_>> {
        urls.iter()
            .map(|url| FetchRequest {
                url,
                etag: None,
                last_modified: None,
            })
            .collect()
    }

    #[test]
    fn test_every_request_is_fetched_once_and_reported_to_the_caller() {
        let urls = urls(20);
        let fetcher = MockFetcher::new(|url, _, _| {
            let mut result = test_support::not_modified();
            result.etag = Some(url.to_string());
            Ok(result)
        })
        .with_delay(Duration::from_millis(5));
        let caller = thread::current().id();
        let mut handled = Vec::new();

        fetch_concurrently(&fetcher, &requests(&urls), 4, |index, outcome| {
            assert_eq!(thread::current().id(), caller);
            // The index leads back to the request the outcome belongs to.
            assert_eq!(outcome?.etag.as_ref(), urls.get(index));
            handled.push(index);
            Ok(())
        })
        .unwrap();

        handled.sort_unstable();
        assert_eq!(handled, (0..20).collect::<Vec<_>>());
        let mut requested: Vec<String> = fetcher.calls().into_iter().map(|call| call.url).collect();
        requested.sort();
        let mut expected = urls;
        expected.sort();
        assert_eq!(requested, expected);
        assert!((2..=4).contains(&fetcher.max_in_flight()));
    }

    #[test]
    fn test_validators_are_passed_to_the_fetcher() {
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::not_modified()));
        let request = FetchRequest {
            url: "https://example.com/rss",
            etag: Some("\"v1\""),
            last_modified: Some("Fri, 02 Jan 2026 00:00:00 GMT"),
        };

        fetch_concurrently(&fetcher, &[request], 1, |_, _| Ok(())).unwrap();

        let calls = fetcher.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].etag.as_deref(), request.etag);
        assert_eq!(calls[0].last_modified.as_deref(), request.last_modified);
    }

    #[test]
    fn test_no_request_never_calls_back() {
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::not_modified()));

        fetch_concurrently(&fetcher, &[], 8, |_, _| {
            panic!("nothing was fetched");
        })
        .unwrap();

        assert_eq!(fetcher.calls(), []);
    }

    /// Zero workers would fetch nothing and still report success.
    #[test]
    fn test_at_least_one_worker_runs() {
        let urls = urls(3);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::not_modified()));
        let mut handled = 0;

        fetch_concurrently(&fetcher, &requests(&urls), 0, |_, _| {
            handled += 1;
            Ok(())
        })
        .unwrap();

        assert_eq!(handled, 3);
        assert_eq!(fetcher.max_in_flight(), 1);
    }

    #[test]
    fn test_failed_and_panicking_fetches_are_isolated() {
        let urls = urls(5);
        let fetcher = MockFetcher::new(|url, _, _| {
            assert!(!url.contains("feed1."), "boom");
            if url.contains("feed3.") {
                return Err(MetroError::Network("refused".to_string()));
            }
            Ok(test_support::not_modified())
        });
        let mut errors = Vec::new();

        fetch_concurrently(&fetcher, &requests(&urls), 2, |index, outcome| {
            if let Err(error) = outcome {
                errors.push((index, error.to_string()));
            }
            Ok(())
        })
        .unwrap();

        errors.sort();
        assert_eq!(
            errors,
            [
                (
                    1,
                    "Generic error: fetching https://feed1.example.com/rss panicked: boom"
                        .to_string()
                ),
                (3, "Network error: refused".to_string()),
            ]
        );
        assert_eq!(fetcher.calls().len(), 5);
    }

    #[test]
    fn test_failing_handler_stops_the_pool() {
        let urls = urls(100);
        let fetcher = MockFetcher::new(|_, _, _| Ok(test_support::not_modified()))
            .with_delay(Duration::from_millis(10));
        let mut handled = 0;

        let error = fetch_concurrently(&fetcher, &requests(&urls), 2, |_, _| {
            handled += 1;
            Err(MetroError::Usage("handler failed".to_string()))
        })
        .unwrap_err();

        // Returned with its variant, and later outcomes are discarded.
        assert!(matches!(error, MetroError::Usage(message) if message == "handler failed"));
        assert_eq!(handled, 1);
        assert!(
            fetcher.calls().len() < urls.len(),
            "the pool kept fetching after the handler failed"
        );
    }
}
