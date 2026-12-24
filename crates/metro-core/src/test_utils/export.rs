//! What tests of the export compare documents with.

use rusqlite::Connection;

use crate::interchange;

/// An exported OPML document without its date, the only part that changes from
/// one export to the next.
///
/// # Panics
///
/// If the document has no date, which fails the test.
#[must_use]
pub fn undated(document: &str) -> String {
    let (before, rest) = document.split_once("<dateCreated>").unwrap();
    let (_, after) = rest.split_once("</dateCreated>").unwrap();
    format!("{before}{after}")
}

/// The document that an export of the database gives, [`undated`].
///
/// # Panics
///
/// If the export fails, which fails the test.
#[must_use]
pub fn expected_document(conn: &mut Connection) -> String {
    let mut document = Vec::new();
    interchange::export_feeds_opml(conn, &mut document).unwrap();
    undated(&String::from_utf8(document).unwrap())
}
