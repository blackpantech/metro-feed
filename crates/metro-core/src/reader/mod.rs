//! Turning the HTML of a page into an article, and HTML into text for a
//! terminal. No I/O.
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
//! - `render`: [`render()`] turns HTML into text of a given width and a list of
//!   links, and [`render_feed_text`] does the same for the text of a feed. The
//!   steps are in files of their own: `outline` (what to show, and how),
//!   `inline` (the marks inside a paragraph), `links` (absolute addresses),
//!   `layout` (the lines), `wrapping` (what a line break cannot cut) and `text`
//!   (control characters). `tags` tells the HTML of a feed from its plain text.
//!
//! The article stays in HTML until it is shown, because that form can be
//! rendered at any width.
//!
//! The HTML comes from anybody. A new function that reads some starts with
//! `document::parse`, and never gives the raw text to another parser.

mod address;
mod document;
mod extract;
mod inline;
mod layout;
mod links;
mod outline;
mod render;
#[cfg(test)]
mod samples;
mod sink;
mod tags;
mod text;
mod wrapping;

#[expect(unused_imports, reason = "used once entries can be read")]
pub(crate) use extract::{ExtractedArticle, extract_article};
#[expect(unused_imports, reason = "used once entries can be read")]
pub(crate) use render::{RenderedText, render, render_feed_text};
