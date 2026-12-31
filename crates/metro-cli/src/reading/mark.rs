//! `metro mark` command.
//!
//! ```text
//! metro mark <read|unread> <e-id|s-id>...
//! metro mark <read|unread> --feed <f-id>
//! metro mark <read|unread> --folder <name> [--kind feeds|saved]
//! metro mark <read|unread> --all
//! ```
//!
//! Marks entries and saved items read or unread with
//! `metro_core::store::{entries, saved}`, all or nothing. Entries and items can
//! be given together. Exactly one way of choosing what to mark must be given:
//! an implicit "everything" would be too easy to trigger by mistake, and two
//! ways at once have no obvious meaning. `clap` enforces it, so the error shows
//! the usage of the command.
//!
//! - `--folder` is looked up among the feed folders and the saved folders. With
//!   a feed folder, it marks the entries of its feeds, and with a saved folder
//!   its items, archived ones included. When there is one of each, nothing is
//!   marked and the error suggests `--kind`.
//! - `--kind` restricts that lookup, so it means nothing without `--folder`.
//!   [`check_mark`] refuses it then, since `clap` would not say a word when
//!   something else is chosen: it does not require an option that conflicts
//!   with what was given.
//! - `--all` covers the entries of every feed, and no saved item.
//!
//! # Output
//!
//! One status line, such as `Marked 2 entries read`. With `--json`, it is the
//! object `{"state":"read","changed":2}`. Both count what changed, not what
//! already had the wanted state.
//!
//! # Exit codes
//!
//! | Situation                                                       | Exit |
//! |-----------------------------------------------------------------|------|
//! | marked (also: everything already had the state)                 | 0    |
//! | no way of choosing what to mark, or two; blank `--folder`       | 2    |
//! | `--kind` without `--folder`                                     | 2    |
//! | a feed folder and a saved folder both have the name             | 2    |
//! | unknown entry, item, feed or folder (nothing changes)           | 3    |

use clap::{Args, ValueEnum};
use metro_core::{
    MetroError,
    models::{EntryId, FeedId, FolderKind, SavedItemId},
    store::{
        entries::{self, EntrySelection, ReadState},
        folders,
        saved::{self, ItemSelection},
    },
};
use rusqlite::Connection;
use serde::Serialize;

use super::id::ReadingId;
use crate::{
    folder_flag,
    folders::KindArg,
    output::{self, Output},
};

/// Arguments of `metro mark`.
// The usage that clap generates puts the required group before the state, an
// order that it then refuses.
#[derive(Debug, Args)]
#[command(override_usage = "metro mark [OPTIONS] <STATE> \
                            <ID...|--feed <FEED_ID>|--folder <NAME>|--all>")]
pub struct MarkArgs {
    /// State to give to the entries or saved items
    #[arg(value_enum)]
    pub state: StateArg,
    /// What to mark.
    #[command(flatten)]
    pub selection: SelectionArgs,
    /// Kind of the folder of --folder, when a feed folder and a saved folder
    /// have the same name
    #[arg(long, value_enum)]
    pub kind: Option<KindArg>,
}

/// What `metro mark` changes: `clap` accepts exactly one of the fields.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct SelectionArgs {
    /// Entries (e.g. e4031) and saved items (e.g. s88) to mark
    #[arg(value_name = "ENTRY_ID|ITEM_ID")]
    pub ids: Vec<ReadingId>,
    /// Mark every entry of this feed (e.g. f12)
    #[arg(long, value_name = "FEED_ID")]
    pub feed: Option<FeedId>,
    /// Mark every entry of the feeds in this feed folder, or every item of this
    /// saved folder, archived ones included
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// Mark every entry of every feed, but no saved item
    #[arg(long)]
    pub all: bool,
}

/// CLI spelling of [`ReadState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StateArg {
    /// Already read
    Read,
    /// Not read yet
    Unread,
}

impl From<StateArg> for ReadState {
    fn from(state: StateArg) -> Self {
        match state {
            StateArg::Read => ReadState::Read,
            StateArg::Unread => ReadState::Unread,
        }
    }
}

/// JSON object printed by `metro mark`.
#[derive(Debug, Serialize)]
struct MarkRecord {
    /// The state that was given: `read` or `unread`.
    state: &'static str,
    /// Number of entries and saved items that were in the other state.
    changed: usize,
}

/// Check the arguments of `metro mark` with the rules of the core that need no
/// database, so that a usage error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for a blank `--folder`, or `--kind` without it.
pub fn check_mark(args: &MarkArgs) -> Result<(), MetroError> {
    if args.kind.is_some() && args.selection.folder.is_none() {
        return Err(MetroError::Usage(
            "--kind can only be used with --folder".to_string(),
        ));
    }
    folder_flag::check(args.selection.folder.as_deref())
}

/// Run `metro mark`, whose arguments passed [`check_mark`].
///
/// # Errors
///
/// Nothing changes when something cannot be marked: [`MetroError::NotFound`]
/// for an unknown entry, item, feed or folder, [`MetroError::Usage`] for a
/// folder name that is blank or used by both kinds, [`MetroError::Generic`] for
/// database failures. [`MetroError::Generic`] is also returned if the result
/// cannot be written.
pub fn run_mark(
    args: &MarkArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let SelectionArgs {
        ids,
        feed,
        folder,
        all,
    } = &args.selection;
    let state = args.state.into();
    let (changed, marked) = if let Some(name) = folder {
        let folder = match args.kind {
            Some(kind) => folders::find_folder(conn, name, kind.into())?,
            None => folder_flag::find_of_any_kind(conn, name)?,
        };
        match folder.kind() {
            FolderKind::Feeds => {
                let selection = EntrySelection::Folder(folder.id());
                (entries::mark(conn, selection, state)?, Marked::Entries)
            }
            FolderKind::Saved => {
                let selection = ItemSelection::Folder(folder.id());
                (saved::mark(conn, selection, state)?, Marked::Items)
            }
        }
    } else if let Some(feed) = feed {
        let selection = EntrySelection::Feed(*feed);
        (entries::mark(conn, selection, state)?, Marked::Entries)
    } else if *all {
        let selection = EntrySelection::All;
        (entries::mark(conn, selection, state)?, Marked::Entries)
    } else {
        let (entry_ids, item_ids) = split_by_kind(ids);
        let marked = match (entry_ids.is_empty(), item_ids.is_empty()) {
            (_, true) => Marked::Entries,
            (true, false) => Marked::Items,
            (false, false) => Marked::Both,
        };
        let changed = saved::mark_entries_and_items(conn, &entry_ids, &item_ids, state)?;
        (changed, marked)
    };

    let state = output::read_state(args.state == StateArg::Read);
    let message = format!("Marked {changed} {} {state}", marked.noun(changed));
    output.outcome(&MarkRecord { state, changed }, &message)
}

/// What a command was asked to mark, for its status line.
#[derive(Debug, Clone, Copy)]
enum Marked {
    Entries,
    Items,
    Both,
}

impl Marked {
    /// The noun that follows the number of changes. With both kinds, the core
    /// gives one total.
    fn noun(self, changed: usize) -> &'static str {
        match self {
            Marked::Entries => output::plural(changed, "entry", "entries"),
            Marked::Items => output::plural(changed, "saved item", "saved items"),
            Marked::Both => {
                output::plural(changed, "entry or saved item", "entries and saved items")
            }
        }
    }
}

/// The entries and the saved items among `ids`, each in argument order.
fn split_by_kind(ids: &[ReadingId]) -> (Vec<EntryId>, Vec<SavedItemId>) {
    let (mut entry_ids, mut item_ids) = (Vec::new(), Vec::new());
    for id in ids {
        match id {
            ReadingId::Entry(id) => entry_ids.push(*id),
            ReadingId::Item(id) => item_ids.push(*id),
        }
    }
    (entry_ids, item_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commands, command_line};

    fn parse(args: &[&str]) -> MarkArgs {
        match command_line::try_parse(&[&["mark"], args].concat())
            .unwrap()
            .command
        {
            Some(Commands::Mark(args)) => args,
            other => panic!("expected mark, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_state_and_ids() {
        let args = parse(&["read", "e12", "s13"]);
        assert_eq!(args.state, StateArg::Read);
        assert_eq!(
            args.selection.ids,
            [
                ReadingId::Entry(EntryId::new(12)),
                ReadingId::Item(SavedItemId::new(13))
            ]
        );

        assert_eq!(parse(&["unread", "e12"]).state, StateArg::Unread);
    }

    #[test]
    fn test_exactly_one_selection_is_required() {
        for selection in [
            &["e12"][..],
            &["e12", "e13"][..],
            &["--feed", "f1"][..],
            &["--folder", "Tech"][..],
            &["--all"][..],
        ] {
            parse(&[&["read"], selection].concat());
        }
        for selection in [
            &[][..],
            &["e12", "--all"][..],
            &["e12", "--feed", "f1"][..],
            &["e12", "--folder", "Tech"][..],
            &["--feed", "f1", "--folder", "Tech"][..],
            &["--feed", "f1", "--all"][..],
            &["--folder", "Tech", "--all"][..],
        ] {
            let args = [&["mark", "read"], selection].concat();
            assert_eq!(command_line::parse_error_code(&args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_usage_shows_the_state_first() {
        let help = command_line::try_parse(&["mark", "--help"])
            .unwrap_err()
            .to_string();
        let usage = "Usage: metro mark [OPTIONS] <STATE> \
                     <ID...|--feed <FEED_ID>|--folder <NAME>|--all>\n";
        assert!(help.contains(usage), "{help}");
    }

    #[test]
    fn test_kind_needs_a_folder() {
        for selection in [&["e12"][..], &["s3"], &["--feed", "f1"], &["--all"]] {
            let args = [&["read"], selection, &["--kind", "saved"]].concat();
            let error = check_mark(&parse(&args)).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{args:?}: {error}");
            assert!(error.to_string().contains("--folder"), "{error}");
        }
        for args in [
            &["read", "--folder", "Tech", "--kind", "feeds"][..],
            &["read", "--folder", "Tech"][..],
            &["read", "--all"][..],
        ] {
            assert!(check_mark(&parse(args)).is_ok(), "{args:?}");
        }
        // Alone, it chooses nothing.
        let args = ["mark", "read", "--kind", "saved"];
        assert_eq!(command_line::parse_error_code(&args), 2);
    }

    #[test]
    fn test_parse_usage_errors() {
        for args in [
            &["mark"][..],
            &["mark", "e12"][..],
            &["mark", "seen", "e12"][..],
            &["mark", "read", "12"][..],
            &["mark", "read", "f12"][..],
            &["mark", "read", "--feed", "e12"][..],
        ] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{store::feeds, test_utils};
    use rusqlite::params;
    use serde_json::{Value, json};

    use super::*;
    use crate::{Commands, command_line, output::OutputFormat};

    /// Two unread entries in feed f1 of the folder "Tech" (e1, e2), and one in
    /// feed f2 of the default folder (e3).
    fn conn_with_entries() -> Connection {
        let mut conn = test_utils::test_conn();
        let tech = folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        for (url, folder, guids) in [
            ("https://a.example.com/feed", Some(tech), &["1", "2"][..]),
            ("https://b.example.com/feed", None, &["3"][..]),
        ] {
            let feed = feeds::add_feed(&mut conn, url, None, folder).unwrap().id;
            for guid in guids {
                conn.execute(
                    "INSERT INTO entries (feed_id, guid, url, title) VALUES (?1, ?2, 'u', 'T')",
                    params![feed.inner(), guid],
                )
                .unwrap();
            }
        }
        conn
    }

    /// Run `metro mark <args>` and return (rendered stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        args: &[&str],
    ) -> (String, Result<(), MetroError>) {
        let cli = command_line::try_parse(&[&["mark"], args].concat()).unwrap();
        let Some(Commands::Mark(args)) = cli.command else {
            panic!("expected mark, got {cli:?}");
        };
        output::capture(format, |output| run_mark(&args, conn, output))
    }

    /// [`conn_with_entries`], with the items s1 and s2 (archived) in the saved
    /// folder "Later", and s3 in the saved folder "tech". All are unread.
    fn conn_with_items() -> Connection {
        let mut conn = conn_with_entries();
        let later = folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        let tech = folders::create_folder(&mut conn, "tech", FolderKind::Saved).unwrap();
        for (folder, is_archived) in [(later, false), (later, true), (tech, false)] {
            test_utils::insert_saved_item(&conn, folder, is_archived);
        }
        conn
    }

    /// The read state of s1, s2 and s3.
    fn item_states(conn: &Connection) -> [bool; 3] {
        [1, 2, 3].map(|id| {
            saved::get_item(conn, SavedItemId::new(id))
                .unwrap()
                .item
                .is_read
        })
    }

    #[test]
    fn test_items_are_marked_by_id_and_by_folder() {
        for (selection, message, entries, items) in [
            (
                &["s1", "s3"][..],
                "Marked 2 saved items read\n",
                [false; 3],
                [true, false, true],
            ),
            (
                &["s1", "e3"][..],
                "Marked 2 entries and saved items read\n",
                [false, false, true],
                [true, false, false],
            ),
            // Archived items too.
            (
                &["--folder", "later"][..],
                "Marked 2 saved items read\n",
                [false; 3],
                [true, true, false],
            ),
            (
                &["--folder", "Tech", "--kind", "saved"][..],
                "Marked 1 saved item read\n",
                [false; 3],
                [false, false, true],
            ),
            (
                &["--folder", "Tech", "--kind", "feeds"][..],
                "Marked 2 entries read\n",
                [true, true, false],
                [false; 3],
            ),
            (
                &["--all"][..],
                "Marked 3 entries read\n",
                [true; 3],
                [false; 3],
            ),
        ] {
            let mut conn = conn_with_items();
            let args = [&["read"], selection].concat();
            let (out, result) = exec(&mut conn, OutputFormat::Human, &args);
            assert!(result.is_ok(), "{args:?}: {result:?}");
            assert_eq!(out, message, "{args:?}");
            assert_eq!(states(&conn), entries, "{args:?}");
            assert_eq!(item_states(&conn), items, "{args:?}");
        }
    }

    #[test]
    fn test_one_change_among_both_kinds() {
        let mut conn = conn_with_items();
        exec(&mut conn, OutputFormat::Human, &["read", "s1"])
            .1
            .unwrap();
        let args = ["read", "s1", "e1"];
        let (out, result) = exec(&mut conn, OutputFormat::Human, &args);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "Marked 1 entry or saved item read\n");
    }

    #[test]
    fn test_refused_selections_change_neither_kind() {
        for (selection, code, message) in [
            (&["e1", "s1", "s999"][..], 3, "s999"),
            (&["s1", "e1", "e999"][..], 3, "e999"),
            // Both a feed folder and a saved folder.
            (&["--folder", "TECH"][..], 2, "--kind"),
            (&["--folder", "Ghost"][..], 3, "Ghost"),
            (&["--folder", "Later", "--kind", "feeds"][..], 3, "Later"),
        ] {
            let mut conn = conn_with_items();
            let args = [&["read"], selection].concat();
            let (out, result) = exec(&mut conn, OutputFormat::Human, &args);
            let error = result.unwrap_err();
            assert_eq!(error.exit_code(), code, "{args:?}: {error}");
            assert!(error.to_string().contains(message), "{args:?}: {error}");
            assert_eq!(out, "", "{args:?}");
            assert_eq!(states(&conn), [false; 3], "{args:?}");
            assert_eq!(item_states(&conn), [false; 3], "{args:?}");
        }
    }

    /// The read state of e1, e2 and e3.
    fn states(conn: &Connection) -> [bool; 3] {
        [1, 2, 3].map(|id| {
            entries::get_entry(conn, EntryId::new(id))
                .unwrap()
                .is_read()
        })
    }

    #[test]
    fn test_each_selection_marks_its_entries_only() {
        for (selection, message, expected) in [
            (
                &["e1", "e3"][..],
                "Marked 2 entries read\n",
                [true, false, true],
            ),
            (
                &["--feed", "f2"][..],
                "Marked 1 entry read\n",
                [false, false, true],
            ),
            (
                &["--folder", "tech"][..],
                "Marked 2 entries read\n",
                [true, true, false],
            ),
            (
                &["--all"][..],
                "Marked 3 entries read\n",
                [true, true, true],
            ),
        ] {
            let mut conn = conn_with_entries();
            let args = [&["read"], selection].concat();
            let (out, result) = exec(&mut conn, OutputFormat::Human, &args);
            assert!(result.is_ok(), "{args:?}: {result:?}");
            assert_eq!(out, message, "{args:?}");
            assert_eq!(states(&conn), expected, "{args:?}");
        }
    }

    #[test]
    fn test_unread_and_entries_that_already_have_the_state() {
        let mut conn = conn_with_entries();
        exec(&mut conn, OutputFormat::Human, &["read", "e1", "e2"])
            .1
            .unwrap();

        let (out, result) = exec(&mut conn, OutputFormat::Tabular, &["unread", "e2", "e3"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "Marked 1 entry unread\n");
        assert_eq!(states(&conn), [true, false, false]);

        let (out, result) = exec(&mut conn, OutputFormat::Tabular, &["unread", "e2"]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "Marked 0 entries unread\n");
    }

    #[test]
    fn test_json_object_holds_the_state_and_the_changes() {
        let mut conn = conn_with_entries();
        for (args, expected) in [
            (["read", "--all"], json!({"state": "read", "changed": 3})),
            (["unread", "e1"], json!({"state": "unread", "changed": 1})),
        ] {
            let (out, result) = exec(&mut conn, OutputFormat::Json, &args);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(out.lines().count(), 1, "{out}");
            let value: Value = serde_json::from_str(out.trim_end()).unwrap();
            assert_eq!(value, expected);
        }
    }

    #[test]
    fn test_unknown_selections_exit_3_and_change_nothing() {
        let mut conn = conn_with_entries();
        for (selection, name) in [
            (&["e1", "e999"][..], "e999"),
            (&["--feed", "f9"][..], "f9"),
            (&["--folder", "Ghost"][..], "Ghost"),
        ] {
            let args = [&["read"], selection].concat();
            let (out, result) = exec(&mut conn, OutputFormat::Human, &args);
            let err = result.unwrap_err();
            assert_eq!(err.exit_code(), 3, "{args:?}: {err}");
            assert!(err.to_string().contains(name), "{args:?}: {err}");
            assert_eq!(out, "", "{args:?}");
            assert_eq!(states(&conn), [false; 3], "{args:?}");
        }
    }
}
