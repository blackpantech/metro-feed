//! Video sites, recognized from the URL of a page, with no I/O.
//!
//! - `site`: [`is_video_site`] tells whether a link is on a video site. These
//!   pages hold no article to render, so [`crate::sites`] lists them among the
//!   links that open in the browser.
//! - `identity`: [`recognize`] tells which video a link shows, with one
//!   canonical URL for all the links of a video.
//!
//! These are two questions, because the answers differ: a playlist is on a
//! video site, but it is not a video.
//!
//! # Adding a video site
//!
//! 1. Create a module for the site, with a function that takes a parsed
//!    `http(s)` URL and tells whether it is on that site, as [`crate::youtube`]
//!    has `is_youtube_page`. A site that only needs this function is a file of
//!    this folder.
//! 2. Call the function in [`is_video_site`], and test it with look-alike
//!    hosts (`<site>.example.org`, `not<site>`).
//! 3. Add a function that finds the video of a URL and gives its canonical URL,
//!    as [`crate::youtube`] has `VideoId`, and call it in [`recognize`].
//!
//! No command changes. A site that anyone can host, such as `PeerTube`, has no
//! known host and cannot be recognized this way.

mod identity;
mod site;

#[expect(unused_imports, reason = "used by the storage of saved items")]
pub(crate) use identity::recognize;
pub(crate) use site::is_video_site;
