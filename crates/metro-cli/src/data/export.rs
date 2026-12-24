//! `metro export` command.
//!
//! ```text
//! metro export [feeds] [--format opml] [-o <file>]
//! ```
//!
//! Exports every feed subscription with its folder. This module maps the flags
//! and decides where the document goes; what it holds is the job of
//! `metro_core::interchange`.
//!
//! - **Scope and `--format`**: `feeds` and `opml` are the only values, and the
//!   defaults. They exist so that commands written today keep their meaning
//!   once there is something else to export.
//! - **Without `-o`**, stdout gets the document and nothing else, byte for
//!   byte. `--json` does not change it: that flag selects how Metro renders its
//!   own results, while the format of an export is the one of `--format`.
//! - **With `-o`**, the document goes to the file and stdout gets one line that
//!   says what the file holds, such as `Wrote subs.opml with 12 feeds and 3
//!   folders`. With `--json`, it is the object
//!   `{"feeds":12,"folders":3,"path":"subs.opml"}`. The folders are those of
//!   the document: feeds of `Unsorted` are written outside of any folder, and
//!   empty folders are left out, so neither is counted. In both forms, what is
//!   not Unicode in the path is shown as U+FFFD: failing would be wrong once
//!   the file is written.
//!
//! # Writing the file
//!
//! The file is replaced as a whole or not at all. The document is written to
//! `.metro-export-<pid>.tmp` in the same directory, then renamed over the target. If
//! anything fails, the temporary file is removed and an existing target keeps
//! its content. Consequences and choices:
//!
//! - **Existing file**: replaced without asking, as with a shell redirection.
//!   The new file gets its permission bits before any content is written. Its
//!   owner, group, access control lists and other hard links are not kept,
//!   which is inherent to a rename.
//! - **The database in use**: refused, also through a relative path or a symbolic
//!   link. An export holds the subscriptions only, so replacing the database
//!   would destroy everything else in it. When Metro cannot tell whether an
//!   existing file is the database, it refuses too: the path of the database is
//!   not Unicode, or one of the two paths cannot be resolved. A new file is
//!   still accepted then.
//! - **The side files of that database** (`metro.db-wal`, `metro.db-shm`,
//!   `metro.db-journal`): refused, whether they exist or not. `SQLite` keeps
//!   committed changes in the write-ahead log until it copies them to the
//!   database, so replacing the log can lose them. It would also take a new file
//!   with one of these names for its own.
//! - **Read-only file**: refused. The rename would succeed, since it only needs
//!   access to the directory, but the user protected that file.
//! - **Symbolic link**: followed. The file it points to is replaced and the link
//!   stays. A link that points nowhere is an error.
//! - **Directory, device or pipe**: refused. A rename could replace a device by
//!   a plain file; to feed another program, use stdout.
//! - **Missing directory**: an error. Metro does not create directories for an
//!   export, as the path is more likely to be mistyped.
//! - **Existing temporary file** (left by a killed process that had the same
//!   id, or put there by someone else): an error that names it. It is neither
//!   written to nor removed, since it may not be ours.
//!
//! # Exit codes
//!
//! | Situation                                                  | Exit |
//! |------------------------------------------------------------|------|
//! | exported (also: no feed, which gives an empty document)    | 0    |
//! | the file cannot be written, or the database cannot be read | 1    |
//! | unknown scope or format                                    | 2    |

use std::{
    fs::{self, File, Metadata, Permissions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    process,
};

use clap::{Args, ValueEnum};
use metro_core::{
    MetroError,
    interchange::{self, ExportSummary},
};
use rusqlite::Connection;
use serde::Serialize;

use crate::output::{self, Output};

/// What `SQLite` adds to the name of a database for the files it keeps next to
/// it: the write-ahead log, its index, and the rollback journal.
const SIDE_FILE_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Arguments of `metro export`.
#[derive(Debug, Args)]
pub struct ExportArgs {
    /// What to export
    #[arg(value_enum, default_value_t = ExportScope::Feeds)]
    pub scope: ExportScope,
    /// Format of the document, which --json does not change
    #[arg(long, value_enum, ignore_case = true, default_value_t = ExportFormat::Opml)]
    pub format: ExportFormat,
    /// Write the document to this file, replacing it if it exists, instead of stdout
    #[arg(short = 'o', value_name = "FILE")]
    pub file: Option<PathBuf>,
}

/// What `metro export` can export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportScope {
    /// Feed subscriptions and their folders
    Feeds,
}

/// The formats `metro export` can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    /// OPML 2.0, which most feed readers can import
    Opml,
}

/// JSON object printed after writing a file.
#[derive(Debug, Serialize)]
struct WrittenFile {
    #[serde(flatten)]
    summary: ExportSummary,
    /// The path as given by the user. Characters that are not Unicode are
    /// replaced, as JSON cannot hold them.
    path: String,
}

/// Run `metro export`.
///
/// # Errors
///
/// [`MetroError::Generic`] if the database cannot be read or the document
/// cannot be written. An error on the file names its path, and leaves an
/// existing file as it was.
pub fn run_export(
    args: &ExportArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    // The only values so far. This stops compiling when one is added, so that
    // it cannot be accepted and then ignored.
    let (ExportScope::Feeds, ExportFormat::Opml) = (args.scope, args.format);

    // Exporting to memory first keeps database errors apart from those of the
    // file, and no file is touched until the document is complete.
    let mut document = Vec::new();
    let summary = interchange::export_feeds_opml(conn, &mut document)?;

    let Some(path) = &args.file else {
        return output.document(&document);
    };
    check_not_database(conn, path)?;
    replace_file(path, &document).map_err(|error| {
        MetroError::Generic(format!("cannot write {}: {error}", path.display()))
    })?;

    let written = WrittenFile {
        summary,
        path: path.display().to_string(),
    };
    output.outcome(&written, &written_message(&written))
}

/// The status line, e.g. `Wrote subs.opml with 12 feeds and 1 folder`.
fn written_message(written: &WrittenFile) -> String {
    let ExportSummary { feeds, folders } = written.summary;
    format!(
        "Wrote {} with {feeds} {} and {folders} {}",
        written.path,
        output::plural(feeds, "feed", "feeds"),
        output::plural(folders, "folder", "folders"),
    )
}

/// Check that writing to `path` cannot damage the database of `conn`: neither
/// its file nor the [`SIDE_FILE_SUFFIXES`] files next to it.
///
/// Both paths are resolved first, so a relative path or a symbolic link is
/// recognized. Any other path passes, and [`replace_file`] creates the file or
/// refuses it for its own reason.
///
/// # Errors
///
/// [`MetroError::Generic`] if `path` is the database or one of its side files,
/// or if it is an existing file and the comparison cannot be made, since a wrong
/// guess would destroy the database. That is the case when the path of the
/// database is not Unicode, as [`Connection::path`] then returns `None`, or when
/// a path does not resolve.
fn check_not_database(conn: &Connection, path: &Path) -> Result<(), MetroError> {
    // Only an existing regular file can be the database.
    let may_be_database = fs::metadata(path).is_ok_and(|target| target.is_file());
    let reason = match conn.path() {
        // An in-memory database, which has no file.
        Some("") => return Ok(()),
        Some(database) => match (fs::canonicalize(database), resolve_target(path)) {
            (Ok(database), Ok(target)) if database == target => {
                "it is the database Metro is using".to_string()
            }
            (Ok(database), Ok(target)) if is_side_file(&database, &target) => {
                "SQLite keeps a part of the database Metro is using under that name".to_string()
            }
            (Err(error), _) | (_, Err(error)) if may_be_database => format!(
                "it may be the database Metro is using, as their paths cannot be compared \
                 ({error}); choose a new file or use stdout"
            ),
            _ => return Ok(()),
        },
        None if may_be_database => {
            "it may be the database Metro is using, whose path is not valid Unicode; \
             choose a new file or use stdout"
                .to_string()
        }
        None => return Ok(()),
    };
    Err(MetroError::Generic(format!(
        "cannot write {}: {reason}",
        path.display()
    )))
}

/// The absolute path of an export target, without symbolic links. The file
/// itself may not exist yet, but its directory must.
///
/// # Errors
///
/// Any I/O error, or a path that does not end with a file name.
fn resolve_target(path: &Path) -> io::Result<PathBuf> {
    match (fs::canonicalize(path), path.file_name()) {
        (Err(error), Some(name)) if error.kind() == ErrorKind::NotFound => {
            let directory = path
                .parent()
                .filter(|directory| !directory.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(fs::canonicalize(directory)?.join(name))
        }
        (resolved, _) => resolved,
    }
}

/// Whether `target` has the name of a file `SQLite` keeps next to `database`.
/// Both paths are resolved.
fn is_side_file(database: &Path, target: &Path) -> bool {
    SIDE_FILE_SUFFIXES.iter().any(|suffix| {
        let mut side_file = database.as_os_str().to_owned();
        side_file.push(suffix);
        target.as_os_str() == side_file
    })
}

/// Create the file `path` with `content`, or replace it as a whole.
///
/// The module documentation gives the rules for a target that exists.
///
/// # Errors
///
/// Any I/O error, or a target that must not be replaced. The target is then
/// unchanged, and no temporary file is left.
fn replace_file(path: &Path, content: &[u8]) -> io::Result<()> {
    // Renaming over a link would replace the link, not the file it points to.
    // Other paths are used as given: some Windows drives cannot resolve them.
    let target = if path.is_symlink() {
        fs::canonicalize(path)?
    } else {
        path.to_path_buf()
    };
    let permissions = match fs::metadata(&target) {
        Ok(metadata) => Some(replaceable_permissions(&metadata)?),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    write_and_rename(&target, content, permissions)
}

/// The permissions of an existing target, for the file that replaces it.
///
/// # Errors
///
/// If the target must not be replaced: it is not a regular file, or it is
/// read-only.
fn replaceable_permissions(target: &Metadata) -> io::Result<Permissions> {
    if target.is_dir() {
        return Err(ErrorKind::IsADirectory.into());
    }
    if !target.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let permissions = target.permissions();
    if permissions.readonly() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    Ok(permissions)
}

/// Write `content` to a new temporary file next to `target`, then rename it
/// over `target`.
///
/// # Errors
///
/// Any I/O error. The temporary file is removed, unless it already existed.
fn write_and_rename(
    target: &Path,
    content: &[u8],
    permissions: Option<Permissions>,
) -> io::Result<()> {
    let temporary = temporary_path(target)?;
    // Fails on any existing file or link, so nothing is written through it.
    let file = File::create_new(&temporary).map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => io::Error::new(
            ErrorKind::AlreadyExists,
            format!("the temporary file {} already exists", temporary.display()),
        ),
        _ => error,
    })?;

    let result = fill(file, content, permissions).and_then(|()| fs::rename(&temporary, target));
    if result.is_err() {
        // The first error is the one to report.
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// `.metro-export-<pid>.tmp` in the directory of `target`: a rename is only
/// atomic within one file system. The process id keeps two exports apart.
///
/// The name of the target is not a part of it: file systems limit the length of
/// a name, so a longer one could be refused where that of the target is not.
///
/// # Errors
///
/// If `target` does not end with a file name, such as `missing/..`.
fn temporary_path(target: &Path) -> io::Result<PathBuf> {
    if target.file_name().is_none() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "not a file name"));
    }
    Ok(target.with_file_name(format!(".metro-export-{}.tmp", process::id())))
}

/// Set the permissions of a new file, write its content and close it, which
/// Windows needs before a rename.
///
/// # Errors
///
/// Any I/O error.
fn fill(mut file: File, content: &[u8], permissions: Option<Permissions>) -> io::Result<()> {
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    file.write_all(content)?;
    // Without this, a power cut just after the rename could leave an empty file
    // in place of the old one. It also reports delayed errors, such as a full
    // network drive.
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::iter;

    use clap::{Parser, error::ErrorKind as ClapErrorKind};

    use super::*;
    use crate::{Cli, Commands};

    fn try_parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(iter::once("metro").chain(args.iter().copied()))
    }

    fn parse_export(args: &[&str]) -> ExportArgs {
        match try_parse(&[&["export"], args].concat()).unwrap().command {
            Some(Commands::Export(args)) => args,
            other => panic!("expected export, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_export_defaults() {
        let args = parse_export(&[]);
        assert_eq!(args.scope, ExportScope::Feeds);
        assert_eq!(args.format, ExportFormat::Opml);
        assert_eq!(args.file, None);
    }

    #[test]
    fn test_parse_export_flags() {
        for format in ["opml", "OPML"] {
            let args = parse_export(&["feeds", "--format", format, "-o", "subs.opml"]);
            assert_eq!(args.scope, ExportScope::Feeds);
            assert_eq!(args.format, ExportFormat::Opml);
            assert_eq!(args.file.as_deref(), Some(Path::new("subs.opml")));
        }
    }

    #[test]
    fn test_parse_export_usage_errors() {
        for (args, message) in [
            (&["export", "saved"][..], "'saved'"),
            (&["export", "all"][..], "'all'"),
            (&["export", "feeds", "feeds"][..], "'feeds'"),
            (&["export", "--format", "json"][..], "'json'"),
            (&["export", "--format", "newpipe"][..], "'newpipe'"),
            (&["export", "-o"][..], "-o <FILE>"),
            (&["export", "-o", ""][..], "-o <FILE>"),
        ] {
            let error = try_parse(args).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{args:?}");
            assert!(error.to_string().contains(message), "{args:?}: {error}");
        }
    }

    /// The help shows the flags, and no scope or format that is refused.
    #[test]
    fn test_export_help_describes_the_flags() {
        let error = try_parse(&["export", "--help"]).unwrap_err();
        assert_eq!(error.kind(), ClapErrorKind::DisplayHelp);
        assert_eq!(error.exit_code(), 0);
        let help = error.to_string();
        for text in [
            "OPML",
            "[SCOPE]",
            "[default: feeds]",
            "--format",
            "[default: opml]",
            "--json does not change",
            "-o <FILE>",
            "instead of stdout",
        ] {
            assert!(help.contains(text), "missing {text} in:\n{help}");
        }
        for text in ["saved", "json]", "json,"] {
            assert!(!help.contains(text), "unexpected {text} in:\n{help}");
        }
    }

    /// A bare name gives a bare name, hence a file in the current directory.
    #[test]
    fn test_temporary_path_is_a_hidden_sibling() {
        let name = format!(".metro-export-{}.tmp", process::id());
        for (target, expected) in [
            ("subs.opml", PathBuf::from(&name)),
            ("backup/subs.opml", Path::new("backup").join(&name)),
        ] {
            assert_eq!(temporary_path(Path::new(target)).unwrap(), expected);
        }
        let error = temporary_path(Path::new("missing/..")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
}

/// Command tests against in-memory databases and temporary directories (no
/// test reaches the network).
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use std::env;
    #[cfg(unix)]
    use std::os::unix::{self, fs::PermissionsExt};
    #[cfg(target_os = "linux")]
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    use metro_core::{
        db::{self, migrations},
        feed_sync::{self, FeedFetcher},
        http::client::{FetchResult, FetchStatus},
        interchange::{ImportFormat, ImportOptions},
        models::{FeedKind, FolderKind},
        parse::FeedMetadata,
        store::{feeds, folders},
        test_utils,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::output::OutputFormat;

    /// (URL, title, folder) of the feeds of [`sample_conn`].
    const FEEDS: [(&str, &str, Option<&str>); 4] = [
        ("https://news.example.com/rss.xml", "Q&A <daily>", None),
        ("https://blog.example.com/atom.xml", "Café", Some("Tech")),
        (
            "https://notes.example.com/feed.json",
            "Notes",
            Some("R&D \"lab\""),
        ),
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001",
            "Channel",
            Some("Tech"),
        ),
    ];

    /// Every feed is reachable and empty. Its kind follows from the URL.
    struct MockFetcher;

    impl FeedFetcher for MockFetcher {
        fn fetch(
            &self,
            url: &str,
            _etag: Option<&str>,
            _last_modified: Option<&str>,
        ) -> Result<FetchResult, MetroError> {
            let kind = if url.ends_with("rss.xml") {
                FeedKind::Rss
            } else if url.ends_with("feed.json") {
                FeedKind::Json
            } else {
                FeedKind::Atom
            };
            Ok(FetchResult {
                status: FetchStatus::Modified,
                feed: Some(FeedMetadata {
                    kind,
                    title: Some("Remote title".to_string()),
                    site_url: None,
                }),
                entries: Vec::new(),
                etag: None,
                last_modified: None,
            })
        }
    }

    /// A temporary directory removed with its content on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            // Any unique path will do, whatever its extension.
            let path = test_utils::temp_db_path();
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        /// The names of the files it holds, sorted.
        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_conn() -> Connection {
        let mut conn = db::open_in_memory().unwrap();
        migrations::run_migrations(&mut conn).unwrap();
        conn
    }

    /// A database subscribed to [`FEEDS`], with an empty folder besides.
    fn sample_conn() -> Connection {
        let mut conn = test_conn();
        folders::create_folder(&mut conn, "Empty", FolderKind::Feeds).unwrap();
        for (url, title, folder) in FEEDS {
            let folder = folder
                .map(|name| folders::create_folder(&mut conn, name, FolderKind::Feeds).unwrap());
            feed_sync::subscribe_feed(&mut conn, &MockFetcher, url, Some(title), folder, false)
                .unwrap();
        }
        conn
    }

    /// (URL, title, kind, folder) of every subscription, sorted by URL.
    fn subscriptions(conn: &Connection) -> Vec<(String, String, FeedKind, String)> {
        let mut subscriptions: Vec<_> = feeds::list_feeds(conn, None)
            .unwrap()
            .iter()
            .map(|feed| {
                let info = feeds::get_feed_info(conn, feed.id()).unwrap();
                (info.url, info.title, info.kind, info.folder_name)
            })
            .collect();
        subscriptions.sort_by(|a, b| a.0.cmp(&b.0));
        subscriptions
    }

    /// Run `export` and return (stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        file: Option<&Path>,
    ) -> (String, Result<(), MetroError>) {
        let args = ExportArgs {
            scope: ExportScope::Feeds,
            format: ExportFormat::Opml,
            file: file.map(Path::to_path_buf),
        };
        let mut buf = Vec::new();
        let result = run_export(&args, conn, &mut Output::new(&mut buf, format));
        (String::from_utf8(buf).unwrap(), result)
    }

    /// The document without its date, the only part that changes from one
    /// export to the next.
    fn undated(document: &str) -> String {
        let (before, rest) = document.split_once("<dateCreated>").unwrap();
        let (_, after) = rest.split_once("</dateCreated>").unwrap();
        format!("{before}{after}")
    }

    /// What the core exports, undated.
    fn expected_document(conn: &mut Connection) -> String {
        let mut document = Vec::new();
        interchange::export_feeds_opml(conn, &mut document).unwrap();
        undated(&String::from_utf8(document).unwrap())
    }

    /// Export to `file`, which must fail, and return the error message.
    fn failure(file: &Path) -> String {
        let (out, result) = exec(&mut sample_conn(), OutputFormat::Tabular, Some(file));
        assert_eq!(out, "");
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 1, "{error}");
        let message = error.to_string();
        let path = file.display().to_string();
        assert!(message.contains(&path), "missing {path} in: {message}");
        message
    }

    #[test]
    fn test_stdout_gets_the_exact_document_in_every_format() {
        let mut conn = sample_conn();
        let expected = expected_document(&mut conn);
        assert!(expected.starts_with("<?xml"), "{expected}");
        assert!(expected.ends_with("</opml>\n"), "{expected}");

        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            let (out, result) = exec(&mut conn, format, None);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(undated(&out), expected, "{format:?}");
        }
    }

    /// `Unsorted` and the empty folder are not in the count of folders.
    #[test]
    fn test_file_gets_the_document_and_stdout_a_status_line() {
        let mut conn = sample_conn();
        let dir = TempDir::new();
        let file = dir.join("subs.opml");

        let (out, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            out,
            format!("Wrote {} with 4 feeds and 2 folders\n", file.display())
        );
        let document = fs::read_to_string(&file).unwrap();
        assert_eq!(undated(&document), expected_document(&mut conn));
        assert_eq!(dir.names(), ["subs.opml"]);
    }

    #[test]
    fn test_file_export_with_json_prints_one_object() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");

        let (out, result) = exec(&mut sample_conn(), OutputFormat::Json, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out.lines().count(), 1, "{out}");
        let value: Value = serde_json::from_str(out.trim_end()).unwrap();
        let path = file.display().to_string();
        assert_eq!(value, json!({ "feeds": 4, "folders": 2, "path": path }));
        assert!(fs::read_to_string(&file).unwrap().starts_with("<?xml"));
    }

    #[test]
    fn test_export_without_feeds_writes_an_empty_document() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let (out, result) = exec(&mut test_conn(), OutputFormat::Tabular, Some(&file));
        assert!(result.is_ok(), "{result:?}");
        assert!(out.ends_with(" with 0 feeds and 0 folders\n"), "{out}");
        let bytes = fs::read(&file).unwrap();
        let parsed = interchange::parse_import(&bytes, ImportFormat::Opml).unwrap();
        assert_eq!(parsed.items.len(), 0);
    }

    #[test]
    fn test_status_line_uses_singular_nouns() {
        let written = WrittenFile {
            summary: ExportSummary {
                feeds: 1,
                folders: 1,
            },
            path: "subs.opml".to_string(),
        };
        assert_eq!(
            written_message(&written),
            "Wrote subs.opml with 1 feed and 1 folder"
        );
    }

    #[test]
    fn test_export_then_import_gives_the_same_subscriptions() {
        let mut source = sample_conn();
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let (_, result) = exec(&mut source, OutputFormat::Tabular, Some(&file));
        assert!(result.is_ok(), "{result:?}");

        let mut target = test_conn();
        let bytes = fs::read(&file).unwrap();
        let format = interchange::detect_format(&bytes).unwrap();
        let parsed = interchange::parse_import(&bytes, format).unwrap();
        let options = ImportOptions {
            folder_override: None,
            dry_run: false,
            concurrency: None,
        };
        let report =
            interchange::import_feeds(&mut target, &MockFetcher, parsed, &options, None).unwrap();

        assert_eq!(report.added.len(), FEEDS.len());
        let imported = subscriptions(&target);
        assert_eq!(imported, subscriptions(&source));
        let kinds: Vec<FeedKind> = imported.iter().map(|feed| feed.2).collect();
        assert_eq!(
            kinds,
            [
                FeedKind::Atom,
                FeedKind::Rss,
                FeedKind::Json,
                FeedKind::Youtube
            ]
        );
    }

    #[test]
    fn test_existing_file_is_replaced_as_a_whole() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        // Longer than the document, so a partial overwrite would show.
        fs::write(&file, "old".repeat(10_000)).unwrap();

        let mut conn = sample_conn();
        let (_, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        let document = fs::read_to_string(&file).unwrap();
        assert_eq!(undated(&document), expected_document(&mut conn));
        assert_eq!(dir.names(), ["subs.opml"]);
    }

    /// 255 bytes is the limit of most file systems, for the temporary file too.
    #[test]
    fn test_longest_file_name_is_accepted() {
        let dir = TempDir::new();
        let name = format!("{}.opml", "a".repeat(250));

        let (_, result) = exec(
            &mut sample_conn(),
            OutputFormat::Tabular,
            Some(&dir.join(&name)),
        );

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(dir.names(), [name]);
    }

    #[test]
    fn test_missing_directory_is_an_error_and_creates_nothing() {
        let dir = TempDir::new();
        failure(&dir.join("missing").join("subs.opml"));
        assert_eq!(dir.names(), [""; 0]);
    }

    /// A directory cannot be replaced by a file by any user on any platform.
    #[test]
    fn test_directory_target_is_refused_and_left_intact() {
        let dir = TempDir::new();
        let target = dir.join("backup");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old.opml"), "old").unwrap();

        let message = failure(&target);

        assert!(message.contains("directory"), "{message}");
        assert_eq!(fs::read(target.join("old.opml")).unwrap(), b"old");
        assert_eq!(dir.names(), ["backup"]);
    }

    /// Holds for an administrator too, whom the system would let write.
    #[test]
    fn test_read_only_target_is_refused_and_left_intact() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        fs::write(&file, "old").unwrap();
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = fs::metadata(&file).unwrap().permissions();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();

        let message = failure(&file);

        assert!(message.contains("read-only"), "{message}");
        assert_eq!(fs::read(&file).unwrap(), b"old");
        assert_eq!(dir.names(), ["subs.opml"]);
        // Windows does not delete read-only files.
        fs::set_permissions(&file, writable).unwrap();
    }

    /// The target passes the checks, then the last step fails.
    #[test]
    fn test_temporary_file_is_removed_when_the_rename_fails() {
        let dir = TempDir::new();
        let target = dir.join("backup");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old.opml"), "old").unwrap();

        assert!(write_and_rename(&target, b"new", None).is_err());

        assert_eq!(fs::read(target.join("old.opml")).unwrap(), b"old");
        assert_eq!(dir.names(), ["backup"]);
    }

    #[test]
    fn test_existing_temporary_file_is_neither_used_nor_removed() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        fs::write(&file, "old").unwrap();
        let temporary = temporary_path(&file).unwrap();
        fs::write(&temporary, "not ours").unwrap();

        let message = failure(&file);

        let name = temporary.display().to_string();
        assert!(message.contains(&name), "{message}");
        assert_eq!(fs::read(&temporary).unwrap(), b"not ours");
        assert_eq!(fs::read(&file).unwrap(), b"old");
    }

    /// A link planted under the temporary name must not redirect the export.
    #[cfg(unix)]
    #[test]
    fn test_link_under_the_temporary_name_is_not_followed() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        let victim = dir.join("victim");
        fs::write(&victim, "precious").unwrap();
        let temporary = temporary_path(&file).unwrap();
        unix::fs::symlink(&victim, &temporary).unwrap();

        failure(&file);

        assert_eq!(fs::read(&victim).unwrap(), b"precious");
        assert!(temporary.is_symlink());
        assert!(!file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn test_link_target_is_replaced_and_the_link_kept() {
        let dir = TempDir::new();
        let real_dir = dir.join("real");
        fs::create_dir(&real_dir).unwrap();
        let real = real_dir.join("subs.opml");
        fs::write(&real, "old").unwrap();
        let link = dir.join("link.opml");
        unix::fs::symlink(&real, &link).unwrap();

        let (out, result) = exec(&mut sample_conn(), OutputFormat::Tabular, Some(&link));

        assert!(result.is_ok(), "{result:?}");
        // The path is the one the user gave.
        assert!(out.contains("link.opml"), "{out}");
        assert!(link.is_symlink());
        assert!(fs::read_to_string(&real).unwrap().starts_with("<?xml"));
        assert_eq!(dir.names(), ["link.opml", "real"]);
    }

    #[cfg(unix)]
    #[test]
    fn test_broken_link_is_refused_and_kept() {
        let dir = TempDir::new();
        let link = dir.join("link.opml");
        unix::fs::symlink(dir.join("missing.opml"), &link).unwrap();

        failure(&link);

        assert!(link.is_symlink());
        assert_eq!(dir.names(), ["link.opml"]);
    }

    /// Neither the usual mode of new files nor a wider one.
    #[cfg(unix)]
    #[test]
    fn test_permissions_of_the_replaced_file_are_kept() {
        let dir = TempDir::new();
        let file = dir.join("subs.opml");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();

        let (_, result) = exec(&mut sample_conn(), OutputFormat::Tabular, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert!(fs::read_to_string(&file).unwrap().starts_with("<?xml"));
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// Export from `conn` over its own database `file`, which must be refused
    /// with a message that contains `reason`. `file` is then still a database
    /// with its folder.
    #[cfg(unix)]
    fn assert_database_is_spared(conn: &mut Connection, file: &Path, reason: &str) {
        let (out, result) = exec(conn, OutputFormat::Tabular, Some(file));

        assert_eq!(out, "");
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 1, "{error}");
        let expected = format!(
            "cannot write {}: it may be the database Metro is using, {reason}",
            file.display()
        );
        assert!(error.to_string().contains(&expected), "{error}");
        let reopened = db::open_migrated(file).unwrap();
        let folders = folders::list_folders(&reopened, FolderKind::Feeds).unwrap();
        assert_eq!(folders.len(), 1);
    }

    /// `SQLite` makes the path absolute, so a directory name is enough to hide
    /// the path of the database from the comparison.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_database_with_a_path_that_is_not_unicode_is_spared() {
        let dir = TempDir::new();
        let database = dir.0.join(OsStr::from_bytes(b"n\xff")).join("metro.db");
        let mut conn = db::open_migrated(&database).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        assert_eq!(conn.path(), None);

        assert_database_is_spared(&mut conn, &database, "whose path is not valid Unicode");

        // A new file cannot be the database.
        let file = database.with_file_name("subs.opml");
        let (_, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));
        assert!(result.is_ok(), "{result:?}");
        assert!(fs::read_to_string(&file).unwrap().starts_with("<?xml"));
    }

    /// The path that `SQLite` reports no longer resolves, while the target is
    /// the database under its new name.
    #[cfg(unix)]
    #[test]
    fn test_database_whose_path_does_not_resolve_is_spared() {
        let dir = TempDir::new();
        let database = dir.join("metro.db");
        let mut conn = db::open_migrated(&database).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let moved = dir.join("moved.db");
        fs::rename(&database, &moved).unwrap();

        assert_database_is_spared(&mut conn, &moved, "as their paths cannot be compared");
    }

    /// The log holds a committed change that is not in the database file yet.
    #[test]
    fn test_side_files_of_the_database_are_spared() {
        let dir = TempDir::new();
        let database = dir.join("metro.db");
        let mut conn = db::open_migrated(&database).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let log = fs::read(dir.join("metro.db-wal")).unwrap();
        assert!(!log.is_empty());
        let names = dir.names();
        assert_eq!(names, ["metro.db", "metro.db-shm", "metro.db-wal"]);

        // The journal does not exist: such a name is refused for a new file too.
        for name in ["metro.db-wal", "metro.db-shm", "metro.db-journal"] {
            let file = dir.join(name);
            let (out, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));

            assert_eq!(out, "", "{name}");
            let error = result.unwrap_err();
            assert_eq!(error.exit_code(), 1, "{error}");
            assert!(error.to_string().contains("under that name"), "{error}");
        }

        assert_eq!(dir.names(), names);
        assert_eq!(fs::read(dir.join("metro.db-wal")).unwrap(), log);
    }

    #[cfg(unix)]
    #[test]
    fn test_side_file_is_recognized_through_a_link() {
        let dir = TempDir::new();
        let mut conn = db::open_migrated(&dir.join("metro.db")).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let log = fs::read(dir.join("metro.db-wal")).unwrap();
        let file_link = dir.join("subs.opml");
        unix::fs::symlink(dir.join("metro.db-wal"), &file_link).unwrap();
        let directory_link = dir.join("data");
        unix::fs::symlink(&dir.0, &directory_link).unwrap();

        for file in [file_link, directory_link.join("metro.db-journal")] {
            let (_, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));
            let error = result.unwrap_err();
            assert!(error.to_string().contains("under that name"), "{error}");
        }

        assert_eq!(fs::read(dir.join("metro.db-wal")).unwrap(), log);
    }

    #[test]
    fn test_target_in_the_current_directory_is_resolved() {
        let expected = env::current_dir().unwrap().canonicalize().unwrap();
        for path in ["new-file.opml", "./new-file.opml"] {
            assert_eq!(
                resolve_target(Path::new(path)).unwrap(),
                expected.join("new-file.opml")
            );
        }
        assert!(resolve_target(Path::new("missing/new-file.opml")).is_err());
    }

    /// The comparison refuses the database only, not every existing file.
    #[test]
    fn test_existing_file_next_to_the_database_is_replaced() {
        let dir = TempDir::new();
        let mut conn = db::open_migrated(&dir.join("metro.db")).unwrap();
        let file = dir.join("subs.opml");
        fs::write(&file, "old").unwrap();

        let (_, result) = exec(&mut conn, OutputFormat::Tabular, Some(&file));

        assert!(result.is_ok(), "{result:?}");
        assert!(fs::read_to_string(&file).unwrap().starts_with("<?xml"));
    }

    /// `/dev/null` stands for devices, which root could replace by a file.
    #[cfg(unix)]
    #[test]
    fn test_device_target_is_refused() {
        let error = replaceable_permissions(&fs::metadata("/dev/null").unwrap()).unwrap_err();
        assert!(error.to_string().contains("regular file"), "{error}");
    }
}
