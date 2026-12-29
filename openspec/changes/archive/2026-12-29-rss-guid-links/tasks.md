# Tasks

## 1. `feat: using the guid of an RSS item as its link`

- **Objective**: an RSS item that only has a guid can be opened and never opens its comments instead (D1 to D4, spec `feed-fetching` "Entry field normalization", "Comments are not an entry's link").
- **Files**: `crates/metro-core/src/parse.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core parse::`.
- **Done when**: the nine new scenarios have a test that can fail, and the module docs give the order of the sources.

- [x] 1.1 Use the guid as the last source of an RSS entry's link, in `fetched_entry`. Verify a table test of the guids: a URL with and without `isPermaLink`, `isPermaLink="false"`, `post-1`, `tag:`, `file:`, a relative path and no guid; and tests that a link wins and that Atom and JSON Feed IDs are never links
- [x] 1.2 Leave out the links to comments before the link is chosen. Verify tests of `<comments>` and `wfw:commentRss` before a link, with a guid URL, and alone with a guid that is not a URL; and of an Atom entry that only has `wfw:commentRss`

## 2. Integrated verification (no commit)

- **Objective**: check the whole change; code changes only if a check fails.
- **Depends on**: section 1.
- **Not applicable**: migrations (no schema change), API/ABI (no signature of a public function changes), observability, performance (one check for each entry without a link).

- [x] 2.1 Run the finishing sequence of `openspec/config.yaml` and `cargo doc` with and without private items. Verify that each command passes, and report earlier failures apart
- [x] 2.2 With the debug binary, a throwaway `--db`, a local feed and a stub launcher, never a real browser, subscribe to a feed whose item only has a guid URL. Verify that `metro view` shows the link and that the launcher receives it from `metro open`
