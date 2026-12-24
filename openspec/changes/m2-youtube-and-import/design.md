# Design

## Context

See `proposal.md` (Why) for the motivation. This section records the current state the design builds on, then the findings of the YouTube resolution spike.

### Current state

| Area | Path / symbol | Current behaviour | Consequence for M2 |
|---|---|---|---|
| Feed URL normalization | `url.rs::normalize_url` | Generic: lowercases scheme and host, drops fragments, tracking parameters and trailing slashes. Also meant for M3 saved items. | YouTube canonicalization must not go in here. It needs a feed-specific step on top. |
| Feed rows | `store/feeds.rs`: `add_feed`, `find_feed_by_url`, `insert_feed` (`pub(crate)`), `url_placeholders`, `FeedInfo` | `add_feed` stores provisional metadata (kind `rss`, host title, origin site URL) in its own `IMMEDIATE` transaction. `FeedInfo` has no channel id. | Placeholders must know YouTube. The import engine needs the transaction-scoped `insert_feed` / `find_feed_by_url`, not `add_feed`. |
| Folders | `store/folders.rs`: `create_folder`, `ensure_default`, `find_folder` | `create_folder` and `ensure_default` each open their own `IMMEDIATE` transaction. Names are trimmed and ASCII case-insensitive per kind. | An atomic import needs transaction-scoped variants. |
| Refresh writer | `feed_sync/writer.rs::apply_fetch_success(tx, feed_id, result, title_candidate, now, cutoff)` | On a 200, `UPDATE feeds SET kind = <parsed kind>`. It doesn't receive the feed URL. Shared by refresh and `subscribe_feed`. | A `youtube` feed would become `atom` on every refresh. |
| Subscribe | `feed_sync/subscribe.rs`: `subscribe_feed`, `subscribe_url<D: FeedDiscoverer, F: FeedFetcher>` | `subscribe_url` normalizes the input, checks duplicate → folder → network, then makes one discovery request. Every check happens before any write; a dry run writes nothing. | YouTube routing goes in before the discovery path. The signature gains a resolver. |
| Refresh pool | `feed_sync/mod.rs`: private `run_pool`, `worker_loop`, `fetch_isolated`, `write_results`, `persist`, tied to `FeedJob` | Scoped `std::thread` workers fetch while the calling thread persists each result (single writer); panics are isolated per feed. | The import needs the same concurrent fetching without the refresh-specific persistence. Extracted in D16. |
| New-feed write path | `feed_sync/subscribe.rs`: private `preview` (final title, site URL, kind) and `store_subscription` (insert + `apply_fetch_success`) | Only `subscribe_feed` and `subscribe_url` can store a newly fetched feed. The dry-run preview takes the parsed kind. | The import must store fetched feeds the same way, and the preview must report `youtube`. Shared in D16. |
| HTTP client | `http/client.rs`: `Fetcher::{fetch, get}`, private `request` | Every non-2xx status except 304 becomes `MetroError::Network(String)`, so the status is lost. No per-request headers. Limits: 30 s connect, 60 s read, 10 MiB body, 5 redirects, `USER_AGENT`. | The resolver needs the status (404 → not found) and a `Cookie` header. |
| Discovery | `http/discovery.rs`: `FeedDiscoverer`, `HttpDiscoverer`, `discovery_config()` (15 s overall `DISCOVERY_TIMEOUT`) | One request; the body is parsed as a feed first, then scanned as HTML with `scraper`. | Pattern to copy for `ChannelResolver`, and the same limits. |
| Parser | `parse.rs::fetched_entry` | `summary` comes from `entry.summary` only; `entry.media` is never read. | YouTube entries are stored without any text. |
| Errors | `error.rs::MetroError` | `Generic`(1), `Usage`(2), `NotFound`(3), `Network`(4), `PartialSuccess`(5). The variants are the user-visible exit codes. | No new variant: the HTTP status stays inside `http/`. |
| CLI | `metro-cli/src/lib.rs::Commands`, `feeds.rs::run/add`, `refresh.rs` (`report.exit_status()`), `output.rs` (`Output`, `sanitize`) | `feeds add` wires `HttpDiscoverer::default()` and `Fetcher::default()`; the tests inject a mock that is both the discoverer and the fetcher. | `import` / `export` follow `refresh.rs`'s report and exit-status pattern. |
| Test support | `feed_sync/test_support.rs::MockFetcher`, `test_utils::load_fixture`, `test_utils::temp_db_path`, `db::open_in_memory` | Mock fetcher with call counting; fixtures under `test-fixtures/`. | The resolver and import tests reuse them. |
| Dependencies | root `Cargo.toml`, `deny.toml` | `quick-xml` 0.42 is already in `Cargo.lock` (through `feed-rs`). `csv` is absent. Licence allow-list: MIT, Apache-2.0, BSD-3-Clause, ISC, Zlib, Unicode-3.0. | `csv` (MIT OR Unlicense) passes through MIT. |
| Schema | `db/migrations/v001__init.sql` | Released databases are at `user_version = 1`. | No schema change: the channel id is derived from the URL. |

### YouTube resolution spike findings (2026-12-23)

The spike was a throwaway probe built on the production `Fetcher` settings (`USER_AGENT`, timeouts, 10 MiB cap, no cookie jar), following redirects by hand so each hop was visible. It ran from an EU network (YouTube answered with `gl=FR`) against the official YouTube channel (`UCBR8-60-B28hp2BmDPdntcQ`). Each of the four URL forms was requested three times: with no cookie, with `SOCS=CAI`, and with `CONSENT=YES+cb`.

**Requests**

| Form | No cookie | `SOCS=CAI` | `CONSENT=YES+cb` | Body |
|---|---|---|---|---|
| `/@YouTube` | `302 → consent.youtube.com/m?continue=…`, `303 →` same URL with `?cbrd=1&ucbcb=1`, `200` | `200`, no redirect | same as no cookie (ignored) | ~2.52 MB |
| `/c/YouTube` | same three hops | `200` | same as no cookie | ~2.51 MB |
| `/user/YouTube` | same three hops | `200` | same as no cookie | ~2.52 MB |
| `/channel/UCBR8-60-B28hp2BmDPdntcQ` | same three hops | `200` | same as no cookie | ~2.52 MB |
| `/@<unknown handle>` | consent hops, then `404` | `404` | consent hops, then `404` | 758 B ("404 Not Found") |

- The unmodified `Fetcher::get` reached the real page for all four forms: 2 redirects, within the limit of 5. The consent wall therefore doesn't block the current stack. `SOCS=CAI` only saves two hops.
- No real consent form could be captured, even with a browser User-Agent: `consent.youtube.com/m` always redirected straight back.
- `/c/` and `/user/` answer on their own URL, with no redirect to `/@handle`.
- Every page fits well under the 10 MiB cap (about 25 %). The 404 is mapped to `MetroError::Network` by today's `Fetcher`.

**Channel id markers**, identical on every page and form, all carrying the right id:

| Marker | Present | Position in the ~2.52 MB page |
|---|---|---|
| `<link rel="canonical" href=".../channel/UC…">` | yes | ~0.88 MB, **after** the first `</head>` (~0.83 MB) |
| `<meta itemprop="identifier" content="UC…">` | yes | ~0.88 MB |
| `<link rel="alternate" type="application/rss+xml" href="...channel_id=UC…">` | yes | ~0.88 MB |
| `<meta property="og:url">` → `/channel/UC…` | yes (duplicates canonical) | ~0.88 MB |
| `"externalId":"UC…"` | exactly 1 occurrence | ~2.49 MB, near the end |
| `"channelId":"UC…"` | absent | n/a |
| `"browseId":"UC…"` | 40 distinct values (featured and related channels) | from ~0.89 MB |

- `UC…`-shaped substrings appear inside base64 blobs (for example the visitor data) from ~65 KB onward. Taking the first `UC…` string of the page would pick garbage.
- Consequences:
  - Parse the whole body; don't stop at `</head>`.
  - Scan the whole body for `externalId`.
  - Never use `browseId`, `channelId`, or a free-form `UC…` search.

**Atom feed** (`feeds/videos.xml?channel_id=…`, 15 entries, ~19 KB, `text/xml`), parsed with `parse::parse_feed`:
- Correct: kind `atom`, title, `site_url` `/channel/UC…`, guids `yt:video:<id>`, dates.
- Lost descriptions: `summary` and `content` are absent on every entry. The description lives only in `<media:group><media:description>`, which `feed-rs` exposes as `entry.media[0].description` (`text/plain`) and `parse.rs` ignores. 2 of the 15 descriptions were non-empty; the Shorts' descriptions were empty (`<media:description></media:description>`).
- Links: 13 of the 15 entry links are `/shorts/<id>`; regular videos use `/watch?v=<id>`.
- Feed-level identifiers: the `self` link uses `http://`, and the feed-level `<id>` / `<yt:channelId>` drop the `UC` prefix (the entry-level `<yt:channelId>` keeps it).
- A live description can start with a zero-width space (U+200B), which `trim` keeps.

**Fixtures** (committed in `test-fixtures/youtube/`, synthetic, under 9 KB each):
- `channel-page.html`: the markers after `</head>`, a `UC…`-shaped base64 decoy, a decoy first `browseId`, and `externalId` near the end.
- `consent-page.html`: a modelled consent form with no marker.
- `videos.xml`: a Short with an empty description, and two regular videos with descriptions, one containing escaped characters.

**Spike limits**: one large channel, one EU location, one run. The re-check below adds a second, very small channel.

**Live re-check (2026-12-24)**: `HttpChannelResolver::default()` resolved the handle of a very small community channel (no video in its feed), from the same EU (FR) network, in three requests in total.
- The handle resolved in one request (about 0.3 s). The resolved id's Atom feed has a title matching the handle, and a `/channel/` site URL with the same id.
- With `SOCS=CAI` the page is still a direct `200` with no redirect. It weighs about 0.93 MB, so the size depends on the channel.
- All four markers are present and agree, each exactly once: the canonical link, the RSS link and the identifier meta at ~0.88 MB, after the first `</head>` (~0.83 MB), and `externalId` at ~0.90 MB.
- `channelId` is still absent; two `browseId` keys hold `UC…` values.
- Non-EU network: environment limitation, none was available.

### Other findings that shape the design

- `add_feed` gives non-YouTube feeds the provisional kind `rss` until their first refresh. The import tickets built imports on that offline path; the decision to fetch at import time (D10) means imported feeds get their real kind, title and entries at once, and an OPML round trip preserves kinds for reachable feeds.
- `RefreshReport::exit_status` returns `Generic` when *all* feeds failed. The agreed import rule is simpler: any failed item gives `PartialSuccess` (exit 5), even when every item failed. The import file was read and parsed, so the command itself worked.

## Goals / Non-Goals

**Goals:**
- Keep the layering of `CLAUDE.md`:
  - network access only in `http/`;
  - database access only in `store/` and in `interchange/import.rs` / `interchange/export.rs`;
  - pure code in `youtube/` and `interchange/formats/`;
  - `mod.rs` files thin, with `pub use` re-exports.
- One feed-URL normalization used everywhere a feed URL is stored or compared.
- Every new behaviour testable without the network: mock resolver, mock fetcher, local `TcpListener` server, fixtures.
- No change to `MetroError`, the schema, or existing command output beyond what the specs list.

**Non-Goals:**
- A general cookie jar or header API for every request: only the resolver sends a header.
- Resolving handles during import.
- A generic "interchange" abstraction for M4 formats beyond leaving room for them (`ImportFormat`, `export.rs`).
- Cleaning zero-width characters from descriptions.

## Decisions

### D1: A pure `youtube/` module owns every YouTube rule
**Chosen**: a new `crates/metro-core/src/youtube/` folder with no I/O:
- `channel.rs`: `ChannelId` newtype (`UC` + 22 base64url characters, case preserved).
- `input.rs`: `classify_input(&str) -> Result<YoutubeInput, MetroError>`, with variants `ChannelId`, `Handle`, `LegacyName`, `Unsupported { reason }` and `NotYoutube`. A channel feed URL is classified as `ChannelId`; a playlist feed URL is `NotYoutube`.
- `feed_url.rs`: `canonical_feed_url`, `channel_id_from_feed_url`, `channel_url`, `page_url` (percent-encoded handle or name).
- `page.rs`: `extract_channel_id(html)`, the ordered marker extraction (D7). It parses HTML but does no I/O.

`mod.rs` re-exports the API (`youtube::ChannelId`, `youtube::classify_input`, …). Dependencies: `url`, `error`, `scraper`.
**Why**: the same rules serve `feeds add`, NewPipe, Takeout, OPML, the store and the writer. Keeping them pure makes the classification table and the marker order testable without a server.
**Alternatives**:
- Put the rules in `url.rs`: it would mix YouTube with generic normalization, which M3 reuses.
- Put marker extraction in `http/youtube.rs`: that mixes parsing with transport, and the extraction tests would need a server.

### D2: The channel id is derived from the canonical feed URL, not stored
**Chosen**: no new column. `FeedInfo.channel_id: Option<String>` is computed with `youtube::channel_id_from_feed_url(&url)` when the info is loaded. "Same channel" means "same channel id read from the feed URL": new rows always hold the canonical URL, and rows written by v0.1.0 under another variant are matched by id at lookup (D3).
**Why**: released databases are already at `user_version = 1`, so editing v001 in place would never reach them; deriving keeps one source of truth. Product spec §5 ("store the resolved `channel_id`") is satisfied in observable behaviour. Its wording is flagged in the proposal.
**Alternatives**: a `channel_id` column, which needs a v002 migration before the M5 freeze point, for no behavioural gain.

### D3: A feed-URL normalization step wraps the generic one
**Chosen**: `store/feeds.rs` gains `normalize_feed_url(raw) -> Result<String, MetroError>`: `url::normalize_url`, then, when `youtube::channel_id_from_feed_url` recognizes a channel feed, its `canonical_feed_url`. Every place that stores or compares a feed URL calls it:
- `add_feed` and `subscribe_feed`;
- `subscribe_url`'s duplicate short-circuit;
- the `Discovery::Link` result (through `subscribe_feed`);
- the import engine.

`url_placeholders` returns kind `Youtube` and `youtube::channel_url` for a canonical channel feed URL.

Databases written by v0.1.0 can hold a channel feed under a non-canonical URL, so `find_feed_by_url`, shared by every duplicate check, prefers the exact URL and otherwise falls back to the lowest-id row whose URL has the same channel id. The stored URL is not rewritten.
**Why**: the store owns the duplicate key, and one entry point removes the risk of one path forgetting the YouTube step. `url::normalize_url` stays generic for M3.
**Alternatives**: canonicalize inside `url::normalize_url` (leaks the feed rule into saved items), or at each call site (easy to miss one).

### D4: The writer derives `kind` from the stored URL
**Chosen**: `apply_fetch_success` gains the feed's stored (normalized) URL as a parameter. On a 200, `kind` is `youtube` when `youtube::channel_id_from_feed_url(url)` matches, else the parsed kind. Every caller already holds the URL: the refresh job row, `subscribe_feed`, and the import write phase. The same rule computes the kind of the dry-run preview (`subscribe.rs::preview`, which becomes the shared new-feed metadata builder of D16), so `feeds add @handle --dry-run` reports `youtube`. The writer's module-doc table is updated.
**Why**: it keeps "content decides the kind" for every other feed, and it fixes rows already stored as `atom` on their next 200, with no migration.
**Alternatives**:
- A SQL guard `CASE WHEN kind = 'youtube' THEN kind ELSE ?1 END`: doesn't fix existing `atom` rows.
- Reading the URL back inside the writer: an extra query per feed for data the callers already have.

### D5: The summary falls back to `media:description`; Shorts links are kept
**Chosen**: in `parse.rs::fetched_entry`, `summary = text_content(entry.summary)`, else the first non-blank `text_content` of `entry.media[*].description`. `content` is unchanged. Entry URLs are not rewritten, so `/shorts/<id>` stays.
**Why**:
- The description fallback is generic Media RSS behaviour (podcasts and video feeds use it too), and `parse.rs` must not know YouTube.
- `/shorts/` is the only signal in the feed that a video is a Short, which post-MVP `hide_shorts` needs.
- Entry dedup keys on the guid first, so the link form doesn't matter there.
- The spec §6 "Saving" canonicalization (`shorts/ID` → `watch?v=ID`) applies to deduplicated URLs (subscriptions, M3 saved items), not to stored entry links.

The `parse.rs` module docs record both rules.
**Alternatives**:
- A YouTube-only rule in the writer: wrong layer.
- Rewriting Shorts to `watch?v=`: loses information and doesn't help dedup.

### D6: The fetcher exposes status-preserving GETs with extra headers
**Chosen**: `http/client.rs` gains a public `HttpResponse { status, final_url, content_type, body }` and `Fetcher::get_with(url, headers: &[(&str, &str)]) -> Result<HttpResponse, MetroError>`. It applies the same limits; transport failures, limits and the body cap stay `MetroError::Network`. It returns any status, letting the caller map it, and reads error bodies under the same cap. The private `request` takes the header list and is shared by `fetch`, `get` and `get_with`, so the existing status mapping of `fetch` / `get` is unchanged.
**Why**:
- `MetroError` variants are user-visible contracts, so the HTTP status should not leak into them.
- A dedicated method keeps every existing caller and test untouched.
- Headers are per request, so the refresh path never sends the cookie.
**Alternatives**:
- An `extra_headers` field on `FetchConfig`: the config is shared, and the cookie would leak into feed fetches made with that config.
- A `Network { status }` variant: changes the error contract.

### D7: `ChannelResolver` in `http/youtube.rs`, extraction in `youtube/page.rs`
**Chosen**: `http/youtube.rs` holds a `ChannelResolver` trait (`resolve(&self, page: ChannelPage<'_>) -> Result<ChannelId, MetroError>`; `ChannelPage` comes from `youtube/` and already covers exactly a handle or a legacy name, so no separate query type is needed) and `HttpChannelResolver { fetcher, base_url }`. The resolver:
- uses `discovery_config()` limits (15 s overall) and `Default` with `https://www.youtube.com`;
- makes one `get_with(page_url, &[("Cookie", "SOCS=CAI")])`;
- maps errors:
  - 404 → `NotFound` with the hint "pass the channel's UC… id instead";
  - another non-2xx → `Network`;
  - a final URL whose host is `consent.youtube.com` → `NotFound` with the same hint, checked by a small pure function unit-tested directly, since a local server can't pose as that host;
  - otherwise, `youtube::extract_channel_id(body)`.

The extraction tries, in order:
1. the `href` of `link[rel="canonical"]`, as a `/channel/<id>` path;
2. `meta[itemprop="identifier"]` `content`;
3. the `channel_id` query parameter of `link[rel="alternate"][type="application/rss+xml"]`;
4. a whole-body scan of `"externalId":"`, taking the value up to the next `"`.

Every candidate goes through `ChannelId` validation, and an invalid value falls through to the next marker. No match → `NotFound` with the hint. The module docs list the order and the excluded keys.
**Why**:
- The order follows the spike: the cheapest, most semantic markers first, and the JSON last because it sits at the end of a 2.5 MB body.
- `scraper` finds `<link>` / `<meta>` anywhere in the tree, so markers after `</head>` are handled.
- The trait mirrors `FeedDiscoverer`, so `subscribe_url` and the CLI tests inject a mock.
**Alternatives**:
- Follow the RSS alternate link only: one marker, no fallback.
- A regex over the page for `UC…`: picks the decoys the spike found.
- Truncating at `</head>`: would miss every marker.

### D8: `subscribe_url` routes YouTube input with a resolver parameter
**Chosen**: `subscribe_url` gains a `resolver: &R` (`R: ChannelResolver`) parameter and starts with `youtube::classify_input`:
- `Unsupported` → `Usage` with a hint (no network).
- `ChannelId(id)` → `subscribe_feed(canonical_feed_url(id), …)`, which checks the duplicate, then the folder, before its single fetch.
- `Handle` / `LegacyName` → validate the explicit title and the folder first (neither needs the network), then `resolver.resolve`, then `subscribe_feed` with the canonical URL. The duplicate check can only happen after resolution.
- `NotYoutube` → the existing path, its duplicate short-circuit now using `normalize_feed_url`.

The `//!` flow docs of `subscribe.rs` are updated. The CLI passes `HttpChannelResolver::default()`.
**Why**: one entry point for "what the user typed" keeps the CLI and the future TUI identical. Validating the folder before resolving keeps the "fails before network access" rule for every input.
**Alternatives**: a sibling `subscribe_input` (two near-identical public entry points), or classification in the CLI (product logic in a frontend).

### D9: `interchange/` layout
**Chosen**: a new `crates/metro-core/src/interchange/` folder:
- `mod.rs`: docs, private `mod`s, `pub use`.
- `model.rs`:
  - `ImportItem { url, title: Option<String>, folder: Option<String> }`;
  - `ItemFailure { location: Option<String>, url: Option<String>, reason }`;
  - `ParsedImport { items, failures }`;
  - `ImportOptions { folder_override, dry_run, concurrency: Option<usize> }`;
  - `ImportReport { added, skipped, failed }`, where added items carry the feed ID, URL, title, kind, folder and new entry count (`Serialize`, with `exit_status()`);
  - `ImportFormat { Opml, NewPipe, Takeout }` (`FromStr`; `pocket` and `json` → `Usage` "not supported yet").
- `detect.rs`: `detect_format(&[u8])`, `parse_import(&[u8], ImportFormat) -> Result<ParsedImport, MetroError>`.
- `import.rs`: `import_feeds(conn, fetcher: &impl FeedFetcher, parsed, options, progress: Option<&Sender<ImportProgress>>)`, the only importing file that touches `store/`. It reaches the network only through the injected `FeedFetcher`, as `subscribe_feed` does.
- `export.rs`: `export_feeds_opml(conn, &mut dyn Write) -> Result<ExportSummary, MetroError>`, which reads through `store/`.
- `formats/mod.rs` with `opml.rs` (reader and writer), `newpipe.rs` and `takeout.rs`: pure, no DB.

Parsers return per-item failures next to items, so `import_feeds` merges them into one report.
**Why**: OPML, NewPipe and Takeout differ only in parsing. Deduplication, folders, fetching, dry run and the report are product rules written once. `CLAUDE.md`'s module layout asks for exactly this split.
**Alternatives**: one module per format that writes to the DB (three copies of the rules).

### D10: Imports fetch first, then write in one transaction
Decided on 2026-12-23, replacing the earlier "offline import" agreement:
- every new feed is fetched at import time;
- a feed whose fetch fails is rejected (not written, reported as failed);
- a dry run fetches too;
- a title from the file wins over the feed's declared title.

**Chosen**: `import_feeds` runs three phases.
1. **Plan** (reads only, no write lock):
   - `normalize_feed_url` each item; a failure becomes a failed item.
   - Pick the folder name (override, else the item's folder, else `Unsorted`); a name that is blank after trimming fails its item.
   - Skip duplicates within the file and against the database (`find_feed_by_url`), reporting the existing ID and folder.
2. **Fetch** (no database lock): fetch the remaining items concurrently through the shared worker pool (D16), with the refresh default concurrency, emitting `ImportProgress { completed, total }`.
   - A failed fetch, a panic in the fetcher, or a body without feed content becomes a failed item with the error message.
   - Requests are unconditional (no stored validators).
3. **Write**: one `IMMEDIATE` transaction for the successful fetches, in file order.
   - Re-check the duplicate: a feed subscribed by another process meanwhile is skipped.
   - Look up or create the folder with new transaction-scoped helpers in `store/folders.rs` (`ensure_default_in(tx)`, `find_or_create_feed_folder_in(tx, name)`), which the public functions now call too.
   - Insert the feed through the shared new-feed write path (D16): kind (with the YouTube rule of D4), site URL, title (the file's title, else the declared one, else the host), entries inside the default window, validators and `last_fetch`.

A real run commits; a dry run runs the same write phase and **rolls back**. A database error rolls back and is returned.
**Why**:
- Imported feeds are complete at once (real kind, title, entries), like `feeds add`, which the user asked for.
- Fetching before taking the write lock means a slow network never blocks a concurrent refresh or a TUI.
- One write transaction keeps the import atomic, and a dry run through the same code gives exactly the real report (folder creation, duplicates and fetch failures included).
- Treating the file's title as explicit keeps the names the user chose in their old reader; NewPipe and Takeout titles are the channel names anyway.

**Alternatives**:
- Offline import with a later refresh: the earlier agreement, rejected because feeds stay provisional (kind `rss`, host title, no entries) until a refresh.
- Keep unreachable feeds with an error state: no subscription is lost during an outage, but dead feeds get imported. Rejected for consistency with `feeds add`.
- `subscribe_feed` per item: one transaction and one sequential request each, too slow for hundreds of feeds.
- Fetch inside the transaction: holds the write lock during network access.

**Trade-offs**:
- An import during a network outage rejects every new feed and must be re-run. The report says why.
- A dry run of a large file makes as many requests as the real import.

### D11: Format detection sniffs content
**Chosen**: `detect_format` strips a UTF-8 BOM, then runs these checks, each of which tolerates leading whitespace:
- **OPML**: a `quick-xml` read up to the first start element, skipping the declaration, comments and a DOCTYPE, finds the name `opml`.
- **NewPipe**: `serde_json` parses an object whose `subscriptions` is an array.
- **Takeout**: the `csv` reader finds a first data row (after an optional header) whose first cell is a valid `ChannelId`.
- Anything else → `Usage` "cannot detect the format of the file; pass --format opml|newpipe|takeout".

The NewPipe key stays specific (`subscriptions`), so the M4 full-JSON format can be told apart.
**Why**: file extensions lie (`.xml`, `.txt`, renamed downloads), and parsing is the authoritative test.
**Alternatives**: extensions (unreliable), or ask the user (hurts the one-command exit criterion).

### D12: Parsers
**Chosen**:
- **OPML** (`quick-xml` streaming reader, UTF-8 assumed): `xmlUrl` matched case-insensitively. A stack of enclosing non-feed outlines gives the outermost one as folder. Title from `title`, else `text`. Entities are unescaped only from the predefined XML set, so DTD entities are never expanded; a document using an undefined entity is a parse error. Errors → `Generic` with the byte position.
- **NewPipe** (`serde_json`, unknown fields ignored): `service_id == 0` and `classify_input(url)` gives a `ChannelId` → the canonical URL, titled with `name`. Other services → failed item "unsupported service"; YouTube URLs without an id → failed item suggesting `metro feeds add`.
- **Takeout** (`csv`, 3 columns by position, their number checked by the parser because the crate only compares rows with each other): BOM stripped, a first row whose first cell isn't a `ChannelId` is the header, and blank lines are skipped. An invalid id falls back to `classify_input` on the URL column; when both fail, the row fails with its 1-based number. A record with another column count → `Generic` "not a Takeout subscriptions file".
- Imported items carry `title` and, for OPML only, `folder`.

**Why**: the formats are simple. Permissive parsing (case-insensitive attributes, outlines without `type`) matches what other readers emit, while the safety rules (no entity expansion, size bounded by the local file) stay strict.
**Alternatives**: `roxmltree` / `serde_xml` (a new crate; `quick-xml` is already compiled), header-name matching for Takeout (localized headers break it).

### D13: OPML export writer
**Chosen**: `formats/opml.rs::write_opml(&ExportTree, &mut dyn Write)` uses the `quick-xml` writer to produce:
- OPML `version="2.0"`;
- a `head` with `title` "Metro subscriptions" and an RFC 822 `dateCreated` (via `jiff`);
- in the `body`, the `Unsorted` feeds first as top-level outlines, then one outline per non-empty folder, in folder order;
- feeds sorted by title (case-insensitive), then URL;
- per feed: `type="rss" text title xmlUrl htmlUrl`.

Characters XML 1.0 forbids are removed before escaping. `export.rs` builds the tree from `store/feeds.rs::list_feeds` and `store/folders.rs::list_folders` and returns the feed and folder counts.
**Why**: OPML 2.0 is what readers expect. The deterministic order makes the output diffable and testable byte for byte (apart from `dateCreated`, which tests inject or ignore).
**Alternatives**: string templates (escaping bugs).

### D14: CLI `data/` folder for `import` and `export`
**Chosen**: `crates/metro-cli/src/data/` holds `mod.rs`, `import.rs` and `export.rs`. `Commands::Import(ImportArgs)` and `Commands::Export(ExportArgs)` go in `lib.rs`.
- **Import**:
  - reads the whole file: `NotFound` → exit 3, other I/O errors → exit 1;
  - parses `--format` into `ImportFormat` (default `auto`);
  - resolves `--folder` by name only (creation is the engine's job);
  - calls `import_feeds` with `Fetcher::default()` and the default concurrency; the handler is generic over `FeedFetcher`, like `feeds add`, so tests inject `MockFetcher`;
  - draws `Fetching feeds: <done>/<total>` on stderr from the progress channel, with the same terminal and `--json` rules as `refresh`;
  - prints the report with `Output` (rows sanitized), then the summary with the new entry count;
  - when added feeds have `new_entries` 0, prints a note after the summary, such as "14 added feeds have no entry from the last 30 days" (the number of days comes from the core constant). Quiet channels otherwise look like a failed import. The CLI counts them from the report; `--json` already carries `new_entries` per feed, so it gets no note;
  - maps `report.exit_status()`.
- **Export**:
  - the `scope` positional accepts only `feeds`, and `--format` only `opml`; anything else is a clap value error, exit 2;
  - the document is built in memory first, so a database error leaves every file untouched;
  - without `-o`, it goes to stdout unchanged, and `--json` doesn't change the document;
  - with `-o`, it writes a sibling temp file (`.<name>.tmp-<pid>`) in the target directory, flushes, then `fs::rename` over the target (which replaces it on every platform), removes the temp file on error, and prints a status line or JSON object;
  - the temp file is created exclusively and synced before the rename. Permission bits of a replaced file are kept, its owner and group are not. Symlinks are followed, and a broken one is an error;
  - the database in use is never a valid target: replacing it would destroy all the user's data. When an existing target can't be compared with it, the export is refused.

**Why**:
- Spec §7 groups the commands under "Data", and `CLAUDE.md` asks for a folder per command family.
- An atomic rename never leaves a truncated export, and the parent directory must already exist, so a missing directory fails with nothing created.
**Alternatives**:
- The `tempfile` crate: a new dependency for a few lines.
- Writing in place: a failed export truncates the old file.

### D15: Tests and live checks
**Chosen**:
- **Resolver**: tested against a local `TcpListener` server, like `http/client.rs`: a 200 page, a 302 → 303 bounce back to the page, 404, 500, and a slow response with a short timeout. Each test asserts the `Cookie` header was sent.
- **Live**: one `#[ignore]` live test resolves a well-known handle, in a new `tests/youtube_live.rs` target, so it can run without the import fixtures.
- **Import fetching**: engine and CLI tests use `MockFetcher` (served fixtures, failures, panics) and assert request counts; the CLI end-to-end tests through `run()` cover only paths that make no request (duplicates, file and format errors), since `run()` wires the real fetcher.
- **Migration**: the end-to-end test is a new `tests/import_integration.rs` target, with 200-channel NewPipe and Takeout lists generated in code. It runs import → refresh with a mock fetcher serving `test-fixtures/youtube/videos.xml` → OPML round trip.
- **Probe**: the spike's probe is not merged.
- **New fixtures**: `test-fixtures/import/` holds `subscriptions.opml`, `subscriptions-nested.opml`, `subscriptions-broken.opml`, `newpipe.json`, `takeout.csv` and `takeout-fr.csv`.

**Why**: CI stays offline and deterministic (`CLAUDE.md`), and the live test documents how to re-check YouTube when markers change.

### D16: Shared worker pool and new-feed write path
**Chosen**: two extractions inside `feed_sync/`, so imports reuse the refresh and subscribe code instead of copying it.
- **Worker pool**: a new private-to-the-crate `feed_sync/pool.rs` takes the thread pool out of `feed_sync/mod.rs::run_pool`. It exposes `fetch_concurrently(fetcher, requests: &[FetchRequest { url, etag, last_modified }], workers, on_result: impl FnMut(usize, Result<FetchResult, MetroError>) -> Result<(), MetroError>)`, with panic isolation (`fetch_isolated`) and the stop flag. `on_result` runs on the calling thread, which stays the single writer. `refresh_feeds` keeps its behaviour by passing its `persist` step as `on_result`; the import collects the results for its write phase.
- **New-feed write path**: `subscribe.rs`'s private `preview` and the insert half of `store_subscription` become `pub(crate)` functions in `feed_sync/writer.rs`:
  - `new_feed_metadata(normalized_url, explicit_title, result)`: final title, site URL and kind with the YouTube rule.
  - `insert_fetched_feed(tx, metadata, folder_id, result, now, cutoff)`: `insert_feed`, then `apply_fetch_success`.

  `subscribe_feed` and the import use them inside their own transactions.

**Why**:
- One worker pool (concurrency, panic isolation, the single-writer pattern) and one definition of "store a newly fetched feed" keep `feeds add`, `refresh` and `import` consistent.
- `CLAUDE.md` puts everything that writes fetched data in `feed_sync/`.

**Alternatives**:
- A second thread pool in `interchange/`: duplicated concurrency code.
- Calling `refresh_feeds` after inserting placeholder rows: it needs rows first, which conflicts with rejecting unfetchable feeds and with fetching before the write lock.

## Detailed Changes

| File | Action | Affected component | Change to make | Justification | Risks |
|---|---|---|---|---|---|
| `crates/metro-core/src/youtube/mod.rs` | Create (new path) | YouTube rules | Docs (input forms, marker order, excluded keys), private `mod channel; mod input; mod feed_url; mod page;`, `pub use` | D1 | None |
| `crates/metro-core/src/youtube/channel.rs` | Create (new path) | `ChannelId` | Newtype with `FromStr`, `Display`, `as_str` | D1 | Case handling |
| `crates/metro-core/src/youtube/input.rs` | Create (new path) | Input classification | `YoutubeInput`, `classify_input` | D1, D8 | Mis-classified edge forms (covered by a table test) |
| `crates/metro-core/src/youtube/feed_url.rs` | Create (new path) | Canonical URLs | `canonical_feed_url`, `channel_id_from_feed_url`, `channel_url`, `page_url` | D1, D3 | Percent-encoding of Unicode handles |
| `crates/metro-core/src/youtube/page.rs` | Create (new path) | Marker extraction | `extract_channel_id(html)` with the ordered markers | D7 | YouTube layout changes |
| `crates/metro-core/src/lib.rs` | Modify | Module list | `pub mod youtube; pub mod interchange;` and the doc list | `CLAUDE.md` layout | None |
| `crates/metro-core/src/parse.rs` | Modify | Entry normalization | `media:description` summary fallback; module docs on Shorts links | D5 | Summaries change for Media RSS feeds |
| `crates/metro-core/src/store/feeds.rs` | Modify | Feed store | `normalize_feed_url`; YouTube-aware `url_placeholders` (kind and site URL); `FeedInfo.channel_id`; docs | D2, D3 | Dedup regressions (existing tests) |
| `crates/metro-core/src/models/` (`FeedKind`) | Unchanged | Models | `FeedKind::Youtube` already exists | n/a | n/a |
| `crates/metro-core/src/feed_sync/writer.rs` | Modify | Refresh writer | `apply_fetch_success` takes the feed URL; kind rule; `new_feed_metadata` and `insert_fetched_feed` moved here from `subscribe.rs`; module-doc table | D4, D16 | Both callers must pass the stored URL |
| `crates/metro-core/src/feed_sync/mod.rs` | Modify | Refresh pool | Pass the job URL to the writer; `run_pool` delegates to `pool::fetch_concurrently` with `persist` as the result handler; `mod pool;` | D4, D16 | Refresh regressions (existing tests) |
| `crates/metro-core/src/feed_sync/pool.rs` | Create (new path) | Worker pool | `FetchRequest`, `fetch_concurrently` (scoped threads, panic isolation, stop flag, caller-side result handler) | D16 | Behaviour must match the old pool |
| `crates/metro-core/src/feed_sync/subscribe.rs` | Modify | Subscribe | `normalize_feed_url`; resolver parameter and YouTube routing in `subscribe_url`; uses the shared new-feed write path; flow docs | D3, D8, D16 | Signature change ripples to the CLI |
| `crates/metro-core/src/feed_sync/test_support.rs` | Modify | Test support | A `MockResolver` with call counting | D8 | None |
| `crates/metro-core/src/http/client.rs` | Modify | Fetcher | `HttpResponse`, `Fetcher::get_with`, header list in `request` | D6 | Touches the refresh request path |
| `crates/metro-core/src/http/youtube.rs` | Create (new path) | Resolver | `ChannelResolver` (takes the `ChannelPage<'_>` of `youtube/`, which already covers exactly a handle or a legacy name), `HttpChannelResolver`, consent check, error mapping | D7 | Live YouTube behaviour |
| `crates/metro-core/src/http/mod.rs` | Modify | HTTP module | `pub mod youtube;` and a doc line | `CLAUDE.md` layout | None |
| `crates/metro-core/src/store/folders.rs` | Modify | Folder store | Transaction-scoped `ensure_default_in` / `find_or_create_feed_folder_in`, reused by the public functions | D10 | Must keep the current public behaviour |
| `crates/metro-core/src/interchange/mod.rs` | Create (new path) | Interchange | Docs, `mod`s, `pub use` | D9 | None |
| `crates/metro-core/src/interchange/model.rs` | Create (new path) | Shared types | `ImportItem`, `ItemFailure`, `ParsedImport`, `ImportOptions`, `ImportReport`, `ImportFormat`, `ExportSummary` | D9 | None |
| `crates/metro-core/src/interchange/import.rs` | Create (new path) | Import engine | `import_feeds`: plan, concurrent fetch, one write transaction, dry-run rollback, progress | D10 | Import duration on large files; outage rejects everything |
| `crates/metro-core/src/interchange/export.rs` | Create (new path) | Export | `export_feeds_opml` | D13 | None |
| `crates/metro-core/src/interchange/detect.rs` | Create (new path) | Detection | `detect_format`, `parse_import` | D11 | False positives (negative tests) |
| `crates/metro-core/src/interchange/formats/mod.rs` | Create (new path) | Formats | `mod opml; mod newpipe; mod takeout;`, `pub use` | D9 | None |
| `crates/metro-core/src/interchange/formats/opml.rs` | Create (new path) | OPML | `parse_opml`, `write_opml` | D12, D13 | Dialect variety |
| `crates/metro-core/src/interchange/formats/newpipe.rs` | Create (new path) | NewPipe | `parse_newpipe` | D12 | Format drift |
| `crates/metro-core/src/interchange/formats/takeout.rs` | Create (new path) | Takeout | `parse_takeout` | D12 | Column order assumption |
| `Cargo.toml` (root) | Modify | Workspace deps | `quick-xml = "0.42"`, `csv = "1"` | D12 | `cargo deny` licences (both pass) |
| `crates/metro-core/Cargo.toml` | Modify | Core deps and tests | `quick-xml`, `csv` (`workspace = true`); `[[test]] import_integration` and `youtube_live` with `required-features = ["test-utils"]` | D12, D15 | None |
| `crates/metro-cli/src/feeds.rs` | Modify | `feeds add` / `feeds info` | Help text for the new forms, resolver wiring, mock injection, channel id line, module exit-code table | D8 | Existing CLI tests |
| `crates/metro-cli/src/data/mod.rs` | Create (new path) | Data commands | Docs, `mod import; mod export;`, `pub use` | D14 | None |
| `crates/metro-cli/src/data/import.rs` | Create (new path) | `import` command | Args, file read, `import_feeds` with `Fetcher::default()`, stderr progress, report rendering, exit status | D14 | None |
| `crates/metro-cli/src/data/export.rs` | Create (new path) | `export` command | Args, stdout or atomic file write, status line | D14 | Windows rename semantics (CI) |
| `crates/metro-cli/src/lib.rs` | Modify | Command list | `Commands::Import`, `Commands::Export`, dispatch; help-listing tests | D14 | None |
| `test-fixtures/youtube/*` | Unchanged (committed) | Fixtures | Spike fixtures | Context | None |
| `test-fixtures/import/*` | Create (new path) | Fixtures | OPML (flat, nested, broken), NewPipe, Takeout (English, French with BOM) | D12 | Must stay synthetic |
| `crates/metro-core/tests/feed_fixtures.rs` | Modify | Fixture tests | `youtube/videos.xml` case | D5 | None |
| `crates/metro-core/tests/import_integration.rs` | Create (new path) | Migration test | Generated 200-channel lists imported with a mock fetcher, refresh, round trip | D15 | Test runtime |
| `crates/metro-core/tests/youtube_live.rs` | Create (new path) | Live test | `#[ignore]` handle resolution | D15 | None in CI |
| `openspec/specs/*` | Modify / Create | Specs | Sync of the deltas at the end | Spec workflow | Drift |
| `README.md` | Modify | Docs | Roadmap table aligned with spec §10; "Available now (M2)" section | Contradiction in the proposal | None |
| `CLAUDE.md` | Modify | Agent docs | Architecture section: `youtube/`, `http/youtube.rs`, `interchange/`, CLI `data/`, fixture folders | Knowledge for agents | None |

## Flows

```
metro feeds add <input>
  └─ cli::feeds::add ── resolves --folder by name (no network)
       └─ feed_sync::subscribe_url(conn, discoverer, fetcher, resolver, input, …)
            ├─ youtube::classify_input(input)
            │    ├─ Unsupported ──────────────► Usage (exit 2), no request
            │    ├─ ChannelId(id) ───► subscribe_feed(canonical_feed_url(id))
            │    │                       ├─ duplicate? → Duplicate (no request)
            │    │                       └─ fetch (1 request) → store, kind youtube
            │    ├─ Handle / LegacyName ─► validate title + folder
            │    │                       ├─ resolver.resolve → http::youtube (1 request)
            │    │                       │     └─ youtube::extract_channel_id(body)
            │    │                       └─ subscribe_feed(canonical URL) (dup → no fetch)
            │    └─ NotYoutube ──────► existing discovery path (normalize_feed_url)

metro import <file>
  └─ cli::data::import ── read file ── ImportFormat (auto → detect_format)
       └─ interchange::parse_import ── formats::{opml,newpipe,takeout} (pure)
            └─ interchange::import_feeds(conn, fetcher, parsed, options, progress)
                 ├─ plan (reads): normalize_feed_url → folder name → dedup (file, DB) → skipped / failed
                 ├─ fetch (no lock): feed_sync::pool::fetch_concurrently → failed fetches rejected
                 └─ write: one IMMEDIATE tx: re-check dup → folder → insert_fetched_feed
                      └─ commit (real) | rollback (dry run) → ImportReport → exit 0 / 5

metro export [-o file]
  └─ cli::data::export ── interchange::export_feeds_opml(conn, writer)
       └─ store reads → formats::opml::write_opml → stdout | temp file + rename
```

## Test Strategy

| Requirement / scenario | Component | Test type | Inputs / preconditions | Expected result | Likely location |
|---|---|---|---|---|---|
| Channel id format | `youtube::ChannelId` | Unit | 24-char ids, 23/25 chars, bad chars, case | Accept / reject, case kept | `youtube/channel.rs` tests |
| Channel input classification, unsupported pages | `youtube::classify_input` | Unit (table) | Every input form, Unicode handle, fragments, tracking params, empty, `@`, `UC`, `/channel/`, non-http | Expected variant or `Usage` | `youtube/input.rs` tests |
| Canonical channel feed URL | `youtube::feed_url` | Unit | Scheme/host/param variants, playlist feed | Canonical form, round trip, playlist untouched | `youtube/feed_url.rs` tests |
| Marker order, invalid marker skipped, decoys never used, markers after head | `youtube::extract_channel_id` | Unit (fixture) | `youtube/channel-page.html` and variants with markers removed; decoy-only page; consent page | First valid id; `None` for decoy-only and consent pages | `youtube/page.rs` tests |
| Resolution request and errors | `http::youtube::HttpChannelResolver` | Integration (local `TcpListener`) | 200 page, 302 → 303 bounce, 404, 500, slow response, empty body, body over a small cap | Id + `Cookie: SOCS=CAI` sent; `NotFound` with hint; `Network` | `http/youtube.rs` tests |
| Consent wall | consent-URL check | Unit | `https://consent.youtube.com/m?…` vs a channel URL | True / false | `http/youtube.rs` tests |
| Status-preserving GET | `Fetcher::get_with` | Integration (local server) | 200 with header echo, 404 with body, redirect | Status, final URL, body; header sent | `http/client.rs` tests |
| Existing fetch status mapping | `Fetcher::{fetch, get}` | Non-regression | Existing client tests | Unchanged | `http/client.rs` tests |
| Summary falls back to media description | `parse::parse_feed` | Unit + fixture | Precedence cases; RSS item with Media RSS; `youtube/videos.xml` | Fallback, blank absent, summary wins, `/shorts/` kept | `parse.rs` tests, `tests/feed_fixtures.rs` |
| Duplicate detection by normalized URL (YouTube variants), provisional metadata | `store::feeds` | Integration (`test-utils`) | Canonical feed subscribed, variant added | Duplicate; kind `youtube`, channel site URL | `store/feeds.rs` tests |
| Get feed info `channel_id` | `store::feeds::get_feed_info` | Integration | YouTube and regular feeds | `Some(id)` / `None` | `store/feeds.rs` tests |
| Persist fetched feed metadata (YouTube) | `feed_sync::writer` | Integration | YouTube row (`youtube` and `atom`) + Atom 200; non-YouTube rss → atom | `youtube` kept/fixed; rss → atom still passes | `feed_sync/tests.rs` |
| Subscribe from YouTube channel input | `feed_sync::subscribe_url` | Integration (mocks with counters) | `UC…`, `@h`, duplicate id/handle, watch URL, resolver errors, fetch error after resolve, bad folder with handle, dry run | Request counts and outcomes as specified; nothing written on errors | `feed_sync/subscribe.rs` tests |
| Format detection | `interchange::detect_format` | Unit (table) | Every import fixture, BOM, leading XML comment, `not-a-feed.html`, empty, JSON array, random bytes | Format or `Usage` with hint | `interchange/detect.rs` tests |
| OPML import rules, malformed OPML, entity expansion | `formats::opml::parse_opml` | Unit (fixtures) | Flat, nested, broken, attribute spellings, escaped titles, empty `xmlUrl`, BOM, DTD entities | Items/folders; `Generic` with position; quick termination | `formats/opml.rs` tests |
| NewPipe import rules | `formats::newpipe` | Unit | Fixture + inline cases (missing name, extra fields, http/m. URLs, other service, invalid JSON) | Items / failures / `Generic` | `formats/newpipe.rs` tests |
| Takeout import rules | `formats::takeout` | Unit | English and French BOM fixtures, CRLF, quoted newline, bad id + URL, wrong columns, header-only | Items / failures with row numbers / `Generic` | `formats/takeout.rs` tests |
| Imports fetch every new feed, imported title wins, unfetchable feeds rejected, dedup, folders, atomic, dry run, report | `interchange::import_feeds` | Integration (in-memory DB, `MockFetcher`) | 3 new items (Atom, RSS, YouTube); same input twice; in-file duplicates; invalid URL; 404, non-feed body and panicking fetch; file title vs declared title vs none; override; existing folder (case); saved folder of same name; blank folder; a duplicate created between plan and write; DB error; dry run | Report counts and request counts (no request for duplicates); real kinds, titles, entries; nothing written for failures, dry run and DB error | `interchange/import.rs` tests |
| Import report exit status | `ImportReport::exit_status` | Unit | No failure / some / all failed | `Ok` / `PartialSuccess` | `interchange/model.rs` tests |
| OPML export, YouTube outline, escaping, deterministic, empty DB, write failure | `formats::opml::write_opml`, `export_feeds_opml` | Unit + integration | Feeds in `Unsorted` and `Tech`; special characters; failing writer | Valid OPML 2.0; byte-identical runs (fixed date); `Generic` on write error | `formats/opml.rs`, `interchange/export.rs` tests |
| Round trip | export → parse → import | Integration (`MockFetcher`) | Populated DB → fresh DB | Same URLs, titles, kinds, folders | `interchange/export.rs` tests, `tests/import_integration.rs` |
| Shared worker pool and write path | `feed_sync::pool`, `writer::insert_fetched_feed` | Non-regression + unit | Existing refresh, subscribe and `refresh_integration` tests; pool with a panicking fetcher and a failing result handler | Unchanged refresh and subscribe behaviour; panic isolated; pool stops on handler error | `feed_sync/tests.rs`, `feed_sync/pool.rs` tests |
| `feeds add` YouTube scenarios, `feeds info` channel id | `metro-cli` | CLI integration (mocks) + clap unit | `UC…`, `@handle --dry-run --json`, `youtu.be`, unresolvable handle, network failure | Exit codes 0/2/3/4, JSON shapes, help text | `metro-cli/src/feeds.rs` tests, `lib.rs` tests |
| `import` command, report output and progress | `metro-cli` | Handler tests (`MockFetcher`) + end-to-end (temp DB, fixtures) | OPML import, re-import, dry run then `feeds list`, unreachable feed, invalid item (handler); missing/unreadable file, undetectable, `--format pocket`, contradicting `--format`, duplicates only, saved-folder override, `--json` (end-to-end or handler) | Exit codes 0/5/3/1/2; rows, summary with entry count; JSON object; no progress when piped or `--json` | `metro-cli/src/data/import.rs` tests, `lib.rs` `end_to_end_tests` |
| `export` command | `metro-cli` | End-to-end | stdout, `-o`, missing directory, `saved`, `--format json`, export → import into a second DB | Exit 0/1/2; file content; nothing created on failure | `metro-cli/src/lib.rs` `end_to_end_tests` |
| M2 exit criterion | core | Integration (`MockFetcher` serving `youtube/videos.xml`) | Generated 200-channel NewPipe and Takeout lists, mixed invalid rows, then a refresh | 200 feeds with kind `youtube` and entries at import; second import adds 0 with no request; kind kept after refresh; partial-success report | `tests/import_integration.rs` |
| Live resolution | resolver | Live, `#[ignore]` | A well-known handle | Its known id | `tests/youtube_live.rs` |
| Security: entity expansion, control characters, XML-forbidden characters | parsers, writer, `Output` | Unit | Entity bomb, control characters in titles | No expansion; stripped output | `formats/opml.rs`, `metro-cli` output tests |
| Performance | import engine | Integration (timing reported, no threshold) | 200-item import with a mock fetcher | Duration printed with `--nocapture`; no assertion | `tests/import_integration.rs` |

## Risks / Trade-offs

- [YouTube changes its page markers or starts blocking the User-Agent] → four redundant markers in a documented order, the `UC…` fallback and hint, a live `#[ignore]` test to re-check, and a probe re-run before the resolver work closes.
- [The spike covered one channel from one location] → re-run on a small channel (and a non-EU network if possible); the redundancy above limits the impact.
- [The `normalize_feed_url` change alters duplicate detection everywhere] → existing dedup tests stay green, and new variant tests are added; playlist feeds are explicitly untouched.
- [The summary fallback changes stored summaries for Media RSS feeds] → intended; entries already stored keep their old value (no backfill).
- [A large import's write transaction (feeds and entries) holds the write lock] → requests happen before the transaction, so the lock covers local inserts only; a concurrent refresh waits up to the 5 s busy timeout. The migration test reports the duration.
- [A dry run makes every request and briefly takes the write lock] → accepted for exact reports (D10); the dry run of `feeds add` fetches too.
- [A network outage during an import rejects every new feed] → the report gives the network error for each item and the import can be re-run; duplicates of feeds that did get imported are skipped without requests.
- [Extracting the worker pool changes the refresh pipeline] → a separate refactor commit verified by the existing refresh, backoff and `refresh_integration` tests before the import uses it.
- [Takeout column order differs on some exports] → by-position parsing plus header detection; checked on a real export before closing.
- [Windows rename semantics for `export -o`] → `fs::rename` replaces an existing file on Windows; covered by the CLI test on the Windows CI runner.
- [The `subscribe_url` signature change] → one call site in the CLI; the core tests and CLI tests are updated in the same commit.
- [A round-tripped non-YouTube feed shows kind `rss` until refreshed] → documented in the export spec; the first refresh corrects it.

## Migration Plan

- No schema or data migration. YouTube rows stored as `atom` get `youtube` on their next 200 (D4), and rows stored under a non-canonical channel feed URL are matched by channel id at lookup (D3).
- Delivery follows `tasks.md`: one small commit per section, each green on fmt, clippy and tests.
- **Rollback**: every commit is additive or backward compatible. Reverting the writer change (D4) makes YouTube rows `atom` again on refresh, with no data loss. Reverting import/export removes commands only.
- **Release**: a version bump and merge to `main` follow the usual `release.yml` path; nothing M2-specific.

## Open Questions

- Whether to strip zero-width characters from descriptions. Deferred: display sanitizing is an output concern and can change without affecting the contract.
- The exact wording of the "not supported yet" message for `pocket` / `json`. Cosmetic; it doesn't change the exit code or the tasks.

## Operational Summary

- **Approach**:
  - a pure `youtube/` module for the rules;
  - a status-preserving `Fetcher::get_with` and an `http/youtube.rs` resolver for the single page request;
  - one feed-URL normalization step in the store;
  - the writer deriving `kind` from the URL;
  - a generic summary fallback;
  - an `interchange/` engine with pure parsers that fetches every new feed through the shared worker pool before one write transaction;
  - a CLI `data/` folder for `import` / `export`.
- **Mandatory constraints**: `CLAUDE.md` layering and import rules; no `MetroError` or schema change; no network access while the write lock is held; CI offline; no ticket or decision IDs in code.
- **References**: specs `youtube-resolution`, `subscription-import`, `subscription-export`, and deltas for `feed-management`, `refresh`, `feed-fetching`, `feeds-cli`. Tasks in `tasks.md`.
- **Remaining assumptions**: the Takeout column order is stable; empty folders are not exported; the import write-transaction duration is acceptable.
- **Residual risks**: YouTube layout drift (mitigated by redundancy, the fallback and the live test); OPML dialect variety (permissive parser).
