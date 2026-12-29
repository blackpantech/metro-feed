//! Video sites, recognized from the URL of a page, with no I/O.
//!
//! - `site`: [`is_video_site`] tells whether a link is on a video site.
//!
//! These pages hold no article to render, so [`crate::sites`] lists them among
//! the links that open in the browser.
//!
//! # Adding a video site
//!
//! 1. Create a module for the site, with a function that takes a parsed
//!    `http(s)` URL and tells whether it is on that site, as [`crate::youtube`]
//!    has `is_youtube_page`. A site that only needs this function is a file of
//!    this folder.
//! 2. Call the function in [`is_video_site`], and test it with look-alike
//!    hosts (`<site>.example.org`, `not<site>`).
//!
//! No command changes. A site that anyone can host, such as `PeerTube`, has no
//! known host and cannot be recognized this way.

mod site;

pub(crate) use site::is_video_site;
