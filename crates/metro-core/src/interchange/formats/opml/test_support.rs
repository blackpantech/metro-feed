//! What the tests of the parser and of the writer share. No I/O, so that they
//! run without the `test-utils` feature.

use super::parser;

/// `(url, title, folder)` of each feed that the parser finds in a document
/// without failures.
pub(super) fn items(document: impl AsRef<[u8]>) -> Vec<(String, Option<String>, Option<String>)> {
    let parsed = parser::parse_opml(document.as_ref()).unwrap();
    assert_eq!(parsed.failures, []);
    parsed
        .items
        .into_iter()
        .map(|item| (item.url, item.title, item.folder))
        .collect()
}
