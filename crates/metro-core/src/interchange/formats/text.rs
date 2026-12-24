//! Text handling shared by the format parsers: decoding the bytes of a file,
//! and quoting the file in messages. Also the rule on blank folder names, which
//! the OPML writer and the import engine have to agree on. No I/O.
//!
//! Errors carry no message here, as each parser words its own.

use std::str;

/// The byte order mark some programs start files with.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// Remove the byte order marks that `text` starts with.
///
/// There can be several, when each program that rewrote the file added its own.
/// Detection and every parser go through this, so that a detected file is not
/// refused for its marks.
pub(in crate::interchange) fn strip_byte_order_marks(text: &str) -> &str {
    text.trim_start_matches(BYTE_ORDER_MARK)
}

/// Decode a file as UTF-8, without its leading byte order marks.
///
/// Decoding is never lossy: a file in another encoding is refused rather than
/// imported with garbled titles. Offsets in the returned text are behind those
/// in the file by the length of the marks, `bytes.len() - text.len()`.
///
/// # Errors
///
/// Returns the offset in `bytes` of the first byte that is not valid UTF-8.
pub(super) fn decode_utf8(bytes: &[u8]) -> Result<&str, usize> {
    let text = str::from_utf8(bytes).map_err(|error| error.valid_up_to())?;
    Ok(strip_byte_order_marks(text))
}

/// Whether a file starts with a UTF-16 byte order mark, in either byte order.
///
/// Windows programs write such files, among them the `>` of Windows PowerShell.
/// No UTF-8 text starts this way, as neither byte is ever valid in UTF-8.
pub(in crate::interchange) fn is_utf16(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF")
}

/// What is wrong with a file that [`decode_utf8`] refuses, for a message. Names
/// the encoding of the file when it is known.
pub(in crate::interchange) fn encoding_problem(bytes: &[u8]) -> &'static str {
    if is_utf16(bytes) {
        "the text is UTF-16, not UTF-8, the only supported encoding; save the file as UTF-8"
    } else {
        "the text is not UTF-8, the only supported encoding"
    }
}

/// Whether the name of a folder has nothing visible in it: it is empty, or
/// holds only spaces and control characters.
///
/// The import engine replaces control characters by spaces, so it reads such a
/// name as no folder at all. The OPML writer writes another name instead, or
/// the feeds would come back in the default folder. The store is less strict
/// (`folders::trimmed_name`): it accepts a name made of control characters, so
/// such folders can exist.
pub(in crate::interchange) fn is_blank_name(name: &str) -> bool {
    name.chars().all(|c| c.is_whitespace() || c.is_control())
}

/// Escape the control characters of a text (`\u{1b}`), and nothing else.
///
/// Messages that quote a file go through this, so that the file cannot drive
/// the terminal they are printed on.
pub(super) fn escape_controls(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decoding_strips_leading_byte_order_marks() {
        assert_eq!(decode_utf8(b""), Ok(""));
        assert_eq!(decode_utf8("Café".as_bytes()), Ok("Café"));
        assert_eq!(decode_utf8(b"\xEF\xBB\xBF"), Ok(""));
        assert_eq!(decode_utf8(b"\xEF\xBB\xBFa"), Ok("a"));
        assert_eq!(
            decode_utf8("\u{feff}\u{feff}a\u{feff}".as_bytes()),
            Ok("a\u{feff}")
        );
    }

    #[test]
    fn test_invalid_utf8_is_located_from_the_start_of_the_file() {
        assert_eq!(decode_utf8(b"Caf\xE9"), Err(3));
        assert_eq!(decode_utf8(b"\xEF\xBB\xBFCaf\xE9"), Err(6));
        // A UTF-16 byte order mark, then a truncated UTF-8 one.
        assert_eq!(decode_utf8(b"\xFF\xFEa\0"), Err(0));
        assert_eq!(decode_utf8(b"\xEF\xBB"), Err(0));
    }

    #[test]
    fn test_encoding_problem_names_utf16_only_when_marked() {
        for bytes in [&b"\xFF\xFE<\0"[..], b"\xFE\xFF\0<", b"\xFF\xFE"] {
            assert!(encoding_problem(bytes).contains("UTF-16"), "{bytes:?}");
        }
        for bytes in [&b""[..], b"\xFF", b"\xEF\xBB\xBF\xFF\xFE", b"Caf\xE9"] {
            assert!(!encoding_problem(bytes).contains("UTF-16"), "{bytes:?}");
        }
    }

    #[test]
    fn test_only_control_characters_are_escaped() {
        assert_eq!(
            escape_controls("\u{1b}[2J\u{9b}\0\r\n\t\u{7f}"),
            r"\u{1b}[2J\u{9b}\u{0}\r\n\t\u{7f}"
        );
        let harmless = r#"Café "news" \ 'été' 日本 🚇"#;
        assert_eq!(escape_controls(harmless), harmless);
    }
}
