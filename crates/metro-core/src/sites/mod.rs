//! Sites whose pages open in the browser instead of being rendered as text,
//! recognized from the URL alone, with no I/O.
//!
//! - `browser_only`: [`opens_in_browser`], the question to ask before a page is
//!   requested. It is true for every video site ([`crate::video`]) and for the
//!   sites of this folder.
//! - `wikipedia`: Wikipedia, because the extraction loses sections of its
//!   articles.
//!
//! This module only tells which links they are. [`crate::browser`] opens them.
//!
//! # Adding a site
//!
//! - A video site is added in [`crate::video`], whose documentation gives the
//!   steps. Nothing changes here.
//! - Any other site gets its own file in this folder, like `wikipedia`: a
//!   function that takes a parsed `http(s)` URL and tells whether it is on that
//!   site, with the reason why its pages are not rendered. Call it in
//!   [`opens_in_browser`], and test it with look-alike hosts.

mod browser_only;
mod wikipedia;

#[expect(unused_imports, reason = "used once entries can be read")]
pub(crate) use browser_only::opens_in_browser;
