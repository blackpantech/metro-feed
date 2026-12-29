//! Network access over HTTP.
//!
//! - [`client`]: the [`client::Fetcher`] transport (conditional GET,
//!   timeouts, body cap, redirect limit). Parsing is delegated to
//!   [`crate::parse`].
//! - [`discovery`]: URL autodiscovery for `metro feeds add`, built on the
//!   same client.
//! - [`page`]: the web page of an entry, downloaded and decoded.
//! - [`youtube`]: `YouTube` handles and legacy names resolved to channel ids
//!   from the channel page.
//!
//! Nothing here touches the database; recording outcomes on feed rows is the
//! job of [`crate::feed_sync`].

pub mod client;
pub mod discovery;
pub mod page;
pub mod youtube;
