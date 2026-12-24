//! Moving subscriptions between Metro and other readers.
//!
//! File formats differ only in how a file is read or written. What happens to
//! the subscriptions is the same for all of them, so the rules are written
//! once:
//!
//! - `formats`: one pure parser per import format, turning bytes into a
//!   [`ParsedImport`], and the writer of the export format. No database,
//!   network or clock.
//! - `detect`: [`detect_format`] recognizes the format of a file by its content,
//!   and [`parse_import`] runs the parser of a format. No I/O.
//! - `model`: the types shared by the parsers, the writer, the engine and the
//!   frontends. No I/O.
//! - `import`: [`import_feeds`], the format-agnostic engine. It alone writes to
//!   the database, and it reaches the network only through the
//!   [`FeedFetcher`](crate::feed_sync::FeedFetcher) it is given.
//! - `export`: [`export_feeds_opml`], which only reads the database and hands
//!   the subscriptions to the writer.
//! - `export_file`: [`export_feeds_to_file`] puts that document in a file, which
//!   is replaced as a whole or not at all, and is never the database.
//!
//! This module builds on [`crate::feed_sync`] and [`crate::store`], which do
//! not depend on it.

mod detect;
mod export;
mod export_file;
mod formats;
mod import;
mod model;

pub use detect::{detect_format, parse_import};
pub use export::export_feeds_opml;
pub use export_file::export_feeds_to_file;
pub use import::import_feeds;
pub use model::{
    AddedFeed, ExportSummary, ImportFormat, ImportItem, ImportOptions, ImportProgress,
    ImportReport, ItemFailure, ParsedImport, SkippedItem,
};
