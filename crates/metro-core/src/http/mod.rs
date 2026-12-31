//! Network access over HTTP.
//!
//! - [`client`]: the [`client::Fetcher`] transport (conditional GET,
//!   timeouts, body cap, redirect limit). Parsing is delegated to
//!   [`crate::parse`].
//! - [`discovery`]: URL autodiscovery for `metro feeds add`, built on the
//!   same client.
//! - [`page`]: a web page, downloaded and decoded, to read the article of an
//!   entry or to save a link.
//! - [`video_title`]: the title of a `YouTube` video, from its oEmbed document
//!   or its page.
//! - [`youtube`]: `YouTube` handles and legacy names resolved to channel ids
//!   from the channel page.
//!
//! Nothing here touches the database; recording outcomes on feed rows is the
//! job of [`crate::feed_sync`].

pub mod client;
pub mod discovery;
pub mod page;
pub mod video_title;
pub mod youtube;
