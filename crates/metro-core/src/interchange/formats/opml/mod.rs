//! OPML 1.0 and 2.0, the format most feed readers export.
//!
//! - `parser`: [`parse_opml`] is permissive about the OPML dialect, because
//!   readers write many, and strict about the XML itself, because a damaged
//!   file must not turn into a silently partial import.
//! - `writer`: [`write_opml`] writes the plainest OPML 2.0.
//! - `syntax`: what both need to know of XML and OPML.
//!
//! What the writer produces, the parser reads back: `tests` checks it with the
//! whole export and import. `test_support` is what the tests of both share.

mod parser;
mod syntax;
#[cfg(test)]
mod test_support;
mod writer;

#[cfg(all(test, feature = "test-utils"))]
mod tests;

pub(in crate::interchange) use parser::is_opml;
pub use parser::parse_opml;
pub use writer::write_opml;
