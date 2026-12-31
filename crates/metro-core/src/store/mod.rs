//! Persistence and the product rules that apply to it.
//!
//! Each module exposes free functions over an already-migrated
//! [`rusqlite::Connection`] (see [`crate::db`]): `&Connection` for reads,
//! `&mut Connection` for writes. Every mutation runs in an `IMMEDIATE`
//! transaction so check-then-write sequences stay atomic across processes.
//! These are not plain CRUD wrappers: they enforce the invariants of the
//! domain (the default folders `Unsorted` and `Saved` that can be neither
//! deleted nor renamed, refusing to delete non-empty folders, finding duplicate
//! feeds and saved links by normalized URL, the prune window).
//!
//! - [`folders`]: feed and saved-item folders.
//! - [`feeds`]: feed subscriptions.
//! - [`entries`]: finding, listing and marking feed entries.
//! - [`saved`]: the reading queue, its links, folders, states and lists.
//! - [`content`]: the offline copies of articles, and their expiry.
//! - [`prune`]: age-based entry deletion and the shared window cutoff.

pub mod content;
pub mod entries;
pub mod feeds;
pub mod folders;
pub mod prune;
pub mod saved;
