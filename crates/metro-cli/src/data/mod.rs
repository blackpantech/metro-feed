//! Commands moving data in and out of Metro (the "Data" group of the CLI
//! reference, MVP spec §7).
//!
//! - `import`: `metro import`, which subscribes to the feeds listed in a file
//!   exported by another reader.
//! - `export`: `metro export`, which writes the subscriptions as a document
//!   that Metro and other readers can import.
//!
//! File formats and the rules of both directions live in
//! `metro_core::interchange`. The commands only read and write files, map flags
//! to core calls and render results.

mod export;
mod import;

pub use export::{ExportArgs, run_export};
pub use import::{ImportArgs, read_import, run_import};
