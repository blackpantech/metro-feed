//! Opening links in the default browser.
//!
//! - `link`: the [`Browser`] trait, and `open_link`, the only function that
//!   calls it. It checks the link first, so no caller can skip the check.
//! - `system`: [`SystemBrowser`], the browser the desktop is configured with.
//!
//! # Which links are opened
//!
//! Only absolute `http` and `https` URLs. Links come from remote feeds, and
//! another scheme could open a local file (`file:`) or start another program.
//! The rule is the one of every URL to request (`url::parse_http_url`), but a
//! refused link is a [`MetroError::Generic`](crate::MetroError::Generic) and
//! not a usage error: the user typed an entry ID, not the link.
//!
//! # Testing seam
//!
//! Callers take a [`Browser`], so their tests inject
//! `test_utils::MockBrowser`. No test may call [`SystemBrowser`], which would
//! open a window on the developer's desktop.

mod link;
mod system;

pub use link::Browser;
pub(crate) use link::open_link;
pub use system::SystemBrowser;
