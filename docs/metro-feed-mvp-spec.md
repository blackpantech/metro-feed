# metro-feed: Product Decisions (MVP spec v0.2)

Status: first draft, decisions agreed after the Q&A round.

## 1. Vision

`metro-feed` (binary: `metro`) is a single, local-first, terminal-native app that unifies:

- **Following**: YouTube subscriptions and followed blogs/podcasts via RSS, Atom and JSON Feed.
- **Saving**: a read-it-later queue for articles and videos ("Pocket in the terminal").

One local database, one config file, one snappy TUI. No server, no account, no mandatory cloud.

## 2. Scope

### In the MVP

- Two-stage delivery: a complete **CLI first**, then the **TUI** on the same core.
- Subscribe to RSS/Atom/JSON Feed URLs, blog homepages (autodiscovery), and YouTube **channels** (URL, `@handle`, or raw `UC…` id).
- Refresh on startup, manually, and optionally on an interval.
- Save any URL, triage with folders, read/unread and archive.
- One-key push of feed entries and videos to the saved queue (without changing the entry's read state).
- Duplicate-save detection with a clear message.
- Reader mode in the terminal, offline reading from cache.
- Full-text search across saved items and entries.
- Import/export: OPML, NewPipe, Takeout, Pocket, full JSON.
- Vim-style and arrow-key navigation.
- Feed window (30 days default) with pruning; the copies of saved articles expire once read (90 days default); archived items are permanent.

### Post-MVP (V1.x)

- Pluggable sync backend(s).
- Advanced triage: bulk actions, filters, smart lists.
- Optional clipboard watcher (rejected for MVP).
- **Per-feed `hide_shorts` option** for YouTube feeds.
- **Inline image rendering in the reader** via terminal graphics protocols (Kitty, Sixel, iTerm2) where supported.
- YouTube **playlist** feeds (`playlist_id`): not in the MVP, may be revisited.
- Exposing Pocket tags in the UI/CLI (the MVP only stores them).

### Out of scope

- In-app video playback (videos always open in the browser).
- Mobile clients.
- Cloud/server mode of the app itself.
- Anything requiring Google API keys (channel RSS feeds need none).

## 3. Decision log

| #   | Topic                     | Decision                                                                                                                                                                                                           |
| --- | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 1   | Storage / "fully Rust"    | Interpreted as "no system libraries needed". **`rusqlite` with bundled SQLite + FTS5**; **`rustls`** for TLS.                                                                                                      |
| 2   | Platforms                 | Linux, macOS, Windows. CI covers all three.                                                                                                                                                                        |
| 3   | Folders                   | Feed folders and saved folders are **separate namespaces**; **flat** (no nesting).                                                                                                                                 |
| 4   | Read state coupling       | A saved item and its source entry have **independent** read state.                                                                                                                                                 |
| 5   | Content prefetch          | A copy of the article is **opt-in** for saved items (`save --cache`): by default, only the link and its title are kept. A feed entry gets a copy **when it is read**, never when it is refreshed or opened.        |
| 6   | Default folders           | `Unsorted` (feeds) and, from M3, `Saved` (saved): auto-created, neither renamable nor deletable, so items added without `--folder` always land in a predictable place.                                             |
| 7   | Unread entries vs pruning | Unread entries older than the window are **pruned too**. `prune --dry-run` previews, and a hint warns when unread items are about to expire.                                                                       |
| 8   | YouTube                   | **Channel feeds only.** No playlists in the MVP. `hide_shorts` deferred to post-MVP; Shorts are shown by default.                                                                                                  |
| 9   | Pocket import             | Archived status maps to archived. Tags are stored as metadata (not exposed). Items go to a `Pocket import` folder unless `--folder` is given.                                                                      |
| 10  | Reader images             | **No images** in the MVP (rendered as `[image: alt]`). Terminal image rendering is a post-MVP idea.                                                                                                                |
| 11  | Workspace topology        | **4 crates with dispatcher**: `metro` (bin), `metro-cli` (lib), `metro-tui` (lib), `metro-core` (lib). No `default-members`.                                                                                       |
| 12  | Schema freeze point       | A migration is frozen once a **published release** contains it, and any later change is a new migration. v001 has been frozen since v0.1.0. v002 (M3) can be revised in place until it is released.                |
| 13  | Config directory          | Uses `directories` crate, config dir name: `metro` (matches binary, not project name). Same name for the data directory. Debug builds use `metro-dev` for both, so they never touch the data of the installed app. |
| 14  | Global flags              | `--log` flag accepted from M0, inert until M1. Semantics pinned before M4.                                                                                                                                         |

## 4. Principles and non-functional targets

- **Local-first**: one SQLite file, one config file, no telemetry.
- **One core, two frontends**: `metro-core` (library) holds all logic; `metro-cli` and `metro-tui` are thin layers. Anything the TUI can do goes through a core API the CLI can also call.
- **Snappy** (budgets to validate in M7):
  - TUI first paint under 100 ms with 10k entries in the DB.
  - The UI never blocks on network or disk. Refresh runs on worker threads and reports progress through channels.
  - Refreshing 100 feeds in under 10 s on a decent connection.
  - Release binary of roughly 10 MB or less.
- **Safe by default**: all remote text is stripped of terminal control sequences before display. Fetches have timeouts, a response size cap and a redirect limit.
- **Polite networking**: conditional GET (ETag / Last-Modified), per-host concurrency limits, exponential backoff on failing feeds, configurable User-Agent.
- **Concurrent access**: SQLite in WAL mode with a busy timeout, so `metro refresh` from cron can run next to an open TUI.

## 5. Data model

| Object           | Key fields                                                                                                                                                             | Notes                                                                              |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| **Folder**       | name, kind (`feeds` or `saved`)                                                                                                                                        | Flat. Unique per (kind, name).                                                     |
| **Feed**         | url, title, site URL, kind (`rss`/`atom`/`json`/`youtube`), folder, etag, last_modified, last_fetch, error state                                                       | The `channel_id` of a YouTube feed is derived from its URL, not stored on its own. |
| **Entry**        | feed, guid, url, title, author, published, summary/content, read flag                                                                                                  | Pruned after the feed window.                                                      |
| **SavedItem**    | normalized URL, original URL, title, kind (`article`/`video`), folder (exactly one), read flag, archived flag, saved_at, source entry (optional), tags (metadata only) | Independent snapshot: pruning an entry never touches saved items.                  |
| **ContentCache** | item or entry ref, title and author given by the page, article (cleaned HTML), fetched_at                                                                              | On request for a saved item, when read for an entry (§6 Offline copies).           |

**IDs** are short stable integers with a type prefix: `fo3` (folder), `f12` (feed), `e4031` (entry), `s88` (saved item). The prefix must match exactly, so `fo3` is never read as a feed ID. JSON output carries the same prefixed strings (`"id": "f12"`), so an ID can be piped straight back into a command. The prefix removes ambiguity in `metro read <e-id|s-id>` and is easy to type and script. A bare number is rejected with a hint.

## 6. Functional behavior

### Subscriptions

- `feeds add` accepts a feed URL, a blog homepage URL (autodiscovery through `<link rel="alternate">`), or a YouTube channel URL / `@handle` / `UC…` id.
- YouTube resolution fetches the channel page, extracts the `channel_id` and builds `https://www.youtube.com/feeds/videos.xml?channel_id=…`. If scraping fails (consent wall, layout change), the user can pass the raw `UC…` id.
- Accepted YouTube RSS limits: about the latest 15 videos, no duration, Shorts mixed in.
- Duplicate subscriptions are detected by normalized feed URL or `channel_id`, and the existing feed is reported.

### Refresh

- Triggers: TUI startup (configurable), manual (`R` / `metro refresh`), optional interval while the TUI is open (`refresh.interval = "30m"`).
- Worker pool (default 8, configurable). Entry dedup order: `guid`, then `url`, then content hash.
- A 301 updates the stored feed URL. Dead feeds get an error badge and are retried with backoff. They are never deleted automatically.
- Pruning runs after each refresh: entries older than `feeds.window_days` (30 default) are dropped, based on published date, or first-seen date if missing. Unread entries are not exempt; the user is warned beforehand. The expired copies of saved items are removed at the same time.

### Saving

- `save <url>` fetches the title, then stores the link in the given folder, which must exist, or in the default one. `--cache` also keeps a copy of the article. `--no-fetch` makes no request, so it cannot be combined with `--cache`.
- The title is the one given with `--title`, else that of the entry, else that of the page or video, else the URL. A page gives its title even when it holds no article.
- The title of a YouTube video comes from the oEmbed endpoint, without an API key. When it refuses a video that forbids embedding, the title comes from the page of the video.
- A failed request never loses the link: it is saved under its URL, with the reason (exit code 0). When the copy asked for could not be made, the link is saved too, and the exit code is 5.
- URL normalization before duplicate detection: lowercase host, drop fragments and tracking params (`utm_*`, `fbclid`, …), strip trailing slashes, canonicalize YouTube (`youtu.be/ID`, `watch?v=ID`, `shorts/ID`, `live/ID` and `embed/ID` all become `watch?v=ID`). The item keeps the URL as first given, which is the one that is opened.
- **Duplicate**: no new item is created. The existing item is kept, moved if `--folder` was given, renamed if `--title` was given, and given a copy if `--cache` was given and it has none. The user is told where it lives and its state, in both CLI and TUI.
- Saving a feed entry (`s` in the TUI, `metro save e123`) creates a SavedItem linked to the entry, with its link and title, and **does not change the entry's read state**.
- An item belongs to exactly one folder and can be moved at any time.
- Archive is a flag: archived items leave the default saved list, and the copy of one that has a copy becomes permanent. Archiving makes no request: without a copy, only the link is kept, and the user is told so.

### Reading

- Reader mode: fetch, extract main content (readability), convert to wrapped plain text with a numbered link list. Code blocks and simple tables are rendered, images become `[image: alt]`.
- The author shown is the one the feed gives, else the one the page names.
- **Fallback to the feed's text**: when the page of an entry cannot be fetched, is not HTML or holds no article, and the entry has no copy, its content from the feed is shown, else its summary, with a note that says why. A saved item has no such fallback, even when it was saved from an entry.
- `--raw` shows the whole page instead of the extracted article, and never the feed's text. It neither uses nor changes the copy.
- Offline: show the copy; with no copy, the feed's text of an entry; with neither, an explicit error.
- A saved item is shown under its own title, without a feed or a date of publication.
- Videos are never rendered: `read` or `Enter` opens the default browser. A video site is recognized from the URL alone, without a flag. YouTube is the first one, and others can be added.
- Wikipedia opens in the browser like a video, because the extraction loses sections of its articles.
- Only `http` and `https` links are opened in the browser. When no browser can be launched, the error gives the URL.
- Reading or opening an unread entry or saved item marks it read (`--no-mark` or a config option disables this). An entry or an item that could not be shown keeps its state.

### Offline copies

- A copy is the article of the page, with the title and the author that the page gives. The text of a feed is never stored as one.
- **Saved item**: a copy is only made on request (`save --cache`). It is kept while the item is unread, for 90 days once it became read, and for good while it is archived. Reading the item again does not restart the 90 days. Marking it unread stops them, and the next reading starts a full period, as does unarchiving a read item or adding a copy to one. Only the copy expires, never the item.
- **Feed entry**: a copy is made when the entry is read, without a flag. It is removed with the entry, by pruning or with its feed. Refreshing feeds never downloads an article, and opening an entry in the browser stores nothing.
- `save <e-id> --cache` gives the saved item the copy of the entry, if it has one, without a request. This is how the article of an entry is kept after the entry is pruned.
- `read` shows the copy first, without a request, with its date. `--refresh` downloads the page again and replaces the copy. If that fails, the old copy is shown with the reason.
- Videos and Wikipedia articles open in the browser, so they never have a copy.

### Search

Full-text (FTS5) over saved items (title, URL, cached content) and entries (title, summary, cached content), scoped with `--in saved|entries|all` and `--folder`.

### Import / export

| Format                                         | Import               | Export |
| ---------------------------------------------- | -------------------- | ------ |
| OPML (feeds and folders)                       | Yes                  | Yes    |
| NewPipe subscriptions JSON                     | Yes                  | No     |
| Google Takeout `subscriptions.csv`             | Yes                  | No     |
| Pocket export (CSV, legacy HTML)               | Yes (migration tool) | No     |
| Full JSON (feeds, folders, saved items, state) | Yes (restore)        | Yes    |

Pocket and full JSON arrive in M4.

Imports are idempotent (duplicates skipped and reported), support `--dry-run`, and print a summary (added / skipped / failed).

- Feed imports work like `feeds add`: every new feed is fetched before anything is written, so its real kind and entries are stored at once. Duplicates are not requested. A dry run makes the same requests and writes nothing.
- A feed that cannot be fetched is rejected and reported as failed, and the others are still imported (exit code 5). Running the import again retries it.
- The titles of the file are kept. The feed's own title is used only when the file has none.

### Folder name resolution

Because feed and saved folders are separate namespaces, `--folder <name>` is resolved by command context: feed commands (`feeds`, `view`, `refresh`, `list feeds|unread`) use feed folders; save commands (`save`, `move`, `list saved|archived`) use saved folders. For commands that can span both (`mark`, `search`, `folders`), the name is looked up in both kinds, and `--kind feeds|saved` disambiguates when it matches both.

## 7. CLI reference

**Global flags**: `--db <path>`, `--config <path>`, `--json` (machine output), `--no-color`, `-q/--quiet`, `-v/--verbose`, `-V/--version`, `-h/--help`.

**Exit codes**: `0` ok, `1` generic error, `2` usage error, `3` not found, `4` network error, `5` partial success (some feeds failed to refresh or to import, or a link was saved without the copy asked for).

**Output**: plain text, one record per line, tab-separated when piped. `metro read` prints an article, on several lines. `--json` gives structured output (NDJSON for lists).

```
metro                                     TUI (prints help until the TUI milestone)

# Feeds
metro feeds add <url|@handle|UC-id> [--folder <n>] [--title <t>] [--dry-run]
metro feeds list [--folder <n>]           tree without the flag, flat list with it
metro feeds remove <f-id>... [--keep-entries]
metro feeds move <f-id>... --folder <n>
metro feeds rename <f-id> <title>
metro feeds info <f-id>                   URL, last fetch, errors, entry counts
metro refresh [<f-id>...] [--folder <n>] [--jobs <n>]

# Folders
metro folders list [--kind feeds|saved]
metro folders add|rename|remove <name> [--kind feeds|saved]
                                          remove refuses non-empty folders unless --move-to <n>

# Reading
metro view <f-id> [--unread] [--limit <n>]
metro read <e-id|s-id> [--refresh] [--raw] [--width <n>] [--no-mark]
                                          --refresh downloads the page again and replaces the copy
                                          --raw prints the whole page, not only its article
metro open <e-id|f-id|s-id> [--no-mark]   open in the default browser (for a feed, its site)
metro mark <read|unread> <e-id|s-id>... | --feed <f-id> | --folder <n> [--kind feeds|saved] | --all
                                          --all marks every feed entry, and no saved item

# Saving
metro save <url|e-id> [--folder <n>] [--title <t>] [--cache] [--no-fetch]
                                          --cache also keeps a copy of the article
metro list [saved|unread|archived|feeds] [--folder <n>] [--limit <n>] [--sort date|title]
metro move <s-id>... --folder <n>
metro archive <s-id>...
metro unarchive <s-id>...
metro rm <s-id>...

# Search
metro search <query> [--in saved|entries|all] [--folder <n>] [--limit <n>]

# Data
metro import <file> [--format auto|opml|newpipe|takeout|pocket|json] [--folder <n>] [--dry-run]
                                          pocket and json arrive in M4
metro export [feeds|saved|all] [--format opml|json] [-o <file>]
                                          feeds → OPML by default; saved/all → JSON
                                          M2 offers feeds and opml only; saved, all and json arrive in M4

# Maintenance
metro prune [--dry-run]                   apply window and cache TTL now
metro config path|get <key>|set <key> <val>|edit
metro completions <bash|zsh|fish|powershell>
metro doctor                              DB integrity, config check, network sanity
```

Notes:

- `metro list feeds` is an alias of `metro feeds list`.
- `metro list` alone means `metro list saved`. `metro list unread` lists unread feed entries.
- Lists have no default limit: `view` and `list` print every matching row unless `--limit <n>` is given. The limit keeps the newest rows, whatever the sort. `metro list feeds` has neither `--limit` nor `--sort`.
- Default folders: `metro save` without `--folder` uses `Saved`; `metro feeds add` without `--folder` uses `Unsorted`.
- `metro import` of Pocket data (M4) defaults to the `Pocket import` saved folder.

## 8. TUI sketch (stage 2)

- **Layout**: sidebar (Unread / Saved / Archive / feed folders / saved folders), item list, preview or reader pane. The reader can go full-screen.
- **Keys** (vim + arrows): `j/k` or ↑/↓ move, `h/l` or ←/→ change pane, `g/G` top/bottom, `Space/b` page, `Enter` open (reader or browser), `o` browser, `s` save, `m` move to folder, `a` archive, `r` toggle read, `R` refresh, `/` search, `n/N` next/prev unread, `?` help, `q` quit.
- **Concurrency**: the UI thread only renders and handles input; workers report through channels.
- Duplicate saves, expiring unread items and offline state are surfaced as non-blocking notifications.

## 9. Proposed crates

| Purpose               | Crate                                                    |
| --------------------- | -------------------------------------------------------- |
| CLI                   | `clap` (+ `clap_complete`)                               |
| TUI                   | `ratatui` + `crossterm`                                  |
| HTTP                  | `ureq` + `rustls`, with a worker pool (no async runtime) |
| Storage, search       | `rusqlite` (bundled SQLite, FTS5)                        |
| Feed parsing          | `feed-rs` (RSS, Atom, JSON Feed)                         |
| HTML / extraction     | `scraper`, `dom_smoothie` (readability), `html2text`     |
| Bounded HTML parse    | `html5ever`, `dom_query`                                 |
| Text                  | `encoding_rs`, `icu_normalizer`, `unicode-width`         |
| Terminal width        | `terminal_size`                                          |
| OPML / XML / CSV      | `quick-xml`, `csv`                                       |
| Serialization, config | `serde`, `serde_json`, `toml`                            |
| Time, paths, browser  | `jiff`, `directories` (or `etcetera`), `open`            |

## 10. Milestones

**M0, Foundations.** Cargo workspace (`metro`, `metro-cli`, `metro-tui`, `metro-core`), migration runner (hand-rolled, no external crate), config loading with `directories` crate, error types with exit codes, test utilities (`test-utils` feature), CI (fmt, clippy -D warnings, tests on Linux/macOS/Windows). Global flags `-v/--verbose` and `--log` accepted but inert. `doctor` command deferred to M1.
_Exit: `metro --version` and `metro --help` work; `metro` (no args) prints TUI stub; workspace builds and all tests pass on all three OSes; migration runner proven by tests against synthetic migrations; config loading tested (defaults < TOML < CLI precedence); database `open()` applies WAL, busy_timeout, foreign_keys, all tested._

**M1, Feeds core.** Folders, `feeds add/list/remove/move/rename/info`, fetching and parsing, autodiscovery, threaded `refresh` with conditional GET and backoff, 30-day pruning, `view`.
_Exit: 50 feeds subscribed and refreshed in parallel; a second refresh is nearly free (304s)._

**M2, YouTube and subscription import/export.** `@handle` and channel resolution, OPML import/export, NewPipe and Takeout import, `--dry-run` and summaries.
_Exit: a real NewPipe or Takeout subscription list migrates in one command._

**M3, Saving and reading.** `save` with title fetch, URL normalization and duplicate handling, saved folders, archive, move, rm, `list`, `mark`, content extraction and offline copies (on request for saved items, automatic for entries that are read; expiry, archive exemption), `read` and `open`, offline behavior.
Delivered by two changes: reading feed entries first (`read`, `open`, `mark`, `list unread|feeds`), then saving, which also brings the offline copies.
_Exit: save with `--cache`, read offline, archive, and survive a prune._

**M3.5, CLI completeness.** Items from §6–§7 deferred from M1: `folders remove --move-to <n>` (move a non-empty folder's feeds, then delete it), `feeds remove --keep-entries` (keep entries after unsubscribing; if this needs a schema change, it goes into v002 while M3 is unreleased, or else into a v003), a duplicate `feeds add --folder <n>` moves the existing feed instead of only reporting it, a tree view for `feeds list` without `--folder` (human output only; piped and `--json` output stay flat), a `301 Moved Permanently` answer during refresh updates the stored feed URL (§6 Refresh; skipped when the new URL is already subscribed), and the global flags `--config <path>`, `--no-color` (also honors `NO_COLOR`) and `-q/--quiet`.
Note: every sort by name or title must ignore accents as well as case, so that feeds, folders, entries and saved items share one sorting strategy: "apple", "Éclair", "Zebra". The title sort of `metro list` already does this for entries and saved items (M3); still to change are the feed list, the folder list and the order of the OPML export, which only ignore the case of ASCII letters. This is about sorting only: how folder names are compared to find duplicates does not change.
Note: pages built on purpose can still be slow to read. About 10 MB of text inside hundreds of nested blocks keeps `metro read` and `metro save --cache` busy for up to about 24 seconds (measured before 0.3.0, which was released with this known limit). Find a limit on nesting, or on the amount of text times its depth, that leaves the reading of ordinary pages unchanged. Very long titles, the other cause of slow pages, are already cut since 0.3.0.
_Exit: every command and flag of §7 for feeds and folders behaves as specified, before the CLI 1.0 surface is frozen in M4._

**M4, Search and CLI 1.0.** Full-text search, Pocket import, full JSON export/import, `--json` everywhere, exit codes, completions, `prune`, `config`, man page and docs.
Note: `clap_complete` was removed from the dependencies while unused; consider adding it back to `metro-cli` if `metro completions` needs it to generate the shell scripts.
_Exit: CLI-only release (v0.5), usable daily and scriptable._

**M5, TUI shell.** Layout, navigation, lists, background refresh with progress, mark read, save, move, archive, folder management, help overlay.
_Exit: a full triage session without leaving the TUI._

**M6, TUI reader and search.** Reader pane (scroll, link list, open link), search UI, offline indicators, duplicate-save notifications, optional refresh interval, theming basics.
_Exit: feature parity with the CLI._

**M7, Hardening and release (v1.0).** Performance pass against the budgets, large-DB tests (50k entries), parser fuzzing, packaging (cargo, binaries, Homebrew/AUR), README and demo.
Note: a web page built to be slow can still take about 6 seconds to extract (M3). The limits of the reader bound its memory (about 130 MB for these pages) and prevent a crash, but only the parse has a time limit; the extraction has none. The slowest pages known, in a release build: 480 nested `<font>` elements with 700 attributes each, followed by about 159 images with 1,000 each (5.8 MB, 6.0 s), and 499 images with 1,000 attributes each, every one followed by a `<noscript>` image (about 9 MB, 5.4 to 6.4 s). Look for slower ones with the fuzzing, then decide whether to lower the limits on attributes or to limit the time of the extraction. Ordinary pages are not concerned.

## 11. Post-MVP backlog

1. Pluggable sync backend(s).
2. Bulk actions, filters, smart lists.
3. Optional clipboard watcher.
4. YouTube `hide_shorts` per-feed option.
5. Inline image rendering in the reader (Kitty / Sixel / iTerm2 protocols, with graceful fallback to `[image: alt]`).
6. Pocket tags exposed and searchable; tag-based filtering.
7. YouTube playlist feeds (revisit).

## 12. Open items to revisit

- Validate the performance budgets in M0/M1 with a synthetic 10k-entry DB.
- Confirm `ureq` + `rustls` handles all target feeds and sites. Fall back to another blocking client if needed.
- ~~Check `dom_smoothie` extraction quality on a sample of real blogs early in M3.~~ Done: good on blogs, but it loses sections of Wikipedia articles, which open in the browser instead (§6 Reading).
- Decide the exact TUI theming and config keys during M5.
