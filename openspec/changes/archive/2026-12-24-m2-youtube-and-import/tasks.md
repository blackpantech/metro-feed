# Tasks

Each numbered section is one planned commit (title in backticks). The plan does not authorize creating the commits automatically. After every section, run the validations-suite skill (fmt → clippy `-D warnings` with and without `test-utils` → `cargo test --workspace` → release `test-utils` run → `clippy::pedantic`), fixing each issue before the next command. Code not used yet by a later section is annotated with `#[cfg_attr(not(test), expect(dead_code, reason = "..."))]`, and the annotation is removed by the section that starts using it.

## 1. `test: adding synthetic YouTube fixtures for channel resolution and feed parsing` (done)

- **Objective**: record the live behaviour of YouTube channel pages and feeds on the current HTTP stack before building the resolver.
- **Files**: `test-fixtures/youtube/channel-page.html`, `consent-page.html`, `videos.xml`; `design.md` (Context).
- **Depends on**: nothing.
- **Verification**: fixtures served locally and read through `scraper`, `Fetcher` and `parse_feed` gave the same markers and parse results as the live pages.

- [x] 1.1 Capture and trim synthetic fixtures (no personal data, under 20 KB each) reproducing the real layout traits: markers after `</head>`, a `UC…`-shaped base64 decoy, a decoy first `browseId`, `externalId` near the end, an empty Short description — verified by the local probe run and committed as `7f5f2a7`
- [x] 1.2 Record the spike findings (statuses, redirects, sizes, markers and their positions, unknown handle, Atom parse results) and the marker strategy — verified by `design.md`, section "YouTube resolution spike findings"

## 2. `feat: adding the YouTube channel id type`

- **Objective**: a validated, case-preserving `ChannelId` and the `youtube/` module skeleton (D1).
- **Files**: `crates/metro-core/src/youtube/mod.rs`, `youtube/channel.rs` (new), `crates/metro-core/src/lib.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core youtube::`.
- **Done when**: the "Channel id format" scenarios pass and `lib.rs` lists the module in its docs.

- [x] 2.1 Create `youtube/mod.rs` (`//!` docs on the YouTube rules, private `mod channel;`, `pub use`) and declare `pub mod youtube;` in `lib.rs` with a doc-list line — verify `cargo build -p metro-core`
- [x] 2.2 Implement `ChannelId` (`FromStr` → `MetroError::Usage`, `Display`, `as_str`) in `youtube/channel.rs` with inline tests for 24-char ids, 23/25 chars, bad characters, `UC` alone, wrong prefix and case preservation (spec `youtube-resolution` "Channel id format") — verify `cargo test -p metro-core youtube::`

## 3. `feat: adding YouTube input classification`

- **Objective**: classify user input without network access (D1, spec "Channel input classification", "Unsupported YouTube pages").
- **Files**: `crates/metro-core/src/youtube/input.rs` (new), `youtube/mod.rs`.
- **Depends on**: section 2.
- **Verification**: `cargo test -p metro-core youtube::`.
- **Done when**: the table test covers every input form and negative case.

- [x] 3.1 Implement `YoutubeInput` (`ChannelId`, `Handle`, `LegacyName`, `Unsupported { reason }`, `NotYoutube`) and `classify_input`: bare `UC…`, `/channel/UC…` on `youtube.com` / `www.` / `m.` over http(s) with optional suffix, channel feed URLs → `ChannelId`; `@name` and `/@name` → `Handle` (lenient validation: non-empty, no `/ ? #` or whitespace); `/c/` and `/user/` → `LegacyName`; watch, `youtu.be`, `/shorts/`, `playlist?list=` → `Unsupported`; playlist feed URLs and other hosts → `NotYoutube`; malformed YouTube input → `Usage` — verify a table test including Unicode handles, trailing slashes, fragments, tracking params, id case preservation, `@` alone, `/channel/` without id, and a non-http scheme

## 4. `feat: adding canonical YouTube feed URLs`

- **Objective**: one canonical feed URL per channel, and the channel and page URLs (D1, spec "Canonical channel feed URL").
- **Files**: `crates/metro-core/src/youtube/feed_url.rs` (new), `youtube/mod.rs`.
- **Depends on**: section 2.
- **Verification**: `cargo test -p metro-core youtube::`; `cargo test -p metro-core url::` unchanged.
- **Done when**: every variant round-trips to the canonical form and playlist feeds are not recognized.

- [x] 4.1 Implement `canonical_feed_url`, `channel_id_from_feed_url` (any scheme, `youtube.com` / `www.` / `m.` host, extra parameters in any order), `channel_url`, and `page_url` (percent-encoded handle or legacy name, used by the resolver) — verify the round-trip, variant, playlist and Unicode-handle tests

## 5. `feat: adding the media description summary fallback`

- **Objective**: YouTube entries get their description as summary; Shorts links are kept (D5, spec `feed-fetching` "Entry field normalization").
- **Files**: `crates/metro-core/src/parse.rs`, `crates/metro-core/tests/feed_fixtures.rs`.
- **Depends on**: nothing (uses the committed `test-fixtures/youtube/videos.xml`).
- **Verification**: `cargo test -p metro-core parse::`; `cargo test -p metro-core --features test-utils --test feed_fixtures`.
- **Done when**: the new scenarios pass and existing summaries are unchanged.

- [x] 5.1 In `fetched_entry`, fall back to the first non-blank `media:description` (through `text_content`) when the entry has no summary; document the fallback and the "Shorts links are kept" rule in the `parse.rs` module docs — verify unit tests: fallback used, blank description absent, summary wins, RSS 2.0 item with Media RSS
- [x] 5.2 Add a `youtube/videos.xml` case to `tests/feed_fixtures.rs` asserting kind `atom`, 3 entries, guids `yt:video:…`, the `/shorts/` and `watch?v=` links, the regular videos' summaries and the Short's absent summary — verify the `feed_fixtures` target passes

## 6. `feat: adding feed URL canonicalization for YouTube feeds`

- **Objective**: one feed-URL normalization everywhere, and YouTube placeholders (D3, spec `feed-management` "Duplicate detection by normalized URL", "Provisional metadata").
- **Files**: `crates/metro-core/src/store/feeds.rs`, `crates/metro-core/src/feed_sync/subscribe.rs` (calls only).
- **Depends on**: sections 3 and 4.
- **Verification**: `cargo test -p metro-core --features test-utils store::feeds:: feed_sync::`.
- **Done when**: variant duplicates are detected in `add_feed`, `subscribe_feed` and `subscribe_url`, and the existing dedup tests still pass.

- [x] 6.1 Add `normalize_feed_url` (generic `url::normalize_url`, then YouTube canonicalization) in `store/feeds.rs` and use it in `add_feed`; make `url_placeholders` return kind `youtube` and the channel page as site URL for a canonical channel feed; update the module docs — verify store tests: variant duplicate, YouTube provisional metadata through `add_feed`, playlist feed not canonicalized, non-YouTube placeholders unchanged
- [x] 6.2 Use `normalize_feed_url` in `subscribe_feed` and in `subscribe_url`'s duplicate short-circuit (and so for the `Discovery::Link` result) — verify subscribe tests: a YouTube variant of a subscribed feed is a duplicate with no request, and a new YouTube variant is stored under the canonical URL (its kind is section 7's job)

## 7. `feat: keeping the youtube kind on refresh`

- **Objective**: a canonical channel feed gets kind `youtube` whenever it is fetched, at subscribe time, in the dry-run preview and on refresh, and stored `atom` rows are corrected (D4, spec `refresh` "Persist fetched feed metadata").
- **Files**: `crates/metro-core/src/feed_sync/writer.rs`, `feed_sync/mod.rs`, `feed_sync/subscribe.rs`, `feed_sync/tests.rs`.
- **Depends on**: section 6.
- **Verification**: `cargo test -p metro-core --features test-utils feed_sync::`; `cargo test -p metro-core --features test-utils --test refresh_integration`.
- **Done when**: the YouTube scenarios pass and "Kind and site URL follow the feed" still passes.

- [x] 7.1 Pass the feed's stored URL to `apply_fetch_success` from the refresh pool and `subscribe_feed`, and set kind to `youtube` when it is a canonical channel feed URL; update the writer's module-doc table — verify `feed_sync::tests` with `MockFetcher`: a YouTube row stays `youtube`, a YouTube row stored as `atom` becomes `youtube`, a playlist feed keeps its parsed kind, rss → atom unchanged for other feeds
- [x] 7.2 Apply the same rule in `subscribe.rs::preview`, so subscribing to a canonical channel feed stores kind `youtube` and the channel page as site URL, and a dry run reports kind `youtube` — verify subscribe tests: stored kind and site URL, dry-run preview kind, and an entry with a `/shorts/` link stored with that link

## 8. `feat: adding the channel id to feed info`

- **Objective**: `FeedInfo` exposes the derived channel id (D2, spec `feed-management` "Get feed info").
- **Files**: `crates/metro-core/src/store/feeds.rs`.
- **Depends on**: section 4.
- **Verification**: `cargo test -p metro-core --features test-utils store::feeds::`.
- **Done when**: the YouTube and non-YouTube cases pass and the field serializes.

- [x] 8.1 Add `channel_id: Option<String>` to `FeedInfo`, computed in `get_feed_info` (and wherever `FeedInfo` is built, such as `remove_feeds`) from the URL — verify store tests for a YouTube feed (`Some(id)`) and a regular feed (`None`), and the JSON serialization

## 9. `feat: showing the channel id in feeds info`

- **Objective**: `metro feeds info` shows the channel id (spec `feeds-cli` "`feeds info` command").
- **Files**: `crates/metro-cli/src/feeds.rs`.
- **Depends on**: section 8.
- **Verification**: `cargo test -p metro-cli --features test-utils feeds::`.
- **Done when**: text output shows a "Channel" field only for YouTube feeds and JSON always has `channel_id`.

- [x] 9.1 Add the "Channel" labelled field for YouTube feeds to the `info` text output, and check `channel_id` is the `UC…` id or `null` in `--json` — verify CLI tests for both feed types and both output modes

## 10. `feat: adding status-preserving requests with headers to the fetcher`

- **Objective**: the resolver can send a cookie and see a 404 (D6).
- **Files**: `crates/metro-core/src/http/client.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core http::client::`.
- **Done when**: the new tests pass and every existing client test (status mapping, headers, limits, redirects) is unchanged.

- [x] 10.1 Add `HttpResponse { status, final_url, content_type, body }` and `Fetcher::get_with(url, headers)`, sharing the private `request` (now taking a header list) with `fetch` and `get`, whose mapping is unchanged; document it in the module docs — verify local `TcpListener` tests: a header reaches the server, a 404 returns its status and body, a redirect reports the final URL, the body cap and timeouts still apply

## 11. `feat: adding YouTube channel id extraction from channel pages`

- **Objective**: the ordered, decoy-proof marker extraction (D7, spec "Channel id markers and their order", "Other channel ids are never used").
- **Files**: `crates/metro-core/src/youtube/page.rs` (new), `youtube/mod.rs`.
- **Depends on**: section 2.
- **Verification**: `cargo test -p metro-core --features test-utils youtube::` (the fixture tests need the feature).
- **Done when**: every marker is tested alone, in precedence, with invalid values, and against the fixtures.

- [x] 11.1 Implement `extract_channel_id(html) -> Option<ChannelId>`: canonical link `/channel/` path, `itemprop="identifier"`, the RSS alternate `channel_id`, then a whole-body `"externalId":"` scan; invalid values fall through; document the order and the excluded keys (`browseId`, `channelId`, free-form `UC…`) in the module docs — verify tests on `youtube/channel-page.html` (expected id), on a page whose markers hold two different valid ids (the canonical link wins), on variants with earlier markers removed, with an invalid canonical value, on a decoy-only page, and on `youtube/consent-page.html` (`None`)

## 12. `feat: adding the YouTube channel resolver`

- **Objective**: resolve a handle or legacy name with one request (D7, spec "Handle and legacy name resolution", "Resolution errors").
- **Files**: `crates/metro-core/src/http/youtube.rs` (new), `http/mod.rs`, `crates/metro-core/src/feed_sync/test_support.rs`.
- **Depends on**: sections 4, 10 and 11.
- **Verification**: `cargo test -p metro-core http::youtube::`.
- **Done when**: every resolution scenario passes against the local server and the live re-check is recorded.

- [x] 12.1 Implement `ChannelResolver` (taking a `ChannelPage`) and `HttpChannelResolver { fetcher, base_url }` (`Default`: `https://www.youtube.com`, `discovery_config()` limits): one `get_with` carrying `Cookie: SOCS=CAI`; 404 → `NotFound` with the `UC…` hint; another non-2xx → `Network`; a final `consent.youtube.com` URL → `NotFound` with the hint (a pure check, unit-tested); no marker → `NotFound` with the hint; add `pub mod youtube;` and a doc line to `http/mod.rs` — verify `TcpListener` tests: 200 page (exactly one request, cookie asserted), 302 → 303 bounce back to the page, 404, 500, slow response with a short timeout, empty body, body over a small cap
- [x] 12.2 Add a call-counting `MockResolver` to `feed_sync/test_support.rs` for the subscribe and CLI tests — verify it compiles under `--features test-utils`
- [x] 12.3 Before closing the resolver work, re-check live YouTube on a small channel's handle and, if possible, from a non-EU network (with the spike's local probe, or a temporary run of `HttpChannelResolver::default()`), and record the result in `design.md` (spike findings) — verify the markers still resolve, or record "environment limitation" when no such network is available

## 13. `feat: subscribing from YouTube channel input`

- **Objective**: `subscribe_url` routes YouTube input (D8, spec `feed-management` "Subscribe from YouTube channel input").
- **Files**: `crates/metro-core/src/feed_sync/subscribe.rs`, `crates/metro-cli/src/feeds.rs` (transitional call-site update only: pass `HttpChannelResolver::default()` and a mock in tests).
- **Depends on**: sections 7 and 12.
- **Verification**: `cargo test -p metro-core --features test-utils feed_sync::`; `cargo test -p metro-cli --features test-utils`.
- **Done when**: every scenario of the requirement passes with request counts asserted, and the existing subscribe tests pass.

- [x] 13.1 Add the resolver parameter and the `classify_input` routing (unsupported → `Usage`; channel id → canonical URL through `subscribe_feed`; handle / legacy name → validate title and folder, resolve, then `subscribe_feed`; otherwise the existing path); update the `//!` flow docs — verify tests with `MockResolver` and `MockFetcher`: `UC…` (no resolver call, one fetch, kind `youtube`), `@handle` (one resolve, one fetch), duplicate id (zero requests), duplicate handle (one resolve, no fetch), watch URL (zero requests), resolver `NotFound` / `Network` returned unchanged, fetch failure after resolve writes nothing, bad folder with a handle fails before resolving, dry run writes nothing, explicit title wins
- [x] 13.2 Update the CLI call site to the new signature so the workspace builds — verify `cargo build --workspace` and the existing `metro-cli` tests

## 14. `feat: accepting YouTube channels in feeds add`

- **Objective**: the CLI documents and tests the YouTube forms (spec `feeds-cli` "`feeds add` command").
- **Files**: `crates/metro-cli/src/feeds.rs`, `crates/metro-cli/src/lib.rs` (tests).
- **Depends on**: section 13.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: the YouTube scenarios pass and the help lists the new forms.

- [x] 14.1 Update the argument help ("Feed URL, blog homepage, YouTube channel URL, @handle or UC… id") and the module exit-code table; check `clap` accepts `@handle` as a positional value — verify a parse test and `test_feeds_help_works`
- [x] 14.2 Add CLI tests with mock resolver, fetcher and discoverer: `feeds add UC…` (exit 0, kind `youtube`, folder shown), `@handle --dry-run --json` (one `dry_run` object, `"kind":"youtube"`, nothing written), `https://youtu.be/xyz` (exit 2 with hint), unresolvable handle (exit 3, `UC…` hint on stderr), network failure (exit 4) — verify `cargo test -p metro-cli --features test-utils feeds::`
- [x] 14.3 Add `end_to_end_tests` in `lib.rs` for the YouTube exit codes reachable without network through `run()` (`feeds add https://youtu.be/xyz` and a watch URL → 2, a duplicate `UC…` → 0 with no request) — verify `cargo test -p metro-cli --features test-utils end_to_end`

## 15. `refactor: extracting the fetch worker pool`

- **Objective**: one concurrent fetch pool for refresh and import (D16).
- **Files**: `crates/metro-core/src/feed_sync/pool.rs` (new), `feed_sync/mod.rs`.
- **Depends on**: section 7.
- **Verification**: `cargo test -p metro-core --features test-utils feed_sync::`; `cargo test -p metro-core --features test-utils --test refresh_integration`.
- **Done when**: refresh behaves exactly as before and the pool has its own tests.

- [x] 15.1 Move the scoped-thread pool, `fetch_isolated` and the stop flag from `feed_sync/mod.rs` into `pool.rs` as `pub(crate) fetch_concurrently(fetcher, requests: &[FetchRequest], workers, on_result)`, with `on_result` running on the calling thread; make `run_pool` call it with `persist` as the handler; document the module — verify all refresh, backoff and progress tests unchanged, plus pool tests: every request fetched once, a panicking fetch isolated, a failing handler stops the pool

## 16. `refactor: sharing the new-feed write path`

- **Objective**: store a newly fetched feed the same way from `subscribe_feed` and the import (D16).
- **Files**: `crates/metro-core/src/feed_sync/writer.rs`, `feed_sync/subscribe.rs`.
- **Depends on**: section 7.
- **Verification**: `cargo test -p metro-core --features test-utils feed_sync::`.
- **Done when**: subscribe behaves exactly as before through the shared functions.

- [x] 16.1 Move `preview` and the insert half of `store_subscription` into `writer.rs` as `pub(crate) new_feed_metadata(normalized_url, explicit_title, result)` and `insert_fetched_feed(tx, metadata, folder_id, result, now, cutoff)`, and make `subscribe_feed` / `subscribe_url` use them; update both module docs — verify all subscribe tests unchanged (direct feed, homepage link, duplicates, dry run, YouTube kind)

## 17. `feat: adding transaction-scoped folder helpers`

- **Objective**: an import can create folders inside its write transaction (D10).
- **Files**: `crates/metro-core/src/store/folders.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core --features test-utils store::folders::`.
- **Done when**: the public folder functions behave as before and the new helpers are tested.

- [x] 17.1 Extract `ensure_default_in(tx)` and `find_or_create_feed_folder_in(tx, name)` (trimmed, case-insensitive among feed folders, blank → `Usage`, a saved folder of the same name ignored) and make `ensure_default` / `create_folder` use them — verify the existing folder tests plus new tests for the helpers inside a rolled-back transaction

## 18. `feat: adding the subscription import engine`

- **Objective**: format-agnostic imports that fetch every new feed before one write transaction, with a report (D9, D10, spec `subscription-import` "Imports fetch every new feed", "Imported title wins", "Unfetchable feeds are rejected", "Import deduplication", "Import folders", "Import is atomic and supports dry run", "Import report").
- **Files**: `crates/metro-core/src/interchange/mod.rs`, `model.rs`, `import.rs`, `formats/mod.rs` (new, empty module list), `crates/metro-core/src/lib.rs`.
- **Depends on**: sections 6, 15, 16 and 17.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`.
- **Done when**: every engine scenario passes on an in-memory database with `MockFetcher`.

- [x] 18.1 Create the `interchange/` skeleton (`mod.rs` docs and re-exports, `formats/mod.rs`) and `model.rs` (`ImportItem`, `ItemFailure`, `ParsedImport`, `ImportOptions` with `concurrency`, `ImportProgress`, `ImportReport` with `Serialize` and `exit_status()`, `ImportFormat` with `FromStr` rejecting `pocket` / `json` as "not supported yet"); declare `pub mod interchange;` in `lib.rs` — verify unit tests for `exit_status` (none / some / all failed → `Ok` / `PartialSuccess` / `PartialSuccess`) and `ImportFormat` parsing
- [x] 18.2 Implement `import_feeds(conn, fetcher, parsed, options, progress)` in three phases: plan (normalize, folder name, dedup in file and DB, no lock), fetch (`fetch_concurrently`, failures and panics become failed items, progress events), write (one `IMMEDIATE` transaction: re-check duplicates, folder helpers, `insert_fetched_feed` with the file title as explicit title; commit, or roll back for a dry run); document the phases, the title rule and the dry-run strategy in the module docs — verify tests with `MockFetcher` (request counts asserted): 3 new items stored with their parsed kinds, titles and entries; re-import idempotent with zero requests; in-file YouTube variants; invalid URL failed; 404, non-feed body and panicking fetch rejected with nothing stored; file title kept over the declared one, declared title used when the file has none; dry run equals the real report, fetches, and writes nothing; folder override; case-insensitive folder reuse; saved folder of the same name; blank folder name fails its item; existing feed in another folder skipped and not moved; a duplicate inserted between the plan and the write skipped; a database error during the write rolls everything back; empty list; YouTube kind; progress events counted

## 19. `feat: adding the OPML import parser`

- **Objective**: OPML items with their folders (D12, spec "OPML import rules").
- **Files**: root `Cargo.toml`, `crates/metro-core/Cargo.toml` (`quick-xml = "0.42"`), `crates/metro-core/src/interchange/formats/opml.rs` (new), `formats/mod.rs`, `test-fixtures/import/subscriptions.opml`, `subscriptions-nested.opml`, `subscriptions-broken.opml` (new).
- **Depends on**: section 18.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`; `cargo deny check`.
- **Done when**: every OPML scenario passes and `parse_opml` → `import_feeds` works on an in-memory DB.

- [x] 19.1 Add `quick-xml` as a direct workspace dependency at the version already in `Cargo.lock` — verify `cargo build` adds no new crate to `Cargo.lock` and `cargo deny check` passes
- [x] 19.2 Implement `parse_opml` (streaming reader, UTF-8 assumed and documented, case-insensitive `xmlUrl`, outermost folder, `title` else `text`, ignored empty outlines, predefined entities only, `Generic` errors with position) with the synthetic fixtures — verify tests: 2 top-level + 3 in `Tech`, nested `A > B`, attribute spellings and missing `type`, escaped titles, empty `xmlUrl`, BOM, empty file, a prolog declaring a non-UTF-8 encoding with non-UTF-8 bytes (parse error), malformed XML and non-OPML root, an entity-bomb document that finishes quickly, a non-http(s) `xmlUrl` passed through and then failed by `import_feeds` with a reason, and `parse_opml` → `import_feeds` with `MockFetcher`

## 20. `feat: adding the OPML export`

- **Objective**: OPML 2.0 export of feeds and folders (D13, spec `subscription-export`).
- **Files**: `crates/metro-core/src/interchange/formats/opml.rs` (writer), `interchange/export.rs` (new), `interchange/model.rs` (`ExportSummary`), `interchange/mod.rs`.
- **Depends on**: section 19.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`.
- **Done when**: every export scenario passes, including the round trip.

- [x] 20.1 Implement `write_opml` (OPML 2.0, `head` title and RFC 822 `dateCreated`, `Unsorted` feeds top-level, non-empty folders in order, feeds by title then URL, `type="rss"`, XML-forbidden characters removed) — verify tests: structure, escaping of `&`, `<`, quotes and control characters re-parsed with `parse_opml`, empty database, byte-identical output across two runs with a fixed date, a failing writer → `Generic`
- [x] 20.2 Implement `export_feeds_opml(conn, writer) -> ExportSummary` reading through `store/` — verify the round trip into a fresh in-memory DB with `MockFetcher` (same URLs, titles, kinds, folders)

## 21. `feat: adding the NewPipe import parser`

- **Objective**: NewPipe YouTube subscriptions as canonical feeds (D12, spec "NewPipe import rules").
- **Files**: `crates/metro-core/src/interchange/formats/newpipe.rs` (new), `formats/mod.rs`, `test-fixtures/import/newpipe.json` (new, synthetic, with one SoundCloud entry and one malformed URL).
- **Depends on**: sections 3, 4 and 18.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`.
- **Done when**: every NewPipe scenario passes and the imported feeds have kind `youtube`.

- [x] 21.1 Implement `parse_newpipe` with `serde_json` (unknown fields ignored, `service_id == 0` + channel id → canonical URL titled with `name`, other services and id-less YouTube URLs → failed items, missing `subscriptions` → `Generic`) — verify tests on the fixture and inline cases (missing `name`, extra fields, `http://` and `m.youtube.com` URLs, empty array, invalid JSON, wrong types) and parse → `import_feeds` with `MockFetcher` serving `youtube/videos.xml` (kind `youtube`)

## 22. `feat: adding the Takeout import parser`

- **Objective**: Takeout `subscriptions.csv` as canonical feeds (D12, spec "Takeout import rules").
- **Files**: root `Cargo.toml`, `crates/metro-core/Cargo.toml` (`csv = "1"`), `crates/metro-core/src/interchange/formats/takeout.rs` (new), `formats/mod.rs`, `test-fixtures/import/takeout.csv` (English header, a title with a comma and quotes), `takeout-fr.csv` (localized header, BOM) (new, synthetic).
- **Depends on**: sections 3, 4 and 18.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`; `cargo deny check`.
- **Done when**: every Takeout scenario passes and `cargo deny` stays green.

- [x] 22.1 Add `csv` as a workspace dependency — verify `cargo deny check` passes (MIT OR Unlicense)
- [x] 22.2 Implement `parse_takeout` (by position, header detection, BOM, blank lines, URL fallback, row-numbered failures, wrong column count → `Generic`) — verify tests on both fixtures and inline cases (CRLF, trailing blank lines, quoted title with a newline, header-only, empty) and parse → `import_feeds` with `MockFetcher`

## 23. `feat: adding import format detection`

- **Objective**: `--format auto` (D11, spec "Supported import formats", "Format detection by content").
- **Files**: `crates/metro-core/src/interchange/detect.rs` (new), `interchange/mod.rs`.
- **Depends on**: sections 19, 21 and 22.
- **Verification**: `cargo test -p metro-core --features test-utils interchange::`.
- **Done when**: every fixture is detected and every negative sample is a `Usage` error with the `--format` hint.

- [x] 23.1 Implement `detect_format` and `parse_import(bytes, format)` dispatching to the three parsers — verify a detection table over every import fixture (BOM, leading XML comment, localized header) and negatives (`not-a-feed.html`, empty input, JSON array, random bytes), and an explicit format contradicting the content → `Generic`

## 24. `feat: adding the import command`

- **Objective**: `metro import` (D14, spec `feeds-cli` "`import` command", "Import report output", "Import progress on stderr").
- **Files**: `crates/metro-cli/src/data/mod.rs`, `data/import.rs` (new), `progress.rs` (new, the progress line shared with `refresh.rs`), `output.rs` (notes), `lib.rs`.
- **Depends on**: section 23.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: every `import` scenario passes in the handler and end-to-end tests.

- [x] 24.1 Create `data/` (`mod.rs` docs and re-exports, `import.rs` args and a handler generic over `FeedFetcher`), add `Commands::Import` and its dispatch with `Fetcher::default()`: read the file (`NotFound` → 3, other I/O → 1), `--format` (default `auto`), `--folder`, `--dry-run`, stderr progress (`Fetching feeds: <done>/<total>`, terminal only, not with `--json`), report rows, summary with the new entry count, a note counting the added feeds without any entry from the last 30 days, `--json` report object, `report.exit_status()` — verify clap tests (`Cli::command().debug_assert()`, help listing including `import`)
- [x] 24.2 Add handler tests with `MockFetcher` and the import fixtures: OPML import (exit 0, feeds with entries), re-import (0 added, zero requests), dry run followed by `feeds list`, an unreachable feed and an invalid item (exit 5, also in dry run), a `--folder` naming only a saved folder, human, tabular and JSON output, the note on added feeds without recent entries (some, one, none, dry run, absent from `--json`), no progress line when piped or with `--json` — verify `cargo test -p metro-cli --features test-utils data::`
- [x] 24.3 Add `end_to_end_tests` through `run()` for the paths that make no request: missing file (3), unreadable file (1), undetectable content and `--format pocket` (2), a `--format` contradicting the content (1), a file whose feeds are all already subscribed (exit 0, everything skipped) — verify `cargo test -p metro-cli --features test-utils end_to_end`

## 25. `feat: adding the export command`

- **Objective**: `metro export` (D14, spec `feeds-cli` "`export` command").
- **Files**: `crates/metro-cli/src/data/export.rs` (new), `data/mod.rs`, `crates/metro-cli/src/lib.rs`.
- **Depends on**: sections 20 and 24.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: every `export` scenario passes, including on the Windows CI runner.

- [x] 25.1 Add `Commands::Export` with the `feeds` scope and `--format opml` only (others are usage errors), stdout output unchanged by `--json`, and `-o` written through a sibling temp file then renamed, with a status line or JSON object; document the `--json` behaviour — verify clap tests and help listing
- [x] 25.2 Add `end_to_end_tests`: export to stdout (valid OPML, exit 0), `-o out.opml` (same document, status line), `-o missing/out.opml` (exit 1, nothing created), an unwritable target (exit 1, an existing file left intact), `export saved` and `--format json` (exit 2); and a handler test exporting then importing into a second temp DB with `MockFetcher` (same feeds and folders) — verify `cargo test -p metro-cli --features test-utils`

## 26. `test: adding the M2 migration tests`

- **Objective**: prove the exit criterion across modules (D15).
- **Files**: `crates/metro-core/tests/import_integration.rs`, `tests/youtube_live.rs` (new), `crates/metro-core/Cargo.toml` (two `[[test]]` targets with `required-features = ["test-utils"]`).
- **Depends on**: sections 7, 20, 21, 22 and 23.
- **Verification**: `cargo test -p metro-core --features test-utils --test import_integration`; `cargo test -p metro-core --features test-utils --test youtube_live -- --ignored` (manual, network).
- **Done when**: the migration scenarios pass and the live test is skipped by default.

- [x] 26.1 Generate 200-channel NewPipe and Takeout lists in code (plus a mixed file with invalid rows and unreachable channels), import them with a `MockFetcher` serving `youtube/videos.xml`, and assert 200 feeds with kind `youtube` and entries, a partial-success report for the mixed file, and a re-import adding 0 with zero requests; refresh, and assert every feed keeps kind `youtube`; export to OPML and re-import into an empty DB (same feeds, kinds and folders); report the import duration without asserting a threshold — verify the `import_integration` target passes
- [x] 26.2 Add an `#[ignore]` live test resolving a well-known handle to its known channel id through `HttpChannelResolver::default()` — verify it is skipped by `cargo test --workspace --features test-utils` and passes with `-- --ignored` on a network connection

## 27. `docs: updating specs, README and CLAUDE.md for M2`

- **Objective**: documentation matches the delivered behaviour.
- **Files**: `README.md`, `CLAUDE.md`, `docs/metro-feed-mvp-spec.md` (§5 wording, §6 import behaviour), `openspec/changes/m2-youtube-and-import/specs/**` (only if the implementation required a change).
- **Depends on**: sections 2–26.
- **Verification**: `openspec validate m2-youtube-and-import --strict`.
- **Done when**: the docs and the delta specs agree with the code and tests.

- [x] 27.1 Review every delta spec scenario against the implemented tests and amend the deltas where the code legitimately diverged — verify `openspec validate m2-youtube-and-import --strict` passes
- [x] 27.2 Fix the `README.md` roadmap table to match spec §10, and add an "Available now (M2)" section (YouTube channels, `import` fetching every feed, `export`) — verify by reading the rendered table against §10
- [x] 27.3 Update `CLAUDE.md` (architecture: `youtube/`, `http/youtube.rs`, `feed_sync/pool.rs` and the shared new-feed write path, `interchange/` with `formats/`, CLI `data/`, the `import_integration` and `youtube_live` targets, the `test-fixtures/youtube/` and `test-fixtures/import/` folders) and the product spec (§5: derived channel id; §6 Import: imports fetch every new feed, reject unfetchable ones and keep the file's titles) — verify the commands and paths named there exist

## 28. Integrated verification (no commit)

- [x] 28.1 Build, format and lint: `cargo build --workspace`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo clippy --workspace --all-targets --features test-utils -- -D warnings`, `cargo clippy -- -W clippy::pedantic` — verify all pass; report any pre-existing failure separately **Result**: passed on 2026-12-24.
- [x] 28.2 Tests: `cargo test --workspace`, `cargo test --workspace --features test-utils`, `cargo test --workspace --release --features test-utils` — verify all pass **Result**: 736 passed, 0 failed, 2 ignored with `test-utils`, debug and release.
- [x] 28.3 Supply chain: `cargo deny check` — verify it passes with `quick-xml` and `csv` added **Result**: passed.
- [x] 28.4 Contracts and errors: no `MetroError` variant added, the schema still at v001 (`user_version = 1`), exit codes 0/1/2/3/4/5 exercised by the CLI tests of sections 14, 24 and 25 — verify by review and test names **Result**: no variant added, schema still at v001.
- [x] 28.5 Specs: `openspec validate m2-youtube-and-import --strict` — verify it passes **Result**: valid, no warning.
- [x] 28.6 Live checks (network): run the `youtube_live` test with `-- --ignored`, and `metro feeds add @<small channel handle>` once — record the result, or record "environment limitation" when no network is available **Result**: both passed with the official YouTube channel; adding it took 0.75 s and stored 15 entries.
- [x] 28.7 Exit criterion (manual): `metro import <real NewPipe or Takeout export>` adds every channel in one command, with entries and kind `youtube` — record the counts and duration in the PR, or record "environment limitation" when no real export is available **Result**: a real NewPipe export imported 57 of 57 channels with kind `youtube` and 199 entries, in 0.25 s (median of 3).
- [ ] 28.8 Interoperability (manual): import an OPML exported from a real reader (Feedly, Inoreader or NetNewsWire), and open a `metro export` file in another reader — record the result, or "environment limitation" **Result**: not run yet.
- [x] 28.9 Security and observability: OPML entity-bomb and control-character tests pass; no new logging is introduced (the `--log` / `-v` flags are still inert, so observability is not applicable) — verify by test names and review **Result**: covered by the import, export and CLI tests; no logging added.
- [x] 28.10 Performance: the import duration reported by `import_integration` is noted in the PR; no threshold is asserted (none is specified for imports) — verify by the test output **Result**: 200 channels in about 0.05 s in release, with a mock fetcher (no network).

## Workflow follow-up

- Sync the delta specs to `openspec/specs/` and archive the change after the review requirements are satisfied.
- Verify the archived result by reviewing the synced main specs.
