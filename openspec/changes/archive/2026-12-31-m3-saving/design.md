# Design

## Context

See `proposal.md` (Why) for the motivation. This change starts from the code that `m3-reading` delivered. The names below were compared with it on 2026-12-31.

| Area | Path / symbol | Current behaviour | Consequence |
|---|---|---|---|
| Migration runner | `db/migrations/mod.rs::run_migrations` | Reads `user_version`, then runs each newer migration in a deferred transaction | v001 edits never reach existing databases; two processes can start the same migration |
| Default folder | `store/folders.rs`: `DEFAULT_FOLDER_NAME`, `DEFAULT_FOLDER_KIND`, `is_default_folder`, `ensure_default_in` | One default folder, of kind `feeds`; messages say "for new feeds" | Needs one default per kind |
| Folder deletion | `store/folders.rs::delete_folder` | Counts feeds only | Must count saved items too |
| Folder creation in a transaction | `store/folders.rs::requested_or_default_in` | Default folder created with the feed, or not at all | Same pattern for `Saved` |
| URL normalization | `url.rs::normalize_url` | Generic and shared; messages say "feed URL" | Reused; the messages become neutral |
| Feed key | `store/feeds.rs::normalize_feed_url` | Generic step, then the YouTube channel step | Model for the key of a saved link |
| Expiry | `store/prune.rs::prune_before`, called by `feed_sync/refresh.rs` | Deletes old entries after each refresh | Expired copies are removed at the same point |
| Page and article | `http/page.rs`, `reader/` | Page → `ExtractedArticle` (title, byline, cleaned HTML) → text at a width; a page without an article is an error and gives no title | The three fields are what a copy stores; the title alone needs its own function |
| Read flow | `reading/read.rs`, `reading/open.rs` | Entries only, never stores | Gains saved items, and keeps copies of entries |
| Sites that open in the browser | `sites::opens_in_browser` | Video sites (`video/`) and Wikipedia; asked first by `read_entry` | The same question decides that a link has no copy |
| Video sites | `video::is_video_site` | Says whether a URL is on a video site | `video/` gains the video's identity |
| Consent wall | `http/youtube.rs` | `Fetcher::get_with` sends a consent cookie | Video titles come from oEmbed, which needs neither the page nor the cookie; the page is the second source, for a video that oEmbed refuses |

## Goals / Non-Goals

**Goals:**
- Existing databases upgrade by themselves and safely, even while cron refreshes them.
- One rule for the expiry of copies, in one place.
- The save flow holds no lock during a request.

**Non-Goals:**
- Downloading articles when feeds are refreshed.
- One copy shared by an entry and a saved item.
- Storing the feed's own text as the copy when the page is unavailable: a copy is always the article of the page.
- Finding duplicates through redirects or `rel="canonical"`.
- The commands and config keys planned for M4 (`prune`, cache duration, caching by default).

## Decisions

### D1: New tables in v002, and the runner checks the version under the write lock

```sql
CREATE TABLE IF NOT EXISTS saved_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,      -- never reused
    url_key TEXT NOT NULL UNIQUE,              -- normalized, for duplicates
    url TEXT NOT NULL,                         -- as given, for opening
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('article', 'video')),
    folder_id INTEGER NOT NULL REFERENCES folders(id),   -- no cascade
    is_read INTEGER NOT NULL DEFAULT 0,
    is_archived INTEGER NOT NULL DEFAULT 0,
    saved_at INTEGER NOT NULL,
    source_entry_id INTEGER REFERENCES entries(id) ON DELETE SET NULL,
    tags TEXT                                  -- for the Pocket import (M4)
);
CREATE TABLE IF NOT EXISTS saved_content (
    saved_item_id INTEGER PRIMARY KEY REFERENCES saved_items(id) ON DELETE CASCADE,
    title TEXT,                                -- given by the page
    author TEXT,                               -- given by the page
    html TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    expires_from INTEGER                       -- NULL: never expires
);
CREATE TABLE IF NOT EXISTS entry_content (
    entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
    title TEXT,
    author TEXT,
    html TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_saved_items_folder_id ON saved_items(folder_id);
CREATE INDEX IF NOT EXISTS idx_saved_items_source_entry_id ON saved_items(source_entry_id);
```

- `folder_id` has no `ON DELETE CASCADE`, unlike `feeds`: the guard of `delete_folder` is then backed by the schema. This also protects items from version 0.2.0, whose `delete_folder` knows nothing about them.
- The index on `source_entry_id` keeps pruning fast, since SQLite looks for references to each deleted entry.
- Copies have their own tables, so that lists never read article text.
- A copy keeps the page's title and author: they are found with the article and are not in its cleaned HTML, so reading a copy would otherwise show another title than the first reading. For a saved item the title is not shown, since the item has its own; it is stored so that both kinds of copies have one form and one can be copied to the other.
- The cleaned HTML has absolute links, except those to a part of the same page. From a copy, these resolve against the published link and not the address after redirects; accepted.
- `entry_content` has no expiry column: the cascade removes a copy with its entry, also when version 0.2.0 prunes.
- `tags` is unused until M4. It is included because v002 is frozen once released.
- The runner opens an `IMMEDIATE` transaction and reads `user_version` inside it, so the second process finds the work done.

**Alternatives**: editing v001 (never reaches 0.2.0 databases, rejected by the user); one table for both kinds of copies (they have different owners and lifetimes, so it would need two nullable keys and lose the simple cascades); a column on `entries` (it would change a v001 table).

### D2: `expires_from` is the whole expiry rule of saved items

| Item after the write | `expires_from` |
|---|---|
| Unread, or archived | `NULL` |
| Read and not archived, `expires_from` is `NULL` | now |
| Read and not archived, `expires_from` is set | unchanged |

This table is one statement in `store/content.rs` (`update_expiry(tx, ids, now)`), run by every write that changes either flag or stores a copy. It looks at the state and not at the event, which gives the rules of the spec without a case for each: reading again changes nothing, `mark unread` and `archive` clear the date, and the next reading or `unarchive` sets a new one. Replacing the text of a copy keeps its `expires_from`.

Expiry is `DELETE FROM saved_content WHERE expires_from < cutoff`. The start is stored rather than the end, so that a configurable duration (M4) applies to existing copies.

**Alternative**: computing the date from `fetched_at` would delete unread articles (the original spec); a `read_at` column on the item would mix the read date with the effect of `unarchive`.

### D3: The key of a saved link

`store/saved.rs::normalize_saved_url` applies `url::normalize_url`, then the canonical form of `video::recognize`. `youtube/video.rs` validates the video ID (11 characters) and builds `https://www.youtube.com/watch?v=ID`. YouTube rules stay out of `url.rs`, as decided in M2.

```
video::recognize(url) -> Option<Video { canonical_url }>   duplicates, kind
sites::opens_in_browser(link) -> bool                      read in the browser, no copy
```

Two questions, because the answers differ: a playlist page and a Wikipedia article are no videos, so they are saved as an `article`, but both open in the browser and have no copy. `read` relies on the URL and not on the stored kind, so links saved today benefit from a site added later. The key of such older items stays the generic one. A release that adds a site must decide whether to recompute it, and what becomes of the copies that its links already have, since `read` no longer shows them.

**Alternative**: keeping a copy of Wikipedia articles would allow reading them offline, but the extraction loses sections of them, and `read` would show a text with `--cache` and the browser without it.

### D4: The save flow, in `saving/`

```
check URL, title, options --> folder exists? --> known key? --yes--> move, rename and/or add copy
                                                    |no
                              request needed? (title unknown, or --cache)
                                  |                          |
                             video title                page: title, article
                                  +------------+-------------+
                                               v
                       IMMEDIATE transaction: look for the key again,
                       create Saved if needed, insert item and copy
```

`save(conn, pages, video_titles, target, options) -> SaveOutcome { item, duplicate, moved, renamed, copy, fetch_error }`. A failed request is data in the outcome, not an error, because the link was saved. The CLI turns it into a note or, with `--cache`, into `PartialSuccess` (exit 5), as `refresh` and `import` do with their reports.

With `--cache`, an entry that has a copy needs no request: its copy, date included, goes to `saved_content` in the final transaction. For a site that opens in the browser, `--cache` changes nothing but the message: only the title is requested, if it is unknown.

The title of a page does not depend on its article, or a home page or a tool would be saved with its URL as the title. `reader/extract.rs` gains a function that gives the title alone, with the same rules and the same bounded parse.

An article is rendered once before it is stored, so that a copy which cannot be shown is never kept.

A duplicate found only in the final transaction (another process won) is handled like one found at the start.

Only a title given by the user renames a duplicate (decided on 2026-12-31): the title of an entry or of a page never replaces the one an item has. It is the counterpart of `--folder`, and the only way to change a title without removing the item.

### D5: Titles of videos

`http/video_title.rs` has the `VideoTitles` trait and its implementation on YouTube's oEmbed endpoint, a small JSON document: `https://www.youtube.com/oembed?url=<canonical URL, encoded>&format=json`. No key, account or cookie is needed.

Checked on 2026-12-31 from the user's network, with a generic User-Agent, seven requests in all and no redirect:

| Request | Video | Status | `Content-Type` | Body |
|---|---|---|---|---|
| oEmbed | Two public videos | 200 | `application/json` | JSON object of less than 1 KB, title in the string field `title` |
| oEmbed | A Short, by its `watch?v=` URL, then by its `shorts/` URL | 200 | `application/json` | The same title for both; portrait size only with the `shorts/` URL |
| oEmbed | A public video that forbids embedding | 401 | `application/json; charset=UTF-8` | The plain text `Unauthorized` |
| oEmbed | A well-formed ID that does not exist | 404 | `application/json; charset=UTF-8` | The plain text `Not Found` |
| Watch page, consent cookie | The video that got 401 | 200 | `text/html; charset=utf-8` | 1.3 MB (316 KB compressed); title in `og:title`, and in `<title>` followed by ` - YouTube` |

- The status is read before the body: an error says it is JSON and is not.
- The title holds JSON escapes (`\u00e9`), so the document goes through a JSON parser.
- No blank title was seen. A blank or missing one counts as a failure.
- 401 does not mean that the video is private or gone: the one above plays on its page.

**A video that oEmbed refuses** (decided by the user on 2026-12-31): after a 401, and only then, a second request reads the title from the watch page, behind the same trait and with the consent cookie that `http/youtube.rs` already sends. The title is the one of `og:title`; `<title>` is not used, since it also exists on pages that show no video. Any other failure of oEmbed (404, another status, a network error, an unusable document) makes no second request. When the watch page fails or has no such title, the consent page included, the reason is that of the watch page, and the link is saved with its URL as title. Reading the page is pure code in `youtube/`, next to the reader of channel pages.

**The other pages of YouTube** (playlists, channels) are no videos, so their title is that of the page (decided by the user on 2026-12-31). Their request also sends the consent cookie, and a page that ends on the consent site is a failure with its reason, so an item is never named after the consent page. The cookie goes to YouTube hosts only.

**Alternative**: oEmbed only, with the URL as the title of a refused video. One small request and one format, but videos that forbid embedding are common (music videos) and play normally.

### D6: `reading/` handles saved items

`read_saved_item` follows this order: `sites::opens_in_browser` → browser; `--raw` → page, copy untouched; copy and no `--refresh` → render the copy; otherwise fetch, and store only if a copy already existed. If a refresh fails, the old copy is shown with the reason. `TextSource` gains `Copy { fetched_at, reason }`, where the reason is that of a failed refresh. `Article::feed_title` becomes optional: a saved item has none, and no date of publication either. Its title is the item's, and its author the one the page names. `--raw` with `--refresh` is refused by the CLI, since a raw reading never touches the copy.

There is no fallback from a saved item to the text of its source entry: it would only work until the entry is pruned.

### D7: One default folder per kind

`DefaultFolder` pairs a kind with its name (`Unsorted`, `Saved`) and replaces the two constants. `is_default_folder`, `ensure_default_in` and `requested_or_default_in` take the kind, and the messages name the right contents. The OPML export keeps asking about the feed default only. `delete_folder` counts feeds and items in the same transaction.

### D8: CLI

- `saving/` folder: `save.rs`, `triage.rs` (`move`, `archive`, `unarchive`, `rm`).
- `list`: the scope becomes optional, with `saved` as the default.
- `mark`: IDs parse into entries or items; both kinds change in one transaction, so `store` offers a function that takes the two lists. `--kind` disambiguates `--folder`.
- `folder_flag.rs`: `find` takes the kind.

### D9: Expiry runs with the prune

`feed_sync/refresh.rs` calls `content::expire_before` right after `prune_before`, with the same "now". `DEFAULT_CACHE_TTL_DAYS = 90` is hardcoded next to it until M4, like `DEFAULT_WINDOW_DAYS`. The number of expired copies is not reported: the item is still there, and its text can be fetched again.

### D10: Entries keep a copy when they are read

`read_entry` follows the order of D6, with one difference: a page that was fetched and holds an article is always stored, not only when a copy existed.

```
video site or Wikipedia? --yes--> browser
   |no
--raw? --yes--> whole page, copy untouched
   |no
copy, and no --refresh? --yes--> render the copy
   |no
fetch, extract, render --ok--> store the copy --> show
   |fails
old copy, with the reason --> else the feed's text --> else the error
```

The copy and the read state are written in one transaction after the request. The insertion does nothing if the entry was pruned meanwhile. The feed's text is never stored as a copy, otherwise a single offline reading would hide the real article afterwards.

**Alternatives**: a 90-day clock for entries would need read entries to outlive the prune window, and longer feed lists (the user chose the entry's lifetime); caching at refresh time would download articles nobody reads (rejected by the user).

## Detailed Changes

| File | Action | Affected component | Change to make | Justification | Risks |
|---|---|---|---|---|---|
| `crates/metro-core/src/db/migrations/v002__saved_items.sql` | Create (new path) | Schema | The tables of D1 | D1 | Frozen once released |
| `crates/metro-core/src/db/migrations/mod.rs` | Modify | Runner | v002; version read under `IMMEDIATE` | D1 | First upgrade of real data |
| `crates/metro-core/src/db/{mod,rows}.rs` | Modify | Plumbing | Tests expect version 2; decoder for saved item IDs | D1 | None |
| `crates/metro-core/src/models/{saved_item,enums,mod}.rs` | Create / modify | Models | `SavedItem`, `SavedKind` | Spec | None |
| `crates/metro-core/src/store/folders.rs` | Modify | Folders | Default per kind; count of items | D7 | Rules shared with feeds and OPML |
| `crates/metro-core/src/url.rs` | Modify | Messages | "URL" instead of "feed URL" | D3 | Tests on wording |
| `crates/metro-core/src/youtube/video.rs` | Create (new path) | YouTube videos | Video ID, canonical URL | D3 | Missed URL forms |
| `crates/metro-core/src/youtube/page.rs` | Modify | YouTube pages | Title of a watch page | D5 | YouTube changes |
| `crates/metro-core/src/video/` | Modify | Video sites | `recognize` | D3 | None |
| `crates/metro-core/src/store/saved.rs` | Create (new path) | Items | Insert, find, move, archive, remove, list, mark | D3, D4 | None |
| `crates/metro-core/src/store/content.rs` | Create (new path) | Copies | Store and load for items and entries, copy from an entry to an item, expiry rule, `expire_before` | D2, D4, D9, D10 | A write that forgets the rule |
| `crates/metro-core/src/http/video_title.rs` | Create (new path) | Titles | `VideoTitles` and its implementation | D5 | YouTube changes |
| `crates/metro-core/src/reader/extract.rs` | Modify | Extraction | Title of a page without an article | D4 | None |
| `crates/metro-core/src/saving/` | Create (new path) | Save flow | `save` | D4 | Races |
| `crates/metro-core/src/reading/` | Modify | Read and open flows | Saved items, copies, refresh | D6, D10 | Regressions for entries |
| `crates/metro-core/src/feed_sync/refresh.rs` | Modify | Refresh | Expiry after the prune | D9 | Refresh pipeline |
| `crates/metro-core/src/test_utils/` | Modify | Test support | Version 1 database, `MockVideoTitles` | Tests | None |
| `crates/metro-cli/src/saving/` | Create (new path) | Commands | `save`, `move`, `archive`, `unarchive`, `rm` | D8 | None |
| `crates/metro-cli/src/{list,folder_flag,folders,lib}.rs`, `reading/` | Modify | Commands | Saved items, `--refresh`, `--kind` | D8 | None |
| `crates/metro-core/tests/saving_integration.rs` | Create (new path) | Exit criterion | Whole scenario on a file | Tests | None |

## Test Strategy

| Requirement / scenario | Component | Test type | Inputs / preconditions | Expected result | Likely location |
|---|---|---|---|---|---|
| Upgrade of a 0.2.0 database | Runner | Migration | File migrated with v001 only, with rows | Version 2, rows unchanged | `db/migrations/mod.rs` |
| Two processes upgrade together | Runner | Migration, concurrency | Two connections, one file, two threads | Both succeed | `db/migrations/mod.rs` |
| Foreign keys, IDs not reused | v002 | Persistence | Direct SQL | As specified | `db/migrations/mod.rs`, `store/saved.rs` |
| Default folders, non-empty folder | `store::folders` | Persistence | Both kinds, archived item | Refused | `store/folders.rs` |
| Duplicate links and videos | `store::saved`, `youtube::video` | Unit | Table of URL forms, invalid IDs | Same key or not | `youtube/video.rs`, `store/saved.rs` |
| Expiry of copies | `store::content` | Persistence, boundaries | Every row of D2, reached by each command; 90 days, and one second more | Kept or removed | `store/content.rs` |
| Save flow | `saving` | Persistence with mocks | New, duplicate, failure, video, Wikipedia, page without an article, entry, race | Outcome, requests, rows | `saving/` |
| Titles of videos | `HttpVideoTitles` | Contract (local server) | Canned replies, 404, invalid JSON, 401 then a watch page with and without a title | Title or reason, and the requests made | `http/video_title.rs` |
| Read, refresh, offline | `reading` | Persistence with mocks | With and without a copy, video, Wikipedia | Source, title, author, copy, marking | `reading/` |
| Copies of entries | `reading::read_entry`, `store::content` | Persistence with mocks | First and second reading, refresh, feed's text, raw, video, open, prune, removed feed | Copy or not, requests | `reading/`, `store/content.rs` |
| No article requested by a refresh | `feed_sync` | Persistence with mocks | New entries | `entry_content` empty | `feed_sync/tests.rs` |
| Expiry after a refresh | `feed_sync` | Persistence | No feed, expired copy | Removed, `pruned` = 0 | `feed_sync/tests.rs` |
| Commands and exit codes 0/1/2/3/4/5 | `metro-cli` | CLI | Mocks | Text and JSON | `metro-cli/src/saving/`, `list.rs`, `reading/` |
| Usage errors create no database | `metro-cli` | End-to-end | New arguments | No file | `test_usage_errors_create_no_database_end_to_end` |
| Exit criterion of M3 | Core | Integration | File database, local server that is then stopped | Item still readable | `tests/saving_integration.rs` |
| Live title | `HttpVideoTitles` | Live, `#[ignore]` | Network | Title of a public video | `tests/youtube_live.rs` |
| Entries, OPML export, refresh | Workspace | Non-regression | Full suite | Unchanged | Existing tests |

## Risks / Trade-offs

- [The first upgrade damages real data] → v002 only adds tables, in one transaction; tested on a version 1 file. The user's own database is tried on a copy first.
- [A link saved without a copy disappears from the web] → Accepted by the user: caching is opt-in. `archive` says when only a link is kept.
- [The page changes or becomes a paywall page that still looks like an article] → `--refresh` would replace a good copy with it. Not detectable in general; documented in the command's help.
- [A new write forgets the expiry rule] → One statement sets it from the state of the item, and a test goes through every command that changes it.
- [oEmbed refuses the videos that forbid embedding, or becomes unavailable] → The link is saved in every case. After a refusal (401) the title comes from the watch page; otherwise the URL is the title, with the reason.
- [Copies make the database grow] → Those of saved items are on request and expire, and those of entries exist only for what was read and go with the 30-day window. The size per article was measured on 2026-12-31 by the test of the exit criterion: 1,846 bytes for the copy of `test-fixtures/reading/blog-post.html`, a page of 3,355 bytes. It is a short synthetic page, so real articles are larger. Measured on 2026-12-31 with the release build on generated databases (medians of 11 to 30 runs of the whole command, on a 16-thread laptop, with the files on a tmpfs, so without the cost of a disk): `metro list` takes 4 ms with 1,000 items, half of them with a 14 KB copy, and a refresh that requests nothing and prunes 10,000 entries, 1,000 of them saved, takes 40 ms, against 8 ms with nothing to prune.
- [A saved Wikipedia article cannot be read offline] → Decided with the user; its link and title are kept.
- [An entry read late in its window loses its copy soon after] → Accepted by the user; `save --cache` keeps the article.

## Migration Plan

1. The first command of the new version upgrades the database to version 2.
2. Development databases (`metro-dev`) created with an earlier draft of v002 are deleted, as long as v002 is unreleased.
3. Rollback: version 0.2.0 opens a version 2 database, since its runner ignores newer versions. It does not show saved items, does not expire their copies, and is refused by the foreign key if it tries to delete a folder that holds items.

## Operational Summary

- **Approach**: three tables in v002, a save flow that treats a failed request as data, and one nullable date for the expiry of saved copies, and a cascade for those of entries.
- **Mandatory constraints**: v001 untouched; no lock during a request; copies only on request for saved items, and only on reading for entries; the link is never lost to a network error; tests without network or browser.
- **References**: specs `saved-items`, `content-cache`, `article-reading`, `database-migrations`, `folder-management`, `data-models`, `feeds-cli`; tasks sections 1 to 14.
- **Remaining assumptions**: none.
- **Residual risks**: copies replaced by a paywall page on `--refresh`.
