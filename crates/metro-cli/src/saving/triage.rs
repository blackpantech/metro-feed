//! `metro move`, `metro archive`, `metro unarchive` and `metro rm` commands.
//!
//! ```text
//! metro move      <s-id>... --folder <name>
//! metro archive   <s-id>...
//! metro unarchive <s-id>...
//! metro rm        <s-id>...
//! ```
//!
//! Sort saved items with `metro_core::store::saved`, all or nothing: when one
//! ID is unknown, no item changes. `--folder` names a **saved** folder that
//! exists. Only saved items are accepted: an entry leaves with its feed or by
//! pruning, and a feed has its own commands (`metro feeds remove`, `move`).
//!
//! # Output
//!
//! One status line per distinct item, in argument order. The one of `archive`
//! says whether the copy of the article is kept, or only the link. With
//! `--json`, one object per item: that of `metro list --json`, as the item is
//! after the command, or as it was before `rm`.
//!
//! # Exit codes
//!
//! | Situation                                                  | Exit |
//! |------------------------------------------------------------|------|
//! | done (also: already archived, already in the folder)       | 0    |
//! | ID that is not of a saved item, no ID, blank `--folder`    | 2    |
//! | unknown item or saved folder (nothing changes)             | 3    |

use clap::Args;
use metro_core::{
    MetroError,
    models::{FolderKind, SavedItemId},
    store::{
        folders,
        saved::{self, SavedItemInfo},
    },
};
use rusqlite::Connection;

use crate::{folder_flag, output::Output};

/// Arguments of `metro archive`, `metro unarchive` and `metro rm`.
#[derive(Debug, Args)]
pub struct ItemsArgs {
    /// Saved items (e.g. s88)
    #[arg(required = true, value_name = "ITEM_ID")]
    pub ids: Vec<SavedItemId>,
}

/// Arguments of `metro move`.
#[derive(Debug, Args)]
pub struct MoveArgs {
    /// The items to move.
    #[command(flatten)]
    pub items: ItemsArgs,
    /// Destination saved folder
    #[arg(long, value_name = "NAME")]
    pub folder: String,
}

/// Check the arguments of `metro move` without a database, so that a usage
/// error is reported before one is created.
///
/// # Errors
///
/// [`MetroError::Usage`] for a blank `--folder`.
pub fn check_move(args: &MoveArgs) -> Result<(), MetroError> {
    folder_flag::check(Some(&args.folder))
}

/// Run `metro move`.
///
/// # Errors
///
/// See the module's exit-code table. [`MetroError::Generic`] is also returned
/// for database failures, or if the result cannot be written.
pub fn run_move(
    args: &MoveArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let folder = folders::find_folder(conn, &args.folder, FolderKind::Saved)?;
    let moved = saved::move_items(conn, &args.items.ids, folder.id())?;
    render(output, &moved, |info| {
        format!("Moved {} to folder \"{}\"", name(info), info.folder_name)
    })
}

/// Run `metro archive`.
///
/// # Errors
///
/// Those of [`run_move`].
pub fn run_archive(
    args: &ItemsArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let archived = saved::archive_items(conn, &args.ids)?;
    render(output, &archived, |info| {
        let kept = if info.cached {
            "its copy is kept for good"
        } else {
            "only the link is kept, without a copy"
        };
        format!("Archived {}: {kept}", name(info))
    })
}

/// Run `metro unarchive`.
///
/// # Errors
///
/// Those of [`run_move`].
pub fn run_unarchive(
    args: &ItemsArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let unarchived = saved::unarchive_items(conn, &args.ids)?;
    render(output, &unarchived, |info| {
        format!(
            "Unarchived {} in folder \"{}\"",
            name(info),
            info.folder_name
        )
    })
}

/// Run `metro rm`.
///
/// # Errors
///
/// Those of [`run_move`].
pub fn run_rm(
    args: &ItemsArgs,
    conn: &mut Connection,
    output: &mut Output<'_>,
) -> Result<(), MetroError> {
    let removed = saved::remove_items(conn, &args.ids)?;
    render(output, &removed, |info| format!("Removed {}", name(info)))
}

/// The ID and the title of an item, as every status line shows them.
fn name(info: &SavedItemInfo) -> String {
    format!("{} \"{}\"", info.item.id, info.item.title)
}

/// Print one status line, or one object, per item.
fn render(
    output: &mut Output<'_>,
    items: &[SavedItemInfo],
    message: impl Fn(&SavedItemInfo) -> String,
) -> Result<(), MetroError> {
    items
        .iter()
        .try_for_each(|info| output.outcome(info, &message(info)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commands, command_line};

    #[test]
    fn test_parse_several_items() {
        let cli = command_line::try_parse(&["move", "s88", "s89", "--folder", "Later"]).unwrap();
        let Some(Commands::Move(args)) = cli.command else {
            panic!("expected move, got {cli:?}");
        };
        assert_eq!(args.items.ids, [SavedItemId::new(88), SavedItemId::new(89)]);
        assert_eq!(args.folder, "Later");
    }

    #[test]
    fn test_parse_usage_errors() {
        for args in [
            &["move", "s88"][..],
            &["move", "--folder", "Later"][..],
            &["archive"][..],
            &["unarchive"][..],
            &["rm"][..],
        ] {
            assert_eq!(command_line::parse_error_code(args), 2, "{args:?}");
        }
    }

    #[test]
    fn test_other_ids_are_usage_errors_that_name_the_form() {
        for command in ["move", "archive", "unarchive", "rm"] {
            for id in ["e12", "f12", "12"] {
                let mut args = vec![command, "s1", id];
                if command == "move" {
                    args.extend(["--folder", "Later"]);
                }
                let error = command_line::try_parse(&args).unwrap_err();
                assert_eq!(error.exit_code(), 2, "{args:?}");
                assert!(error.to_string().contains("s<number>"), "{args:?}: {error}");
            }
        }
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod command_tests {
    use metro_core::{
        http::page::Page,
        saving::{self, Fetching, SaveOptions, SaveTarget},
        store::saved::{ItemFilter, ItemScope},
        test_utils::{self, MockPages, MockVideoTitles},
    };
    use serde_json::Value;

    use super::*;
    use crate::{
        Commands, command_line,
        output::{self, OutputFormat},
    };

    /// Items s1 "One", with a copy, and s2 "Two", without one, in the default
    /// folder, next to the empty saved folder "Later" and feed folder "Tech".
    fn conn_with_items() -> Connection {
        let mut conn = test_utils::test_conn();
        folders::create_folder(&mut conn, "Later", FolderKind::Saved).unwrap();
        folders::create_folder(&mut conn, "Tech", FolderKind::Feeds).unwrap();
        let pages = MockPages::new(|url| {
            let html = test_utils::load_fixture("reading/blog-post.html").unwrap();
            Ok(Page {
                final_url: url.to_string(),
                html: String::from_utf8(html).unwrap(),
            })
        });
        let titles = MockVideoTitles::new(|_| panic!("no video in this test"));
        for (url, title, fetching) in [
            ("https://example.com/1", "One", Fetching::Copy),
            ("https://example.com/2", "Two", Fetching::Nothing),
        ] {
            let options = SaveOptions {
                title: Some(title),
                folder_id: None,
                fetching,
            };
            saving::save(&mut conn, &pages, &titles, SaveTarget::Url(url), options).unwrap();
        }
        conn
    }

    /// Run `metro <args>`, one of the commands of this module, and return
    /// (rendered stdout, result).
    fn exec(
        conn: &mut Connection,
        format: OutputFormat,
        args: &[&str],
    ) -> (String, Result<(), MetroError>) {
        let cli = command_line::try_parse(args).unwrap();
        output::capture(format, |output| match &cli.command {
            Some(Commands::Move(args)) => run_move(args, conn, output),
            Some(Commands::Archive(args)) => run_archive(args, conn, output),
            Some(Commands::Unarchive(args)) => run_unarchive(args, conn, output),
            Some(Commands::Rm(args)) => run_rm(args, conn, output),
            other => panic!("unexpected {other:?}"),
        })
    }

    /// (ID, folder) of the items of `scope`, by ID.
    fn items(conn: &Connection, scope: ItemScope) -> Vec<(u64, String)> {
        let filter = ItemFilter {
            scope,
            ..ItemFilter::default()
        };
        let mut items: Vec<_> = saved::list_items(conn, &filter)
            .unwrap()
            .into_iter()
            .map(|info| (info.item.id.inner(), info.folder_name))
            .collect();
        items.sort();
        items
    }

    fn in_folders(items: &[(u64, &str)]) -> Vec<(u64, String)> {
        items
            .iter()
            .map(|(id, folder)| (*id, (*folder).to_string()))
            .collect()
    }

    #[test]
    fn test_each_command_changes_every_item_and_prints_a_line_for_each() {
        let mut conn = conn_with_items();
        let both_later = in_folders(&[(1, "Later"), (2, "Later")]);
        for (args, lines, saved, archived) in [
            (
                &["move", "s2", "s1", "--folder", "later"][..],
                "Moved s2 \"Two\" to folder \"Later\"\nMoved s1 \"One\" to folder \"Later\"\n",
                &both_later[..],
                &[][..],
            ),
            (
                &["archive", "s1", "s2", "s1"][..],
                "Archived s1 \"One\": its copy is kept for good\n\
                 Archived s2 \"Two\": only the link is kept, without a copy\n",
                &[][..],
                &both_later[..],
            ),
            (
                &["unarchive", "s1", "s2"][..],
                "Unarchived s1 \"One\" in folder \"Later\"\n\
                 Unarchived s2 \"Two\" in folder \"Later\"\n",
                &both_later[..],
                &[][..],
            ),
            (
                &["rm", "s1", "s2"][..],
                "Removed s1 \"One\"\nRemoved s2 \"Two\"\n",
                &[][..],
                &[][..],
            ),
        ] {
            let (out, result) = exec(&mut conn, OutputFormat::Human, args);
            assert!(result.is_ok(), "{args:?}: {result:?}");
            assert_eq!(out, lines, "{args:?}");
            assert_eq!(items(&conn, ItemScope::Saved), saved, "{args:?}");
            assert_eq!(items(&conn, ItemScope::Archived), archived, "{args:?}");
        }
    }

    #[test]
    fn test_json_objects_are_the_items() {
        for (args, is_archived, folder) in [
            (
                &["move", "s1", "s2", "--folder", "Later"][..],
                false,
                "Later",
            ),
            (&["archive", "s1", "s2"][..], true, "Saved"),
            (&["unarchive", "s1", "s2"][..], false, "Saved"),
            (&["rm", "s1", "s2"][..], false, "Saved"),
        ] {
            let mut conn = conn_with_items();
            let (out, result) = exec(&mut conn, OutputFormat::Json, args);
            assert!(result.is_ok(), "{args:?}: {result:?}");
            let lines: Vec<Value> = out
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(lines.len(), 2, "{out}");
            for (line, (id, cached)) in lines.iter().zip([("s1", true), ("s2", false)]) {
                assert_eq!(line["id"], id, "{args:?}");
                assert_eq!(line["is_archived"], is_archived, "{args:?}");
                assert_eq!(line["folder_name"], folder, "{args:?}");
                assert_eq!(line["cached"], cached, "{args:?}");
            }
        }
    }

    #[test]
    fn test_unknown_items_and_folders_exit_3_and_change_nothing() {
        for (args, name) in [
            (&["move", "s1", "s999", "--folder", "Later"][..], "s999"),
            (&["move", "s1", "--folder", "Missing"][..], "Missing"),
            // A folder of feeds is not a saved folder.
            (&["move", "s1", "--folder", "Tech"][..], "Tech"),
            (&["archive", "s1", "s999"][..], "s999"),
            (&["unarchive", "s1", "s999"][..], "s999"),
            (&["rm", "s1", "s999"][..], "s999"),
        ] {
            let mut conn = conn_with_items();
            let (out, result) = exec(&mut conn, OutputFormat::Human, args);
            let error = result.unwrap_err();
            assert_eq!(error.exit_code(), 3, "{args:?}: {error}");
            assert!(error.to_string().contains(name), "{args:?}: {error}");
            assert_eq!(out, "", "{args:?}");
            let unchanged = in_folders(&[(1, "Saved"), (2, "Saved")]);
            assert_eq!(items(&conn, ItemScope::Saved), unchanged, "{args:?}");
        }
    }
}
