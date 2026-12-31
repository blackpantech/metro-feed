//! Live checks that `YouTube` still answers as Metro expects: the pages of
//! channels, and the titles of videos.
//!
//! # Channel pages
//!
//! Adding a channel by its `@handle` reads the channel id from markers in the
//! HTML of the channel page ([`youtube::extract_channel_id`]). `YouTube` does
//! not document these markers and can change them at any time. The other tests
//! use recorded page structures, so they keep passing when that happens. Only
//! this test notices.
//!
//! # Titles of videos
//!
//! The title of a saved video comes from `YouTube`'s oEmbed endpoint, or from
//! the page of the video when the endpoint refuses it
//! ([`metro_core::http::video_title`]). Each source has its test. That of the
//! page replaces the endpoint with a local server that refuses every video, so
//! it does not depend on a video that forbids embedding staying so.
//!
//! [`youtube::extract_channel_id`]: metro_core::youtube::extract_channel_id
//!
//! # Running it
//!
//! Each test makes one request to `www.youtube.com`, so all are `#[ignore]`d:
//! neither CI nor a plain `cargo test` runs them.
//!
//! ```sh
//! cargo test -p metro-core --features test-utils --test youtube_live -- --ignored
//! ```
//!
//! It is a target of its own so that this command runs nothing else.
//!
//! # When it fails
//!
//! The error printed by the test tells the cases apart. For the channel:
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
//!
//! For the video:
//!
//! - `Network error`: as above, or the endpoint is gone if it lasts.
//! - `Not found: no YouTube video at`: the video is gone. Check it in a
//!   browser.
//! - `cannot read what YouTube says` or `YouTube gives no title`: the oEmbed
//!   document has changed.
//! - `Not found: no video title found`: the page no longer holds the marker.
//!   Look at its HTML and update the extraction and its fixture. Until then,
//!   videos that forbid embedding are saved with their URL as title.

use metro_core::{
    http::{
        discovery,
        video_title::{HttpVideoTitles, VideoTitles},
        youtube::{ChannelResolver, HttpChannelResolver},
    },
    test_server::{self, Reply},
    youtube::ChannelPage,
};

/// Handle of the official `YouTube` channel, the one least likely to be renamed
/// or deleted.
const HANDLE: &str = "YouTube";

/// Id of that channel. A channel keeps its id forever.
const CHANNEL_ID: &str = "UCBR8-60-B28hp2BmDPdntcQ";

/// The first video of the site, public since 2005 and the one least likely to
/// be deleted.
const VIDEO: &str = "https://www.youtube.com/watch?v=jNQXAC9IVRw";

/// Title of that video.
const VIDEO_TITLE: &str = "Me at the zoo";

#[test]
#[ignore = "requires network access; run with `cargo test -p metro-core --features test-utils --test youtube_live -- --ignored`"]
fn handle_resolves_to_its_known_channel_id() {
    let id = HttpChannelResolver::default()
        .resolve(ChannelPage::Handle(HANDLE))
        .unwrap_or_else(|error| panic!("cannot resolve @{HANDLE}: {error}"));

    assert_eq!(id.as_str(), CHANNEL_ID);
}

#[test]
#[ignore = "requires network access; run with `cargo test -p metro-core --features test-utils --test youtube_live -- --ignored`"]
fn video_title_comes_from_oembed() {
    let title = HttpVideoTitles::default()
        .title(VIDEO)
        .unwrap_or_else(|error| panic!("no title for {VIDEO}: {error}"));

    assert_eq!(title, VIDEO_TITLE);
}

#[test]
#[ignore = "requires network access; run with `cargo test -p metro-core --features test-utils --test youtube_live -- --ignored`"]
fn title_of_a_refused_video_comes_from_its_page() {
    let (refusing, _requests) =
        test_server::serve(|_| Reply::new("401 Unauthorized", "Unauthorized"));

    let title = HttpVideoTitles::new(discovery::discovery_config(), refusing)
        .title(VIDEO)
        .unwrap_or_else(|error| panic!("no title in the page of {VIDEO}: {error}"));

    assert_eq!(title, VIDEO_TITLE);
}
