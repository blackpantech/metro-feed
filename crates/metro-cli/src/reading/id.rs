//! The ID of what can be read: an entry or a saved item.

use std::{
    fmt::{self, Display, Formatter},
    str::FromStr,
};

use metro_core::models::{EntryId, SavedItemId};
use serde::Serialize;

/// The ID that `read` and `mark` take, whose prefix tells an entry from a saved
/// item. It is shown, and written in JSON, like the ID it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ReadingId {
    /// An entry of a feed.
    Entry(EntryId),
    /// A saved item.
    Item(SavedItemId),
}

impl FromStr for ReadingId {
    /// A message that names both forms. It escapes what it quotes.
    type Err = String;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        id.parse()
            .map(Self::Entry)
            .or_else(|_| id.parse().map(Self::Item))
            .map_err(|_| {
                format!(
                    "invalid ID {id:?}: expected an entry ({}<number>) or a saved item \
                     ({}<number>)",
                    EntryId::PREFIX,
                    SavedItemId::PREFIX
                )
            })
    }
}

impl Display for ReadingId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry(id) => id.fmt(f),
            Self::Item(id) => id.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_prefix_tells_entries_from_items() {
        for (text, id) in [
            ("e12", ReadingId::Entry(EntryId::new(12))),
            ("s88", ReadingId::Item(SavedItemId::new(88))),
        ] {
            assert_eq!(text.parse(), Ok(id));
            assert_eq!(id.to_string(), text);
            assert_eq!(serde_json::to_value(id).unwrap(), text);
        }
    }

    #[test]
    fn test_other_ids_are_refused_with_both_forms() {
        for text in ["12", "f12", "fo3", "e", "sx", "S88", "", "\u{1b}[2J\u{9b}"] {
            let message = text.parse::<ReadingId>().unwrap_err();
            for form in ["e<number>", "s<number>"] {
                assert!(message.contains(form), "{text:?}: {message}");
            }
            assert!(!message.contains(char::is_control), "{message:?}");
        }
    }
}
