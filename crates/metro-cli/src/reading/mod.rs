//! Commands acting on the entries of feeds (the "Reading" group of the CLI
//! reference, MVP spec §7).
//!
//! - `mark`: `metro mark`, which changes the read state of entries, one by one
//!   or in bulk.
//! - `open`: `metro open`, which opens an entry or the site of a feed in the
//!   browser.
//! - `read`: `metro read`, which prints the article of an entry, or opens it in
//!   the browser when its site always opens there.
//!
//! The rules live in `metro_core::store::entries` and `metro_core::reading`.
//! The commands only map flags to core calls and render results. The lists of
//! entries are in `list` (`metro list`) and `refresh` (`metro view`).

mod mark;
mod open;
mod read;

pub use mark::{MarkArgs, check_mark, run_mark};
pub use open::{OpenArgs, check_open, run_open};
pub use read::{ReadArgs, check_read, run_read};
