//! Parsing of the command line, for [`run`](crate::run) and for the tests of
//! the commands.
//!
//! # Safety of the errors
//!
//! The errors of `clap` quote the arguments as typed, so a control character in
//! one of them would reach the terminal and could, for example, clear it.
//! [`parse`] replaces those characters with spaces, by the rule of
//! [`output::sanitize`], for every command and every kind of error.
//!
//! The rendered message is not what is filtered: it holds the colors and the
//! line breaks of `clap`, which look the same as those of an argument. The
//! values `clap` keeps in the error are filtered instead, before it lays them
//! out. A line break or a tab in an argument is thus a space in the message,
//! and never passes for a line of the message itself.
//!
//! The tips that can repeat the argument (`to pass '…' as a value, use …`) are
//! left out of such an error. `clap` keeps them as text already styled, and a
//! command to copy is of no use once its argument has changed.
//!
//! An error that quotes no control character is left as it is, colors included.

use std::{error::Error as _, ffi::OsString};

use clap::{
    Parser,
    error::{ContextKind, ContextValue},
};

use crate::{Cli, output};

/// Parse a full argv (including the program name).
///
/// # Errors
///
/// The usage error of `clap`, or its answer to `--help` and `--version`. It is
/// safe to print: no control character of an argument is left in it.
pub(crate) fn parse<I, T>(argv: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(argv).map_err(sanitize_error)
}

/// Replace the control characters of the arguments that `error` quotes. If it
/// quotes any, also remove the tips that can repeat them.
fn sanitize_error(mut error: clap::Error) -> clap::Error {
    // Arguments are only quoted from single strings. The other values are
    // numbers, the usage line, lists of what the program defines (such as the
    // possible values), and the tips.
    let quoted: Vec<(ContextKind, String)> = error
        .context()
        .filter_map(|(kind, value)| match value {
            ContextValue::String(text) if text.contains(char::is_control) => {
                Some((kind, output::sanitize(text).into_owned()))
            }
            _ => None,
        })
        .collect();
    if !quoted.is_empty() {
        error.remove(ContextKind::Suggested);
    }
    for (kind, text) in quoted {
        error.insert(kind, ContextValue::String(text));
    }

    // The message of a value parser cannot be edited. Ours escape what they
    // quote. If one does not, `clap` leaves its message out when the refused
    // value is unknown, and only says that a value is invalid.
    let is_unsafe = error.source().is_some_and(|source| {
        let message = source.to_string();
        output::sanitize(&message) != message
    });
    if is_unsafe {
        error.remove(ContextKind::InvalidValue);
    }
    error
}

/// Parse `metro <args>`.
#[cfg(test)]
pub(crate) fn try_parse(args: &[&str]) -> Result<Cli, clap::Error> {
    parse([&["metro"], args].concat())
}

/// Parse `metro <args>`, which must be a usage error or a request for help,
/// and return its exit code.
#[cfg(test)]
pub(crate) fn parse_error_code(args: &[&str]) -> i32 {
    try_parse(args).unwrap_err().exit_code()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    use clap::{Arg, Command, error::ErrorKind};

    use super::*;

    /// Clears the screen, starts a sequence with a C1 control, then tries to
    /// add a line to the message.
    const HOSTILE: &str = "\u{1b}[2J\u{9b}5mZ\n\tq";
    /// [`HOSTILE`], as an error must show it.
    const PRINTABLE: &str = " [2J 5mZ  q";

    /// Check that all `error` can send to a terminal is text, line breaks and
    /// the colors of `clap`, then return it without the colors.
    fn printed(error: &clap::Error) -> String {
        let styled = error.render().ansi().to_string();
        let mut parts = styled.split('\u{1b}');
        let mut text = parts.next().unwrap().to_string();
        for part in parts {
            // A color is `ESC [ <numbers> m`.
            let (color, rest) = part.split_once('m').unwrap();
            assert!(
                color.starts_with('[') && !color.contains(|c: char| c.is_alphabetic()),
                "{styled:?}"
            );
            text.push_str(rest);
        }
        assert!(
            !text.contains(|c: char| c.is_control() && c != '\n'),
            "{styled:?}"
        );
        text
    }

    /// Every kind of error that repeats an argument, for values, options and
    /// subcommands.
    #[test]
    fn test_errors_hold_no_control_character_of_an_argument() {
        let option = format!("--{HOSTILE}");
        let option_value = format!("--json={HOSTILE}");
        let near_value = format!("feeds{HOSTILE}");
        for (args, kind) in [
            (&["view", HOSTILE][..], ErrorKind::ValueValidation),
            (&["mark", "read", HOSTILE], ErrorKind::ValueValidation),
            (&["refresh", "--jobs", HOSTILE], ErrorKind::ValueValidation),
            (
                &["import", "x", "--format", HOSTILE],
                ErrorKind::ValueValidation,
            ),
            (&["mark", HOSTILE], ErrorKind::InvalidValue),
            (
                &["folders", "list", "--kind", &near_value],
                ErrorKind::InvalidValue,
            ),
            (&[HOSTILE], ErrorKind::InvalidSubcommand),
            (&["folders", HOSTILE], ErrorKind::InvalidSubcommand),
            (&["help", HOSTILE], ErrorKind::InvalidSubcommand),
            (&[&option], ErrorKind::UnknownArgument),
            (&["view", "f1", &option], ErrorKind::UnknownArgument),
            (&["view", "f1", HOSTILE], ErrorKind::UnknownArgument),
            (&[&option_value], ErrorKind::TooManyValues),
        ] {
            let error = try_parse(args).unwrap_err();
            assert_eq!(error.kind(), kind, "{args:?}");
            assert_eq!(error.exit_code(), 2, "{args:?}");
            let text = printed(&error);
            assert!(text.contains(PRINTABLE), "{args:?}: {text:?}");
        }
    }

    /// The whole message, to see that its own line breaks stay, that an
    /// argument adds none, and that only the tip is left out.
    #[test]
    fn test_a_sanitized_error_keeps_all_but_its_tip() {
        let error = try_parse(&["view", "f1", &format!("--{HOSTILE}")]).unwrap_err();
        assert_eq!(
            printed(&error),
            format!(
                "error: unexpected argument '--{PRINTABLE}' found\n\
                 \nUsage: metro view <FEED_ID>\n\
                 \nFor more information, try '--help'.\n"
            )
        );
    }

    /// The parsers of the values explain the problem, and that must stay.
    #[test]
    fn test_the_reason_for_refusing_a_value_is_kept() {
        for (args, reason) in [
            (&["view", HOSTILE][..], "expected format: f<number>"),
            (&["import", "x", "--format", HOSTILE], "expected opml"),
        ] {
            let text = printed(&try_parse(args).unwrap_err());
            assert!(text.contains(reason), "{args:?}: {text:?}");
        }
    }

    /// Only the message of a parser that quotes the value raw is left out.
    #[test]
    fn test_an_unsafe_reason_is_left_out() {
        fn quote_raw(value: &str) -> Result<String, String> {
            Err(format!("cannot use {value}"))
        }

        let refuse = |value: &str| {
            let error = Command::new("metro")
                .arg(Arg::new("name").value_parser(quote_raw))
                .try_get_matches_from(["metro", value])
                .unwrap_err();
            printed(&sanitize_error(error))
        };

        assert!(refuse("x").contains("invalid value 'x' for '[name]': cannot use x"));
        let text = refuse(HOSTILE);
        assert!(text.contains("invalid value"), "{text:?}");
        assert!(!text.contains("cannot use"), "{text:?}");
    }

    /// Colors, text, stream and exit code are those of `clap`.
    #[test]
    fn test_other_errors_are_unchanged() {
        for args in [
            &["--help"][..],
            &["--version"],
            &["mark", "--help"],
            &["feeds"],
            &["nope"],
            &["folder"],
            &["view"],
            &["view", "12"],
            &["view", "f1", "--nope"],
            &["view", "f1", "--unraed"],
            &["folders", "list", "--kind", "feed"],
            &["refresh", "f1", "--folder", "Tech"],
            &["mark", "read", "e1", "--feed", "f1", "--all"],
        ] {
            let argv = [&["metro"], args].concat();
            let expected = Cli::try_parse_from(&argv).unwrap_err();
            let error = parse(&argv).unwrap_err();
            assert_eq!(error.render(), expected.render(), "{args:?}");
            assert_eq!(error.use_stderr(), expected.use_stderr(), "{args:?}");
            assert_eq!(error.exit_code(), expected.exit_code(), "{args:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_arguments_that_are_not_unicode_are_sanitized_too() {
        for argument in [&b"--\xff\x1b[2J\n"[..], b"\xff\x1b[2J\n", b"-\xff\x1b"] {
            for command in [&["metro"][..], &["metro", "view", "f1"]] {
                let argv = command.iter().map(OsStr::new);
                let error = parse(argv.chain([OsStr::from_bytes(argument)])).unwrap_err();
                assert_eq!(error.exit_code(), 2, "{command:?} {argument:?}");
                printed(&error);
            }
        }
    }
}
