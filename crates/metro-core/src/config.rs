//! Configuration loading for Metro, and the platform directories it uses.
//!
//! The config file and the database live in a per-application directory
//! ([`APP_DIR_NAME`]) under the platform config and data roots. Debug builds
//! use their own directory, so they never touch the feeds of an installed
//! `metro`.

use std::{fs, path::PathBuf};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};

use crate::MetroError;

/// Name of the per-application directory under the platform config and data
/// roots (`$XDG_CONFIG_HOME/metro`, `$XDG_DATA_HOME/metro`, …).
///
/// Release builds use `metro`: it matches the binary name, not the project
/// name. Debug builds (`cargo run`, `cargo test`, `target/debug/metro`) use
/// `metro-dev`, because a build in progress must not change or migrate the
/// data of the installed app. The build type decides on its own, so there is
/// nothing to set up or forget; a release build run from the repository
/// (`cargo run --release`) does open the real data.
pub const APP_DIR_NAME: &str = if cfg!(debug_assertions) {
    "metro-dev"
} else {
    "metro"
};

/// Metro configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    /// Verbose output level
    #[serde(default)]
    pub verbose: u8,

    /// Log configuration
    #[serde(default)]
    pub log: Option<String>,
}

impl Config {
    /// Get the config directory path using the `directories` crate.
    ///
    /// Resolves to `$XDG_CONFIG_HOME/metro` (or `~/.config/metro`) on Linux,
    /// `~/Library/Application Support/metro` on macOS and `%APPDATA%/metro` on
    /// Windows, with `metro-dev` instead of `metro` in debug builds (see
    /// [`APP_DIR_NAME`]).
    #[must_use]
    pub fn config_dir() -> Option<PathBuf> {
        BaseDirs::new().map(|d| d.config_dir().join(APP_DIR_NAME))
    }

    /// Get the data directory path using the `directories` crate.
    ///
    /// Holds the SQLite database. Resolves to `$XDG_DATA_HOME/metro` (or
    /// `~/.local/share/metro`) on Linux, `~/Library/Application Support/metro`
    /// on macOS and `%APPDATA%/metro` on Windows, with `metro-dev` instead of
    /// `metro` in debug builds (see [`APP_DIR_NAME`]).
    #[must_use]
    pub fn data_dir() -> Option<PathBuf> {
        BaseDirs::new().map(|d| d.data_dir().join(APP_DIR_NAME))
    }

    /// Get the path to the config file.
    #[must_use]
    pub fn config_path() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("config.toml"))
    }

    /// Load configuration with precedence: defaults < TOML file < CLI flags.
    ///
    /// The file is the one of [`Config::config_path`]; a key it leaves out
    /// keeps its default. `cli_verbose` and `cli_log` are the values of the
    /// command-line flags, `None` for a flag that was not given.
    ///
    /// When there is no config file, `bootstrap` decides whether to create one
    /// with the defaults, along with its directory. The flags are never saved
    /// in it. With `bootstrap` set to `false` nothing is written.
    ///
    /// # Errors
    ///
    /// Returns an error if the config file cannot be read, parsed, or created.
    pub fn load(
        cli_verbose: Option<u8>,
        cli_log: Option<String>,
        bootstrap: bool,
    ) -> Result<Self, MetroError> {
        // Start with defaults
        let mut config = Config::default();

        // Try to load from file
        if let Some(path) = Self::config_path() {
            if path.exists() {
                let content = fs::read_to_string(&path)
                    .map_err(|e| MetroError::Generic(format!("Failed to read config: {e}")))?;
                let file_config: Config = toml::from_str(&content)?;
                config = file_config;
            } else if bootstrap {
                // Create config directory and file with defaults
                if let Some(dir) = Self::config_dir() {
                    fs::create_dir_all(&dir).map_err(|e| {
                        MetroError::Generic(format!("Failed to create config dir: {e}"))
                    })?;
                    let default_content = toml::to_string(&Config::default()).map_err(|e| {
                        MetroError::Generic(format!("Failed to serialize config: {e}"))
                    })?;
                    fs::write(&path, default_content)
                        .map_err(|e| MetroError::Generic(format!("Failed to write config: {e}")))?;
                }
            }
        }

        // Apply CLI overrides
        if let Some(v) = cli_verbose {
            config.verbose = v;
        }
        if let Some(log) = cli_log {
            config.log = Some(log);
        }

        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Literal names, so that a debug and a release test run each check their
    // own branch of `APP_DIR_NAME`.
    #[cfg(debug_assertions)]
    const EXPECTED_DIR_NAME: &str = "metro-dev";
    #[cfg(not(debug_assertions))]
    const EXPECTED_DIR_NAME: &str = "metro";

    #[test]
    fn test_config_dir_name() {
        let dir = Config::config_dir().unwrap();
        assert!(dir.ends_with(EXPECTED_DIR_NAME), "{}", dir.display());
    }

    #[test]
    fn test_config_path() {
        let path = Config::config_path().unwrap();
        let expected = PathBuf::from(EXPECTED_DIR_NAME).join("config.toml");
        assert!(path.ends_with(expected), "{}", path.display());
    }

    #[test]
    fn test_data_dir_name() {
        let dir = Config::data_dir().unwrap();
        assert!(dir.ends_with(EXPECTED_DIR_NAME), "{}", dir.display());
    }

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.verbose, 0);
        assert!(config.log.is_none());
    }

    #[test]
    fn test_cli_override() {
        let config = Config::load(Some(2), Some("debug".to_string()), false).unwrap();
        assert_eq!(config.verbose, 2);
        assert_eq!(config.log, Some("debug".to_string()));
    }
}
