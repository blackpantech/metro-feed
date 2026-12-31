//! Saving a link to the reading queue, for `metro save`.
//!
//! - `save`: [`save()`] saves a link or the link of an entry, and
//!   [`validate_save_input`] checks what the user typed, before the database is
//!   opened.
//! - `lookup`: what the network says about a link, when it must be asked: its
//!   title and the text of its article.
//!
//! This module only puts the steps in order. The rules of each step live in the
//! module that owns it: what the same link is, the folders and the items in
//! [`crate::store::saved`], the copies and their expiry in
//! [`crate::store::content`], the downloads in [`crate::http`], the extraction
//! and the rendering in `reader`, and the sites that open in the browser in
//! `sites`.
//!
//! # The flow
//!
//! 1. The title and the URL are checked, or the entry is found. Nothing has
//!    been written nor requested when one of them is refused.
//! 2. One `IMMEDIATE` transaction checks the folder, looks for the link, then
//!    moves and renames the item that has it as asked, or creates one, and
//!    gives it the copy asked for. If something that only the network knows is
//!    missing, all of it is rolled back.
//! 3. In that case the network is asked, with no lock held, and step 2 runs
//!    again with the answer, whatever it is.
//!
//! Running step 2 as a whole after the request is what makes it safe: another
//! process can save the link, remove the item or prune the entry in the
//! meantime, and each of these is found as if it had come before. An entry
//! whose ID now belongs to another one counts as pruned.
//!
//! # Title
//!
//! The title of a new item is, in this order: the one given by the user, that
//! of the entry, that of the page or video, and the URL. A page gives its title
//! even when it holds no article. When the entry has a copy, the title of its
//! page is in it, and is known without a request.
//!
//! An item that exists is only renamed by the user: the title of an entry or of
//! a page never replaces its own.
//!
//! # Requests
//!
//! A link is requested when it is new and its title is unknown, and when a copy
//! is asked for ([`Fetching::Copy`]) and neither the item nor the entry has
//! one. The page is requested once, for both. For a video it is the source of
//! its title instead, which can need a second request
//! ([`crate::http::video_title`]). [`Fetching::Nothing`] never makes any.
//!
//! **A failed request is no error**: the link is saved all the same, and
//! [`SaveOutcome::fetch_error`] tells why its title or its copy is missing.
//!
//! # Copies
//!
//! A copy is only made when it is asked for. It is the article of the page,
//! once it has been rendered without an error, so that a copy that cannot be
//! shown is never kept. An entry that was read has a copy already: the item
//! gets that one, with its date. A link that opens in the browser has none,
//! since its text would never be shown ([`CopyOutcome::BrowserOnly`]).

mod lookup;
mod save;
#[cfg(all(test, feature = "test-utils"))]
mod tests;

pub use save::{
    CopyOutcome, Fetching, SaveOptions, SaveOutcome, SaveTarget, save, validate_save_input,
};
