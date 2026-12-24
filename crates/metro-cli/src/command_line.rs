//! Parsing of command lines, for the tests of the commands.

use clap::Parser;

use crate::Cli;

/// Parse `metro <args>`, which must be a usage error or a request for help,
/// and return its exit code.
pub(crate) fn parse_error_code(args: &[&str]) -> i32 {
    Cli::try_parse_from(["metro"].iter().chain(args))
        .unwrap_err()
        .exit_code()
}
