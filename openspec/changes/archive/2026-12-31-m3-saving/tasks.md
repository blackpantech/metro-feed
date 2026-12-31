# Tasks

Each numbered section is one planned commit (title in backticks). The plan does not authorize creating the commits automatically. After every section, run the validations-suite skill, fixing each issue before the next command. Code not used yet by a later section is annotated with `#[cfg_attr(not(test), expect(dead_code, reason = "..."))]`, and the annotation is removed by the section that starts using it.

Core paths are under `crates/metro-core/src/`, CLI paths under `crates/metro-cli/src/`.

## 1. Checks before building (no commit)

- **Objective**: settle the source of video titles (D5).
- **Files**: `design.md`, `proposal.md`, `specs/**` if an answer differs.
- **Depends on**: nothing. Needs the user's agreement for a few live YouTube requests.
- **Done when**: D5 names the source that is used.

- [x] 1.1 Request the oEmbed document of a public video, a Short, a video that forbids embedding, and an ID that does not exist, and write the statuses and the title field in `design.md`. If it fails, check the title of the watch page with the consent cookie. Verify that D5 is updated
- [x] 1.2 Compare the names and paths of this design with the code, and correct those that changed since 2026-12-30. Verify that every path not marked as new exists

## 2. `feat: adding the v002 migration for saved items`

- **Objective**: the new tables, and safe upgrades (D1, spec `database-migrations`).
- **Files**: `db/migrations/v002__saved_items.sql` (new), `db/migrations/mod.rs`, `db/mod.rs`, `test_utils/database.rs`.
- **Depends on**: section 1.
- **Verification**: `cargo test -p metro-core --features test-utils db::`.
- **Done when**: every scenario of the delta has a test.

- [x] 2.1 Read the version inside an `IMMEDIATE` transaction. Verify a test with two connections that migrate one file at the same time
- [x] 2.2 Add v002 and a helper that builds a version 1 database. Verify tests for the upgrade with rows, a new database, each foreign key, and IDs that are not reused

## 3. `feat: adding the saved item model`

- **Objective**: typed items (spec `data-models`).
- **Files**: `models/saved_item.rs` (new), `models/enums.rs`, `models/mod.rs`, `db/rows.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core models::`.
- **Done when**: the JSON scenarios pass.

- [x] 3.1 Add `SavedItem` and `SavedKind`. Verify the JSON form, with and without a source entry, and the round trip

## 4. `feat: adding the Saved folder`

- **Objective**: one protected default folder per kind (D7, spec `folder-management`).
- **Files**: `store/folders.rs`, `interchange/export.rs` (call only), `crates/metro-cli/src/folders.rs` (docs and help).
- **Depends on**: section 2.
- **Verification**: `cargo test -p metro-core --features test-utils store::folders:: interchange::`.
- **Done when**: the rules of `Unsorted` are unchanged and those of `Saved` pass.

- [x] 4.1 Replace the default folder constants with one definition per kind. Verify tests for `Saved` (casing, rename, delete), a feed folder named "Saved", a saved folder named "Unsorted", and the existing tests
- [x] 4.2 Refuse to delete a folder that holds items. Verify a test with an archived item only, and the CLI command

## 5. `feat: adding the identity of YouTube videos`

- **Objective**: one canonical URL per video (D3, spec `saved-items` "Duplicate videos").
- **Files**: `youtube/video.rs` (new), `youtube/mod.rs`, `video/`.
- **Depends on**: section 1.
- **Verification**: `cargo test -p metro-core youtube:: video::`.
- **Done when**: every documented form gives the same URL.

- [x] 5.1 Implement the video ID, its canonical URL and `video::recognize`. Verify a table test: every form and host, extra parameters, a wrong length, a playlist, a channel, a look-alike host

## 6. `feat: adding the storage of saved items`

- **Objective**: items and their rules (D3, spec `saved-items`).
- **Files**: `store/saved.rs` (new), `store/mod.rs`, `url.rs` (messages).
- **Depends on**: sections 2 to 5.
- **Verification**: `cargo test -p metro-core --features test-utils store::saved:: url::`.
- **Done when**: every operation is tested, unknown IDs included.

- [x] 6.1 Add `normalize_saved_url`, insertion inside a transaction and lookup by key. Verify tests for tracking parameters, videos, and a duplicate inserted by another connection
- [x] 6.2 Add move, archive, unarchive, remove and mark, all or nothing, including marking entries and items together. Verify tests for each, an unknown ID, and a repeated operation
- [x] 6.3 Add the lists with folder, sort, limit and `cached`. Verify tests for each option, for a limit with the title sort, and for titles in another casing or with accents (the title order of `list_unread_entries`, reused)

## 7. `feat: adding the copies of saved articles`

- **Objective**: storage and expiry of copies (D2, spec `content-cache`).
- **Files**: `store/content.rs` (new), `store/saved.rs`, `store/mod.rs`.
- **Depends on**: section 6.
- **Verification**: `cargo test -p metro-core --features test-utils store::content:: store::saved::`.
- **Done when**: every row of the table in D2 has a test that fails without its rule.

- [x] 7.1 Add `update_expiry`, storing, loading and `expire_before`, and apply the rule in every operation of section 6. Verify tests for a first reading, a second one that changes nothing, `mark unread` then a new reading, archive then unarchive of a read and of an unread item, a copy added to a read item, a copy replaced, exactly 90 days, and one second more
- [x] 7.2 Add storing and loading the copy of an entry, and copying it to a saved item. Verify tests for an entry that no longer exists, a replaced copy, the title, author and date kept by the item, and the item's copy surviving the entry

## 8. `feat: adding the expiry of copies after a refresh`

- **Objective**: copies expire without a command (D9, spec "When expired copies are removed").
- **Files**: `feed_sync/refresh.rs`, `feed_sync/tests.rs`, `store/prune.rs` (docs).
- **Depends on**: section 7.
- **Verification**: `cargo test -p metro-core --features test-utils feed_sync::`; `--test refresh_integration`.
- **Done when**: the refresh report is unchanged.

- [x] 8.1 Call `expire_before` after the prune. Verify tests for a refresh without feeds, an unread item, an archived item, and `pruned` staying at 0

## 9. `feat: adding the titles of videos`

- **Objective**: a pasted video link gets its title (D5, spec `saved-items` "Title of a saved link").
- **Files**: `http/video_title.rs` (new), `http/mod.rs`, `youtube/page.rs`, `youtube/mod.rs`, `test-fixtures/youtube/`, `test_utils/mocks.rs`, `crates/metro-core/tests/youtube_live.rs`.
- **Depends on**: sections 1 and 5.
- **Verification**: `cargo test -p metro-core --features test-utils http::video_title youtube::`.
- **Done when**: a failure gives a reason and never a wrong title.

- [x] 9.1 Add `VideoTitles`, its implementation and `MockVideoTitles`. Verify tests with the local server: a title, a blank title, 404, another refusal than 401, invalid JSON, a timeout, and after a 401 the title of the watch page, a watch page without a title, and one that fails; no failure but the 401 makes a second request
- [x] 9.2 Add an `#[ignore]` live test on a public video. Verify that it is skipped by default and passes with `-- --ignored`

## 10. `feat: adding the saving of links`

- **Objective**: the complete save flow (D4, specs `saved-items`, `content-cache`).
- **Files**: `saving/` (new), `reader/extract.rs`, `reader/mod.rs`, `lib.rs`.
- **Depends on**: sections 6, 7 and 9.
- **Verification**: `cargo test -p metro-core --features test-utils saving::`.
- **Done when**: each test also checks the requests that were made.

- [x] 10.1 Give the title of a page without its article. Verify tests for a page without an article, one without a title, and the same title as the extraction on the article fixtures
- [x] 10.2 Save a new link or entry. Verify tests for the order of titles, an entry with a blank title, no request when none is needed, an unknown folder before any request, a failure, a page that is not HTML, a Wikipedia link, a YouTube playlist (the consent cookie is sent to YouTube only, and the consent page is a failure with its reason), and an entry that is unknown, has no link or has one that is not a web address
- [x] 10.3 Handle copies and duplicates. Verify tests for a copy, its failure, a video and a Wikipedia link (title requested, no copy, success), an article that cannot be rendered, a duplicate moved, renamed and given a copy, a duplicate that keeps its title when the user gives none, an existing copy kept, an entry's copy reused without a request, and a duplicate created during the request

## 11. `feat: adding the reading of saved items`

- **Objective**: read, open and refresh (D6, spec `content-cache` "Read from the copy", "Refresh a copy").
- **Files**: `reading/`.
- **Depends on**: section 7.
- **Verification**: `cargo test -p metro-core --features test-utils reading::`.
- **Done when**: the tests of entries are unchanged (section 12 changes them).

- [x] 11.1 Add `read_saved_item` and opening. Verify tests for a copy without any request, two widths, no copy, a refresh that succeeds, fails and has nothing to replace, raw, a video, a Wikipedia link, a page without an article, the item's own title, and no marking

## 12. `feat: adding the copies of read entries`

- **Objective**: reading an entry again needs no network (D10, spec `content-cache` "Entries are copied when read", "Lifetime of an entry's copy").
- **Files**: `reading/`, `feed_sync/tests.rs`.
- **Depends on**: section 11.
- **Verification**: `cargo test -p metro-core --features test-utils reading:: feed_sync::`.
- **Done when**: every branch of the flow in D10 has a test that checks the outcome, the requests and the stored copy.

- [x] 12.1 Store and use the copy in `read_entry`. Verify tests for a first and a second reading with the same title and author, no marking, a refresh that succeeds and one that fails, the feed's text (nothing stored, page requested next time), raw, a video, a Wikipedia link, opening, and an entry removed during the request
- [x] 12.2 Verify with tests that a refresh of feeds requests no article, and that pruning an entry or removing its feed removes the copy

## 13. `feat: adding the save and triage commands`

- **Objective**: the queue from the command line (D8, spec `feeds-cli`).
- **Files**: `saving/{mod,save,triage}.rs` (new), `list.rs`, `reading/`, `folder_flag.rs`, `lib.rs`.
- **Depends on**: sections 8, 10, 11 and 12.
- **Verification**: `cargo test -p metro-cli --features test-utils`.
- **Done when**: every CLI scenario passes in text and JSON. Split into one commit per task if the diff grows large.

- [x] 13.1 Add `metro save` with its `check`. Verify command tests with mocks for exit codes 0, 2, 3 and 5, a duplicate, one that is renamed, and the usage errors in `test_usage_errors_create_no_database_end_to_end`
- [x] 13.2 Add `move`, `archive`, `unarchive` and `rm`. Verify tests for several IDs, an unknown one, and an entry ID
- [x] 13.3 Extend `list`, with `saved` as the default. Verify tests for each scope, folder, sort and limit, and that `list unread` and `list feeds` are unchanged
- [x] 13.4 Extend `read` (`--refresh`, the date of a copy, `source` and `copied_at`), `open` and `mark` (`--kind`). Verify tests for an entry read twice and refreshed, a refresh that fails, `--raw` with `--refresh`, the `null` fields of a saved item, mixed IDs, an ambiguous folder name, `--kind` without `--folder`, and `mark --all` leaving items alone

## 14. `test: adding the M3 exit criterion test`

- **Objective**: save with a copy, read offline, archive, survive a prune.
- **Files**: `crates/metro-core/tests/saving_integration.rs` (new), `crates/metro-core/Cargo.toml` (a `[[test]]` target with `required-features`).
- **Depends on**: section 13.
- **Verification**: `cargo test -p metro-core --features test-utils --test saving_integration`.
- **Done when**: the test starts from a version 1 database.

- [x] 14.1 On a version 1 file: upgrade, save an entry with a copy from a local server, stop the server, read, archive, move every stored date a year back, refresh, and read again. Verify that the entry is pruned and the item still readable; print the size of the copy without asserting it

## 15. `docs: updating the documentation for saving`

- **Objective**: the documentation matches the delivered behaviour.
- **Files**: `README.md`, `CLAUDE.md`, `docs/metro-feed-mvp-spec.md`, `openspec/changes/m3-saving/specs/**` if the code required a change.
- **Depends on**: sections 2 to 14.
- **Verification**: `openspec validate m3-saving --strict`.
- **Done when**: the documents agree with the code.

- [x] 15.1 Compare every scenario with the tests and amend the deltas where the code legitimately differs. Verify the strict validation
- [x] 15.2 Update the product spec: decisions 5 (opt-in copies of saved items, automatic copies of read entries) and 12 (freeze rule), §5 (copies of saved items on request, of entries when read), §6 Saving and Reading, §7 (`--cache`, `--refresh`, `--kind`), §10 (M3 exit criterion, `--keep-entries` in M3.5). Verify by reading them against the delta specs
- [x] 15.3 Update `README.md` (commands, status, roadmap) and `CLAUDE.md` (schema freeze rule, new modules, expiry rule, test targets). Verify that the commands and paths they name exist

## 16. Integrated verification (no commit)

- [x] 16.1 Build, format and lint: `cargo build --workspace`, `cargo fmt --check`, clippy with and without `test-utils` with `-D warnings`, `cargo clippy -- -W clippy::pedantic`, `cargo doc` with and without private items. Verify all pass; report a pre-existing failure separately
- [x] 16.2 Tests: `cargo test --workspace`, with `--features test-utils`, and in release. Verify all pass
- [x] 16.3 Migration: open a **copy** of a real 0.2.0 database with the release build and `--db`. Verify that the numbers of folders, feeds and entries are unchanged, or record "environment limitation"
- [x] 16.4 Contracts: v001 unchanged (`git diff` against the 0.2.0 release), no new `MetroError` variant, exit codes 0 to 5 covered. Verify by review and test names
- [x] 16.5 Supply chain: `cargo deny check`. Verify that no dependency was added
- [x] 16.6 Manual check with a throwaway `--db`: save a blog post with `--cache`, disconnect, read it, archive it; read an entry, disconnect, and read it again; save a video and open it. Verify by recording the result, or "environment limitation"
- [x] 16.7 Security: copies are rendered by the same safe path as pages. Observability does not apply, since `--log` is still inert. Verify by test names
- [x] 16.8 Performance: record the time of `metro list` with 1,000 items and of a prune with 10,000 entries. No threshold is specified. Verify that the figures are recorded

## Workflow follow-up

- Sync the delta specs and archive the change once the review is done.
- Release only after 16.3: v002 is frozen from then on. Environment limitation: no database in daily use was available. A database written by the 0.2.0 binary (4 folders, 20 feeds, 10,000 entries) was upgraded instead, with identical content. The user accepted this for the release on 2026-12-31; the README describes the worst case.
