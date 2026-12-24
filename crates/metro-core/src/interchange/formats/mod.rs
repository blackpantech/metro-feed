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
