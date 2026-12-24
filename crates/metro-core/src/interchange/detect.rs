//! Choosing the parser for an import file. No I/O.
//!
//! [`detect_format`] recognizes a format by the content of the file, never by
//! its name: exports get renamed, and OPML files end in `.opml`, `.xml` or
//! `.txt`. [`parse_import`] runs the parser of a format, detected or given by
//! the user.
//!
//! # What identifies a format
//!
//! - OPML: the root element is `<opml>`, spelled in lower case as the parser
//!   requires. An XML declaration, comments, processing instructions and a
//!   DOCTYPE may come first.
//! - `NewPipe`: the document is a JSON object with a `subscriptions` list. Real
//!   exports can lack every other field, so none is required. That a JSON file
//!   is an object is not enough, since other formats are JSON too.
//! - Takeout: the first cell of one of the first two CSV rows is a channel id.
//!   There are two because the header is optional, and it is not compared with
//!   anything because Google translates it. Blank lines do not count.
//!
//! Leading byte order marks are ignored, as they are by the parsers.
//!
//! # Damaged files
//!
//! Detection looks for a sign of the format and leaves the validation to the
//! parser. A truncated OPML file is thus still detected, and the parser tells
//! where the damage is, which helps more than "unknown format". The same goes
//! for text that is not UTF-8: only what precedes the first invalid byte is
//! examined.
//!
//! Some files that a parser accepts have no such sign, and need the format to
//! be given: an empty file, a Takeout file with only a header, or one whose
//! first channel has a damaged id. A truncated `NewPipe` export does too: the
//! whole file must be valid JSON to be recognized.
//!
//! # Resources
//!
//! Files are not trusted. Each check reads the content at most once. The memory
//! it needs is proportional to the size of the file, but can be several dozen
//! times that size: the CSV reader stores the position of every cell of a row,
//! which adds up for a row made of empty cells. Nested values are skipped
//! without using the call stack, so their depth does not matter.

use std::str;

use csv::{ReaderBuilder, StringRecord};
use quick_xml::{events::Event, reader::Reader};
use serde::{Deserialize, de::IgnoredAny};

use crate::{
    MetroError,
    interchange::{
        formats::{self, text},
        model::{ImportFormat, ParsedImport},
    },
    youtube::ChannelId,
};

/// Find out the format of an import file from its content.
///
/// The module documentation describes what identifies each format. A detected
/// file can still be refused by the parser, if it is damaged.
///
/// # Errors
///
/// Returns [`MetroError::Usage`] if the content is not recognized. The message
/// asks for an explicit `--format`, or for another encoding if the file is
/// UTF-16, which no parser reads.
pub fn detect_format(bytes: &[u8]) -> Result<ImportFormat, MetroError> {
    let content = text::strip_byte_order_marks(valid_text(bytes));
    if is_opml(content) {
        Ok(ImportFormat::Opml)
    } else if is_newpipe(content) {
        Ok(ImportFormat::NewPipe)
    } else if is_takeout(content) {
        Ok(ImportFormat::Takeout)
    } else if text::is_utf16(bytes) {
        Err(MetroError::Usage(format!(
            "cannot detect the format of the file: {}",
            text::encoding_problem(bytes)
        )))
    } else {
        Err(MetroError::Usage(
            "cannot detect the format of the file; pass --format opml|newpipe|takeout".to_string(),
        ))
    }
}

/// Read the subscriptions of an import file in the given format.
///
/// # Errors
///
/// Returns [`MetroError::Generic`], naming the position, if the content is
/// damaged or is not in that format.
pub fn parse_import(bytes: &[u8], format: ImportFormat) -> Result<ParsedImport, MetroError> {
    match format {
        ImportFormat::Opml => formats::parse_opml(bytes),
        ImportFormat::NewPipe => formats::parse_newpipe(bytes),
        ImportFormat::Takeout => formats::parse_takeout(bytes),
    }
}

/// The text before the first byte that is not valid UTF-8.
fn valid_text(bytes: &[u8]) -> &str {
    match str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
    }
}

/// Whether the text is XML whose root element is `<opml>`.
fn is_opml(content: &str) -> bool {
    let mut reader = Reader::from_str(content);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return element.name().as_ref() == "opml";
            }
            Ok(Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::DocType(_)) => {}
            Ok(Event::Text(text)) if text.trim().is_empty() => {}
            // Text before the root element, no element at all, or not XML.
            _ => return false,
        }
    }
}

/// Whether the text is a JSON object with a `subscriptions` list.
fn is_newpipe(content: &str) -> bool {
    /// The entries take no memory, as their type has no size.
    #[derive(Deserialize)]
    struct Export {
        #[serde(rename = "subscriptions")]
        _subscriptions: Vec<IgnoredAny>,
    }

    // Derived code also reads a struct from the list of its field values, so
    // `[[]]` would pass for an export.
    content.trim_start().starts_with('{') && serde_json::from_str::<Export>(content).is_ok()
}

/// Whether the text is CSV whose first row, or second one if the first is a
/// header, starts with a channel id.
///
/// The other cells are not checked: the parser has a precise message for a
/// file with other columns.
fn is_takeout(content: &str) -> bool {
    let mut reader = ReaderBuilder::new()
        // By default the first row is dropped as a header.
        .has_headers(false)
        // Do not refuse blank lines that hold spaces, nor a header with another
        // number of cells.
        .flexible(true)
        .from_reader(content.as_bytes());
    // One record for all rows: the iterator of the reader would copy each one,
    // and a row can be as large as the file.
    let mut row = StringRecord::new();
    let mut rows_left = 2;
    while rows_left > 0 && matches!(reader.read_record(&mut row), Ok(true)) {
        // The reader itself skips the lines that are empty.
        if row.len() == 1 && row[0].trim().is_empty() {
            continue;
        }
        if row
            .get(0)
            .is_some_and(|cell| cell.trim().parse::<ChannelId>().is_ok())
        {
            return true;
        }
        rows_left -= 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "UCmetroFixtureChannel001";
    const ROW: &str = "UCmetroFixtureChannel001,\
        http://www.youtube.com/channel/UCmetroFixtureChannel001,Metro Test Channel\n";

    /// Check that `bytes` are not recognized, and that the error is a usage
    /// error naming the option and its values.
    fn assert_undetected(bytes: &[u8]) {
        let context = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]);
        match detect_format(bytes) {
            Err(MetroError::Usage(message)) => assert!(
                message.contains("--format opml|newpipe|takeout"),
                "{context}: {message}"
            ),
            other => panic!("{context}: {other:?}"),
        }
    }

    /// Check that every text is recognized as `format`, also after a byte
    /// order mark, and that the parser of that format accepts it.
    fn assert_detected(texts: &[&str], format: ImportFormat) {
        for text in texts {
            for text in [(*text).to_string(), format!("\u{feff}{text}")] {
                assert_eq!(detect_format(text.as_bytes()).unwrap(), format, "{text:?}");
                parse_import(text.as_bytes(), format).unwrap();
            }
        }
    }

    // -----------------------------------------------------------------------
    // OPML
    // -----------------------------------------------------------------------

    #[test]
    fn test_opml_root_is_detected_whatever_comes_first() {
        assert_detected(
            &[
                "<opml/>",
                r#"<opml version="2.0"><body/></opml>"#,
                "\n  <opml></opml>",
                r#"<?xml version="1.0" encoding="UTF-8"?><opml/>"#,
                "<!-- a comment with <html> in it --><opml/>",
                "<?xml version=\"1.0\"?>\n<!-- one -->\n<!-- two -->\n<opml/>",
                r#"<?xml-stylesheet href="style.xsl"?><opml/>"#,
                r#"<!DOCTYPE opml SYSTEM "opml.dtd"><opml/>"#,
                r#"<!DOCTYPE opml [<!ENTITY a "b"><!ELEMENT html ANY>]><opml/>"#,
            ],
            ImportFormat::Opml,
        );
    }

    #[test]
    fn test_other_xml_is_not_opml() {
        for text in [
            "<rss><channel/></rss>",
            "<html><body><opml/></body></html>",
            "<!DOCTYPE html><html></html>",
            // The parser refuses these spellings too.
            "<OPML/>",
            "<x:opml/>",
            "<opmlx/>",
            "<!-- <opml/> -->",
            "<!-- <opml/>",
            "<!DOCTYPE opml>",
            "text <opml/>",
            "&amp;<opml/>",
            "</opml>",
            "<opml",
            "opml",
        ] {
            assert_undetected(text.as_bytes());
        }
    }

    #[test]
    fn test_damaged_opml_is_left_to_its_parser() {
        for bytes in [
            &b"<opml><body><outline text=\"A\">"[..],
            b"<opml></body></opml>",
            // Latin-1, with the first accent after the root's start tag.
            b"<opml><body><outline text=\"Caf\xE9\"/></body></opml>",
        ] {
            assert_eq!(detect_format(bytes).unwrap(), ImportFormat::Opml);
            let error = parse_import(bytes, ImportFormat::Opml).unwrap_err();
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        }
    }

    // -----------------------------------------------------------------------
    // NewPipe
    // -----------------------------------------------------------------------

    #[test]
    fn test_object_with_a_subscriptions_list_is_newpipe() {
        assert_detected(
            &[
                r#"{"subscriptions": []}"#,
                "\r\n\t {\"subscriptions\":[]} \n",
                r#"{"app_version": "0.27.6", "subscriptions": [{"service_id": 0}]}"#,
                r#"{"subscriptions": [1, null, {"url": []}], "future": {"a": [1e999]}}"#,
            ],
            ImportFormat::NewPipe,
        );
    }

    #[test]
    fn test_other_json_is_not_newpipe() {
        for text in [
            "{}",
            "[]",
            "null",
            r#""subscriptions""#,
            r#"[{"subscriptions": []}]"#,
            // Derived deserializers read these as an object with one field.
            "[[]]",
            "[[{}]]",
            r#"{"subscriptions": null}"#,
            r#"{"subscriptions": {}}"#,
            r#"{"subscriptions": "[]"}"#,
            r#"{"Subscriptions": []}"#,
            r#"{"feeds": [], "folders": []}"#,
            r#"{"backup": {"subscriptions": []}}"#,
            r#"{"version": "https://jsonfeed.org/version/1.1", "items": []}"#,
            // Damaged files.
            r#"{"subscriptions": ["#,
            r#"{"subscriptions": []} []"#,
        ] {
            assert_undetected(text.as_bytes());
        }
    }

    // -----------------------------------------------------------------------
    // Takeout
    // -----------------------------------------------------------------------

    #[test]
    fn test_first_data_row_with_an_id_is_takeout() {
        assert_detected(
            &[
                ROW,
                &format!("Channel Id,Channel Url,Channel Title\n{ROW}"),
                &format!("ID de la chaîne,URL de la chaîne,Titre de la chaîne\r\n{ROW}"),
                &format!("チャンネル ID,チャンネルの URL,チャンネルのタイトル\n{ROW}"),
                &format!("\n  \n\"Id\nof the channel\",Url,Title\n \n\n{ROW}"),
                &format!("Id,Url,Title\r{ROW}"),
                &format!("Id,Url,Title\n\" {ID} \",,\n{ROW}{ROW}"),
                &format!("Id,Url,Title\n\"{ID}\",,\n"),
                &format!("Id,Url,Title\n  {ID} ,,\nnot an id,,\n"),
            ],
            ImportFormat::Takeout,
        );
    }

    #[test]
    fn test_file_with_several_byte_order_marks_is_detected_and_parsed() {
        for (content, format) in [
            ("<opml/>", ImportFormat::Opml),
            (r#"{"subscriptions": []}"#, ImportFormat::NewPipe),
            (ROW, ImportFormat::Takeout),
        ] {
            for marks in ["\u{feff}", "\u{feff}\u{feff}"] {
                let text = format!("{marks}{content}");
                assert_eq!(detect_format(text.as_bytes()).unwrap(), format, "{text}");
                let parsed = parse_import(text.as_bytes(), format);
                assert!(parsed.is_ok(), "{text}: {parsed:?}");
            }
        }
    }

    #[test]
    fn test_other_csv_is_not_takeout() {
        for text in [
            // The parser accepts these, but nothing tells them from other CSV.
            "Channel Id,Channel Url,Channel Title\n".to_string(),
            format!("Id,Url,Title\nUCtooShort,,\n{ROW}"),
            // An id elsewhere than in the first cell.
            format!("Title,Id\nMetro,{ID}\n"),
            format!("Id;Url;Title\n{ID};;\n"),
            // Quotes only count at the very start of a cell.
            format!("Id,Url,Title\n \"{ID}\",,\n"),
            format!("See {ID}\n"),
            // The missing quote makes the whole file one row.
            format!("\"Id,Url,Title\n{ROW}"),
            "a,b,c\n1,2,3\n".to_string(),
        ] {
            assert_undetected(text.as_bytes());
        }
    }

    #[test]
    fn test_damaged_takeout_is_left_to_its_parser() {
        for bytes in [
            format!("{ID},only two cells\n").as_bytes(),
            format!("Id,Url,Title\n{ID},,\"never closed\n").as_bytes(),
            &[ROW.as_bytes(), b"UC,,Caf\xE9\n"].concat(),
        ] {
            assert_eq!(detect_format(bytes).unwrap(), ImportFormat::Takeout);
            let error = parse_import(bytes, ImportFormat::Takeout).unwrap_err();
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        }
    }

    // -----------------------------------------------------------------------
    // No format
    // -----------------------------------------------------------------------

    #[test]
    fn test_content_without_a_format_is_a_usage_error() {
        for bytes in [
            &b""[..],
            b" \r\n\t",
            b"\xEF\xBB\xBF",
            b"plain text\nin two lines",
            b"\0\0\0\0",
            b"PK\x03\x04\x14\0\x08\x08",
        ] {
            assert_undetected(bytes);
        }
    }

    /// No `--format` would help.
    #[test]
    fn test_utf16_is_named_in_the_error() {
        for bytes in [
            &b"\xFF\xFE<\0o\0p\0m\0l\0/\0>\0"[..],
            b"\xFE\xFF\0<\0o\0p\0m\0l\0/\0>",
        ] {
            let error = detect_format(bytes).unwrap_err();
            assert_eq!(error.exit_code(), 2);
            let message = error.to_string();
            assert!(message.contains("UTF-16"), "{message}");
            assert!(!message.contains("--format"), "{message}");
        }
    }

    #[test]
    fn test_random_bytes_are_a_usage_error() {
        // A xorshift generator, to get the same bytes in every run.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for length in 0..500 {
            let bytes: Vec<u8> = (0..length)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state.to_le_bytes()[0]
                })
                .collect();
            assert_undetected(&bytes);
            // Printable characters get further into the parsers.
            let text: Vec<u8> = bytes.iter().map(|byte| b' ' + byte % 95).collect();
            assert_undetected(&text);
        }
    }

    #[test]
    fn test_hostile_files_do_not_exhaust_the_stack() {
        const DEPTH: usize = 1_000_000;
        let brackets = "[".repeat(DEPTH);
        let closed = format!("{brackets}{}", "]".repeat(DEPTH));

        assert_undetected(brackets.as_bytes());
        assert_undetected(format!(r#"{{"a": {brackets}"#).as_bytes());
        assert_undetected(format!(r#"{{"a": {closed}}}"#).as_bytes());
        assert_undetected("<".repeat(DEPTH).as_bytes());
        assert_undetected("<!--".repeat(DEPTH).as_bytes());
        assert_undetected("<!DOCTYPE a [".repeat(DEPTH).as_bytes());
        assert_undetected("\"".repeat(DEPTH).as_bytes());
        assert_undetected(" \n".repeat(DEPTH).as_bytes());

        let export = format!(r#"{{"subscriptions": [{closed}]}}"#);
        assert_eq!(
            detect_format(export.as_bytes()).unwrap(),
            ImportFormat::NewPipe
        );
    }

    // -----------------------------------------------------------------------
    // Explicit format
    // -----------------------------------------------------------------------

    #[test]
    fn test_format_contradicting_the_content_is_a_parse_error() {
        const FORMATS: [ImportFormat; 3] = [
            ImportFormat::Opml,
            ImportFormat::NewPipe,
            ImportFormat::Takeout,
        ];
        for (text, actual) in [
            (r#"<opml version="2.0"/>"#, ImportFormat::Opml),
            (r#"{"subscriptions": []}"#, ImportFormat::NewPipe),
            (ROW, ImportFormat::Takeout),
        ] {
            for format in FORMATS {
                let result = parse_import(text.as_bytes(), format);
                if format == actual {
                    result.unwrap();
                } else {
                    let error = result.unwrap_err();
                    assert!(
                        matches!(error, MetroError::Generic(_)),
                        "{text} as {format:?}: {error:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_explicit_takeout_accepts_files_without_a_channel() {
        for text in ["", "Channel Id,Channel Url,Channel Title\n"] {
            let parsed = parse_import(text.as_bytes(), ImportFormat::Takeout).unwrap();
            assert_eq!(parsed, ParsedImport::default(), "{text:?}");
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use super::*;
    use crate::test_utils;

    #[test]
    fn test_every_import_fixture_is_detected() {
        for (name, format) in [
            ("subscriptions.opml", ImportFormat::Opml),
            ("subscriptions-nested.opml", ImportFormat::Opml),
            // Truncated, but its start is that of an OPML file.
            ("subscriptions-broken.opml", ImportFormat::Opml),
            ("newpipe.json", ImportFormat::NewPipe),
            ("takeout.csv", ImportFormat::Takeout),
            // Starts with a byte order mark and a French header.
            ("takeout-fr.csv", ImportFormat::Takeout),
        ] {
            let bytes = test_utils::load_fixture(&format!("import/{name}")).unwrap();
            assert_eq!(detect_format(&bytes).unwrap(), format, "{name}");

            let marked = [b"\xEF\xBB\xBF", &bytes[..]].concat();
            assert_eq!(detect_format(&marked).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn test_detected_fixtures_are_parsed() {
        for (name, items, failures) in [
            ("subscriptions.opml", 5, 0),
            ("newpipe.json", 3, 2),
            ("takeout.csv", 3, 0),
            ("takeout-fr.csv", 3, 0),
        ] {
            let bytes = test_utils::load_fixture(&format!("import/{name}")).unwrap();
            let parsed = parse_import(&bytes, detect_format(&bytes).unwrap()).unwrap();
            assert_eq!(parsed.items.len(), items, "{name}");
            assert_eq!(parsed.failures.len(), failures, "{name}");
        }
    }

    #[test]
    fn test_web_pages_and_feeds_are_not_detected() {
        for name in ["not-a-feed.html", "rss2.xml", "atom.xml", "feed.json"] {
            let bytes = test_utils::load_fixture(name).unwrap();
            let error = detect_format(&bytes).unwrap_err();
            assert!(matches!(error, MetroError::Usage(_)), "{name}: {error:?}");
            assert!(error.to_string().contains("--format"), "{name}: {error}");
        }
    }

    #[test]
    fn test_newpipe_export_given_as_opml_is_a_parse_error() {
        let bytes = test_utils::load_fixture("import/newpipe.json").unwrap();
        let error = parse_import(&bytes, ImportFormat::Opml).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert_eq!(error.exit_code(), 1);
    }
}
