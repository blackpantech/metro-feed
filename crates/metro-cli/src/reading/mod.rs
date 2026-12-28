//! Commands acting on the entries of feeds (the "Reading" group of the CLI
//! reference, MVP spec §7).
//!
//! - `mark`: `metro mark`, which changes the read state of entries, one by one
//!   or in bulk.
//!
//! The rules live in `metro_core::store::entries`. The commands only map flags
//! to core calls and render results. The lists of entries are in `list`
//! (`metro list`) and `refresh` (`metro view`).

mod mark;

pub use mark::{MarkArgs, check_mark, run_mark};
