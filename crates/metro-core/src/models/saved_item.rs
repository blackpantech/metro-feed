//! Saved item model - represents a link kept to read or watch later.
//!
//! A saved item is not an entry: it has its own ID, folder and read state, and
//! outlives the entry it was saved from. Its offline copy is no part of the
//! model, so that a list of items never loads the text of an article.

use serde::{Deserialize, Serialize};

use super::{
    enums::SavedKind,
    id::{EntryId, FolderId, SavedItemId},
};

/// A link in the reading queue.
///
/// In JSON, every field is always present: `source_entry_id` is `null` for an
/// item that is not linked to an entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedItem {
    /// Unique identifier for this item, never given to another one
    pub id: SavedItemId,
    /// The URL as it was given, which is the one to open. Duplicates are found
    /// with a normalized form of it, which is not part of the model.
    pub url: String,
    /// Title of the item, which is its URL when no better one was known
    pub title: String,
    /// What the link leads to
    pub kind: SavedKind,
    /// ID of the folder this item is in, which is a folder of saved items
    pub folder_id: FolderId,
    /// Whether the item has been read, whatever the state of its entry
    pub is_read: bool,
    /// Whether the item is archived. Its folder and read state are kept.
    pub is_archived: bool,
    /// Unix timestamp of when the item was saved
    pub saved_at: u64,
    /// ID of the entry the item was saved from. `None` when it was saved from
    /// a URL, or once the entry no longer exists.
    pub source_entry_id: Option<EntryId>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// An item whose two flags differ, so that a test sees them swapped.
    fn item(kind: SavedKind, source_entry_id: Option<EntryId>) -> SavedItem {
        SavedItem {
            id: SavedItemId(88),
            url: "https://example.com/post?utm_source=rss#top".to_string(),
            title: "Example Post".to_string(),
            kind,
            folder_id: FolderId(3),
            is_read: false,
            is_archived: true,
            saved_at: 1_767_225_600,
            source_entry_id,
        }
    }

    #[test]
    fn test_saved_item_json_with_a_source_entry() {
        let item = item(SavedKind::Article, Some(EntryId(4031)));
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({
                "id": "s88",
                "url": "https://example.com/post?utm_source=rss#top",
                "title": "Example Post",
                "kind": "article",
                "folder_id": "fo3",
                "is_read": false,
                "is_archived": true,
                "saved_at": 1_767_225_600,
                "source_entry_id": "e4031",
            })
        );
    }

    #[test]
    fn test_saved_item_json_without_a_source_entry() {
        let value = serde_json::to_value(item(SavedKind::Video, None)).unwrap();
        // `get` tells a `null` field from a missing one, unlike an index.
        assert_eq!(value.get("source_entry_id"), Some(&json!(null)));
        assert_eq!(value["kind"], "video");
    }

    #[test]
    fn test_saved_item_json_roundtrip() {
        for item in [
            item(SavedKind::Article, Some(EntryId(4031))),
            item(SavedKind::Video, None),
        ] {
            let json = serde_json::to_string(&item).unwrap();
            let parsed: SavedItem = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, item);
        }
    }
}
