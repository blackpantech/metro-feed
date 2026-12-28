//! `metro list` command.
//!
//! ```text
//! metro list unread [--folder <name>] [--limit <n>] [--sort date|title]
//! metro list feeds  [--folder <name>]
//! ```
//!
//! What to list is an argument with a fixed set of values ([`ListScope`]) and
//! not a subcommand, so that it can get a default value once there is a list
//! worth one. The options are therefore declared once for every list, and
//! [`check`] refuses those that the chosen list does not have.
//!
//! `--folder` is resolved in the **feed** folder namespace; an unknown folder
//! is not found (exit 3).
//!
//! # `list unread`
//!
//! The unread entries of every feed, or of one feed folder, from
//! `metro_core::store::entries::list_unread_entries`. Every entry is listed
//! unless `--limit <n>` keeps the `n` newest. `--sort title` only orders the
//! entries that are kept. Listing never marks entries read.
//!
//! Output: one entry per line, `id  published  feed title  title  url`
//! (published as in `metro view`). With `--json`: NDJSON, one object per line,
//! which is the one of `metro view --json` plus `feed_title`. Titles and URLs
//! come from remote feeds and are sanitized by the shared [`Output`].
//!
//! # `list feeds`
//!
//! An alias of `metro feeds list`: the same function prints both.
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
    models::Folder,
    store::entries::{self, EntrySort, UnreadEntry, UnreadFilter},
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
    #[arg(value_enum)]
    pub scope: ListScope,
    /// Only list what is in this feed folder
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// List only the N newest unread entries [default: no limit]
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Order of the unread entries [default: date]
    // Optional rather than defaulted, so that `check` can tell whether it was
    // given to a list that has no such option.
    #[arg(long, value_enum)]
    pub sort: Option<SortArg>,
}

/// What `metro list` can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ListScope {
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
    /// Translate the options of `list unread` into the core filter, for the
    /// folder that `--folder` names.
    fn unread_filter(&self, folder: Option<&Folder>) -> UnreadFilter {
        UnreadFilter {
            folder: folder.map(Folder::id),
            limit: self.limit.into(),
            sort: self.sort.map(EntrySort::from).unwrap_or_default(),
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
        ListScope::Unread => args.unread_filter(None).limit.validate(),
        ListScope::Feeds => {
            for (option, is_given) in [
                ("--limit", args.limit.is_some()),
                ("--sort", args.sort.is_some()),
            ] {
                if is_given {
                    return Err(MetroError::Usage(format!(
                        "{option} cannot be used with `metro list feeds`, only with \
                         `metro list unread`"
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
    match args.scope {
        ListScope::Unread => {
            let folder = folder_flag::find(conn, args.folder.as_deref())?;
            let filter = args.unread_filter(folder.as_ref());
            let entries = entries::list_unread_entries(conn, &filter)?;
            output.list(&entries, unread_columns)
        }
        ListScope::Feeds => feeds::list(conn, output, args.folder.as_deref()),
    }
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
    use metro_core::store::entries::EntryLimit;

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
    fn test_parse_usage_errors() {
        for args in [
            &["list"][..],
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
        ] {
            assert!(check(&parse(args)).is_ok(), "{args:?}");
        }
    }

    #[test]
    fn test_check_refuses_a_limit_of_0_and_a_blank_folder() {
        for args in [
            ["unread", "--limit", "0"],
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
        models::{EntryId, FeedId, FolderId, FolderKind},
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

    #[test]
    fn test_unknown_folder_exits_3() {
        let mut conn = conn_with_entries();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        for args in [
            ["unread", "--folder", "Missing"],
            // A folder of saved items is not a feed folder.
            ["unread", "--folder", "Later"],
            ["feeds", "--folder", "Missing"],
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
