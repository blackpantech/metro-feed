# Design

## Context

See `proposal.md` (Why) for the motivation. This section records the current state the design builds on.

| Area | Path / symbol | Current behaviour | Consequence |
|---|---|---|---|
| Page download | `http/client.rs::Fetcher::get` | Unconditional GET with a size cap, timeouts and a redirect limit; returns `FetchedDocument` (final URL, content type, body bytes) | Reused, with one addition: the content type can be checked when the headers arrive, before the body is downloaded (D4). |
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
- `open` 5.4 has `that`, which waits for the launcher to end, and `that_detached_with_timeout`, which reports a missing launcher or one that fails within a given time, then leaves it running. Its documentation warns against URLs from untrusted sources with some schemes.
- Extraction quality, robustness on nested pages and the size of the binary were measured on 2026-12-27: see "Measurements" below.

### Measurements (2026-12-27)

Made with throwaway code that follows D1 to D3: `encoding_rs`, `dom_smoothie` 0.20 with its default configuration, then `html2text` 0.17 with a custom decorator, links as a list and `allow_width_overflow`. Each page was requested once, with a generic User-Agent, and read from the saved copy. The answers that sites give to Metro's own User-Agent were therefore **not measured**.

**Real pages** (80 columns, output read against the page)

| Page type | Title | Body complete | Menus gone | Code intact |
|---|---|---|---|---|
| Static blog, not in English | Right | No: one heading lost, because its `id` contains "comment" | Yes; tags and reading time stay | No code |
| Static blog, not in English, one code block | Right | Yes | Yes | No: 1 of 14 lines broken |
| Static blog, one code block | Right | Yes | Yes | No: its only line (152 characters) broken |
| Static blog, 13 code blocks | Right | Yes, footnotes included | Yes | No: 1 of 37 lines broken |
| Static blog, 2 tables | Right | Yes, tables readable | Yes | No code block |
| News site, declared as not free to read (1) | Right | Yes, not cut off; pull quotes look like paragraphs | Yes; a "follow" notice stays | No code |
| News site, declared as not free to read (2) | Right | Yes, not cut off | Yes; a "follow" notice stays | No code |
| Encyclopedia, 11 tables, 450 links | Right | **No**: 6 of 12 section headings and one paragraph of about 700 characters lost | Yes | No code |
| Hand-written HTML | Right, with the site's name | Yes | The page's header and footer stay | No code |
| Documentation, 15 code blocks | Right, with the site's name | Yes | Yes | No: 1 of 122 lines broken; lines hidden by the style sheet are shown |
| Substack | Right | Yes | Yes | No code |
| WordPress, long post | Right; byline wrong ("by") | Yes | Yes | No code |
| Book in Japanese, Shift_JIS declared in the page, no paragraph element | Right | Yes, decoded correctly | Yes | No code |
| Script-driven (4 synthetic shells) | "App" | Two are refused; two give a **false article** ("Loading...", a menu) | - | - |

Extraction and rendering take under 20 ms per page, and 80 ms for the book (618 kB). The two pages declared as not free were served whole, so a page that a paywall cuts off is not covered.

**Crate behaviour that differs from the specs**

- Code lines longer than the width are cut, and their indentation is left alone on the line before ("Rendered text"). All 4 pages with code blocks have such a line. The crate tags the continuation lines, so `render.rs` can join them again: tried, and all 174 code lines were then intact.
- The crate's plain decoration puts a backtick at the start and the end of a code block. Treating `<code>` inside `<pre>` as plain text avoids it.
- `dom_smoothie` leaves links to a fragment of the same page relative, and `html2text` resolves nothing, so no link of a raw page is absolute ("Numbered links"). `render` needs the final URL of the page. `mailto:` links are kept, and `javascript:` links are kept on a raw page.
- A link around an image without alternative text gives an empty `[][16]`, and a footnote gives `^{[1][2]}`.
- A heading whose `id` or `class` contains a word such as "comment" is removed. Removing these attributes from headings first keeps it. The headings lost on the encyclopedia are short ones next to an "edit" link; no setting that was tried brings them back without the clutter.
- `is_probably_readable` is false for the 4 shells and a bot check, and true for the 13 real pages. It is also false for a genuine one-sentence post.
- A missing title gives an empty string. Struck-out text uses combining characters unless `unicode_strikeout(false)` is set.
- The menu of a page laid out with a table stays in the article.

**Hostile pages** (release build, 2 MiB thread stack, one process per case; N nested elements around the text)

| Step | Result |
|---|---|
| Extraction, overflow | `clean_styles` of `dom_smoothie` calls itself once per level. The process **aborts** at a depth of about 32,000 elements (16,000 in a debug build; 16,000 in a release build on a 1 MiB stack, the size of the main thread on Windows). This is 32,000 `span`, 16,000 `ul` + `li`, or 8,100 tables. |
| Extraction, time | 10,000 `div`: 1.1 s; 30,000: 11.8 s; 100,000: over 90 s. 10,000 lists: 2.1 s. 8,000 tables: 8.2 s. |
| Rendering of nested HTML, as for a raw page | No overflow, tree drop included, in any case that finished: up to 100,000 levels, and 30,000 for quotes and lists. 10,000 `blockquote`: 1 s; 30,000: 21 s; 100,000: over 90 s. |
| Parsing alone, in `html5ever` | Quadratic in the depth: 10,000 `div` 0.2 s, 30,000 1.6 s, 100,000 20 s; 30,000 lists 10 s; 100,000 over 90 s. 10 MiB of `<div>`, or one element with 10 MiB of attributes: stopped after 40 s. |
| Memory while parsing | Unclosed formatting elements are copied into each paragraph: 80 kB of HTML gives 22.8 million nodes and 2.9 GB, and 200 kB aborts under a cap of 6 GB. |
| Memory while rendering | Each quote level repeats its prefix on every line: 10 MiB of text in 100 quotes gives 711 MB of text and uses 2.8 GB. |
| 10 MiB of ordinary flat content | Extraction 0.1 to 2.1 s, rendering 0.2 to 2 s, up to 2.9 GB for tiny elements. |

**Element limit: 50,000**, twice the largest real page (24,688 elements; the next one has 3,853). **It does not satisfy "Hostile pages" on its own**: `dom_smoothie` counts after the parse, so it stops neither the slow parses nor the memory use; 40,000 nested `span` pass it and abort; and a raw page never reaches it. A limit low enough to prevent the overflow in a debug build (15,000) would refuse the largest real page.

One bounded parse in front of both paths was tried, and covers every case above: the page is given to `html5ever` 256 bytes at a time, and refused beyond 200,000 nodes, 512 levels (the deepest real page has 25) or 5 seconds; quotes and lists nested more than 8 deep lose their indentation. In a release build, the nested and unclosed pages are refused within 45 ms and the attributes after 5 s. No case aborts on a 1 MiB stack, in either build. A 10 MiB page of ordinary paragraphs is refused too. The tree of the 13 real pages is identical and their parse up to 1.5 ms slower. It needs `html5ever` as a direct dependency (already compiled). D1 adopts it, and its limits replace the element limit.

**Release binary** (Linux x86-64, repository's profile, new crates called from a reachable command)

| Build | Without | With | Added |
|---|---|---|---|
| As released today | 14.8 MB | 17.2 MB | 2.3 MB |
| Symbols stripped | 12.4 MB | 14.2 MB | 1.8 MB |
| Stripped, fat LTO, one codegen unit | 11.2 MB | 12.8 MB | 1.6 MB |
| Compressed archive (as released today) | 5.6 MB | 6.4 MB | 0.8 MB |

The binary was **already over the 10 MB budget** before this change, and no profile that was tried brings it under. The user decided on 2026-12-27 to leave its size alone: the release profile does not change.

**`cargo deny check`**: passes with the current `deny.toml`. No new license to allow. One new warning: `windows-sys` in three versions (0.52 and 0.61 through `terminal_size`, 0.101 already there). 18 packages are added to `Cargo.lock`.

### Verification (2026-12-30)

- **Supply chain**: `cargo deny check` passes, with an updated advisory database. Two warnings, both for duplicate Windows crates: `windows-sys` (3 versions) and `windows-link` (2).
- **Manual check** (Linux, release build, synthetic blog on a local server, stub in place of the browser, throwaway database): every step gave the specified result.
  - A post was read as wrapped text, as JSON and with `--raw`. With the server stopped, it showed the feed's text with a note (exit code 0), and a post without feed text failed with the `metro open` hint (exit code 4).
  - A YouTube entry opened in the browser with `read` and `open`, and without a launcher the error gave its URL. A `file:` link was refused by both commands (exit code 1).
  - After `metro mark read --all`, `metro list unread` printed nothing.
- **Performance** (release build, Core Ultra X7 358H, 80 columns): the largest fixture (`blog-post.html`, 3.4 kB) takes 0.3 ms to extract and render (median of 201 runs). It is small: with its body repeated 200 times (225 kB), 17 ms (median of 21 runs).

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

`reader/document.rs` has the one bounded parse that all HTML goes through, whether it comes from a page or a feed. `extract_article` and `render` both start with it, so no caller can skip it. It feeds `html5ever` in chunks of 256 bytes and stops with a generic error beyond 200,000 nodes, 512 levels or 5 seconds. It replaces the element limit of `dom_smoothie`, which only counts after the parse. The number and the total size of the attributes are limited too, copies included: an unclosed formatting element is copied into each following paragraph with all its attributes, so a page of less than 1 MB within the other limits could use several gigabytes, or make the extraction panic. The limits are 500,000 attributes and 16 MiB for the text of their names and values. The largest of 40 local documentation pages has 103,634 attributes and 2.7 MB of text, and the worst page that is still accepted peaks at about 230 MB. One element can have 1,000 attributes (11 at most on a real page): `dom_smoothie` needs 8.6 s for an image with 60,000 of them, which the limits of the whole page let through. The attributes are counted in `reader/sink.rs`, where elements are created. `extract_article` checks the text that absolute addresses would add against the same 16 MiB, because `dom_smoothie` puts the page's address in front of every relative link and `srcset` candidate: 9 MB of `srcset` used 2 GB. The count is in `reader/address.rs`, for `render` to share: only what a relative address really gains counts. Before the extraction, a `<div>`, `<section>`, `<td>` or `<p>` loses all its attributes when it has more than 50, or when those of its branch would exceed 1,000, because `dom_smoothie` merges nested blocks with their attributes, which took minutes on 500 blocks of 900 attributes; the text stays. The slowest hostile page known to be accepted (8.3 MB, 499 images with 1,000 attributes each) takes about 6 s and 127 MiB. Quotes and lists nested more than 8 deep lose their indentation, because each level repeats its prefix on every line; headings nested more than 8 deep in other headings become plain blocks for the same reason. `<template>` elements are removed: their content is a tree of its own, outside the measured depth, that comes back when the document is written as HTML. The text of a declarative shadow root is lost with them. `html5ever` and `dom_query` become direct dependencies; both are already compiled through `dom_smoothie`.

`extract_article` reports "no article" when `is_probably_readable` is false, before extracting: otherwise the "Loading..." or the menu of a script-driven page would hide the feed's text. A genuine one-sentence post fails that check too; it is then read from the feed's text, or with `--raw`.

`extract_article` also removes `id` and `class` from headings first, because `dom_smoothie` drops a heading whose `id` contains a word such as "comment".

The title is the one `dom_smoothie` chooses. It takes the main heading, if it has more than four words, when the page declares no title or a very short or very long one (accepted by the user on 2026-12-30). It may also cut the site's name or another prefix off a declared title. The main heading is normally the article's title, and a saved page has no entry to take one from.

**Alternatives**: a thread with a larger stack would only prevent the overflow, not the slow parses or the memory use. A minimum text length instead of the readability check would refuse short posts and accept long menus.

### D2: Our own outline of the page, laid out by `html2text`

`html2text` joins neighbouring blocks such as `<section>`, loses captions and table footers, and cuts long words and code lines, and a `TextDecorator` cannot correct that. `render` therefore builds a smaller, cleaned tree from the parsed document, with the `[image: alt]` marks and link numbers already in it. The crate only wraps it, adds prefixes and draws tables. A panic of the crate becomes a generic error. Links are collected as a list next to the text, so that `--json` and the TUI get them as data.

`render` also takes the URL that relative links are resolved against, because `html2text` resolves nothing and `dom_smoothie` leaves links to a fragment relative: its signature is `render(html, base_url, width)`. The base is the final URL of the page, or the link of the entry for the feed's text, and a `<base>` in the HTML is resolved against it and replaces it, as in a browser: the extraction already follows it, so `--raw` lists the same links; without a base, a relative link is shown as plain text without a number. A link with nothing to show (an image without alternative text) is dropped and gets no number.

Code lines and words wider than the width are replaced by stand-ins during the layout, so they are never cut. The prefixes of quotes, lists and headings always leave a minimum number of columns for the text, whatever the width, so that they cannot multiply its size.

A table keeps its columns only when it is simple. With one column, a `rowspan`, a nested table, code, a cell over 1,000 characters, a word wider than the line or more than 20,000 cells, its cells are shown one below the other, without losing text. So are the cells of every further table once the drawn tables of a page take more than 64 MiB of text: columns pad each line up to the width, so 10 MiB of tables could use 1.6 GB.

Code and table lines are never joined, so a minimum number of columns does not bound what their prefixes add: a page is refused beyond 16 MiB of them. A plain feed text is refused beyond 200,000 lines, because each line has a cost of its own.

Control characters are removed from the finished text in `reader/text.rs`, so a reference such as `&#27;` is covered. Only `\n` is kept, and a tab becomes spaces. The URL parser does the same for link addresses. The CLI still sanitizes single-line fields.

### D3: Decoding in `html/decode.rs`

`decode_page(body, content_type) -> Cow<str>` applies the order of the spec with `encoding_rs`. It is a small part of the HTML standard's algorithm: no guess from the language, since windows-1252 is the usual fallback.

### D4: `PageFetcher` in `http/page.rs`

`HttpPages` (behind the `PageFetcher` trait) makes one request with `discovery_config`, checks the media type with `html::matches_media_type`, decodes, and returns `Page { final_url, html }`. The type is checked before the body is downloaded, so a large PDF is refused for its type and not for its size; this needs a small addition to `http/client.rs`. It follows the pattern of `FeedDiscoverer` and `ChannelResolver`, so that tests inject a mock.

### D5: `sites/` answers "does this open in the browser?"

`sites::opens_in_browser(url)` is the question that `reading/` asks. It is true for a video site and for Wikipedia, whose articles lose sections in the extraction (see "Measurements"). `sites/wikipedia.rs` recognizes `wikipedia.org` and all its subdomains, since each language has its own, and mobile pages too.

`video::is_video_site(url)` parses the URL and asks each site module; YouTube's hosts are in `youtube/`. The answer depends on the host only, so a playlist or a channel page also opens in the browser: it has no article text either.

```
reading/ --> sites::opens_in_browser --> video::is_video_site --> youtube::is_youtube_page
                                     |                        --> (later) vimeo::...
                                     --> sites/wikipedia.rs
```

`m3-saving` adds `video::recognize`, which needs the video's ID for duplicates. It is left out here because nothing would call it. PeerTube cannot be recognized by host; reading `og:type` from a fetched page is a possible later step, and needs no flag either.

### D6: `browser/` is a trait over the `open` crate

`Browser::open(&self, url: &Url)`. The `http(s)` check (`url::is_http`) is in the one function that calls the trait, so no caller can skip it. `SystemBrowser` uses `open::that_detached_with_timeout` with a window of 2 seconds: a missing browser is reported, and the command never waits for the browser to be closed, as `open::that` does on desktops where the launcher runs the browser itself. A launcher that fails later counts as a success.

### D7: `reading/` holds the flows

`read_entry(conn, pages, browser, id, options) -> ReadOutcome` and `open_entry` / `open_feed_site`:

```
entry --> blank link? --yes--> raw? --yes--> error: the entry has no link; nothing marked
   |                             |no
   |                             +--> feed's text
   |no
video site or Wikipedia? --yes, raw or not--> browser --> mark read --> Opened { url }
   |no
fetch --> decode --> extract --> render --> mark read --> Article { source: Page }
   |fails (not raw)
feed's content or summary --> render --> mark read --> Article { source: Feed, reason }
   |none
error of the page, plus the "metro open" hint; nothing marked
```

A link that is not an absolute `http(s)` URL fails at the fetch step without a request. The feed's text is then shown as for any failure; without text, or with raw, it is a generic error and not a usage error, since the user typed a valid ID, and without the `metro open` hint, since `open` refuses the link too.

No database lock is held during the request. The entry may be pruned meanwhile: marking then changes nothing and the article is still shown.

The author is the one of the feed, and the page's byline only fills a missing one: the byline was wrong on one measured page ("by"). With raw, nothing is extracted, so the title and the author are those of the entry (both decided by the user on 2026-12-30).

The feed's text is rendered as HTML when it holds at least one element, and otherwise as plain text wrapped line by line, so that descriptions keep their line breaks. Its character references are decoded: many feeds send excerpts without a tag that end with `[&#8230;]`. A text that literally writes `&amp;` then shows `&`; accepted. Only the tags of known HTML elements count as elements: any other `<` is escaped before the parse, so that `<jane@example.com>` or `x <y` lose nothing. A text such as `x <b` is still read as HTML; accepted.

**Alternative**: preferring the feed's content when it is long would save a request, but nothing tells a full article from a long excerpt. The page wins.

### D8: Marking takes a selection

`entries::mark(conn, EntrySelection, ReadState) -> usize`, with `EntrySelection::{Ids, Feed, Folder, All}`, in one `IMMEDIATE` transaction. The statement only touches rows whose state differs, so its count is the number of changes. `Ids` first checks that every ID exists, as `feeds::remove_feeds` does.

`list_unread_entries` shares the columns, the order and `EntryLimit` with `list_feed_entries`, and joins the feed's title. A limit keeps the newest entries whatever the sort, so that `--limit` means the same as in `view`; the title sort then orders the entries kept. It compares titles in lower case and without their accents (Unicode decomposition, then the combining diacritical marks U+0300 to U+036F are dropped), so "Éclair" sorts with the letter E and not after Z. A letter without a decomposition, such as "ø", keeps its own place. `icu_normalizer` does the decomposition; it is already compiled through `url`, and becomes a direct dependency.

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
| `Cargo.toml`, `crates/metro-core/Cargo.toml`, `crates/metro-cli/Cargo.toml` | Modify | Dependencies | `dom_smoothie`, `html2text`, `open`, `encoding_rs`, and `html5ever`, `dom_query` and `icu_normalizer`, already compiled; `terminal_size` in the CLI | D1-D3, D6, D8, D9 | Binary size, licenses |
| `crates/metro-core/src/html/decode.rs` | Create (new path) | Decoding | `decode_page` | D3 | Wrong order of sources |
| `crates/metro-core/src/http/page.rs` | Create (new path) | Page fetch | `PageFetcher`, `HttpPages`, `Page` | D4 | None |
| `crates/metro-core/src/http/client.rs` | Modify | HTTP client | Content type checked before the body is downloaded | D4 | Behaviour of the existing requests, which must not change |
| `crates/metro-core/src/reader/{mod,document,sink,address,extract,render,outline,inline,links,layout,wrapping,tags,text}.rs` | Create (new paths) | Article pipeline | Bounded parse, `extract_article`, `render`, control character removal | D1, D2 | Panics or stack overflow on hostile pages |
| `crates/metro-core/src/video/mod.rs`, `video/site.rs` | Create (new paths) | Video sites | `is_video_site` | D5 | None |
| `crates/metro-core/src/sites/{mod,browser_only,wikipedia}.rs` | Create (new paths) | Sites that open in the browser | `opens_in_browser` | D5 | Look-alike hosts |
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
| Hostile pages | `reader` | Unit (robustness) | Generated deep nesting, too many nodes, unclosed elements, a slow parse; extracted and rendered | Error, no crash | `reader/document.rs`, `extract.rs`, `render.rs` |
| Page encoding | `html::decode_page` | Unit | One case per source, plus an unknown name | Decoded text | `html/decode.rs` |
| Request limits, PDF, timeout | `HttpPages` | Contract (local server) | `test_server` replies | Error classes | `http/page.rs` |
| Video sites, Wikipedia, look-alike hosts | `video`, `sites` | Unit | URL tables | Yes or no | `video/site.rs`, `sites/` |
| Only web links, no browser | `browser`, `reading` | Unit | `MockBrowser`, `file:`, `javascript:` | Refused; URL in the error | `browser/`, `reading/open.rs` |
| Fallback, raw, marking | `reading::read_entry` | Persistence | `test_conn`, `MockPages` | Outcome and `is_read` | `reading/read.rs` |
| Marking, unread list | `store::entries` | Persistence | Two folders and feeds | Counts, order, all-or-nothing | `store/entries.rs` |
| Lists without a default limit | `store::entries`, `view`, `list unread` | Persistence, CLI | 25 entries; no flag, `--unread`, `--limit`; `--all` | All rows, or `n`; usage error for `--all` | `store/entries.rs`, `metro-cli/src/refresh.rs`, `list.rs` |
| Commands and exit codes 0/1/2/3/4 | `metro-cli` | CLI | Mocks, `output::capture` | Text and JSON | `metro-cli/src/reading/`, `list.rs` |
| Usage errors create no database | `metro-cli` | End-to-end | New arguments | No file | `test_usage_errors_create_no_database_end_to_end` |
| Existing commands | Workspace | Non-regression | Full suite | Unchanged, except the size of `view` | Existing tests |

## Risks / Trade-offs

- [Extraction loses headings or paragraphs on some pages] → Measured: good on blogs, incomplete on the encyclopedia. `--raw` and `metro open` are the ways out, and Wikipedia opens in the browser (D5).
- [A script-driven page gives a false article instead of the feed's text] → The readability check (D1), false for the 4 shells measured. Very short posts are treated the same way.
- [Hostile HTML overflows the stack, or uses up time or memory] → The bounded parse (D1). It also refuses a 10 MiB page of ordinary paragraphs. Fuzzing is planned in M7.
- [Binary is over 10 MB] → It already was, and grows by 2.3 MB. Accepted by the user.
- [Sites refuse Metro's User-Agent] → The feed's text is shown, with the reason. The User-Agent stays honest.
- [`xdg-open` succeeds without showing anything] → Not detectable; the status line prints the URL.
- [Characters that change text direction stay in the text] → They are not control characters for this rule, and removing them would damage right-to-left articles. Accepted.
- [`view` prints hundreds of rows for a busy feed] → Chosen by the user; `--limit` is there, and the release notes mention the change.
- [Reading twice downloads twice] → Only until `m3-saving`, which keeps a copy of each entry that is read.

## Migration Plan

No schema change and no data migration. An older version can open the database afterwards; it ignores the read state it never showed as changed. Rollback is installing the previous version.

## Operational Summary

- **Approach**: fetch, decode, extract, render, with the feed's text as a fallback; video sites and `metro open` go through one checked browser call.
- **Mandatory constraints**: network only in `http/`; `reader/`, `sites/`, `video/` and `html/` without I/O; control characters removed in the core; nothing stored but `is_read`; no test launches a browser.
- **References**: specs `article-reading`, `link-opening`, `entry-read-state`, `feeds-cli`; tasks sections 1 to 14.
- **Remaining assumptions**: none.
- **Residual risks**: pages of a kind that was not measured, and sites that refuse Metro's User-Agent.
