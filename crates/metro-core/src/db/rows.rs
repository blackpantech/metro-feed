//! Decoders from raw SQLite column values to typed model values.
//!
//! Shared by every module in [`crate::store`] and by the feed sync pipeline
//! so out-of-range values are reported the same way everywhere: a negative
//! row id or timestamp can only come from database corruption, so it maps to
//! [`MetroError::Generic`].

use crate::{
    MetroError,
    models::{EntryId, FeedId, FolderId, SavedItemId},
};

/// Convert a non-negative SQLite row id into a [`FeedId`].
pub(crate) fn feed_id_from_row_id(row_id: i64) -> Result<FeedId, MetroError> {
    u64::try_from(row_id)
        .map(FeedId::new)
        .map_err(|_| MetroError::Generic(format!("feed row id {row_id} is out of range")))
}

/// Convert a non-negative SQLite row id into a [`FolderId`].
///
/// SQLite stores integers as signed 64-bit values while folder IDs are
/// unsigned. Row ids are always non-negative, so this conversion only fails
/// on a corrupted database.
pub(crate) fn folder_id_from_row_id(row_id: i64) -> Result<FolderId, MetroError> {
    u64::try_from(row_id)
        .map(FolderId::new)
        .map_err(|_| MetroError::Generic(format!("folder row id {row_id} is out of range")))
}

/// Convert a non-negative SQLite row id into an [`EntryId`].
pub(crate) fn entry_id_from_row_id(row_id: i64) -> Result<EntryId, MetroError> {
    u64::try_from(row_id)
        .map(EntryId::new)
        .map_err(|_| MetroError::Generic(format!("entry row id {row_id} is out of range")))
}

/// Convert a non-negative SQLite row id into a [`SavedItemId`].
pub(crate) fn saved_item_id_from_row_id(row_id: i64) -> Result<SavedItemId, MetroError> {
    u64::try_from(row_id)
        .map(SavedItemId::new)
        .map_err(|_| MetroError::Generic(format!("saved item row id {row_id} is out of range")))
}

/// Convert a SQLite timestamp into a Unix timestamp.
///
/// Negative timestamps are rejected as database corruption because the model
/// represents timestamps as `u64`.
pub(crate) fn required_timestamp_from_row(timestamp: i64) -> Result<u64, MetroError> {
    u64::try_from(timestamp).map_err(|_| {
        MetroError::Generic(format!("negative timestamp {timestamp} stored in database"))
    })
}

/// Convert an optional SQLite timestamp into an optional Unix timestamp, with
/// the rule of [`required_timestamp_from_row`].
pub(crate) fn timestamp_from_row(value: Option<i64>) -> Result<Option<u64>, MetroError> {
    value.map(required_timestamp_from_row).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_entry_id_from_row_id() {
        assert_eq!(entry_id_from_row_id(4031).unwrap(), EntryId(4031));

        let error = entry_id_from_row_id(-1).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(error.to_string().contains("entry row id -1"), "{error}");
    }

    #[test]
    fn test_negative_timestamp_is_refused() {
        assert_eq!(required_timestamp_from_row(0).unwrap(), 0);
        assert_eq!(timestamp_from_row(Some(42)).unwrap(), Some(42));
        assert_eq!(timestamp_from_row(None).unwrap(), None);

        let error = timestamp_from_row(Some(-1)).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(
            error.to_string().contains("negative timestamp -1"),
            "{error}"
        );
    }

    #[test]
    fn test_saved_item_id_from_row_id() {
        assert_eq!(saved_item_id_from_row_id(88).unwrap(), SavedItemId(88));

        let error = saved_item_id_from_row_id(-1).unwrap_err();
        assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        assert!(
            error.to_string().contains("saved item row id -1"),
            "{error}"
        );
    }
}
