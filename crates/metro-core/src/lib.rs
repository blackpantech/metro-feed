//! Metro core library.
//!
//! All product logic shared by the CLI and TUI frontends. Modules are grouped
//! by the question they answer, and dependencies point one way
//! (`interchange` → `feed_sync` → `http` / `parse` / `store` → `db` / `url` /
//! `html` / `youtube` / `models`):
//!
//! - [`db`]: how we connect (open, pragmas, migrations, row decoders).
//! - [`store`]: what we persist and the rules on it (folders, feeds, entries,
//!   saved items, pruning).
//! - [`http`]: how we talk to the network (the fetch client, autodiscovery,
//!   web pages, `YouTube` channel resolution, titles of videos).
//! - [`parse`]: turning feed bytes into entries, with no I/O.
//! - [`url`]: URL normalization, with no I/O.
//! - `html` (private): reading the elements of a page and their attributes, for
//!   autodiscovery and `YouTube` pages, and decoding the bytes of a page, with
//!   no I/O.
//! - [`youtube`]: channel ids, input classification, channel URLs, reading the
//!   id from a channel page and the title from the page of a video, recognizing
//!   the pages of the site and finding the video of a link, with no I/O.
//! - `video` (private): recognizing the links of video sites and the video that
//!   a link shows (`video` → `youtube` / `url`), with no I/O.
//! - `sites` (private): recognizing the links that open in the browser instead
//!   of being rendered, on video sites and others (`sites` → `video` / `url`),
//!   with no I/O.
//! - `reader` (private): turning the HTML of a page into an article, and the
//!   HTML of a page or a feed into text for a terminal (`reader` → `parse`),
//!   with no I/O.
//! - [`feed_sync`]: getting fetched data into the database (refresh,
//!   subscribe, dedup, backoff).
//! - [`interchange`]: importing subscriptions from other readers' files, and
//!   exporting them as OPML.
//! - [`browser`]: opening a link in the default browser, `http` and `https`
//!   only.
//! - [`reading`]: reading an entry or a saved item as text, opening one of them
//!   or the site of a feed, and marking what was shown as read (`reading` →
//!   `browser` / `http` / `reader` / `sites` / `store`).
//! - [`saving`]: saving a link or the link of an entry, with its title and an
//!   offline copy of its article (`saving` → `http` / `reader` / `sites` /
//!   `store`).
//! - [`models`], [`error`], [`config`]: shared types, errors, configuration.
//! - `test_server`, `test_utils`: the local HTTP server and the helpers that the
//!   tests of every crate share, only compiled for tests (`test-utils` feature).

pub mod browser;
pub mod config;
pub mod db;
pub mod error;
pub mod feed_sync;
mod html;
pub mod http;
pub mod interchange;
pub mod models;
pub mod parse;
mod reader;
pub mod reading;
pub mod saving;
mod sites;
pub mod store;
pub mod url;
mod video;
pub mod youtube;

#[cfg(any(test, feature = "test-utils"))]
pub mod test_server;
#[cfg(feature = "test-utils")]
pub mod test_utils;

pub use error::MetroError;
