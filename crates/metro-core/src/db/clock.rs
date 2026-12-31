//! The clock behind the dates that Metro stores.
//!
//! It is next to the decoders of [`super::rows`] because every module that
//! writes a date needs it, in [`crate::store`] as well as above it.

use jiff::Timestamp;

/// Current time as Unix seconds, the unit of every timestamp column.
pub(crate) fn now_unix() -> i64 {
    Timestamp::now().as_second()
}
