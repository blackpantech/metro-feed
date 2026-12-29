//! The default browser of the desktop.
//!
//! [`SystemBrowser`] relies on the `open` crate, which runs the launcher of the
//! platform: `xdg-open`, then `gio` and the ones of GNOME and KDE on Linux
//! (after PowerShell on WSL), `open` on macOS, PowerShell's `Start-Process` on
//! Windows, or Explorer if PowerShell cannot be started.
//!
//! Some launchers are shells or shell scripts, but the URL always reaches them
//! as data: one argument, or the `OPEN_RS_TARGET` environment variable for
//! PowerShell. It is never inserted into the text of a command or a script.
//!
//! # Waiting for the launcher
//!
//! A launcher is watched for `LAUNCH_WINDOW` at most, which is how a machine
//! without a browser is noticed. One that is still running by then counts as a
//! success and is left alone. Waiting for its end is not an option: on some
//! Linux desktops, the launcher runs the browser itself and only ends when the
//! browser is closed.
//!
//! The launcher has null standard streams, so it cannot write into the output
//! of a command. It runs in a session of its own (a process group on Windows),
//! so it outlives Metro, and Ctrl+C in the terminal does not reach it.
//!
//! Some limits remain:
//!
//! - a launcher that fails after the window is not noticed, and no other one is
//!   tried;
//! - a launcher can report success although nothing was shown;
//! - on Linux, a launcher that fails within the window is followed by the next
//!   one. If it had already shown the page, the link opens twice;
//! - the window applies to each launcher. Several that fail slowly, one after
//!   the other, make the whole call last longer than one window.

use std::{
    io::{self, ErrorKind},
    time::Duration,
};

use ::url::Url;

use super::Browser;

/// How long each launcher is watched for a failure.
///
/// It leaves time for a launcher that is slow to start, such as PowerShell, to
/// report a failure. It stays short because the user waits for all of it when
/// the launcher runs the browser itself.
const LAUNCH_WINDOW: Duration = Duration::from_secs(2);

/// Production [`Browser`]: the program the desktop opens web links with.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemBrowser;

impl Browser for SystemBrowser {
    fn open(&self, url: &Url) -> io::Result<()> {
        open::that_detached_with_timeout(url.as_str(), LAUNCH_WINDOW).map_err(launch_error)
    }
}

/// Reword an error of the `open` crate for the user.
///
/// When a launcher fails, the crate quotes its whole command line: the URL a
/// second time, or a script of several lines for PowerShell. When there is no
/// launcher, it only has the "no such file" error of the last one it tried. Any
/// other error comes from the system and is kept, such as a launcher that the
/// user may not run.
fn launch_error(error: io::Error) -> io::Error {
    match error.kind() {
        ErrorKind::NotFound => io::Error::new(
            ErrorKind::NotFound,
            "this system has no program to open links with",
        ),
        ErrorKind::Other => io::Error::other("the program that opens links reported a failure"),
        _ => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_launch_errors_are_worded_for_the_user() {
        for (error, message) in [
            (
                io::Error::new(ErrorKind::NotFound, "No such file or directory"),
                "this system has no program to open links with",
            ),
            (
                io::Error::other(r#"Launcher "xdg-open" "https://example.com/" failed"#),
                "the program that opens links reported a failure",
            ),
            (
                io::Error::new(ErrorKind::PermissionDenied, "Permission denied"),
                "Permission denied",
            ),
        ] {
            let kind = error.kind();
            let reworded = launch_error(error);
            assert_eq!(reworded.kind(), kind);
            assert_eq!(reworded.to_string(), message);
        }
    }
}
