# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Workspace

- **Rust workspace**, edition **2024**, resolver 3. No `default-members`; `cargo build` without args builds all four crates.
- Crates: `metro-feed` (dispatcher bin in `crates/metro/`, published under that name because `metro` is taken on crates.io; its `[[bin]]` is still `metro`), `metro-cli` (lib), `metro-tui` (lib), `metro-core` (lib — all product logic).
- `metro` binary routes: no args → `metro_tui::run()`, any argv → `metro_cli::run()`.
- Sibling crates are declared once in `[workspace.dependencies]` with `path` plus an exact `version = "=X.Y.Z"` pin (required for crates.io). A version bump edits `package.version` **and** those three pins in the root `Cargo.toml`.
- `metro-core` is an optional dep of `metro-feed` and `metro-tui`. `metro-feed`, `metro-cli`, and `metro-tui` all expose a `test-utils` feature that pipes through to `metro-core/test-utils`.

## Commands

```sh
# Formatting
cargo fmt --check
cargo +nightly fmt --all -- --config imports_granularity=Crate,group_imports=StdExternalCrate   # import layout: one `use` per crate, grouped std / external / crate (nightly-only options; stable `cargo fmt --check` accepts the result)

# Linting (CI hard fails on both)
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features test-utils -- -D warnings   # lints test-utils-gated code too

# Tests (CI runs both)
cargo test --workspace
cargo test --workspace --features test-utils        # includes #[cfg(feature = "test-utils")] gates

# Subsets
cargo test -p metro-core                                     # one crate
cargo test -p metro-core --features test-utils folders::     # one module (DB-backed tests need the feature)
cargo test -p metro-core --features test-utils -- feeds::tests::<test_name> --exact   # one test
cargo test -p metro-core --features test-utils --test refresh_integration   # one integration target
cargo test --workspace --features test-utils -- --ignored   # network-dependent tests (`youtube_live`, and one in `refresh_integration`)

# Apply-change finishing sequence (from openspec/config.yaml):
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --release --features test-utils
cargo clippy -- -W clippy::pedantic

# Documentation: no warning allowed, with or without private items
cargo doc --no-deps --workspace
cargo doc --no-deps --workspace --document-private-items
```

## Architecture

All product logic lives in `metro-core`; `metro-cli` and `metro-tui` are thin frontends over it ("two frontends, one core", zero duplicated logic). `metro-cli` implements `folders`, `feeds`, `refresh`, `view`, `list`, `read`, `open`, `mark`, `save`, `move`, `archive`, `unarchive`, `rm`, `import`, and `export` (one module per command family: `reading/` for `read`, `open` and `mark`, with `id.rs` for the ID of an entry or a saved item, `saving/` for `save` (`save.rs`) and for `move`, `archive`, `unarchive` and `rm` (`triage.rs`), `data/` for the last two; `view` is in `refresh.rs`; plus shared `output.rs`, whose `Output::text` prints text of several lines, `folder_flag.rs`, the optional `--folder` of `feeds`, `refresh`, `list`, `mark` and `save`, `terminal.rs`, the width of a text, and `progress.rs`, the stderr progress line of `refresh` and `import`), with global `--json` (NDJSON for lists) and `--db <path>` flags; it only maps flags to core calls and renders results. `metro-tui` is a stub that prints `"TUI arrives in M5, use \`metro --help\`"`.

### metro-core modules

- **`config.rs`** — config loading. Config directory name is `metro` (not `metro-feed`), resolved via the `directories` crate → `$XDG_CONFIG_HOME/metro` on Linux, `~/Library/Application Support/metro` on macOS, `%APPDATA%/metro` on Windows. Debug builds use `metro-dev` instead of `metro`, for the data directory (the database) as well (`APP_DIR_NAME`).
- **`error.rs`** — single `MetroError` enum; the variant determines the process exit code (`Usage` for bad input/URLs, `NotFound`, `Network` for transport/HTTP failures, `Generic` for unparsable bodies, `PartialSuccess`). Pick variants accordingly — they are user-visible contracts.
Modules are grouped by concern, with one-way dependencies `interchange/` → `feed_sync/` → `http/` / `parse.rs` / `store/` → `db/` / `url.rs` / `html/` / `video/` / `youtube/` / `models/`, `reading/` → `browser/` / `http/` / `reader/` / `sites/` / `store/`, and `saving/` → `http/` / `reader/` / `sites/` / `store/`, with `sites/` → `video/` → `youtube/`:

- **`db/`** — plumbing only: `open()` / `open_in_memory()` plus the migration runner. `rusqlite` with `bundled` SQLite + `fallible_uint` feature (`u64` as SQL parameters and columns). Connections always enable WAL, 5s busy timeout, and FK enforcement. `db/rows.rs` holds the shared row-id/timestamp decoders (`feed_id_from_row_id`, `folder_id_from_row_id`, `timestamp_from_row`), and `db/clock.rs` the current time as it is stored (`now_unix`).
  - Migration runner is hand-rolled (no external crate): the `user_version` pragma tracks the version; migrations are embedded SQL strings, each executed in an `IMMEDIATE` transaction that reads the version again, so that two processes can upgrade one database at the same time.
  - `v001__init.sql` defines `folders`, `feeds`, `entries` (feeds → entries cascade on delete). `v002__saved_items.sql` defines `saved_items`, `saved_content` (their copies) and `entry_content` (the copies of entries); a folder that holds items cannot be deleted, and copies cascade with their owner. Callers must pass an already-migrated connection.
  - **A released migration is frozen**: once a published release contains it, never edit it, and add a new migration instead. v001 is frozen. v002 can be edited in place until a release contains it; delete the `metro-dev` database after such an edit.
- **`models/`** — plain data types (`Folder`, `Feed`, `Entry`, `SavedItem`), enums (`FolderKind`: feed folders vs saved-item folders; `FeedKind`; `SavedKind`: article or video), and typed ID newtypes (`FolderId`, `FeedId`, `EntryId`, `SavedItemId`) that display/parse with a prefix (`fo3` folder, `f12` feed, `e4031` entry, `s3` saved item; the prefix must match exactly, so `fo3` is never a feed ID). In JSON they serialize as the same prefixed strings (`"id":"f12"`), so IDs from `--json` output can be passed back as CLI arguments. Use the typed IDs, never raw `u64`, across APIs.
- **`store/`** — persistence plus the product rules on it (not plain CRUD; deliberately not named "repositories", since there is no storage abstraction behind it).
  - **`folders.rs` / `feeds.rs`** — free functions taking `&Connection` (reads) or `&mut Connection` (writes). Every mutation runs in an `IMMEDIATE` transaction so check-then-write sequences are atomic across processes. Folder names are case-insensitive (ASCII only), limited to `MAX_FOLDER_NAME_BYTES` (shared with the OPML parser), and creation is idempotent; folder deletion refuses folders that hold feeds, because the cascade would otherwise destroy them and their entries, or saved items, archived ones included. Each kind has one default folder (`DefaultFolder`: `Unsorted` for feeds, `Saved` for saved items), created on first use, which can be neither deleted nor renamed. `get_feed_info` exposes `last_error_at` alongside `error_state`. Feed dedup key: `feeds::normalize_feed_url` (`url::normalize_url`, then the canonical URL for a YouTube channel feed); use it for every feed URL stored or compared. `find_feed_by_url` is the only duplicate lookup: it also matches by channel id the channels that v0.1.0 stored under another URL. `FeedInfo::channel_id` is derived from the URL, there is no column.
  - **`saved.rs`** — the reading queue: `get_item`, `list_items`, `move_items`, `archive_items`, `unarchive_items`, `remove_items` and `mark`, all or nothing on several IDs, and `mark_entries_and_items` for both kinds at once. Dedup key: `normalize_saved_url` (`url::normalize_url`, or the canonical URL of a video); the item keeps the URL as given, which is the one to open. The ID of a removed item is never reused.
  - **`content.rs`** — the offline copies: the cleaned HTML of an article with the title and author of its page, never the text of a feed. The copy of an entry lives as long as the entry. The copy of a saved item expires `DEFAULT_CACHE_TTL_DAYS` (90) after the item became read, and never while it is unread or archived. `update_expiry` is the only code that applies this rule: **every write that changes the read or archived state of an item, or stores its copy, calls it in the same transaction**.
  - **`prune.rs`** — `prune_before` deletes entries older than the window (`published`, else `first_seen`), and their copies by cascade; `window_cutoff` is the single source of the cutoff, shared with the insert-time skip through `EntryWindow` (insertion time and cutoff, always passed together).
  - **`entries.rs`** — `get_entry`, the lists (`list_feed_entries` for `metro view`, `list_unread_entries` for `metro list unread`) and `mark`, over `mark_in`, the only function that changes the read state of an entry. Lists are newest first and return every entry unless a limit is given; the limit keeps the newest entries whatever the sort.
- **`http/`** — network transport, **no DB access**.
  - **`client.rs`** — `Fetcher` does HTTP via `ureq` with conditional GET (ETag / Last-Modified), timeouts, body cap, redirect limit, then hands the body to `parse::parse_feed`. Recording `error_state` / `last_error_at` on the feed row is `feed_sync`'s job.
  - **`discovery.rs`** — `HttpDiscoverer` (behind the `FeedDiscoverer` trait) makes **one** request and classifies the body whatever its `Content-Type`: parsed as a feed first (`Discovery::Feed`, reused as the subscription fetch), else scanned as HTML for `<link rel="alternate">` (`Discovery::Link`).
  - **`page.rs`** — `HttpPages` (behind the `PageFetcher` trait) downloads the page of an entry or of a link to save, refuses what is not HTML before its body, and decodes it. Pages of YouTube, and only them, are requested with the consent cookie, and ending on the consent page is an error.
  - **`youtube.rs`** — `HttpChannelResolver` (behind the `ChannelResolver` trait) finds the channel id of a handle or legacy name with one channel page request.
  - **`video_title.rs`** — `HttpVideoTitles` (behind the `VideoTitles` trait) asks YouTube's oEmbed endpoint for the title of a video, and the page of the video only after a `401` (embedding forbidden).
- **`parse.rs`** — `parse_feed` normalizes RSS / Atom / JSON Feed bytes via `feed-rs` into `FeedMetadata` + `FetchedEntry` (a missing summary falls back to the media description). No I/O.
- **`url.rs`** — `normalize_url` (generic, knows nothing about YouTube), `url_origin` (placeholder title / site URL) and `parse_http_url` / `is_http` (the check of every URL to request). No I/O.
- **`html/`** — walk through the elements of a page (`elements`) and comparison of their attributes (`has_token`, `matches_media_type`), shared by autodiscovery and the YouTube page reader; `decode.rs` turns the bytes of a page into text (`decode_page`: byte order mark, header, declaration in the page, UTF-8, windows-1252). No I/O.
- **`youtube/`** — every YouTube rule, no I/O: `ChannelId`, `classify_input` (what the user typed), canonical feed and page URLs, `extract_channel_id` (page markers, their order, and the ids never to use), `VideoId` (`video.rs`: the id in every form of a video link, and its one canonical URL), `extract_video_title`, `is_youtube_page` (`site.rs`, the hosts that open in the browser).
- **`video/`** and **`sites/`** — which links open in the browser instead of being rendered, and which video a link shows, from the URL alone. No I/O. `reading/` and `saving/` only ask `sites::opens_in_browser`, which covers every video site (`video::is_video_site`) and Wikipedia; such a link never has a copy. `video::recognize` (`identity.rs`) gives the canonical URL of a video, which decides the kind and the duplicates of saved items: a playlist is on a video site but is no video. To add a video site: a function on its hosts, called in `is_video_site`, and one that finds its videos, called in `recognize`. To add another site: a file in `sites/`, called in `opens_in_browser`. Test both with look-alike hosts; no command changes. The steps are in the docs of each `mod.rs`.
- **`reader/`** — HTML to article (`extract_article`, over `dom_smoothie`), to the title alone (`page_title`, for a page without an article) and to terminal text with numbered links (`render`, over `html2text`). No I/O. Pages and feeds can be hostile: all HTML goes through the one bounded parse of `document.rs`, and never straight to another parser. `render_feed_text` is the only entry point for the text of a feed (HTML or plain). The text has no control character but the line break.
- **`browser/`** — `open_link`, the only caller of the `Browser` trait, refuses anything but `http(s)`; `SystemBrowser` is the real browser.
- **`reading/`** — the flows of `metro read` and `metro open`: `read_entry` (browser, else copy, else page, else the feed's text), `read_saved_item` (the same, without the feed's text), `open_entry`, `open_saved_item`, `open_feed_site`. `text.rs` has the steps that both readings share. An article extracted from the page of an entry is always stored as its copy; reading a saved item only replaces a copy that it has, on a refresh. The raw option neither uses nor changes a copy. An entry or an item is marked read once it was shown, never after a failure.
- **`saving/`** — the flow of `metro save`: `save` (checks, then one `IMMEDIATE` transaction that creates the item or changes the existing one; if the title or the article is missing, it is rolled back, the network is asked with no lock held (`lookup.rs`), and the transaction runs again). A failed request is data in `SaveOutcome`, not an error: the link is always saved. `validate_save_input` is the check without a database.
- **`feed_sync/`** — everything that writes fetched data into the DB. `refresh_feeds` (`refresh.rs`): scoped `std::thread` worker pool (`pool.rs`, default 8, shared with imports) behind the `FeedFetcher` trait (`fetcher.rs`), single DB writer (`writer.rs`, one `IMMEDIATE` transaction per feed), backoff skip, progress channel, post-refresh prune, then the expiry of copies (not counted in the report). A refresh never requests an article. Retry schedule lives in `backoff.rs` (`next_retry_at`). Entry dedup (`dedup.rs`, guid → url → content hash) is scoped **per feed** (`UNIQUE(feed_id, guid)`). Entries already outside the prune window are never inserted. `subscribe.rs` has `subscribe_feed` / `subscribe_url` (fetch at add time, so the real kind and title are stored at once and dead URLs fail fast; `subscribe_url` also routes YouTube channel input). Every newly fetched feed is stored through `writer.rs` (`new_feed_metadata`, then `insert_fetched_feed`). A YouTube channel feed always has kind `youtube`, decided by its URL, since its document is plain Atom.
- **`interchange/`** — import and export of subscriptions.
  - **`formats/`** — one pure parser per format (`opml/`, `newpipe.rs`, `takeout.rs`) and the OPML writer (`opml/writer.rs`). An unusable entry is an `ItemFailure`; a damaged file is refused as a whole, never half imported. Messages must never quote the file raw: escape its control characters (`text::escape_controls` or `{:?}`).
  - **`detect.rs`** — `detect_format` (by content, never by file name) and `parse_import`.
  - **`import.rs`** — `import_feeds`: plan (reads), fetch every new feed with no lock held, then write in one `IMMEDIATE` transaction, rolled back for a dry run. The file's title wins; unfetchable feeds are rejected.
  - **`export.rs`** — `export_feeds_opml`: read-only, deterministic order.
  - **`export_file.rs`** — `export_feeds_to_file`: atomic replacement of the target file, which is never the database or one of its side files.

Module-level `//!` docs in each file document semantics and design decisions in detail; read them before modifying a module.

## Code cleanliness

- Keep a clean architecture. Follow SOLID principles.
- Document extensively the code to preserve knowledge and guide coding agents.
- **One definition per rule.** A check, a query, a limit or an error message exists once, in the lowest layer that needs it, and everything else calls it (`feeds::ensure_feed_exists`, `folders::check_name_length`). Search the workspace before writing one. When you extract a shared function, search again and replace **every** copy, not only the two you noticed.
- **Clean data once, where it enters.** The parser or the constructor turns a blank or invalid value into `None` or an error (`parse::non_blank`), and the field's doc states the guarantee. The code that consumes the value does not check again.
- **No public function that only tests call.** Test the function production uses. What only tests need goes in `test_utils` or a `#[cfg(test)]` module; everything else gets the narrowest visibility that works.
- **No error that cannot happen.** Prefer an API that cannot fail to handling and documenting an impossible error.
- **Usage errors never create files.** A CLI command reports every error it can find without the database before opening it: the `check` of its command family, called by `dispatch`, runs the core's own rules (`folders::validated_name`, `feed_sync::validate_subscribe_input`, `saving::validate_save_input`). A new argument with a rule is added to `check` and to `test_usage_errors_create_no_database_end_to_end`.
- **Imports**, in production code and tests alike:
  - Never write inline `crate::…` / `super::…` paths in the middle of a file (in function bodies, signatures, type annotations or expressions). Import everything with a `use` at the top of the file, or at the top of a `mod tests` block. The `use crate::…` / `use super::…` lines themselves are fine.
  - **Functions**: import the parent module and call through it, so the call shows where the function lives: `use crate::db;` then `db::resolve_path()`, not `resolve_path()`. The same goes for `std` and external crates (`use std::fs;` then `fs::read()`).
  - **Structs, enums, traits, type aliases and constants**: import the item itself and use its bare name: `use crate::models::Entry;` then `Entry { .. }`, not `models::Entry { .. }`. Enum variants and associated items keep their type prefix (`FeedKind::Youtube`, `Entry::new()`).
  - Exception: a function defined in the same file is called by its bare name. This includes the functions a `mod tests` block reaches through `use super::*;`.
  - Generic names (`Result`, `Error`, `Builder`) would be ambiguous or unclear on their own. Either keep their module prefix (`fmt::Result`, `io::Error`, `rusqlite::Error`) or import them with an alias (`Builder as ThreadBuilder`).
  - No `use` inside function bodies: put test helper imports at the top of the `mod tests` block.
  - Doc links follow the call style: ``[`url::normalize_url`]``, not ``[`normalize_url`]``. The docs of a public item only link to public items: write a private one as plain code (`` `window_cutoff` ``).
- Avoid using `.clone()`.
- No `.unwrap()` in production code. Catch all errors to avoid panics and crashes.
- Never reference tickets (`T-07`, `docs/tickets/…`) or OpenSpec design decision IDs (`D6`, "design decision D11", "open question 1") or task numbers ("task 14.2", a "8.1" section heading) in code, comments, docs, or tests. Tickets are temporary local files that are never pushed, and decision numbers are scoped to one change's `design.md` (archived afterwards), so both become dangling references. Write a short summary of the rule or rationale inline instead (e.g. "`last_fetch` is success-only, so `IS NULL` means never fetched" rather than "(D6)"). Spec references (`spec §4`, "`backoff` spec") are fine: specs are committed.
- After editing a comment, rewrap its whole paragraph at 80 columns: `cargo fmt` does not do it.
- Specs in `openspec/specs/` describe behaviour ("pruning runs with a 30-day window"), not the signature of an internal function, which a refactor would make wrong.

## Module layout

Rules for adding new code (existing single-file modules such as `url.rs` and `parse.rs` stay as they are; moving them is a separate refactor commit):

- **A new area of the code is a folder with a `mod.rs`** (`youtube/mod.rs`, not `youtube.rs`). Adding one file to an existing folder is fine (`http/youtube.rs`).
- **`mod.rs` is thin**: only the `//!` module docs, the `mod` declarations, and `pub use` re-exports. No logic and no types (shared types go in their own file, e.g. `model.rs`).
- **One file per job** inside the folder. Sub-files are private (`mod channel;`) and the public API is re-exported from `mod.rs` (the `feed_sync/mod.rs` style), so callers write `youtube::ChannelId`, never `youtube::channel::ChannelId`.
- **Keep the layering**: network access only in `http/`, launching a browser only in `browser/`, database access only in `store/` or in the one file of a folder that drives it (e.g. `interchange/import.rs`). Pure code (parsing, normalization, identifiers) lives in folders or files with no I/O, such as `youtube/`, `reader/` or `interchange/formats/`.
- **Tests stay inline** in each file (`#[cfg(test)] mod tests`). A folder gets a sibling `tests.rs` only when its tests grow large (`feed_sync/tests.rs`).
- **Fixtures are grouped by area** in `test-fixtures/<area>/` (`test-fixtures/youtube/`, `test-fixtures/import/`) and loaded with `test_utils::load_fixture("<area>/<file>")`. The original top-level fixtures stay where they are.
- **The same rules apply to `metro-cli`**: a command family with several commands is a folder (`data/mod.rs` with `import.rs` and `export.rs`, `saving/mod.rs` with `save.rs` and `triage.rs`).

## Test conventions

- The `test-utils` feature gates the shared helpers of `metro_core::test_utils`: `test_conn()` (a migrated in-memory database), `open_version_1` (a database file as the versions before saved items left it, to test upgrades), `insert_saved_item`, `TempPath` (a unique path for an on-disk database or any file, removed on drop with SQLite's side files), `TempDir`, the fixture helpers (`load_fixture("atom.xml")` reads a file from `test-fixtures/` as bytes), the mock network (`MockFetcher`, `url_fetcher` when only the URL matters, `MockResolver`, `MockPages`, `MockVideoTitles`), the builders of its answers (`modified`, `entry`, …) and the mock browser (`MockBrowser`; no test may launch the real one). Use them in every crate instead of writing a local copy, and never a fixed file name in the temporary directory: several test processes can run at once. Tests of one process run in parallel too, so a name made from the process id is not unique: a test that exports to a file does it in its own `TempDir`.
- **A new test must be able to fail**: break the line it covers, see it fail, then restore the line. Every documented guarantee (a sort order, a blank value ignored, a range of statuses) has such a test.
- DB-backed test modules (`db`, `db/migrations`, `store/*`, `feed_sync`, `reading`, `saving`, …) are gated by `#[cfg(all(test, feature = "test-utils"))]`, so they silently run zero tests without `--features test-utils`. Pure modules (`models`, `error`, `config`, `http/client`, `parse`, `url`, `html/`, `youtube/`, `video/`, `sites/`, `reader/`, `interchange/formats`, `feed_sync/backoff`) use plain `#[cfg(test)]`, with a gated `fixture_tests` module where they need fixtures. Sample feed strings shared by the parser and HTTP tests live in `parse::samples`, and the URLs of the sample YouTube channel in `youtube::samples`. CLI tests read the output of a command with `output::capture`, and parse a command line with `command_line::try_parse`.
- **Mock HTTP**: no mock-HTTP crate is a dependency. `metro_core::test_server` serves canned replies on a local port and records the requests; it is compiled for unit tests and with `test-utils`. Use it (or discuss adding a dev-dependency such as `mockito`) rather than writing another server or hitting the network. `refresh_integration.rs` has its own multi-threaded server, because it measures parallel requests.
- **Shared fixtures**: test feeds live in `test-fixtures/` (`rss2.xml`, `atom.xml`, `feed.json`, `not-a-feed.html`, plus `youtube/` for channel, watch and consent pages and a channel feed, `import/` for OPML, NewPipe and Takeout files, and `reading/` for article pages, all synthetic); load them with `test_utils::load_fixture` for parser tests without network.
- **Integration tests**: live in `crates/metro-core/tests/` (`refresh_integration.rs`, `feed_fixtures.rs`, `import_integration.rs`, `saving_integration.rs`, `youtube_live.rs`). `saving_integration.rs` starts from a version 1 database and covers the whole life of a saved item; `youtube_live.rs` checks the channel pages and the video titles of the real site. Each is declared as a `[[test]]` target with `required-features = ["test-utils"]` in the crate's `Cargo.toml`, so Cargo skips it without the feature; add new ones the same way. `crates/metro/tests/arguments.rs` runs the real binary: always pass `--db` there, or it could open the user's own database. Network-dependent tests are marked `#[ignore]` (the only convention) and run with `cargo test -- --ignored`, so CI stays non-flaky.
- **CI split**: `cargo test --workspace` runs unit tests only; `--features test-utils` additionally includes the gated tests and integration targets. Clippy runs both with and without `--features test-utils`.
- **Stress or fuzzing programs on the reader run under a memory cap** (`ulimit -v 4000000`), one at a time: `html2text` alone, without the limits of `reader/`, can use up the memory of the machine.
- **Performance budget**: refresh of 50 feeds must complete in under 10s (spec §4); verify in integration tests.
- **Exit code testing**: verify CLI commands return the correct exit codes (0 = ok, 5 = partial success: feed or import item failures, or a link saved without the copy asked for).

## OpenSpec workflow

This project uses the **spec-driven** OpenSpec schema. Change artifacts live in `openspec/changes/`, main specs in `openspec/specs/`. In Claude Code the workflow is exposed as `/opsx:propose`, `/opsx:apply`, `/opsx:explore`, `/opsx:archive`, `/opsx:sync`, `/opsx:update` (`.claude/commands/opsx/`, `.claude/skills/openspec-*`); OpenCode equivalents live in `.opencode/`.

- `docs/metro-feed-mvp-spec.md` — product spec (milestones M0–M7, performance budgets referenced as "spec §N").
- **Implementing a change**: `/opsx:apply <change>` and `/implement-change <change>` both follow `.claude/skills/implement-change/SKILL.md`. For each section of `tasks.md`, a `section-developer` sub-agent implements and validates, a `section-reviewer` reviews the staged diff, and new developers fix the findings (3 review rounds at most); the orchestrator then ticks the tasks and commits. It stops after each section, unless the user says "full send": then it stops only for a review loop that does not converge, a spec issue, a step that needs the user, or a blocker.
- `docs/tickets/` — local, git-ignored notes and the tickets of past milestones, no longer part of the workflow. **Never pushed**; see the rule under Code cleanliness.
- `openspec/changes/<change>/` — the active changes, listed by `openspec list` (`proposal.md`, `design.md` with decisions `D<N>`, `tasks.md`, delta specs). Each numbered section in `tasks.md` is one planned commit; mark tasks `- [x]` as they are completed. Completed changes are archived under `openspec/changes/archive/<date>-<change>/`.
- `openspec/config.yaml` holds per-artifact authoring rules and `operations.apply.guidance`. When implementing tasks: annotate not-yet-used code with `#[cfg_attr(not(test), expect(dead_code, reason = "..."))]`; finish each commit with fmt → clippy `-D warnings` → `cargo test --workspace`, and each feature with the release `test-utils` run plus `clippy::pedantic`, fixing issues before running the next command.

Commit messages follow the `feat: adding <thing>` style seen in history.

## Gotchas

- Debug builds (`cargo run`, `target/debug/metro`) keep their database and config in `metro-dev`, apart from the installed app. `cargo run --release` opens the **real** data in `metro`: pass `--db <path>` there.
- `metro --help` and `metro --version` route through clap **even with no subcommand** (`metro --help` invokes the CLI; `metro` alone invokes the TUI stub).
- CLI global flags `-v/--verbose` and `--log` are accepted since M0 but still inert (not wired up yet); `--json` and `--db` are live.
- `metro-core` has a `url` module and depends on the `url` crate. A file that imports the module (`use crate::url;`, to call `url::normalize_url()`) must import the crate's types with a leading `::` (`use ::url::Url;`), or the name `url` is ambiguous.
- Exit codes: `0` ok, `1` generic error, `2` usage error, `3` not found, `4` network error, `5` partial success. Defined in `metro-core/src/error.rs`.
- CI (`ci.yml`) runs on every push except to `main` and `develop`, and on PRs to `main` / `develop`, across Linux + macOS + Windows. A push to `develop` is checked through its PR to `main`: with no open PR, nothing runs until one is opened. No local pre-commit hooks.
- A push to `main` runs `release.yml`: validations (reusing `ci.yml`), multi-platform archives, tag `X.Y.Z` from `package.version`, GitHub release, `cargo publish --workspace` to crates.io, then a rebase of `develop` onto `main`. It fails early if the tag already exists, so bump the version before merging.
