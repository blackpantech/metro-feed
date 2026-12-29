# Tasks

## 1. `feat: using the guid of an RSS item as its link`

- **Objective**: an RSS item that only has a guid can be opened (D1, D2, D3, spec `feed-fetching` "Entry field normalization").
- **Files**: `crates/metro-core/src/parse.rs`.
- **Depends on**: nothing.
- **Verification**: `cargo test -p metro-core parse::`.
- **Done when**: the five new scenarios have a test that can fail, and the module docs give the order of the sources.

- [ ] 1.1 Use the guid as the last source of an RSS entry's link, in `fetched_entry`. Verify a table test of the guids: a URL with and without `isPermaLink`, `isPermaLink="false"`, `post-1`, `tag:`, `file:`, a relative path and no guid; and tests that a link wins and that Atom and JSON Feed IDs are never links

## 2. Integrated verification (no commit)

- **Objective**: check the whole change; code changes only if a check fails.
- **Depends on**: section 1.
- **Not applicable**: migrations (no schema change), API/ABI (no signature of a public function changes), observability, performance (one check for each entry without a link).

- [ ] 2.1 Run the finishing sequence of `openspec/config.yaml` and `cargo doc` with and without private items. Verify that each command passes, and report earlier failures apart
- [ ] 2.2 With the debug binary, a throwaway `--db`, a local feed and a stub launcher, never a real browser, subscribe to a feed whose item only has a guid URL. Verify that `metro view` shows the link and that the launcher receives it from `metro open`
