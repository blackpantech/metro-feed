# Proposal: M2 — YouTube and subscription import/export

## Why

M1 made Metro a working feed reader, but most people arrive with an existing subscription list: YouTube channels followed in NewPipe or on YouTube itself, or feeds kept in another reader. Until Metro accepts YouTube channels directly and imports those lists, switching means re-adding every subscription by hand. The M2 exit criterion (product spec §10) is that a real NewPipe or Takeout subscription list migrates in one command.

## What Changes

- **YouTube channel input**: `metro feeds add` accepts a YouTube channel URL (`/channel/UC…`, `/@handle`, `/c/<name>`, `/user/<name>`), a bare `@handle`, or a bare `UC…` id, and subscribes to the channel's canonical feed `https://www.youtube.com/feeds/videos.xml?channel_id=UC…`. Inputs that already carry the id need no page request; handles and legacy names cost one request to the channel page. Video, Short, `youtu.be` and playlist pages are rejected as usage errors with a hint.
- **Channel resolution**: one request to the public channel page, then the channel id is read from page markers in a fixed order. A live spike validated the markers, the request header and the page size against YouTube on the existing HTTP stack (findings in `design.md`). An unknown handle, or a page that yields no id, is a not-found error that suggests passing the `UC…` id instead.
- **Stable `youtube` feed kind**: a canonical YouTube channel feed URL is stored with kind `youtube` (today `FeedKind::Youtube` is never produced, and a refresh would overwrite it with `atom`). YouTube feed URL variants (scheme, host, extra parameters) normalize to the same canonical URL, so the same channel is never subscribed twice. `feeds info` exposes the derived `channel_id`.
- **Entry summaries from `media:description`**: an entry with no summary takes the first non-blank `media:description` as its summary. YouTube feeds carry the video description only there, so today every YouTube entry is stored without text. Shorts keep their `/shorts/<id>` links.
- **Subscription import**: `metro import <file> [--format auto|opml|newpipe|takeout] [--folder <name>] [--dry-run]` imports OPML (with its folders), NewPipe subscription JSON, and Google Takeout `subscriptions.csv`. Every new feed is fetched at import time, as `metro feeds add` does, so its real kind, title and entries are stored at once; an unreachable or invalid feed is rejected and reported. A title from the file wins over the feed's declared title. Imports are idempotent (duplicates are skipped, not requested), make all requests before a single write transaction, also fetch in dry-run mode, and end with an "added / skipped / failed" summary. A file with failed items exits with code 5.
- **OPML export**: `metro export [feeds] [--format opml] [-o <file>]` writes every feed and its folder as OPML 2.0, either to stdout or atomically to a file. An export re-imported into an empty database recreates the same feeds and folders.
- **Not breaking**: existing commands and stored data keep working. YouTube feed rows already stored with kind `atom` switch to `youtube` on their next successful refresh, with no migration.

## Capabilities

### New Capabilities

- `youtube-resolution`: classification of YouTube user input, channel id validation, the canonical channel feed URL, and resolving a handle or legacy name to a channel id from the channel page.
- `subscription-import`: importing feed subscriptions from OPML, NewPipe and Takeout files: format detection, per-format parsing rules, deduplication, folder handling, dry run, and the import report.
- `subscription-export`: exporting feed subscriptions and their folders as OPML 2.0.

### Modified Capabilities

- `feed-management`: YouTube feed URLs canonicalize during duplicate detection; provisional metadata for a YouTube feed URL uses kind `youtube` and the channel page; `subscribe_url` accepts YouTube channel input; feed info exposes `channel_id`.
- `refresh`: a feed whose URL is a canonical YouTube channel feed keeps kind `youtube` on a 200 response instead of following the parsed document's kind.
- `feed-fetching`: entry normalization falls back to `media:description` for the summary.
- `feeds-cli`: `feeds add` accepts YouTube channel forms; `feeds info` shows the channel id; new `import` and `export` commands.

## Ticket Analysis

`ticket.md` is absent from the change. This proposal is built from the milestone's local ticket set (sixteen tickets, kept out of version control), the product spec (`docs/metro-feed-mvp-spec.md` §2, §5, §6, §7, §10), the main specs under `openspec/specs/`, the repository, and the YouTube resolution spike run on 2026-12-23.

**Business objective**: let users bring their existing subscriptions to Metro in one command, and follow YouTube channels as easily as blogs.

**Scope**:
- In scope: YouTube channel input and resolution, canonical YouTube feed URLs and the `youtube` kind, the `media:description` summary fallback, OPML / NewPipe / Takeout import with format detection, OPML export, the `import` and `export` CLI commands, end-to-end migration tests, and the M2 spec, README and `CLAUDE.md` updates. The resolution spike is already done: its fixtures are committed in `test-fixtures/youtube/`.
- Out of scope: YouTube playlist feeds and `hide_shorts` (post-MVP, spec §3 decision 8), any Google API, resolving handles during import (import items must carry a channel id or a feed URL), Pocket and full-JSON import and JSON export (M4), the `saved` / `all` export scopes (M4), moving an existing feed on a duplicate (M3.5), the 301 stored-URL update (M3.5), and backfilling summaries of entries already stored.

**Constraints**: no async runtime (blocking `ureq` + `rustls`); network access only in `http/`; no schema change (existing databases are already at `user_version = 1`); `quick-xml` (already in the lock file through `feed-rs`) and `csv` are the only new direct dependencies, and `cargo deny` must stay green; CI covers Linux, macOS and Windows.

**Acceptance criteria summary**:
- `metro feeds add` with a `UC…` id, a channel URL, an `@handle`, `/c/` or `/user/` subscribes to the canonical channel feed with kind `youtube`; a `UC…` input makes no page request; an already-subscribed channel is reported as a duplicate with no network call.
- An unknown handle exits with code 3 and a `UC…` hint; a network failure exits with code 4; a video, `youtu.be`, Short or playlist page exits with code 2.
- YouTube entries are stored with their description as summary when the feed carries one.
- `metro import` detects OPML, NewPipe and Takeout files, fetches every new feed (rejecting unreachable ones), reports added / skipped / failed, is idempotent, supports `--dry-run` and `--folder`, and exits with code 5 when an item failed.
- `metro export` writes valid OPML 2.0 that round-trips through `metro import` into an empty database.
- A list of about 200 synthetic NewPipe and Takeout channels imports in one command, with every feed stored with kind `youtube` and its entries, and keeping that kind after a refresh.

## Requirements and Uncertainties

**Confirmed requirements** (product spec, agreed in the tickets, or validated by the spike):
- Input forms accepted by `feeds add`, and the canonical feed URL format (spec §6, §7).
- `channel_id` is derived from the canonical feed URL, not stored in a new column (agreed: a v001 edit in place would never reach released databases).
- The channel id markers, their order, the request cookie, the 404 behaviour and the page size, validated live by the spike (see `design.md`, Context).
- Imports fetch every new feed and reject the ones that fail; a dry run fetches too; a title from the file wins over the feed's declared title (decided on 2026-12-23, replacing the earlier agreement that imports stay offline and that the first refresh may replace the imported title). Duplicates are skipped, not moved, and not requested.
- The M2 export surface is `metro export [feeds] [--format opml] [-o <file>]` (agreed).
- The summary fallback is generic (any Media RSS feed), and `/shorts/` entry links are kept (agreed while reviewing the spike).

**Deductions** (from the repository):
- `Fetcher::request` maps every non-2xx status to `MetroError::Network` (`crates/metro-core/src/http/client.rs`), so the resolver needs the HTTP status to report a 404 as not found. The `Fetcher` also has no way to send a request header today.
- The refresh writer sets `kind` from the parsed document on every 200 (`feed_sync/writer.rs::apply_fetch_success`), which would turn a `youtube` feed back into `atom`.
- `parse.rs::fetched_entry` never reads `entry.media`, which is where `feed-rs` puts `media:description`.

**Provisional assumptions** (recorded, to confirm during implementation):
- The Takeout column order (channel id, URL, title) is stable across locales; only the header is localized. To check on a real export.
- Empty folders are neither exported nor created by an import.
- The fetches of a large import (hundreds of feeds) take about as long as a refresh of the same feeds, since they reuse the refresh worker pool; the following write transaction (feeds and their entries) blocks a concurrent refresh writer for less than the 5-second busy timeout. Both are measured by the migration test, without inventing a threshold.

**Missing information**: no real NewPipe or Takeout export is available in the repository; the end-to-end test uses synthetic lists, and one manual run on a real export is planned before the milestone closes.

**Points to confirm**: none blocking (see the questions below).

**Contradictions to flag**:
- The import tickets specify offline imports (entries on the next refresh, imported titles replaceable on the first refresh). The user decided to fetch every new feed at import time instead, rejecting unfetchable ones and keeping the file's titles; the specs and design follow that decision.
- Product spec §5 says "YouTube feeds store the resolved `channel_id`", while the agreed design derives it from the stored canonical URL. The observable behaviour is the same (it is shown by `feeds info`); the spec wording should be aligned when the specs are synced.
- `README.md` (roadmap table) places YouTube resolution and OPML in M1 and read-it-later in M2, which contradicts spec §10. Fixed by this change.
- Spec §7 lists `metro export [feeds|saved|all] [--format opml|json]` and `metro import --format … pocket|json`; M2 delivers only the feed / OPML part, as agreed. `pocket` and `json` are rejected as "not supported yet" until M4.

## Questions

**Blocking**: none.

**Important**:
- *Live resolution beyond one sample.* Problem: the spike covered one large channel from one EU network. Options: (a) proceed and re-run the probe on a small channel and, if possible, a non-EU network before closing the resolver work; (b) block until more samples exist. Recommendation: (a), since the four markers are redundant and the `UC…` fallback exists. Impact: a marker change would only shrink the resolver's coverage, not the contract.
- *One change for the whole milestone.* Problem: M2 has two fairly independent halves (YouTube, import/export). Options: (a) one change, as in M1; (b) two changes. Recommendation: (a), because import depends on the YouTube canonicalization and the exit criterion spans both. Impact: a longer task list, still split into small commits.

**Optional**:
- *Description text clean-up.* Problem: live YouTube descriptions can start with a zero-width space (U+200B), which `trim` keeps. Options: keep the text as-is, or strip zero-width characters. Recommendation: keep it as-is in M2 (display sanitizing is an output concern). Impact: cosmetic.

**Readiness**: finalized. The open items above can be settled during implementation without changing the contract or the task breakdown.

## Impact

- **Core (`crates/metro-core`)**: new `youtube/` (pure identifiers and input classification) and `interchange/` (import engine, export, and pure `formats/` parsers and writer) folders; new `http/youtube.rs` resolver; changes to `http/client.rs` (per-request headers, HTTP status on failures), `parse.rs` (summary fallback), `store/feeds.rs` (feed-URL canonicalization, YouTube placeholders, `FeedInfo.channel_id`), `feed_sync/writer.rs` (kind stays `youtube`), `feed_sync/subscribe.rs` (YouTube input routing, and its new-feed write path shared with imports), `feed_sync/mod.rs` (worker pool extracted for reuse by imports), and `lib.rs`. See `design.md`, Detailed Changes.
- **CLI (`crates/metro-cli`)**: `feeds.rs` (`feeds add` input forms and resolver wiring, `feeds info` channel id); new `data/` folder with the `import` and `export` commands; `lib.rs` command list.
- **Public API**: `subscribe_url` gains a channel-resolver parameter (or a sibling entry point), which ripples to the CLI. `FeedInfo` gains `channel_id` (and the `feeds info --json` object gains a key). No removal.
- **Dependencies**: `quick-xml` 0.42 (already compiled through `feed-rs`) and `csv` (MIT OR Unlicense) become direct workspace dependencies.
- **Data**: no schema change and no migration; YouTube rows stored as `atom` are fixed on their next 200.
- **Fixtures and tests**: `test-fixtures/youtube/` (committed), new `test-fixtures/import/`, and a new `import_integration` test target.
- **Main regression risks**: the feed-URL normalization change affects duplicate detection everywhere a feed URL is compared (covered by the existing dedup tests); the summary fallback changes stored summaries for Media RSS feeds; the `Fetcher` change touches the path every refresh uses (covered by the client status and header tests); extracting the refresh worker pool for imports touches the refresh pipeline (covered by the existing refresh and `refresh_integration` tests); an import during a network outage rejects every new feed and must be re-run.
