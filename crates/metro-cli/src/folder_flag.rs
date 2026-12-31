//! The optional `--folder <name>` flag of `feeds add`, `feeds list`, `refresh`,
//! `list`, `mark` and `save`: a folder that must exist.
//!
//! The commands [`check`] the name before the database is opened, then
//! [`find`] the folder among those of the kind they work on. The name of a
//! folder of the other kind is thus not found. `mark` works on both kinds, and
//! uses [`find_of_any_kind`]. The rules on names are those of
//! `metro_core::store::folders`.
//!
//! The required `--folder` of `feeds move` and `move` goes through [`check`]
//! too. The `--folder` of `metro import` is another flag: it creates the folder
//! when missing.

use metro_core::{
    MetroError,
    models::{Folder, FolderKind},
    store::folders,
};
use rusqlite::Connection;

/// Check the given name, if any, without a database.
///
/// # Errors
///
/// [`MetroError::Usage`] for a blank name.
pub fn check(name: Option<&str>) -> Result<(), MetroError> {
    name.map(folders::trimmed_name).transpose().map(|_| ())
}

/// Find the folder of this kind with the given name, if any.
///
/// # Errors
///
/// [`MetroError::NotFound`] if there is no such folder of this kind,
/// [`MetroError::Usage`] for a blank name, [`MetroError::Generic`] if the
/// database cannot be read.
pub fn find(
    conn: &Connection,
    name: Option<&str>,
    kind: FolderKind,
) -> Result<Option<Folder>, MetroError> {
    name.map(|name| folders::find_folder(conn, name, kind))
        .transpose()
}

/// Find the only folder with the given name, whatever its kind.
///
/// # Errors
///
/// [`MetroError::NotFound`] if there is no such folder,
/// [`MetroError::Usage`] for a blank name, or if there is one of each kind (the
/// message suggests `--kind`), [`MetroError::Generic`] if the database cannot
/// be read.
pub fn find_of_any_kind(conn: &Connection, name: &str) -> Result<Folder, MetroError> {
    let name = folders::trimmed_name(name)?;
    let mut found = Vec::new();
    for kind in FolderKind::ALL {
        match folders::find_folder(conn, name, *kind) {
            Ok(folder) => found.push(folder),
            Err(MetroError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    match (found.pop(), found.pop()) {
        (Some(folder), None) => Ok(folder),
        (None, _) => Err(MetroError::NotFound(format!("no folder named {name:?}"))),
        (Some(_), Some(_)) => Err(MetroError::Usage(format!(
            "{name:?} is both a feed folder and a saved folder: add `--kind feeds` or \
             `--kind saved`"
        ))),
    }
}
