//! `metro mark` command.
//!
//! ```text
//! metro mark <read|unread> <e-id>...
//! metro mark <read|unread> --feed <f-id>
//! metro mark <read|unread> --folder <name>
//! metro mark <read|unread> --all
//! ```
//!
//! Marks entries read or unread with `metro_core::store::entries::mark`, all or
//! nothing. Exactly one way of choosing the entries must be given: an implicit
//! "everything" would be too easy to trigger by mistake, and two ways at once
//! have no obvious meaning. `clap` enforces it, so the error shows the usage of
//! the command.
//!
//! `--folder` is resolved in the **feed** folder namespace, and `--all` covers
//! the entries of every feed.
//!
//! # Output
//!
//! One status line, such as `Marked 2 entries read`. With `--json`, it is the
//! object `{"state":"read","changed":2}`. Both count the entries whose state
//! changed, not those that already had the wanted state.
//!
//! # Exit codes
//!
//! | Situation                                                       | Exit |
//! |-----------------------------------------------------------------|------|
//! | marked (also: every entry already had the state)                | 0    |
//! | no way of choosing the entries, or two; blank `--folder`        | 2    |
//! | unknown entry, feed or folder (nothing changes)                 | 3    |

use clap::{Args, ValueEnum};
use metro_core::{
    MetroError,
    models::{EntryId, FeedId},
    store::entries::{self, EntrySelection, ReadState},
};
use rusqlite::Connection;
use serde::Serialize;

use crate::{
    folder_flag,
    output::{self, Output},
};

/// Arguments of `metro mark`.
// The usage that clap generates puts the required group before the state, an
// order that it then refuses.
#[derive(Debug, Args)]
#[command(override_usage = "metro mark [OPTIONS] <STATE> \
                            <ENTRY_ID...|--feed <FEED_ID>|--folder <NAME>|--all>")]
pub struct MarkArgs {
    /// State to give to the entries
    #[arg(value_enum)]
    pub state: StateArg,
    /// The entries to mark.
    #[command(flatten)]
    pub selection: SelectionArgs,
}

/// The entries `metro mark` changes: `clap` accepts exactly one of the fields.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct SelectionArgs {
    /// Entries to mark (e.g. e4031)
    #[arg(value_name = "ENTRY_ID")]
    pub ids: Vec<EntryId>,
    /// Mark every entry of this feed (e.g. f12)
    #[arg(long, value_name = "FEED_ID")]
    pub feed: Option<FeedId>,
    /// Mark every entry of the feeds in this feed folder
    #[arg(long, value_name = "NAME")]
    pub folder: Option<String>,
    /// Mark every entry of every feed
    #[arg(long)]
    pub all: bool,
}

/// CLI spelling of [`ReadState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StateArg {
    /// The entries have been read
    Read,
    /// The entries have not been read
    Unread,
}

impl StateArg {
    /// The state as the user types it, which is also how results show it.
    fn as_str(self) -> &'static str {
        match self {
            StateArg::Read => "read",
            StateArg::Unread => "unread",
        }
    }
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
    /// The state given to the entries: `read` or `unread`.
    state: &'static str,
    /// Number of entries that were in the other state.
    changed: usize,
}

/// Check the arguments of `metro mark` with the rules of the core that need no
/// database, so that a usage error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for a blank `--folder`.
pub fn check_mark(args: &MarkArgs) -> Result<(), MetroError> {
    folder_flag::check(args.selection.folder.as_deref())
}

/// Run `metro mark`.
///
/// # Errors
///
/// Nothing changes when the entries cannot be marked:
/// [`MetroError::NotFound`] for an unknown entry, feed or folder,
/// [`MetroError::Usage`] for a blank folder name, [`MetroError::Generic`] for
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
    let folder = folder_flag::find(conn, folder.as_deref())?;
    let selection = if let Some(folder) = &folder {
        EntrySelection::Folder(folder.id())
    } else if let Some(feed) = feed {
        EntrySelection::Feed(*feed)
    } else if *all {
        EntrySelection::All
    } else {
        EntrySelection::Ids(ids)
    };

    let changed = entries::mark(conn, selection, args.state.into())?;
    let state = args.state.as_str();
    let message = format!(
        "Marked {changed} {} {state}",
        output::plural(changed, "entry", "entries")
    );
    output.outcome(&MarkRecord { state, changed }, &message)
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
        let args = parse(&["read", "e12", "e13"]);
        assert_eq!(args.state, StateArg::Read);
        assert_eq!(args.selection.ids, [EntryId::new(12), EntryId::new(13)]);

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
                     <ENTRY_ID...|--feed <FEED_ID>|--folder <NAME>|--all>\n";
        assert!(help.contains(usage), "{help}");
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
    use metro_core::{
        models::FolderKind,
        store::{feeds, folders},
        test_utils,
    };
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
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        for (selection, name) in [
            (&["e1", "e999"][..], "e999"),
            (&["--feed", "f9"][..], "f9"),
            (&["--folder", "Ghost"][..], "Ghost"),
            // Folders of saved items hold no feed entries.
            (&["--folder", "Later"][..], "Later"),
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
