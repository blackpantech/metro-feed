//! Commands acting on saved items only (the "Saving" group of the CLI
//! reference, MVP spec §7).
//!
//! - `save`: `metro save`, which saves a link or the link of an entry.
//! - `triage`: `metro move`, `archive`, `unarchive` and `rm`, which sort the
//!   saved items, one or several at once.
//!
//! The rules live in `metro_core::saving` and `metro_core::store::saved`. The
//! commands only map flags to core calls and render results. Saved items are
//! listed by `list`, and read, opened and marked by `reading`, like entries.

mod save;
mod triage;

pub use save::{SaveArgs, check_save, run_save};
pub use triage::{ItemsArgs, MoveArgs, check_move, run_archive, run_move, run_rm, run_unarchive};
