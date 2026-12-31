//! `metro list` command.
//!
//! ```text
//! metro list [saved]  [--folder <name>] [--limit <n>] [--sort date|title]
//! metro list archived [--folder <name>] [--limit <n>] [--sort date|title]
//! metro list unread   [--folder <name>] [--limit <n>] [--sort date|title]
//! metro list feeds    [--folder <name>]
//! ```
//!
//! What to list is an argument with a fixed set of values ([`ListScope`]) and
//! not a subcommand, so that it can have a default value: the reading queue.
//! The options are therefore declared once for every list, and [`check`]
//! refuses those that the chosen list does not have.
//!
//! `--folder` names a **saved** folder for `saved` and `archived`, and a
//! **feed** folder for `unread` and `feeds`. An unknown folder is not found
//! (exit 3), and so is the name of a folder of the other kind.
//!
//! Everything is listed unless `--limit <n>` keeps the `n` newest. `--sort
//! title` only orders what is kept. Listing never marks anything read.
//!
//! # `list saved` and `list archived`
//!
//! The saved items that are not archived, or those that are, from
//! `metro_core::store::saved::list_items`. The newest are those saved last.
//!
//! Output: one item per line, `id  saved date  read-state  kind  folder  copy
//! title  url`, where `copy` is `cached` or `-`. With `--json`: NDJSON, one
//! object per line, which is the item with its `folder_name` and `cached`.
//!
//! # `list unread`
//!
//! The unread entries of every feed, or of one feed folder, from
//! `metro_core::store::entries::list_unread_entries`.
//!
//! Output: one entry per line, `id  published  feed title  title  url`
//! (published as in `metro view`). With `--json`: NDJSON, one object per line,
//! which is the one of `metro view --json` plus `feed_title`.
//!
//! # `list feeds`
//!
//! An alias of `metro feeds list`: the same function prints both.
//!
//! Titles and URLs are remote text, which the shared [`Output`] sanitizes.
//!
//! # Exit codes
//!
//! | Situation                                       | Exit |
//! |-------------------------------------------------|------|
//! | listed (also: nothing to list)                  | 0    |
//! | `--limit 0`, blank `--folder`                   | 2    |
//! | `--limit` or `--sort` with `list feeds`         | 2    |
//! | unknown `--folder`                              | 3    |

use clap::{Args, ValueEnum};
use metro_core::{
    MetroError,
    models::{Folder, FolderKind},
    store::{
        entries::{self, EntryLimit, EntrySort, UnreadEntry, UnreadFilter},
        saved::{self, ItemFilter, ItemScope, SavedItemInfo},
    },
};
use rusqlite::Connection;

use crate::{
    feeds, folder_flag,
    output::{self, Output},
};

/// Arguments of `metro list`.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// What to list
    #[arg(value_enum, default_value_t = ListScope::Saved)]
    pub scope: ListScope,
    /// Only list what is in this folder: a saved folder for saved and
    /// archived, a feed folder for unread and feeds
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// List only the N newest entries, or the N items saved last [default: no
    /// limit]
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Order of the entries or saved items [default: date]
    // Optional rather than defaulted, so that `check` can tell whether it was
    // given to a list that has no such option.
    #[arg(long, value_enum)]
    pub sort: Option<SortArg>,
}

/// What `metro list` can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ListScope {
    /// Saved items that are not archived
    Saved,
    /// Archived saved items
    Archived,
    /// Unread entries of all feeds
    Unread,
    /// Feeds, like `metro feeds list`
    Feeds,
}

/// CLI spelling of [`EntrySort`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SortArg {
    /// Newest first
    Date,
    /// By title, ignoring case and accents
    Title,
}

impl From<SortArg> for EntrySort {
    fn from(sort: SortArg) -> Self {
        match sort {
            SortArg::Date => EntrySort::Date,
            SortArg::Title => EntrySort::Title,
        }
    }
}

impl ListArgs {
    /// The core limit that `--limit` asks for.
    fn limit(&self) -> EntryLimit {
        self.limit.into()
    }

    /// The core order that `--sort` asks for.
    fn sort(&self) -> EntrySort {
        self.sort.map(EntrySort::from).unwrap_or_default()
    }

    /// Translate the options of `list saved` and `list archived` into the core
    /// filter, for the folder that `--folder` names.
    fn item_filter(&self, scope: ItemScope, folder: Option<&Folder>) -> ItemFilter {
        ItemFilter {
            scope,
            folder: folder.map(Folder::id),
            limit: self.limit(),
            sort: self.sort(),
        }
    }

    /// Same as [`ListArgs::item_filter`], for `list unread`.
    fn unread_filter(&self, folder: Option<&Folder>) -> UnreadFilter {
        UnreadFilter {
            folder: folder.map(Folder::id),
            limit: self.limit(),
            sort: self.sort(),
        }
    }
}

/// Check the arguments without a database, so that a usage error is reported
/// before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for a blank `--folder`, `--limit 0`, or an option that
/// the chosen list does not have.
pub fn check(args: &ListArgs) -> Result<(), MetroError> {
    folder_flag::check(args.folder.as_deref())?;
    match args.scope {
        ListScope::Saved | ListScope::Archived | ListScope::Unread => args.limit().validate(),
        ListScope::Feeds => {
            for (option, is_given) in [
                ("--limit", args.limit.is_some()),
                ("--sort", args.sort.is_some()),
            ] {
                if is_given {
                    return Err(MetroError::Usage(format!(
                        "{option} cannot be used with `metro list feeds`, only with the \
                         other lists"
                    )));
                }
            }
            Ok(())
        }
    }
}

/// Run `metro list`, whose arguments passed [`check`].
///
/// # Errors
///
/// [`MetroError::NotFound`] for an unknown folder, [`MetroError::Usage`] for a
/// blank folder name or `--limit 0`, [`MetroError::Generic`] for database or
/// output failures.
pub fn run(args: &ListArgs, conn: &Connection, output: &mut Output<'_>) -> Result<(), MetroError> {
    let name = args.folder.as_deref();
    match args.scope {
        ListScope::Saved => list_items(args, ItemScope::Saved, conn, output),
        ListScope::Archived => list_items(args, ItemScope::Archived, conn, output),
        ListScope::Unread => {
            let folder = folder_flag::find(conn, name, FolderKind::Feeds)?;
            let filter = args.unread_filter(folder.as_ref());
            let entries = entries::list_unread_entries(conn, &filter)?;
            output.list(&entries, unread_columns)
        }
        ListScope::Feeds => feeds::list(conn, output, name),
    }
}

/// `list saved` and `list archived`.
fn list_items(
    args: &ListArgs,
    scope: ItemScope,
    conn: &Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let folder = folder_flag::find(conn, args.folder.as_deref(), FolderKind::Saved)?;
    let items = saved::list_items(conn, &args.item_filter(scope, folder.as_ref()))?;
    output.list(&items, item_columns)
}

/// Text columns of one saved item: `id  saved date  read-state  kind  folder
/// copy  title  url`.
fn item_columns(info: &SavedItemInfo) -> Vec<String> {
    let item = &info.item;
    vec![
        item.id.to_string(),
        output::format_timestamp(item.saved_at),
        output::read_state(item.is_read).to_string(),
        item.kind.to_string(),
        info.folder_name.clone(),
        if info.cached { "cached" } else { "-" }.to_string(),
        item.title.clone(),
        item.url.clone(),
    ]
}

/// Text columns of one entry in `list unread`: `id  published  feed title
/// title  url`.
fn unread_columns(unread: &UnreadEntry) -> Vec<String> {
    let entry = &unread.entry;
    vec![
        entry.id().to_string(),
        output::format_published(entry.published()),
        unread.feed_title.clone(),
        entry.title().to_string(),
        entry.url().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commands, command_line};

    fn parse(args: &[&str]) -> ListArgs {
        match command_line::try_parse(&[&["list"], args].concat())
            .unwrap()
            .command
        {
            Some(Commands::List(args)) => args,
            other => panic!("expected list, got {other:?}"),
        }
    }

    #[test]
    fn test_unread_options_map_to_filter() {
        let cases = [
            (&["unread"][..], EntryLimit::Unlimited, EntrySort::Date),
            (
                &["unread", "--limit", "10"][..],
                EntryLimit::AtMost(10),
                EntrySort::Date,
            ),
            (
                &["unread", "--sort", "date"][..],
                EntryLimit::Unlimited,
                EntrySort::Date,
            ),
            (
                &["unread", "--sort", "title", "--limit", "5"][..],
                EntryLimit::AtMost(5),
                EntrySort::Title,
            ),
        ];
        for (args, limit, sort) in cases {
            let expected = UnreadFilter {
                folder: None,
                limit,
                sort,
            };
            assert_eq!(parse(args).unread_filter(None), expected, "{args:?}");
        }
    }

    #[test]
    fn test_saved_is_the_default_scope() {
        for (args, scope) in [
            (&[][..], ListScope::Saved),
            (&["--folder", "Later"][..], ListScope::Saved),
            (&["saved"][..], ListScope::Saved),
            (&["archived"][..], ListScope::Archived),
        ] {
            assert_eq!(parse(args).scope, scope, "{args:?}");
        }
    }

    #[test]
    fn test_parse_usage_errors() {
        for args in [
            &["list", "read"][..],
            &["list", "unread", "--limit", "x"][..],
            &["list", "unread", "--sort", "feed"][..],
        ] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_check_refuses_the_options_of_another_list() {
        for (args, option) in [
            (&["feeds", "--limit", "5"][..], "--limit"),
            (&["feeds", "--sort", "title"][..], "--sort"),
            // Given with its default value, it is still another list's option.
            (&["feeds", "--sort", "date"][..], "--sort"),
        ] {
            let err = check(&parse(args)).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
            assert!(err.to_string().contains(option), "{args:?}: {err}");
        }
        for args in [
            &["feeds", "--folder", "Tech"][..],
            &[
                "unread", "--folder", "Tech", "--limit", "5", "--sort", "title",
            ][..],
            &["--folder", "Later", "--limit", "5", "--sort", "title"][..],
            &["archived", "--limit", "5", "--sort", "date"][..],
        ] {
            assert!(check(&parse(args)).is_ok(), "{args:?}");
        }
    }

    #[test]
    fn test_check_refuses_a_limit_of_0_and_a_blank_folder() {
        for args in [
            ["saved", "--limit", "0"],
            ["archived", "--limit", "0"],
            ["unread", "--limit", "0"],
            ["saved", "--folder", " "],
            ["archived", "--folder", " "],
            ["unread", "--folder", " "],
            ["feeds", "--folder", " "],
        ] {
            let err = check(&parse(&args)).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{
        models::{EntryId, FeedId, FolderId},
        store::{
            entries::{EntrySelection, ReadState},
            feeds as feed_store, folders,
        },
        test_utils,
    };
    use rusqlite::params;
    use serde_json::{Value, json};

    use super::*;
    use crate::{Commands, command_line, output::OutputFormat};

    fn add_feed(conn: &mut Connection, title: &str, folder: Option<FolderId>) -> FeedId {
        let url = format!("https://{title}.example.com/feed");
        feed_store::add_feed(conn, &url, Some(title), folder)
            .unwrap()
            .id
    }

    fn insert(conn: &Connection, feed: FeedId, title: &str, published: Option<u64>) {
        conn.execute(
            "INSERT INTO entries (feed_id, guid, url, title, published) \
             VALUES (?1, ?2, 'https://example.com/' || ?2, ?2, ?3)",
            params![feed.inner(), title, published],
        )
        .unwrap();
    }

    /// Feed "tech" of the folder "Tech" with the unread entries e1 and e3, and
    /// feed "news" of the default folder with the unread entry e2 and the read
    /// entry e4. The newer an entry, the higher its number.
    fn conn_with_entries() -> Connection {
        let mut conn = test_utils::test_conn();
        let folder = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let tech = add_feed(&mut conn, "tech", Some(folder));
        let news = add_feed(&mut conn, "news", None);
        for (feed, title, published) in [
            (tech, "banana", 1),
            (news, "Zebra", 2),
            (tech, "Apple", 3),
            (news, "read", 4),
        ] {
            insert(&conn, feed, title, Some(published));
        }
        let read = [EntryId::new(4)];
        entries::mark(&mut conn, EntrySelection::Ids(&read), ReadState::Read).unwrap();
        conn
    }

    /// Run `metro <args>`, a `list` command, and return (rendered stdout,
    /// result).
    fn exec(
        conn: &Connection,
        format: OutputFormat,
        args: &[&str],
    ) -> (String, Result<(), MetroError>) {
        let cli = command_line::try_parse(&[&["list"], args].concat()).unwrap();
        let Some(Commands::List(args)) = cli.command else {
            panic!("expected list, got {cli:?}");
        };
        output::capture(format, |output| run(&args, conn, output))
    }

    /// First column of the rows that `metro list <args>` prints.
    fn ids(conn: &Connection, args: &[&str]) -> Vec<String> {
        let (out, result) = exec(conn, OutputFormat::Tabular, args);
        result.unwrap();
        out.lines()
            .map(|line| line.split('\t').next().unwrap().to_string())
            .collect()
    }

    #[test]
    fn test_unread_lists_the_entries_of_all_feeds_newest_first() {
        let conn = conn_with_entries();
        let (out, result) = exec(&conn, OutputFormat::Tabular, &["unread"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            out,
            "e3\t1970-01-01T00:00:03Z\ttech\tApple\thttps://example.com/Apple\n\
             e2\t1970-01-01T00:00:02Z\tnews\tZebra\thttps://example.com/Zebra\n\
             e1\t1970-01-01T00:00:01Z\ttech\tbanana\thttps://example.com/banana\n"
        );
        // Listing marks nothing: the same entries are listed again.
        assert_eq!(exec(&conn, OutputFormat::Tabular, &["unread"]).0, out);
    }

    #[test]
    fn test_unread_entry_without_a_date() {
        let mut conn = test_utils::test_conn();
        let feed = add_feed(&mut conn, "tech", None);
        insert(&conn, feed, "T", None);
        let (out, result) = exec(&conn, OutputFormat::Human, &["unread"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "e1  -  tech  T  https://example.com/T\n");
    }

    #[test]
    fn test_unread_folder_limit_and_sort() {
        let conn = conn_with_entries();
        for (options, expected) in [
            (&["--folder", "tech"][..], &["e3", "e1"][..]),
            (&["--limit", "2"][..], &["e3", "e2"][..]),
            (&["--sort", "date"][..], &["e3", "e2", "e1"][..]),
            (&["--sort", "title"][..], &["e3", "e1", "e2"][..]),
            // The limit keeps the newest entries, not the first titles.
            (&["--sort", "title", "--limit", "2"][..], &["e3", "e2"][..]),
        ] {
            let args = [&["unread"], options].concat();
            assert_eq!(ids(&conn, &args), expected, "{args:?}");
        }
    }

    #[test]
    fn test_unread_lists_every_entry_without_a_limit() {
        let mut conn = test_utils::test_conn();
        let feed = add_feed(&mut conn, "tech", None);
        for n in 1..=30 {
            insert(&conn, feed, &format!("Entry {n}"), Some(n));
        }
        let all = ids(&conn, &["unread"]);
        assert_eq!(all.len(), 30);
        assert_eq!(all[0], "e30");
        assert_eq!(ids(&conn, &["unread", "--limit", "10"]), all[..10]);
    }

    /// Each line is the object of `metro view --json` with one more field.
    #[test]
    fn test_unread_json_is_the_view_object_with_the_feed_title() {
        let conn = conn_with_entries();
        let (out, result) = exec(&conn, OutputFormat::Json, &["unread"]);
        assert!(result.is_ok(), "{result:?}");
        let lines: Vec<Value> = out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3, "{out}");
        for (line, (id, feed_title)) in lines.iter().zip([(3, "tech"), (2, "news"), (1, "tech")]) {
            let entry = entries::get_entry(&conn, EntryId::new(id)).unwrap();
            let mut expected = serde_json::to_value(&entry).unwrap();
            expected["feed_title"] = json!(feed_title);
            assert_eq!(*line, expected);
        }
    }

    /// Items of the saved folders "Later" and "Saved", in the order in which
    /// they were saved: s1 "banana" (read, with a copy) and s2 "Zebra" in
    /// "Later", s3 "Éclair", s4 "apple" (a video) and s5 "Old" (archived) in
    /// "Saved".
    fn conn_with_items() -> Connection {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        folders::create_folder(&mut conn, "Saved", FolderKind::Saved).unwrap();
        conn.execute_batch(
            "INSERT INTO saved_items \
                 (url_key, url, title, kind, folder_id, is_read, is_archived, saved_at) \
             VALUES \
                 ('1', 'https://example.com/1', 'banana', 'article', 1, 1, 0, 1), \
                 ('2', 'https://example.com/2', 'Zebra', 'article', 1, 0, 0, 2), \
                 ('3', 'https://example.com/3', 'Éclair', 'article', 2, 0, 0, 3), \
                 ('4', 'https://example.com/4', 'apple', 'video', 2, 0, 0, 4), \
                 ('5', 'https://example.com/5', 'Old', 'article', 2, 0, 1, 5); \
             INSERT INTO saved_content (saved_item_id, html, fetched_at) \
             VALUES (1, '<p>Text</p>', 1)",
        )
        .unwrap();
        conn
    }

    #[test]
    fn test_saved_items_are_the_default_list() {
        let conn = conn_with_items();
        let expected = "\
            s4\t1970-01-01T00:00:04Z\tunread\tvideo\tSaved\t-\tapple\thttps://example.com/4\n\
            s3\t1970-01-01T00:00:03Z\tunread\tarticle\tSaved\t-\tÉclair\thttps://example.com/3\n\
            s2\t1970-01-01T00:00:02Z\tunread\tarticle\tLater\t-\tZebra\thttps://example.com/2\n\
            s1\t1970-01-01T00:00:01Z\tread\tarticle\tLater\tcached\tbanana\thttps://example.com/1\n";
        for args in [&[][..], &["saved"][..]] {
            let (out, result) = exec(&conn, OutputFormat::Tabular, args);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(out, expected, "{args:?}");
        }
    }

    #[test]
    fn test_saved_scope_folder_limit_and_sort() {
        let conn = conn_with_items();
        for (args, expected) in [
            (&["archived"][..], &["s5"][..]),
            (&["--folder", "later"][..], &["s2", "s1"][..]),
            (&["archived", "--folder", "Saved"][..], &["s5"][..]),
            (&["archived", "--folder", "Later"][..], &[][..]),
            (&["--limit", "3"][..], &["s4", "s3", "s2"][..]),
            (&["--sort", "date"][..], &["s4", "s3", "s2", "s1"][..]),
            // Without casing nor accents.
            (&["--sort", "title"][..], &["s4", "s1", "s3", "s2"][..]),
            // The limit keeps the items saved last, not the first titles.
            (
                &["--sort", "title", "--limit", "3"][..],
                &["s4", "s3", "s2"][..],
            ),
        ] {
            assert_eq!(ids(&conn, args), expected, "{args:?}");
        }
    }

    #[test]
    fn test_saved_json_is_the_item_with_its_folder_and_copy() {
        let conn = conn_with_items();
        for (args, expected) in [
            (
                &["archived"][..],
                json!({
                    "id": "s5", "url": "https://example.com/5", "title": "Old",
                    "kind": "article", "folder_id": "fo2", "is_read": false,
                    "is_archived": true, "saved_at": 5, "source_entry_id": null,
                    "folder_name": "Saved", "cached": false,
                }),
            ),
            (
                &["--folder", "Later", "--sort", "title", "--limit", "2"][..],
                json!({
                    "id": "s1", "url": "https://example.com/1", "title": "banana",
                    "kind": "article", "folder_id": "fo1", "is_read": true,
                    "is_archived": false, "saved_at": 1, "source_entry_id": null,
                    "folder_name": "Later", "cached": true,
                }),
            ),
        ] {
            let (out, result) = exec(&conn, OutputFormat::Json, args);
            assert!(result.is_ok(), "{result:?}");
            let first: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
            assert_eq!(first, expected, "{args:?}");
        }
    }

    #[test]
    fn test_unknown_folder_exits_3() {
        let mut conn = conn_with_entries();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        for args in [
            ["unread", "--folder", "Missing"],
            // A folder of saved items is not a feed folder.
            ["unread", "--folder", "Later"],
            ["feeds", "--folder", "Missing"],
            ["saved", "--folder", "Missing"],
            ["archived", "--folder", "Missing"],
            // And the other way round.
            ["saved", "--folder", "Tech"],
            ["archived", "--folder", "Tech"],
        ] {
            let (out, result) = exec(&conn, OutputFormat::Human, &args);
            let err = result.unwrap_err();
            assert_eq!(err.exit_code(), 3, "{args:?}: {err}");
            assert_eq!(out, "", "{args:?}");
        }
    }

    #[test]
    fn test_feeds_prints_the_same_as_feeds_list() {
        let mut conn = conn_with_entries();
        for format in [
            OutputFormat::Human,
            OutputFormat::Tabular,
            OutputFormat::Json,
        ] {
            for options in [&[][..], &["--folder", "Tech"][..]] {
                let (list, result) = exec(&conn, format, &[&["feeds"], options].concat());
                assert!(result.is_ok(), "{result:?}");

                let cli = command_line::try_parse(&[&["feeds", "list"], options].concat()).unwrap();
                let Some(Commands::Feeds(args)) = cli.command else {
                    panic!("expected feeds, got {cli:?}");
                };
                let (feeds_list, result) =
                    output::capture(format, |output| feeds::run(&args, &mut conn, output));
                assert!(result.is_ok(), "{result:?}");

                assert!(list.contains("tech.example.com"), "{list}");
                assert_eq!(list, feeds_list, "{format:?} {options:?}");
            }
        }
    }
}
