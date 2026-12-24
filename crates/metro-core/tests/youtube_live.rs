//! Live check that `YouTube` channel pages can still be resolved.
//!
//! Adding a channel by its `@handle` reads the channel id from markers in the
//! HTML of the channel page ([`youtube::extract_channel_id`]). `YouTube` does
//! not document these markers and can change them at any time. The other tests
//! use recorded page structures, so they keep passing when that happens. Only
//! this test notices.
//!
//! [`youtube::extract_channel_id`]: metro_core::youtube::extract_channel_id
//!
//! # Running it
//!
//! It makes one request to `www.youtube.com`, so it is `#[ignore]`d: neither
//! CI nor a plain `cargo test` runs it.
//!
//! ```sh
//! cargo test -p metro-core --features test-utils --test youtube_live -- --ignored
//! ```
//!
//! It is a target of its own so that this command runs nothing else.
//!
//! # When it fails
//!
//! The error printed by the test tells the cases apart:
//!
//! - `Network error`: there is no network, or `YouTube` is unreachable or
//!   refuses the request (HTTP 429 or 5xx). Try again later. This says nothing
//!   about the markers.
//! - `Not found: no YouTube channel at`: the handle is gone. Check it in a
//!   browser.
//! - `Not found: YouTube asks for cookie consent`: the consent cookie sent by
//!   [`metro_core::http::youtube`] is no longer accepted.
//! - `Not found: no channel id found`: the page no longer holds any known
//!   marker. Look at its HTML and update the extraction and its fixture. Until
//!   then, users can still pass the channel's `UC…` id.
//! - Another id than expected: a marker now names another channel. This is the
//!   worst case, since users would be subscribed to the wrong one.

use metro_core::{
    http::youtube::{ChannelResolver, HttpChannelResolver},
    youtube::ChannelPage,
};

/// Handle of the official `YouTube` channel, the one least likely to be renamed
/// or deleted.
const HANDLE: &str = "YouTube";

/// Id of that channel. A channel keeps its id forever.
const CHANNEL_ID: &str = "UCBR8-60-B28hp2BmDPdntcQ";

#[test]
#[ignore = "requires network access; run with `cargo test -p metro-core --features test-utils --test youtube_live -- --ignored`"]
fn handle_resolves_to_its_known_channel_id() {
    let id = HttpChannelResolver::default()
        .resolve(ChannelPage::Handle(HANDLE))
        .unwrap_or_else(|error| panic!("cannot resolve @{HANDLE}: {error}"));

    assert_eq!(id.as_str(), CHANNEL_ID);
}
