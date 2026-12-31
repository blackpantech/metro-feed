//! Metro CLI library.
//!
//! A thin frontend over `metro-core` ("two frontends, one core"): this crate
//! parses arguments with `clap`, opens the database, calls core APIs and
//! renders their results. It contains no product rules.
//!
//! # Structure
//!
//! - [`Cli`] / [`Commands`]: the argument model. Global flags live on
//!   [`Cli`]; each command family is one [`Commands`] variant whose argument
//!   types and handler live in their own module (`feeds`, `folders`, `list`,
//!   `refresh` for `refresh` and `view`, `reading` for `read`, `mark` and
//!   `open`, `saving` for `save`, `move`, `archive`, `unarchive` and `rm`,
//!   `data` for `import` and `export`), each exposing a handler taking `(args,
//!   conn, output)`.
//! - stderr carries errors and, for `refresh` and `import` only, a progress
//!   line (`progress`) drawn when stderr is a terminal and `--json` is off;
//!   stdout only carries results, or the document of an `export` without `-o`.
//! - `command_line`: parses the arguments, and removes their control characters
//!   from the errors of `clap`.
//! - `database`: opens the migrated database (`--db` override or the
//!   platform default), delegating to `metro_core::db`.
//! - `folder_flag`: the optional `--folder` of `feeds`, `refresh`, `mark`,
//!   `list` and `save`.
//! - `output`: the human / tab-separated / NDJSON renderings every command
//!   shares, selected once from `--json` and whether stdout is a terminal.
//! - `terminal`: the width of the text of `read`, from `--width` or the size of
//!   the terminal.
//!
//! # Exit codes
//!
//! [`run`] returns the process exit code instead of exiting, so the
//! dispatcher binary owns `std::process::exit`. The mapping is not
//! duplicated here:
//!
//! - argument errors are reported by `clap`, whose exit code is 2 for usage
//!   errors (matching `MetroError::Usage`) and 0 for `--help` / `--version`;
//! - arguments that parse but break a rule of the core (a blank name, `--jobs
//!   0`) are refused by the family's `check`, before the database is opened, and
//!   printed like command failures, as `metro: Usage error: …`;
//! - command failures are `MetroError`s, printed to stderr as
//!   `metro: <error>` and mapped with `MetroError::exit_code`. Messages can
//!   quote imported files, servers and paths, so they are sanitized like
//!   results.
//!
//! # Arguments that are not Unicode
//!
//! File names can be any bytes on Unix, so [`run`] takes `OsString`s. Path
//! arguments (`--db`, the file of `import`, `-o` of `export`) must therefore
//! stay `PathBuf`s. Windows also has file names that are not Unicode, but
//! `SQLite` needs a Unicode path there, so such a `--db` is an error (exit code
//! 1). Every other argument is text, for which `clap` reports a usage error.
//! Results and messages show a path with U+FFFD in place of what is not Unicode.

use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use clap::{ArgAction, CommandFactory, Parser, Subcommand};
use metro_core::MetroError;

use crate::{
    data::{ExportArgs, ImportArgs},
    feeds::FeedsArgs,
    folders::FoldersArgs,
    list::ListArgs,
    output::{IgnoreBrokenPipe, Output, OutputFormat},
    reading::{MarkArgs, OpenArgs, ReadArgs},
    refresh::{RefreshArgs, ViewArgs},
    saving::{ItemsArgs, MoveArgs, SaveArgs},
};

mod command_line;
mod data;
mod database;
mod feeds;
mod folder_flag;
mod folders;
mod list;
mod output;
mod progress;
mod reading;
mod refresh;
mod saving;
mod terminal;

/// Metro feed manager
#[derive(Debug, Parser)]
#[command(name = "metro")]
#[command(about = "Metro feed manager", long_about = None)]
#[command(version)]
pub struct Cli {
    /// Verbose output (inert until wired up)
    #[arg(short = 'v', long = "verbose", global = true, action = ArgAction::Count)]
    pub verbose: u8,

    /// Log configuration (inert until wired up)
    #[arg(long = "log", global = true)]
    pub log: Option<String>,

    /// Machine-readable output: one JSON object per line (NDJSON for lists)
    #[arg(long = "json", global = true)]
    pub json: bool,

    /// Database file to use instead of the default `metro.db` in the data directory
    #[arg(long = "db", global = true, value_name = "PATH")]
    pub db: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Top-level commands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Manage feed subscriptions
    Feeds(FeedsArgs),
    /// Manage feed and saved-item folders
    Folders(FoldersArgs),
    /// Fetch every feed, or only the given feeds or folder, in parallel
    Refresh(RefreshArgs),
    /// List a feed's entries, newest first
    View(ViewArgs),
    /// Print the article of an entry or saved item, or open a video or Wikipedia in the browser
    Read(ReadArgs),
    /// Mark entries and saved items read or unread: by ID, feed or folder, or all entries at once
    Mark(MarkArgs),
    /// Open an entry, a saved item, or the site of a feed, in the default browser
    Open(OpenArgs),
    /// Save a link, or the link of an entry, to read or watch it later
    Save(SaveArgs),
    /// List the saved items, the archived ones, the unread entries of all feeds, or the feeds
    List(ListArgs),
    /// Move saved items to another saved folder
    Move(MoveArgs),
    /// Archive saved items: they leave the list of saved items, and their copies never expire
    Archive(ItemsArgs),
    /// Put archived items back in the list of saved items
    Unarchive(ItemsArgs),
    /// Remove saved items and their copies
    Rm(ItemsArgs),
    /// Subscribe to the feeds listed in a file.
    // Explicit text: the backticks clippy's doc_markdown wants around
    // "NewPipe" would show in the help.
    #[command(about = "Import feed subscriptions from an OPML, NewPipe or Google Takeout file")]
    Import(ImportArgs),
    /// Export feed subscriptions and their folders as an OPML document
    Export(ExportArgs),
}

/// Run the CLI with the full argv (including the program name) and return
/// the process exit code.
///
/// Writes results to stdout and errors to stderr. No argument makes it panic,
/// valid Unicode or not.
#[must_use]
pub fn run(args: &[OsString]) -> i32 {
    let cli = match command_line::parse(args) {
        Ok(cli) => cli,
        Err(err) => {
            // `print` routes help/version to stdout and errors to stderr,
            // with colors when appropriate. A failure to print leaves nothing
            // more useful to report.
            let _ = err.print();
            return err.exit_code();
        }
    };

    let stdout = io::stdout();
    let stdout_is_terminal = stdout.is_terminal();
    let mut out = IgnoreBrokenPipe::new(stdout.lock());
    // stderr is not locked for the whole run: the progress line is written
    // from a helper thread through its own handle, which would
    // deadlock on a lock held here. `Stderr` is unbuffered, so the two
    // handles never interleave partial lines.
    let mut err = io::stderr();
    let mut progress = io::stderr();
    let progress: Option<&mut (dyn Write + Send)> = if progress.is_terminal() {
        Some(&mut progress)
    } else {
        None
    };
    execute(&cli, &mut out, &mut err, stdout_is_terminal, progress)
}

/// Execute parsed arguments, writing results to `out` and errors to `err`,
/// and return the exit code.
///
/// `progress` is where long-running commands may draw progress (stderr when
/// it is a terminal, else `None`); it is only used when `--json` is off.
///
/// Separated from [`run`] so tests can capture every stream and choose the
/// terminal/pipe rendering.
fn execute(
    cli: &Cli,
    out: &mut dyn Write,
    err: &mut dyn Write,
    stdout_is_terminal: bool,
    progress: Option<&mut (dyn Write + Send)>,
) -> i32 {
    let result = match &cli.command {
        // `metro <global flags>` without a command: show the top-level help.
        None => {
            write!(out, "{}", Cli::command().render_help()).map_err(|e| output::write_error(&e))
        }
        Some(command) => {
            let format = OutputFormat::select(cli.json, stdout_is_terminal);
            dispatch(cli, command, &mut Output::new(out, format), progress)
        }
    }
    .and_then(|()| out.flush().map_err(|e| output::write_error(&e)));

    match result {
        Ok(()) => MetroError::Ok.exit_code(),
        Err(error) => {
            // Nothing more useful can be done if stderr itself is broken.
            let message = error.to_string();
            let _ = writeln!(err, "metro: {}", output::sanitize(&message));
            error.exit_code()
        }
    }
}

/// Route a parsed command to its handler.
///
/// Each arm opens the database only if the command needs it, then hands the
/// family's arguments, the connection and the shared output to the family
/// module's `run`. Opening creates the file, so usage errors (the family's
/// `check`) and unreadable import files are reported before it.
fn dispatch(
    cli: &Cli,
    command: &Commands,
    output: &mut Output<'_>,
    progress: Option<&mut (dyn Write + Send)>,
) -> Result<(), MetroError> {
    match command {
        Commands::Feeds(args) => {
            feeds::check(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            feeds::run(args, &mut conn, output)
        }
        Commands::Folders(args) => {
            folders::check(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            folders::run(args, &mut conn, output)
        }
        Commands::Refresh(args) => {
            refresh::check_refresh(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            // `--json` output is for machines: no progress noise at all.
            let progress = progress.filter(|_| !cli.json);
            refresh::run_refresh(args, &mut conn, output, progress)
        }
        Commands::View(args) => {
            refresh::check_view(args)?;
            let conn = database::open(cli.db.as_deref())?;
            refresh::run_view(args, &conn, output)
        }
        Commands::Read(args) => {
            reading::check_read(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            reading::run_read(args, &mut conn, output)
        }
        Commands::Mark(args) => {
            reading::check_mark(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            reading::run_mark(args, &mut conn, output)
        }
        Commands::Open(args) => {
            reading::check_open(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            reading::run_open(args, &mut conn, output)
        }
        Commands::Save(args) => {
            saving::check_save(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            saving::run_save(args, &mut conn, output)
        }
        Commands::List(args) => {
            list::check(args)?;
            let conn = database::open(cli.db.as_deref())?;
            list::run(args, &conn, output)
        }
        Commands::Move(args) => {
            saving::check_move(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            saving::run_move(args, &mut conn, output)
        }
        Commands::Archive(args) => {
            let mut conn = database::open(cli.db.as_deref())?;
            saving::run_archive(args, &mut conn, output)
        }
        Commands::Unarchive(args) => {
            let mut conn = database::open(cli.db.as_deref())?;
            saving::run_unarchive(args, &mut conn, output)
        }
        Commands::Rm(args) => {
            let mut conn = database::open(cli.db.as_deref())?;
            saving::run_rm(args, &mut conn, output)
        }
        Commands::Import(args) => {
            // A bad file must not create a database, so it is read first.
            let subscriptions = data::read_import(args)?;
            let mut conn = database::open(cli.db.as_deref())?;
            let progress = progress.filter(|_| !cli.json);
            data::run_import(args, subscriptions, &mut conn, output, progress)
        }
        Commands::Export(args) => {
            let mut conn = database::open(cli.db.as_deref())?;
            data::run_export(args, &mut conn, output)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use clap::error::ErrorKind;

    use super::*;

    #[test]
    fn test_version_exits_successfully() {
        let err = command_line::try_parse(&["--version"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayVersion);
        assert_eq!(err.exit_code(), MetroError::Ok.exit_code());
    }

    #[test]
    fn test_verbose_flag_accepted() {
        let cli = command_line::try_parse(&["-v", "folders", "list"]).unwrap();
        assert_eq!(cli.verbose, 1);
    }

    #[test]
    fn test_log_flag_accepted() {
        let cli = command_line::try_parse(&["--log", "debug", "folders", "list"]).unwrap();
        assert_eq!(cli.log.as_deref(), Some("debug"));
    }

    #[test]
    fn test_global_flags_accepted_after_subcommand() {
        let cli = command_line::try_parse(&["folders", "list", "--json", "--db", "x.db"]).unwrap();
        assert!(cli.json);
        assert_eq!(cli.db.as_deref(), Some(Path::new("x.db")));
    }

    #[test]
    fn test_usage_error_exit_code_matches_core_contract() {
        let err = command_line::try_parse(&["nope"]).unwrap_err();
        assert_eq!(
            err.exit_code(),
            MetroError::Usage(String::new()).exit_code()
        );
    }

    #[test]
    fn test_folders_help_works() {
        let err = command_line::try_parse(&["folders", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        assert_eq!(err.exit_code(), 0);
        let help = err.to_string();
        for sub in ["list", "add", "rename", "remove"] {
            assert!(help.contains(sub), "missing {sub} in:\n{help}");
        }
    }

    #[test]
    fn test_feeds_help_works() {
        let err = command_line::try_parse(&["feeds", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        assert_eq!(err.exit_code(), 0);
        let help = err.to_string();
        for sub in ["add", "list", "remove", "move", "rename", "info"] {
            assert!(help.contains(sub), "missing {sub} in:\n{help}");
        }

        let err = command_line::try_parse(&["feeds", "add", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let help = err.to_string();
        for flag in ["--folder", "--title", "--dry-run"] {
            assert!(help.contains(flag), "missing {flag} in:\n{help}");
        }
        for form in [
            "Feed URL",
            "blog homepage",
            "YouTube channel URL",
            "@handle",
            "UC… id",
        ] {
            assert!(help.contains(form), "missing {form} in:\n{help}");
        }
    }

    #[test]
    fn test_help_of_commands_with_flags_works() {
        for (command, flags) in [
            ("refresh", &["--folder", "--jobs", "FEED_ID"][..]),
            ("view", &["--unread", "--limit", "FEED_ID"][..]),
            (
                "read",
                &[
                    "ENTRY_ID|ITEM_ID",
                    "--refresh",
                    "--raw",
                    "--width",
                    "--no-mark",
                ][..],
            ),
            (
                "mark",
                &[
                    "unread",
                    "ENTRY_ID|ITEM_ID",
                    "--feed",
                    "--folder",
                    "--kind",
                    "--all",
                ][..],
            ),
            ("open", &["ENTRY_ID|FEED_ID|ITEM_ID", "--no-mark"][..]),
            (
                "save",
                &[
                    "URL|ENTRY_ID",
                    "--folder",
                    "--title",
                    "--cache",
                    "--no-fetch",
                ][..],
            ),
            (
                "list",
                &[
                    "saved", "archived", "unread", "feeds", "--folder", "--limit", "--sort",
                ][..],
            ),
            ("move", &["ITEM_ID", "--folder"][..]),
            ("archive", &["ITEM_ID"][..]),
            ("unarchive", &["ITEM_ID"][..]),
            ("rm", &["ITEM_ID"][..]),
        ] {
            let err = command_line::try_parse(&[command, "--help"]).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::DisplayHelp);
            assert_eq!(err.exit_code(), 0);
            let help = err.to_string();
            for flag in flags {
                assert!(help.contains(flag), "missing {flag} in:\n{help}");
            }
        }
    }

    #[test]
    fn test_no_subcommand_prints_help() {
        let cli = command_line::try_parse(&["-v"]).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(execute(&cli, &mut out, &mut err, false, None), 0);
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("folders"), "{out}");
        assert!(out.contains("feeds"), "{out}");
        assert!(out.contains("refresh"), "{out}");
        assert!(out.contains("view"), "{out}");
        assert!(out.contains("  read "), "{out}");
        assert!(out.contains("mark"), "{out}");
        assert!(out.contains("  open "), "{out}");
        assert!(out.contains("  list "), "{out}");
        for command in ["save", "move", "archive", "unarchive", "rm"] {
            assert!(out.contains(&format!("\n  {command} ")), "{command}: {out}");
        }
        assert!(out.contains("import"), "{out}");
        assert!(out.contains("export"), "{out}");
        assert_eq!(err, b"");
    }

    #[test]
    fn test_cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}

/// End-to-end tests: argv → exit code + captured stdout/stderr, against a
/// temporary on-disk database passed with `--db`.
///
/// A test that exports to a file does it in its own [`TempDir`]: the export
/// first writes a temporary file next to its target, under a name that is the
/// same for the whole process, so tests sharing a directory would collide.
#[cfg(all(test, feature = "test-utils"))]
mod end_to_end_tests {
    #[cfg(unix)]
    use std::os::unix::{self, ffi::OsStrExt};
    use std::{ffi::OsStr, fs, path::Path};

    use metro_core::{
        db,
        interchange::{self, ImportFormat},
        store::{feeds, folders::MAX_FOLDER_NAME_BYTES},
        test_server::{self, Reply},
        test_utils::{self, TempDir, TempPath},
    };
    use serde_json::Value;

    use super::*;

    /// A temporary path whose file name is not Unicode. Only for Linux: the
    /// file systems of macOS may refuse such names.
    #[cfg(target_os = "linux")]
    fn path_that_is_not_unicode() -> TempPath {
        TempPath::with_suffix(OsStr::from_bytes(b"\xff"))
    }

    struct Run {
        code: i32,
        out: String,
        err: String,
    }

    fn metro<S: AsRef<OsStr>>(db: &TempPath, args: &[S]) -> Run {
        metro_with_progress(db, args, None)
    }

    /// [`metro`] with a progress sink, as when stderr is a terminal.
    fn metro_with_progress<S: AsRef<OsStr>>(
        db: &TempPath,
        args: &[S],
        progress: Option<&mut (dyn Write + Send)>,
    ) -> Run {
        let command_line = [
            OsStr::new("metro"),
            OsStr::new("--db"),
            db.path().as_os_str(),
        ]
        .into_iter()
        .chain(args.iter().map(AsRef::as_ref));
        let cli = command_line::parse(command_line).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = execute(&cli, &mut out, &mut err, false, progress);
        Run {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    #[test]
    fn test_folders_round_trip() {
        let db = TempPath::new();

        let run = metro(&db, &["folders", "add", "Tech"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "Created feeds folder \"Tech\"\n");

        assert_eq!(metro(&db, &["folders", "list"]).out, "Tech\n");
        assert_eq!(metro(&db, &["folders", "list", "--kind", "saved"]).out, "");

        let run = metro(&db, &["folders", "rename", "Tech", "Technology"]);
        assert_eq!(run.code, 0, "{}", run.err);

        let run = metro(&db, &["--json", "folders", "list"]);
        let value: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(value["name"], "Technology");
        assert_eq!(value["kind"], "feeds");

        let run = metro(&db, &["folders", "remove", "technology"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(metro(&db, &["folders", "list"]).out, "");
    }

    /// Standard output is buffered, so a full disk may only show at the end.
    #[test]
    fn test_output_that_cannot_be_flushed_exits_1() {
        /// Takes everything, then fails to pass it on.
        struct LostBuffer;

        impl Write for LostBuffer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::StorageFull.into())
            }
        }

        let db = TempPath::new();
        let command_line = [
            OsStr::new("metro"),
            OsStr::new("--db"),
            db.path().as_os_str(),
        ]
        .into_iter()
        .chain([OsStr::new("folders"), OsStr::new("list")]);
        let cli = command_line::parse(command_line).unwrap();
        let mut err = Vec::new();

        let code = execute(&cli, &mut LostBuffer, &mut err, false, None);

        assert_eq!(code, 1);
        let err = String::from_utf8(err).unwrap();
        assert!(err.contains("failed to write output"), "{err}");
    }

    /// A local HTTP server answering `connections` requests by path, so
    /// `feeds add` runs its real autodiscovery and fetch code without the
    /// internet. Routes are `(path, content type, body)` served with
    /// `200 OK`; unknown paths get a 404. Returns the base URL
    /// (`http://127.0.0.1:<port>`).
    fn serve(routes: Vec<(&'static str, &'static str, String)>, connections: usize) -> String {
        let routes = routes
            .into_iter()
            .map(|(path, content_type, body)| (path, "200 OK", content_type, body))
            .collect();
        serve_with_status(routes, connections)
    }

    /// [`serve`] with an explicit status line per route:
    /// `(path, status, content type, body)`.
    fn serve_with_status(
        routes: Vec<(&'static str, &'static str, &'static str, String)>,
        connections: usize,
    ) -> String {
        let (base, _requests) = test_server::serve_times(connections, move |head| {
            let path = test_server::request_path(head);
            match routes.iter().find(|(route, _, _, _)| *route == path) {
                Some((_, status, content_type, body)) => {
                    Reply::new(status, body).header("Content-Type", *content_type)
                }
                None => Reply::new("404 Not Found", ""),
            }
        });
        base
    }

    /// A one-item RSS document; its links are relative, so they resolve
    /// against whichever local address served it.
    fn rss() -> String {
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel>\
         <title>Local Blog</title><link>/</link><description>d</description>\
         <item><title>One</title><link>/1</link><guid>g1</guid></item>\
         </channel></rss>"
            .to_string()
    }

    #[test]
    fn test_feeds_add_with_autodiscovery_end_to_end() {
        let db = TempPath::new();
        // Two requests: discovery (`/`), then the feed fetch (`/feed.xml`).
        let base = serve_blog();

        let run = metro(&db, &["feeds", "add", &base]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(
            run.out,
            "Subscribed to f1 \"Local Blog\" (rss, 1 new entry) in folder \"Unsorted\"\n"
        );

        let run = metro(&db, &["--json", "feeds", "list"]);
        let value: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(value["url"], format!("{base}/feed.xml"));
        assert_eq!(value["kind"], "rss");
        assert_eq!(value["folder_name"], "Unsorted");
        assert_eq!(value["folder_id"], "fo1");

        // An `id` copied from `--json` output is a valid argument verbatim.
        let id = value["id"].as_str().unwrap();
        assert_eq!(id, "f1");
        let run = metro(&db, &["--json", "feeds", "info", id]);
        assert_eq!(run.code, 0, "{}", run.err);
        let info: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(info["id"], id);

        // Already subscribed: reported without any network access (the
        // server has stopped accepting connections by now).
        let run = metro(&db, &["feeds", "add", &format!("{base}/feed.xml")]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.starts_with("Already subscribed: f1"), "{}", run.out);

        let run = metro(&db, &["feeds", "info", "f1"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.contains("Entries\t1\n"), "{}", run.out);

        let run = metro(&db, &["feeds", "rename", "f1", "Mine"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(metro(&db, &["folders", "add", "Tech"]).code, 0);
        let run = metro(&db, &["feeds", "move", "f1", "--folder", "Tech"]);
        assert_eq!(run.code, 0, "{}", run.err);
        let run = metro(&db, &["feeds", "list", "--folder", "Tech"]);
        assert_eq!(run.out, format!("f1\tMine\t{base}/feed.xml\n"));

        let run = metro(&db, &["feeds", "remove", "f1"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(metro(&db, &["feeds", "list"]).out, "");
    }

    /// Serve a blog homepage advertising its RSS feed, for two requests.
    fn serve_blog() -> String {
        // The port is only known once bound, so the page advertises the
        // feed with a relative href, resolved by autodiscovery.
        let html = "<html><head><link rel=\"alternate\" type=\"application/rss+xml\" \
                    href=\"/feed.xml\"></head><body></body></html>"
            .to_string();
        serve(
            vec![
                ("/", "text/html", html),
                ("/feed.xml", "application/rss+xml", rss()),
            ],
            2,
        )
    }

    #[test]
    fn test_feeds_add_dry_run_and_failures_end_to_end() {
        let db = TempPath::new();
        let base = serve(
            vec![
                ("/feed.xml", "application/rss+xml", rss()),
                ("/broken.xml", "application/xml", "not a feed".to_string()),
            ],
            // One request each: a direct feed (dry run), a broken feed, and
            // the 404 are all answered by their first response.
            3,
        );

        let run = metro(
            &db,
            &["feeds", "add", &format!("{base}/feed.xml"), "--dry-run"],
        );
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(
            run.out
                .starts_with("Dry run: would subscribe to \"Local Blog\""),
            "{}",
            run.out
        );
        assert_eq!(metro(&db, &["feeds", "list"]).out, "");
        assert_eq!(metro(&db, &["folders", "list"]).out, "");

        // Parse failure: exit 1, nothing saved.
        let run = metro(&db, &["feeds", "add", &format!("{base}/broken.xml")]);
        assert_eq!(run.code, 1, "{}", run.err);
        assert!(run.err.starts_with("metro: "), "{}", run.err);

        // HTTP 404 during discovery: network error, exit 4.
        let run = metro(&db, &["feeds", "add", &format!("{base}/missing.xml")]);
        assert_eq!(run.code, 4, "{}", run.err);
        assert_eq!(metro(&db, &["feeds", "list"]).out, "");
    }

    /// A feed is detected from its body whatever its `Content-Type`, with a
    /// single request; a page without a feed link still exits 3.
    #[test]
    fn test_feeds_add_detects_feeds_by_body_end_to_end() {
        let db = TempPath::new();
        let page = "<html><head><title>No feed</title></head><body></body></html>";
        // Exactly one request per `feeds add`: a second request for the
        // same feed would be refused once these three are served.
        let base = serve(
            vec![
                ("/html-feed", "text/html; charset=utf-8", rss()),
                ("/plain-feed", "text/plain", rss()),
                ("/page", "text/html", page.to_string()),
            ],
            3,
        );

        for path in ["/html-feed", "/plain-feed"] {
            let run = metro(&db, &["feeds", "add", &format!("{base}{path}")]);
            assert_eq!(run.code, 0, "{path}: {}", run.err);
            assert!(run.out.starts_with("Subscribed to f"), "{}", run.out);
            assert!(
                run.out.contains("\"Local Blog\" (rss, 1 new entry)"),
                "{}",
                run.out
            );
        }

        let run = metro(&db, &["feeds", "add", &format!("{base}/page")]);
        assert_eq!(run.code, 3, "{}", run.err);
        assert!(run.err.contains("no feed found"), "{}", run.err);

        let run = metro(&db, &["feeds", "list", "--folder", "Unsorted"]);
        assert_eq!(
            run.out,
            format!(
                "f1\tLocal Blog\t{base}/html-feed\n\
                 f2\tLocal Blog\t{base}/plain-feed\n"
            )
        );

        // Dedup happens before any request: the server is closed by now.
        let run = metro(&db, &["feeds", "add", &format!("{base}/html-feed")]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.starts_with("Already subscribed: f1"), "{}", run.out);
    }

    #[test]
    fn test_feeds_usage_and_not_found_exit_codes() {
        let db = TempPath::new();
        assert_eq!(metro(&db, &["feeds", "info", "f9"]).code, 3);
        assert_eq!(metro(&db, &["feeds", "remove", "f9"]).code, 3);
        assert_eq!(
            metro(&db, &["feeds", "add", "ftp://example.com/feed"]).code,
            2
        );
        assert_eq!(
            metro(
                &db,
                &[
                    "feeds",
                    "add",
                    "http://127.0.0.1:9/feed.xml",
                    "--folder",
                    "Nope"
                ]
            )
            .code,
            3
        );
    }

    /// The `YouTube` outcomes that need no request, with the production
    /// network implementations: links that are not channels, and a channel
    /// that is already subscribed.
    #[test]
    fn test_feeds_add_youtube_exit_codes_without_network() {
        let db = TempPath::new();

        for url in [
            "https://youtu.be/xyz",
            "https://www.youtube.com/watch?v=xyz",
        ] {
            let run = metro(&db, &["feeds", "add", url]);
            assert_eq!(run.code, 2, "{url}: {}", run.err);
            assert_eq!(run.out, "", "{url}");
            assert!(run.err.starts_with("metro: "), "{}", run.err);
            for form in ["channel URL", "@handle", "UC…"] {
                assert!(run.err.contains(form), "missing {form} in: {}", run.err);
            }
        }
        assert_eq!(metro(&db, &["feeds", "list"]).out, "");

        let feed_url =
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
        add_feeds_offline(&db, &[feed_url.to_string()]);
        // Any request would fail the command: no such channel exists.
        let run = metro(&db, &["feeds", "add", "UCmetroFixtureChannel001"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.starts_with("Already subscribed: f1"), "{}", run.out);
        assert!(run.out.contains(feed_url), "{}", run.out);
        assert_eq!(run.err, "");
    }

    /// Subscribe to `urls` without network access (core `add_feed`), so a
    /// refresh can then hit feeds that would fail at `feeds add` time.
    fn add_feeds_offline(db: &TempPath, urls: &[String]) {
        let mut conn = db::open_migrated(db.path()).unwrap();
        for url in urls {
            feeds::add_feed(&mut conn, url, None, None).unwrap();
        }
    }

    #[test]
    fn test_refresh_and_view_exit_codes_end_to_end() {
        let db = TempPath::new();
        // First refresh: 3 requests; second refresh: only the healthy feed
        // is due again (the failing ones are in backoff): 1 request.
        let base = serve_with_status(
            vec![
                ("/feed.xml", "200 OK", "application/rss+xml", rss()),
                (
                    "/error.xml",
                    "500 Internal Server Error",
                    "text/plain",
                    "boom".to_string(),
                ),
            ],
            4,
        );
        add_feeds_offline(
            &db,
            &[
                format!("{base}/feed.xml"),
                format!("{base}/error.xml"),
                format!("{base}/missing.xml"),
            ],
        );

        // Some feeds fail: report on stdout, error on stderr, exit 5.
        let run = metro(&db, &["refresh", "--jobs", "2"]);
        assert_eq!(run.code, 5, "{}", run.err);
        let lines: Vec<&str> = run.out.lines().collect();
        assert_eq!(lines.len(), 3, "{}", run.out);
        assert!(lines[0].starts_with("f2\tfailed\t"), "{}", run.out);
        assert!(lines[1].starts_with("f3\tfailed\t"), "{}", run.out);
        assert_eq!(
            lines[2],
            "Refreshed 3 feeds: 1 ok, 2 failed, 0 skipped; 1 new entry, 0 pruned"
        );
        assert_eq!(
            run.err,
            "metro: Partial success: 2 of 3 feeds failed to refresh\n"
        );

        // The healthy feed's entry is listed.
        let run = metro(&db, &["view", "f1"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, format!("e1\t-\tunread\tOne\t{base}/1\n"));
        let run = metro(&db, &["--json", "view", "f1", "--unread"]);
        let value: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(value["guid"], "g1");
        assert_eq!(value["id"], "e1");
        // The entry's `feed_id`, copied verbatim, addresses its feed again.
        let feed_id = value["feed_id"].as_str().unwrap();
        assert_eq!(feed_id, "f1");
        assert_eq!(metro(&db, &["view", feed_id]).code, 0);
        assert_eq!(metro(&db, &["view", "f2"]).out, "");

        // Failed feeds are now in backoff: skipped, not failures, exit 0.
        let run = metro(&db, &["--json", "refresh"]);
        assert_eq!(run.code, 0, "{}", run.err);
        let value: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(value["fetched"], 1);
        assert_eq!(value["skipped"], 2);
        assert_eq!(value["feeds"][0]["id"], "f1");
        assert!(run.err.is_empty(), "{}", run.err);

        // Usage and not-found errors.
        assert_eq!(metro(&db, &["view", "f9"]).code, 3);
        assert_eq!(metro(&db, &["view", "f1", "--limit", "0"]).code, 2);
        assert_eq!(metro(&db, &["refresh", "f9"]).code, 3);
        assert_eq!(metro(&db, &["refresh", "--folder", "Ghost"]).code, 3);
        assert_eq!(metro(&db, &["refresh", "--jobs", "0"]).code, 2);
    }

    #[test]
    fn test_refresh_all_feeds_failing_exits_1_end_to_end() {
        let db = TempPath::new();
        let base = serve_with_status(
            vec![(
                "/error.xml",
                "500 Internal Server Error",
                "text/plain",
                "boom".to_string(),
            )],
            2,
        );
        add_feeds_offline(
            &db,
            &[format!("{base}/error.xml"), format!("{base}/missing.xml")],
        );

        let run = metro(&db, &["refresh"]);
        assert_eq!(run.code, 1, "{}", run.err);
        assert_eq!(
            run.err,
            "metro: Generic error: all 2 feeds failed to refresh\n"
        );
        assert!(
            run.out.ends_with(
                "Refreshed 2 feeds: 0 ok, 2 failed, 0 skipped; 0 new entries, 0 pruned\n"
            ),
            "{}",
            run.out
        );
    }

    #[test]
    fn test_refresh_without_feeds_exits_0_end_to_end() {
        let db = TempPath::new();
        let run = metro(&db, &["refresh"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.starts_with("Refreshed 0 feeds"), "{}", run.out);
    }

    #[test]
    fn test_folders_errors_map_to_exit_codes_on_stderr() {
        let db = TempPath::new();
        assert_eq!(metro(&db, &["folders", "add", "Tech"]).code, 0);

        let duplicate = metro(&db, &["folders", "add", "tech"]);
        assert_eq!(duplicate.code, 1);
        assert_eq!(duplicate.out, "");
        assert!(duplicate.err.starts_with("metro: "), "{}", duplicate.err);

        let missing = metro(&db, &["folders", "remove", "Ghost"]);
        assert_eq!(missing.code, 3);
        assert!(missing.err.contains("Ghost"), "{}", missing.err);

        let empty = metro(&db, &["folders", "add", " "]);
        assert_eq!(empty.code, 2);
    }

    /// Every usage error that can be told without the database is reported
    /// before one is created.
    #[test]
    fn test_usage_errors_create_no_database_end_to_end() {
        let too_long = "x".repeat(MAX_FOLDER_NAME_BYTES + 1);
        let url = "https://example.com/feed";
        let cases: &[&[&str]] = &[
            &["feeds", "add", ""],
            &["feeds", "add", "@"],
            &["feeds", "add", "@a\u{1b}[31mb c"],
            &["feeds", "add", "UCshort"],
            &["feeds", "add", "https://youtu.be/x"],
            &["feeds", "add", "not a url"],
            &["feeds", "add", "ftp://example.com/feed"],
            &["feeds", "add", url, "--title", " "],
            &["feeds", "add", "@name", "--title", " "],
            &["feeds", "add", url, "--folder", " "],
            &["feeds", "list", "--folder", " "],
            &["feeds", "move", "f1", "--folder", " "],
            &["feeds", "rename", "f1", " "],
            &["folders", "add", " "],
            &["folders", "add", &too_long],
            &["folders", "rename", " ", "Tech"],
            &["folders", "rename", "Tech", " "],
            &["folders", "rename", "Tech", &too_long],
            &["folders", "remove", " "],
            &["refresh", "--jobs", "0"],
            &["refresh", "--folder", " "],
            &["view", "f1", "--limit", "0"],
            &["--json", "view", "f1", "--limit", "0"],
            &["read", "e12", "--width", "10"],
            &["--json", "read", "e12", "--width", "19", "--raw"],
            &["read", "e12", "--refresh", "--raw"],
            &["read", "s88", "--raw", "--refresh"],
            &["mark", "read", "--folder", " "],
            &["mark", "read", "e12", "--kind", "saved"],
            &["mark", "read", "--all", "--kind", "feeds"],
            &["open", "12"],
            &["open", "fo3"],
            &["open", "fo3", "--no-mark"],
            &["open", "\u{1b}[2J"],
            &["save", "ftp://example.com/x"],
            &["save", "12"],
            &["save", "s88"],
            &["save", "not a url"],
            &["save", "\u{1b}[2J"],
            &["save", url, "--cache", "--no-fetch"],
            &["save", "e12", "--cache", "--no-fetch"],
            &["save", url, "--title", " "],
            &["save", "e12", "--title", " "],
            &["save", url, "--folder", " "],
            &["move", "s88", "--folder", " "],
            &["list", "--limit", "0"],
            &["list", "--folder", " "],
            &["list", "archived", "--limit", "0"],
            &["list", "unread", "--limit", "0"],
            &["list", "unread", "--folder", " "],
            &["list", "feeds", "--folder", " "],
            &["list", "feeds", "--limit", "5"],
            &["list", "feeds", "--sort", "title"],
        ];
        for args in cases {
            let db = TempPath::new();
            let run = metro(&db, args);
            assert_eq!(run.code, 2, "{args:?}: {}", run.err);
            assert!(!db.path().exists(), "{args:?}");
            assert_eq!(run.out, "", "{args:?}");
            assert!(
                run.err.starts_with("metro: Usage error: "),
                "{args:?}: {}",
                run.err
            );
            assert!(!run.err.contains('\u{1b}'), "{args:?}: {:?}", run.err);
        }
    }

    /// Whole-file errors of `import`: the exit code, and a message on stderr
    /// that names the problem.
    #[test]
    fn test_import_file_errors_end_to_end() {
        let db = TempPath::new();
        let opml = test_utils::fixture_path("import/subscriptions.opml");
        let page = test_utils::fixture_path("not-a-feed.html");
        let missing = test_utils::fixture_path("import/missing.opml");
        // A directory cannot be read as a file by any user on any platform,
        // unlike a file without read permission.
        let directory = test_utils::fixtures_dir();

        for (file, flags, code, message) in [
            (&missing, &[][..], 3, "missing.opml"),
            (&directory, &[][..], 1, "test-fixtures"),
            (&page, &[][..], 2, "--format"),
            (&opml, &["--format", "newpipe"][..], 1, "invalid JSON"),
        ] {
            let file = file.to_string_lossy();
            let run = metro(&db, &[&["import", file.as_ref()], flags].concat());
            assert_eq!(run.code, code, "{file} {flags:?}: {}", run.err);
            assert_eq!(run.out, "", "{file} {flags:?}");
            assert!(run.err.starts_with("metro: "), "{}", run.err);
            assert!(run.err.contains(message), "{}", run.err);
            assert!(!db.path().exists(), "{file} {flags:?}");
        }
    }

    #[test]
    fn test_import_flag_errors_exit_2_end_to_end() {
        let db = TempPath::new();
        let db_path = db.path().to_string_lossy();
        for (flag, value) in [("--format", "pocket"), ("--folder", " ")] {
            let args = ["metro", "--db", &db_path, "import", "subs", flag, value];
            assert_eq!(run(&args.map(OsString::from)), 2, "{flag}");
            assert!(!db.path().exists(), "{flag}");
        }
    }

    /// Listing every entry is the default of `view` and has no flag of its own:
    /// asking for one is an unknown option, refused before a database exists.
    #[test]
    fn test_view_all_exits_2_end_to_end() {
        let db = TempPath::new();
        let db_path = db.path().to_string_lossy();
        let args = ["metro", "--db", &db_path, "view", "f1", "--all"];
        assert_eq!(run(&args.map(OsString::from)), 2);
        assert!(!db.path().exists());
    }

    /// `read` needs the ID of an entry or of a saved item, `mark` exactly one
    /// way of choosing what to mark, `list` a known list, and the commands that
    /// sort the saved items their IDs: anything else is refused before a
    /// database exists.
    #[test]
    fn test_parse_errors_of_reading_and_saving_exit_2_end_to_end() {
        let db = TempPath::new();
        let db_path = db.path().to_string_lossy();
        for args in [
            &["read"][..],
            &["read", "f1"][..],
            &["read", "e1", "--width", "wide"][..],
            &["mark", "read"][..],
            &["mark", "read", "e1", "--all"][..],
            &["mark", "read", "--feed", "f1", "--folder", "Tech"][..],
            &["mark", "read", "12"][..],
            &["list", "entries"][..],
            &["save"][..],
            &["move", "s1"][..],
            &["move", "e1", "--folder", "Later"][..],
            &["archive"][..],
            &["archive", "e1"][..],
            &["unarchive", "1"][..],
            &["rm", "e12"][..],
        ] {
            let args = [&["metro", "--db", &db_path], args].concat();
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert_eq!(run(&args), 2, "{args:?}");
            assert!(!db.path().exists(), "{args:?}");
        }
    }

    #[test]
    fn test_mark_and_list_end_to_end() {
        let db = TempPath::new();
        add_feeds_offline(&db, &["https://a.example.com/feed".to_string()]);
        let conn = db::open_migrated(db.path()).unwrap();
        conn.execute_batch(
            "INSERT INTO entries (feed_id, guid, url, title) \
             VALUES (1, 'g1', 'u1', 'One'), (1, 'g2', 'u2', 'Two')",
        )
        .unwrap();

        // An unknown ID changes nothing, so both entries are still listed.
        let run = metro(&db, &["mark", "read", "e1", "e999"]);
        assert_eq!(run.code, 3, "{}", run.err);
        assert!(run.err.contains("e999"), "{}", run.err);
        let run = metro(&db, &["list", "unread"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(
            run.out,
            "e2\t-\ta.example.com\tTwo\tu2\ne1\t-\ta.example.com\tOne\tu1\n"
        );

        let run = metro(&db, &["--json", "mark", "read", "e1"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "{\"state\":\"read\",\"changed\":1}\n");

        let run = metro(&db, &["mark", "read", "--all"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "Marked 1 entry read\n");
        let run = metro(&db, &["list", "unread"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "");

        let run = metro(&db, &["list", "feeds"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, metro(&db, &["feeds", "list"]).out);

        let run = metro(&db, &["list", "unread", "--folder", "Missing"]);
        assert_eq!(run.code, 3, "{}", run.err);
    }

    /// With the real download of pages, from a local server. No entry is on a
    /// site that opens in the browser, since the command uses the real one.
    #[test]
    fn test_read_end_to_end() {
        let db = TempPath::new();
        let page = test_utils::load_fixture("reading/blog-post.html").unwrap();
        // One request for the article, which is then read from its copy, and
        // one for the missing page.
        let base = serve(
            vec![("/1", "text/html", String::from_utf8(page).unwrap())],
            2,
        );
        add_feeds_offline(&db, &["https://a.example.com/feed".to_string()]);
        let conn = db::open_migrated(db.path()).unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO entries (feed_id, guid, url, title) \
             VALUES (1, 'g1', '{base}/1', 'One'), (1, 'g2', '{base}/2', 'Two'), \
             (1, 'g3', '', 'Three')"
        ))
        .unwrap();

        let run = metro(&db, &["read", "e1", "--width", "60"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.err, "");
        assert!(
            run.out.starts_with("Title\tGrowing tomatoes"),
            "{}",
            run.out
        );
        assert!(run.out.contains("\n\nLast spring I put"), "{}", run.out);
        assert!(
            run.out.contains(&format!("\n[1] {base}/2026/lamps\n")),
            "{}",
            run.out
        );

        let run = metro(&db, &["--json", "read", "e1", "--width", "60"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out.lines().count(), 1, "{}", run.out);
        let value: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(value["source"], "copy");
        assert_eq!(value["links"][0], format!("{base}/2026/lamps"));

        for (id, code, message) in [
            ("e2", 4, "metro open e2"),
            ("e3", 1, "entry e3 has no link"),
            ("e999", 3, "e999"),
        ] {
            let run = metro(&db, &["read", id]);
            assert_eq!(run.code, code, "{id}: {}", run.err);
            assert_eq!(run.out, "", "{id}");
            assert!(run.err.starts_with("metro: "), "{}", run.err);
            assert!(run.err.contains(message), "{}", run.err);
        }
        // Only the entry that was shown is read.
        assert_eq!(metro(&db, &["list", "unread"]).out.lines().count(), 2);
    }

    /// The queue from the command line, with the real download of pages, from a
    /// local server that then stops answering. No link is on a site that opens
    /// in the browser, since the commands use the real one.
    #[test]
    fn test_save_and_triage_end_to_end() {
        let db = TempPath::new();
        let page = test_utils::load_fixture("reading/blog-post.html").unwrap();
        // One request for the article, whose copy then serves, and one for the
        // missing page.
        let base = serve(
            vec![("/1", "text/html", String::from_utf8(page).unwrap())],
            2,
        );
        let (link, missing) = (format!("{base}/1"), format!("{base}/2"));
        let title = "Growing tomatoes on a night train";
        assert_eq!(
            metro(&db, &["folders", "add", "Later", "--kind", "saved"]).code,
            0
        );

        let run = metro(&db, &["save", &link, "--cache"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(
            run.out,
            format!("Saved s1 \"{title}\" (article, with a copy) in folder \"Saved\"\n")
        );
        let run = metro(&db, &["save", &missing, "--cache"]);
        assert_eq!(run.code, 5, "{}", run.err);
        assert!(run.out.starts_with("Saved s2 "), "{}", run.out);
        assert!(
            run.err.starts_with("metro: Partial success: s2 is saved"),
            "{}",
            run.err
        );

        // The rest makes no request that is answered.
        let run = metro(&db, &["save", &link, "--folder", "Later"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.starts_with("Already saved: s1 "), "{}", run.out);
        assert!(run.out.ends_with("moved to \"Later\"\n"), "{}", run.out);
        let run = metro(&db, &["save", &link, "--folder", "Missing"]);
        assert_eq!(run.code, 3, "{}", run.err);

        let run = metro(&db, &["read", "s1"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert!(run.out.contains("\nCopy\t"), "{}", run.out);
        assert!(run.out.contains("\n\nLast spring I put"), "{}", run.out);
        let run = metro(&db, &["read", "s2"]);
        assert_eq!(run.code, 4, "{}", run.err);
        assert!(run.err.contains("metro save --cache"), "{}", run.err);

        let run = metro(&db, &["mark", "unread", "--folder", "Later"]);
        assert_eq!(run.out, "Marked 1 saved item unread\n");
        assert_eq!(metro(&db, &["archive", "s1"]).code, 0);
        assert!(metro(&db, &["list"]).out.starts_with("s2\t"));
        assert!(metro(&db, &["list", "archived"]).out.starts_with("s1\t"));
        assert_eq!(metro(&db, &["unarchive", "s1"]).code, 0);
        assert_eq!(metro(&db, &["move", "s2", "--folder", "Later"]).code, 0);

        // An unknown ID removes nothing.
        let run = metro(&db, &["rm", "s1", "s999"]);
        assert_eq!(run.code, 3, "{}", run.err);
        let list = metro(&db, &["list", "--folder", "Later"]).out;
        assert_eq!(list.lines().count(), 2, "{list}");
        assert_eq!(metro(&db, &["rm", "s1", "s2"]).code, 0);
        assert_eq!(metro(&db, &["list"]).out, "");
    }

    /// Only outcomes that launch nothing: the command uses the real browser.
    #[test]
    fn test_open_errors_end_to_end() {
        let db = TempPath::new();
        add_feeds_offline(&db, &["https://a.example.com/feed".to_string()]);
        let conn = db::open_migrated(db.path()).unwrap();
        conn.execute_batch(
            "INSERT INTO entries (feed_id, guid, url, title) \
             VALUES (1, 'g1', '', 'One'), (1, 'g2', 'file:///etc/passwd', 'Two')",
        )
        .unwrap();

        for (id, code, message) in [
            ("e1", 1, "entry e1 has no link"),
            ("e2", 1, "file:///etc/passwd"),
            ("e999", 3, "e999"),
            ("f999", 3, "f999"),
        ] {
            let run = metro(&db, &["open", id]);
            assert_eq!(run.code, code, "{id}: {}", run.err);
            assert_eq!(run.out, "", "{id}");
            assert!(run.err.starts_with("metro: "), "{}", run.err);
            assert!(run.err.contains(message), "{}", run.err);
        }
        assert_eq!(metro(&db, &["list", "unread"]).out.lines().count(), 2);
    }

    /// Paths and parse errors can hold control characters, which must not
    /// reach the terminal.
    #[test]
    fn test_import_errors_are_sanitized_end_to_end() {
        let db = TempPath::new();

        // The exit code depends on whether the platform allows such a name.
        let run = metro(&db, &["import", "no\u{1b}[2J\nfile"]);
        assert_ne!(run.code, 0);
        assert!(run.err.contains("no [2J file"), "{:?}", run.err);
        assert_eq!(run.err.lines().count(), 1, "{:?}", run.err);

        let file = TempPath::new();
        fs::write(file.path(), "<opml><a\u{1b}[2J/></opml>").unwrap();
        let run = metro(&db, &["import", &file.path().to_string_lossy()]);
        assert_eq!(run.code, 1, "{}", run.err);
        assert!(run.err.contains("invalid OPML"), "{:?}", run.err);
        assert!(!run.err.contains('\u{1b}'), "{:?}", run.err);
    }

    /// Any request would fail an item: the hosts do not exist.
    #[test]
    fn test_import_of_subscribed_feeds_end_to_end() {
        let db = TempPath::new();
        let urls = [
            "https://news.example.com/rss.xml",
            "https://qa.example.org/feed?format=atom&lang=en",
            "https://compilers.example.com/feed.xml",
            "https://cafe.example.net/atom.xml",
            "https://untitled.example.com/feed.json",
        ];
        add_feeds_offline(&db, &urls.map(str::to_string));
        let file = test_utils::fixture_path("import/subscriptions.opml");
        let file = file.to_string_lossy();
        let rows: Vec<String> = urls
            .iter()
            .zip(1..)
            .map(|(url, id)| format!("skipped\t{url}\tf{id}\tUnsorted\n"))
            .collect();
        let rows = rows.concat();

        for flags in [&[][..], &["--dry-run"][..]] {
            let run = metro(&db, &[&["import", file.as_ref()], flags].concat());
            assert_eq!(run.code, 0, "{}", run.err);
            assert_eq!(
                run.out,
                format!("{rows}0 added, 5 skipped, 0 failed; 0 new entries\n")
            );
            assert_eq!(run.err, "");
        }

        let run = metro(&db, &["--json", "import", &file]);
        assert_eq!(run.code, 0, "{}", run.err);
        let report: Value = serde_json::from_str(run.out.trim_end()).unwrap();
        assert_eq!(report["skipped"].as_array().unwrap().len(), 5);
        assert_eq!(report["skipped"][0]["id"], "f1");
        assert_eq!(run.err, "");
    }

    /// The document alone is on stdout, and `--json` does not change it.
    #[test]
    fn test_export_to_stdout_end_to_end() {
        let db = TempPath::new();
        let url = "https://news.example.com/rss.xml?a=1&b=2";
        add_feeds_offline(&db, &[url.to_string()]);

        for args in [
            &["export"][..],
            &["export", "feeds", "--format", "opml"][..],
            &["--json", "export"][..],
        ] {
            let run = metro(&db, args);
            assert_eq!(run.code, 0, "{args:?}: {}", run.err);
            assert_eq!(run.err, "", "{args:?}");
            assert!(run.out.starts_with("<?xml"), "{}", run.out);
            assert!(run.out.ends_with("</opml>\n"), "{}", run.out);
            let parsed = interchange::parse_import(run.out.as_bytes(), ImportFormat::Opml).unwrap();
            assert!(parsed.failures.is_empty(), "{}", run.out);
            let urls: Vec<&str> = parsed.items.iter().map(|item| item.url.as_str()).collect();
            assert_eq!(urls, [url], "{args:?}");
        }
    }

    /// File errors of `export`: exit 1, a message naming the path, and nothing
    /// created.
    #[test]
    fn test_export_file_errors_end_to_end() {
        let db = TempPath::new();
        let missing = db.path().with_extension("missing");
        // Cannot be replaced by any user on any platform.
        let directory = test_utils::fixtures_dir();

        for file in [&missing.join("out.opml"), &directory] {
            let file = file.to_string_lossy();
            let run = metro(&db, &["export", "-o", &file]);
            assert_eq!(run.code, 1, "{file}: {}", run.err);
            assert_eq!(run.out, "", "{file}");
            assert!(run.err.starts_with("metro: "), "{}", run.err);
            assert!(run.err.contains(file.as_ref()), "{}", run.err);
        }
        assert!(!missing.exists());
        assert!(directory.is_dir());
    }

    /// Export from `db` to `file`, a path that leads to `db` itself: refused,
    /// and the database still works.
    fn assert_export_spares_the_database(db: &TempPath, file: &Path) {
        assert_eq!(metro(db, &["folders", "add", "Tech"]).code, 0);

        let file = file.to_string_lossy();
        let run = metro(db, &["export", "-o", &file]);

        assert_eq!(run.code, 1, "{}", run.err);
        assert_eq!(run.out, "");
        let message = format!("cannot write {file}: it is the database Metro is using");
        assert!(run.err.contains(&message), "{}", run.err);
        let run = metro(db, &["folders", "list"]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "Tech\n");
    }

    #[test]
    fn test_export_over_the_database_is_refused_end_to_end() {
        let db = TempPath::new();
        assert_export_spares_the_database(&db, db.path());
    }

    #[cfg(unix)]
    #[test]
    fn test_export_over_a_link_to_the_database_is_refused_end_to_end() {
        let db = TempPath::new();
        // Not a database itself, but removed the same way.
        let link = TempPath::new();
        unix::fs::symlink(db.path(), link.path()).unwrap();

        assert_export_spares_the_database(&db, link.path());

        assert!(link.path().is_symlink());
    }

    #[test]
    fn test_export_unsupported_values_exit_2_end_to_end() {
        let db = TempPath::new();
        let db_path = db.path().to_string_lossy();
        for args in [
            &["export", "saved"][..],
            &["export", "all"][..],
            &["export", "--format", "json"][..],
        ] {
            let args: Vec<OsString> = ["metro", "--db", &db_path]
                .iter()
                .chain(args)
                .map(OsString::from)
                .collect();
            assert_eq!(run(&args), 2, "{args:?}");
        }
        assert!(!db.path().exists());
    }

    /// Names, URLs, ids, formats and unknown flags are text: `clap` refuses
    /// them before any database is created.
    #[cfg(unix)]
    #[test]
    fn test_text_arguments_that_are_not_unicode_exit_2_end_to_end() {
        let db = TempPath::new();
        let text = OsStr::from_bytes(b"caf\xe9");
        for args in [
            &["folders", "add"][..],
            &["feeds", "add"][..],
            &["feeds", "info"][..],
            &["feeds", "rename", "f1"][..],
            &["refresh", "--folder"][..],
            &["view"][..],
            &["read"][..],
            &["read", "e1", "--width"][..],
            &["mark"][..],
            &["mark", "read"][..],
            &["mark", "read", "--folder"][..],
            &["list"][..],
            &["list", "unread", "--folder"][..],
            &["save"][..],
            &["save", "e1", "--title"][..],
            &["move", "s1", "--folder"][..],
            &["rm"][..],
            &["import", "subs", "--format"][..],
            &["import", "subs", "--folder"][..],
            &["export"][..],
            &["export", "--format"][..],
            &["--log"][..],
            &[][..],
        ] {
            let args: Vec<OsString> = [
                OsStr::new("metro"),
                OsStr::new("--db"),
                db.path().as_os_str(),
            ]
            .into_iter()
            .chain(args.iter().map(OsStr::new))
            .chain([text])
            .map(OsStr::to_os_string)
            .collect();
            assert_eq!(run(&args), 2, "{args:?}");
        }
        for flag in [&b"-\xe9"[..], b"--\xe9", b"--json=\xe9"] {
            let args = [OsStr::new("metro"), OsStr::from_bytes(flag)].map(OsStr::to_os_string);
            assert_eq!(run(&args), 2, "{args:?}");
        }
        assert!(!db.path().exists());
    }

    /// The database, the export and the import, all under names that are not
    /// Unicode. The feed is already subscribed, so nothing is fetched.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_paths_that_are_not_unicode_work_end_to_end() {
        let db = path_that_is_not_unicode();
        let dir = TempDir::new();
        let file = dir.join(OsStr::from_bytes(b"subs-\xff.opml"));
        let url = "https://news.example.com/rss.xml";
        add_feeds_offline(&db, &[url.to_string()]);
        assert!(db.path().exists());
        let shown = file.display().to_string();
        assert!(shown.contains('\u{fffd}'), "{shown}");

        let export = [OsStr::new("export"), OsStr::new("-o"), file.as_os_str()];
        let run = metro(&db, &export);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(
            run.out,
            format!("Wrote {shown} with 1 feed and 0 folders\n")
        );
        assert!(fs::read_to_string(&file).unwrap().contains(url));

        let run = metro(&db, &[OsStr::new("import"), file.as_os_str()]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(
            run.out,
            format!("skipped\t{url}\tf1\tUnsorted\n0 added, 1 skipped, 0 failed; 0 new entries\n")
        );
    }

    /// JSON can only hold Unicode. The path is altered rather than refused, as
    /// the file is already written when the result is printed.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_export_json_with_a_path_that_is_not_unicode_end_to_end() {
        let db = TempPath::new();
        let dir = TempDir::new();
        let file = dir.join(OsStr::from_bytes(b"subs-\xff.opml"));
        let args = [
            OsStr::new("--json"),
            OsStr::new("export"),
            OsStr::new("-o"),
            file.as_os_str(),
        ];
        // The second run replaces the file of the first.
        for _ in 0..2 {
            let run = metro(&db, &args);
            assert_eq!(run.code, 0, "{}", run.err);
            assert_eq!(run.err, "");
            let written: Value = serde_json::from_str(run.out.trim_end()).unwrap();
            assert_eq!(written["path"], file.display().to_string());
            assert!(file.exists());
        }
    }

    /// Errors name the path, and an export never replaces a database that it
    /// cannot tell from its target.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_errors_on_paths_that_are_not_unicode_end_to_end() {
        let db = path_that_is_not_unicode();
        assert_eq!(metro(&db, &["folders", "add", "Tech"]).code, 0);

        let run = metro(
            &db,
            &[
                OsStr::new("export"),
                OsStr::new("-o"),
                db.path().as_os_str(),
            ],
        );
        assert_eq!(run.code, 1, "{}", run.err);
        assert_eq!(run.out, "");
        let message = format!(
            "cannot write {}: it may be the database Metro is using",
            db.path().display()
        );
        assert!(run.err.contains(&message), "{}", run.err);
        assert_eq!(metro(&db, &["folders", "list"]).out, "Tech\n");

        let missing = path_that_is_not_unicode();
        let run = metro(&db, &[OsStr::new("import"), missing.path().as_os_str()]);
        assert_eq!(run.code, 3, "{}", run.err);
        let message = format!("cannot read {}", missing.path().display());
        assert!(run.err.contains(&message), "{}", run.err);

        // A directory cannot be opened as a database.
        let directory = missing;
        fs::create_dir(directory.path()).unwrap();
        let run = metro(&directory, &["folders", "list"]);
        fs::remove_dir(directory.path()).unwrap();
        assert_eq!(run.code, 1, "{}", run.err);
        let shown = directory.path().display().to_string();
        assert!(run.err.contains(&shown), "{}", run.err);
    }

    /// Both commands as the user runs them; the import fetches the feeds from a
    /// local server.
    #[test]
    fn test_export_then_import_end_to_end() {
        let source = TempPath::new();
        // One request per feed, made by the import.
        let base = serve(
            vec![
                ("/a.xml", "application/rss+xml", rss()),
                ("/b.xml", "application/rss+xml", rss()),
            ],
            2,
        );
        add_feeds_offline(&source, &[format!("{base}/a.xml"), format!("{base}/b.xml")]);
        for args in [
            &["feeds", "rename", "f1", "Q&A <daily>"][..],
            &["feeds", "rename", "f2", "Café"][..],
            &["folders", "add", "R&D"][..],
            &["feeds", "move", "f2", "--folder", "R&D"][..],
        ] {
            assert_eq!(metro(&source, args).code, 0, "{args:?}");
        }

        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let file = file.to_string_lossy();
        let run = metro(&source, &["export", "-o", &file]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, format!("Wrote {file} with 2 feeds and 1 folder\n"));
        assert_eq!(run.err, "");

        let target = TempPath::new();
        let run = metro(&target, &["import", &file]);
        assert_eq!(run.code, 0, "{}", run.err);
        assert_eq!(run.out, "2 added, 0 skipped, 0 failed; 2 new entries\n");
        for (folder, title, path) in [("Unsorted", "Q&A <daily>", "a"), ("R&D", "Café", "b")] {
            for db in [&source, &target] {
                let list = metro(db, &["feeds", "list", "--folder", folder]).out;
                let (_, feed) = list.split_once('\t').unwrap();
                assert_eq!(feed, format!("{title}\t{base}/{path}.xml\n"));
            }
        }
    }

    /// The progress line is drawn on the sink of a terminal, but never with
    /// `--json`, whose output is for machines.
    #[test]
    fn test_progress_line_is_off_with_json_end_to_end() {
        let db = TempPath::new();
        // One request per command below.
        let base = serve(vec![("/feed.xml", "application/rss+xml", rss())], 4);
        let feed_url = format!("{base}/feed.xml");
        let file = TempPath::new();
        let opml = format!(
            "<opml version=\"2.0\"><body>\
             <outline type=\"rss\" text=\"Local Blog\" xmlUrl=\"{feed_url}\"/>\
             </body></opml>"
        );
        fs::write(file.path(), opml).unwrap();
        let file = file.path().to_string_lossy();

        // The dry run saves nothing, so the second import fetches again.
        let import = ["import", file.as_ref(), "--dry-run"];
        assert_progress(&db, &import, "\rFetching feeds: 1/1\n");

        add_feeds_offline(&db, &[feed_url]);
        assert_progress(
            &db,
            &["refresh"],
            "\rRefreshing feeds: 0/1\rRefreshing feeds: 1/1\n",
        );
    }

    /// Run a command that fetches, without and then with `--json`: `line` is
    /// drawn the first time and nothing the second.
    fn assert_progress(db: &TempPath, args: &[&str], line: &str) {
        for (flags, expected) in [(&[][..], line), (&["--json"][..], "")] {
            let mut sink = Vec::new();
            let run = metro_with_progress(db, &[args, flags].concat(), Some(&mut sink));
            assert_eq!(run.code, 0, "{args:?} {flags:?}: {}", run.err);
            assert_eq!(
                String::from_utf8(sink).unwrap(),
                expected,
                "{args:?} {flags:?}"
            );
        }
    }
}
