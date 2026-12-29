//! Reading the elements of an HTML page and their attributes, for the feed
//! links of a page ([`crate::http::discovery`]) and the markers of a `YouTube`
//! channel page ([`crate::youtube`]), and decoding the bytes of a page. No I/O.

mod attributes;
mod decode;
mod elements;

pub(crate) use attributes::{has_token, matches_media_type};
#[expect(unused_imports, reason = "used once pages are fetched")]
pub(crate) use decode::decode_page;
pub(crate) use elements::elements;
