//! The OPML writer, [`write_opml`].
//!
//! The feeds without a folder come first, then one outline per folder around
//! its feeds. Names and titles are written as both `text`, which OPML 2.0
//! requires, and `title`, which some readers prefer. Every feed has
//! `type="rss"`, whatever its real format: other readers expect it, and find
//! out the format when they fetch the feed.
//!
//! The document can be printed on a terminal, and titles are remote text. XML
//! forbids most control characters, but not U+007F to U+009F, some of which
//! start a terminal command (U+009B is `ESC [` in one character). They are
//! written as character references (`&#x9B;`), so the only control characters in
//! a document are the line breaks between its elements.
//!
//! [`parse_opml`] gives back the same texts, line breaks and tabs included,
//! except for what XML or the reader cannot take:
//!
//! - Characters that XML forbids, even escaped, are removed. Two folder names
//!   that only differ by such characters become the same folder.
//! - A folder name with nothing visible in it is replaced by
//!   [`UNNAMED_FOLDER`], because an import would put the feeds of a
//!   folder with a blank name in the default one. A feed title left blank stays
//!   so: an import then uses the title the feed declares.
//! - A folder that predates [`MAX_FOLDER_NAME_BYTES`] can have a longer name. It
//!   is written in full, so that other readers get it, but [`parse_opml`]
//!   refuses the document until the folder is renamed.
//!
//! [`MAX_FOLDER_NAME_BYTES`]: crate::store::folders::MAX_FOLDER_NAME_BYTES
//! [`parse_opml`]: super::parse_opml

use std::{
    fmt::Write as _,
    io::{self, Write},
};

use jiff::fmt::rfc2822::DateTimePrinter;
use quick_xml::{
    events::{BytesDecl, BytesText, Event},
    writer::Writer,
};

use super::syntax::{self, ROOT_ELEMENT};
use crate::{
    MetroError,
    interchange::model::{ExportFeed, ExportFolder, ExportTree},
};

/// Title of the written documents.
const DOCUMENT_TITLE: &str = "Metro subscriptions";

/// Name written for a folder whose own name holds only spaces and control
/// characters, which an import reads as spaces.
const UNNAMED_FOLDER: &str = "Unnamed folder";

/// Write subscriptions as an OPML 2.0 document.
///
/// The module documentation describes the document. Feeds and folders are
/// written in the order of `tree`, and the same tree always gives the same
/// bytes.
///
/// The document is built in memory first, then written and flushed, so an
/// error of a buffered `out` is reported here rather than lost.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if writing to `out` fails, which may leave
/// a part of the document in it, or if the date has no RFC 822 form (a year
/// before 0).
pub fn write_opml(tree: &ExportTree, out: &mut dyn Write) -> Result<(), MetroError> {
    // The RFC 9110 form is an RFC 822 date that says `GMT`, where the RFC 2822
    // one has the `-0000` offset, which older parsers may not know.
    let created = DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&tree.created)
        .map_err(|error| MetroError::Generic(format!("cannot write the export date: {error}")))?;

    render_document(tree, &created)
        .and_then(|document| {
            out.write_all(&document)?;
            out.flush()
        })
        .map_err(|error| MetroError::Generic(format!("cannot write the OPML document: {error}")))
}

/// Build the bytes of the document, `created` being its formatted date.
fn render_document(tree: &ExportTree, created: &str) -> io::Result<Vec<u8>> {
    let mut xml = Writer::new_with_indent(Vec::new(), b' ', 2);
    xml.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    xml.create_element(ROOT_ELEMENT)
        .with_attribute(("version", "2.0"))
        .write_inner_content(|xml| {
            xml.create_element("head").write_inner_content(|xml| {
                xml.create_element("title")
                    .write_text_content(BytesText::new(DOCUMENT_TITLE))?;
                xml.create_element("dateCreated")
                    .write_text_content(BytesText::new(created))?;
                Ok(())
            })?;
            xml.create_element("body").write_inner_content(|xml| {
                write_feeds(xml, &tree.unsorted)?;
                tree.folders
                    .iter()
                    .try_for_each(|folder| write_folder(xml, folder))
            })?;
            Ok(())
        })?;

    let document = String::from_utf8(xml.into_inner()).map_err(io::Error::other)?;
    let mut document = reference_controls(&document);
    document.push('\n');
    Ok(document.into_bytes())
}

/// Replace the control characters U+007F to U+009F by character references.
///
/// `document` holds texts of the user in attribute values only, where a
/// reference stands for the character itself.
fn reference_controls(document: &str) -> String {
    let mut referenced = String::with_capacity(document.len());
    for character in document.chars() {
        if matches!(character, '\u{7f}'..='\u{9f}') {
            // Writing to a `String` does not fail.
            let _ = write!(referenced, "&#x{:X};", u32::from(character));
        } else {
            referenced.push(character);
        }
    }
    referenced
}

/// Write the outline of a folder, with its feeds inside.
fn write_folder(xml: &mut Writer<Vec<u8>>, folder: &ExportFolder) -> io::Result<()> {
    let name = remove_forbidden(&folder.name);
    let is_blank = |c: char| c.is_whitespace() || c.is_control();
    let name = if name.chars().all(is_blank) {
        UNNAMED_FOLDER
    } else {
        &name
    };
    xml.create_element("outline")
        .with_attributes([("text", name), ("title", name)])
        .write_inner_content(|xml| write_feeds(xml, &folder.feeds))?;
    Ok(())
}

/// Write one outline per feed.
fn write_feeds(xml: &mut Writer<Vec<u8>>, feeds: &[ExportFeed]) -> io::Result<()> {
    for feed in feeds {
        let title = remove_forbidden(&feed.title);
        let url = remove_forbidden(&feed.url);
        let site_url = feed.site_url.as_deref().map(remove_forbidden);

        // `quick-xml` escapes the values, including line breaks and tabs,
        // which XML would otherwise turn into spaces.
        xml.create_element("outline")
            .with_attributes([
                ("type", "rss"),
                ("text", &title),
                ("title", &title),
                ("xmlUrl", &url),
            ])
            .with_attributes(site_url.as_deref().map(|url| ("htmlUrl", url)))
            .write_empty()?;
    }
    Ok(())
}

/// Remove the characters XML forbids. Titles are remote text, so they can hold
/// any character, and a character reference (`&#1;`) is forbidden as well.
fn remove_forbidden(text: &str) -> String {
    text.chars()
        .filter(|character| syntax::is_xml_character(*character))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::BufWriter;

    use jiff::Timestamp;

    use super::*;
    use crate::{interchange::formats::opml::parser, store::folders::MAX_FOLDER_NAME_BYTES};

    /// `(url, title, folder)` of each feed that the parser finds in a document.
    fn items(text: &str) -> Vec<(String, Option<String>, Option<String>)> {
        let parsed = parser::parse_opml(text.as_bytes()).unwrap();
        assert_eq!(parsed.failures, []);
        parsed
            .items
            .into_iter()
            .map(|item| (item.url, item.title, item.folder))
            .collect()
    }

    /// A tree created on 2 January 2026.
    fn tree(unsorted: Vec<ExportFeed>, folders: Vec<ExportFolder>) -> ExportTree {
        ExportTree {
            created: Timestamp::from_second(1_767_312_000).unwrap(),
            unsorted,
            folders,
        }
    }

    fn feed(title: &str, url: &str) -> ExportFeed {
        ExportFeed {
            title: title.to_string(),
            url: url.to_string(),
            site_url: None,
        }
    }

    fn folder(name: &str, feeds: Vec<ExportFeed>) -> ExportFolder {
        ExportFolder {
            name: name.to_string(),
            feeds,
        }
    }

    fn write(tree: &ExportTree) -> String {
        let mut bytes = Vec::new();
        write_opml(tree, &mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// Write one feed called `text` in a folder called `text`, and read both
    /// names back.
    fn reread(text: &str) -> (String, String) {
        let document = write(&tree(
            Vec::new(),
            vec![folder(text, vec![feed(text, "https://example.com/rss")])],
        ));
        let mut items = items(&document);
        assert_eq!(items.len(), 1, "{document}");
        let (_, title, folder) = items.remove(0);
        (title.unwrap(), folder.unwrap())
    }

    #[test]
    fn test_written_document() {
        let tree = tree(
            vec![ExportFeed {
                site_url: Some("https://news.example.com/?a=1&b=2".to_string()),
                ..feed("News", "https://news.example.com/rss?a=1&b=2")
            }],
            vec![
                folder(
                    "R&D",
                    vec![
                        feed("\"Quoted\" <b>", "https://a.example.com/rss"),
                        feed("It's", "https://b.example.com/rss"),
                    ],
                ),
                folder("Tech", vec![feed("Blog", "https://c.example.com/rss")]),
            ],
        );

        assert_eq!(
            write(&tree),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head>
    <title>Metro subscriptions</title>
    <dateCreated>Fri, 02 Jan 2026 00:00:00 GMT</dateCreated>
  </head>
  <body>
    <outline type="rss" text="News" title="News" xmlUrl="https://news.example.com/rss?a=1&amp;b=2" htmlUrl="https://news.example.com/?a=1&amp;b=2"/>
    <outline text="R&amp;D" title="R&amp;D">
      <outline type="rss" text="&quot;Quoted&quot; &lt;b&gt;" title="&quot;Quoted&quot; &lt;b&gt;" xmlUrl="https://a.example.com/rss"/>
      <outline type="rss" text="It&apos;s" title="It&apos;s" xmlUrl="https://b.example.com/rss"/>
    </outline>
    <outline text="Tech" title="Tech">
      <outline type="rss" text="Blog" title="Blog" xmlUrl="https://c.example.com/rss"/>
    </outline>
  </body>
</opml>
"#
        );
    }

    #[test]
    fn test_empty_tree_is_a_document_with_an_empty_body() {
        let document = write(&tree(Vec::new(), Vec::new()));

        assert!(
            document.contains("  <body>\n  </body>\n</opml>"),
            "{document}"
        );
        assert_eq!(items(&document), []);
    }

    #[test]
    fn test_written_text_is_read_back_unchanged() {
        for text in [
            "Q & A: \"Why?\" — it's <here> ]]>",
            "&amp; &#10; &lt;",
            "two\nlines\r\nand\ta tab",
            "  spaces   kept ",
            "Café 日本 🚇 \u{7f}\u{85}\u{a0}\u{2028}\u{feff}\u{fffd}",
        ] {
            assert_eq!(reread(text), (text.to_string(), text.to_string()));
        }
    }

    /// The document may be printed on a terminal. What is read back is still the
    /// same text.
    #[test]
    fn test_written_document_holds_no_terminal_control() {
        let controls: String = ('\0'..='\u{9f}').filter(|c| c.is_control()).collect();
        let text = format!("a{controls}b\u{9b}31mRed");
        let url = format!("https://example.com/{controls}");
        let document = write(&tree(
            Vec::new(),
            vec![folder(
                &text,
                vec![ExportFeed {
                    site_url: Some(url.clone()),
                    ..feed(&text, &url)
                }],
            )],
        ));

        let found: Vec<char> = document
            .chars()
            .filter(|c| c.is_control() && *c != '\n')
            .collect();
        assert!(found.is_empty(), "{found:?} in {document}");
        assert!(document.contains("&#x7F;&#x80;"), "{document}");
        assert!(document.contains("b&#x9B;31mRed"), "{document}");

        let (_, title, _) = items(&document).remove(0);
        let expected: String = text
            .chars()
            .filter(|c| syntax::is_xml_character(*c))
            .collect();
        assert_eq!(title, Some(expected));
    }

    #[test]
    fn test_forbidden_characters_are_removed() {
        for (text, expected) in [
            ("\0a\u{1}b\u{8}c\u{b}\u{c}\u{e}d\u{1f}", "abcd"),
            ("\u{1b}[31mRed\u{1b}[0m", "[31mRed[0m"),
            ("a\u{fffe}b\u{ffff}", "ab"),
        ] {
            assert_eq!(reread(text), (expected.to_string(), expected.to_string()));
        }
    }

    /// The feeds of a folder with a blank name would leave it, while a blank
    /// title is replaced by the one the feed declares.
    #[test]
    fn test_only_folder_names_left_blank_are_replaced() {
        for text in ["\u{1}\u{2}", "\u{1} \u{2}"] {
            let (title, folder) = reread(text);
            assert_eq!(title.trim(), "");
            assert_eq!(folder, UNNAMED_FOLDER);
        }
    }

    /// XML allows these characters, but an import reads them as spaces.
    #[test]
    fn test_folder_name_of_control_characters_is_replaced() {
        let (title, folder) = reread("\u{7f} \u{9b}");
        assert_eq!(title, "\u{7f} \u{9b}");
        assert_eq!(folder, UNNAMED_FOLDER);
    }

    /// Metro 0.1.0 could store such a name. Cutting it could merge two folders.
    #[test]
    fn test_overlong_folder_name_is_written_in_full() {
        let name = "a".repeat(MAX_FOLDER_NAME_BYTES + 1);
        let document = write(&tree(
            Vec::new(),
            vec![folder(&name, vec![feed("Blog", "https://example.com/rss")])],
        ));

        assert!(document.contains(&format!(r#"text="{name}""#)));
        assert!(parser::parse_opml(document.as_bytes()).is_err());
    }

    #[test]
    fn test_write_failure_is_a_generic_error() {
        let tree = tree(vec![feed("Blog", "https://example.com/rss")], Vec::new());
        let mut space = [0; 100];

        let mut full = space.as_mut_slice();
        let write_error = write_opml(&tree, &mut full).unwrap_err();
        // Here, only the final flush meets the lack of space.
        let mut buffered = BufWriter::with_capacity(10_000, space.as_mut_slice());
        let flush_error = write_opml(&tree, &mut buffered).unwrap_err();

        for error in [write_error, flush_error] {
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
            assert!(error.to_string().contains("cannot write"), "{error}");
        }
    }

    #[test]
    fn test_date_without_rfc_822_form_is_a_generic_error() {
        let tree = ExportTree {
            created: Timestamp::MIN,
            ..tree(Vec::new(), Vec::new())
        };
        let mut bytes = Vec::new();

        let error = write_opml(&tree, &mut bytes).unwrap_err();

        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert_eq!(bytes, Vec::<u8>::new());
    }
}
