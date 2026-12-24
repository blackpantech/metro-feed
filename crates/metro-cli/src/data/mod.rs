//! Commands moving data in and out of Metro (the "Data" group of the CLI
//! reference, MVP spec §7).
//!
//! - `import`: `metro import`, which subscribes to the feeds listed in a file
//!   exported by another reader.
//!
//! File formats and import rules live in `metro_core::interchange`. The
//! commands only read files, map flags to core calls and render results.

mod import;

pub use import::{ImportArgs, run_import};
