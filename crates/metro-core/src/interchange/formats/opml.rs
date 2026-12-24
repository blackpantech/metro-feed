//! OPML 1.0 and 2.0, the format most feed readers export.
//!
//! [`parse_opml`] is permissive about the OPML dialect, because readers write
//! many, and strict about the XML itself, because a damaged file must not
//! turn into a silently partial import. [`write_opml`] writes the plainest
//! OPML 2.0, see [Written documents](#written-documents).
//!
//! # Accepted dialect
//!
//! - The root element is `<opml>`, whatever its `version`. Element names are
//!   case-sensitive, as in XML; the attribute names below are not.
//! - An `<outline>` with an `xmlUrl` attribute is a feed, whatever its
//!   `type`. An empty `xmlUrl` still marks a feed, one that cannot be
//!   imported: it becomes an [`ItemFailure`].
//! - An `<outline>` without `xmlUrl` is a folder. The folder of a feed is the
//!   **outermost** one around it, since Metro's folders are flat. A folder
//!   without feeds leaves no trace.
//! - An outline inside a feed outline is read like any other. The enclosing
//!   feed is not a folder, so it does not count for the folder rule.
//! - A feed's title and a folder's name are `title`, or `text` when `title` is
//!   absent or blank. A folder with neither attribute has no name, and its
//!   feeds are returned without a folder. The length of a folder name is
//!   limited, see [`MAX_FOLDER_NAME_BYTES`].
//! - An attribute given twice in two spellings (`xmlUrl` and `xmlurl`) is an
//!   error, as XML makes it for a single spelling: one of the two values would
//!   be lost.
//! - Outlines are found at any depth, also inside unknown elements. Everything
//!   else (`<head>`, `htmlUrl`, comments, unknown attributes) is ignored.
//!
//! # Encoding
//!
//! The text must be UTF-8, with or without a byte order mark. The encoding
//! named in the XML declaration is not used: a file that declares another one
//! is read if its bytes are valid UTF-8 (as plain ASCII is), and rejected
//! otherwise rather than imported with garbled titles.
//!
//! # Entities
//!
//! Only the five entities XML predefines (`&amp;`, `&lt;`, `&gt;`, `&quot;`,
//! `&apos;`) and character references (`&#233;`) are resolved. A DTD is
//! skipped, so the entities it declares are never expanded and cannot be used
//! to exhaust memory. Using one, or any other undefined entity, is an error.
//!
//! # Damaged files
//!
//! `quick-xml` checks that tags match, but it reads some malformed markup as
//! something harmless, and an outline swallowed that way would be missing from
//! the import without a word. What can hide an outline is checked here:
//!
//! - names of elements, attributes and processing instructions, so that
//!   `<outline/xmlUrl="…"/>` is not an unknown element, nor
//!   `<outline text="A",xmlUrl="…"/>` a folder;
//! - the space between two attributes: without it, a part of the second name
//!   may be missing too;
//! - `<` in an attribute value, the sign of a missing quote;
//! - `--` in a comment, the sign of a missing `-->`;
//! - characters XML forbids, outside of attribute values: a damaged `<` turns
//!   an outline into text, and a damaged `?>` extends an instruction;
//! - the XML declaration and the DOCTYPE, which must come before the root
//!   element and hold no outline.
//!
//! Mistakes that hide nothing, such as a control character in a title or a
//! blank line before the XML declaration, are tolerated.
//!
//! # Errors
//!
//! A file that is damaged, not UTF-8 or not OPML, or that breaks a limit of the
//! accepted dialect (an attribute in two spellings, an overlong name on a folder
//! with feeds, an outline inside the DOCTYPE), is rejected as a whole with a
//! [`MetroError::Generic`] naming one byte position, counted from 0 at the
//! start of the file. Unclosed elements at the end of the file are such an
//! error: they are the sign of a truncated download. For a problem inside a
//! tag, the position is the faulty place when the XML reader tells it, else
//! the start of the tag.
//!
//! Messages quote the file, so control characters are escaped in them: they
//! cannot drive the terminal the message is printed on.
//!
//! Nesting costs no call stack, so its depth is not limited.
//!
//! # Written documents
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
//!   [`UNNAMED_FOLDER`], because the feeds of a folder with a blank name
//!   cannot be imported. A feed title left blank stays so: an import then uses
//!   the title the feed declares.
//! - A folder name longer than [`MAX_FOLDER_NAME_BYTES`] is written in full, so
//!   that other readers get it, but [`parse_opml`] refuses the document.

use std::{
    fmt::{Display, Write as _},
    io::{self, Write},
};

use jiff::fmt::rfc2822::DateTimePrinter;
use quick_xml::{
    XmlVersion,
    escape::{self, EscapeError},
    events::{BytesDecl, BytesPI, BytesRef, BytesStart, BytesText, Event, attributes::AttrError},
    reader::Reader,
    writer::Writer,
};

use crate::{
    MetroError,
    interchange::{
        formats::text,
        model::{ExportFeed, ExportFolder, ExportTree, ImportItem, ItemFailure, ParsedImport},
    },
};

/// Name of the root element. XML names are case-sensitive.
const ROOT_ELEMENT: &str = "opml";

/// Longest folder name accepted, in bytes of UTF-8.
///
/// Every feed gets its own copy of its folder's name, so without a limit a
/// 1 MB file (one long name, many short feeds) could need gigabytes. With it,
/// the copies take less than 50 times the size of the file, as the shortest
/// feed outline has 21 bytes. Names people give to folders are far shorter:
/// the limit leaves room for 250 characters even if each takes 4 bytes.
///
/// A longer name is an error rather than cut, since two long names could
/// become the same folder. A folder without feeds is not checked: its name is
/// never copied, and some outlines without feeds are long notes.
const MAX_FOLDER_NAME_BYTES: usize = 1_000;

/// Title of the written documents.
const DOCUMENT_TITLE: &str = "Metro subscriptions";

/// Name written for a folder whose own name holds only spaces and control
/// characters, which an import reads as spaces.
const UNNAMED_FOLDER: &str = "Unnamed folder";

/// Whether the text is XML whose root element is `<opml>`.
///
/// For the detection of the format, which gives the text up to the first byte
/// that is not UTF-8, without byte order marks.
pub(in crate::interchange) fn is_opml(content: &str) -> bool {
    let mut reader = Reader::from_str(content);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return element.name().as_ref() == ROOT_ELEMENT;
            }
            Ok(Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::DocType(_)) => {}
            Ok(Event::Text(text)) if text.trim().is_empty() => {}
            // Text before the root element, no element at all, or not XML.
            _ => return false,
        }
    }
}

/// Read the subscriptions of an OPML file.
///
/// The module documentation describes the accepted dialect. Feeds are returned
/// in file order, with their URL, title and folder as the file gives them.
///
/// # Errors
///
/// Returns [`MetroError::Generic`], naming the byte position, if the file is
/// not UTF-8, not well-formed XML or not an OPML document, or if it breaks a
/// limit of the accepted dialect: an attribute the import uses given in two
/// spellings, a feed in a folder whose name is longer than
/// [`MAX_FOLDER_NAME_BYTES`], or an outline inside the XML declaration or the
/// DOCTYPE.
pub fn parse_opml(bytes: &[u8]) -> Result<ParsedImport, MetroError> {
    let content = text::decode_utf8(bytes)
        .map_err(|position| invalid(position, text::encoding_problem(bytes)))?;
    // The positions of the reader do not count the byte order marks.
    let skipped = (bytes.len() - content.len()) as u64;

    let mut reader = Reader::from_str(content);
    let mut outlines = OutlineCollector::default();
    loop {
        let position = skipped + reader.buffer_position();
        let event = reader
            .read_event()
            .map_err(|error| invalid(skipped + reader.error_position(), error))?;
        // In a tag, names are checked more strictly, and a forbidden character
        // in a value is only a flaw of that value.
        if !matches!(event, Event::Start(_) | Event::Empty(_))
            && !event.chars().all(is_xml_character)
        {
            return Err(invalid(position, "a character that XML forbids"));
        }
        match event {
            Event::Start(element) => outlines.open(&element, position)?,
            Event::End(_) => outlines.close(),
            Event::Empty(element) => {
                outlines.open(&element, position)?;
                outlines.close();
            }
            Event::Text(text) if text.trim().is_empty() => {}
            Event::Text(text) => {
                outlines.check_text(position)?;
                // XML reserves it for the end of a CDATA section.
                if text.contains("]]>") {
                    return Err(invalid(position, "`]]>` in the text between two tags"));
                }
            }
            Event::CData(_) => outlines.check_text(position)?,
            Event::GeneralRef(reference) => {
                outlines.check_text(position)?;
                check_reference(&reference).map_err(|problem| invalid(position, problem))?;
            }
            Event::Comment(comment) => check_comment(&comment, position)?,
            Event::PI(instruction) => check_instruction(&instruction, position)?,
            Event::Decl(declaration) => outlines.check_prolog(&declaration, position)?,
            Event::DocType(doctype) => outlines.check_prolog(&doctype, position)?,
            Event::Eof => return outlines.finish(position),
        }
    }
}

/// The error for a file that is rejected as a whole.
///
/// `problem` may quote the file as is: control characters are escaped here,
/// once for all messages.
fn invalid(position: impl Display, problem: impl Display) -> MetroError {
    let problem = text::escape_controls(&problem.to_string());
    MetroError::Generic(format!("invalid OPML at byte {position}: {problem}"))
}

/// Whether `text` is a name as XML 1.0 defines it (productions 4 to 5a).
fn is_xml_name(text: &str) -> bool {
    let can_start = |character| {
        matches!(character,
            ':' | '_' | 'A'..='Z' | 'a'..='z'
            | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
    };
    let can_follow = |character| {
        matches!(character,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
    };
    let mut characters = text.chars();
    characters.next().is_some_and(can_start)
        && characters.all(|character| can_start(character) || can_follow(character))
}

/// Check the content of the comment at `position`.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if it holds `--`, which XML forbids: the
/// comment may be an unclosed one that runs up to the end of the next one.
fn check_comment(comment: &str, position: u64) -> Result<(), MetroError> {
    // A final `-` makes a `--` with the end of the comment.
    if comment.contains("--") || comment.ends_with('-') {
        return Err(invalid(
            position,
            "the comment contains `--`; an earlier `-->` may be missing",
        ));
    }
    Ok(())
}

/// Check the name of the processing instruction at `position`. The rest of an
/// instruction is free text.
///
/// # Errors
///
/// Returns [`MetroError::Generic`] if the name is not valid, or is a spelling
/// of the reserved `xml`.
fn check_instruction(instruction: &BytesPI<'_>, position: u64) -> Result<(), MetroError> {
    let name = instruction.target();
    if !is_xml_name(name) || name.eq_ignore_ascii_case("xml") {
        return Err(invalid(
            position,
            format!("`{name}` is not a valid processing instruction name"),
        ));
    }
    Ok(())
}

/// The error for a tag at `position` whose attributes cannot be told apart.
///
/// The positions `quick-xml` gives count from after the `<` of the tag, and
/// its messages repeat them, so both are replaced here.
fn invalid_attribute(position: u64, error: &AttrError) -> MetroError {
    let (offset, problem) = match error {
        AttrError::ExpectedEq(offset) => (offset, "an attribute name is not followed by `=`"),
        AttrError::ExpectedValue(offset) => (offset, "an attribute has no value after its `=`"),
        AttrError::UnquotedValue(offset) => (offset, "an attribute value is not in quotes"),
        AttrError::ExpectedQuote(offset, _) => (offset, "an attribute value has no closing quote"),
        AttrError::Duplicated(offset, _) => (offset, "duplicate attribute"),
    };
    invalid(position + 1 + *offset as u64, problem)
}

/// The offset in `attributes`, the part of a tag after its name, of the first
/// attribute that directly follows the value of another one.
fn find_unspaced_attribute(attributes: &str) -> Option<usize> {
    let mut quote = None;
    let mut after_value = false;
    for (offset, byte) in attributes.bytes().enumerate() {
        if let Some(open) = quote {
            if byte == open {
                quote = None;
                after_value = true;
            }
        } else if after_value && !byte.is_ascii_whitespace() {
            return Some(offset);
        } else {
            after_value = false;
            quote = Some(byte).filter(|byte| matches!(byte, b'"' | b'\''));
        }
    }
    None
}

/// Describe a reference that cannot be resolved in an attribute value, without
/// the position inside the value that `quick-xml` puts in its messages.
fn describe_reference_error(error: &quick_xml::Error) -> String {
    match error {
        quick_xml::Error::Escape(EscapeError::UnrecognizedEntity(_, name)) => {
            format!("undefined entity `&{name};`")
        }
        quick_xml::Error::Escape(EscapeError::UnterminatedEntity(_)) => {
            "`&` without a closing `;`".to_string()
        }
        // The other messages hold no position.
        _ => error.to_string(),
    }
}

/// Check a reference in the text between two tags.
///
/// That text is ignored, but an undefined entity is an error wherever it is
/// used.
///
/// # Errors
///
/// Returns a description of the problem for an undefined entity or an invalid
/// character reference.
fn check_reference(reference: &BytesRef<'_>) -> Result<(), String> {
    let character = reference
        .resolve_char_ref()
        .map_err(|error| error.to_string())?;
    match character {
        Some(character) if !is_xml_character(character) => {
            Err(format!("`&{};` is not a character", &**reference))
        }
        None if escape::resolve_xml_entity(reference).is_none() => {
            Err(format!("undefined entity `&{};`", &**reference))
        }
        _ => Ok(()),
    }
}

/// Whether XML 1.0 allows a character in a document.
fn is_xml_character(character: char) -> bool {
    !matches!(character,
        '\0'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}

/// Collects the feed outlines while the document is read, and checks the
/// document structure that the XML reader does not: one `<opml>` root, closed
/// before the end of the file, with no text around it.
#[derive(Default)]
struct OutlineCollector {
    /// What has been read so far.
    parsed: ParsedImport,
    /// Whether the root element has been opened.
    has_root: bool,
    /// Number of elements currently open.
    depth: usize,
    /// The outermost folder outline currently open.
    folder: Option<OpenFolder>,
}

/// A folder outline that is not closed yet.
struct OpenFolder {
    /// The folder's name, if the outline has one.
    name: Option<String>,
    /// Number of elements around the outline.
    depth: usize,
    /// Where the outline's tag starts.
    position: u64,
}

impl OutlineCollector {
    /// Enter the element whose tag starts at `position`.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] for a root element other than a single
    /// `<opml>`, for an invalid name or malformed attributes on any element,
    /// or for a feed in a folder whose name is too long.
    fn open(&mut self, element: &BytesStart<'_>, position: u64) -> Result<(), MetroError> {
        let name = element.name();
        let name = name.as_ref();
        if !is_xml_name(name) {
            return Err(invalid(
                position,
                format!("`{name}` is not a valid element name"),
            ));
        }
        if self.depth == 0 {
            if self.has_root {
                return Err(invalid(position, "more than one root element"));
            }
            if name != ROOT_ELEMENT {
                return Err(invalid(
                    position,
                    format!("the root element is `<{name}>`, not `<opml>`"),
                ));
            }
            self.has_root = true;
        }

        let attributes = OutlineAttributes::read(element, position)?;
        if name == "outline" {
            self.add_outline(attributes, position)?;
        }
        self.depth += 1;
        Ok(())
    }

    /// Record an outline as a feed, a failure or the current folder.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] for a feed in a folder whose name is
    /// too long.
    fn add_outline(
        &mut self,
        attributes: OutlineAttributes,
        position: u64,
    ) -> Result<(), MetroError> {
        let OutlineAttributes {
            xml_url,
            title,
            text,
        } = attributes;
        let label = match title {
            Some(title) if !title.trim().is_empty() => Some(title),
            blank => text.or(blank),
        };

        match xml_url {
            Some(url) if url.trim().is_empty() => self.parsed.failures.push(ItemFailure {
                location: Some(format!("byte {position}")),
                url: None,
                // `{:?}` escapes the control characters of the label.
                reason: match label {
                    Some(label) => format!("the outline {label:?} has an empty xmlUrl"),
                    None => "the outline has an empty xmlUrl".to_string(),
                },
            }),
            Some(url) => {
                let folder = self.folder_name()?;
                self.parsed.items.push(ImportItem {
                    url,
                    title: label,
                    folder,
                });
            }
            None if self.folder.is_none() => {
                self.folder = Some(OpenFolder {
                    name: label,
                    depth: self.depth,
                    position,
                });
            }
            None => {}
        }
        Ok(())
    }

    /// A copy of the current folder's name, for one feed.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`], at the position of the folder, if the
    /// name is longer than [`MAX_FOLDER_NAME_BYTES`].
    fn folder_name(&self) -> Result<Option<String>, MetroError> {
        let Some(OpenFolder {
            name: Some(name),
            position,
            ..
        }) = &self.folder
        else {
            return Ok(None);
        };
        if name.len() > MAX_FOLDER_NAME_BYTES {
            return Err(invalid(
                position,
                format!(
                    "the folder name has {} bytes, more than the {MAX_FOLDER_NAME_BYTES} allowed",
                    name.len()
                ),
            ));
        }
        Ok(Some(name.clone()))
    }

    /// Leave the innermost open element. The reader has already checked that
    /// there is one and that the end tag matches it.
    fn close(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        let depth = self.depth;
        self.folder.take_if(|folder| folder.depth == depth);
    }

    /// Check the XML declaration or the DOCTYPE at `position`.
    ///
    /// The reader skips their content without checking it. One that is not
    /// closed where it should be can run over a part of the document, which
    /// shows by the outlines in it. They have no place in a declaration, and
    /// none that matters in a DTD.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if it comes after the start of the root
    /// element or contains an outline.
    fn check_prolog(&self, content: &str, position: u64) -> Result<(), MetroError> {
        if self.has_root {
            return Err(invalid(
                position,
                "an XML declaration or a DOCTYPE after the start of the root element",
            ));
        }
        if content.contains("<outline") {
            return Err(invalid(
                position,
                "an outline inside the XML declaration or the DOCTYPE; its end may be missing",
            ));
        }
        Ok(())
    }

    /// Check that text found at `position` is inside the root element.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if it is not.
    fn check_text(&self, position: u64) -> Result<(), MetroError> {
        if self.depth == 0 {
            return Err(invalid(position, "text outside of the root element"));
        }
        Ok(())
    }

    /// Return what was read, once the end of the file is reached at
    /// `position`.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if the document is missing or
    /// incomplete.
    fn finish(self, position: u64) -> Result<ParsedImport, MetroError> {
        if !self.has_root {
            return Err(invalid(position, "the file has no `<opml>` element"));
        }
        if self.depth > 0 {
            return Err(invalid(
                position,
                format!(
                    "the file ends before {} of its elements are closed; it may be truncated",
                    self.depth
                ),
            ));
        }
        Ok(self.parsed)
    }
}

/// The attributes of an outline that an import uses, with their entities
/// resolved.
#[derive(Default)]
struct OutlineAttributes {
    xml_url: Option<String>,
    title: Option<String>,
    text: Option<String>,
}

impl OutlineAttributes {
    /// Read the attributes of the element whose tag starts at `position`.
    ///
    /// Names are compared without case.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if any attribute, used or not, is
    /// malformed, or if a used one is given in two spellings.
    fn read(element: &BytesStart<'_>, position: u64) -> Result<Self, MetroError> {
        let mut found = Self::default();
        for attribute in element.attributes() {
            let attribute = attribute.map_err(|error| invalid_attribute(position, &error))?;
            let name = attribute.key.as_ref();
            if !is_xml_name(name) {
                return Err(invalid(
                    position,
                    format!("`{name}` is not a valid attribute name"),
                ));
            }
            if attribute.value.contains('<') {
                // XML forbids it, but the reader lets it through. After a
                // missing quote, the value may have swallowed other outlines.
                return Err(invalid(
                    position,
                    format!("attribute `{name}` contains an unescaped `<`"),
                ));
            }
            // `resolve_xml_entity` knows the predefined entities only, whatever
            // features other crates enable on `quick-xml`. Their replacements
            // hold no further reference, hence the depth of 1.
            let value = attribute
                .normalized_value_with(XmlVersion::Implicit1_0, 1, escape::resolve_xml_entity)
                .map_err(|error| {
                    let problem = describe_reference_error(&error);
                    invalid(position, format!("attribute `{name}`: {problem}"))
                })?;

            let slot = if name.eq_ignore_ascii_case("xmlUrl") {
                &mut found.xml_url
            } else if name.eq_ignore_ascii_case("title") {
                &mut found.title
            } else if name.eq_ignore_ascii_case("text") {
                &mut found.text
            } else {
                continue;
            };
            if slot.is_some() {
                return Err(invalid(
                    position,
                    format!("duplicate attribute: `{name}` is another spelling of an earlier one"),
                ));
            }
            *slot = Some(value.into_owned());
        }
        if let Some(offset) = find_unspaced_attribute(element.attributes_raw()) {
            let start = position + 1 + element.name().as_ref().len() as u64;
            return Err(invalid(
                start + offset as u64,
                "no space between two attributes",
            ));
        }
        Ok(found)
    }
}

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
        .filter(|character| is_xml_character(*character))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::BufWriter;

    use jiff::Timestamp;

    use super::*;

    /// Wrap outlines in a complete document.
    fn document(outlines: &str) -> String {
        format!(r#"<opml version="2.0"><head/><body>{outlines}</body></opml>"#)
    }

    fn parse(text: &str) -> ParsedImport {
        parse_opml(text.as_bytes()).unwrap()
    }

    /// `(url, title, folder)` of each item, for documents without failures.
    fn items(text: &str) -> Vec<(String, Option<String>, Option<String>)> {
        let parsed = parse(text);
        assert_eq!(parsed.failures, []);
        parsed
            .items
            .into_iter()
            .map(|item| (item.url, item.title, item.folder))
            .collect()
    }

    /// The titles and folders of the items, as [`items`].
    fn title_and_folder(outlines: &str) -> Vec<(Option<String>, Option<String>)> {
        items(&document(outlines))
            .into_iter()
            .map(|(_, title, folder)| (title, folder))
            .collect()
    }

    /// An expected title or folder name.
    fn owned(text: Option<&str>) -> Option<String> {
        text.map(str::to_string)
    }

    /// Check that `bytes` are rejected at `position` for a reason containing
    /// `problem`.
    fn assert_rejected(bytes: &[u8], position: usize, problem: &str) {
        let error = parse_opml(bytes).unwrap_err();
        let context = String::from_utf8_lossy(bytes);
        let MetroError::Generic(message) = &error else {
            panic!("{context}: {error:?}");
        };
        assert!(
            message.starts_with(&format!("invalid OPML at byte {position}: ")),
            "{context}: {message}"
        );
        assert!(message.contains(problem), "{context}: {message}");
    }

    // -----------------------------------------------------------------------
    // Feeds
    // -----------------------------------------------------------------------

    #[test]
    fn test_attribute_names_are_case_insensitive() {
        for name in ["xmlUrl", "xmlurl", "XMLURL", "xmlURL"] {
            assert_eq!(
                items(&document(&format!(
                    r#"<outline Title="Blog" {name}="https://example.com/rss"/>"#
                ))),
                [(
                    "https://example.com/rss".to_string(),
                    owned(Some("Blog")),
                    None
                )],
                "{name}"
            );
        }
    }

    #[test]
    fn test_type_is_ignored() {
        for attribute in ["", r#"type="rss""#, r#"type="atom""#, r#"type="link""#] {
            let parsed = parse(&document(&format!(
                r#"<outline {attribute} xmlUrl="https://example.com/rss"/>"#
            )));
            assert_eq!(parsed.items.len(), 1, "{attribute}");
        }
    }

    #[test]
    fn test_title_is_title_else_text() {
        for (attributes, expected) in [
            (r#"title="Title" text="Text""#, owned(Some("Title"))),
            (r#"text="Text" title="Title""#, owned(Some("Title"))),
            (r#"text="Text""#, owned(Some("Text"))),
            (r#"title="" text="Text""#, owned(Some("Text"))),
            (r#"title="  " text="Text""#, owned(Some("Text"))),
            (r#"title="Title" text="""#, owned(Some("Title"))),
            // Blank titles are the engine's business.
            (r#"title=" ""#, owned(Some(" "))),
            (r#"text="""#, owned(Some(""))),
            ("", None),
        ] {
            assert_eq!(
                title_and_folder(&format!(
                    r#"<outline {attributes} xmlUrl="https://example.com/rss"/>"#
                )),
                [(expected, None)],
                "{attributes}"
            );
        }
    }

    /// Keeping either value would silently lose the other one.
    #[test]
    fn test_attribute_in_two_spellings_is_rejected() {
        for attributes in [
            r#"xmlUrl="https://a.example.com/" XMLURL="https://b.example.com/""#,
            r#"xmlUrl="u" title="A" Title="B""#,
            r#"xmlUrl="u" TEXT="A" text="A""#,
        ] {
            let text = format!("<opml><outline {attributes}/></opml>");
            assert_rejected(text.as_bytes(), 6, "duplicate");
        }
    }

    #[test]
    fn test_predefined_entities_and_character_references_are_resolved() {
        assert_eq!(
            items(&document(
                "<outline text='&lt;Q&gt; &amp; &quot;A&quot; &apos;caf&#233;&apos; &#x1F680; &amp;lt;' \
                 xmlUrl='https://example.com/?a=1&amp;b=2'/>"
            )),
            [(
                "https://example.com/?a=1&b=2".to_string(),
                owned(Some("<Q> & \"A\" 'café' 🚀 &lt;")),
                None
            )]
        );
    }

    /// The URL rules belong to the engine, so odd URLs are not judged here.
    #[test]
    fn test_urls_are_passed_through_unchanged() {
        for url in [
            "ftp://example.com/feed",
            "not a url",
            " https://EXAMPLE.com ",
        ] {
            let parsed = parse(&document(&format!(r#"<outline xmlUrl="{url}"/>"#)));
            assert_eq!(parsed.items[0].url, url);
            assert_eq!(parsed.failures, []);
        }
    }

    #[test]
    fn test_empty_url_is_a_failure_with_its_position() {
        let text = document(concat!(
            r#"<outline text="Tech">"#,
            r#"<outline text="No &quot;URL&quot;" xmlUrl=""/>"#,
            r#"<outline xmlUrl="  "></outline>"#,
            r#"<outline text="Good" xmlUrl="https://example.com/rss"/>"#,
            "</outline>",
        ));

        let parsed = parse(&text);

        let position = |tag: &str| Some(format!("byte {}", text.find(tag).unwrap()));
        assert_eq!(
            parsed.failures,
            [
                ItemFailure {
                    location: position(r#"<outline text="No"#),
                    url: None,
                    reason: r#"the outline "No \"URL\"" has an empty xmlUrl"#.to_string(),
                },
                ItemFailure {
                    location: position(r#"<outline xmlUrl="  ""#),
                    url: None,
                    reason: "the outline has an empty xmlUrl".to_string(),
                },
            ]
        );
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].title, owned(Some("Good")));
        assert_eq!(parsed.items[0].folder, owned(Some("Tech")));
    }

    #[test]
    fn test_document_without_feeds_is_empty() {
        for text in [
            "<opml/>".to_string(),
            document(""),
            document(r#"<outline text="Empty"/><outline text="A"><outline text="B"/></outline>"#),
        ] {
            assert_eq!(parse(&text), ParsedImport::default(), "{text}");
        }
    }

    // -----------------------------------------------------------------------
    // Folders
    // -----------------------------------------------------------------------

    #[test]
    fn test_folder_ends_with_its_outline() {
        assert_eq!(
            title_and_folder(
                r#"<outline text="1" xmlUrl="u"/>
                   <outline text="A"><outline text="2" xmlUrl="u"/></outline>
                   <outline text="3" xmlUrl="u"/>
                   <outline text="Empty"/>
                   <outline text="4" xmlUrl="u"/>
                   <outline text="B"><outline text="C"/><outline text="5" xmlUrl="u"/></outline>"#
            ),
            [
                (owned(Some("1")), None),
                (owned(Some("2")), owned(Some("A"))),
                (owned(Some("3")), None),
                (owned(Some("4")), None),
                (owned(Some("5")), owned(Some("B"))),
            ]
        );
    }

    #[test]
    fn test_folder_name_is_title_else_text() {
        for (attributes, expected) in [
            (r#"title="Title" text="Text""#, owned(Some("Title"))),
            (r#"title="" text="R &amp; D""#, owned(Some("R & D"))),
            // The engine rejects blank names.
            (r#"text=" ""#, owned(Some(" "))),
            ("", None),
        ] {
            assert_eq!(
                title_and_folder(&format!(
                    r#"<outline {attributes}><outline xmlUrl="u"/></outline>"#
                )),
                [(None, expected)],
                "{attributes}"
            );
        }
    }

    /// A feed outline is never a folder, with or without a usable URL.
    #[test]
    fn test_feed_nested_in_a_feed_keeps_the_outer_folder() {
        let nested =
            r#"<outline text="Outer" xmlUrl="u"><outline text="Inner" xmlUrl="u"/></outline>"#;
        assert_eq!(
            title_and_folder(nested),
            [(owned(Some("Outer")), None), (owned(Some("Inner")), None)]
        );
        assert_eq!(
            title_and_folder(&format!(r#"<outline text="A">{nested}</outline>"#)),
            [
                (owned(Some("Outer")), owned(Some("A"))),
                (owned(Some("Inner")), owned(Some("A")))
            ]
        );
        // A folder inside a feed is the outermost folder of what it holds.
        assert_eq!(
            title_and_folder(
                r#"<outline text="Outer" xmlUrl="u"><outline text="B"><outline xmlUrl="u"/></outline></outline>"#
            ),
            [(owned(Some("Outer")), None), (None, owned(Some("B")))]
        );

        let parsed = parse(&document(
            r#"<outline text="Bad" xmlUrl=""><outline text="Inner" xmlUrl="u"/></outline>"#,
        ));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].folder, None);
    }

    #[test]
    fn test_folder_name_length_is_limited() {
        let folder = |name: &str| {
            format!(
                r#"<opml><outline text="{name}"><outline text="B"><outline xmlUrl="u"/></outline></outline></opml>"#
            )
        };
        // The limit applies to the name, not to its escaped form.
        let longest = format!("{}&amp;", "x".repeat(MAX_FOLDER_NAME_BYTES - 1));
        let expected = longest.replace("&amp;", "&");
        assert_eq!(items(&folder(&longest))[0].2, Some(expected));

        // Two bytes per character.
        let too_long = "é".repeat(MAX_FOLDER_NAME_BYTES / 2 + 1);
        assert_rejected(
            folder(&too_long).as_bytes(),
            6,
            "folder name has 1002 bytes",
        );
    }

    /// The names of nested folders and of outlines without feeds are not
    /// copied to any feed.
    #[test]
    fn test_long_text_that_names_no_folder_is_accepted() {
        let long = "x".repeat(MAX_FOLDER_NAME_BYTES + 1);
        assert_eq!(
            title_and_folder(&format!(
                r#"<outline text="{long}"/><outline text="A"><outline text="{long}"><outline text="{long}" xmlUrl="u"/></outline></outline>"#
            )),
            [(owned(Some(&long)), owned(Some("A")))]
        );
    }

    #[test]
    fn test_self_closing_and_paired_tags_are_equivalent() {
        let short = r#"<outline text="E"/><outline text="A"><outline text="F" xmlUrl="u"/></outline><outline text="G" xmlUrl="u"/>"#;
        let long = short.replace("/>", "></outline>");
        assert_ne!(short, long);
        assert_eq!(items(&document(short)), items(&document(&long)));
    }

    #[test]
    fn test_unknown_elements_are_transparent() {
        assert_eq!(
            title_and_folder(
                r#"<outline text="A"><x:group><!-- note --><outline text="F" xmlUrl="u"/>text &amp; &#33;<![CDATA[<outline xmlUrl="no"/>]]></x:group></outline>"#
            ),
            [(owned(Some("F")), owned(Some("A")))]
        );
    }

    #[test]
    fn test_deep_nesting_does_not_exhaust_the_stack() {
        const DEPTH: usize = 200_000;
        let text = document(&format!(
            r#"<outline text="Top">{}<outline xmlUrl="u"/>{}</outline>"#,
            r#"<outline text="x">"#.repeat(DEPTH),
            "</outline>".repeat(DEPTH),
        ));
        assert_eq!(items(&text), [("u".to_string(), None, owned(Some("Top")))]);
    }

    // -----------------------------------------------------------------------
    // Encoding
    // -----------------------------------------------------------------------

    #[test]
    fn test_byte_order_mark_is_accepted_and_counted_in_positions() {
        let text = format!("\u{feff}<?xml version=\"1.0\"?>{}", document(""));
        assert_eq!(parse(&text), ParsedImport::default());

        assert_eq!(parse(&format!("\u{feff}{text}")), ParsedImport::default());

        assert_rejected("\u{feff}<rss/>".as_bytes(), 3, "`<rss>`");
        assert_rejected("\u{feff}\u{feff}<rss/>".as_bytes(), 6, "`<rss>`");
        assert_rejected("\u{feff}<opml></body>".as_bytes(), 9, "</body>");
        assert_rejected("\u{feff}".as_bytes(), 3, "no `<opml>` element");
    }

    #[test]
    fn test_other_encoding_is_rejected_unless_the_bytes_are_utf8() {
        let declared = |title: &str| {
            format!(
                r#"<?xml version="1.0" encoding="ISO-8859-1"?>{}"#,
                document(&format!(r#"<outline text="{title}" xmlUrl="u"/>"#))
            )
        };
        assert_eq!(items(&declared("Cafe"))[0].1, owned(Some("Cafe")));
        assert_eq!(items(&declared("Café"))[0].1, owned(Some("Café")));

        // "é" is the single byte 0xE9 in ISO-8859-1.
        let mut latin1 = declared("Caf?").into_bytes();
        let position = latin1.windows(4).position(|w| w == b"Caf?").unwrap() + 3;
        latin1[position] = 0xE9;
        assert_rejected(&latin1, position, "not UTF-8");

        let utf16: Vec<u8> = "\u{feff}"
            .chars()
            .chain(document("").chars())
            .flat_map(|c| u16::try_from(u32::from(c)).unwrap().to_le_bytes())
            .collect();
        assert_rejected(&utf16, 0, "UTF-16");
    }

    // -----------------------------------------------------------------------
    // Entities
    // -----------------------------------------------------------------------

    /// Prefix `document` with a DTD whose last entity would expand to 10^10
    /// characters.
    fn with_entity_bomb(document: &str) -> String {
        let dtd: Vec<String> = (1..10)
            .map(|level| {
                let nested = format!("&e{};", level - 1).repeat(10);
                format!(r#"<!ENTITY e{level} "{nested}">"#)
            })
            .collect();
        format!(
            r#"<?xml version="1.0"?><!DOCTYPE opml [<!ENTITY e0 "0123456789">{}]>{document}"#,
            dtd.concat()
        )
    }

    /// Expanding the entities would need 10 GB, so finishing at all shows that
    /// they are not.
    #[test]
    fn test_dtd_entities_are_never_expanded() {
        let feed = r#"<outline text="Feed" xmlUrl="u"/>"#;
        assert_eq!(items(&with_entity_bomb(&document(feed))).len(), 1);

        for used in [
            document(&format!(r#"{feed}<outline text="&e9;" xmlUrl="u"/>"#)),
            document(&format!(r#"{feed}<outline xmlUrl="&e9;"/>"#)),
            document(&format!("{feed}<note>&e9;</note>")),
        ] {
            let text = with_entity_bomb(&used);
            let position = if used.contains("<note>") {
                text.find("&e9;</note>").unwrap()
            } else {
                text.rfind("<outline").unwrap()
            };
            assert_rejected(text.as_bytes(), position, "e9");
        }
    }

    #[test]
    fn test_undefined_entities_and_invalid_references_are_rejected() {
        for reference in [
            "&nbsp;",
            "&eacute;",
            "&unknown;",
            "&#0;",
            "&#xD800;",
            "&#x;",
            "& ",
        ] {
            for text in [
                format!(r#"<opml><outline text="{reference}" xmlUrl="u"/></opml>"#),
                // An attribute that is not used, on an element that is not either.
                format!(r#"<opml><outline xmlUrl="u"/><x y="{reference}"/></opml>"#),
                format!(r#"<opml><outline xmlUrl="u"/>{reference}</opml>"#),
            ] {
                let error = parse_opml(text.as_bytes()).unwrap_err();
                assert!(matches!(error, MetroError::Generic(_)), "{text}");
            }
        }

        for (value, problem) in [
            ("a &nbsp;", "attribute `text`: undefined entity `&nbsp;`"),
            ("a & b", "attribute `text`: `&` without a closing `;`"),
        ] {
            let text = format!(r#"<opml><outline text="{value}"/></opml>"#);
            let error = parse_opml(text.as_bytes()).unwrap_err().to_string();
            assert!(
                error.ends_with(&format!("invalid OPML at byte 6: {problem}")),
                "{error}"
            );
        }
    }

    /// A DTD may use every kind of markup that contains `>`, quotes or `]`.
    #[test]
    fn test_valid_doctype_is_skipped() {
        let feed = document(r#"<outline xmlUrl="u"/>"#);
        for doctype in [
            "<!DOCTYPE opml>",
            r#"<!DOCTYPE opml SYSTEM "http://example.com/opml.dtd">"#,
            r#"<!DOCTYPE opml PUBLIC "-//Example//DTD OPML//EN" 'opml.dtd' [ ]>"#,
            r#"<!DOCTYPE opml [<!ELEMENT outline (outline*)><!-- it's > ] --><!ATTLIST outline text CDATA ">"><?x ]> ?>]>"#,
        ] {
            let text = format!("<?xml version=\"1.0\"?>\n{doctype}{feed}");
            assert_eq!(items(&text).len(), 1, "{doctype}");
        }
    }

    // -----------------------------------------------------------------------
    // Rejected files
    // -----------------------------------------------------------------------

    #[test]
    fn test_file_without_a_document_is_rejected() {
        for text in ["", " \n", "<?xml version=\"1.0\"?>", "<!-- <opml/> -->"] {
            assert_rejected(text.as_bytes(), text.len(), "no `<opml>` element");
        }
    }

    #[test]
    fn test_other_documents_are_rejected() {
        for (text, position, problem) in [
            (
                "<!DOCTYPE html><html lang=en>",
                15,
                "`<html>`, not `<opml>`",
            ),
            (r#"<rss version="2.0"/>"#, 0, "`<rss>`, not `<opml>`"),
            ("<OPML></OPML>", 0, "`<OPML>`, not `<opml>`"),
            (r#"<outline xmlUrl="u"/>"#, 0, "`<outline>`, not `<opml>`"),
            (r#"{"subscriptions": []}"#, 0, "text outside"),
            ("Channel Id,Channel Url\n", 0, "text outside"),
            ("<opml/>trailing", 7, "text outside"),
            ("<opml/>&amp;", 7, "text outside"),
            ("<opml/><![CDATA[x]]>", 7, "text outside"),
            ("<opml/><opml/>", 7, "more than one root"),
        ] {
            assert_rejected(text.as_bytes(), position, problem);
        }
    }

    #[test]
    fn test_malformed_xml_is_rejected_at_its_position() {
        let feed = r#"<opml><outline xmlUrl="u"/>"#;
        for (rest, offset, problem) in [
            ("</body></opml>", 0, "</body>"),
            ("</opml></opml>", 7, "</opml>"),
            ("<outline text=\"A\"></opml>", 18, "</opml>"),
            ("<outline text=\"A", 0, "not closed"),
            ("<!-- comment", 0, "not closed"),
            ("<outline text=A/></opml>", 14, "not in quotes"),
            ("<outline text=/></opml>", 14, "no value"),
            ("<outline text/></opml>", 13, "not followed by `=`"),
            (
                "<outline =\"A\" text=\"B\"/></opml>",
                14,
                "not followed by `=`",
            ),
            ("<outline text=\"A\" text=\"B\"/></opml>", 18, "duplicate"),
            ("<outline a='\"' text=\"A\"Url='v'/></opml>", 23, "no space"),
            ("<outline text=\"a < b\"/></opml>", 0, "unescaped `<`"),
            // Missing quotes make the value run over the next outline.
            (
                "<outline text=\"A/><outline xmlUrl='v'/><outline text=\" xmlUrl=\"u\"/></opml>",
                0,
                "unescaped `<`",
            ),
        ] {
            let text = format!("{feed}{rest}");
            assert_rejected(text.as_bytes(), feed.len() + offset, problem);
        }
    }

    /// Damage that `quick-xml` reads as harmless markup, hiding the outline
    /// `lost`, although the tags of the document match.
    #[test]
    fn test_damage_that_hides_an_outline_is_rejected() {
        let before = r#"<opml><outline xmlUrl="u"/>"#;
        let after = r#"<outline xmlUrl="v"/></opml>"#;
        for (damaged, problem) in [
            // Comments that run up to the end of the next one.
            (r#"<!-- one <outline xmlUrl="lost"/><!-- two -->"#, "`--`"),
            (r#"<!-- a-b <outline xmlUrl="lost"/><!-- two -->"#, "`--`"),
            (r#"<!--><outline xmlUrl="lost"/><!-- two -->"#, "`--`"),
            (r#"<!-- <outline xmlUrl="lost"/> --->"#, "`--`"),
            // Element names.
            (r#"<outlinexmlUrl="lost"/>"#, "element name"),
            (r#"<outline/xmlUrl="lost"/>"#, "element name"),
            (r#"<outline"x" xmlUrl="lost"/>"#, "element name"),
            (r#"<outline,xmlUrl="lost"/>"#, "element name"),
            (r#"<outline<outline xmlUrl="lost"/>"#, "element name"),
            ("<outline\u{a0}xmlUrl=\"lost\"/>", "element name"),
            ("<outline\u{200b} xmlUrl=\"lost\"/>", "element name"),
            ("<outline\u{c} xmlUrl=\"lost\"/>", "element name"),
            (r#"< outline xmlUrl="lost"/>"#, "element name"),
            (r#"<><outline xmlUrl="lost"/></>"#, "element name"),
            (r#"<-outline xmlUrl="lost"/>"#, "element name"),
            (
                r#"<outlinetext="A"><outline xmlUrl="lost"/></outlinetext="A">"#,
                "element name",
            ),
            // Attribute names.
            (r#"<outline text="a"/xmlUrl="lost"/>"#, "attribute name"),
            (r#"<outline text="a",xmlUrl="lost"/>"#, "attribute name"),
            (r#"<outline -xmlUrl="lost"/>"#, "attribute name"),
            (
                "<outline text=\"a\"\u{a0}xmlUrl=\"lost\"/>",
                "attribute name",
            ),
            ("<outline \u{200b}xmlUrl=\"lost\"/>", "attribute name"),
            ("<outline \u{b}xmlUrl=\"lost\"/>", "attribute name"),
            // Text where a tag should start.
            ("\u{1}outline xmlUrl=\"lost\"/>", "XML forbids"),
            (r#"&#1;outline xmlUrl="lost"/>"#, "not a character"),
            (r#"]]>outline xmlUrl="lost"/>"#, "`]]>` in the text"),
            // Processing instructions and declarations.
            ("<?a ?\u{1}<outline xmlUrl=\"lost\"/><?b?>", "XML forbids"),
            (r#"<? <outline xmlUrl="lost"/> ?>"#, "instruction name"),
            (r#"<?<outline xmlUrl="lost"/>?>"#, "instruction name"),
            (r#"<?XML <outline xmlUrl="lost"/> ?>"#, "instruction name"),
            (r#"<?xml <outline xmlUrl="lost"/> ?>"#, "after the start"),
            (
                r#"<!DOCTYPE x [<outline xmlUrl="lost"/>]>"#,
                "after the start",
            ),
            // End tags.
            (
                r#"<outline text="A"></outline xmlUrl="lost">"#,
                "</outline xmlUrl",
            ),
            (
                r#"<outline text="A"></outline <outline xmlUrl="lost"/>"#,
                "</outline <outline",
            ),
        ] {
            let text = format!("{before}{damaged}{after}");
            let offset = damaged.find("</outline ").unwrap_or(0);
            assert_rejected(text.as_bytes(), before.len() + offset, problem);
        }
    }

    /// Damage before the root element can hide a whole document.
    #[test]
    fn test_damaged_prolog_that_hides_an_outline_is_rejected() {
        let lost = document(r#"<outline xmlUrl="lost"/>"#);
        for (prolog, problem) in [
            (
                format!(r#"<?xml version="1.0">{lost}<?x?>"#),
                "an outline inside",
            ),
            (format!("<!DOCTYPE opml [{lost}]>"), "an outline inside"),
            (
                format!(r#"<!DOCTYPE opml SYSTEM "opml.dtd>{lost}<!-- " -->"#),
                "an outline inside",
            ),
            (format!("<!-- {lost}<!-- -->"), "`--`"),
            (format!("<? {lost}?>"), "instruction name"),
        ] {
            let text = format!("{prolog}{}", document(r#"<outline xmlUrl="u"/>"#));
            assert_rejected(text.as_bytes(), 0, problem);
        }
    }

    #[test]
    fn test_valid_names_and_comments_are_accepted() {
        let text = concat!(
            "<?xml version='1.0' encoding='UTF-8' standalone='yes'?>\n",
            "<?xml-stylesheet type='text/xsl' href='a.xsl'?><!----><!-- a - b -> c > -->\n",
            "<opml version='2.0' xmlns:rssr='http://example.com/'><head><été-1.0_b/></head><body>",
            "<!-- <outline xmlUrl='commented out'/> --><?php echo '<outline/>' ?>",
            "<outline\n\ttext = 'A' rssr:x='1' _a-b.c2='' 名前='x' a\u{b7}='' xmlUrl='u' ></outline >",
            "</body></opml>\n<!-- end --><?end?>\n",
        );
        assert_eq!(items(text), [("u".to_string(), owned(Some("A")), None)]);
    }

    /// Such a title is not valid XML, but nothing is missing from the import.
    #[test]
    fn test_control_character_in_a_title_is_tolerated() {
        assert_eq!(
            title_and_folder("<outline text='A\u{8}B' xmlUrl='u'/>"),
            [(owned(Some("A\u{8}B")), None)]
        );
    }

    /// Both kinds of messages can end up on a terminal.
    #[test]
    fn test_messages_hold_no_control_characters() {
        // Both start a terminal sequence, and XML allows only the second one.
        for (text, escaped) in [
            ("<\u{1b}[2J/>", r"\u{1b}[2J"),
            ("<opml \u{1b}[2J='x'/>", r"\u{1b}[2J"),
            ("<\u{9b}2J/>", r"\u{9b}2J"),
            ("<opml></\u{9b}2J>", r"\u{9b}2J"),
            ("<opml>&\u{9b}2J;</opml>", r"\u{9b}2J"),
            ("<opml x='&\u{9b}2J;'/>", r"\u{9b}2J"),
            ("<opml><?\u{9b}2J?></opml>", r"\u{9b}2J"),
        ] {
            let message = parse_opml(text.as_bytes()).unwrap_err().to_string();
            assert!(!message.contains(char::is_control), "{message:?}");
            assert!(message.contains(escaped), "{message}");
        }

        let parsed = parse("<opml><outline text='&#27;[2J\u{9b}' xmlUrl=''/></opml>");
        assert_eq!(
            parsed.failures[0].reason,
            r#"the outline "\u{1b}[2J\u{9b}" has an empty xmlUrl"#
        );
    }

    /// Whatever the place a file is cut at, the feeds before it are not
    /// imported as if they were all of them.
    #[test]
    fn test_truncated_file_is_rejected_wherever_it_ends() {
        let text = document(
            r#"<outline text="A &amp; B"><outline text="F" xmlUrl="u"/></outline><!-- end -->"#,
        );
        assert!(parse_opml(text.as_bytes()).is_ok());
        for end in 0..text.len() {
            let error = parse_opml(&text.as_bytes()[..end]).unwrap_err();
            assert!(
                matches!(&error, MetroError::Generic(message) if message.contains("at byte")),
                "{end}: {error}"
            );
        }

        let text = r#"<opml><body><outline xmlUrl="u"/>"#;
        assert_rejected(text.as_bytes(), text.len(), "before 2 of its elements");
    }

    // -----------------------------------------------------------------------
    // Writer
    // -----------------------------------------------------------------------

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
        let expected: String = text.chars().filter(|c| is_xml_character(*c)).collect();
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

    /// The feeds of a folder with a blank name could not be imported, while a
    /// blank title is replaced by the one the feed declares.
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

    /// Cutting the name could merge two folders, so only Metro's own import
    /// suffers from its limit.
    #[test]
    fn test_overlong_folder_name_is_written_in_full() {
        let name = "a".repeat(MAX_FOLDER_NAME_BYTES + 1);
        let document = write(&tree(
            Vec::new(),
            vec![folder(&name, vec![feed("Blog", "https://example.com/rss")])],
        ));

        assert!(document.contains(&format!(r#"text="{name}""#)));
        assert!(parse_opml(document.as_bytes()).is_err());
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

/// Tests on the shared OPML files, alone and through the import engine.
#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use rusqlite::Connection;

    use super::*;
    use crate::{
        feed_sync::test_support::{self, MockFetcher},
        interchange::{self, ImportOptions, ImportReport},
        models::{FeedKind, FolderKind},
        store::folders,
        test_utils,
    };

    fn load(name: &str) -> Vec<u8> {
        test_utils::load_fixture(name).unwrap()
    }

    /// `(url, title, folder)` of each item of a fixture without failures.
    fn items(name: &str) -> Vec<(String, Option<String>, Option<String>)> {
        let parsed = parse_opml(&load(name)).unwrap();
        assert_eq!(parsed.failures, []);
        parsed
            .items
            .into_iter()
            .map(|item| (item.url, item.title, item.folder))
            .collect()
    }

    fn item(
        url: &str,
        title: Option<&str>,
        folder: Option<&str>,
    ) -> (String, Option<String>, Option<String>) {
        (
            url.to_string(),
            title.map(str::to_string),
            folder.map(str::to_string),
        )
    }

    /// Parse and import a file whose URLs all serve an RSS feed titled
    /// "Feed Name".
    fn import(conn: &mut Connection, bytes: &[u8]) -> ImportReport {
        let fetcher = MockFetcher::new(|url, _, _| {
            Ok(test_support::modified(
                FeedKind::Rss,
                Some("Feed Name"),
                None,
                vec![test_support::entry(&format!("{url}#1"), None)],
            ))
        });
        interchange::import_feeds(
            conn,
            &fetcher,
            parse_opml(bytes).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap()
    }

    /// `(title, folder)` of each added feed.
    fn added(report: &ImportReport) -> Vec<(&str, &str)> {
        report
            .added
            .iter()
            .map(|feed| (feed.title.as_str(), feed.folder.as_str()))
            .collect()
    }

    /// Names of the stored feed folders, sorted.
    fn feed_folders(conn: &Connection) -> Vec<String> {
        folders::list_folders(conn, FolderKind::Feeds)
            .unwrap()
            .into_iter()
            .map(|folder| folder.name)
            .collect()
    }

    #[test]
    fn test_top_level_feeds_and_one_folder() {
        assert_eq!(
            items("import/subscriptions.opml"),
            [
                item(
                    "https://news.example.com/rss.xml",
                    Some("Example News"),
                    None
                ),
                item(
                    "https://qa.example.org/feed?format=atom&lang=en",
                    Some("Q & A: \"Why?\" — it's <here>"),
                    None
                ),
                item(
                    "https://compilers.example.com/feed.xml",
                    Some("Compilers Weekly"),
                    Some("Tech")
                ),
                item(
                    "https://cafe.example.net/atom.xml",
                    Some("Café réseau"),
                    Some("Tech")
                ),
                item("https://untitled.example.com/feed.json", None, Some("Tech")),
            ]
        );
    }

    #[test]
    fn test_nested_folders_collapse_into_the_outermost() {
        assert_eq!(
            items("import/subscriptions-nested.opml"),
            [
                item("https://deep.example.com/rss", Some("Deep"), Some("A")),
                item("https://deeper.example.com/rss", Some("Deeper"), Some("A")),
                item(
                    "https://shallow.example.com/rss",
                    Some("Shallow"),
                    Some("A")
                ),
                item("https://after.example.com/rss", Some("After"), None),
            ]
        );
    }

    #[test]
    fn test_truncated_file_is_rejected() {
        let bytes = load("import/subscriptions-broken.opml");

        let error = parse_opml(&bytes).unwrap_err();

        assert_eq!(error.exit_code(), 1);
        let message = error.to_string();
        assert!(
            message.contains(&format!("at byte {}", bytes.len())),
            "{message}"
        );
        assert!(message.contains("truncated"), "{message}");
    }

    #[test]
    fn test_import_stores_feeds_in_their_folders() {
        let mut conn = test_utils::test_conn();

        let report = import(&mut conn, &load("import/subscriptions.opml"));

        assert!(report.exit_status().is_ok());
        assert_eq!(
            added(&report),
            [
                ("Example News", "Unsorted"),
                ("Q & A: \"Why?\" — it's <here>", "Unsorted"),
                ("Compilers Weekly", "Tech"),
                ("Café réseau", "Tech"),
                // The file gives no title, so the feed's own one is used.
                ("Feed Name", "Tech"),
            ]
        );
        assert_eq!(test_support::row_count(&conn, "feeds"), 5);
        assert_eq!(feed_folders(&conn), ["Tech", "Unsorted"]);
    }

    #[test]
    fn test_import_creates_neither_nested_nor_empty_folders() {
        let mut conn = test_utils::test_conn();

        let report = import(&mut conn, &load("import/subscriptions-nested.opml"));

        assert_eq!(
            added(&report),
            [
                ("Deep", "A"),
                ("Deeper", "A"),
                ("Shallow", "A"),
                ("After", "Unsorted"),
            ]
        );
        assert_eq!(feed_folders(&conn), ["A", "Unsorted"]);
    }

    #[test]
    fn test_import_reports_unusable_urls_and_imports_the_rest() {
        let mut conn = test_utils::test_conn();

        let report = import(
            &mut conn,
            br#"<opml><body>
                <outline text="Ftp" xmlUrl="ftp://example.com/feed"/>
                <outline text="Good" xmlUrl="https://example.com/rss"/>
                <outline text="Empty" xmlUrl=""/>
            </body></opml>"#,
        );

        assert_eq!(added(&report), [("Good", "Unsorted")]);
        assert_eq!(report.failed.len(), 2);
        assert!(report.failed[0].reason.contains("empty xmlUrl"));
        assert!(report.failed[0].location.is_some());
        assert_eq!(
            report.failed[1].url.as_deref(),
            Some("ftp://example.com/feed")
        );
        assert!(report.failed[1].reason.contains("only http and https"));
        assert_eq!(report.exit_status().unwrap_err().exit_code(), 5);
    }
}

/// Exports read back through the import engine. They are here, and not next to
/// the export, because the reader and the writer have to agree.
#[cfg(all(test, feature = "test-utils"))]
mod round_trip_tests {
    use rusqlite::Connection;

    use super::*;
    use crate::{
        feed_sync::test_support::{self, MockFetcher},
        http::client::FetchResult,
        interchange::{self, ExportSummary, ImportOptions},
        models::{FeedKind, FolderKind},
        store::{feeds, folders},
        test_utils,
    };

    const CHANNEL_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

    /// Answer any URL with a feed whose format depends on the URL.
    fn serve(url: &str) -> FetchResult {
        let kind = if url.contains("atom") || url.contains("youtube") {
            FeedKind::Atom
        } else if url.contains("json") {
            FeedKind::Json
        } else {
            FeedKind::Rss
        };
        test_support::modified(
            kind,
            Some("Declared Title"),
            None,
            vec![test_support::entry(&format!("{url}#1"), None)],
        )
    }

    fn import(conn: &mut Connection, parsed: ParsedImport) {
        let fetcher = MockFetcher::new(|url, _, _| Ok(serve(url)));
        let options = ImportOptions::default();
        let report = interchange::import_feeds(conn, &fetcher, parsed, &options).unwrap();
        assert_eq!(report.failed, []);
        assert_eq!(report.skipped, []);
    }

    /// URL, title, kind and folder of every feed.
    fn subscriptions(conn: &Connection) -> Vec<(String, String, FeedKind, String)> {
        feeds::list_feeds(conn, None)
            .unwrap()
            .into_iter()
            .map(|feed| {
                let info = feeds::get_feed_info(conn, feed.id).unwrap();
                (info.url, info.title, info.kind, info.folder_name)
            })
            .collect()
    }

    #[test]
    fn test_export_imports_into_the_same_subscriptions() {
        let items = [
            (
                "https://rss.example.com/feed?a=1&b=2",
                "Q & A: <\"it's\">",
                None,
            ),
            (
                "https://atom.example.com/feed",
                "Two\nlines\tand a tab",
                None,
            ),
            (
                "https://json.example.com/feed",
                "Café 日本 🚇",
                Some("Tech"),
            ),
            (CHANNEL_FEED, "A channel", Some("Vidéos & <co>")),
            ("https://tab.example.com/feed", "tech", Some("With\ttab")),
        ];
        let mut original = test_utils::test_conn();
        import(
            &mut original,
            ParsedImport {
                items: items
                    .into_iter()
                    .map(|(url, title, folder)| ImportItem {
                        url: url.to_string(),
                        title: Some(title.to_string()),
                        folder: folder.map(str::to_string),
                    })
                    .collect(),
                failures: Vec::new(),
            },
        );
        folders::create_folder(&mut original, "Empty", FolderKind::Feeds).unwrap();

        let mut document = Vec::new();
        let summary = interchange::export_feeds_opml(&mut original, &mut document).unwrap();
        let mut copy = test_utils::test_conn();
        import(&mut copy, parse_opml(&document).unwrap());

        assert_eq!(
            summary,
            ExportSummary {
                feeds: 5,
                folders: 3
            }
        );
        let expected = subscriptions(&original);
        assert_eq!(expected.len(), 5);
        let kinds: Vec<FeedKind> = expected.iter().map(|(_, _, kind, _)| *kind).collect();
        for kind in [
            FeedKind::Rss,
            FeedKind::Atom,
            FeedKind::Json,
            FeedKind::Youtube,
        ] {
            assert!(kinds.contains(&kind), "{kind:?}");
        }
        assert_eq!(subscriptions(&copy), expected);
    }
}
