-- Saved items (the reading queue), and the offline copies of articles.
-- This migration only adds tables: those of v001 are left as they are.

-- Saved items table: links kept to read or watch later.
-- - `id` is never reused (AUTOINCREMENT), so an ID that the user noted down
--   never leads to another item once its own is removed.
-- - `url_key` is the normalized URL, which finds duplicates. `url` is the link
--   as it was given, which is the one to open.
-- - `folder_id` has no cascade, unlike the one of `feeds`: a folder that holds
--   items cannot be deleted, not even by a version that ignores this table.
-- - `source_entry_id` is the feed entry the item was saved from. The item
--   outlives it.
-- - `saved_at` is in Unix seconds.
-- - `tags` is not used yet. It is there for imports from services with tags.
CREATE TABLE IF NOT EXISTS saved_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    url_key TEXT NOT NULL UNIQUE,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('article', 'video')),
    folder_id INTEGER NOT NULL REFERENCES folders(id),
    is_read INTEGER NOT NULL DEFAULT 0,
    is_archived INTEGER NOT NULL DEFAULT 0,
    saved_at INTEGER NOT NULL,
    source_entry_id INTEGER REFERENCES entries(id) ON DELETE SET NULL,
    tags TEXT
);

-- Copies of saved articles, in a table of their own so that lists never read
-- the text of an article. `title` and `author` are those the page gives.
-- `fetched_at` and `expires_from` are in Unix seconds. `expires_from` is when
-- the time before expiry starts, and NULL for a copy that never expires.
CREATE TABLE IF NOT EXISTS saved_content (
    saved_item_id INTEGER PRIMARY KEY REFERENCES saved_items(id) ON DELETE CASCADE,
    title TEXT,
    author TEXT,
    html TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    expires_from INTEGER
);

-- Copies of the feed entries that were read. They have no expiry of their own:
-- the cascade removes a copy with its entry.
CREATE TABLE IF NOT EXISTS entry_content (
    entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
    title TEXT,
    author TEXT,
    html TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
);

-- Performance indexes.
CREATE INDEX IF NOT EXISTS idx_saved_items_folder_id ON saved_items(folder_id);
-- Keeps pruning fast: SQLite looks for the items that refer to each entry it
-- deletes.
CREATE INDEX IF NOT EXISTS idx_saved_items_source_entry_id ON saved_items(source_entry_id);
