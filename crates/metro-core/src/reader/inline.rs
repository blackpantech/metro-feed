//! The text of one paragraph, title, cell or block of code, with the marks of
//! the elements inside it: `*emphasis*`, `**strong**`, `` `code` ``,
//! `[link][1]`.
//!
//! [`InlineText`] writes a mark only when there is something to show inside it.
//! An icon (`<i class="icon"></i>`) or a link around an image without
//! alternative text therefore leaves nothing, and gets no number. Spaces wait
//! too, so that they end up outside the marks: `<b>one </b>two` gives
//! `**one** two`.
//!
//! An element can hold several paragraphs, such as a link around a title and a
//! summary. Each of them then has its own marks, and the same number.

use std::mem;

use super::wrapping;

/// What the element around a text means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Mark {
    /// `*…*`
    Emphasis,
    /// `**…**`
    Strong,
    /// `` `…` ``
    Code,
    /// `^{…}`
    Superscript,
    /// `[…][1]`, with the absolute address of the link.
    Link(String),
}

/// A mark whose element is not finished.
#[derive(Debug)]
struct OpenMark {
    mark: Mark,
    /// Whether the start of the mark is in the current text.
    written: bool,
    /// The number of a link, or 0 until it has shown something.
    number: usize,
}

/// Builds the texts of a document, one after the other.
#[derive(Debug, Default)]
pub(super) struct InlineText {
    /// The current text. It ends with a character that shows something.
    text: String,
    /// What came after it that shows nothing by itself, such as spaces.
    waiting: String,
    /// The marks around the next character, the outermost first.
    marks: Vec<OpenMark>,
    /// The addresses of the numbered links: the first has the number 1.
    links: Vec<String>,
    /// Whether the text is a block of code. The marks other than those of links
    /// would look like a part of it.
    pub(super) in_code: bool,
}

/// Return `true` for a character that leaves a trace on the screen: neither a
/// space, nor a character without a width.
pub(super) fn shows(character: char) -> bool {
    !character.is_whitespace() && wrapping::columns_of(character) > 0
}

impl InlineText {
    /// Add some text, whose line breaks are kept.
    pub(super) fn push(&mut self, text: &str) {
        let text = text.replace(wrapping::is_reserved, "");
        let (Some(start), Some(last)) = (text.find(shows), text.rfind(shows)) else {
            self.waiting.push_str(&text);
            return;
        };
        // The characters without a width after the last one can be a part of it,
        // such as an accent.
        let end = text[last..]
            .find(char::is_whitespace)
            .map_or(text.len(), |length| last + length);
        self.text.push_str(&mem::take(&mut self.waiting));
        self.text.push_str(&text[..start]);
        self.start_marks();
        self.text.push_str(&text[start..end]);
        self.waiting.push_str(&text[end..]);
    }

    /// End the line. More than one empty line in a row says nothing more.
    pub(super) fn break_line(&mut self) {
        if !self.waiting.ends_with("\n\n") {
            self.waiting.push('\n');
        }
    }

    /// End the line, unless a new one has just started.
    pub(super) fn end_line(&mut self) {
        let last = self.waiting.chars().last().or(self.text.chars().last());
        if last.is_some_and(|last| last != '\n') {
            self.waiting.push('\n');
        }
    }

    /// Start an element. `false` when the same mark is already around it: then
    /// there is nothing to [close](Self::close).
    pub(super) fn open(&mut self, mark: Mark) -> bool {
        if self.marks.iter().any(|open| open.mark == mark) {
            return false;
        }
        // The text after a link inside another one belongs to the outer one
        // again, which needs a new mark.
        if matches!(mark, Mark::Link(_)) {
            for index in 0..self.marks.len() {
                if matches!(self.marks[index].mark, Mark::Link(_)) {
                    self.end_mark(index);
                }
            }
        }
        self.marks.push(OpenMark {
            mark,
            written: false,
            number: 0,
        });
        true
    }

    /// End the last element that was [opened](Self::open).
    pub(super) fn close(&mut self) {
        if let Some(last) = self.marks.len().checked_sub(1) {
            self.end_mark(last);
            self.marks.truncate(last);
        }
    }

    /// Finish the text, and start another one. `None` when it shows nothing.
    pub(super) fn take(&mut self) -> Option<String> {
        for index in (0..self.marks.len()).rev() {
            self.end_mark(index);
        }
        self.waiting.clear();
        Some(mem::take(&mut self.text)).filter(|text| !text.is_empty())
    }

    /// The addresses of the links, in the order of their numbers.
    pub(super) fn into_links(self) -> Vec<String> {
        self.links
    }

    /// Write the start of the marks that do not have it yet.
    fn start_marks(&mut self) {
        let is_link = |open: &OpenMark| matches!(open.mark, Mark::Link(_));
        let innermost = self.marks.iter().rposition(is_link);
        for (index, open) in self.marks.iter_mut().enumerate() {
            let hidden = if is_link(open) {
                Some(index) != innermost
            } else {
                self.in_code
            };
            if open.written || hidden {
                continue;
            }
            open.written = true;
            self.text.push_str(match &open.mark {
                Mark::Emphasis => "*",
                Mark::Strong => "**",
                Mark::Code => "`",
                Mark::Superscript => "^{",
                Mark::Link(address) => {
                    if open.number == 0 {
                        self.links.push(address.clone());
                        open.number = self.links.len();
                    }
                    "["
                }
            });
        }
    }

    /// Write the end of a mark, if its start is in the text.
    fn end_mark(&mut self, index: usize) {
        let open = &mut self.marks[index];
        if !mem::take(&mut open.written) {
            return;
        }
        match open.mark {
            Mark::Emphasis => self.text.push('*'),
            Mark::Strong => self.text.push_str("**"),
            Mark::Code => self.text.push('`'),
            Mark::Superscript => self.text.push('}'),
            Mark::Link(_) => {
                self.text.push_str("][");
                self.text.push_str(&open.number.to_string());
                self.text.push(']');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(address: &str) -> Mark {
        Mark::Link(address.to_string())
    }

    /// A text with `content` inside `mark`.
    fn marked(mark: Mark, content: &str) -> Option<String> {
        let mut inline = InlineText::default();
        inline.open(mark);
        inline.push(content);
        inline.close();
        inline.take()
    }

    #[test]
    fn test_each_element_has_its_mark() {
        for (mark, expected) in [
            (Mark::Emphasis, "*a*"),
            (Mark::Strong, "**a**"),
            (Mark::Code, "`a`"),
            (Mark::Superscript, "^{a}"),
            (link("x:"), "[a][1]"),
        ] {
            assert_eq!(marked(mark, "a").as_deref(), Some(expected));
        }
    }

    #[test]
    fn test_spaces_are_outside_the_marks() {
        let mut inline = InlineText::default();
        inline.push("a");
        inline.open(Mark::Strong);
        inline.push(" b ");
        inline.close();
        inline.push("c ");
        assert_eq!(inline.take().as_deref(), Some("a **b** c"));
        inline.push("d");
        assert_eq!(inline.take().as_deref(), Some("d"));
    }

    #[test]
    fn test_nothing_to_show_leaves_no_mark_and_no_number() {
        for content in ["", " \n", "\u{a0}", "\u{1b}\u{9b}", "\u{200b}\u{200d}"] {
            let mut inline = InlineText::default();
            inline.open(link("x:"));
            inline.push(content);
            inline.close();
            assert_eq!(inline.take(), None, "{content:?}");
            assert!(inline.into_links().is_empty(), "{content:?}");
        }
    }

    #[test]
    fn test_accent_after_its_letter_stays_with_it() {
        assert_eq!(
            marked(Mark::Strong, "e\u{301} ").as_deref(),
            Some("**e\u{301}**")
        );
    }

    #[test]
    fn test_same_mark_is_written_once() {
        let mut inline = InlineText::default();
        assert!(inline.open(Mark::Strong));
        assert!(inline.open(Mark::Emphasis));
        assert!(!inline.open(Mark::Strong));
        inline.push("a");
        assert_eq!(inline.take().as_deref(), Some("***a***"));
    }

    #[test]
    fn test_element_with_several_texts_marks_each_of_them() {
        let mut inline = InlineText::default();
        inline.open(link("x:"));
        inline.open(Mark::Strong);
        inline.push("a");
        assert_eq!(inline.take().as_deref(), Some("[**a**][1]"));
        assert_eq!(inline.take(), None);
        inline.push("b");
        assert_eq!(inline.take().as_deref(), Some("[**b**][1]"));
        assert_eq!(inline.into_links(), ["x:"]);
    }

    #[test]
    fn test_link_inside_another_one_has_its_own_mark() {
        let mut inline = InlineText::default();
        inline.open(link("x:"));
        inline.push("a ");
        inline.open(link("y:"));
        inline.push("b");
        inline.close();
        inline.push(" c");
        inline.close();
        assert_eq!(inline.take().as_deref(), Some("[a][1] [b][2] [c][1]"));
        assert_eq!(inline.into_links(), ["x:", "y:"]);
    }

    #[test]
    fn test_code_only_has_the_marks_of_links() {
        let mut inline = InlineText {
            in_code: true,
            ..InlineText::default()
        };
        inline.open(Mark::Strong);
        inline.open(link("x:"));
        inline.push("a");
        assert_eq!(inline.take().as_deref(), Some("[a][1]"));
    }

    #[test]
    fn test_empty_lines_in_a_row_are_one() {
        let mut inline = InlineText::default();
        inline.push("a");
        for _ in 0..5 {
            inline.break_line();
        }
        inline.push("b");
        assert_eq!(inline.take().as_deref(), Some("a\n\nb"));
    }

    #[test]
    fn test_line_is_only_ended_once() {
        let mut inline = InlineText::default();
        inline.end_line();
        inline.push("a");
        inline.end_line();
        inline.end_line();
        inline.push("b\n");
        inline.end_line();
        inline.push("c");
        assert_eq!(inline.take().as_deref(), Some("a\nb\nc"));
    }

    /// They would be taken for a stand-in once the text is laid out.
    #[test]
    fn test_reserved_characters_are_removed() {
        let mut inline = InlineText::default();
        inline.push("a\u{fdd0}\u{fdd1}b");
        assert_eq!(inline.take().as_deref(), Some("ab"));
    }
}
