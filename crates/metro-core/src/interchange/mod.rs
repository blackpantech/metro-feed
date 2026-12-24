//! Moving subscriptions between Metro and other readers.
//!
//! Import formats differ only in how a file is read. What happens to the
//! subscriptions it lists is the same for all of them, so the rules are
//! written once:
//!
//! - `formats`: one pure parser per file format, turning bytes into a
//!   [`ParsedImport`]. No I/O.
//! - `model`: the types shared by the parsers, the engine and the frontends.
//!   No I/O.
//! - `import`: [`import_feeds`], the format-agnostic engine. It alone touches
//!   the database, and it reaches the network only through the
//!   [`FeedFetcher`](crate::feed_sync::FeedFetcher) it is given.
//!
//! This module builds on [`crate::feed_sync`] and [`crate::store`], which do
//! not depend on it.

mod formats;
mod import;
mod model;

pub use import::import_feeds;
pub use model::{
    AddedFeed, ImportFormat, ImportItem, ImportOptions, ImportProgress, ImportReport, ItemFailure,
    ParsedImport, SkippedItem,
};
