# Tasks

Each numbered section is one planned commit (title in backticks). The plan does not authorize creating the commits automatically. After every section, run the validations-suite skill, fixing each issue before the next command. Code not used yet by a later section is annotated with `#[cfg_attr(not(test), expect(dead_code, reason = "..."))]`, and the annotation is removed by the section that starts using it.

Core paths are under `crates/metro-core/src/`, CLI paths under `crates/metro-cli/src/`.

## 1. Measurements before building (no commit)

- **Objective**: confirm `dom_smoothie` and `html2text` before anything depends on them (product spec §12, design "Context").
- **Files**: `design.md` (findings); throwaway code in the scratchpad, never committed; `m3-reading-test-pages.md`.
- **Depends on**: nothing. Needs the user's agreement for the live requests, and their list of about ten blogs.
- **Done when**: the findings are written and the user has accepted them.

- [x] 1.1 Extract and render about ten real articles (a static blog, WordPress, Substack, a documentation page, one with code, one with tables, one not in English, one script-driven) and note for each: title right, body complete, menus gone, code intact. Verify by a findings table in `design.md` that names no personal subscription
- [x] 1.2 Run both crates on generated pages with 1,000 to 100,000 nested elements and with a 10 MiB body, on a 2 MiB thread stack like that of a worker; choose the element limit. Verify that the limit and the timings are written in `design.md`
- [x] 1.3 Measure the release binary with and without the four new dependencies, and run `cargo deny check` with them. Verify that both results are written in `design.md`; stop and ask the user if the binary passes 10 MB

## 2. `feat: listing every entry by default`

- **Objective**: `metro view` prints every matching entry unless `--limit` is given (D10, spec `feeds-cli` "`view` command").
- **Files**: `store/entries.rs`, `crates/metro-cli/src/refresh.rs` (flags, help and module docs), `crates/metro-cli/src/lib.rs` (help test, if its text changes).
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core --features test-utils store::entries::`; `cargo test -p metro-cli --features test-utils refresh::`.
- **Done when**: `DEFAULT_RECENT_LIMIT` and `EntryLimit::Recent` no longer exist, `metro view` has no `--all`, and no help or doc comment mentions either.

- [x] 2.1 Make "no limit" the default of `EntryLimit` and remove the 20-entry case. Verify core tests that a feed of 25 entries is returned whole by default, unread entries included, and that a limit of 0 is still a usage error
- [x] 2.2 Remove `--all` from `metro view` and map the other flags to the new default. Verify command tests for no flag, `--unread`, `--limit`, `--unread --limit 5`, and `--all` refused with exit code 2 without creating a database

## 3. `feat: adding the read state of entries`

- **Objective**: find, mark and list entries across feeds (D8, spec `entry-read-state`).
- **Files**: `store/entries.rs`; both `Cargo.toml`.
- **Depends on**: section 2 (the limits of a list).
- **Verification**: `cargo test -p metro-core --features test-utils store::entries::`.
- **Done when**: the bulk, all-or-nothing and listing scenarios pass.

- [x] 3.1 Add `get_entry` and `mark` with `EntrySelection`. Verify tests for each selection, an unknown ID, feed or folder, a saved folder ID, and the count of changes
- [x] 3.2 Add `list_unread_entries` with the feed title, folder, limit and sort, sharing the columns and the order of `list_feed_entries`. Verify tests for each option, for a limit with the title sort, for more than 20 entries without a limit, and that the `view` tests still pass
- [x] 3.3 Ignore accents in the title sort, with `icu_normalizer`. Verify tests for an accented letter among plain ones, in both cases, written as one character or with a combining mark, and for equal titles that only differ by an accent (newest first)

## 4. `feat: adding the mark and list commands`

- **Objective**: triage from the command line (D9, spec `feeds-cli` "`mark` command", "`list` command").
- **Files**: `reading/{mod,mark}.rs`, `list.rs` (new), `lib.rs`.
- **Depends on**: section 3.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: every scenario passes in text and JSON.

- [x] 4.1 Add `metro mark` with exactly one selection. Verify tests for each selection, none, two, and an unknown ID
- [x] 4.2 Add `metro list unread|feeds`. Verify that `list feeds` prints the same as `feeds list`, and tests for the folder, no limit with more than 20 entries, the limit, the sort, and an option of the other list

## 5. `feat: adding the default browser`

- **Objective**: one checked way to open a link (D6, spec "Only web links are opened", "No browser available").
- **Files**: both `Cargo.toml`, `browser/mod.rs`, `browser/system.rs` (new), `test_utils/mocks.rs`, `lib.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core --features test-utils browser::`.
- **Done when**: no test can launch a real browser.

- [x] 5.1 Add the `Browser` trait, `SystemBrowser`, the scheme check and `MockBrowser`. Verify tests that `file:`, `javascript:` and relative links never reach the browser, and that a launch failure gives an error with the URL

## 6. `feat: adding the open command`

- **Objective**: open an entry or a feed in the browser, from the core to the command line (D7, D9, specs `link-opening`, `entry-read-state`, and `feeds-cli` "`open` command").
- **Files**: `reading/mod.rs`, `reading/open.rs` (new), `lib.rs`; in the CLI `reading/mod.rs`, `reading/open.rs` (new), `lib.rs`.
- **Depends on**: sections 3, 4 and 5.
- **Verification**: `cargo test -p metro-core --features test-utils reading::`; `cargo test -p metro-cli --features test-utils`.
- **Done when**: every scenario of `metro open` passes in text and JSON, with exit codes 0, 1, 2 and 3.

- [x] 6.1 Implement `open_entry` and `open_feed_site`. Verify tests for the exact URL, a blank link, a refused scheme, a missing browser and an unknown ID
- [x] 6.2 Add `metro open` with an ID of two kinds. Verify command tests for `e12`, `f12`, `12`, `fo3` and a missing browser

## 7. `feat: adding the sites that open in the browser`

- **Objective**: YouTube and Wikipedia links are recognized from the URL (D5, spec `link-opening` "Video sites open in the browser", "Wikipedia opens in the browser").
- **Files**: `sites/{mod,browser_only,wikipedia}.rs`, `video/mod.rs`, `video/site.rs`, `youtube/site.rs` (new), `youtube/mod.rs`, `lib.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core`, whose output includes the tests of `sites::`, `video::` and `youtube::`.
- **Done when**: the module docs say how to add a site.

- [x] 7.1 Implement `youtube::is_youtube_page` and `video::is_video_site`. Verify a table test with every host, both schemes, upper case, a playlist, a channel, a look-alike host, another scheme and text that is not a URL
- [x] 7.2 Implement `sites::opens_in_browser` with Wikipedia. Verify a table test: the bare domain, a language, a mobile page, `www.`, upper case, both schemes, YouTube, look-alike hosts, another scheme and an ordinary site

## 8. `feat: adding the decoding of web pages`

- **Objective**: pages in legacy encodings read correctly (D3, spec "Page encoding").
- **Files**: `Cargo.toml`, `crates/metro-core/Cargo.toml`, `html/decode.rs` (new), `html/mod.rs`.
- **Depends on**: section 1.
- **Verification**: `cargo test -p metro-core html::`.
- **Done when**: every source of the encoding has a test that fails without it.

- [x] 8.1 Implement `decode_page` with `encoding_rs` in the order of the spec. Verify unit tests for the byte order mark, the header, `<meta charset>`, `<meta http-equiv>`, the XML declaration, valid UTF-8, windows-1252, an unknown name, UTF-16 declared in the page, and a declaration after the first 1,024 bytes

## 9. `feat: adding the page fetcher`

- **Objective**: one request that returns a decoded HTML page (D4, spec "Page request limits").
- **Files**: `http/page.rs` (new), `http/client.rs`, `http/mod.rs`, `test_utils/mocks.rs`.
- **Depends on**: section 8.
- **Verification**: `cargo test -p metro-core --features test-utils http::page`.
- **Done when**: each error class is covered with the local test server.

- [x] 9.1 Add `PageFetcher`, `HttpPages` and `Page`. Verify tests for a redirect (final URL), a PDF, a PDF over the size limit, a missing `Content-Type`, HTTP 404 and 500, a timeout and an oversized body
- [x] 9.2 Add `MockPages`, which records the requested URLs. Verify that it is used by a test of its own contract or by section 12

## 10. `feat: adding article extraction`

- **Objective**: the title, byline and cleaned HTML of an article (D1, spec "Read an entry's article", "Hostile pages").
- **Files**: both `Cargo.toml`, `reader/mod.rs`, `reader/document.rs`, `reader/sink.rs`, `reader/address.rs`, `reader/extract.rs` (new), `lib.rs`, `test-fixtures/reading/`.
- **Depends on**: section 1.
- **Verification**: `cargo test -p metro-core reader::`.
- **Done when**: a synthetic blog page gives the article alone, and hostile pages give an error.

- [x] 10.1 Add synthetic fixtures: a blog post with a menu and footer, a code and table article, a script-driven shell. Verify that they hold no copied text and load with `load_fixture`
- [x] 10.2 Implement the bounded parse (200,000 nodes, 512 levels, 5 seconds, 500,000 attributes and 1,000 per element, 16 MiB of attribute text, flattened quotes, lists and headings, no templates). Verify tests for each limit, unclosed formatting elements, also with many or long attributes, and deep nesting, on a 1 MiB thread stack
- [x] 10.3 Implement `extract_article` on top of it, with the readability check. Verify tests for the title, a missing title with a short and a long main heading, a heading whose `id` contains "comment", no article (generic error), a loading message, a shell with a menu, and hostile pages

## 11. `feat: adding the text rendering of articles`

- **Objective**: wrapped, safe text and a list of links (D2, spec "Rendered text", "Plain feed text", "Numbered links", "Safe text", "Growth of rendered text").
- **Files**: both `Cargo.toml`, `reader/{render,outline,inline,links,layout,wrapping,tags,text}.rs` (new), `reader/mod.rs`.
- **Depends on**: section 10.
- **Verification**: `cargo test -p metro-core reader::`.
- **Done when**: every scenario of the five requirements has a test.

- [x] 11.1 Implement `render` with the cleaned outline and the link list. Verify tests at several widths for paragraphs, headings, lists, quotes, code (a line longer than the width, no backticks), tables, images with and without alternative text, a table wider than the width, relative links with and without a base URL, a `<base>` in the page, a link without text, and hostile HTML given directly, nested lists with a huge `start`, code behind them and too many large tables included
- [x] 11.2 Remove control characters from the text and links. Verify tests with a raw ESC, `&#27;`, U+009B and a tab, in text and in a link
- [x] 11.3 Render plain text, for feed texts without an element. Verify that line breaks are kept, long lines are wrapped, too many lines are refused and character references are decoded, that a `<` which starts no known HTML tag is shown as it is, with no control character left

## 12. `feat: adding the reading of entries`

- **Objective**: the complete reading flow, without a frontend (D7, specs `article-reading`, `link-opening`, `entry-read-state`).
- **Files**: `reading/mod.rs`, `reading/read.rs` (new).
- **Depends on**: sections 3, 5, 7, 9, 10 and 11.
- **Verification**: `cargo test -p metro-core --features test-utils reading::`.
- **Done when**: every branch of the flow in D7 has a test that checks the outcome, the requests and `is_read`.

- [x] 12.1 Implement `read_entry`. Verify tests for the page, content and summary fallbacks, no text at all, a blank link, a link that is not a web address (with and without text, and raw), raw, raw with a blank link, a page without a readable article, a video and a Wikipedia page (raw or not), the title and the author (of the feed, of the page, raw), no marking, and an entry removed during the request

## 13. `feat: adding the read command`

- **Objective**: reading from the command line (D9, spec `feeds-cli` "`read` command", "`read` output").
- **Files**: `crates/metro-cli/Cargo.toml`, `output.rs`, `terminal.rs`, `reading/read.rs` (new), `reading/mod.rs`, `lib.rs`.
- **Depends on**: sections 6 and 12.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: every scenario passes in text and JSON, with exit codes 0, 1, 2, 3 and 4.

- [x] 13.1 Add `Output::text` and `terminal.rs`. Verify tests that line breaks are kept, other control characters are not, and that the width is capped at 100 and is 80 when piped
- [x] 13.2 Add `metro read` with its `check`. Verify command tests with mocks, and the new usage errors in `test_usage_errors_create_no_database_end_to_end`

## 14. `docs: updating the documentation for reading`

- **Objective**: the documentation matches the delivered behaviour.
- **Files**: `README.md`, `CLAUDE.md`, `docs/metro-feed-mvp-spec.md`, `openspec/changes/m3-reading/specs/**` if the code required a change.
- **Depends on**: sections 2 to 13.
- **Verification**: `openspec validate m3-reading --strict`.
- **Done when**: the documents agree with the code.

- [x] 14.1 Compare every scenario with the tests and amend the deltas where the code legitimately differs. Verify the strict validation
- [x] 14.2 Update the product spec: §6 Reading (feed's text as a fallback, video sites, Wikipedia), §7 (`--raw`, `open`, `mark`, `list`, `view` without `--all`, and lists without a default limit), §9 (new crates), §10 (M3 in two changes). Verify by reading them against the delta specs
- [x] 14.3 Update `README.md` (commands now available, and the two `view` examples that mention 20 entries and `--all`) and `CLAUDE.md` (new modules, layering, mocks, how to add a video site or another site that opens in the browser, and "20 by default" in the description of `entries.rs`). Verify that the commands and paths they name exist

## 15. Integrated verification (no commit)

- [ ] 15.1 Build, format and lint: `cargo build --workspace`, `cargo fmt --check`, clippy with and without `test-utils` with `-D warnings`, `cargo clippy -- -W clippy::pedantic`, `cargo doc` with and without private items. Verify all pass; report a pre-existing failure separately
- [ ] 15.2 Tests: `cargo test --workspace`, with `--features test-utils`, and in release. Verify all pass
- [ ] 15.3 Supply chain: `cargo deny check`. Verify that the result is recorded
- [ ] 15.4 Contracts: no schema change (`user_version = 1`), no new `MetroError` variant, exit codes 0 to 4 covered by tests. Verify by review and test names
- [ ] 15.5 Security: control character, refused scheme and nesting tests pass. No logging is added (`--log` is still inert), so observability does not apply. Verify by test names
- [ ] 15.6 Manual check with a throwaway `--db`: read a blog post, read it again offline, open a YouTube entry, mark everything read. Verify by recording the result, or "environment limitation"
- [ ] 15.7 Performance: record how long extraction and rendering take on the largest fixture, in release. No threshold is specified. Verify that the figure is recorded

## Workflow follow-up

- Sync the delta specs and archive the change once the review is done.
- Start `m3-saving` afterwards: it builds on `reader/`, `http/page.rs`, `sites/`, `video/`, `browser/` and `reading/`. Its rules for video sites must first say what they do with Wikipedia links (a copy asked with `--cache`, the read order).
