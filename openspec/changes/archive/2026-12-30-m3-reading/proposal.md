# Proposal: M3 part 1, reading feed entries

## Why

Metro lists feed entries but cannot show them: reading an article means copying its URL into a browser, and nothing ever marks an entry read. This change delivers the reading half of milestone M3 (product spec §10). It comes before saving because saving needs the same page fetch and article extraction, and because it tests the riskiest part of M3 first: extraction quality on real blogs.

## What Changes

- **`metro read <e-id>`**: fetches the entry's page, extracts the article and prints it as wrapped plain text with a numbered link list. Images show as `[image: alt]`. The article is not cached yet: until `m3-saving` adds that, every read fetches the current page.
- **Fallback to the feed's text**: when the page cannot be fetched or holds no article, `read` shows the content or summary the feed provided, with a note. This is what makes entries partly readable offline.
- **YouTube opens in the browser**: `read` never renders a page of a video site. It is recognized from the URL alone, with no flag. YouTube is the only site in M3; others can be added later without changing a command.
- **Wikipedia opens in the browser too**, because the extraction loses sections of its articles.
- **`metro open <e-id|f-id>`**: opens the entry's page, or the feed's site, in the default browser. Only `http` and `https` links are opened.
- **Read state**: `read` and `open` mark an entry read unless `--no-mark` is given. `metro mark <read|unread>` changes entries by ID, feed, folder, or all at once.
- **`metro list unread|feeds`**: unread entries across feeds, and an alias of `metro feeds list`.
- **Legacy encodings**: pages that are not UTF-8 are decoded with the encoding they declare.
- **Lists show everything by default**: `metro view` no longer stops at 20 entries, and `metro list unread` has no default limit either. `--limit <n>` limits both. `view --all` is removed, since it would only state the default.
- **BREAKING**: `metro view --all` is now a usage error, and a script that relied on the 20 rows of `metro view` must pass `--limit 20`. The user accepts this, as they know of no other user of the app, and no script in the repository uses it. No other command changes, and the database schema does not change.

## Capabilities

### New Capabilities

- `article-reading`: fetching a page, decoding it, extracting its article and rendering it as terminal text, with the feed's text as a fallback.
- `link-opening`: which links Metro opens in the default browser, which sites always open there, and what happens when no browser is available.
- `entry-read-state`: how entries become read or unread, one by one or in bulk, and listing unread entries across feeds.

### Modified Capabilities

- `feeds-cli`: new `read`, `open`, `mark` and `list` commands; `view` lists every entry by default.

## Ticket Analysis

`ticket.md` is absent from the change. This proposal is built from the product spec (`docs/metro-feed-mvp-spec.md` §2, §3, §6, §7, §10), the main specs, the repository, and the exploration held with the user on 2026-12-26.

**Business objective**: read what the subscribed feeds publish without leaving the terminal, and keep track of what has been read.

**Scope**:
- In scope: `read`, `open`, `mark` and `list unread|feeds` for feed entries, the default size of `view`, the page fetch, decoding, extraction and rendering behind them, the YouTube rule, and the matching documentation.
- Out of scope: saved items, the copies of read entries and the v002 migration (`m3-saving`); `read --refresh`, which only means something with a copy (`m3-saving`); search and config keys (M4); a pager; the TUI reader (M6); video sites other than YouTube; showing video descriptions; login or paywalled pages.

**Constraints**: no async runtime; network access only in `http/`; no schema change; all remote text is stripped of terminal control sequences (spec §4); the size of the release binary is left alone (decided by the user on 2026-12-27, although it is over the budget of spec §4); `cargo deny` stays green; CI covers Linux, macOS and Windows; tests never reach the network or launch a browser.

**Acceptance criteria summary**:
- `metro read e12` prints the article of a blog post, wrapped, with its links, and marks the entry read.
- Without network, `metro read e12` shows the feed's text with a note, or fails with code 4 when the feed gave none.
- `metro read` on a YouTube entry opens the browser and prints no article.
- `metro mark read --all` leaves no unread entry, and `metro list unread` then prints nothing.
- A `file:` or `javascript:` link from a feed is never opened.
- `metro view f12` prints every entry of a feed that has more than 20.

## Requirements and Uncertainties

**Confirmed requirements** (decided by the user on 2026-12-26):
- M3 is split into `m3-reading`, then `m3-saving`.
- An entry is cached when it is read, never when feeds are refreshed (clarified on 2026-12-27). `m3-saving` adds this, because it needs a new table; this change stores no article.
- Video sites are recognized by URL and never by a flag; YouTube first, and the design must be extensible to other sites in minor releases.
- Videos always open in the browser and are never rendered (product spec §2, §6).
- `read --raw` prints the whole page as text, without article extraction. On an entry without a link it is an error (decided on 2026-12-27).
- `open` marks the entry read unless `--no-mark` is given, and also accepts a feed, whose site it opens.
- `mark --all` covers feed entries only, never saved items.
- `list unread` and `view` print every row unless `--limit` is given, and `view --all` is removed.
- Decided on 2026-12-28: a limit keeps the newest entries whatever the sort, and the title sort ignores accents as well as case.
- Decided on 2026-12-27, after the measurements: Wikipedia opens in the browser like a video; every page goes through one bounded parse; a page that does not look readable gives way to the feed's text.
- Decided on 2026-12-30: a page that declares no title takes the one of its main heading when that has more than four words, else the entry's; the bounded parse also limits attributes, in the page and on one element, flattens headings nested in headings and removes templates.
- Text is as wide as the terminal up to 100 columns, and 80 columns wide when piped. The user may revise these figures after using them.

**Deductions** (from the repository and the crate sources):
- `dom_smoothie` 0.20, `html2text` 0.17 and the existing `scraper` 0.29 all build on `html5ever` 0.40, so HTML parsing is not compiled twice.
- `html2text` numbers links and lists them at the end, but shows an image as `[alt]` and removes no control characters.
- Pages are decoded as UTF-8 today (`String::from_utf8_lossy` in `http/discovery.rs` and `http/youtube.rs`), which garbles older sites. `encoding_rs` is already compiled through `quick-xml`.
- The CLI has no output path for multi-line text: `output::sanitize` flattens newlines and `Output::document` does not sanitize.
- The summary of an entry can be plain text (`media:description`), so the fallback cannot assume HTML.

**Provisional assumptions**: none.

**Missing information**: none. Extraction quality, robustness and the size of the binary were measured on 2026-12-27 (`design.md`, "Measurements").

**Contradictions to flag**:
- Product spec decision 5 and §5 say that entry content is cached when opened. This holds for `read`, but only once `m3-saving` is implemented; `open` stores nothing.
- Product spec §10 describes M3 as one milestone. It keeps its scope and is delivered by two changes.

## Questions

**Blocking**: none.

**Important**: none left. The user answered them on 2026-12-26, and the answers are listed under "Confirmed requirements".

**Optional**: none.

**Readiness**: ready.

## Impact

- **Core (`crates/metro-core`)**: new `reader/` (extraction and rendering, no I/O), `video/` (video sites, no I/O), `sites/` (sites that open in the browser, no I/O), `browser/` and `reading/` (the read and open flows); new `html/decode.rs` and `http/page.rs`; `store/entries.rs` gains the entry lookup, marking and the unread list, and loses its default limit.
- **CLI (`crates/metro-cli`)**: new `reading/` folder (`read`, `open`, `mark`), `list.rs`, `terminal.rs`; a sanitized multi-line text path in `output.rs`; `lib.rs` command list; the flags of `view` in `refresh.rs`.
- **Dependencies**: new `dom_smoothie`, `html2text` and `open` (all MIT) in core, `terminal_size` in the CLI, and `encoding_rs`, `html5ever`, `dom_query` and `icu_normalizer` as direct dependencies (already compiled, or brought by `dom_smoothie`).
- **Data**: no schema change. Entries' existing `is_read` column is written for the first time.
- **Main regression risks**: `metro view` prints more rows than before, on purpose; the shared HTTP client serves a new kind of page. New risks are third-party parsers fed with hostile HTML, and launching a program with a URL that comes from a feed.
