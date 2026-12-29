//! Decoding of the bytes of a web page into text.
//!
//! The encoding is the first one that these sources give:
//!
//! 1. the byte order mark;
//! 2. the `charset` of the `Content-Type` header;
//! 3. the page itself, in `<meta charset>` or `<meta http-equiv>`, within its
//!    first 1,024 bytes;
//! 4. the XML declaration (`<?xml version="1.0" encoding="…"?>`) that starts
//!    the page, within the same bytes: some old XHTML pages name their encoding
//!    only there;
//! 5. UTF-8, when the whole page is valid UTF-8;
//! 6. windows-1252, the usual encoding of old pages that declare nothing.
//!
//! This is a small part of the algorithm of the HTML standard: the encoding is
//! never guessed from the language of the text.
//!
//! A source that names an unusable encoding is ignored, and the next one
//! decides. That is the case of a name that the Encoding Standard does not
//! know, and of the few names that it maps to its "replacement" encoding, which
//! would turn the whole page into one replacement character. The standard does
//! that because a script could hide in text read with the wrong encoding, but
//! Metro runs no script.
//!
//! UTF-16 declared by the page itself is ignored too: the declaration is read
//! as ASCII, which would be impossible if it were true.

use std::borrow::Cow;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use quick_xml::{events::Event, reader::Reader};
use scraper::{Html, node::Element};

use crate::html;

/// How much of a page is searched for the encoding it declares, as in the HTML
/// standard. A declaration that is not complete by then is ignored.
const DECLARATION_BYTES: usize = 1024;

/// The text of a page, from its `body` and the value of its `Content-Type`
/// header, if any.
///
/// This never fails: a malformed sequence becomes a replacement character
/// (`U+FFFD`). The byte order mark is not part of the text.
#[cfg_attr(not(test), expect(dead_code, reason = "used once pages are fetched"))]
pub(crate) fn decode_page<'a>(body: &'a [u8], content_type: Option<&str>) -> Cow<'a, str> {
    let encoding = content_type
        .and_then(content_type_encoding)
        .or_else(|| declared_encoding(body))
        .unwrap_or_else(|| undeclared_encoding(body));
    // `decode` looks for a byte order mark first, and prefers it to `encoding`.
    let (text, _, _) = encoding.decode(body);
    text
}

/// The encoding that a page declares in its first bytes: the first usable one
/// of its `<meta>` elements, else the one of its XML declaration.
fn declared_encoding(body: &[u8]) -> Option<&'static Encoding> {
    let start = &body[..body.len().min(DECLARATION_BYTES)];
    // Only the ASCII characters matter here, and they are kept.
    let start = String::from_utf8_lossy(start);
    html::elements(&Html::parse_document(&start))
        .filter(|element| element.name() == "meta")
        .filter_map(meta_encoding)
        .chain(xml_encoding(&start))
        .find(|encoding| *encoding != UTF_16LE && *encoding != UTF_16BE)
}

/// The encoding declared by a `<meta>` element.
fn meta_encoding(meta: &Element) -> Option<&'static Encoding> {
    if let Some(name) = meta.attr("charset") {
        return usable_encoding(name);
    }
    meta.attr("http-equiv")
        .filter(|name| name.eq_ignore_ascii_case("content-type"))
        .and_then(|_| meta.attr("content"))
        .and_then(content_type_encoding)
}

/// The encoding named by the XML declaration, which is one only at the very
/// start of the page.
///
/// The HTML parser cannot tell it from a comment, so the XML one reads it.
fn xml_encoding(start: &str) -> Option<&'static Encoding> {
    let Ok(Event::Decl(declaration)) = Reader::from_str(start).read_event() else {
        return None;
    };
    usable_encoding(&declaration.encoding()?.ok()?)
}

/// The encoding named by the `charset` of a content type, which comes from the
/// header or from a `<meta http-equiv>`.
///
/// `charset` is searched anywhere in the value, as the HTML standard does for
/// `<meta>`, since pages often forget the `;` before it.
fn content_type_encoding(value: &str) -> Option<&'static Encoding> {
    let value = value.to_ascii_lowercase();
    let name = value
        .split("charset")
        .skip(1)
        .find_map(|rest| rest.trim_ascii_start().strip_prefix('='))?
        .trim_ascii_start()
        .trim_start_matches(['"', '\'']);
    let end = name
        .find(|c: char| c.is_ascii_whitespace() || matches!(c, ';' | '"' | '\''))
        .unwrap_or(name.len());
    usable_encoding(&name[..end])
}

/// The encoding called `name`, unless it is unknown or the "replacement" one.
fn usable_encoding(name: &str) -> Option<&'static Encoding> {
    Encoding::for_label_no_replacement(name.as_bytes())
}

/// The encoding of a page that names none.
fn undeclared_encoding(body: &[u8]) -> &'static Encoding {
    if str::from_utf8(body).is_ok() {
        UTF_8
    } else {
        WINDOWS_1252
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "日本語" in `Shift_JIS`, which is not valid UTF-8 and which windows-1252
    /// reads as other characters.
    const JAPANESE: &[u8] = b"\x93\xFA\x96\x7B\x8C\xEA";

    /// The bytes of a page: `start`, then "日本語" in `Shift_JIS`.
    fn japanese_page(start: &str) -> Vec<u8> {
        [start.as_bytes(), JAPANESE].concat()
    }

    #[test]
    fn test_byte_order_mark_wins_and_is_removed() {
        for body in [
            b"\xEF\xBB\xBF\xC3\xA9".as_slice(),
            b"\xFF\xFE\xE9\x00",
            b"\xFE\xFF\x00\xE9",
        ] {
            let text = decode_page(body, Some("text/html; charset=shift_jis"));
            assert_eq!(text, "é", "{body:?}");
        }
    }

    /// The page declares another encoding, so that only the header gives these
    /// texts. The second page is also valid UTF-8.
    #[test]
    fn test_header_wins_over_the_page() {
        let meta = "<meta charset=\"shift_jis\">";
        for (bytes, expected) in [(b"\xE9".as_slice(), "é"), (b"\xC3\xA9", "Ã©")] {
            let page = [meta.as_bytes(), bytes].concat();
            let text = decode_page(&page, Some("text/html; charset=iso-8859-1"));
            assert_eq!(text, format!("{meta}{expected}"));
        }
    }

    #[test]
    fn test_header_may_name_utf_16() {
        for (charset, body) in [("utf-16le", b"\xE9\x00"), ("utf-16be", b"\x00\xE9")] {
            let content_type = format!("text/html; charset={charset}");
            assert_eq!(decode_page(body, Some(&content_type)), "é", "{charset}");
        }
    }

    #[test]
    fn test_ways_to_write_the_charset_of_a_content_type() {
        for content_type in [
            "text/html;charset=shift_jis",
            "Text/HTML; Charset=Shift_JIS",
            "text/html; charset=\"shift_jis\"",
            "text/html; charset='shift_jis'",
            "text/html; charset = shift_jis ; boundary=x",
            "text/html; charset=shift_jis; boundary=x",
            "text/html; charset=shift_jis boundary=x",
            "text/html charset=shift_jis",
            "text/html; charset; charset=shift_jis",
        ] {
            let text = decode_page(JAPANESE, Some(content_type));
            assert_eq!(text, "日本語", "{content_type}");
        }
    }

    #[test]
    fn test_content_type_without_a_charset() {
        for content_type in ["", "text/html", "text/html; charset", "text/html; charset="] {
            let page = japanese_page("<meta charset=\"shift_jis\">");
            let text = decode_page(&page, Some(content_type));
            assert!(text.ends_with("日本語"), "{content_type:?}: {text}");
        }
    }

    #[test]
    fn test_encoding_declared_in_the_page() {
        for start in [
            "<meta charset=\"shift_jis\">",
            "<!DOCTYPE html><html><head><title>t</title><META CHARSET=Shift_JIS>",
            "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=shift_jis\">",
            "<meta content='text/html; charset=shift_jis' http-equiv=content-type>",
        ] {
            let page = japanese_page(start);
            assert_eq!(
                decode_page(&page, None),
                format!("{start}日本語"),
                "{start}"
            );
        }
    }

    #[test]
    fn test_encoding_in_the_xml_declaration() {
        for start in [
            "<?xml version=\"1.0\" encoding=\"Shift_JIS\"?><!DOCTYPE html><html><body>",
            "<?xml version='1.0' encoding='shift_jis' standalone='yes'?>\n<html><body>",
            // The `<meta>` names no usable encoding.
            "<?xml version=\"1.0\" encoding=\"shift_jis\"?><meta charset=\"klingon\">",
            "<?xml version=\"1.0\" encoding=\"shift_jis\"?><meta charset=\"utf-16\">",
        ] {
            let page = japanese_page(start);
            assert_eq!(
                decode_page(&page, None),
                format!("{start}日本語"),
                "{start}"
            );
        }
    }

    #[test]
    fn test_meta_wins_over_the_xml_declaration() {
        let start = "<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><meta charset=\"shift_jis\">";
        assert_eq!(
            decode_page(&japanese_page(start), None),
            format!("{start}日本語")
        );
    }

    /// `iso-2022-kr` is one of the names of the "replacement" encoding.
    #[test]
    fn test_unusable_name_in_the_xml_declaration_is_ignored() {
        for name in [
            "klingon",
            "iso-2022-kr",
            "",
            "utf-16",
            "utf-16le",
            "utf-16be",
        ] {
            let start = format!("<?xml version=\"1.0\" encoding=\"{name}\"?>");

            let page = format!("{start}é");
            assert_eq!(decode_page(page.as_bytes(), None), page);

            let page = [start.as_bytes(), b"\xE9"].concat();
            assert_eq!(decode_page(&page, None), format!("{start}é"));
        }
    }

    #[test]
    fn test_text_that_is_not_a_declaration() {
        for start in [
            "<!-- <meta charset=\"shift_jis\"> -->",
            "<title><meta charset=\"shift_jis\"></title>",
            "<meta name=\"description\" content=\"text/html; charset=shift_jis\">",
            "<meta http-equiv=\"refresh\" content=\"0; charset=shift_jis\">",
            "<p charset=\"shift_jis\">",
            "<?xml version=\"1.0\"?>",
            "<?xml version=\"1.0\" encoding=shift_jis?>",
            "<?xml-stylesheet encoding=\"shift_jis\"?>",
            "<!--?xml version=\"1.0\" encoding=\"shift_jis\"?-->",
            "<p><?xml version=\"1.0\" encoding=\"shift_jis\"?>",
            "text <?xml version=\"1.0\" encoding=\"shift_jis\"?>",
        ] {
            let page = [start, "é"].concat();
            assert_eq!(decode_page(page.as_bytes(), None), page, "{start}");
        }
    }

    #[test]
    fn test_declaration_must_end_within_the_first_1024_bytes() {
        let declaration = "<meta charset=\"shift_jis\">";
        let spaces = " ".repeat(1024 - declaration.len());

        let page = japanese_page(&format!("{spaces}{declaration}"));
        assert!(decode_page(&page, None).ends_with("日本語"));

        let page = format!("{spaces} {declaration}é");
        assert_eq!(decode_page(page.as_bytes(), None), page);

        // The XML declaration starts the page, so the spaces are inside.
        let (name, encoding) = ("<?xml version=\"1.0\"", "encoding=\"shift_jis\"?>");
        let spaces = " ".repeat(1024 - name.len() - encoding.len());

        let page = japanese_page(&format!("{name}{spaces}{encoding}"));
        assert!(decode_page(&page, None).ends_with("日本語"));

        let page = format!("{name}{spaces} {encoding}é");
        assert_eq!(decode_page(page.as_bytes(), None), page);
    }

    #[test]
    fn test_undeclared_utf_8() {
        assert_eq!(decode_page("é – 日本語".as_bytes(), None), "é – 日本語");
        assert_eq!(decode_page(b"", None), "");
    }

    /// `0x93` and `0x94` are quotes in windows-1252, and control characters in
    /// the real ISO-8859-1.
    #[test]
    fn test_undeclared_legacy_encoding_is_windows_1252() {
        assert_eq!(decode_page(b"\x93\xE9\x94", None), "\u{201C}é\u{201D}");
    }

    /// `iso-2022-kr` is one of the names of the "replacement" encoding.
    #[test]
    fn test_unusable_name_is_ignored() {
        for name in ["klingon", "iso-2022-kr", ""] {
            let content_type = format!("text/html; charset={name}");
            let meta = format!("<meta charset=\"{name}\">");

            let page = japanese_page("<meta charset=\"shift_jis\">");
            let text = decode_page(&page, Some(&content_type));
            assert!(text.ends_with("日本語"), "header {name:?}: {text}");

            let page = japanese_page(&format!("{meta}<meta charset=\"shift_jis\">"));
            let text = decode_page(&page, None);
            assert!(text.ends_with("日本語"), "first <meta> {name:?}: {text}");

            let page = format!("{meta}é");
            assert_eq!(decode_page(page.as_bytes(), None), page);

            let page = [meta.as_bytes(), b"\xE9"].concat();
            assert_eq!(decode_page(&page, None), format!("{meta}é"));
        }
    }

    #[test]
    fn test_utf_16_declared_in_the_page_is_ignored() {
        for meta in [
            "<meta charset=\"utf-16\">",
            "<meta charset=\"utf-16le\">",
            "<meta charset=\"utf-16be\">",
            "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-16\">",
        ] {
            let page = format!("{meta}é");
            assert_eq!(decode_page(page.as_bytes(), None), page);

            let page = [meta.as_bytes(), b"\xE9"].concat();
            assert_eq!(decode_page(&page, None), format!("{meta}é"));
        }
    }

    #[test]
    fn test_malformed_text_is_replaced() {
        let text = decode_page(b"a\xFFb", Some("text/html; charset=utf-8"));
        assert_eq!(text, "a\u{FFFD}b");
    }
}
