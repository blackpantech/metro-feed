//! Everything that writes fetched data into the database.
//!
//! - `refresh`: [`refresh_feeds`] fetches the subscribed feeds in parallel,
//!   stores what is new, then prunes old entries and removes the expired copies
//!   of saved items.
//! - `subscribe`: [`subscribe_feed`] and [`subscribe_url`] fetch a feed and
//!   subscribe to it.
//! - `fetcher`: [`FeedFetcher`], the seam between this folder and the network.
//! - `pool`: the worker threads that run the fetches.
//! - `writer`: what a fetch, successful or not, changes in the database.
//! - `dedup`: which entries are the same.
//! - [`backoff`]: when a failing feed is tried again.
//!
//! Workers never touch SQLite: the thread that owns the connection stores each
//! result.
//!
//! # Shared with imports
//!
//! [`crate::interchange`] fetches and stores feeds too. The worker pool and
//! the write path of a new feed are re-exported to the crate for it, so that
//! refreshing, subscribing and importing behave the same.

pub mod backoff;
mod dedup;
mod fetcher;
mod pool;
mod refresh;
mod subscribe;
mod writer;

#[cfg(all(test, feature = "test-utils"))]
mod tests;

pub use fetcher::FeedFetcher;
pub(crate) use pool::{FetchRequest, fetch_concurrently};
pub use refresh::{
    DEFAULT_CONCURRENCY, FeedOutcome, FeedRefresh, FeedStatus, RefreshEvent, RefreshOptions,
    RefreshReport, RefreshTarget, SkippedFeed, refresh_feeds, resolve_concurrency,
};
pub use subscribe::{
    SubscribeOptions, SubscribeOutcome, subscribe_feed, subscribe_url, validate_subscribe_input,
};
pub use writer::FeedPreview;
pub(crate) use writer::{
    InsertedFeed, discard_entries_outside_window, insert_fetched_feed, new_feed_metadata,
};
