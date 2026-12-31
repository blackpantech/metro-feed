//! Output formatting shared by every CLI command.
//!
//! The CLI reference (MVP spec §7, `feeds-cli` spec "Output format" and
//! "Machine-readable output") defines three renderings of the same data:
//!
//! | Format                     | When                               | Lists                        | Single results            |
//! |----------------------------|------------------------------------|------------------------------|---------------------------|
//! | [`OutputFormat::Human`]    | stdout is a terminal, no `--json`  | one record per line, columns aligned with spaces | a status message line |
//! | [`OutputFormat::Tabular`]  | stdout is piped, no `--json`       | one record per line, fields tab-separated        | a status message line |
//! | [`OutputFormat::Json`]     | `--json`                           | NDJSON: one JSON object per line                 | one JSON object line  |
//!
//! Commands never format by hand: they hand records to [`Output::list`] (a
//! list of serializable records plus a function turning one record into its
//! text columns), [`Output::outcome`] (one serializable result plus its
//! human message), [`Output::details`] (one serializable record plus its
//! labelled fields, for `info`-style commands), or [`Output::report`] (one
//! serializable record shown to people as detail rows plus a summary line,
//! for `refresh` and `import`), so every command family gets the same contract
//! for free. [`Output::note`] adds a remark for people after any of them, and
//! [`Output::text`] a text of several lines (`read`).
//! [`Output::document`] is the exception: a file printed on stdout (`export`)
//! has a format of its own, so it is written as it is.
//!
//! The text helpers [`format_timestamp`], [`format_published`], [`read_state`]
//! and [`plural`] are shared by the command modules so dates, states and counts
//! read the same everywhere.
//!
//! # Safety of displayed text
//!
//! Text rendered in the human/tabular formats goes through [`sanitize`],
//! which replaces control characters (including tabs, newlines and the ESC
//! that starts terminal escape sequences) with spaces. This keeps one record
//! on one line (and each line of an [`Output::text`] on its own), keeps
//! tab-separated output parseable, and implements the spec's "remote text is
//! stripped of terminal control sequences" rule. JSON output keeps them,
//! escaped: `serde_json` escapes those below U+0020, and
//! [`escape_json_controls`] the others (U+007F to U+009F), which some terminals
//! obey too.
//!
//! # Errors
//!
//! Write failures (closed pipe, full disk) surface as
//! [`MetroError::Generic`], exit code 1.

use std::{
    borrow::Cow,
    io::{self, ErrorKind, Write},
    iter,
};

use jiff::Timestamp;
use metro_core::MetroError;
use serde::Serialize;

/// Separator between columns in [`OutputFormat::Human`] output.
const HUMAN_COLUMN_GAP: &str = "  ";

/// How command results are rendered on stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Plain text for a terminal: aligned columns, status messages.
    Human,
    /// Plain text for pipes: tab-separated columns, status messages.
    Tabular,
    /// Machine output: one JSON object per line (NDJSON for lists).
    Json,
}

impl OutputFormat {
    /// Select the format from the global `--json` flag and whether stdout is
    /// a terminal. `--json` always wins.
    #[must_use]
    pub fn select(json: bool, stdout_is_terminal: bool) -> Self {
        match (json, stdout_is_terminal) {
            (true, _) => Self::Json,
            (false, true) => Self::Human,
            (false, false) => Self::Tabular,
        }
    }
}

/// Replace every control character in `text` with a space.
///
/// Borrows when there is nothing to replace, which is the common case.
#[must_use]
pub fn sanitize(text: &str) -> Cow<'_, str> {
    if text.chars().any(char::is_control) {
        Cow::Owned(
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

/// Escape the control characters that `serde_json` writes as they are: DEL and
/// the C1 set (U+007F to U+009F), which JSON allows in strings.
///
/// `json` is a serialized value. Only its strings can hold such characters, so
/// an escape sequence is valid wherever one is found, and the value does not
/// change. Borrows when there is nothing to escape, which is the common case.
fn escape_json_controls(json: &str) -> Cow<'_, str> {
    if !json.contains(char::is_control) {
        return Cow::Borrowed(json);
    }
    let mut escaped = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_control() {
            let code = format!("\\u{:04x}", u32::from(c));
            escaped.push_str(&code);
        } else {
            escaped.push(c);
        }
    }
    Cow::Owned(escaped)
}

/// Map a write failure to the core error type (exit code 1).
pub fn write_error(err: &io::Error) -> MetroError {
    MetroError::Generic(format!("failed to write output: {err}"))
}

/// Format Unix seconds as an RFC 3339 UTC timestamp
/// (`2026-01-02T00:00:00Z`), falling back to the raw number when it is out
/// of the representable range.
#[must_use]
pub fn format_timestamp(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| Timestamp::from_second(seconds).ok())
        .map_or_else(|| seconds.to_string(), |timestamp| timestamp.to_string())
}

/// Format the publication date of an entry for a list, or `-` when the feed
/// gave none.
#[must_use]
pub fn format_published(published: Option<u64>) -> String {
    published.map_or_else(|| "-".to_string(), format_timestamp)
}

/// Name the read state of an entry or of a saved item, as every command shows
/// it and as `metro mark` takes it.
#[must_use]
pub fn read_state(is_read: bool) -> &'static str {
    if is_read { "read" } else { "unread" }
}

/// Pick the singular or plural form of a noun for `count`.
///
/// Generic over the count type so both `usize` fetch counts and `u64`
/// database counts can be passed without casts.
#[must_use]
pub fn plural<'a, N>(count: N, singular: &'a str, plural: &'a str) -> &'a str
where
    N: TryInto<u64>,
{
    if count.try_into().ok() == Some(1) {
        singular
    } else {
        plural
    }
}

/// Writer adapter that silently discards output once the reader has gone
/// away (`metro folders list | head -1`).
///
/// A closed pipe is the reader's choice, not a failure: like standard Unix
/// tools, the command still exits with its own status and prints no error.
/// Every other write error is passed through.
pub struct IgnoreBrokenPipe<W> {
    inner: W,
}

impl<W: Write> IgnoreBrokenPipe<W> {
    /// Wrap `inner`.
    pub fn new(inner: W) -> Self {
        Self { inner }
    }
}

impl<W: Write> Write for IgnoreBrokenPipe<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.inner.write(buf) {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(buf.len()),
            other => other,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.inner.flush() {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
            other => other,
        }
    }
}

/// A stdout writer bound to one [`OutputFormat`].
///
/// Holds `&mut dyn Write` so tests can render into a `Vec<u8>` and the real
/// binary into a locked stdout, without making every command generic.
pub struct Output<'w> {
    writer: &'w mut dyn Write,
    format: OutputFormat,
}

impl<'w> Output<'w> {
    /// Create an output writing to `writer` in `format`.
    pub fn new(writer: &'w mut dyn Write, format: OutputFormat) -> Self {
        Self { writer, format }
    }

    /// Render a list of records.
    ///
    /// - JSON: each record serialized on its own line (NDJSON).
    /// - Human/tabular: `columns(record)` gives the text fields of one
    ///   record; each record becomes one line. An empty list prints nothing
    ///   in every format, so scripts can count lines.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if serialization or writing fails.
    pub fn list<T, F>(&mut self, records: &[T], columns: F) -> Result<(), MetroError>
    where
        T: Serialize,
        F: Fn(&T) -> Vec<String>,
    {
        match self.format {
            OutputFormat::Json => records.iter().try_for_each(|record| self.json_line(record)),
            OutputFormat::Tabular => records
                .iter()
                .try_for_each(|record| self.tabular_line(&columns(record))),
            OutputFormat::Human => {
                let rows: Vec<Vec<String>> = records.iter().map(columns).collect();
                self.aligned_rows(&rows)
            }
        }
    }

    /// Render the result of a single-record command (add, rename, remove …).
    ///
    /// - JSON: `record` serialized as one line.
    /// - Human/tabular: `message` on one line.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if serialization or writing fails.
    pub fn outcome<T: Serialize>(&mut self, record: &T, message: &str) -> Result<(), MetroError> {
        match self.format {
            OutputFormat::Json => self.json_line(record),
            OutputFormat::Human | OutputFormat::Tabular => self.message_line(message),
        }
    }

    /// Render the details of a single record (`feeds info` …).
    ///
    /// - JSON: `record` serialized as one line.
    /// - Human: one `label  value` line per field, values aligned.
    /// - Tabular: one `label<TAB>value` line per field.
    ///
    /// Labels and values are sanitized like list columns.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if serialization or writing fails.
    pub fn details<T: Serialize>(
        &mut self,
        record: &T,
        fields: &[(&str, Cow<'_, str>)],
    ) -> Result<(), MetroError> {
        let rows: Vec<[&str; 2]> = fields
            .iter()
            .map(|(label, value)| [*label, value.as_ref()])
            .collect();
        match self.format {
            OutputFormat::Json => self.json_line(record),
            OutputFormat::Tabular => rows.iter().try_for_each(|row| self.tabular_line(row)),
            OutputFormat::Human => self.aligned_rows(&rows),
        }
    }

    /// Render a command report: a single serializable record that, for
    /// people, reads as a few detail rows followed by a summary line
    /// (`refresh`: one row per failed or skipped feed, then the totals).
    ///
    /// - JSON: `record` serialized as one line (`rows` and `message` are
    ///   not printed; the record must carry the same information).
    /// - Human: `rows` with aligned columns, then `message`.
    /// - Tabular: `rows` tab-separated, then `message`.
    ///
    /// Rows and message are sanitized like list columns.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if serialization or writing fails.
    pub fn report<T: Serialize>(
        &mut self,
        record: &T,
        rows: &[Vec<String>],
        message: &str,
    ) -> Result<(), MetroError> {
        match self.format {
            OutputFormat::Json => return self.json_line(record),
            OutputFormat::Tabular => rows.iter().try_for_each(|row| self.tabular_line(row))?,
            OutputFormat::Human => self.aligned_rows(rows)?,
        }
        self.message_line(message)
    }

    /// Render a remark that helps people read the result printed before it
    /// (`import`: how many added feeds have no recent entry).
    ///
    /// - JSON: nothing, so the output stays a single record. The remark must
    ///   follow from what the record holds.
    /// - Human/tabular: `message` on a line of its own, sanitized, like the
    ///   summary line of [`Output::report`].
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if writing fails.
    pub fn note(&mut self, message: &str) -> Result<(), MetroError> {
        match self.format {
            OutputFormat::Json => Ok(()),
            OutputFormat::Human | OutputFormat::Tabular => self.message_line(message),
        }
    }

    /// Render a text of several lines for people (`read`: an article), after the
    /// record that holds it.
    ///
    /// - JSON: nothing, so the output stays a single record. The record must
    ///   hold the text.
    /// - Human/tabular: `text`, whose line breaks are kept, then a line break.
    ///   An empty text is thus an empty line.
    ///
    /// Each line is sanitized, so the line break is the only control character
    /// that is written.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if writing fails.
    pub fn text(&mut self, text: &str) -> Result<(), MetroError> {
        match self.format {
            OutputFormat::Json => Ok(()),
            OutputFormat::Human | OutputFormat::Tabular => text
                .split('\n')
                .try_for_each(|line| self.message_line(line)),
        }
    }

    /// Write a complete document (`export`), byte for byte in every format.
    ///
    /// It is not sanitized: it may be redirected to a file, so any change could
    /// damage it. Keeping terminal control characters out is thus the job of the
    /// writer of the document. The OPML one removes those XML forbids, ESC
    /// included, and writes the others as character references.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] if writing fails.
    pub fn document(&mut self, document: &[u8]) -> Result<(), MetroError> {
        self.writer.write_all(document).map_err(|e| write_error(&e))
    }

    /// Write a sanitized message on a line of its own.
    fn message_line(&mut self, message: &str) -> Result<(), MetroError> {
        writeln!(self.writer, "{}", sanitize(message)).map_err(|e| write_error(&e))
    }

    /// Write one compact JSON object followed by a newline.
    fn json_line<T: Serialize>(&mut self, record: &T) -> Result<(), MetroError> {
        let json = serde_json::to_string(record)
            .map_err(|e| MetroError::Generic(format!("failed to serialize output: {e}")))?;
        writeln!(self.writer, "{}", escape_json_controls(&json)).map_err(|e| write_error(&e))
    }

    /// Write one record as tab-separated sanitized fields.
    fn tabular_line<S: AsRef<str>>(&mut self, fields: &[S]) -> Result<(), MetroError> {
        let line: Vec<Cow<'_, str>> = fields.iter().map(|f| sanitize(f.as_ref())).collect();
        writeln!(self.writer, "{}", line.join("\t")).map_err(|e| write_error(&e))
    }

    /// Write records with every column but the last padded to its widest
    /// value, so columns line up in a terminal.
    fn aligned_rows<R, S>(&mut self, rows: &[R]) -> Result<(), MetroError>
    where
        R: AsRef<[S]>,
        S: AsRef<str>,
    {
        let sanitized: Vec<Vec<Cow<'_, str>>> = rows
            .iter()
            .map(|row| row.as_ref().iter().map(|f| sanitize(f.as_ref())).collect())
            .collect();

        let column_count = sanitized.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..column_count)
            .map(|col| {
                sanitized
                    .iter()
                    .filter_map(|row| row.get(col))
                    .map(|field| field.chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();

        for row in &sanitized {
            let mut line = String::new();
            for (col, field) in row.iter().enumerate() {
                if col + 1 == row.len() {
                    line.push_str(field);
                } else {
                    let width = widths.get(col).copied().unwrap_or(0);
                    let padding = width.saturating_sub(field.chars().count());
                    line.push_str(field);
                    line.extend(iter::repeat_n(' ', padding));
                    line.push_str(HUMAN_COLUMN_GAP);
                }
            }
            writeln!(self.writer, "{line}").map_err(|e| write_error(&e))?;
        }
        Ok(())
    }
}

/// Run `f` with an [`Output`] in `format` and return what it wrote, with its
/// result. The way every test reads the output of a command.
#[cfg(test)]
pub(crate) fn capture<R>(
    format: OutputFormat,
    f: impl FnOnce(&mut Output<'_>) -> R,
) -> (String, R) {
    let mut buf = Vec::new();
    let result = f(&mut Output::new(&mut buf, format));
    (String::from_utf8(buf).unwrap(), result)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[derive(Serialize)]
    struct Row {
        id: u32,
        name: &'static str,
    }

    const ROWS: [Row; 2] = [
        Row { id: 1, name: "a" },
        Row {
            id: 100,
            name: "b\tc",
        },
    ];

    fn columns(row: &Row) -> Vec<String> {
        vec![row.id.to_string(), row.name.to_string()]
    }

    fn render(format: OutputFormat, f: impl FnOnce(&mut Output<'_>)) -> String {
        capture(format, f).0
    }

    /// A writer whose reader has gone away.
    struct ClosedPipe;

    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn test_broken_pipe_is_ignored() {
        let mut writer = IgnoreBrokenPipe::new(ClosedPipe);
        let mut output = Output::new(&mut writer, OutputFormat::Tabular);
        assert!(output.list(&ROWS, columns).is_ok());
        assert!(output.document(b"<opml/>\n").is_ok());
        assert!(writer.flush().is_ok());
    }

    /// A disk that is full once the given number of bytes is written.
    struct FullDisk(usize);

    impl Write for FullDisk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let written = bytes.len().min(self.0);
            if written == 0 {
                return Err(ErrorKind::StorageFull.into());
            }
            self.0 -= written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Output that is lost must not look like a success, wherever it stops.
    #[test]
    fn test_failed_writes_are_generic_errors() {
        type Render = fn(&mut Output<'_>) -> Result<(), MetroError>;
        let renders: [(&str, Render); 7] = [
            ("list", |output| output.list(&ROWS, columns)),
            ("details", |output| {
                output.details(&ROWS[0], &[("Name", Cow::Borrowed("a"))])
            }),
            ("report", |output| {
                output.report(&ROWS[0], &[vec!["row".to_string()]], "done")
            }),
            ("outcome", |output| output.outcome(&ROWS[0], "done")),
            ("note", |output| output.note("remark")),
            ("text", |output| output.text("one\ntwo")),
            ("document", |output| output.document(b"<opml/>\n")),
        ];
        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            for (name, write) in renders {
                let length = render(format, |output| write(output).unwrap()).len();
                for room in 0..length {
                    let error = write(&mut Output::new(&mut FullDisk(room), format)).unwrap_err();
                    let context = format!("{name} {format:?} {room}: {error}");
                    assert_eq!(error.exit_code(), 1, "{context}");
                    assert!(error.to_string().contains("output"), "{context}");
                }
                let mut enough = FullDisk(length);
                assert!(write(&mut Output::new(&mut enough, format)).is_ok());
            }
        }
    }

    #[test]
    fn test_document_is_written_unchanged() {
        let document = "a\tb\r\n\n  \u{1b}é";
        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            let (written, result) = capture(format, |output| output.document(document.as_bytes()));
            result.unwrap();
            assert_eq!(written, document, "{format:?}");
        }
    }

    #[test]
    fn test_select_format() {
        assert_eq!(OutputFormat::select(true, true), OutputFormat::Json);
        assert_eq!(OutputFormat::select(true, false), OutputFormat::Json);
        assert_eq!(OutputFormat::select(false, true), OutputFormat::Human);
        assert_eq!(OutputFormat::select(false, false), OutputFormat::Tabular);
    }

    #[test]
    fn test_sanitize_replaces_control_chars() {
        assert_eq!(sanitize("plain"), "plain");
        assert!(matches!(sanitize("plain"), Cow::Borrowed(_)));
        assert_eq!(sanitize("a\tb\nc\u{1b}[31m"), "a b c [31m");
    }

    /// Every control character is escaped, and read back unchanged.
    #[test]
    fn test_json_holds_no_control_characters() {
        let text: String = ('\0'..='\u{a0}').chain("é\u{9b}2J".chars()).collect();
        let json = render(OutputFormat::Json, |o| o.outcome(&text, "").unwrap());

        let line = json.strip_suffix('\n').unwrap();
        assert!(!line.contains(char::is_control), "{line:?}");
        assert!(line.ends_with("\u{a0}é\\u009b2J\""), "{line:?}");
        assert!(line.contains("~\\u007f\\u0080"), "{line:?}");
        assert_eq!(serde_json::from_str::<String>(line).unwrap(), text);
    }

    #[test]
    fn test_list_json_is_ndjson() {
        let text = render(OutputFormat::Json, |o| o.list(&ROWS, columns).unwrap());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            let value: Value = serde_json::from_str(line).unwrap();
            assert!(value.is_object());
        }
        assert!(text.contains(r#""name":"b\tc""#));
    }

    #[test]
    fn test_list_tabular_is_tab_separated_and_sanitized() {
        let text = render(OutputFormat::Tabular, |o| o.list(&ROWS, columns).unwrap());
        assert_eq!(text, "1\ta\n100\tb c\n");
    }

    #[test]
    fn test_list_human_aligns_columns() {
        let text = render(OutputFormat::Human, |o| o.list(&ROWS, columns).unwrap());
        assert_eq!(text, "1    a\n100  b c\n");
    }

    #[test]
    fn test_list_empty_prints_nothing() {
        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            let text = render(format, |o| o.list::<Row, _>(&[], columns).unwrap());
            assert!(text.is_empty(), "{format:?} printed {text:?}");
        }
    }

    #[test]
    fn test_details_per_format() {
        let row = Row { id: 7, name: "x" };
        let fields = [("ID", Cow::Borrowed("7")), ("Name", Cow::Borrowed("a\tb"))];
        let human = render(OutputFormat::Human, |o| o.details(&row, &fields).unwrap());
        assert_eq!(human, "ID    7\nName  a b\n");
        let tabular = render(OutputFormat::Tabular, |o| o.details(&row, &fields).unwrap());
        assert_eq!(tabular, "ID\t7\nName\ta b\n");
        let json = render(OutputFormat::Json, |o| o.details(&row, &fields).unwrap());
        assert_eq!(json, "{\"id\":7,\"name\":\"x\"}\n");
    }

    #[test]
    fn test_report_per_format() {
        let row = Row { id: 7, name: "x" };
        let rows = vec![
            vec!["f1".to_string(), "failed".to_string()],
            vec!["f10".to_string(), "a\tb".to_string()],
        ];
        let human = render(OutputFormat::Human, |o| {
            o.report(&row, &rows, "done").unwrap();
        });
        assert_eq!(human, "f1   failed\nf10  a b\ndone\n");
        let tabular = render(OutputFormat::Tabular, |o| {
            o.report(&row, &rows, "done").unwrap();
        });
        assert_eq!(tabular, "f1\tfailed\nf10\ta b\ndone\n");
        let json = render(OutputFormat::Json, |o| {
            o.report(&row, &rows, "done").unwrap();
        });
        assert_eq!(json, "{\"id\":7,\"name\":\"x\"}\n");
        let empty = render(OutputFormat::Human, |o| {
            o.report(&row, &[], "done").unwrap();
        });
        assert_eq!(empty, "done\n");
    }

    #[test]
    fn test_note_is_only_for_people() {
        for format in [OutputFormat::Human, OutputFormat::Tabular] {
            let text = render(format, |o| o.note("a\tb").unwrap());
            assert_eq!(text, "a b\n", "{format:?}");
        }
        let json = render(OutputFormat::Json, |o| o.note("a").unwrap());
        assert_eq!(json, "");
    }

    #[test]
    fn test_text_keeps_its_line_breaks_only() {
        for format in [OutputFormat::Human, OutputFormat::Tabular] {
            let text = render(format, |o| {
                o.text("One\n\n    two\u{1b}[2J\tthree\r\nfour\u{9b}m\u{7f}")
                    .unwrap();
            });
            assert_eq!(text, "One\n\n    two [2J three \nfour m \n", "{format:?}");
            assert_eq!(render(format, |o| o.text("").unwrap()), "\n");
        }
        let json = render(OutputFormat::Json, |o| o.text("a\nb").unwrap());
        assert_eq!(json, "");
    }

    #[test]
    fn test_outcome_message_vs_json() {
        let row = Row { id: 7, name: "x" };
        let human = render(OutputFormat::Human, |o| o.outcome(&row, "done\n").unwrap());
        assert_eq!(human, "done \n");
        let json = render(OutputFormat::Json, |o| o.outcome(&row, "done").unwrap());
        assert_eq!(json, "{\"id\":7,\"name\":\"x\"}\n");
    }

    #[test]
    fn test_format_timestamp() {
        assert_eq!(format_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_timestamp(1_767_312_000), "2026-01-02T00:00:00Z");
        assert_eq!(format_timestamp(u64::MAX), u64::MAX.to_string());
    }

    #[test]
    fn test_format_published() {
        assert_eq!(
            format_published(Some(1_767_312_000)),
            "2026-01-02T00:00:00Z"
        );
        assert_eq!(format_published(None), "-");
    }

    #[test]
    fn test_plural() {
        assert_eq!(plural(1_usize, "entry", "entries"), "entry");
        assert_eq!(plural(0_u64, "entry", "entries"), "entries");
        assert_eq!(plural(2_u64, "entry", "entries"), "entries");
    }
}
