//! HTML shared by the tests of the reader, and the small stack they run on.

use std::thread::Builder as ThreadBuilder;

/// A paragraph long enough to count as an article on its own.
pub(super) const PARAGRAPH: &str = "<p>The first tram of the day leaves at \
    five, almost empty, and the driver knows everybody by name. Later the \
    seats fill up, the names get lost, and the city starts to look like all \
    the others, with its noise, its rain and its queues. By midnight the same \
    driver takes the same people home, and the names come back, one after the \
    other, between two stops that nobody ever uses. That is the whole line, \
    and most of what there is to know about the town. The rest is told by the \
    timetable, which has not changed in thirty years, and by the old map on \
    the wall of the depot, where somebody drew the sea on the wrong side.</p>";

/// `count` elements inside one another, written as `open` (one tag, or several)
/// and never closed, around `content`.
pub(super) fn nested(open: &str, count: usize, content: &str) -> String {
    format!("{}{content}", open.repeat(count))
}

/// `elements` formatting elements that a paragraph leaves open, so that each of
/// the `paragraphs` after it holds a copy of all of them.
///
/// Each element has its own attribute: the parser copies at most three of those
/// that are the same.
pub(super) fn unclosed(elements: usize, paragraphs: usize) -> String {
    let open: Vec<String> = (0..elements).map(|id| format!("<b id={id}>")).collect();
    format!("<p>{}</p>{}", open.concat(), "<p>x</p>".repeat(paragraphs))
}

/// `count` attributes with short names, each one different, for a tag.
pub(super) fn attributes(count: usize) -> String {
    let attributes: Vec<String> = (0..count).map(|id| format!("a{id} ")).collect();
    attributes.concat()
}

/// A formatting element with these `attributes`, which a paragraph leaves open,
/// so that each of the `paragraphs` after it holds a copy of them.
pub(super) fn unclosed_tag(attributes: &str, paragraphs: usize) -> String {
    format!("<p><b {attributes}>x</p>{}", "<p>x</p>".repeat(paragraphs))
}

/// Run `test` on a stack of 1 MiB, that of the main thread on Windows, which is
/// the smallest one Metro runs on.
///
/// A stack overflow aborts the whole test process.
pub(super) fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    ThreadBuilder::new()
        .stack_size(1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}
