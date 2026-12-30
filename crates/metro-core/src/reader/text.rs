//! Making rendered text safe to print.
//!
//! A terminal obeys the control characters it receives: a page could move the
//! cursor, change the title of the window or fill the clipboard. The text of a
//! page can hold them as they are, or as a character reference (`&#27;`) that
//! only becomes one in the parser. They are therefore removed last, from the
//! text as it will be printed.
//!
//! This is not the rule for a text of one line, in a table or a message: there,
//! a line break is a control character like the others.

/// What a tab becomes. The next tab stop is not computed: it would depend on
/// what a frontend prints in front of the line.
const TAB: &str = "    ";

/// Append `line` to `text`, with its tabs as spaces and without any other
/// control character, line breaks included.
pub(super) fn push_safe(text: &mut String, line: &str) {
    for character in line.chars() {
        match character {
            '\t' => text.push_str(TAB),
            _ if character.is_control() => {}
            _ => text.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tabs_become_spaces_and_other_controls_are_removed() {
        let mut text = String::from("a\n");
        push_safe(&mut text, "\tb\u{1b}[2J\u{9b}\u{7f}\0\r\nc é 日本");
        assert_eq!(text, "a\n    b[2Jc é 日本");
    }

    #[test]
    fn test_no_control_character_is_left() {
        let controls: String = ('\0'..='\u{9f}').filter(|c| c.is_control()).collect();
        let mut text = String::new();
        push_safe(&mut text, &controls);
        assert_eq!(text, TAB);
    }
}
