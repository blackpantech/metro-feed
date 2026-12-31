//! Test utilities for Metro, shared by every crate.
//!
//! Only available when the `test-utils` feature is enabled.
//!
//! - **Databases**: [`test_conn`] opens a migrated one in memory, and
//!   [`open_version_1`] creates a file as the versions before saved items left
//!   it. [`insert_saved_item`] puts an item in a folder. [`row_count`],
//!   [`entry_count`], [`subscriptions`] and [`feed_folders`] look into them.
//! - **Exports**: [`expected_document`] is what an export should give, and
//!   [`undated`] removes the date that makes two exports differ.
//! - **Mock network**: [`MockFetcher`], [`MockPages`], [`MockResolver`] and
//!   [`MockVideoTitles`] answer from a closure and record their calls.
//!   [`modified`], [`entry`] and the functions next to them build the answers of
//!   the first one.
//! - **Mock browser**: [`MockBrowser`] records the URLs it is given and launches
//!   nothing.
//! - **Temporary files**: [`TempPath`] for a database on disk or any other file,
//!   [`TempDir`] for a directory. Each has a name of its own, so tests can run
//!   side by side, in several processes too, and is removed on drop.
//! - **Shared feed fixtures**: [`fixtures_dir`], [`fixture_path`], and
//!   [`load_fixture`] read the RSS / Atom / JSON Feed documents kept in the
//!   repository-level `test-fixtures/` directory, so parser tests run without
//!   network access. The directory is located from this crate's
//!   `CARGO_MANIFEST_DIR` at compile time, which makes it independent of the
//!   working directory `cargo test` runs from (it always runs from the source
//!   tree, so the path is valid whenever these helpers are compiled).
//!
//! The URLs of the sample `YouTube` channel are in
//! [`crate::youtube::samples`], which needs no feature in unit tests.
//!
//! Everything here panics when something goes wrong, which fails the test.

mod database;
mod export;
mod feeds;
mod files;
mod fixtures;
mod mocks;

pub use database::{
    entry_count, feed_folders, insert_legacy_channel_feed, insert_saved_item, open_version_1,
    row_count, subscriptions, test_conn,
};
pub use export::{expected_document, undated};
pub use feeds::{atom_result, entry, modified, not_modified, recent_published};
pub use files::{TempDir, TempPath};
pub use fixtures::{fixture_path, fixtures_dir, load_fixture};
pub use mocks::{
    FetchCall, MockBrowser, MockFetcher, MockPages, MockResolver, MockVideoTitles, url_fetcher,
};
