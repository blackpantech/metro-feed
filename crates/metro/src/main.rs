//! Metro dispatcher binary.
//!
//! Routes empty argv to TUI, all else to CLI. The CLI returns its exit code
//! (see `metro_cli::run`), which becomes the process exit status.
//!
//! Arguments are read as `OsString`s: file names are not always valid Unicode,
//! and `env::args` panics on those that are not.

use std::{env, ffi::OsString, process};

fn main() {
    let args: Vec<OsString> = env::args_os().collect();

    if args.len() == 1 {
        // No arguments: invoke TUI
        metro_tui::run();
    } else {
        // Has arguments: invoke CLI and propagate its exit code
        process::exit(metro_cli::run(&args));
    }
}
