//! `metro feeds …` commands.
//!
//! ```text
//! metro feeds add    <url|@handle|UC-id> [--folder <name>] [--title <t>] [--dry-run]
//! metro feeds list         [--folder <name>]
//! metro feeds remove <f-id>...
//! metro feeds move   <f-id>... --folder <name>
//! metro feeds rename <f-id> <title>
//! metro feeds info   <f-id>
//! ```
//!
//! Feeds are addressed by their typed ID (`f12`, parsed with [`FeedId`]'s
//! `FromStr`). A bare number or another prefix is rejected by `clap` as a
//! usage error (exit 2) with a hint about the expected `f<number>` form.
//! `--folder <name>` is always resolved in the **feed** folder namespace
//! (MVP spec §7) with `metro_core::store::folders::find_folder` (case-insensitive,
//! `NotFound` → exit 3).
//!
//! This module only parses arguments and renders results. Every rule lives in
//! `metro-core` and errors are returned untouched, so their [`MetroError`]
//! variant decides the exit code:
//!
//! | Situation                                                     | Core error | Exit |
//! |---------------------------------------------------------------|------------|------|
//! | invalid URL, blank `--title`                                  | `Usage`    | 2    |
//! | malformed channel input, `YouTube` page that is not a channel | `Usage`    | 2    |
//! | unknown feed ID or `--folder`                                 | `NotFound` | 3    |
//! | homepage advertises no feed (autodiscovery)                   | `NotFound` | 3    |
//! | `YouTube` handle or legacy name without a channel id          | `NotFound` | 3    |
//! | channel page / discovery / feed download failed               | `Network`  | 4    |
//! | body is not a parsable feed                                   | `Generic`  | 1    |
//!
//! The messages about `YouTube` input name what to type instead: the accepted
//! channel forms for a page that is not a channel (such as a video link), the
//! `UC…` id for a handle that cannot be resolved.
//!
//! # `feeds add`
//!
//! Delegates to `metro_core::feed_sync::subscribe_url`, which tells the kinds
//! of input apart (this module never inspects the text):
//!
//! - **A `YouTube` channel**, given as a `UC…` id, a channel URL, an `@handle`
//!   or a legacy `/c/`, `/user/` or `/<name>` URL, is subscribed through its canonical
//!   feed and stored with kind `youtube`. An id leads straight to the feed
//!   (one request); a name needs the channel page first (two requests).
//! - **Any other URL** is requested once and the response classified by its
//!   body, whatever its `Content-Type`: a feed is stored from that very
//!   response (one request), a homepage's advertised feed is fetched next
//!   (two requests).
//!
//! An already-subscribed URL or channel id is reported without network access.
//! In every case the feed is stored with its real kind, title, site URL,
//! validators and initial entries in one transaction.
//! Nothing is written when anything fails. `--dry-run` performs discovery and
//! the fetch and shows the detected metadata, but writes nothing (not even
//! the default `Unsorted` folder). A duplicate is not an error (exit 0): the
//! existing feed and the folder it lives in are reported.
//!
//! The network is injected ([`FeedDiscoverer`] / [`ChannelResolver`] /
//! [`FeedFetcher`]) so tests never leave the machine; [`run`] wires the
//! production implementations.
//!
//! # Batch commands
//!
//! `remove` and `move` accept several IDs and are all-or-nothing
//! (`metro_core::store::feeds::remove_feeds` / `move_feeds` run in one transaction):
//! one unknown ID fails the command and changes nothing.
//!
//! # Output
//!
//! - `list`: one feed per line. Without `--folder` the list covers every
//!   feed folder, grouped (sorted) by folder with the folder name as first
//!   column: `folder  id  title  url`. With `--folder` it is flat: `id  title
//!   url`. With `--json`: NDJSON, one `Feed` object per line plus its
//!   `folder_name`.
//! - `add`: a status line, or one JSON object whose `status` is
//!   `subscribed`, `duplicate` or `dry_run`. `subscribed` and `duplicate`
//!   carry the stored feed (`FeedInfo` fields), `dry_run` the detected
//!   metadata (`FeedPreview` fields) and the target `folder_name`.
//! - `remove` / `move`: one status line (or JSON `FeedInfo` object) per
//!   distinct feed, in argument order. `remove` reports each feed as it was
//!   just before deletion, `move` as it is after the move.
//! - `rename`: a status line, or the renamed feed as a `FeedInfo` object.
//! - `info`: `label  value` lines (tab-separated when piped), or one
//!   `FeedInfo` object. Timestamps (`Last fetch`, `Last error`) are RFC 3339
//!   UTC, or `never` when unset; `Error` is the last failure's message, or
//!   `none`. `Channel` is the `YouTube` channel id (`UC…`) and only appears
//!   for `YouTube` channel feeds; the JSON `channel_id` is always present,
//!   `null` for other feeds. In JSON, timestamps stay Unix seconds
//!   (`last_fetch`, `last_error_at`, `null` when unset), like every timestamp
//!   of the `Feed` / `FeedInfo` objects.
//!
//! In JSON, IDs are prefixed strings (`"id":"f12"`, `"folder_id":"fo3"`), the
//! same form as in text output, so a copied `id` is a valid `<f-id>` argument.
//!
//! Feed titles and URLs come from remote documents; the shared [`Output`]
//! sanitizes them before printing (terminal control sequences are removed).

use std::{borrow::Cow, collections::HashMap};

use clap::{Args, Subcommand};
use metro_core::{
    MetroError,
    feed_sync::{self, FeedFetcher, FeedPreview, SubscribeOptions, SubscribeOutcome},
    http::{
        client::Fetcher,
        discovery::{FeedDiscoverer, HttpDiscoverer},
        youtube::{ChannelResolver, HttpChannelResolver},
    },
    models::{Feed, FeedId, Folder, FolderId, FolderKind},
    store::{
        feeds::{self, FeedInfo},
        folders::{self, DEFAULT_FOLDER_NAME},
    },
};
use rusqlite::Connection;
use serde::Serialize;

use crate::output::{self, Output};

/// Arguments of `metro feeds`.
#[derive(Debug, Args)]
pub struct FeedsArgs {
    /// Feed operation to run.
    #[command(subcommand)]
    pub command: FeedsCommand,
}

/// `metro feeds` subcommands.
#[derive(Debug, Subcommand)]
pub enum FeedsCommand {
    /// Subscribe to a feed.
    // Explicit text: the backticks clippy's doc_markdown wants around
    // "YouTube" would show in the help.
    #[command(
        about = "Subscribe to a feed URL, a blog homepage (autodiscovery) or a YouTube channel"
    )]
    Add(AddArgs),
    /// List feeds, grouped by folder (flat with --folder)
    List {
        /// Only list the feeds of this feed folder
        #[arg(long, value_name = "NAME")]
        folder: Option<String>,
    },
    /// Remove feeds and all their entries
    Remove {
        /// Feeds to remove (e.g. f12)
        #[arg(required = true, value_name = "FEED_ID")]
        ids: Vec<FeedId>,
    },
    /// Move feeds to another feed folder
    Move {
        /// Feeds to move (e.g. f12)
        #[arg(required = true, value_name = "FEED_ID")]
        ids: Vec<FeedId>,
        /// Destination feed folder
        #[arg(long, value_name = "NAME")]
        folder: String,
    },
    /// Change a feed's display title
    Rename {
        /// Feed to rename (e.g. f12)
        #[arg(value_name = "FEED_ID")]
        id: FeedId,
        /// New title
        title: String,
    },
    /// Show a feed's URL, last fetch, error state and entry count
    Info {
        /// Feed to describe (e.g. f12)
        #[arg(value_name = "FEED_ID")]
        id: FeedId,
    },
}

/// Arguments of `metro feeds add`.
#[derive(Debug, Args)]
pub struct AddArgs {
    /// What to subscribe to, as typed by the user.
    // Explicit text: the backticks clippy's doc_markdown wants around
    // "YouTube" would show in the help.
    #[arg(
        value_name = "URL|@HANDLE|UC-ID",
        help = "Feed URL, blog homepage, YouTube channel URL, @handle or UC… id"
    )]
    pub url: String,
    /// Feed folder to subscribe into (default: Unsorted)
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// Title to use instead of the feed's own
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Fetch the feed and show what would be stored, without saving anything
    #[arg(long)]
    pub dry_run: bool,
}

/// JSON shape of a `feeds list` record: the feed plus its folder's name.
#[derive(Debug, Serialize)]
struct ListedFeed<'a> {
    /// The stored feed.
    #[serde(flatten)]
    feed: &'a Feed,
    /// Display name of the containing folder.
    folder_name: &'a str,
}

/// JSON shape of a `feeds add` result, tagged by `status`.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum AddRecord<'a> {
    /// A new subscription was stored.
    Subscribed {
        /// The stored feed.
        #[serde(flatten)]
        feed: &'a FeedInfo,
        /// Entries inserted by the initial fetch.
        new_entries: usize,
    },
    /// The feed was already subscribed; nothing changed.
    Duplicate {
        /// The existing feed.
        #[serde(flatten)]
        feed: &'a FeedInfo,
    },
    /// Dry run: what would be stored; nothing changed.
    DryRun {
        /// The detected metadata.
        #[serde(flatten)]
        feed: &'a FeedPreview,
        /// Folder the feed would be stored in.
        folder_name: &'a str,
    },
}

/// Run a `metro feeds` subcommand against a migrated connection, with the
/// production network implementations.
///
/// # Errors
///
/// Any [`MetroError`] from `metro-core` (see the module table for the exit
/// codes), or [`MetroError::Generic`] if writing output fails.
pub fn run(
    args: &FeedsArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    match &args.command {
        // Only `add` touches the network, so only it builds an HTTP agent.
        FeedsCommand::Add(add_args) => add(
            add_args,
            conn,
            output,
            &HttpDiscoverer::default(),
            &HttpChannelResolver::default(),
            &Fetcher::default(),
        ),
        FeedsCommand::List { folder } => list(conn, output, folder.as_deref()),
        FeedsCommand::Remove { ids } => remove(conn, output, ids),
        FeedsCommand::Move { ids, folder } => move_to(conn, output, ids, folder),
        FeedsCommand::Rename { id, title } => rename(conn, output, *id, title),
        FeedsCommand::Info { id } => info(conn, output, *id),
    }
}

/// `feeds add`: channel resolution or autodiscovery, then the subscribe-time
/// fetch, through injected network implementations.
fn add<D: FeedDiscoverer, R: ChannelResolver, F: FeedFetcher>(
    args: &AddArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
    discoverer: &D,
    resolver: &R,
    fetcher: &F,
) -> Result<(), MetroError> {
    // Resolve the folder name first: an unknown folder fails before any
    // network access.
    let folder = args
        .folder
        .as_deref()
        .map(|name| folders::find_folder(conn, name, FolderKind::Feeds))
        .transpose()?;

    let outcome = feed_sync::subscribe_url(
        conn,
        discoverer,
        resolver,
        fetcher,
        &args.url,
        &SubscribeOptions {
            title: args.title.as_deref(),
            folder_id: folder.as_ref().map(Folder::id),
            dry_run: args.dry_run,
        },
    )?;

    match outcome {
        SubscribeOutcome::Subscribed {
            id, new_entries, ..
        } => {
            let feed = feeds::get_feed_info(conn, id)?;
            let message = format!(
                "Subscribed to {} \"{}\" ({}, {new_entries} new {}) in folder \"{}\"",
                feed.id,
                feed.title,
                feed.kind,
                output::plural(new_entries, "entry", "entries"),
                feed.folder_name
            );
            output.outcome(
                &AddRecord::Subscribed {
                    feed: &feed,
                    new_entries,
                },
                &message,
            )
        }
        SubscribeOutcome::Duplicate { id } => {
            let feed = feeds::get_feed_info(conn, id)?;
            let message = format!(
                "Already subscribed: {} \"{}\" in folder \"{}\" ({})",
                feed.id, feed.title, feed.folder_name, feed.url
            );
            output.outcome(&AddRecord::Duplicate { feed: &feed }, &message)
        }
        SubscribeOutcome::DryRun { feed } => {
            let folder_name = folder.as_ref().map_or(DEFAULT_FOLDER_NAME, Folder::name);
            let message = format!(
                "Dry run: would subscribe to \"{}\" ({}, {} {}) at {} in folder \"{folder_name}\"; \
                 nothing was saved",
                feed.title,
                feed.kind,
                feed.entry_count,
                output::plural(feed.entry_count, "entry", "entries"),
                feed.url
            );
            output.outcome(
                &AddRecord::DryRun {
                    feed: &feed,
                    folder_name,
                },
                &message,
            )
        }
    }
}

/// `feeds list`: grouped by folder, or flat for one `--folder`.
fn list(
    conn: &Connection,
    output: &mut Output<'_>,
    folder: Option<&str>,
) -> Result<(), MetroError> {
    if let Some(name) = folder {
        let folder = folders::find_folder(conn, name, FolderKind::Feeds)?;
        let feeds = feeds::list_feeds(conn, Some(folder.id()))?;
        let records: Vec<ListedFeed<'_>> = feeds
            .iter()
            .map(|feed| ListedFeed {
                feed,
                folder_name: folder.name(),
            })
            .collect();
        return output.list(&records, |record| feed_columns(record.feed));
    }

    // `list_feeds` already orders feeds by folder name then title; the folder
    // names come from the same database, so every feed's folder is present.
    let folders = folders::list_folders(conn, FolderKind::Feeds)?;
    let names: HashMap<FolderId, &str> = folders
        .iter()
        .map(|folder| (folder.id(), folder.name()))
        .collect();
    let feeds = feeds::list_feeds(conn, None)?;
    let records = feeds
        .iter()
        .map(|feed| {
            let folder_name = names.get(&feed.folder_id()).copied().ok_or_else(|| {
                MetroError::Generic(format!(
                    "feed {} belongs to unknown folder {}",
                    feed.id(),
                    feed.folder_id().inner()
                ))
            })?;
            Ok(ListedFeed { feed, folder_name })
        })
        .collect::<Result<Vec<_>, MetroError>>()?;
    output.list(&records, |record| {
        let mut columns = vec![record.folder_name.to_string()];
        columns.extend(feed_columns(record.feed));
        columns
    })
}

/// Text columns of one feed in `feeds list`: `id  title  url`.
fn feed_columns(feed: &Feed) -> Vec<String> {
    vec![
        feed.id().to_string(),
        feed.title().to_string(),
        feed.url().to_string(),
    ]
}

/// `feeds remove`: delete every listed feed (all-or-nothing).
fn remove(
    conn: &mut Connection,
    output: &mut Output<'_>,
    ids: &[FeedId],
) -> Result<(), MetroError> {
    for feed in feeds::remove_feeds(conn, ids)? {
        let message = format!(
            "Removed feed {} \"{}\" and its {} {}",
            feed.id,
            feed.title,
            feed.entry_count,
            output::plural(feed.entry_count, "entry", "entries")
        );
        output.outcome(&feed, &message)?;
    }
    Ok(())
}

/// `feeds move`: move every listed feed to one feed folder (all-or-nothing).
fn move_to(
    conn: &mut Connection,
    output: &mut Output<'_>,
    ids: &[FeedId],
    folder: &str,
) -> Result<(), MetroError> {
    let folder = folders::find_folder(conn, folder, FolderKind::Feeds)?;
    for feed in feeds::move_feeds(conn, ids, folder.id())? {
        let message = format!(
            "Moved feed {} \"{}\" to folder \"{}\"",
            feed.id, feed.title, feed.folder_name
        );
        output.outcome(&feed, &message)?;
    }
    Ok(())
}

/// `feeds rename`: change a feed's title.
fn rename(
    conn: &mut Connection,
    output: &mut Output<'_>,
    id: FeedId,
    title: &str,
) -> Result<(), MetroError> {
    feeds::rename_feed(conn, id, title)?;
    // Re-read so the result carries the title exactly as stored (trimmed).
    let feed = feeds::get_feed_info(conn, id)?;
    let message = format!("Renamed feed {} to \"{}\"", feed.id, feed.title);
    output.outcome(&feed, &message)
}

/// Render an optional Unix timestamp for `feeds info`: RFC 3339 UTC, or
/// `never` when unset.
fn timestamp_or_never(seconds: Option<u64>) -> Cow<'static, str> {
    seconds.map_or(Cow::Borrowed("never"), |at| {
        Cow::Owned(output::format_timestamp(at))
    })
}

/// `feeds info`: labelled metadata of one feed.
fn info(conn: &Connection, output: &mut Output<'_>, id: FeedId) -> Result<(), MetroError> {
    let feed = feeds::get_feed_info(conn, id)?;
    let mut fields = vec![
        ("ID", Cow::Owned(feed.id.to_string())),
        ("Title", Cow::Borrowed(feed.title.as_str())),
        ("URL", Cow::Borrowed(feed.url.as_str())),
        ("Site", Cow::Borrowed(feed.site_url.as_str())),
        ("Kind", Cow::Borrowed(feed.kind.as_str())),
        ("Folder", Cow::Borrowed(feed.folder_name.as_str())),
    ];
    if let Some(channel_id) = feed.channel_id.as_deref() {
        fields.push(("Channel", Cow::Borrowed(channel_id)));
    }
    fields.extend([
        ("Last fetch", timestamp_or_never(feed.last_fetch)),
        (
            "Error",
            Cow::Borrowed(feed.error_state.as_deref().unwrap_or("none")),
        ),
        ("Last error", timestamp_or_never(feed.last_error_at)),
        ("Entries", Cow::Owned(feed.entry_count.to_string())),
    ]);
    output.details(&feed, &fields)
}

#[cfg(test)]
mod tests {
    use std::iter;

    use clap::Parser;

    use super::*;
    use crate::{Cli, Commands};

    /// Parse `metro feeds …` and return the feeds subcommand.
    fn parse(args: &[&str]) -> FeedsCommand {
        let command_line = ["metro", "feeds"].iter().chain(args).copied();
        match Cli::try_parse_from(command_line).unwrap().command {
            Some(Commands::Feeds(feeds)) => feeds.command,
            other => panic!("expected feeds command, got {other:?}"),
        }
    }

    /// Parse `metro <args>` and return the usage error's exit code.
    fn parse_error_code(args: &[&str]) -> i32 {
        let command_line = iter::once("metro").chain(args.iter().copied());
        Cli::try_parse_from(command_line).unwrap_err().exit_code()
    }

    #[test]
    fn test_parse_add_with_all_flags() {
        match parse(&[
            "add",
            "https://example.com/feed.xml",
            "--folder",
            "Tech",
            "--title",
            "My Feed",
            "--dry-run",
        ]) {
            FeedsCommand::Add(args) => {
                assert_eq!(args.url, "https://example.com/feed.xml");
                assert_eq!(args.folder.as_deref(), Some("Tech"));
                assert_eq!(args.title.as_deref(), Some("My Feed"));
                assert!(args.dry_run);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn test_parse_add_defaults() {
        match parse(&["add", "https://example.com"]) {
            FeedsCommand::Add(args) => {
                assert_eq!(args.folder, None);
                assert_eq!(args.title, None);
                assert!(!args.dry_run);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    /// `@handle` is a plain positional value for `clap`, wherever it stands
    /// among the flags, and reaches the command unchanged.
    #[test]
    fn test_parse_add_accepts_youtube_handle_and_id() {
        for input in ["@metrofixture", "UCmetroFixtureChannel001"] {
            for args in [
                &["add", input, "--folder", "Tech", "--dry-run"][..],
                &["add", "--folder", "Tech", "--dry-run", input][..],
            ] {
                match parse(args) {
                    FeedsCommand::Add(args) => {
                        assert_eq!(args.url, input);
                        assert_eq!(args.folder.as_deref(), Some("Tech"));
                        assert!(args.dry_run);
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    }

    #[test]
    fn test_parse_list() {
        assert!(matches!(
            parse(&["list"]),
            FeedsCommand::List { folder: None }
        ));
        match parse(&["list", "--folder", "Tech"]) {
            FeedsCommand::List { folder } => assert_eq!(folder.as_deref(), Some("Tech")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn test_parse_remove_and_move_take_typed_ids() {
        match parse(&["remove", "f12", "f13"]) {
            FeedsCommand::Remove { ids } => assert_eq!(ids, vec![FeedId(12), FeedId(13)]),
            other => panic!("unexpected {other:?}"),
        }
        match parse(&["move", "f12", "--folder", "Tech"]) {
            FeedsCommand::Move { ids, folder } => {
                assert_eq!(ids, vec![FeedId(12)]);
                assert_eq!(folder, "Tech");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn test_parse_rename_and_info() {
        match parse(&["rename", "f7", "New Title"]) {
            FeedsCommand::Rename { id, title } => {
                assert_eq!(id, FeedId(7));
                assert_eq!(title, "New Title");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            parse(&["info", "f7"]),
            FeedsCommand::Info { id: FeedId(7) }
        ));
    }

    #[test]
    fn test_parse_rejects_bare_or_wrong_ids_with_hint() {
        let err = Cli::try_parse_from(["metro", "feeds", "info", "12"]).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("f<number>"), "{err}");
        // A folder ID (`fo<N>`) is never misread as a feed ID.
        let err = Cli::try_parse_from(["metro", "feeds", "info", "fo1"]).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("f<number>"), "{err}");
        for args in [
            &["feeds", "remove", "e12"][..],
            &["feeds", "rename", "fx", "Title"][..],
        ] {
            assert_eq!(parse_error_code(args), 2, "args {args:?}");
        }
    }

    #[test]
    fn test_parse_rejects_missing_args() {
        for args in [
            &["feeds"][..],
            &["feeds", "add"][..],
            &["feeds", "remove"][..],
            &["feeds", "move", "f1"][..],
            &["feeds", "move", "--folder", "Tech"][..],
            &["feeds", "rename", "f1"][..],
            &["feeds", "info"][..],
        ] {
            assert_eq!(parse_error_code(args), 2, "args {args:?}");
        }
    }
}

/// Command tests against an in-memory database, with mock network
/// implementations (no test reaches the network).
#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use std::sync::Mutex;

    use metro_core::{
        http::{
            client::{FetchResult, FetchStatus},
            discovery::Discovery,
        },
        models::FeedKind,
        parse::{FeedMetadata, FetchedEntry},
        test_utils,
        youtube::{self, ChannelId, ChannelPage},
    };
    use serde_json::Value;

    use super::*;
    use crate::output::OutputFormat;

    const FEED_URL: &str = "https://atom.example.com/atom.xml";
    const HOMEPAGE: &str = "https://atom.example.com";
    const CHANNEL_ID: &str = "UCmetroFixtureChannel001";
    const CHANNEL_FEED: &str =
        "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
    const HANDLE: &str = "@metrofixture";

    /// Mock network serving feeds from a closure, recording every request.
    ///
    /// It is both the discoverer and the fetcher, so [`MockFetcher::calls`]
    /// counts all requests of a `feeds add`: [`HOMEPAGE`] is a page
    /// advertising [`FEED_URL`]; any other URL is answered by the closure
    /// (a feed result becomes [`Discovery::Feed`], an error is returned as
    /// discovery would).
    struct MockFetcher<R> {
        respond: R,
        calls: Mutex<Vec<String>>,
    }

    impl<R> MockFetcher<R> {
        fn new(respond: R) -> Self {
            Self {
                respond,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl<R: Fn(&str) -> Result<FetchResult, MetroError> + Sync> FeedDiscoverer for MockFetcher<R> {
        fn discover(&self, url: &str) -> Result<Discovery, MetroError> {
            self.calls.lock().unwrap().push(url.to_string());
            if url == HOMEPAGE {
                return Ok(Discovery::Link(FEED_URL.to_string()));
            }
            (self.respond)(url).map(Discovery::Feed)
        }
    }

    impl<R: Fn(&str) -> Result<FetchResult, MetroError> + Sync> FeedFetcher for MockFetcher<R> {
        fn fetch(
            &self,
            url: &str,
            _etag: Option<&str>,
            _last_modified: Option<&str>,
        ) -> Result<FetchResult, MetroError> {
            self.calls.lock().unwrap().push(url.to_string());
            (self.respond)(url)
        }
    }

    /// Channel resolver for tests without `YouTube` input: any call fails the
    /// test.
    struct UnusedResolver;

    impl ChannelResolver for UnusedResolver {
        fn resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
            panic!("unexpected channel resolution: {page:?}")
        }
    }

    /// Channel resolver answering every page with `respond`, recording the
    /// page paths (`/@name`). Their number is the number of requests a real
    /// resolver would have made.
    struct MockResolver {
        respond: fn() -> Result<ChannelId, MetroError>,
        calls: Mutex<Vec<String>>,
    }

    impl MockResolver {
        fn new(respond: fn() -> Result<ChannelId, MetroError>) -> Self {
            Self {
                respond,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl ChannelResolver for MockResolver {
        fn resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError> {
            self.calls.lock().unwrap().push(youtube::page_url("", page));
            (self.respond)()
        }
    }

    /// Discoverer for `YouTube` input, which never needs autodiscovery: any
    /// call fails the test.
    struct UnusedDiscoverer;

    impl FeedDiscoverer for UnusedDiscoverer {
        fn discover(&self, url: &str) -> Result<Discovery, MetroError> {
            panic!("unexpected autodiscovery: {url}")
        }
    }

    /// An Atom `200` result titled "Atom Blog" with two entries whose guids
    /// derive from the feed URL. Dedup is scoped per feed, so the URL prefix
    /// is not required; it only keeps entries of different feeds distinct.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "mock responder: must match the fallible `Fn(&str) -> Result<_, MetroError>` signature the mock takes"
    )]
    fn atom_result(url: &str) -> Result<FetchResult, MetroError> {
        let entry = |n: &str| FetchedEntry {
            guid: format!("{url}#{n}"),
            url: Some(format!("{url}/{n}")),
            title: Some(format!("Entry {n}")),
            author: None,
            published: None,
            summary: None,
            content: None,
        };
        Ok(FetchResult {
            status: FetchStatus::Modified,
            feed: Some(FeedMetadata {
                kind: FeedKind::Atom,
                title: Some("Atom Blog".to_string()),
                site_url: Some("https://atom.example.com/".to_string()),
            }),
            entries: vec![entry("1"), entry("2")],
            etag: None,
            last_modified: None,
        })
    }

    fn add_args(url: &str) -> AddArgs {
        AddArgs {
            url: url.to_string(),
            folder: None,
            title: None,
            dry_run: false,
        }
    }

    /// Run `feeds add` with the mock network and return the rendered stdout.
    fn exec_add<R: Fn(&str) -> Result<FetchResult, MetroError> + Sync>(
        conn: &mut Connection,
        format: OutputFormat,
        args: &AddArgs,
        fetcher: &MockFetcher<R>,
    ) -> Result<String, MetroError> {
        let mut buf = Vec::new();
        add(
            args,
            conn,
            &mut Output::new(&mut buf, format),
            fetcher,
            &UnusedResolver,
            fetcher,
        )?;
        Ok(String::from_utf8(buf).unwrap())
    }

    /// Run `feeds add` with `YouTube` input and return the rendered stdout.
    ///
    /// Autodiscovery fails the test, so `resolver` and `fetcher` record every
    /// request of the command.
    fn exec_add_youtube<C, R>(
        conn: &mut Connection,
        format: OutputFormat,
        args: &AddArgs,
        resolver: &C,
        fetcher: &MockFetcher<R>,
    ) -> Result<String, MetroError>
    where
        C: ChannelResolver,
        R: Fn(&str) -> Result<FetchResult, MetroError> + Sync,
    {
        let mut buf = Vec::new();
        add(
            args,
            conn,
            &mut Output::new(&mut buf, format),
            &UnusedDiscoverer,
            resolver,
            fetcher,
        )?;
        Ok(String::from_utf8(buf).unwrap())
    }

    /// Assert that a failed or dry-run `feeds add` left the database empty,
    /// without even the default folder.
    fn assert_nothing_written(conn: &Connection) {
        assert_eq!(feeds::list_feeds(conn, None).unwrap(), []);
        assert_eq!(folders::list_folders(conn, FolderKind::Feeds).unwrap(), []);
    }

    /// Run any non-network command and return the rendered stdout.
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        command: FeedsCommand,
    ) -> Result<String, MetroError> {
        let mut buf = Vec::new();
        run(
            &FeedsArgs { command },
            conn,
            &mut Output::new(&mut buf, format),
        )?;
        Ok(String::from_utf8(buf).unwrap())
    }

    /// Subscribe to [`FEED_URL`] (or `url`) and return its ID.
    fn subscribe(conn: &mut Connection, url: &str, folder: Option<&str>) -> FeedId {
        let mut args = add_args(url);
        args.folder = folder.map(str::to_string);
        let text = exec_add(
            conn,
            OutputFormat::Json,
            &args,
            &MockFetcher::new(atom_result),
        )
        .unwrap();
        let value: Value = serde_json::from_str(text.trim_end()).unwrap();
        value["id"].as_str().unwrap().parse().unwrap()
    }

    #[test]
    fn test_add_subscribes_into_unsorted_with_real_metadata() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(atom_result);

        let text = exec_add(
            &mut conn,
            OutputFormat::Human,
            &add_args(FEED_URL),
            &fetcher,
        )
        .unwrap();

        assert_eq!(
            text,
            "Subscribed to f1 \"Atom Blog\" (atom, 2 new entries) in folder \"Unsorted\"\n"
        );
        let info = feeds::get_feed_info(&conn, FeedId(1)).unwrap();
        assert_eq!(info.kind, FeedKind::Atom);
        assert_eq!(info.entry_count, 2);
        // A direct feed URL is requested exactly once.
        assert_eq!(fetcher.calls(), 1);
    }

    #[test]
    fn test_add_with_autodiscovery_folder_and_title_json() {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let args = AddArgs {
            url: HOMEPAGE.to_string(),
            folder: Some("tech".to_string()),
            title: Some("Mine".to_string()),
            dry_run: false,
        };

        let network = MockFetcher::new(atom_result);
        let text = exec_add(&mut conn, OutputFormat::Json, &args, &network).unwrap();

        // The homepage, then the feed it advertises.
        assert_eq!(network.calls(), 2);
        let value: Value = serde_json::from_str(text.trim_end()).unwrap();
        assert_eq!(value["status"], "subscribed");
        assert_eq!(value["url"], FEED_URL);
        assert_eq!(value["title"], "Mine");
        assert_eq!(value["kind"], "atom");
        assert_eq!(value["folder_name"], "Tech");
        assert_eq!(value["new_entries"], 2);
        assert_eq!(value["entry_count"], 2);
    }

    #[test]
    fn test_add_duplicate_reports_existing_feed() {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let id = subscribe(&mut conn, FEED_URL, Some("Tech"));
        let fetcher = MockFetcher::new(atom_result);

        let text = exec_add(
            &mut conn,
            OutputFormat::Human,
            &add_args("https://ATOM.example.com/atom.xml#top"),
            &fetcher,
        )
        .unwrap();

        assert_eq!(
            text,
            format!("Already subscribed: {id} \"Atom Blog\" in folder \"Tech\" ({FEED_URL})\n")
        );
        assert_eq!(fetcher.calls(), 0);
        assert_eq!(feeds::list_feeds(&conn, None).unwrap().len(), 1);

        let json = exec_add(&mut conn, OutputFormat::Json, &add_args(FEED_URL), &fetcher).unwrap();
        let value: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(value["status"], "duplicate");
        assert_eq!(value["id"], id.to_string());
    }

    #[test]
    fn test_add_dry_run_shows_metadata_without_writing() {
        let mut conn = test_utils::test_conn();
        let mut args = add_args(HOMEPAGE);
        args.dry_run = true;

        let text = exec_add(
            &mut conn,
            OutputFormat::Human,
            &args,
            &MockFetcher::new(atom_result),
        )
        .unwrap();
        assert_eq!(
            text,
            format!(
                "Dry run: would subscribe to \"Atom Blog\" (atom, 2 entries) at {FEED_URL} \
                 in folder \"Unsorted\"; nothing was saved\n"
            )
        );

        let json = exec_add(
            &mut conn,
            OutputFormat::Json,
            &args,
            &MockFetcher::new(atom_result),
        )
        .unwrap();
        let value: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(value["status"], "dry_run");
        assert_eq!(value["kind"], "atom");
        assert_eq!(value["site_url"], "https://atom.example.com/");
        assert_eq!(value["entry_count"], 2);
        assert_eq!(value["folder_name"], "Unsorted");

        assert_eq!(feeds::list_feeds(&conn, None).unwrap(), []);
        assert_eq!(folders::list_folders(&conn, FolderKind::Feeds).unwrap(), []);
    }

    #[test]
    fn test_add_fetch_failures_keep_their_exit_code_and_write_nothing() {
        let mut conn = test_utils::test_conn();
        let network = MockFetcher::new(|_: &str| Err(MetroError::Network("refused".to_string())));
        let parse = MockFetcher::new(|_: &str| Err(MetroError::Generic("not a feed".to_string())));

        let err = exec_add(
            &mut conn,
            OutputFormat::Human,
            &add_args(FEED_URL),
            &network,
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 4, "{err}");
        let err =
            exec_add(&mut conn, OutputFormat::Human, &add_args(FEED_URL), &parse).unwrap_err();
        assert_eq!(err.exit_code(), 1, "{err}");

        assert_eq!(feeds::list_feeds(&conn, None).unwrap(), []);
    }

    #[test]
    fn test_add_rejects_bad_input_before_network() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(atom_result);

        let bad_url = exec_add(
            &mut conn,
            OutputFormat::Human,
            &add_args("not a url"),
            &fetcher,
        );
        assert_eq!(bad_url.unwrap_err().exit_code(), 2);

        let mut args = add_args(FEED_URL);
        args.folder = Some("Ghost".to_string());
        let missing = exec_add(&mut conn, OutputFormat::Human, &args, &fetcher);
        assert_eq!(missing.unwrap_err().exit_code(), 3);

        let mut args = add_args(FEED_URL);
        args.title = Some("  ".to_string());
        let blank = exec_add(&mut conn, OutputFormat::Human, &args, &fetcher);
        assert_eq!(blank.unwrap_err().exit_code(), 2);

        assert_eq!(fetcher.calls(), 0);
    }

    /// The channel feed is an Atom document, but the kind shown and stored is
    /// `youtube`. Knowing the id, the only request is the canonical feed.
    #[test]
    fn test_add_youtube_channel_by_id() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(atom_result);

        let text = exec_add_youtube(
            &mut conn,
            OutputFormat::Human,
            &add_args(CHANNEL_ID),
            &UnusedResolver,
            &fetcher,
        )
        .unwrap();

        assert_eq!(
            text,
            "Subscribed to f1 \"Atom Blog\" (youtube, 2 new entries) in folder \"Unsorted\"\n"
        );
        assert_eq!(*fetcher.calls.lock().unwrap(), [CHANNEL_FEED]);
        let info = feeds::get_feed_info(&conn, FeedId(1)).unwrap();
        assert_eq!(info.kind, FeedKind::Youtube);
        assert_eq!(info.url, CHANNEL_FEED);
        assert_eq!(info.entry_count, 2);
    }

    #[test]
    fn test_add_youtube_handle_dry_run_json_writes_nothing() {
        let mut conn = test_utils::test_conn();
        let resolver = MockResolver::new(|| CHANNEL_ID.parse());
        let fetcher = MockFetcher::new(atom_result);
        let mut args = add_args(HANDLE);
        args.dry_run = true;

        let json =
            exec_add_youtube(&mut conn, OutputFormat::Json, &args, &resolver, &fetcher).unwrap();

        assert_eq!(json.lines().count(), 1, "{json}");
        let value: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(value["status"], "dry_run");
        assert_eq!(value["kind"], "youtube");
        assert_eq!(value["url"], CHANNEL_FEED);
        assert_eq!(value["entry_count"], 2);
        assert_eq!(value["folder_name"], "Unsorted");
        // The channel page, then the feed.
        assert_eq!(*resolver.calls.lock().unwrap(), ["/@metrofixture"]);
        assert_eq!(*fetcher.calls.lock().unwrap(), [CHANNEL_FEED]);
        assert_nothing_written(&conn);
    }

    #[test]
    fn test_add_youtube_video_link_is_a_usage_error_without_request() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(atom_result);

        for url in [
            "https://youtu.be/xyz",
            "https://www.youtube.com/watch?v=xyz",
        ] {
            let err = exec_add_youtube(
                &mut conn,
                OutputFormat::Human,
                &add_args(url),
                &UnusedResolver,
                &fetcher,
            )
            .unwrap_err();

            assert_eq!(err.exit_code(), 2, "{url}: {err}");
            let message = err.to_string();
            for form in ["channel URL", "@handle", "UC…"] {
                assert!(message.contains(form), "missing {form} in: {message}");
            }
        }

        assert_eq!(fetcher.calls(), 0);
        assert_nothing_written(&conn);
    }

    /// The resolver's error reaches the caller unchanged, so its exit code and
    /// its hint do too. The channel feed is not requested.
    #[test]
    fn test_add_youtube_resolution_failures_keep_their_exit_code_and_hint() {
        let mut conn = test_utils::test_conn();
        let unknown = MockResolver::new(|| {
            Err(MetroError::NotFound(
                "no such channel: pass the channel's UC… id instead".to_string(),
            ))
        });
        let offline = MockResolver::new(|| Err(MetroError::Network("refused".to_string())));

        for (resolver, exit_code, detail) in [
            (&unknown, 3, "pass the channel's UC… id instead"),
            (&offline, 4, "refused"),
        ] {
            let fetcher = MockFetcher::new(atom_result);
            let err = exec_add_youtube(
                &mut conn,
                OutputFormat::Human,
                &add_args("@unknown"),
                resolver,
                &fetcher,
            )
            .unwrap_err();

            assert_eq!(err.exit_code(), exit_code, "{err}");
            assert!(err.to_string().contains(detail), "{err}");
            assert_eq!(*resolver.calls.lock().unwrap(), ["/@unknown"]);
            assert_eq!(fetcher.calls(), 0);
        }
        assert_nothing_written(&conn);
    }

    #[test]
    fn test_add_youtube_feed_download_failure_is_a_network_error() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(|_: &str| Err(MetroError::Network("refused".to_string())));

        let err = exec_add_youtube(
            &mut conn,
            OutputFormat::Human,
            &add_args(CHANNEL_ID),
            &UnusedResolver,
            &fetcher,
        )
        .unwrap_err();

        assert_eq!(err.exit_code(), 4, "{err}");
        assert_eq!(fetcher.calls(), 1);
        assert_nothing_written(&conn);
    }

    /// A subscribed channel is recognized from its id alone. A handle must be
    /// resolved first, because it does not tell which channel it is; the feed
    /// is not requested either way.
    #[test]
    fn test_add_youtube_duplicate_does_not_request_the_feed() {
        let mut conn = test_utils::test_conn();
        let id = feeds::add_feed(&mut conn, CHANNEL_FEED, Some("Channel feed"), None)
            .unwrap()
            .id;
        let resolver = MockResolver::new(|| CHANNEL_ID.parse());
        let fetcher = MockFetcher::new(atom_result);
        let expected = format!(
            "Already subscribed: {id} \"Channel feed\" in folder \"Unsorted\" ({CHANNEL_FEED})\n"
        );

        for (input, pages) in [(CHANNEL_ID, 0), (HANDLE, 1)] {
            let text = exec_add_youtube(
                &mut conn,
                OutputFormat::Human,
                &add_args(input),
                &resolver,
                &fetcher,
            )
            .unwrap();

            assert_eq!(text, expected, "{input}");
            assert_eq!(resolver.calls.lock().unwrap().len(), pages, "{input}");
            assert_eq!(fetcher.calls(), 0, "{input}");
        }
        assert_eq!(feeds::list_feeds(&conn, None).unwrap().len(), 1);
    }

    #[test]
    fn test_add_youtube_handle_checks_folder_and_title_before_network() {
        let mut conn = test_utils::test_conn();
        let fetcher = MockFetcher::new(atom_result);
        let mut unknown_folder = add_args(HANDLE);
        unknown_folder.folder = Some("Ghost".to_string());
        let mut blank_title = add_args(HANDLE);
        blank_title.title = Some("  ".to_string());

        for (args, exit_code) in [(&unknown_folder, 3), (&blank_title, 2)] {
            let err = exec_add_youtube(
                &mut conn,
                OutputFormat::Human,
                args,
                &UnusedResolver,
                &fetcher,
            )
            .unwrap_err();
            assert_eq!(err.exit_code(), exit_code, "{err}");
        }

        assert_eq!(fetcher.calls(), 0);
    }

    #[test]
    fn test_list_grouped_flat_and_json() {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let unsorted = subscribe(&mut conn, "https://a.example.com/feed.xml", None);
        let tech = subscribe(&mut conn, "https://b.example.com/feed.xml", Some("Tech"));

        let grouped = exec(
            &mut conn,
            OutputFormat::Tabular,
            FeedsCommand::List { folder: None },
        )
        .unwrap();
        assert_eq!(
            grouped,
            format!(
                "Tech\t{tech}\tAtom Blog\thttps://b.example.com/feed.xml\n\
                 Unsorted\t{unsorted}\tAtom Blog\thttps://a.example.com/feed.xml\n"
            )
        );

        let flat = exec(
            &mut conn,
            OutputFormat::Tabular,
            FeedsCommand::List {
                folder: Some("TECH".to_string()),
            },
        )
        .unwrap();
        assert_eq!(
            flat,
            format!("{tech}\tAtom Blog\thttps://b.example.com/feed.xml\n")
        );

        let json = exec(
            &mut conn,
            OutputFormat::Json,
            FeedsCommand::List { folder: None },
        )
        .unwrap();
        let values: Vec<Value> = json
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0]["folder_name"], "Tech");
        assert_eq!(values[0]["id"], tech.to_string());
        assert!(values[0]["folder_id"].as_str().unwrap().starts_with("fo"));
        assert_eq!(values[1]["kind"], "atom");
        // Healthy feeds carry an explicit `null` failure timestamp.
        assert!(values[0]["last_error_at"].is_null());
        assert!(values[0].as_object().unwrap().contains_key("last_error_at"));
    }

    #[test]
    fn test_list_empty_and_unknown_folder() {
        let mut conn = test_utils::test_conn();
        let empty = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::List { folder: None },
        )
        .unwrap();
        assert_eq!(empty, "");
        let err = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::List {
                folder: Some("Ghost".to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 3);
    }

    #[test]
    fn test_remove_feeds_all_or_nothing() {
        let mut conn = test_utils::test_conn();
        let one = subscribe(&mut conn, "https://a.example.com/feed.xml", None);
        let two = subscribe(&mut conn, "https://b.example.com/feed.xml", None);

        let err = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Remove {
                ids: vec![one, FeedId(999)],
            },
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 3, "{err}");
        assert_eq!(feeds::list_feeds(&conn, None).unwrap().len(), 2);

        let text = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Remove {
                ids: vec![one, two, one],
            },
        )
        .unwrap();
        assert_eq!(
            text,
            format!(
                "Removed feed {one} \"Atom Blog\" and its 2 entries\n\
                 Removed feed {two} \"Atom Blog\" and its 2 entries\n"
            )
        );
        assert_eq!(feeds::list_feeds(&conn, None).unwrap(), []);
    }

    #[test]
    fn test_move_feeds() {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        let id = subscribe(&mut conn, FEED_URL, None);

        let text = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Move {
                ids: vec![id],
                folder: "tech".to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            text,
            format!("Moved feed {id} \"Atom Blog\" to folder \"Tech\"\n")
        );
        assert_eq!(feeds::get_feed_info(&conn, id).unwrap().folder_name, "Tech");

        // Saved folders are another namespace: not found as a feed folder.
        let err = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Move {
                ids: vec![id],
                folder: "Later".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 3, "{err}");
    }

    #[test]
    fn test_rename_feed() {
        let mut conn = test_utils::test_conn();
        let id = subscribe(&mut conn, FEED_URL, None);

        let text = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Rename {
                id,
                title: "  New Title ".to_string(),
            },
        )
        .unwrap();
        assert_eq!(text, format!("Renamed feed {id} to \"New Title\"\n"));

        let blank = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Rename {
                id,
                title: " ".to_string(),
            },
        );
        assert_eq!(blank.unwrap_err().exit_code(), 2);
        let missing = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Rename {
                id: FeedId(999),
                title: "X".to_string(),
            },
        );
        assert_eq!(missing.unwrap_err().exit_code(), 3);
    }

    #[test]
    fn test_info_text_and_json() {
        let mut conn = test_utils::test_conn();
        let id = subscribe(&mut conn, FEED_URL, None);
        conn.execute(
            "UPDATE feeds SET last_fetch = 1767312000, error_state = 'HTTP 500', \
                 last_error_at = 1767315600 WHERE id = ?1",
            [id.inner()],
        )
        .unwrap();

        let text = exec(&mut conn, OutputFormat::Tabular, FeedsCommand::Info { id }).unwrap();
        assert_eq!(
            text,
            format!(
                "ID\t{id}\nTitle\tAtom Blog\nURL\t{FEED_URL}\nSite\thttps://atom.example.com/\n\
                 Kind\tatom\nFolder\tUnsorted\nLast fetch\t2026-01-02T00:00:00Z\n\
                 Error\tHTTP 500\nLast error\t2026-01-02T01:00:00Z\nEntries\t2\n"
            )
        );

        let json = exec(&mut conn, OutputFormat::Json, FeedsCommand::Info { id }).unwrap();
        let info: FeedInfo = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(info.id, id);
        assert_eq!(info.error_state.as_deref(), Some("HTTP 500"));
        assert_eq!(info.last_error_at, Some(1_767_315_600));
        let raw: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(raw["last_error_at"], 1_767_315_600);
        // Not a YouTube channel feed: the key is there, without a value.
        assert_eq!(raw.get("channel_id"), Some(&Value::Null));

        let missing = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Info { id: FeedId(999) },
        );
        assert_eq!(missing.unwrap_err().exit_code(), 3);
    }

    #[test]
    fn test_info_youtube_feed_shows_channel_id() {
        let mut conn = test_utils::test_conn();
        let url = "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
        let id = feeds::add_feed(&mut conn, url, Some("Channel feed"), None)
            .unwrap()
            .id;

        let text = exec(&mut conn, OutputFormat::Tabular, FeedsCommand::Info { id }).unwrap();
        assert_eq!(
            text,
            format!(
                "ID\t{id}\nTitle\tChannel feed\nURL\t{url}\n\
                 Site\thttps://www.youtube.com/channel/UCmetroFixtureChannel001\n\
                 Kind\tyoutube\nFolder\tUnsorted\nChannel\tUCmetroFixtureChannel001\n\
                 Last fetch\tnever\nError\tnone\nLast error\tnever\nEntries\t0\n"
            )
        );

        let json = exec(&mut conn, OutputFormat::Json, FeedsCommand::Info { id }).unwrap();
        let raw: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(raw["channel_id"], "UCmetroFixtureChannel001");
        assert_eq!(raw["kind"], "youtube");
    }

    #[test]
    fn test_info_never_fetched_feed() {
        let mut conn = test_utils::test_conn();
        feeds::add_feed(&mut conn, FEED_URL, None, None).unwrap();

        let text = exec(
            &mut conn,
            OutputFormat::Human,
            FeedsCommand::Info { id: FeedId(1) },
        )
        .unwrap();
        assert!(text.contains("Last fetch  never\n"), "{text}");
        assert!(text.contains("Error       none\n"), "{text}");
        assert!(text.contains("Last error  never\n"), "{text}");

        let json = exec(
            &mut conn,
            OutputFormat::Json,
            FeedsCommand::Info { id: FeedId(1) },
        )
        .unwrap();
        let raw: Value = serde_json::from_str(json.trim_end()).unwrap();
        assert!(raw["last_error_at"].is_null(), "{json}");
    }
}
