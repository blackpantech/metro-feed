//! `YouTube` channel rules for Metro.
//!
//! Every path that meets a channel (adding a feed, importing subscriptions,
//! storing and refreshing feeds) needs the same answers: is this a channel,
//! which one, and what is its feed URL? They live here, as pure functions
//! with no network or database access. The generic [`crate::url`] module
//! knows nothing about `YouTube`.
//!
//! - `channel`: [`ChannelId`], the validated `UC…` id. It is the only stable
//!   identity of a channel: handles and legacy names can change.
//!
//! # Recognized hosts
//!
//! Channel pages and feeds are recognized on `youtube.com`,
//! `www.youtube.com` and `m.youtube.com`, over `http` or `https`. `youtu.be`
//! only serves video links. Any other host is not `YouTube`.

mod channel;

pub use channel::ChannelId;
