//! `YouTube` rules for Metro.
//!
//! Every path that meets a channel (adding a feed, importing subscriptions,
//! storing and refreshing feeds) needs the same answers: is this a channel,
//! which one, and what is its feed URL? The same goes for the links of a video.
//! The answers live here, as pure functions with no network or database access.
//! The generic [`crate::url`] module knows nothing about `YouTube`.
//!
//! - `channel`: [`ChannelId`], the validated `UC…` id. It is the only stable
//!   identity of a channel: handles and legacy names can change.
//! - `input`: [`classify_input`] tells what the user typed ([`YoutubeInput`]).
//!   A handle or legacy name must still be resolved to an id from its page.
//! - `feed_url`: one canonical feed URL per channel
//!   ([`canonical_feed_url`]), the way back to the id
//!   ([`channel_id_from_feed_url`], or [`channel_id_from_fetched_feed`] when
//!   the URL alone does not tell), and the page URLs ([`channel_url`],
//!   [`page_url`]).
//! - `page`: [`extract_channel_id`] reads the id from the HTML of a channel
//!   page, and `extract_video_title` the title from that of a watch page.
//! - `site`: `is_youtube_page` tells whether a link is on `YouTube`, whatever
//!   the page. Such a link opens in the browser instead of being rendered.
//! - `video`: `VideoId`, the validated id of a video, found in any of its
//!   links, and the one canonical URL they share.
//!
//! # Recognized hosts
//!
//! Channel pages and feeds are recognized on `youtube.com`, `www.youtube.com`
//! and `m.youtube.com`, over `http` or `https`. `youtu.be` only serves video
//! links. Any other host is not channel input.
//!
//! The links that open in the browser, and those of videos, are recognized on
//! more hosts, listed in `site`. That list does not change what can be
//! subscribed to.

mod channel;
mod feed_url;
mod input;
mod page;
#[cfg(any(test, feature = "test-utils"))]
pub mod samples;
mod site;
mod video;

pub use channel::ChannelId;
pub(crate) use feed_url::YOUTUBE_ORIGIN;
pub use feed_url::{
    ChannelPage, canonical_feed_url, channel_id_from_feed_url, channel_id_from_fetched_feed,
    channel_url, page_url,
};
pub use input::{LegacyKind, YoutubeInput, classify_input};
pub use page::extract_channel_id;
pub(crate) use page::extract_video_title;
pub(crate) use site::is_youtube_page;
pub(crate) use video::VideoId;
