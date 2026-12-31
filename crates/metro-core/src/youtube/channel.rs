//! The `YouTube` channel id.
//!
//! A channel id is `UC` followed by exactly 22 characters from
//! `[A-Za-z0-9_-]` (24 in total). It is case-sensitive: two ids that differ
//! only by case are two channels, so the text is kept exactly as given.
//! Parsing is strict and does not trim; callers that read user input trim it
//! first.

use std::{
    fmt::{self, Display, Formatter},
    str::FromStr,
};

use crate::MetroError;

/// Prefix of every channel id.
const PREFIX: &str = "UC";

/// Number of characters after [`PREFIX`].
const SUFFIX_LEN: usize = 22;

/// A valid `YouTube` channel id, such as `UCmetroFixtureChannel001`.
///
/// Can only be built by parsing, so holding one proves that the text is
/// well-formed (not that the channel exists). Every character is URL-safe:
/// the id needs no escaping in a path or query.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChannelId(String);

impl ChannelId {
    /// The id as text, with its original case.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for ChannelId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ChannelId {
    type Err = MetroError;

    /// Validate `s` as a channel id.
    ///
    /// # Errors
    ///
    /// Returns [`MetroError::Usage`] when `s` is not `UC` followed by 22
    /// characters from `[A-Za-z0-9_-]`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let is_valid = s
            .strip_prefix(PREFIX)
            .is_some_and(|suffix| is_id(suffix, SUFFIX_LEN));
        if !is_valid {
            return Err(MetroError::Usage(format!(
                "invalid YouTube channel id {s:?}: expected {PREFIX} followed by \
                 {SUFFIX_LEN} letters, digits, '-' or '_'"
            )));
        }
        Ok(Self(s.to_string()))
    }
}

/// Return `true` when `text` is `len` characters from `[A-Za-z0-9_-]`, the
/// alphabet of every id of the site, videos included.
pub(super) fn is_id(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_id_accepts_valid_ids_and_preserves_case() {
        for id in [
            "UCmetroFixtureChannel001",
            "UCMETROfixtureCHANNEL001",
            "UCBR8-60-B28hp2BmDPdntcQ",
            "UC_-_-_-_-_-_-_-_-_-_-_-",
        ] {
            let parsed = id.parse::<ChannelId>().unwrap();
            assert_eq!(parsed.as_str(), id);
            assert_eq!(parsed.to_string(), id);
        }
    }

    #[test]
    fn test_channel_ids_differing_by_case_are_different() {
        assert_ne!(
            "UCmetroFixtureChannel001".parse::<ChannelId>().unwrap(),
            "UCmetrofixturechannel001".parse::<ChannelId>().unwrap()
        );
    }

    #[test]
    fn test_channel_id_rejects_invalid_ids() {
        for id in [
            "",
            "UC",
            // 23 and 25 characters.
            "UCmetroFixtureChannel01",
            "UCmetroFixtureChannel0001",
            // Characters outside the alphabet.
            "UCmetroFixtureChannel0.1",
            "UCmetroFixtureChannel0 1",
            "UCmetroFixtureChannel0+1",
            // 24 bytes, but not 24 ASCII characters.
            "UCmetroFixtureChannel0é",
            // Wrong prefix.
            "ucmetroFixtureChannel001",
            "PLmetroFixtureChannel001",
            // Surrounding whitespace is not trimmed.
            " UCmetroFixtureChannel001",
            "UCmetroFixtureChannel001\n",
        ] {
            assert!(
                matches!(id.parse::<ChannelId>(), Err(MetroError::Usage(_))),
                "{id:?}"
            );
        }
    }
}
