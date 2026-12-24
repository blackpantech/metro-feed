//! `NewPipe` subscription exports, a JSON list of channel URLs.
//!
//! [`parse_newpipe`] turns the `YouTube` channels of an export into their
//! canonical feeds. It never uses the network, so a channel can only be
//! imported when its URL holds its id.
//!
//! # Accepted format
//!
//! ```json
//! {
//!   "app_version": "0.27.6",
//!   "subscriptions": [
//!     {
//!       "service_id": 0,
//!       "url": "https://www.youtube.com/channel/UCmetroFixtureChannel001",
//!       "name": "Metro Fixture Channel"
//!     }
//!   ]
//! }
//! ```
//!
//! - The document is an object with one `subscriptions` list, which may be
//!   empty. Unknown fields are ignored, in the document and in its entries,
//!   whatever their type: the format may grow. Field names are case-sensitive.
//! - `service_id` is the number `NewPipe` gives to a site. Only `YouTube`, `0`,
//!   can be imported.
//! - `url` designates the channel. Every form that
//!   [`youtube::classify_input`] reads as a channel id is accepted, so the
//!   scheme (`http`) and the host (`m.youtube.com`) do not matter.
//! - `name` is the title. It is optional: when it is missing, blank or not a
//!   string, the import engine picks a title.
//! - Exports have no folders, so no item has one.
//!
//! # Rejected entries
//!
//! An entry that cannot be imported becomes an [`ItemFailure`] and does not
//! affect the others. Its location is its place in the list, counted from 1
//! (`subscription 3`). That covers:
//!
//! - the channels of other services;
//! - `YouTube` URLs without a channel id, such as handles, and URLs that are
//!   not those of a channel. The reason points to `metro feeds add`, which can
//!   look a channel up;
//! - entries whose `service_id` is not a number, or whose `url` is not a string,
//!   is blank or is missing;
//! - entries that are not objects, and those that give `service_id`, `url` or
//!   `name` twice. JSON does not say which value counts, so choosing one could
//!   import the wrong channel. These failures have no URL.
//!
//! # Errors
//!
//! A file that is not UTF-8 (a byte order mark is allowed), not valid JSON, or
//! not an object with one `subscriptions` list is rejected as a whole with a
//! [`MetroError::Generic`]. That includes text after the end of the document,
//! and a file that ends too early: it is the sign of a truncated download.
//!
//! Entries are read in full, unknown fields included, so the limits of
//! `serde_json` on values apply to them and reject the file too: a number too
//! large for a 64-bit float (`1e999`), half of a surrogate pair in a string, or
//! more than about 120 levels of nesting. Unknown fields of the document are
//! skipped without these limits.
//!
//! The error names one position, where reading stopped: a line counted from 1,
//! and the number of bytes read on that line, without the byte order mark.
//!
//! # Resources
//!
//! The entries are all in memory before they are converted, which stays
//! proportional to the size of the file. The nesting limit bounds the call
//! stack.

use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, error::Category};

use crate::{
    MetroError,
    interchange::{
        formats::text,
        model::{ImportItem, ItemFailure, ParsedImport},
    },
    youtube::{self, YoutubeInput},
};

/// What a `NewPipe` export must look like, for the error about other JSON.
const EXPECTED_DOCUMENT: &str = "expected an object with one `subscriptions` list";

/// The reason for an [`Entry::Other`].
const NOT_A_SUBSCRIPTION: &str =
    "not an object, or one that gives `service_id`, `url` or `name` more than once";

/// Ends the reasons for URLs that do not designate a channel. It asks for
/// another URL, since `metro feeds add` cannot find a channel from this one.
const ADD_HINT: &str =
    "to subscribe to a channel, give its URL, @handle or UC… id to `metro feeds add`";

/// The document. Unknown fields are ignored; a second `subscriptions` list is
/// an error, since keeping one of the two would lose the other silently.
///
/// Derived code also reads the list of the field values, `[[…]]`. No program
/// writes that, and its entries are checked like any other.
#[derive(Deserialize)]
struct Export {
    subscriptions: Vec<Entry>,
}

/// One entry of the list. Every JSON value is one, so that an entry of the
/// wrong shape fails alone instead of failing the file.
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    /// An object. A field holds any value, and `null` when it is missing.
    ///
    /// The fields are written here rather than in a struct of their own:
    /// derived code would also read such a struct from a list of its values.
    Subscription {
        #[serde(default)]
        service_id: Value,
        #[serde(default)]
        url: Value,
        #[serde(default)]
        name: Value,
    },
    /// Anything else, including an object that repeats one of the fields.
    Other(IgnoredAny),
}

/// Whether the text is a JSON object with a `subscriptions` list.
///
/// For the detection of the format, which gives the text up to the first byte
/// that is not UTF-8, without byte order marks.
pub(in crate::interchange) fn is_newpipe(content: &str) -> bool {
    /// The entries take no memory, as their type has no size.
    #[derive(Deserialize)]
    struct Outline {
        #[serde(rename = "subscriptions")]
        _subscriptions: Vec<IgnoredAny>,
    }

    // Derived code also reads a struct from the list of its field values, so
    // `[[]]` would pass for an export.
    content.trim_start().starts_with('{') && serde_json::from_str::<Outline>(content).is_ok()
}

/// Read the subscriptions of a `NewPipe` export.
///
/// The module documentation describes the accepted format. `YouTube` channels
/// are returned in file order, with their canonical feed URL and their name as
/// title. Entries that cannot be imported are returned as failures.
///
/// # Errors
///
/// Returns [`MetroError::Generic`], naming the line and column, if the file is
/// not UTF-8, not valid JSON, or not a `NewPipe` export: an object with one
/// `subscriptions` list.
pub fn parse_newpipe(bytes: &[u8]) -> Result<ParsedImport, MetroError> {
    let content = text::decode_utf8(bytes).map_err(|offset| invalid_encoding(bytes, offset))?;
    let export: Export = serde_json::from_str(content).map_err(|error| invalid_json(&error))?;

    let mut parsed = ParsedImport::default();
    for (index, entry) in export.subscriptions.iter().enumerate() {
        let (url, item) = match entry {
            Entry::Subscription {
                service_id,
                url,
                name,
            } => {
                let url = url.as_str().filter(|url| !url.trim().is_empty());
                (url, read_item(service_id, url, name.as_str()))
            }
            Entry::Other(_) => (None, Err(NOT_A_SUBSCRIPTION.to_string())),
        };
        match item {
            Ok(item) => parsed.items.push(item),
            Err(reason) => parsed.failures.push(ItemFailure {
                location: Some(format!("subscription {}", index + 1)),
                url: url.map(str::to_string),
                reason,
            }),
        }
    }
    Ok(parsed)
}

/// Convert the fields of one entry to an item for the import engine. `url` and
/// `name` are `None` when the entry has no usable one.
///
/// # Errors
///
/// Returns the reason why the entry cannot be imported.
fn read_item(
    service_id: &Value,
    url: Option<&str>,
    name: Option<&str>,
) -> Result<ImportItem, String> {
    // JSON has one number type: `0` and `0.0` are the same number.
    match service_id.as_f64() {
        Some(0.0) => {}
        Some(_) => {
            return Err(format!(
                "unsupported service {service_id}: only YouTube channels (`service_id` 0) can be \
                 imported"
            ));
        }
        None => return Err("`service_id` is missing or not a number".to_string()),
    }
    let url = url.ok_or("`url` is missing, blank or not a string")?;
    Ok(ImportItem {
        url: channel_feed_url(url)?,
        title: name.map(str::to_string),
        folder: None,
    })
}

/// The error for a file that is rejected as a whole.
///
/// `problem` must not hold a position. Control characters are escaped here,
/// once for all messages.
fn rejected(verdict: &str, line: usize, column: usize, problem: &str) -> MetroError {
    let problem = text::escape_controls(problem);
    MetroError::Generic(format!(
        "{verdict} at line {line} column {column}: {problem}"
    ))
}

/// The error for a file that is not UTF-8, where `offset` is the position of
/// the first invalid byte.
fn invalid_encoding(bytes: &[u8], offset: usize) -> MetroError {
    let valid = text::decode_utf8(&bytes[..offset]).unwrap_or_default();
    // The invalid byte counts as read, as it does in the errors of serde_json.
    let (line, column) = valid
        .split('\n')
        .fold((0, 0), |(line, _), text| (line + 1, text.len() + 1));
    rejected("invalid JSON", line, column, text::encoding_problem(bytes))
}

/// The error for a file that `serde_json` cannot read as an [`Export`].
fn invalid_json(error: &serde_json::Error) -> MetroError {
    let (line, column) = (error.line(), error.column());
    if error.classify() == Category::Data {
        // Valid JSON so far, but only the shape of the document can be wrong:
        // entries of any shape are accepted.
        return rejected("not a NewPipe export", line, column, EXPECTED_DOCUMENT);
    }
    let message = error.to_string();
    let problem = message
        .strip_suffix(&format!(" at line {line} column {column}"))
        .unwrap_or(&message);
    rejected("invalid JSON", line, column, problem)
}

/// The canonical feed URL of the channel that `url` designates by its id.
///
/// # Errors
///
/// Returns the reason why there is none, pointing to `metro feeds add`.
fn channel_feed_url(url: &str) -> Result<String, String> {
    match youtube::classify_input(url) {
        Ok(YoutubeInput::ChannelId(id)) => Ok(youtube::canonical_feed_url(&id)),
        Ok(YoutubeInput::Handle(_) | YoutubeInput::LegacyName { .. }) => Err(
            "the URL names the channel without its id, and imports do not look ids up; \
             add this URL with `metro feeds add`"
                .to_string(),
        ),
        Ok(YoutubeInput::Unsupported { .. } | YoutubeInput::NotYoutube) => Err(format!(
            "the URL is not that of a YouTube channel; {ADD_HINT}"
        )),
        // Without the name of the error class: this is not a usage error here.
        Err(MetroError::Usage(problem)) => Err(format!("{problem}; {ADD_HINT}")),
        Err(error) => Err(format!("{error}; {ADD_HINT}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNEL_URL: &str = "https://www.youtube.com/channel/UCmetroFixtureChannel001";
    const CHANNEL_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

    /// Wrap entries in a complete document.
    fn document(entries: &str) -> String {
        format!(r#"{{"app_version": "0.27.6", "subscriptions": [{entries}]}}"#)
    }

    /// A valid entry, whose title is `name`.
    fn valid_entry(name: &str) -> String {
        format!(r#"{{"service_id": 0, "url": "{CHANNEL_URL}", "name": "{name}"}}"#)
    }

    fn parse(text: &str) -> ParsedImport {
        parse_newpipe(text.as_bytes()).unwrap()
    }

    /// The only item of a document that has no failure.
    fn single_item(text: &str) -> ImportItem {
        let mut parsed = parse(text);
        assert_eq!(parsed.failures, [], "{text}");
        assert_eq!(parsed.items.len(), 1, "{text}");
        parsed.items.remove(0)
    }

    /// Parse `entry` between two valid ones, check that they are kept, and
    /// return its failure.
    fn failure(entry: &str) -> ItemFailure {
        let entries = [&valid_entry("Before"), entry, &valid_entry("After")].join(",");
        let mut parsed = parse(&document(&entries));
        let titles: Vec<_> = parsed
            .items
            .iter()
            .map(|item| item.title.as_deref())
            .collect();
        assert_eq!(titles, [Some("Before"), Some("After")], "{entry}");
        assert_eq!(parsed.failures.len(), 1, "{entry}");
        let failure = parsed.failures.remove(0);
        assert_eq!(failure.location.as_deref(), Some("subscription 2"));
        failure
    }

    /// Check that `bytes` are rejected with exactly this message, whose only
    /// position is the given one.
    fn assert_rejected(bytes: &[u8], message: &str) {
        let error = parse_newpipe(bytes).unwrap_err();
        let context = String::from_utf8_lossy(bytes);
        let MetroError::Generic(actual) = &error else {
            panic!("{context}: {error:?}");
        };
        assert_eq!(actual, message, "{context}");
    }

    // -----------------------------------------------------------------------
    // Channels
    // -----------------------------------------------------------------------

    #[test]
    fn test_channel_becomes_its_canonical_feed() {
        assert_eq!(
            single_item(&document(&valid_entry("A \\\"B\\\" \\u00e9"))),
            ImportItem {
                url: CHANNEL_FEED.to_string(),
                title: Some("A \"B\" é".to_string()),
                folder: None,
            }
        );
    }

    #[test]
    fn test_every_url_with_a_channel_id_is_accepted() {
        for url in [
            "http://www.youtube.com/channel/UCmetroFixtureChannel001",
            "https://youtube.com/channel/UCmetroFixtureChannel001",
            "https://m.youtube.com/channel/UCmetroFixtureChannel001",
            "http://m.youtube.com/channel/UCmetroFixtureChannel001/videos?a=b",
            r"https:\/\/www.youtube.com\/channel\/UCmetroFixtureChannel001",
            " https://www.youtube.com/channel/UCmetroFixtureChannel001/ ",
            CHANNEL_FEED,
            "UCmetroFixtureChannel001",
        ] {
            let entry = format!(r#"{{"service_id": 0, "url": "{url}", "name": "A"}}"#);
            assert_eq!(single_item(&document(&entry)).url, CHANNEL_FEED, "{url}");
        }
    }

    #[test]
    fn test_name_is_optional() {
        for (name, expected) in [
            ("", None),
            (r#", "name": null"#, None),
            (r#", "name": 7"#, None),
            (r#", "name": ["A"]"#, None),
            // The import engine treats a blank title as none.
            (r#", "name": """#, Some("")),
            (r#", "name": "  ""#, Some("  ")),
        ] {
            let entry = format!(r#"{{"service_id": 0, "url": "{CHANNEL_URL}"{name}}}"#);
            assert_eq!(
                single_item(&document(&entry)).title.as_deref(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn test_unknown_fields_are_ignored() {
        let text = format!(
            r#"{{"app_version_int": 1003, "Subscriptions": 1, "a": 1e999, "a": [{{"url": 1}}],
                "subscriptions": [{{"avatar": {{"url": [null]}}, "URL": 3, "url": "{CHANNEL_URL}",
                    "service_id": 0, "notify": true, "notify": 1}}],
                "groups": {{"subscriptions": "x"}}}}"#
        );
        assert_eq!(single_item(&text).url, CHANNEL_FEED);
    }

    #[test]
    fn test_empty_list_gives_nothing() {
        for text in [
            r#"{"subscriptions": []}"#,
            "\u{feff}{\"subscriptions\":[ ]}\r\n",
            "\u{feff}\u{feff}{\"subscriptions\":[]}",
            &document(""),
        ] {
            assert_eq!(parse(text), ParsedImport::default(), "{text}");
        }
    }

    #[test]
    fn test_any_spelling_of_zero_is_youtube() {
        for id in ["0", "-0", "0.0", "0e5"] {
            let entry = format!(r#"{{"service_id": {id}, "url": "{CHANNEL_URL}"}}"#);
            assert_eq!(single_item(&document(&entry)).url, CHANNEL_FEED, "{id}");
        }
    }

    // -----------------------------------------------------------------------
    // Rejected entries
    // -----------------------------------------------------------------------

    #[test]
    fn test_other_services_are_unsupported() {
        for (id, shown) in [
            ("1", "1"),
            ("-1", "-1"),
            ("0.5", "0.5"),
            ("4294967296", "4294967296"),
            ("18446744073709551615", "18446744073709551615"),
            // Too large for an integer, but still a number.
            ("100000000000000000000000", "1e+23"),
        ] {
            // The URL does not matter, not even one of YouTube.
            for url in ["https://sounds.example.com/artist", CHANNEL_URL] {
                let failure = failure(&format!(r#"{{"service_id": {id}, "url": "{url}"}}"#));
                assert_eq!(failure.url.as_deref(), Some(url));
                assert_eq!(
                    failure.reason,
                    format!(
                        "unsupported service {shown}: only YouTube channels (`service_id` 0) \
                         can be imported"
                    )
                );
            }
        }
    }

    #[test]
    fn test_channel_named_without_its_id_is_left_to_feeds_add() {
        for url in [
            "https://www.youtube.com/@fixture",
            "http://m.youtube.com/@fixture/videos",
            "https://www.youtube.com/c/fixture",
            "https://www.youtube.com/user/fixture",
        ] {
            let failure = failure(&format!(r#"{{"service_id": 0, "url": "{url}"}}"#));
            assert_eq!(failure.url.as_deref(), Some(url));
            assert!(
                failure
                    .reason
                    .ends_with("add this URL with `metro feeds add`"),
                "{url}: {}",
                failure.reason
            );
        }
    }

    /// `metro feeds add` would refuse most of these URLs too, so the reason
    /// must not say to give it this URL.
    #[test]
    fn test_url_that_is_not_a_channel_asks_for_the_one_of_the_channel() {
        for (url, problem) in [
            (
                "https://www.youtube.com/watch?v=abc",
                "not that of a YouTube channel",
            ),
            ("https://youtu.be/abc", "not that of a YouTube channel"),
            ("https://www.youtube.com/", "not that of a YouTube channel"),
            (
                "https://www.youtube.com/feeds/videos.xml?playlist_id=PLfixture01",
                "not that of a YouTube channel",
            ),
            (
                "https://example.com/channel/UCmetroFixtureChannel001",
                "not that of a YouTube channel",
            ),
            ("not a url", "not that of a YouTube channel"),
            (
                "https://www.youtube.com/channel/UCtooShort",
                "invalid YouTube channel id \"UCtooShort\"",
            ),
            (
                "https://www.youtube.com/channel/",
                "invalid YouTube channel id",
            ),
            ("https://www.youtube.com/@", "invalid YouTube channel name"),
            (
                "ftp://www.youtube.com/channel/UCmetroFixtureChannel001",
                "unsupported URL scheme \"ftp\"",
            ),
        ] {
            let ItemFailure {
                url: written,
                reason,
                ..
            } = failure(&format!(r#"{{"service_id": 0, "url": "{url}"}}"#));
            assert_eq!(written.as_deref(), Some(url));
            assert!(reason.contains(problem), "{url}: {reason}");
            assert!(reason.ends_with(ADD_HINT), "{url}: {reason}");
            assert!(!reason.contains("Usage error"), "{url}: {reason}");
        }
    }

    #[test]
    fn test_entry_that_is_not_an_object_fails_alone() {
        let list_of_values = format!(r#"[0, "{CHANNEL_URL}", "A"]"#);
        for entry in ["null", "true", "0", r#""UC""#, "[]", &list_of_values] {
            let failure = failure(entry);
            assert_eq!(failure.reason, NOT_A_SUBSCRIPTION, "{entry}");
            assert_eq!(failure.url, None, "{entry}");
        }
    }

    #[test]
    fn test_entry_without_a_usable_service_id_fails_alone() {
        for field in [
            "",
            r#", "service_id": null"#,
            r#", "service_id": "0""#,
            r#", "service_id": false"#,
            r#", "service_id": [0]"#,
            r#", "service_id": {"id": 0}"#,
        ] {
            let failure = failure(&format!(r#"{{"url": "{CHANNEL_URL}"{field}}}"#));
            assert_eq!(failure.reason, "`service_id` is missing or not a number");
            assert_eq!(failure.url.as_deref(), Some(CHANNEL_URL), "{field}");
        }
    }

    #[test]
    fn test_entry_without_a_usable_url_fails_alone() {
        for field in [
            "",
            r#", "url": null"#,
            r#", "url": " ""#,
            r#", "url": false"#,
            r#", "url": ["UCmetroFixtureChannel001"]"#,
        ] {
            let failure = failure(&format!(r#"{{"service_id": 0, "name": "A"{field}}}"#));
            assert_eq!(failure.reason, "`url` is missing, blank or not a string");
            assert_eq!(failure.url, None, "{field}");
        }
    }

    #[test]
    fn test_entry_with_a_repeated_field_fails_alone() {
        for repeated in [
            r#""service_id": 0"#,
            r#""url": "https://www.youtube.com/@other""#,
            r#""url": null"#,
            r#""name": "A""#,
            // Another spelling of the same key.
            r#""\u006eame": "B""#,
        ] {
            let failure = failure(&format!(
                r#"{{"service_id": 0, "url": "{CHANNEL_URL}", "name": "A", {repeated}}}"#
            ));
            assert_eq!(failure.reason, NOT_A_SUBSCRIPTION, "{repeated}");
        }
    }

    #[test]
    fn test_locations_count_every_entry() {
        let entries = format!(r#"1, {}, {{"service_id": 3}}, 2"#, valid_entry("A"));
        let parsed = parse(&document(&entries));
        let locations: Vec<_> = parsed
            .failures
            .iter()
            .filter_map(|failure| failure.location.as_deref())
            .collect();
        assert_eq!(
            locations,
            ["subscription 1", "subscription 3", "subscription 4"]
        );
        assert_eq!(parsed.items.len(), 1);
    }

    // -----------------------------------------------------------------------
    // Rejected files
    // -----------------------------------------------------------------------

    #[test]
    fn test_other_json_documents_are_not_exports() {
        for (text, line, column) in [
            ("{}", 1, 2),
            ("{\n  \"feeds\": []\n}", 3, 1),
            (r#"{"Subscriptions": []}"#, 1, 21),
            ("null", 1, 4),
            (r#""\u001b[2J""#, 1, 11),
            (r#"{"subscriptions": null}"#, 1, 22),
            (r#"{"subscriptions": {}}"#, 1, 18),
            (r#"{"subscriptions": "[]"}"#, 1, 22),
            (r#"{"subscriptions": [], "subscriptions": []}"#, 1, 37),
        ] {
            assert_rejected(
                text.as_bytes(),
                &format!(
                    "not a NewPipe export at line {line} column {column}: {EXPECTED_DOCUMENT}"
                ),
            );
        }
    }

    #[test]
    fn test_invalid_json_is_rejected_at_its_position() {
        for (text, line, column, problem) in [
            ("", 1, 0, "EOF while parsing a value"),
            ("\n\n", 3, 0, "EOF while parsing a value"),
            ("<opml/>", 1, 1, "expected value"),
            ("Channel Id,Channel Url\n", 1, 1, "expected value"),
            (
                "{\n  \"subscriptions\": [\n    {,}\n]}",
                3,
                6,
                "key must be a string",
            ),
            (r#"{"subscriptions": [1,]}"#, 1, 22, "trailing comma"),
            (r#"{"subscriptions": [1 2]}"#, 1, 22, "expected `,` or `]`"),
            // Also inside values that are not used.
            (
                r#"{"a": [tru], "subscriptions": []}"#,
                1,
                11,
                "expected ident",
            ),
            // Text after the document, such as a second one.
            (r#"{"subscriptions": []} {}"#, 1, 23, "trailing characters"),
            (
                r#"{"subscriptions": [{"service_id": 1e999}]}"#,
                1,
                39,
                "number out of range",
            ),
            // Entries are read in full, also what is not used.
            (
                r#"{"subscriptions": [{"x": "\ud800"}]}"#,
                1,
                33,
                "unexpected end of hex escape",
            ),
            // The byte order mark does not count.
            ("\u{feff}x", 1, 1, "expected value"),
        ] {
            assert_rejected(
                text.as_bytes(),
                &format!("invalid JSON at line {line} column {column}: {problem}"),
            );
        }
    }

    #[test]
    fn test_text_that_is_not_utf8_is_rejected_at_its_position() {
        for (bytes, line, column) in [
            (&b"{\"name\": \"Caf\xE9\"}"[..], 1, 14),
            (b"{\n\n  \"\xE9\"}", 3, 4),
            (b"\xEF\xBB\xBF{\"\xE9\"}", 1, 3),
            (b"\xEF\xBB\xBF\xEF\xBB\xBF{\"\xE9\"}", 1, 3),
        ] {
            assert_rejected(
                bytes,
                &format!(
                    "invalid JSON at line {line} column {column}: \
                     the text is not UTF-8, the only supported encoding"
                ),
            );
        }
    }

    #[test]
    fn test_utf16_is_named_in_the_error() {
        assert_rejected(
            b"\xFF\xFE{\0}\0",
            "invalid JSON at line 1 column 1: the text is UTF-16, not UTF-8, \
             the only supported encoding; save the file as UTF-8",
        );
    }

    /// Whatever the place a file is cut at, the channels before it are not
    /// imported as if they were all of them.
    #[test]
    fn test_truncated_file_is_rejected_wherever_it_ends() {
        let text = document(&format!("{}, {}", valid_entry("Été"), valid_entry("B")));
        assert_eq!(parse(&text).items.len(), 2);
        for end in 0..text.len() {
            let error = parse_newpipe(&text.as_bytes()[..end]).unwrap_err();
            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.starts_with("invalid JSON at line 1 column ")),
                "{end}: {error}"
            );
        }
    }

    /// Deep enough to overflow the stack if nesting had no limit.
    #[test]
    fn test_deep_nesting_is_skipped_or_rejected() {
        const DEPTH: usize = 50_000;
        let lists = format!("{}{}", "[".repeat(DEPTH), "]".repeat(DEPTH));
        let objects = format!("{}1{}", r#"{"url":"#.repeat(DEPTH), "}".repeat(DEPTH));

        for deep in [&lists, &objects] {
            let entry = valid_entry("A");
            let text = format!(r#"{{"a": {deep}, "subscriptions": [{entry}]}}"#);
            assert_eq!(single_item(&text).url, CHANNEL_FEED);

            for entry in [deep, &format!(r#"{{"x": {deep}}}"#)] {
                let error = parse_newpipe(document(entry).as_bytes()).unwrap_err();
                assert!(
                    matches!(&error, MetroError::Generic(message)
                        if message.ends_with("recursion limit exceeded")),
                    "{error}"
                );
            }
        }
    }
}

/// Tests on the shared export, alone and through the import engine.
#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use rusqlite::Connection;

    use super::*;
    use crate::{
        feed_sync::test_support::{self, MockFetcher},
        http::client::{FetchResult, FetchStatus},
        interchange::{self, ImportOptions, ImportReport},
        models::FeedKind,
        parse, test_utils,
    };

    const FIRST_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
    const SECOND_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel002";
    const MOBILE_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetro_Fixture-Chan-003";

    fn export() -> Vec<u8> {
        test_utils::load_fixture("import/newpipe.json").unwrap()
    }

    /// Parse and import a file whose channels all serve the shared channel
    /// feed. Also returns the URLs requested, sorted.
    fn import(conn: &mut Connection, bytes: &[u8]) -> (ImportReport, Vec<String>) {
        let videos = test_utils::load_fixture("youtube/videos.xml").unwrap();
        let fetcher = MockFetcher::new(|url, _, _| {
            let (feed, entries) = parse::parse_feed(&videos, Some(url))?;
            Ok(FetchResult {
                status: FetchStatus::Modified,
                feed: Some(feed),
                entries,
                etag: None,
                last_modified: None,
            })
        });
        let report = interchange::import_feeds(
            conn,
            &fetcher,
            parse_newpipe(bytes).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap();
        let mut requested: Vec<_> = fetcher.calls().into_iter().map(|call| call.url).collect();
        requested.sort_unstable();
        (report, requested)
    }

    #[test]
    fn test_channels_are_read_and_the_other_entries_fail() {
        let parsed = parse_newpipe(&export()).unwrap();

        let items: Vec<_> = parsed
            .items
            .iter()
            .map(|item| (item.url.as_str(), item.title.as_deref(), &item.folder))
            .collect();
        assert_eq!(
            items,
            [
                (FIRST_FEED, Some("Metro Fixture Channel"), &None),
                (SECOND_FEED, Some("Café \"Réseau\" & Friends 🚇"), &None),
                (MOBILE_FEED, Some("Mobile Channel"), &None),
            ]
        );

        let [other_service, malformed] = &parsed.failures[..] else {
            panic!("{:?}", parsed.failures);
        };
        assert_eq!(other_service.location.as_deref(), Some("subscription 2"));
        assert_eq!(
            other_service.url.as_deref(),
            Some("https://sounds.example.com/fixture-artist")
        );
        assert!(other_service.reason.contains("unsupported service"));
        assert_eq!(malformed.location.as_deref(), Some("subscription 4"));
        assert_eq!(
            malformed.url.as_deref(),
            Some("https://www.youtube.com/channel/UCtooShort")
        );
        assert!(malformed.reason.contains("metro feeds add"));
    }

    #[test]
    fn test_import_stores_channels_as_youtube_feeds() {
        let mut conn = test_utils::test_conn();

        let (report, requested) = import(&mut conn, &export());

        let added: Vec<_> = report
            .added
            .iter()
            .map(|feed| {
                (
                    feed.url.as_str(),
                    feed.title.as_str(),
                    feed.kind,
                    feed.folder.as_str(),
                )
            })
            .collect();
        assert_eq!(
            added,
            [
                (
                    FIRST_FEED,
                    "Metro Fixture Channel",
                    FeedKind::Youtube,
                    "Unsorted"
                ),
                (
                    SECOND_FEED,
                    "Café \"Réseau\" & Friends 🚇",
                    FeedKind::Youtube,
                    "Unsorted"
                ),
                (MOBILE_FEED, "Mobile Channel", FeedKind::Youtube, "Unsorted"),
            ]
        );
        assert_eq!(test_support::row_count(&conn, "feeds"), 3);
        // The rejected entries cost no request.
        assert_eq!(requested, [FIRST_FEED, SECOND_FEED, MOBILE_FEED]);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.exit_status().unwrap_err().exit_code(), 5);
    }

    #[test]
    fn test_import_titles_unnamed_channels_after_their_feed() {
        let mut conn = test_utils::test_conn();

        let (report, _) = import(
            &mut conn,
            br#"{"subscriptions": [
                {"service_id": 0, "url": "https://m.youtube.com/channel/UCmetroFixtureChannel001"},
                {"service_id": 0, "url": "UCmetroFixtureChannel002", "name": " "},
                {"service_id": 0, "url": "http://youtube.com/channel/UCmetroFixtureChannel001"}
            ]}"#,
        );

        let titles: Vec<_> = report
            .added
            .iter()
            .map(|feed| feed.title.as_str())
            .collect();
        assert_eq!(titles, ["Metro Fixture Channel", "Metro Fixture Channel"]);
        // Two URLs of one channel are one feed.
        assert_eq!(report.skipped.len(), 1);
        assert!(report.exit_status().is_ok());
    }

    #[test]
    fn test_importing_an_empty_export_does_nothing() {
        let mut conn = test_utils::test_conn();

        let (report, requested) = import(&mut conn, br#"{"subscriptions": []}"#);

        assert_eq!(report, ImportReport::default());
        assert!(report.exit_status().is_ok());
        assert_eq!(requested, [""; 0]);
        assert_eq!(test_support::row_count(&conn, "feeds"), 0);
    }
}
