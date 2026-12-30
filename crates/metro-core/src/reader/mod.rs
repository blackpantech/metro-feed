//! Turning the HTML of a page into an article that can be read as text. No I/O.
//!
//! - `document`: the one parse that every piece of HTML goes through, whether a
//!   page or a feed gave it. It refuses HTML built to use up the time, the
//!   memory or the stack of the program.
//! - `sink`: where the parser of `document` puts the elements, with a count of
//!   their attributes.
//! - `address`: how much text the relative addresses of a page gain once they
//!   are absolute.
//! - `extract`: [`extract_article`] finds the article of a page, and gives its
//!   title, its author and its cleaned HTML.
//!
//! The article stays in HTML here, because that form can be rendered at any
//! width.
//!
//! The HTML comes from anybody. A new function that reads some starts with
//! `document::parse`, and never gives the raw text to another parser.

mod address;
mod document;
mod extract;
#[cfg(test)]
mod samples;
mod sink;

#[expect(unused_imports, reason = "used once entries can be read")]
pub(crate) use extract::{ExtractedArticle, extract_article};
