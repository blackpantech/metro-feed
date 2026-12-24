//! The `subscriptions.csv` of a Google Takeout export: the channels a
//! `YouTube` account is subscribed to.
//!
//! [`parse_takeout`] forgives a row that names no channel, but not a file
//! whose rows cannot be told apart, because a damaged file must not turn into
//! a silently partial import.
//!
//! # Accepted format
//!
//! - Every row has exactly three cells separated by commas: the channel id,
//!   the channel URL and the channel title. They are read by position, since
//!   Google translates the header.
//! - The first row that is not blank is the header, and is skipped, unless its
//!   id or its URL holds a valid channel id. As a translated header can be any
//!   text, a file without a header whose first row has neither loses that row,
//!   which names no usable channel anyway. No later row is taken for a header.
//! - A row without a valid id falls back to its URL, if that one holds an id.
//!   When both are valid but name different channels, the id wins. A row with
//!   neither becomes an [`ItemFailure`], also when all its cells are blank
//!   (`,,`).
//! - Blank lines are ignored, and so are lines holding only whitespace. Lines
//!   end with LF, CRLF or CR.
//! - Whitespace around an id or a URL is ignored. Titles are returned as
//!   written, blank ones included: what a title may be is the engine's
//!   business.
//! - A cell in double quotes can hold commas, line breaks, and quotes written
//!   twice. A quote inside a cell that does not start with one is plain text.
//!
//! The text must be UTF-8, with or without a byte order mark.
//!
//! # Row numbers
//!
//! Rows are numbered from 1 as a spreadsheet shows them: the header and the
//! blank lines count, and a row whose title spans several lines counts once.
//! Without such a title, the row number is the line number in a text editor.
//!
//! # Errors
//!
//! A file that is not UTF-8, has a row with another number of cells, or has
//! damaged quotes is rejected as a whole with a [`MetroError::Generic`] naming
//! one position: the row, or the byte (counted from 0) for the encoding.
//!
//! The `csv` crate accepts any text, so quotes are checked here. When a closing
//! quote is missing, it reads the rows that follow as a part of the title, up
//! to the next quote or the end of the file. The signs of that are:
//!
//! - a quoted cell that is still open at the end of the file, as in a truncated
//!   download;
//! - text between a closing quote and the next comma or line break: that quote
//!   was meant to open another cell;
//! - a line inside a cell that starts with a channel id and a comma.
//!
//! A cut that leaves a well-formed last row, such as one between two rows or
//! inside an unquoted title, cannot be detected. The rows still in the file are
//! all read then.
//!
//! Nor can a missing closing quote when every row it swallows has a damaged id
//! and the next quote ends a cell: that looks like a title in several lines.
//! The swallowed rows are lost then, even those whose URL holds an id.
//!
//! Messages quote the file, so control characters are escaped in them: they
//! cannot drive the terminal the message is printed on.

use std::fmt::Display;

use csv::{Reader, ReaderBuilder, StringRecord};

use crate::{
    MetroError,
    interchange::{
        formats::text,
        model::{ImportItem, ItemFailure, ParsedImport},
    },
    youtube::{self, ChannelId, YoutubeInput},
};

/// The characters that end a line, alone or as CRLF.
const LINE_BREAKS: [char; 2] = ['\r', '\n'];

/// Whether the text is CSV whose first row, or second one if the first is a
/// header, starts with a channel id.
///
/// For the detection of the format, which gives the text up to the first byte
/// that is not UTF-8, without byte order marks.
///
/// The other cells are not checked: the parser has a precise message for a
/// file with other columns.
pub(in crate::interchange) fn is_takeout(content: &str) -> bool {
    let mut reader = csv_reader(content);
    // One record for all rows: the iterator of the reader would copy each one,
    // and a row can be as large as the file.
    let mut row = StringRecord::new();
    let mut rows_left = 2;
    while rows_left > 0 && matches!(reader.read_record(&mut row), Ok(true)) {
        if is_blank(&row) {
            continue;
        }
        if row.get(0).is_some_and(|cell| parse_id(cell).is_some()) {
            return true;
        }
        rows_left -= 1;
    }
    false
}

/// A reader of every row of a CSV text, whatever their number of cells.
fn csv_reader(content: &str) -> Reader<&[u8]> {
    ReaderBuilder::new()
        // By default the first row is dropped as a header.
        .has_headers(false)
        // The number of cells is checked by the parser. The reader would only
        // compare it with that of the first row, and refuse blank lines that
        // hold spaces.
        .flexible(true)
        .from_reader(content.as_bytes())
}

/// Whether a row is a blank line. The CSV reader itself skips those that are
/// empty, but not those that hold spaces.
fn is_blank(row: &StringRecord) -> bool {
    row.len() == 1 && row[0].trim().is_empty()
}

/// Read the subscriptions of a Google Takeout `subscriptions.csv`.
///
/// The module documentation describes the accepted format. Channels are
/// returned in file order, as their canonical feed URL with the title the file
/// gives, and without a folder. An empty file or one with only a header holds
/// no subscription, which is not an error.
///
/// # Errors
///
/// Returns [`MetroError::Generic`], naming the position, if the file is not
/// UTF-8, if a row (the header included) does not have exactly three cells, or
/// if a quoted cell is not closed, is followed by text, or has swallowed
/// another row.
pub fn parse_takeout(bytes: &[u8]) -> Result<ParsedImport, MetroError> {
    let content = text::decode_utf8(bytes)
        .map_err(|offset| invalid(format_args!("byte {offset}"), text::encoding_problem(bytes)))?;

    let mut rows = RowReader::new(content);
    let mut parsed = ParsedImport::default();
    let mut may_be_header = true;
    while let Some(row) = rows.next_row()? {
        let channel = find_channel(&row);
        let is_header = may_be_header && channel.is_err();
        may_be_header = false;
        if is_header {
            continue;
        }
        match channel {
            Ok(id) => parsed.items.push(ImportItem {
                url: youtube::canonical_feed_url(&id),
                title: Some(row.title.to_string()),
                folder: None,
            }),
            Err(reason) => parsed.failures.push(ItemFailure {
                location: Some(format!("row {}", row.number)),
                url: Some(row.url)
                    .filter(|url| !url.trim().is_empty())
                    .map(str::to_string),
                reason,
            }),
        }
    }
    Ok(parsed)
}

/// The error for a file that is rejected as a whole.
///
/// `problem` may quote the file as is: control characters are escaped here,
/// once for all messages.
fn invalid(position: impl Display, problem: impl Display) -> MetroError {
    let problem = text::escape_controls(&problem.to_string());
    MetroError::Generic(format!("invalid Takeout CSV at {position}: {problem}"))
}

/// The channel id a cell holds, if it is a valid one.
fn parse_id(cell: &str) -> Option<ChannelId> {
    cell.trim().parse().ok()
}

/// The channel a row names, by its id or else by its URL.
///
/// # Errors
///
/// Returns the reason why neither can be used.
fn find_channel(row: &Row<'_>) -> Result<ChannelId, String> {
    if let Some(id) = parse_id(row.id) {
        return Ok(id);
    }
    let problem = match youtube::classify_input(row.url) {
        Ok(YoutubeInput::ChannelId(id)) => return Ok(id),
        // Finding the id behind a name takes a request, which parsers never
        // make.
        Ok(YoutubeInput::Handle(_) | YoutubeInput::LegacyName { .. }) => {
            "the URL only has the channel's name: use `metro feeds add` with that URL"
        }
        _ if row.url.trim().is_empty() => "the URL is missing",
        _ => "the URL has no valid channel id",
    };
    // `{:?}` escapes the control characters of the cell.
    Err(format!("invalid channel id {:?}, and {problem}", row.id))
}

/// One row, with its cells unquoted.
struct Row<'a> {
    /// Position in the file, as the module documentation defines it.
    number: usize,
    id: &'a str,
    url: &'a str,
    title: &'a str,
}

/// Reads the rows one by one, numbering them and checking their shape.
struct RowReader<'a> {
    /// The whole text, without a byte order mark.
    content: &'a str,
    reader: Reader<&'a [u8]>,
    /// The cells of the current row.
    record: StringRecord,
    /// Number of the current row.
    number: usize,
    /// Where the current row ends in `content`, before its line break.
    end: usize,
}

impl<'a> RowReader<'a> {
    /// `content` must not start with a byte order mark: the CSV reader would
    /// skip it of its own accord, and the check of the quotes would not.
    fn new(content: &'a str) -> Self {
        Self {
            content,
            reader: csv_reader(content),
            record: StringRecord::new(),
            number: 1,
            end: 0,
        }
    }

    /// The next row that is not blank, or `None` at the end of the file.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if the row has damaged quotes or not
    /// exactly three cells.
    fn next_row(&mut self) -> Result<Option<Row<'_>>, MetroError> {
        while self.advance()? {
            if !is_blank(&self.record) {
                return self.row().map(Some);
            }
        }
        Ok(None)
    }

    /// Move to the next row, blank or not. Returns `false` at the end of the
    /// file.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if the row has damaged quotes.
    fn advance(&mut self) -> Result<bool, MetroError> {
        // Reading valid UTF-8 from memory does not fail. The reader's own
        // message is dropped because it holds other positions.
        let has_row = self
            .reader
            .read_record(&mut self.record)
            .map_err(|_| self.invalid("the row cannot be read"))?;
        if !has_row {
            return Ok(false);
        }

        // From the end of the previous row to the end of this one, line break
        // included. The line numbers of the reader are not used: they are those
        // of the place where it started looking for the row.
        let read = usize::try_from(self.reader.position().byte())
            .ok()
            .and_then(|position| self.content.get(self.end..position))
            .ok_or_else(|| self.invalid("the row cannot be read"))?;
        let row = read.trim_start_matches(LINE_BREAKS);
        let gap = &read[..read.len() - row.len()];
        let row = row.trim_end_matches(LINE_BREAKS);
        self.number += gap.len() - gap.matches("\r\n").count();
        self.end += gap.len() + row.len();

        if let Some(damage) = find_quote_damage(row) {
            return Err(self.invalid(damage));
        }
        if self.record.iter().any(holds_row) {
            return Err(
                self.invalid("a quoted cell holds another row; its closing quote may be missing")
            );
        }
        Ok(true)
    }

    /// The cells of the current row.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Generic`] if there are not exactly three.
    fn row(&self) -> Result<Row<'_>, MetroError> {
        let mut cells = self.record.iter();
        match (cells.next(), cells.next(), cells.next(), cells.next()) {
            (Some(id), Some(url), Some(title), None) => Ok(Row {
                number: self.number,
                id,
                url,
                title,
            }),
            _ => Err(self.invalid(format_args!(
                "not a Takeout subscriptions file, whose rows have 3 cells separated by \
                 commas; this one has {}",
                self.record.len()
            ))),
        }
    }

    /// The error for a file rejected because of its current row.
    fn invalid(&self, problem: impl Display) -> MetroError {
        invalid(format_args!("row {}", self.number), problem)
    }
}

/// Describe what is wrong with the quotes of a row, given as written in the
/// file.
fn find_quote_damage(row: &str) -> Option<&'static str> {
    // The part of the row from the start of a cell.
    let mut rest = row;
    loop {
        if let Some(quoted) = rest.strip_prefix('"') {
            rest = quoted;
            loop {
                let Some((_, after)) = rest.split_once('"') else {
                    return Some("a quoted cell is not closed; the file may be truncated");
                };
                // Two quotes stand for one inside the cell.
                let Some(after_pair) = after.strip_prefix('"') else {
                    rest = after;
                    break;
                };
                rest = after_pair;
            }
            if !rest.is_empty() && !rest.starts_with(',') {
                return Some("text after the closing quote of a cell; a quote may be missing");
            }
        }
        (_, rest) = rest.split_once(',')?;
    }
}

/// Whether a line after the first one of a cell is the start of another row.
fn holds_row(cell: &str) -> bool {
    cell.split(LINE_BREAKS)
        .skip(1)
        .filter_map(|line| line.split_once(','))
        .any(|(id, _)| parse_id(id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Channel Id,Channel Url,Channel Title";
    const ID_1: &str = "UCmetroFixtureChannel001";
    const ID_2: &str = "UCmetroFixtureChannel002";

    /// A row without quotes.
    fn row(id: &str, title: &str) -> String {
        format!("{id},http://www.youtube.com/channel/{id},{title}")
    }

    fn feed_url(id: &str) -> String {
        format!("https://www.youtube.com/feeds/videos.xml?channel_id={id}")
    }

    fn item(id: &str, title: &str) -> ImportItem {
        ImportItem {
            url: feed_url(id),
            title: Some(title.to_string()),
            folder: None,
        }
    }

    fn parse(text: &str) -> ParsedImport {
        parse_takeout(text.as_bytes()).unwrap()
    }

    /// The items of a file without failures.
    fn items(text: &str) -> Vec<ImportItem> {
        let parsed = parse(text);
        assert_eq!(parsed.failures, [], "{text:?}");
        parsed.items
    }

    /// The locations of the failures.
    fn failed_rows(text: &str) -> Vec<String> {
        parse(text)
            .failures
            .into_iter()
            .filter_map(|failure| failure.location)
            .collect()
    }

    /// Check that `bytes` are rejected at `position` for a reason containing
    /// `problem`.
    fn assert_rejected(bytes: &[u8], position: &str, problem: &str) {
        let context = String::from_utf8_lossy(bytes);
        let error = parse_takeout(bytes).expect_err(&context);
        let MetroError::Generic(message) = &error else {
            panic!("{context}: {error:?}");
        };
        assert!(
            message.starts_with(&format!("invalid Takeout CSV at {position}: ")),
            "{context}: {message}"
        );
        assert!(message.contains(problem), "{context}: {message}");
    }

    // -----------------------------------------------------------------------
    // Header and lines
    // -----------------------------------------------------------------------

    #[test]
    fn test_file_without_subscriptions_is_empty() {
        for text in [
            "",
            "\u{feff}",
            "\n\r\n  \n",
            HEADER,
            "Channel Id,Channel Url,Channel Title\n",
            "\u{feff}ID de la chaîne,URL de la chaîne,Titre de la chaîne\r\n\r\n",
        ] {
            assert_eq!(parse(text), ParsedImport::default(), "{text:?}");
        }
    }

    #[test]
    fn test_first_row_is_the_header_unless_it_names_a_channel() {
        let first = row(ID_1, "One");
        let second = row(ID_2, "Two");
        for header in [
            HEADER,
            "ID de la chaîne,URL de la chaîne,Titre de la chaîne",
            r#""チャンネル ID","チャンネルの URL","チャンネルのタイトル""#,
            // A header is not told apart from a row that names no channel.
            "UCdamaged,http://www.youtube.com/channel/UCdamaged,Three",
            ",,",
        ] {
            assert_eq!(
                items(&format!("\n  \n{header}\n{first}\n{second}\n")),
                [item(ID_1, "One"), item(ID_2, "Two")],
                "{header}"
            );
        }

        // Without a header, the first row is a channel like the others.
        for start in ["", "\u{feff}", "\u{feff}\u{feff}", "\n", " "] {
            assert_eq!(
                items(&format!("{start}{first}\n{second}")),
                [item(ID_1, "One"), item(ID_2, "Two")],
                "{start:?}"
            );
        }
    }

    /// A damaged id does not turn the first channel into a header.
    #[test]
    fn test_first_row_with_only_a_valid_url_is_a_channel() {
        let damaged = format!("UCbroken,http://www.youtube.com/channel/{ID_1},One");
        assert_eq!(items(&damaged), [item(ID_1, "One")]);
        assert_eq!(
            items(&format!("{damaged}\n{}", row(ID_2, "Two"))),
            [item(ID_1, "One"), item(ID_2, "Two")]
        );
    }

    #[test]
    fn test_only_the_first_row_can_be_a_header() {
        let one = row(ID_1, "One");
        assert_eq!(
            failed_rows(&format!("{HEADER}\n{HEADER}\n{one}")),
            ["row 2"]
        );
        assert_eq!(failed_rows(&format!("{one}\n{HEADER}")), ["row 2"]);
    }

    #[test]
    fn test_line_endings_and_blank_lines() {
        let one = row(ID_1, "One");
        let two = row(ID_2, "Two");
        for end in ["\n", "\r\n", "\r"] {
            for text in [
                [HEADER, &one, &two].join(end),
                [HEADER, &one, &two, ""].join(end),
                ["", HEADER, "", "", &one, "  \t", &two, "", " ", ""].join(end),
            ] {
                assert_eq!(
                    items(&text),
                    [item(ID_1, "One"), item(ID_2, "Two")],
                    "{text:?}"
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    // Cells
    // -----------------------------------------------------------------------

    #[test]
    fn test_titles_are_returned_as_written() {
        for (cell, title) in [
            ("One", "One"),
            (r#""A, ""B"" & C""#, r#"A, "B" & C"#),
            ("\"Two\nlines\"", "Two\nlines"),
            (
                "\"Two\r\n\r\nlines, or three\"",
                "Two\r\n\r\nlines, or three",
            ),
            (r#""""""#, "\""),
            // Not a quoted cell, so the quotes are text.
            (r#"The 12" mix"#, r#"The 12" mix"#),
            (r#" "One""#, r#" "One""#),
            (" One ", " One "),
            ("\u{1b}[2J", "\u{1b}[2J"),
            // Blank titles are the engine's business.
            ("", ""),
            (r#""""#, ""),
            ("  ", "  "),
        ] {
            let text = format!("{HEADER}\n{}\n{}", row(ID_1, cell), row(ID_2, "Next"));
            assert_eq!(
                items(&text),
                [item(ID_1, title), item(ID_2, "Next")],
                "{cell:?}"
            );
        }
    }

    #[test]
    fn test_id_wins_over_the_url() {
        for url in [
            "",
            "http://www.youtube.com/channel/UCmetroFixtureChannel002",
            "https://example.com/",
            "not a URL",
        ] {
            assert_eq!(
                items(&format!("{HEADER}\n{ID_1},{url},One")),
                [item(ID_1, "One")],
                "{url:?}"
            );
        }
        assert_eq!(
            items(&format!("{HEADER}\n  {ID_1}\t,,One\n\"{ID_2}\",\"\",Two")),
            [item(ID_1, "One"), item(ID_2, "Two")]
        );
    }

    #[test]
    fn test_invalid_id_falls_back_to_the_url() {
        for id in [
            "",
            "UCshort",
            "ucmetroFixtureChannel001",
            ID_2.trim_end_matches('2'),
        ] {
            for url in [
                "http://www.youtube.com/channel/UCmetroFixtureChannel001",
                "  https://m.youtube.com/channel/UCmetroFixtureChannel001/videos ",
                "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
                "\"https://www.youtube.com/channel/UCmetroFixtureChannel001?a=1,2\"",
            ] {
                assert_eq!(
                    items(&format!("{HEADER}\n{id},{url},One")),
                    [item(ID_1, "One")],
                    "{id:?} {url:?}"
                );
            }
        }
    }

    #[test]
    fn test_row_without_a_channel_is_a_failure() {
        let no_id = "the URL has no valid channel id";
        let name_only = "the URL only has the channel's name: use `metro feeds add` with that URL";
        for (id, url, problem) in [
            ("UCbad", "", "the URL is missing"),
            ("", "  ", "the URL is missing"),
            ("UCbad", "http://www.youtube.com/channel/UCbad", no_id),
            ("UCbad", "https://www.youtube.com/watch?v=x", no_id),
            ("UCbad", "https://example.com/feed", no_id),
            ("UCbad", "not a URL", no_id),
            ("UCbad", "https://www.youtube.com/@metro", name_only),
            ("UCbad", "https://www.youtube.com/user/metro", name_only),
            ("UCbad", "https://www.youtube.com/c/metro", name_only),
        ] {
            let text = format!(
                "{HEADER}\n{}\n{id},{url},Bad\n{}\n",
                row(ID_1, "One"),
                row(ID_2, "Two")
            );
            let parsed = parse(&text);
            assert_eq!(parsed.items, [item(ID_1, "One"), item(ID_2, "Two")]);
            assert_eq!(
                parsed.failures,
                [ItemFailure {
                    location: Some("row 3".to_string()),
                    url: Some(url.to_string()).filter(|url| !url.trim().is_empty()),
                    reason: format!("invalid channel id {id:?}, and {problem}"),
                }]
            );
        }
    }

    #[test]
    fn test_row_of_blank_cells_is_a_failure() {
        let one = row(ID_1, "One");
        assert_eq!(
            failed_rows(&format!("{HEADER}\n,,\n{one}\n , ,\n")),
            ["row 2", "row 4"]
        );
    }

    #[test]
    fn test_rows_are_numbered_as_in_a_spreadsheet() {
        let one = row(ID_1, "One");
        let long = row(ID_2, "\"Three\n\nlines\"");
        for end in ["\n", "\r\n", "\r"] {
            // The header is row 1, or the first row is when there is none.
            assert_eq!(failed_rows(&[HEADER, "x,,"].join(end)), ["row 2"]);
            assert_eq!(failed_rows(&[&one, "x,,"].join(end)), ["row 2"]);
            // Blank lines count.
            assert_eq!(
                failed_rows(&["", "", HEADER, "", "x,,", "  ", "", "y,,"].join(end)),
                ["row 5", "row 8"],
                "{end:?}"
            );
            // A title in several lines does not make several rows.
            assert_eq!(
                failed_rows(&[HEADER, &long, "x,,", &long, "", "y,,"].join(end)),
                ["row 3", "row 6"],
                "{end:?}"
            );
            // The same numbers are used for the errors.
            let text = ["", HEADER, "", &long, "x"].join(end);
            assert_rejected(text.as_bytes(), "row 5", "not a Takeout subscriptions file");
        }
    }

    // -----------------------------------------------------------------------
    // Rejected files
    // -----------------------------------------------------------------------

    #[test]
    fn test_other_number_of_columns_is_rejected() {
        let one = row(ID_1, "One");
        for (text, position, count) in [
            ("hello".to_string(), "row 1", 1),
            ("Channel Id,Channel Url".to_string(), "row 1", 2),
            (format!("{HEADER},Extra\n{one},x"), "row 1", 4),
            (
                "Channel Id;Channel Url;Channel Title".to_string(),
                "row 1",
                1,
            ),
            (format!("{ID_1},url"), "row 1", 2),
            (format!("{HEADER}\n{one}\n{ID_2}"), "row 3", 1),
            (format!("{HEADER}\n{one}, two\n"), "row 2", 4),
            (format!("{HEADER}\n{one}\n,\n"), "row 3", 2),
            (format!("{HEADER}\n{one}\n,,,\n"), "row 3", 4),
        ] {
            assert_rejected(
                text.as_bytes(),
                position,
                "not a Takeout subscriptions file",
            );
            assert_rejected(text.as_bytes(), position, &format!("this one has {count}"));
        }
    }

    #[test]
    fn test_other_encoding_is_rejected() {
        assert_rejected(b"ID de la cha\xEEne,URL,Titre", "byte 12", "not UTF-8");
        assert_rejected(b"\xEF\xBB\xBFa\xEE,b,c", "byte 4", "not UTF-8");
        assert_rejected(b"\xFF\xFEC\0h\0", "byte 0", "not UTF-8");
    }

    /// The CSV reader accepts all of these without an error, even where a row
    /// ends up inside a cell of another one.
    #[test]
    fn test_damaged_quotes_that_hide_a_row_are_rejected() {
        let two = row(ID_2, "Two");
        let quoted = row(ID_2, r#""Two, too""#);
        let not_closed = "not closed";
        let text_after = "text after the closing quote";
        let holds_row = "holds another row";
        for (rows, problem) in [
            // The closing quote is missing.
            (format!("{}\n{two}\n", row(ID_1, "\"One")), not_closed),
            (format!("{}\n{quoted}\n", row(ID_1, "\"One")), text_after),
            (
                format!("{}\r\n{two}\r\n", row(ID_1, r#""One"""#)),
                not_closed,
            ),
            // The next quote in the file closes the cell of another row.
            (
                format!("{}\n{}\n", row(ID_1, "\"One"), row(ID_2, "Two\"")),
                holds_row,
            ),
            (
                format!("{}\r{}\r", row(ID_1, "\"One"), row(ID_2, "Two\"")),
                holds_row,
            ),
            (
                format!("{}\n {ID_2} ,,Two\"\n", row(ID_1, "\"One")),
                holds_row,
            ),
            // Other cells than the title.
            (format!("\"{}\n{two}\n", row(ID_1, "One")), not_closed),
            (format!("{ID_1},\"url,One\n{quoted}\n"), text_after),
            // Text after a quoted cell.
            (row(ID_1, r#""One" x"#), text_after),
        ] {
            assert_rejected(format!("{HEADER}\n{rows}").as_bytes(), "row 2", problem);
            // The header does not hide the damage of its own row.
            assert_rejected(rows.as_bytes(), "row 1", problem);
        }

        let header = format!("\"Channel Id,Channel Url,Channel Title\n{two}\n");
        assert_rejected(header.as_bytes(), "row 1", not_closed);
        // The CSV reader and the check of the quotes agree on where the text
        // starts, even after two byte order marks.
        assert_rejected(
            format!("\u{feff}\u{feff}{header}").as_bytes(),
            "row 1",
            not_closed,
        );
    }

    /// Whatever the place a file is cut at, it is rejected or every row that
    /// is still in it is imported.
    #[test]
    fn test_truncated_file_loses_no_row() {
        let text = format!(
            "{HEADER}\r\n{}\r\n\r\n{}\r\n{}\r\n",
            row(ID_1, r#""One, ""1"" and""#),
            row(ID_2, "\"Two\r\nlines\""),
            row("UCmetroFixtureChannel003", "Three"),
        );
        let starts = [ID_1, ID_2, "UCmetroFixtureChannel003"].map(|id| text.find(id).unwrap());
        let mut accepted = 0;
        for end in 0..=text.len() {
            match parse_takeout(&text.as_bytes()[..end]) {
                Ok(parsed) => {
                    let expected = starts.iter().filter(|start| **start < end).count();
                    assert_eq!(parsed.items.len(), expected, "{:?}", &text[..end]);
                    assert_eq!(parsed.failures, []);
                    accepted += 1;
                }
                Err(error) => {
                    let message = error.to_string();
                    assert!(message.contains("CSV at row"), "{end}: {message}");
                }
            }
        }
        assert!(accepted < text.len() / 2, "{accepted}");

        let cut = &text[..text.find("lines").unwrap()];
        assert_rejected(cut.as_bytes(), "row 4", "may be truncated");
    }

    #[test]
    fn test_messages_hold_no_control_characters() {
        let parsed = parse(&format!("{HEADER}\n\u{1b}[2J\u{9b},x,One"));
        assert_eq!(
            parsed.failures[0].reason,
            r#"invalid channel id "\u{1b}[2J\u{9b}", and the URL has no valid channel id"#
        );

        let message = invalid("row 1", "\u{1b}[2J").to_string();
        assert!(message.ends_with(r"at row 1: \u{1b}[2J"), "{message}");
    }
}

/// Tests on the shared Takeout files, alone and through the import engine.
#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use rusqlite::Connection;

    use super::*;
    use crate::{
        feed_sync::test_support::{self, MockFetcher},
        interchange::{self, ImportOptions, ImportReport},
        models::FeedKind,
        test_utils,
    };

    /// The URL and title of each channel of both fixtures.
    const CHANNELS: [(&str, &str); 3] = [
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "Metro Test Channel",
        ),
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel002",
            "Trains, trams & \"more\"",
        ),
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UC_metro-Fixture-Chan003",
            "Café réseau 🚇",
        ),
    ];

    fn load(name: &str) -> Vec<u8> {
        test_utils::load_fixture(name).unwrap()
    }

    /// Parse and import a file whose URLs all serve a channel feed titled
    /// "Feed Name".
    fn import(conn: &mut Connection, bytes: &[u8]) -> ImportReport {
        let fetcher = MockFetcher::new(|url, _, _| {
            Ok(test_support::modified(
                FeedKind::Atom,
                Some("Feed Name"),
                None,
                vec![test_support::entry(&format!("{url}#1"), None)],
            ))
        });
        interchange::import_feeds(
            conn,
            &fetcher,
            parse_takeout(bytes).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap()
    }

    #[test]
    fn test_english_and_localized_files_hold_the_same_channels() {
        assert!(load("import/takeout-fr.csv").starts_with(b"\xEF\xBB\xBF"));
        for name in ["import/takeout.csv", "import/takeout-fr.csv"] {
            let parsed = parse_takeout(&load(name)).unwrap();

            assert_eq!(parsed.failures, [], "{name}");
            assert_eq!(
                parsed.items,
                CHANNELS.map(|(url, title)| ImportItem {
                    url: url.to_string(),
                    title: Some(title.to_string()),
                    folder: None,
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn test_import_stores_channel_feeds_in_the_default_folder() {
        for name in ["import/takeout.csv", "import/takeout-fr.csv"] {
            let mut conn = test_utils::test_conn();

            let report = import(&mut conn, &load(name));

            assert!(report.exit_status().is_ok(), "{name}");
            let added: Vec<_> = report
                .added
                .iter()
                .map(|feed| (feed.url.as_str(), feed.title.as_str()))
                .collect();
            assert_eq!(added, CHANNELS, "{name}");
            for feed in &report.added {
                assert_eq!(feed.kind, FeedKind::Youtube, "{name}");
                assert_eq!(feed.folder, "Unsorted", "{name}");
            }
            assert_eq!(test_support::row_count(&conn, "feeds"), 3);
        }
    }

    #[test]
    fn test_second_language_adds_nothing() {
        let mut conn = test_utils::test_conn();
        import(&mut conn, &load("import/takeout.csv"));

        let report = import(&mut conn, &load("import/takeout-fr.csv"));

        assert_eq!(report.added, []);
        assert_eq!(report.skipped.len(), 3);
        assert_eq!(test_support::row_count(&conn, "feeds"), 3);
    }

    #[test]
    fn test_import_reports_unusable_rows_and_imports_the_rest() {
        let mut conn = test_utils::test_conn();

        let report = import(
            &mut conn,
            b"Channel Id,Channel Url,Channel Title\n\
              UCbad,http://www.youtube.com/channel/UCbad,Bad\n\
              UCbad,http://www.youtube.com/channel/UCmetroFixtureChannel001,From URL\n\
              UCmetroFixtureChannel002,,\n",
        );

        let added: Vec<_> = report
            .added
            .iter()
            .map(|feed| feed.title.as_str())
            .collect();
        // A blank title leaves the feed its own one.
        assert_eq!(added, ["From URL", "Feed Name"]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].location.as_deref(), Some("row 2"));
        assert_eq!(
            report.failed[0].url.as_deref(),
            Some("http://www.youtube.com/channel/UCbad")
        );
        assert_eq!(report.exit_status().unwrap_err().exit_code(), 5);
    }
}
