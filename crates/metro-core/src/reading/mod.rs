//! What the user does with one entry or one feed: opening it in the browser.
//!
//! - `open`: [`open_entry`] opens the link of an entry and marks it read, and
//!   [`open_feed_site`] opens the site of a feed.
//!
//! This module only puts the steps in order. The rules of each step live in
//! the module that owns it: the links that may be opened in
//! [`crate::browser`], and the read state in [`crate::store::entries`].
//!
//! # Marking
//!
//! Once an entry has been shown, it becomes read, unless the caller asks to
//! leave its state alone ([`Marking`]). An operation that fails to show it
//! never changes it. Opening the site of a feed marks nothing: it says nothing
//! about which entries were read.

mod open;

pub use open::{Marking, OpenedLink, open_entry, open_feed_site};
