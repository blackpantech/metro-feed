//! Reading of the files in the repository-level `test-fixtures/` directory.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Name of the repository-level directory holding shared test fixtures.
const FIXTURES_DIR_NAME: &str = "test-fixtures";

/// Absolute path of the repository-level `test-fixtures/` directory.
///
/// `metro-core` lives at `<repo>/crates/metro-core`, so the directory is two
/// levels above this crate's manifest.
#[must_use]
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(FIXTURES_DIR_NAME)
}

/// Absolute path of one shared fixture, e.g. `fixture_path("rss2.xml")`.
#[must_use]
pub fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// Read one shared fixture as raw bytes (what [`crate::parse::parse_feed`]
/// takes), e.g. `load_fixture("atom.xml")`.
///
/// # Errors
///
/// Returns the I/O error of the failed read, with the fixture path added to
/// its message so a missing or misnamed fixture is easy to diagnose.
pub fn load_fixture(name: &str) -> io::Result<Vec<u8>> {
    let path = fixture_path(name);
    fs::read(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("failed to read fixture {}: {error}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::*;

    #[test]
    fn test_fixtures_dir_exists() {
        let dir = fixtures_dir();
        assert!(dir.is_dir(), "missing fixtures dir {}", dir.display());
    }

    #[test]
    fn test_load_fixture_reads_bytes() {
        let bytes = load_fixture("rss2.xml").unwrap();
        assert!(bytes.starts_with(b"<?xml"));
    }

    #[test]
    fn test_load_missing_fixture_reports_path() {
        let error = load_fixture("does-not-exist.xml").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert!(error.to_string().contains("does-not-exist.xml"));
    }
}
