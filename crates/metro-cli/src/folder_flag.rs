//! The optional `--folder <name>` flag of `feeds add`, `feeds list`, `refresh`,
//! `mark` and `list`: a feed folder that must exist.
//!
//! The commands [`check`] the name before the database is opened, then
//! [`find`] the folder. The rules on names are those of
//! `metro_core::store::folders`.
//!
//! The required `--folder` of `feeds move` goes through [`check`] too. The
//! `--folder` of `metro import` is another flag: it creates the folder when
//! missing.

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

/// Find the feed folder with the given name, if any.
///
/// # Errors
///
/// [`MetroError::NotFound`] if there is no such feed folder,
/// [`MetroError::Usage`] for a blank name, [`MetroError::Generic`] if the
/// database cannot be read.
pub fn find(conn: &Connection, name: Option<&str>) -> Result<Option<Folder>, MetroError> {
    name.map(|name| folders::find_folder(conn, name, FolderKind::Feeds))
        .transpose()
}
