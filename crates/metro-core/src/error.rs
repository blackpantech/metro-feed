//! Error types for Metro.

use thiserror::Error;
use toml::{de, ser};

/// Metro error types with exit code mapping.
#[derive(Error, Debug)]
pub enum MetroError {
    #[error("OK")]
    Ok,
    #[error("Generic error: {0}")]
    Generic(String),
    #[error("Usage error: {0}")]
    Usage(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Network error: {0}")]
    Network(String),
    #[error("Partial success: {0}")]
    PartialSuccess(String),
}

impl MetroError {
    /// Get the exit code for this error.
    ///
    /// Exit codes:
    /// - 0: ok
    /// - 1: generic error
    /// - 2: usage error
    /// - 3: not found
    /// - 4: network error
    /// - 5: partial success
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match self {
            MetroError::Ok => 0,
            MetroError::Generic(_) => 1,
            MetroError::Usage(_) => 2,
            MetroError::NotFound(_) => 3,
            MetroError::Network(_) => 4,
            MetroError::PartialSuccess(_) => 5,
        }
    }

    /// The message without the name of the error class.
    ///
    /// For a message shown where the class is wrong or already given: a bad
    /// entry of an imported file is not a usage error, and clap introduces
    /// the message of an invalid argument itself.
    #[must_use]
    pub fn into_message(self) -> String {
        match self {
            MetroError::Ok => self.to_string(),
            MetroError::Generic(message)
            | MetroError::Usage(message)
            | MetroError::NotFound(message)
            | MetroError::Network(message)
            | MetroError::PartialSuccess(message) => message,
        }
    }
}

impl From<rusqlite::Error> for MetroError {
    fn from(err: rusqlite::Error) -> Self {
        MetroError::Generic(err.to_string())
    }
}

impl From<de::Error> for MetroError {
    fn from(err: de::Error) -> Self {
        MetroError::Usage(err.to_string())
    }
}

impl From<ser::Error> for MetroError {
    fn from(err: ser::Error) -> Self {
        MetroError::Generic(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exit_codes() {
        assert_eq!(MetroError::Ok.exit_code(), 0);
        assert_eq!(MetroError::Generic("test".to_string()).exit_code(), 1);
        assert_eq!(MetroError::Usage("test".to_string()).exit_code(), 2);
        assert_eq!(MetroError::NotFound("test".to_string()).exit_code(), 3);
        assert_eq!(MetroError::Network("test".to_string()).exit_code(), 4);
        assert_eq!(
            MetroError::PartialSuccess("test".to_string()).exit_code(),
            5
        );
    }

    #[test]
    fn test_into_message_drops_the_error_class() {
        for class in [
            MetroError::Generic,
            MetroError::Usage,
            MetroError::NotFound,
            MetroError::Network,
            MetroError::PartialSuccess,
        ] {
            assert_eq!(class("test".to_string()).into_message(), "test");
        }
        assert_eq!(MetroError::Ok.into_message(), "OK");
    }
}
