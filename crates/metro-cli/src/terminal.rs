//! The number of columns of the text that `metro read` prints. Nothing else in
//! the CLI depends on the size of the terminal.
//!
//! - `--width <n>` decides, from [`MIN_WIDTH`] columns up.
//! - Without it, the text is as wide as the terminal, up to [`MAX_WIDTH`]
//!   columns: longer lines are hard to read.
//! - When stdout is not a terminal, or does not tell its size, the text is
//!   [`DEFAULT_WIDTH`] columns wide, whatever the size of the terminal that
//!   stderr or stdin may still be.
//!
//! A terminal narrower than [`MIN_WIDTH`] is no error, since nobody asked for
//! that width: the text gets the minimum, and the terminal wraps it.

use std::io;

use metro_core::MetroError;
use terminal_size::Width;

/// The smallest width of a text, in columns. The layout needs as much next to
/// the marks of quotes and lists.
const MIN_WIDTH: usize = 20;

/// The largest width of a text whose width was not asked for.
const MAX_WIDTH: usize = 100;

/// The width of a text that is not printed to a terminal.
const DEFAULT_WIDTH: usize = 80;

/// Check the value of `--width`, if it was given.
///
/// # Errors
///
/// [`MetroError::Usage`] for a width below [`MIN_WIDTH`].
pub fn check_width(width: Option<usize>) -> Result<(), MetroError> {
    match width {
        Some(width) if width < MIN_WIDTH => Err(MetroError::Usage(format!(
            "invalid width {width}: a text has at least {MIN_WIDTH} columns"
        ))),
        _ => Ok(()),
    }
}

/// The width to give to a text: the one asked for, else the one that suits
/// stdout.
#[must_use]
pub fn text_width(asked: Option<usize>) -> usize {
    asked.unwrap_or_else(|| {
        let size = terminal_size::terminal_size_of(io::stdout());
        fitting_width(size.map(|(Width(columns), _)| columns))
    })
}

/// The width that suits a terminal of so many columns, or no terminal.
fn fitting_width(columns: Option<u16>) -> usize {
    columns.map_or(DEFAULT_WIDTH, |columns| {
        usize::from(columns).clamp(MIN_WIDTH, MAX_WIDTH)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_text_fits_the_terminal_up_to_100_columns() {
        for (columns, width) in [
            (Some(60), 60),
            (Some(100), 100),
            (Some(101), 100),
            (Some(u16::MAX), 100),
            // Too narrow for the layout, but not an error.
            (Some(20), 20),
            (Some(19), 20),
            (Some(1), 20),
            // Piped.
            (None, 80),
        ] {
            assert_eq!(fitting_width(columns), width, "{columns:?}");
        }
    }

    #[test]
    fn test_the_width_asked_for_is_not_capped() {
        for width in [20, 60, 250] {
            assert_eq!(text_width(Some(width)), width);
        }
    }

    #[test]
    fn test_widths_below_20_are_usage_errors() {
        for width in [0, 10, 19] {
            let error = check_width(Some(width)).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{width}: {error:?}");
            assert!(error.to_string().contains("at least 20"), "{error}");
        }
        for width in [None, Some(20), Some(250)] {
            assert!(check_width(width).is_ok(), "{width:?}");
        }
    }
}
