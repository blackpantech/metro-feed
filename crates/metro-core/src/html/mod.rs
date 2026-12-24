//! Reading the attributes of HTML elements, for the feed links of a page
//! ([`crate::http::discovery`]) and the markers of a `YouTube` channel page
//! ([`crate::youtube`]). No I/O.

mod attributes;

pub(crate) use attributes::{has_token, matches_media_type};
