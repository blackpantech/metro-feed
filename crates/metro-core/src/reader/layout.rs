//! Laying out a tree in lines, with `html2text`.

use std::panic::{self, AssertUnwindSafe};

use html2text::{RcDom, config, render::PlainDecorator};

use crate::MetroError;

/// How many columns the prefixes of quotes, lists and titles always leave for
/// the text.
///
/// The prefixes are repeated on every line. Without this, those of a few nested
/// lists could take a whole line and leave one column for the text, which would
/// turn a page of 10 MiB into gigabytes. Such lines are wider than asked
/// instead.
pub(super) const MIN_COLUMNS: usize = 20;

/// Lay out a tree in lines of `width` columns, or of one column when it is 0.
///
/// No text gets less than `min_columns`, or than its own width if it is shorter.
/// After prefixes that leave less, its lines are wider than `width`. When the
/// columns of a table do not fit in the line, its cells are drawn one below the
/// other.
///
/// # Errors
///
/// [`MetroError::Generic`] when `html2text` fails. That includes a panic, which
/// must not end the program because of a table that it does not expect.
pub(super) fn lay_out(
    tree: &RcDom,
    width: usize,
    min_columns: usize,
) -> Result<String, MetroError> {
    let config = config::with_decorator(PlainDecorator::new())
        // A line that is too narrow for the text is not an error.
        .allow_width_overflow()
        .min_wrap_width(min_columns.max(1));
    without_panic(|| {
        let tree = config.dom_to_render_tree(tree)?;
        config.render_to_string(tree, width.max(1))
    })
}

/// Run a layout, and turn its failure or its panic into an error.
fn without_panic(
    layout: impl FnOnce() -> Result<String, html2text::Error>,
) -> Result<String, MetroError> {
    // `html2text` only reads the tree, so a panic leaves nothing half changed.
    panic::catch_unwind(AssertUnwindSafe(layout))
        .map_err(|_| "unexpected content".to_string())
        .and_then(|result| result.map_err(|error| error.to_string()))
        .map_err(|problem| MetroError::Generic(format!("cannot lay out the text: {problem}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_failure_and_panic_are_errors() {
        for result in [
            without_panic(|| Err(html2text::Error::TooNarrow)),
            without_panic(|| panic!("the panic of this test is expected")),
        ] {
            let error = result.unwrap_err();
            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.starts_with("cannot lay out the text: ")),
                "{error:?}"
            );
        }
    }
}
