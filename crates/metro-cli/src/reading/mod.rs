//! Commands acting on entries and saved items, whichever is given (the
//! "Reading" group of the CLI reference, MVP spec §7).
//!
//! - `id`: the ID of an entry or of a saved item, told apart by its prefix.
//! - `mark`: `metro mark`, which changes read states, one by one or in bulk.
//! - `open`: `metro open`, which opens an entry, a saved item or the site of a
//!   feed in the browser.
//! - `read`: `metro read`, which prints the article of an entry or of a saved
//!   item, or opens it in the browser when its site always opens there.
//!
//! The rules live in `metro_core::store::{entries, saved}` and
//! `metro_core::reading`. The commands only map flags to core calls and render
//! results. The lists are in `list` (`metro list`) and `refresh` (`metro
//! view`). `saving` has the commands that only take saved items.

mod id;
mod mark;
mod open;
mod read;

pub use mark::{MarkArgs, check_mark, run_mark};
pub use open::{OpenArgs, check_open, run_open};
pub use read::{ReadArgs, check_read, run_read};
