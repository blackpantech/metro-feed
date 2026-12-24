//! File formats subscriptions are imported from.
//!
//! One private file per format, each a pure function from the bytes of a file
//! to a [`ParsedImport`](crate::interchange::ParsedImport), with no network,
//! database or file access. A parser only reads what the file says:
//!
//! - an entry that cannot be a feed becomes an
//!   [`ItemFailure`](crate::interchange::ItemFailure) holding its position in
//!   the file, and the other entries are still returned;
//! - URL normalization, deduplication and folder rules belong to the import
//!   engine.
//!
//! The formats:
//!
//! - `newpipe`: [`parse_newpipe`], `NewPipe` subscription exports (JSON).
//! - `opml`: [`parse_opml`], OPML 1.0 and 2.0.
//! - `takeout`: [`parse_takeout`], the `subscriptions.csv` of Google Takeout.
//!
//! `text` is not a format: it holds the text handling the parsers share.

mod newpipe;
mod opml;
mod takeout;
mod text;

#[expect(
    unused_imports,
    reason = "used once imports detect the format of the file they are given"
)]
pub use newpipe::parse_newpipe;
#[expect(
    unused_imports,
    reason = "used once imports detect the format of the file they are given"
)]
pub use opml::parse_opml;
#[expect(
    unused_imports,
    reason = "used once imports detect the format of the file they are given"
)]
pub use takeout::parse_takeout;
