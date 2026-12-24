//! Parsing of command lines, for the tests of the commands.

use std::iter;

use clap::Parser;

use crate::Cli;

/// Parse `metro <args>`.
pub(crate) fn try_parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(iter::once("metro").chain(args.iter().copied()))
}

/// Parse `metro <args>`, which must be a usage error or a request for help,
/// and return its exit code.
pub(crate) fn parse_error_code(args: &[&str]) -> i32 {
    try_parse(args).unwrap_err().exit_code()
}
