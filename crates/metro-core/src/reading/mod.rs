//! What the user does with one entry or one feed: reading it, or opening it in
//! the browser.
//!
//! - `read`: [`read_entry`] gives the text of an entry, from its page or else
//!   from its feed, or opens the entry in the browser if its site always opens
//!   there. It marks the entry read.
//! - `open`: [`open_entry`] opens the link of an entry and marks it read, and
//!   [`open_feed_site`] opens the site of a feed.
//!
//! This module only puts the steps in order. The rules of each step live in
//! the module that owns it: the links that may be opened in
//! [`crate::browser`], the download of a page in [`crate::http::page`], the
//! sites that open in the browser in `sites`, the extraction and the rendering
//! in `reader`, and the read state in [`crate::store::entries`].
//!
//! # The text of an entry
//!
//! The article of its page comes first. When the page cannot be downloaded, is
//! not HTML or shows no article, the content that the feed gave is next, then
//! its summary, and [`TextSource::Feed`] tells why the page was not used. With
//! [`ReadOptions::raw`], the text is the whole page or nothing.
//!
//! # Marking
//!
//! Once an entry has been shown, it becomes read, unless the caller asks to
//! leave its state alone ([`Marking`]). An operation that fails to show it
//! never changes it. Opening the site of a feed marks nothing: it says nothing
//! about which entries were read.

mod open;
mod read;
#[cfg(all(test, feature = "test-utils"))]
pub(crate) mod test_support;

pub use open::{Marking, OpenedLink, open_entry, open_feed_site};
pub use read::{Article, ReadOptions, ReadOutcome, TextSource, read_entry};
