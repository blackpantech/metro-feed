//! The network as the rest of this folder sees it.
//!
//! Refreshing, subscribing and importing depend on the [`FeedFetcher`] trait
//! (dependency inversion). [`Fetcher`] implements it for production; unit tests
//! inject mock fetchers and never hit the network.

use crate::{
    MetroError,
    http::client::{FetchResult, Fetcher},
};

/// Source of feed documents, abstracted for dependency injection.
///
/// The contract is exactly that of [`Fetcher::fetch`]: perform a conditional
/// GET with the cached validators and return the parsed result, a
/// [`MetroError::Network`] for transport/HTTP failures, or a
/// [`MetroError::Generic`] for unparsable bodies. Implementations must be
/// [`Sync`] because one fetcher is shared by reference across all workers.
pub trait FeedFetcher: Sync {
    /// Fetch `url`, sending `etag` / `last_modified` as conditional headers.
    ///
    /// # Errors
    ///
    /// See [`Fetcher::fetch`].
    fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<FetchResult, MetroError>;
}

impl FeedFetcher for Fetcher {
    fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<FetchResult, MetroError> {
        // Resolves to the inherent method, which takes precedence over the
        // trait method of the same name.
        Fetcher::fetch(self, url, etag, last_modified)
    }
}
