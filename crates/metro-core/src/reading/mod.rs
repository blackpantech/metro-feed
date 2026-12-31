//! What the user does with one entry, one saved item or one feed: reading it, or
//! opening it in the browser.
//!
//! - `read`: [`read_entry`] gives the text of an entry, from its copy, its page
//!   or else its feed, or opens the entry in the browser if its site always
//!   opens there. It keeps a copy of the article and marks the entry read.
//! - `read_saved`: [`read_saved_item`] does the same for a saved item, from its
//!   copy or else from its page.
//! - `text`: the text of a page or of a copy, for both.
//! - `open`: [`open_entry`] opens the link of an entry and marks it read,
//!   [`open_saved_item`] does the same for a saved item, and [`open_feed_site`]
//!   opens the site of a feed.
//!
//! This module only puts the steps in order. The rules of each step live in
//! the module that owns it: the links that may be opened in
//! [`crate::browser`], the download of a page in [`crate::http::page`], the
//! sites that open in the browser in `sites`, the extraction and the rendering
//! in `reader`, the copies and their expiry in [`crate::store::content`], and
//! the read states in [`crate::store::entries`] and [`crate::store::saved`].
//!
//! # The text of an entry
//!
//! Its copy comes first, without any request, and [`TextSource::Copy`] gives
//! its date. An entry without a copy is read from its page, and the article is
//! then stored as its copy without being asked, so that reading the entry again
//! needs no network. This does not depend on the read state. The copy lives as
//! long as the entry.
//!
//! When there is no copy, and the page cannot be downloaded, is not HTML or
//! shows no article, the content that the feed gave is next, then its summary,
//! and [`TextSource::Feed`] tells why the page was not used. This text is never
//! stored as a copy: it would hide the article from the next readings, which
//! request the page again instead.
//!
//! # The text of a saved item
//!
//! Its copy comes first, without any request, and [`TextSource::Copy`] gives
//! its date. An item without a copy is read from its page, and reading it
//! stores nothing: a copy is only made when it is asked for, while saving the
//! link. The text of the feed never serves, not even for an item saved from an
//! entry: it would be lost as soon as the entry is pruned.
//!
//! # Refresh and raw
//!
//! Both options do the same for an entry and for a saved item. With
//! [`ReadOptions::refresh`], the page comes first and its article replaces the
//! copy. If the page gives no article, the copy is kept and shown, with the
//! reason. With [`ReadOptions::raw`], the text is the whole page or nothing,
//! and the copy is neither used nor changed.
//!
//! # Marking
//!
//! Once an entry or an item has been shown, it becomes read, unless the caller
//! asks to leave its state alone ([`Marking`]). An operation that fails to show
//! it never changes it. An item and the entry it was saved from have separate
//! states. Opening the site of a feed marks nothing: it says nothing about
//! which entries were read.

mod open;
mod read;
mod read_saved;
#[cfg(all(test, feature = "test-utils"))]
pub(crate) mod test_support;
mod text;

pub use open::{Marking, OpenedLink, open_entry, open_feed_site, open_saved_item};
pub use read::{Article, ReadOptions, ReadOutcome, TextSource, read_entry};
pub use read_saved::read_saved_item;
