//! Temporary files and directories, removed on drop.

use std::{
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::db::SIDE_FILE_SUFFIXES;

/// A path for a temporary file, such as a database, removed on drop with the
/// files `SQLite` keeps next to it.
///
/// Nothing is created. Declare it before the connections that use it: Windows
/// only removes a file once it is closed, and variables are dropped in reverse
/// order.
#[derive(Debug)]
pub struct TempPath(PathBuf);

impl TempPath {
    /// A path that no other test uses.
    #[must_use]
    pub fn new() -> Self {
        Self(unique_path())
    }

    /// [`TempPath::new`] with `suffix` at the end of the file name.
    #[must_use]
    pub fn with_suffix(suffix: &OsStr) -> Self {
        Self(append(&unique_path(), suffix))
    }

    /// The path itself.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Default for TempPath {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        for suffix in SIDE_FILE_SUFFIXES {
            let _ = fs::remove_file(append(&self.0, OsStr::new(suffix)));
        }
    }
}

/// A temporary directory, removed with its content on drop.
#[derive(Debug)]
pub struct TempDir(PathBuf);

impl TempDir {
    /// Create an empty directory that no other test uses.
    ///
    /// # Panics
    ///
    /// If the directory cannot be created, which fails the test.
    #[must_use]
    pub fn new() -> Self {
        let path = unique_path();
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// The path of the directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The path of an entry of the directory, which may not exist.
    #[must_use]
    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }

    /// The names of its entries, sorted.
    ///
    /// # Panics
    ///
    /// If the directory cannot be read, or a name is not Unicode.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Default for TempDir {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A path in the temporary directory of the system that no other test uses.
fn unique_path() -> PathBuf {
    env::temp_dir().join(format!("metro_test_{}.db", uuid_simple()))
}

/// `path` with `suffix` at the end of its file name.
fn append(path: &Path, suffix: &OsStr) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Generate a simple unique ID for temp files.
///
/// Combines the wall-clock time with a process-wide counter, so IDs stay
/// unique even when two calls land on the same timestamp or the system clock
/// reports a time before the Unix epoch (treated as zero instead of
/// panicking).
fn uuid_simple() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}_{}_{}_{sequence}",
        duration.as_secs(),
        duration.subsec_nanos(),
        process::id()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_temp_paths_are_unique() {
        let (one, other) = (TempPath::new(), TempPath::with_suffix(OsStr::new("-x")));
        assert!(one.path().starts_with(env::temp_dir()));
        assert_ne!(one.path(), other.path());
        assert!(other.path().to_string_lossy().ends_with("-x"));
        assert!(!one.path().exists());
    }

    /// `SQLite` leaves the side files of a database behind when a process does
    /// not close it properly.
    #[test]
    fn test_temp_path_is_removed_with_the_side_files_of_a_database() {
        let temporary = TempPath::new();
        let mut files = vec![temporary.path().to_path_buf()];
        files.extend(SIDE_FILE_SUFFIXES.map(|suffix| append(temporary.path(), OsStr::new(suffix))));
        for file in &files {
            fs::write(file, "x").unwrap();
        }

        drop(temporary);

        for file in &files {
            assert!(!file.exists(), "{}", file.display());
        }
    }

    #[test]
    fn test_temp_dir_is_removed_with_its_content() {
        let dir = TempDir::new();
        fs::write(dir.join("b"), "").unwrap();
        fs::create_dir(dir.join("a")).unwrap();
        fs::write(dir.join("a").join("c"), "").unwrap();
        assert_eq!(dir.names(), ["a", "b"]);
        let path = dir.path().to_path_buf();

        drop(dir);

        assert!(!path.exists());
    }
}
