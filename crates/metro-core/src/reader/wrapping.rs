//! Where a line can be broken, and the pieces of text that must stay whole.
//!
//! `html2text` breaks lines at spaces. A word wider than the line, or a line of
//! code, is cut anywhere: a long address could no longer be copied, and the code
//! would be wrong. It also takes a sentence in Chinese or Japanese, which has no
//! spaces, for one long word. Two things are therefore done to the text it is
//! given:
//!
//! - [`mark_breaks`] adds the places where a line can be broken between wide
//!   characters.
//! - [`KeptPieces`] replaces each piece that must not be cut by a stand-in that
//!   fits, and puts the piece back in the finished text.
//!
//! Thai and a few other languages have neither spaces between words nor wide
//! characters. A phrase of theirs that is wider than the line is kept whole.

use std::{collections::VecDeque, iter};

use unicode_width::UnicodeWidthChar;

use super::document;
use crate::MetroError;

/// The first character of a stand-in.
///
/// Unicode reserves both characters of a stand-in for the inside of a program:
/// no text is supposed to hold them. [`is_reserved`] tells which characters to
/// remove from a text before it can hold stand-ins.
const STAND_IN: char = '\u{fdd0}';

/// The other characters of a stand-in, which only take room.
const FILLER: char = '\u{fdd1}';

/// A place where a line can be broken, without a space. `html2text` removes it.
pub(super) const BREAK: &str = "\u{200b}";

/// Joins the emoji around it into one.
const JOINER: char = '\u{200d}';

/// The punctuation that stays on the line of the character after it.
const OPENING: &[char] = &['(', '[', '*', '`', '“', '（', '「', '『', '《', '【'];

/// The punctuation that stays on the line of the character before it.
const CLOSING: &[char] = &[
    ')', ']', '*', '`', '”', '.', ',', ':', ';', '!', '?', '）', '」', '』', '》', '】', '、',
    '。', '，', '．', '：', '；', '！', '？',
];

/// Return `true` for the characters that make the stand-ins.
pub(super) fn is_reserved(character: char) -> bool {
    matches!(character, STAND_IN | FILLER)
}

/// How many columns a character takes.
pub(super) fn columns_of(character: char) -> usize {
    character.width().unwrap_or(0)
}

/// Return `true` when a line can be broken at this character.
fn is_break(character: char) -> bool {
    character == '\u{200b}' || (character.is_whitespace() && character != '\u{a0}')
}

/// Mark the places where a line can be broken between wide characters: around
/// each of them, except next to some punctuation, and inside an emoji made of
/// several.
///
/// The variation selectors are removed. They choose between the two pictures of
/// a character such as U+2764, a heart, one of which is wider. `html2text`
/// counts their columns in two ways that disagree, and then stops wrapping the
/// paragraph.
pub(super) fn mark_breaks(text: &str) -> String {
    let mut marked = String::with_capacity(text.len());
    let mut after_wide = false;
    for character in text.chars() {
        let columns = columns_of(character);
        match character {
            '\u{fe00}'..='\u{fe0f}' => continue,
            // The colour of the skin, after an emoji.
            '\u{1f3fb}'..='\u{1f3ff}' => {}
            _ if columns > 0 => {
                if (after_wide || columns > 1)
                    && !CLOSING.contains(&character)
                    && !marked.ends_with(OPENING)
                    && !marked.ends_with(JOINER)
                {
                    marked.push_str(BREAK);
                }
                after_wide = columns > 1;
            }
            _ => {}
        }
        marked.push(character);
    }
    marked
}

/// The width of the widest piece of a marked text that cannot be broken.
pub(super) fn widest_piece(marked: &str) -> usize {
    marked.split(is_break).map(width).max().unwrap_or(0)
}

/// The width of a text, as `html2text` counts it to find where a line ends.
fn width(text: &str) -> usize {
    text.chars().map(columns_of).sum()
}

/// The pieces of text that `html2text` did not see, in the order of the text.
#[derive(Debug, Default)]
pub(super) struct KeptPieces {
    pieces: VecDeque<String>,
    /// How many bytes were repeated so far before the lines of the pieces.
    repeated: usize,
}

impl KeptPieces {
    /// Keep a piece, and give the stand-in to lay out instead, `columns` wide.
    pub(super) fn keep(&mut self, piece: &str, columns: usize) -> String {
        self.pieces.push_back(piece.to_string());
        iter::once(STAND_IN)
            .chain(iter::repeat_n(FILLER, columns.saturating_sub(1)))
            .collect()
    }

    /// Keep lines that are already laid out, such as those of a block of code.
    ///
    /// The second stand-in is for all the lines after the first one. A line for
    /// each of them would take gigabytes in a long block. The first line has its
    /// own, since it can start with the `*` of a list.
    pub(super) fn keep_lines(&mut self, lines: &str) -> Vec<String> {
        let (first, others) = lines.split_once('\n').unzip();
        iter::once(first.unwrap_or(lines))
            .chain(others)
            .map(|piece| self.keep(piece, 1))
            .collect()
    }

    /// Keep the pieces of a marked text that are wider than a line of `columns`.
    /// Each stand-in fills a line, so the piece is on a line of its own.
    pub(super) fn keep_wide(&mut self, marked: &str, columns: usize) -> String {
        let mut text = String::with_capacity(marked.len());
        for part in marked.split_inclusive(is_break) {
            let piece = part.trim_end_matches(is_break);
            if width(piece) > columns {
                text.push_str(&self.keep(piece, columns));
                text.push_str(&part[piece.len()..]);
            } else {
                text.push_str(part);
            }
        }
        text
    }

    /// Put the pieces back in the next `line` of the finished text. When one of
    /// them has several lines, what is before it (`> ` in a quote) is repeated.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] once more was repeated than
    /// `document::check_added_text` allows. A page can hold millions of short
    /// lines of code, after nested lists whose numbers take a hundred columns.
    pub(super) fn put_back(&mut self, line: &str) -> Result<String, MetroError> {
        let mut whole = String::with_capacity(line.len());
        for character in line.chars() {
            match character {
                STAND_IN => {
                    let piece = self.pieces.pop_front().unwrap_or_default();
                    let added = piece.matches('\n').count().saturating_mul(whole.len());
                    self.repeated = self.repeated.saturating_add(added);
                    document::check_added_text("indented lines", self.repeated)?;
                    let next_line = format!("\n{whole}");
                    whole.push_str(&piece.replace('\n', &next_line));
                }
                FILLER => {}
                _ => whole.push(character),
            }
        }
        Ok(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marked text, with `|` where it can be broken.
    fn breaks(text: &str) -> String {
        mark_breaks(text).replace(BREAK, "|")
    }

    #[test]
    fn test_lines_can_be_broken_around_wide_characters() {
        assert_eq!(breaks("京都の tram 3番"), "|京|都|の| tram 3|番");
        assert_eq!(breaks("été au lait"), "été au lait");
    }

    #[test]
    fn test_punctuation_stays_with_its_text() {
        assert_eq!(breaks("[京都][1]、「夏」。"), "[京|都][1]、|「夏」。");
        assert_eq!(breaks("**夏** (冬)"), "**夏** (冬)");
    }

    #[test]
    fn test_emoji_made_of_several_are_not_broken() {
        assert_eq!(
            breaks("a👨\u{200d}👩\u{200d}👧b"),
            "a|👨\u{200d}👩\u{200d}👧|b"
        );
        assert_eq!(breaks("👍🏽👍"), "|👍🏽|👍");
    }

    #[test]
    fn test_variation_selectors_are_removed() {
        assert_eq!(mark_breaks("\u{2764}\u{fe0f}!"), "\u{2764}!");
    }

    #[test]
    fn test_widest_piece_ignores_the_places_to_break() {
        assert_eq!(widest_piece(""), 0);
        assert_eq!(widest_piece("a tram\u{a0}line to"), 9);
        assert_eq!(widest_piece(&mark_breaks("京都の夏")), 2);
    }

    #[test]
    fn test_wide_pieces_come_back_whole() {
        let mut kept = KeptPieces::default();
        let text = kept.keep_wide("see abcdef, or ghijkl.", 5);

        assert_eq!(width(&text), "see ".len() + 5 + " or ".len() + 5);
        assert!(!text.contains("abcdef") && !text.contains("ghijkl"));
        assert_eq!(kept.put_back(&text).unwrap(), "see abcdef, or ghijkl.");
    }

    #[test]
    fn test_piece_as_wide_as_the_line_is_not_kept() {
        let mut kept = KeptPieces::default();
        assert_eq!(kept.keep_wide("abcde fg", 5), "abcde fg");
    }

    #[test]
    fn test_kept_lines_repeat_what_is_before_the_second_one() {
        let mut kept = KeptPieces::default();
        let stand_ins = kept.keep_lines("a\n  b\n\nc");

        assert_eq!(stand_ins.len(), 2);
        assert_eq!(
            kept.put_back(&format!("* {}", stand_ins[0])).unwrap(),
            "* a"
        );
        assert_eq!(
            kept.put_back(&format!("> {}", stand_ins[1])).unwrap(),
            ">   b\n> \n> c"
        );
        assert_eq!(kept.keep_lines("one").len(), 1);
    }

    /// A stand-in cut in two gives its piece once.
    #[test]
    fn test_cut_stand_in_gives_its_piece_once() {
        let mut kept = KeptPieces::default();
        let stand_in = kept.keep("abcdef", 4);
        let (start, end) = stand_in.split_at(2 * STAND_IN.len_utf8());

        assert_eq!(kept.put_back(start).unwrap(), "abcdef");
        assert_eq!(kept.put_back(end).unwrap(), "");
    }
}
