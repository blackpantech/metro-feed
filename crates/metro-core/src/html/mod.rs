//! Reading the elements of an HTML page and their attributes, for the feed links of a page
//! ([`crate::http::discovery`]) and the markers of a `YouTube` channel page
//! ([`crate::youtube`]). No I/O.

mod attributes;
mod elements;

pub(crate) use attributes::{has_token, matches_media_type};
pub(crate) use elements::elements;
