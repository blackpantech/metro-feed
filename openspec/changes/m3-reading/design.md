# Design

## Context

See `proposal.md` (Why) for the motivation. This section records the current state the design builds on.

| Area | Path / symbol | Current behaviour | Consequence |
|---|---|---|---|
| Page download | `http/client.rs::Fetcher::get` | Unconditional GET with a size cap, timeouts and a redirect limit; returns `FetchedDocument` (final URL, content type, body bytes) | Reused as it is. No new client code. |
| Limits of an interactive request | `http/discovery.rs::discovery_config` | 15 s overall on top of the feed limits; already shared by the channel resolver | Reused for pages |
| Decoding | `http/discovery.rs`, `http/youtube.rs` | `String::from_utf8_lossy` | Pages need real decoding. The two callers only read ASCII markup, so they stay as they are. |
| HTML | `html/` | Element walk and attribute comparison over `scraper` | Decoding goes here, next to the other pure HTML helpers |
| YouTube hosts | `youtube/input.rs::CHANNEL_HOSTS` | Hosts of channel pages and feeds | The hosts that open in the browser are a wider list, with its own constant |
| Entries | `store/entries.rs` | `list_feed_entries` only; `StoredEntry` decodes a row | Lookup by ID, marking and the unread list are added there |
| Size of a list | `store/entries.rs`: `DEFAULT_RECENT_LIMIT`, `EntryLimit::Recent` | `view` stops at 20 entries by default | The default limit is removed (D10) |
| Entry text | `entries.summary`, `entries.content` | Stored as published: HTML, or plain text for `media:description` | The fallback renders both forms |
| Blank URL | `feed_sync/writer.rs` | An entry without a link is stored with `url = ''` | Must be handled by `read` and `open` |
| CLI output | `output.rs` | `sanitize` replaces newlines; `document` writes bytes unchecked | A third path for multi-line text |
| Usage errors | `lib.rs::dispatch`, `check` of each family | Reported before the database is created | Each new family has a `check` |
| Mocks | `test_utils/mocks.rs` | `MockFetcher`, `MockResolver` | `MockPages` and `MockBrowser` are added there |

**Findings from the crate sources** (exploration, 2026-12-26):

- `dom_smoothie` 0.20 takes a decoded string and the document URL, resolves links, and returns the title, byline and cleaned HTML. It fails with `GrabFailed` when there is no article, and has an element limit (`max_elements_to_parse`, off by default).
- `html2text` 0.17 wraps at a width, numbers links and ends with a list of URLs. `TextDecorator` controls how each element looks. It returns `TooNarrow` unless `allow_width_overflow` is set, and does nothing about control characters. By default it ignores images without alternative text.
- Both use `html5ever` 0.40, `selectors` 0.41 and `cssparser` 0.38, the versions `scraper` already brings.
- `open` 5.4 has `that`, which waits for the launcher and checks its exit status, and `that_detached`, which does not. Its documentation warns against URLs from untrusted sources with some schemes.
- Extraction quality, robustness on nested pages and the size of the binary are **not measured yet** (tasks, section 1).

## Goals / Non-Goals

**Goals:**
- One page → text pipeline that `m3-saving` reuses for titles and cached copies, and the TUI for its reader pane.
- Pure extraction and rendering, testable with fixtures.
- Adding a video site touches one folder.

**Non-Goals:**
- Any cache or preparation of its schema: `m3-saving` adds the copies of read entries.
- A trait or registry for video sites: with one site, it would be a guess.
- Following "next page" links, or running scripts.

## Decisions

### D1: `reader/` turns a decoded page into an article, with no I/O

`reader/extract.rs` has `extract_article(html, url) -> Result<ExtractedArticle, MetroError>` with the title, byline and **cleaned HTML**. `reader/render.rs` has `render(html, width) -> RenderedText { text, links }`. They are separate because the HTML is the form that can be rendered again at another width, which `m3-saving` stores and the TUI resizes.

**Alternatives**: `dom_smoothie`'s own Markdown output would avoid `html2text`, but the terminal would still need a Markdown renderer. Keeping only wrapped text would tie an article to one width.

### D2: A custom decorator, and one place that removes control characters

`render.rs` implements `TextDecorator` for `[image: alt]` and otherwise follows the crate's plain decorator. Links are collected as a list next to the text instead of being printed by the crate, so that `--json` and the TUI get them as data. `allow_width_overflow` is set, so a narrow table is never an error.

Control characters are removed from the finished text and links in `reader/text.rs`, after rendering, so a character reference such as `&#27;` is covered too. Only `\n` is kept; a tab becomes spaces. The CLI still sanitizes titles and other single-line fields as it does today.

### D3: Decoding in `html/decode.rs`

`decode_page(body, content_type) -> Cow<str>` applies the order of the spec with `encoding_rs`. It is a small part of the HTML standard's algorithm: no guess from the language, since windows-1252 is the usual fallback.

### D4: `PageFetcher` in `http/page.rs`

`HttpPages` (behind the `PageFetcher` trait) makes one request with `discovery_config`, checks the media type with `html::matches_media_type`, decodes, and returns `Page { final_url, html }`. It follows the pattern of `FeedDiscoverer` and `ChannelResolver`, so that tests inject a mock.

### D5: `video/` answers "does this open in the browser?"

`video::is_video_site(url)` parses the URL and asks each site module; YouTube's hosts are in `youtube/`. The answer depends on the host only, so a playlist or a channel page also opens in the browser: it has no article text either.

```
reading/  -->  video::is_video_site  -->  youtube::is_youtube_page
                                     -->  (later) vimeo::...
```

`m3-saving` adds `video::recognize`, which needs the video's ID for duplicates. It is left out here because nothing would call it. PeerTube cannot be recognized by host; reading `og:type` from a fetched page is a possible later step, and needs no flag either.

### D6: `browser/` is a trait over the `open` crate

`Browser::open(&self, url: &Url)`. The `http(s)` check (`url::is_http`) is in the one function that calls the trait, so no caller can skip it. `SystemBrowser` uses `open::that`, because the CLI must report a missing browser. The TUI may need the detached form later.

### D7: `reading/` holds the flows

`read_entry(conn, pages, browser, id, options) -> ReadOutcome` and `open_entry` / `open_feed_site`:

```
entry --> blank link? --yes--> raw? --yes--> error: the entry has no link; nothing marked
   |                             |no
   |                             +--> feed's text
   |no
video site? --yes--> browser --> mark read --> Opened { url }
   |no
fetch --> decode --> extract --> render --> mark read --> Article { source: Page }
   |fails (not raw)
feed's content or summary --> render --> mark read --> Article { source: Feed, reason }
   |none
error of the page, plus the "metro open" hint; nothing marked
```

No database lock is held during the request. The entry may be pruned meanwhile: marking then changes nothing and the article is still shown.

The feed's text is rendered as HTML when it holds at least one element, and otherwise as plain text wrapped line by line, so that descriptions keep their line breaks.

**Alternative**: preferring the feed's content when it is long would save a request, but nothing tells a full article from a long excerpt. The page wins.

### D8: Marking takes a selection

`entries::mark(conn, EntrySelection, ReadState) -> usize`, with `EntrySelection::{Ids, Feed, Folder, All}`, in one `IMMEDIATE` transaction. The statement only touches rows whose state differs, so its count is the number of changes. `Ids` first checks that every ID exists, as `feeds::remove_feeds` does.

`list_unread_entries` shares the columns, the order and `EntryLimit` with `list_feed_entries`, and joins the feed's title.

### D9: CLI

- `reading/` with `read.rs`, `open.rs`, `mark.rs` (a family of several commands is a folder), and `list.rs`.
- `list` takes its scope as an enumerated argument, so that `m3-saving` can make it optional with `saved` as the default. Its `check` refuses the options a scope does not have.
- `open` parses its ID into an enum by trying each typed ID. `m3-saving` adds a case.
- `terminal.rs` reads the width with `terminal_size` and applies the cap of 100. It is the only place that knows about columns.
- `Output::text` writes multi-line text that the core has already made safe, and applies the same filter again, keeping `\n`.

### D10: Lists have no default limit

`EntryLimit::Recent` and `DEFAULT_RECENT_LIMIT` are removed, and `EntryLimit::Unlimited` becomes the default. `view` and `list unread` then differ only by their scope. The number of rows stays bounded by the 30-day window of the prune.

`view --all` is removed: it would only state the default. Clap then refuses it as an unknown option, with exit code 2.

**Alternatives**: keeping `--all` as an accepted option would protect scripts written for 0.2.0, but the user knows of none; keeping `Recent` for the TUI would leave a case that nothing uses.

## Detailed Changes

| File | Action | Affected component | Change to make | Justification | Risks |
|---|---|---|---|---|---|
| `Cargo.toml`, `crates/metro-core/Cargo.toml`, `crates/metro-cli/Cargo.toml` | Modify | Dependencies | `dom_smoothie`, `html2text`, `open`, `encoding_rs`; `terminal_size` in the CLI | D1-D3, D6, D9 | Binary size, licenses |
| `crates/metro-core/src/html/decode.rs` | Create (new path) | Decoding | `decode_page` | D3 | Wrong order of sources |
| `crates/metro-core/src/http/page.rs` | Create (new path) | Page fetch | `PageFetcher`, `HttpPages`, `Page` | D4 | None |
| `crates/metro-core/src/reader/{mod,extract,render,text}.rs` | Create (new paths) | Article pipeline | `extract_article`, `render`, control character removal | D1, D2 | Panics or stack overflow on hostile pages |
| `crates/metro-core/src/video/mod.rs`, `video/site.rs` | Create (new paths) | Video sites | `is_video_site` | D5 | None |
| `crates/metro-core/src/youtube/site.rs` | Create (new path) | YouTube hosts | `is_youtube_page` | D5 | Look-alike hosts |
| `crates/metro-core/src/browser/{mod,system}.rs` | Create (new paths) | Browser | `Browser`, `SystemBrowser`, scheme check | D6 | Launching with a remote URL |
| `crates/metro-core/src/store/entries.rs` | Modify | Entries | `get_entry`, `mark`, `list_unread_entries`; no default limit | D8, D10 | `list_feed_entries` shares the SQL |
| `crates/metro-core/src/reading/{mod,read,open}.rs` | Create (new paths) | Flows | `read_entry`, `open_entry`, `open_feed_site` | D7 | Marking on failure |
| `crates/metro-core/src/test_utils/mocks.rs` | Modify | Test support | `MockPages`, `MockBrowser` | D4, D6 | None |
| `crates/metro-core/src/lib.rs` | Modify | Module list | New modules and the dependency order | Layout rules | None |
| `crates/metro-cli/src/output.rs` | Modify | Output | `Output::text` | D9 | None |
| `crates/metro-cli/src/terminal.rs` | Create (new path) | Width | Terminal width and its cap | D9 | Differs per platform |
| `crates/metro-cli/src/reading/{mod,read,open,mark}.rs`, `list.rs` | Create (new paths) | Commands | `read`, `open`, `mark`, `list` | D9 | None |
| `crates/metro-cli/src/refresh.rs` | Modify | `view` | Flags mapped to the new default; help and docs | D10 | Scripts that relied on 20 rows or on `--all` |
| `crates/metro-cli/src/lib.rs` | Modify | Dispatch | Four commands and their `check` | D9 | Database created on a usage error |
| `test-fixtures/reading/` | Create (new path) | Fixtures | Synthetic article pages | Tests | None |

## Test Strategy

| Requirement / scenario | Component | Test type | Inputs / preconditions | Expected result | Likely location |
|---|---|---|---|---|---|
| Article extracted, menu dropped, title | `reader::extract_article` | Unit + fixture | Synthetic blog page | Article only | `reader/extract.rs` |
| Rendered text, links, images, code | `reader::render` | Unit | Small HTML pieces at 20, 60 and 100 columns | As specified | `reader/render.rs` |
| Safe text | `reader::render` | Unit (security) | ESC, `&#27;`, U+009B, tab, in text and `href` | Only `\n` left | `reader/text.rs`, `render.rs` |
| Hostile pages | `reader` | Unit (robustness) | Generated deep nesting, too many elements | Error, no crash | `reader/extract.rs` |
| Page encoding | `html::decode_page` | Unit | One case per source, plus an unknown name | Decoded text | `html/decode.rs` |
| Request limits, PDF, timeout | `HttpPages` | Contract (local server) | `test_server` replies | Error classes | `http/page.rs` |
| Video sites, look-alike hosts | `video` | Unit | URL table | Yes or no | `video/site.rs` |
| Only web links, no browser | `browser`, `reading` | Unit | `MockBrowser`, `file:`, `javascript:` | Refused; URL in the error | `browser/`, `reading/open.rs` |
| Fallback, raw, marking | `reading::read_entry` | Persistence | `test_conn`, `MockPages` | Outcome and `is_read` | `reading/read.rs` |
| Marking, unread list | `store::entries` | Persistence | Two folders and feeds | Counts, order, all-or-nothing | `store/entries.rs` |
| Lists without a default limit | `store::entries`, `view`, `list unread` | Persistence, CLI | 25 entries; no flag, `--unread`, `--limit`; `--all` | All rows, or `n`; usage error for `--all` | `store/entries.rs`, `metro-cli/src/refresh.rs`, `list.rs` |
| Commands and exit codes 0/1/2/3/4 | `metro-cli` | CLI | Mocks, `output::capture` | Text and JSON | `metro-cli/src/reading/`, `list.rs` |
| Usage errors create no database | `metro-cli` | End-to-end | New arguments | No file | `test_usage_errors_create_no_database_end_to_end` |
| Existing commands | Workspace | Non-regression | Full suite | Unchanged, except the size of `view` | Existing tests |

## Risks / Trade-offs

- [Extraction is poor on real blogs] → Section 1 measures it before the pipeline is built; `--raw` and `metro open` are the ways out.
- [Parsers recurse or panic on hostile HTML] → Body cap, element limit set from the measurements, and a nesting test. Fuzzing is planned in M7.
- [Binary grows past 10 MB] → Measured in section 1; the user decides if it does.
- [Sites refuse Metro's User-Agent] → The feed's text is shown, with the reason. The User-Agent stays honest.
- [`xdg-open` succeeds without showing anything] → Not detectable; the status line prints the URL.
- [Characters that change text direction stay in the text] → They are not control characters for this rule, and removing them would damage right-to-left articles. Accepted.
- [`view` prints hundreds of rows for a busy feed] → Chosen by the user; `--limit` is there, and the release notes mention the change.
- [Reading twice downloads twice] → Only until `m3-saving`, which keeps a copy of each entry that is read.

## Migration Plan

No schema change and no data migration. An older version can open the database afterwards; it ignores the read state it never showed as changed. Rollback is installing the previous version.

## Operational Summary

- **Approach**: fetch, decode, extract, render, with the feed's text as a fallback; video sites and `metro open` go through one checked browser call.
- **Mandatory constraints**: network only in `http/`; `reader/`, `video/` and `html/` without I/O; control characters removed in the core; nothing stored but `is_read`; no test launches a browser.
- **References**: specs `article-reading`, `link-opening`, `entry-read-state`, `feeds-cli`; tasks sections 1 to 13.
- **Remaining assumptions**: none beyond the measurements of section 1.
- **Residual risks**: extraction quality and binary size until section 1 is done.
