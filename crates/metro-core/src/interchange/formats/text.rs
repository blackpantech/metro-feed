//! Text handling shared by the format parsers: decoding the bytes of a file,
//! and quoting the file in messages. No I/O.
//!
//! Errors carry no message here, as each parser words its own.

use std::str;

/// UTF-8 encoding of the byte order mark some programs start files with.
pub(super) const UTF8_BOM: &str = "\u{feff}";

/// Decode a file as UTF-8, without its leading byte order mark if it has one.
///
/// Decoding is never lossy: a file in another encoding is refused rather than
/// imported with garbled titles. Offsets in the returned text are behind those
/// in the file by the length of the mark, `bytes.len() - text.len()`.
///
/// # Errors
///
/// Returns the offset in `bytes` of the first byte that is not valid UTF-8.
pub(super) fn decode_utf8(bytes: &[u8]) -> Result<&str, usize> {
    let text = str::from_utf8(bytes).map_err(|error| error.valid_up_to())?;
    Ok(text.strip_prefix(UTF8_BOM).unwrap_or(text))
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
    fn test_decoding_strips_one_leading_byte_order_mark() {
        assert_eq!(decode_utf8(b""), Ok(""));
        assert_eq!(decode_utf8("Café".as_bytes()), Ok("Café"));
        assert_eq!(decode_utf8(b"\xEF\xBB\xBF"), Ok(""));
        assert_eq!(decode_utf8(b"\xEF\xBB\xBFa"), Ok("a"));
        assert_eq!(
            decode_utf8("\u{feff}\u{feff}a\u{feff}".as_bytes()),
            Ok("\u{feff}a\u{feff}")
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
    fn test_only_control_characters_are_escaped() {
        assert_eq!(
            escape_controls("\u{1b}[2J\u{9b}\0\r\n\t\u{7f}"),
            r"\u{1b}[2J\u{9b}\u{0}\r\n\t\u{7f}"
        );
        let harmless = r#"Café "news" \ 'été' 日本 🚇"#;
        assert_eq!(escape_controls(harmless), harmless);
    }
}
