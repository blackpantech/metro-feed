# Proposal

## Why

RSS lets an item give its address in `<guid>` only: the guid is a permalink unless `isPermaLink="false"` says otherwise. Metro stores such an item without a link, so `metro open` answers that the entry has no link, and `metro read` would have no page to fetch. It is worth fixing before the reading flow of `m3-reading` is built on that link.

## What Changes

- An RSS item with no link whose guid is an absolute `http(s)` URL takes the guid as its link.
- An item that has a link keeps it, whatever its guid.
- The comments address of an entry is never taken for its link, whether it is a page or a feed.
- Atom and JSON Feed entries never take their ID as a link: it identifies an entry and promises no page. An Atom entry only changes in that a `wfw:commentRss` address is no longer its link.

## Ticket Analysis

There is no `ticket.md`; the source is the user's request of 2026-12-29, after the problem was found while `metro open` was built.

- **Business objective**: every entry that has a page can be opened and read.
- **Scope**: the link of a parsed RSS entry (`crates/metro-core/src/parse.rs`), for a new subscription, a refresh and an import, which share the parser.
- **Out of scope**: entries already stored without a link (see "Requirements and Uncertainties"); any change to deduplication; an RSS `<link>` that holds only spaces, which `feed-rs` turns into the address of the feed (user, 2026-12-29: rare and malformed, left as it is); the control characters repeated in command-line errors, fixed separately because no spec changes.
- **Constraints**: no schema change, no new dependency, no second parse of the document.
- **Acceptance criteria**: `metro open` opens an item that only has a permalink guid; an item with a guid such as `post-1` still has no link; an item with a link keeps it; an item with a comments address never opens its comments.

## Requirements and Uncertainties

- **Confirmed** (user): RSS entries that only have a permalink guid get a link, now rather than after M3.
- **Confirmed** (user, 2026-12-29): a guid that is a web address is used even when the feed says `isPermaLink="false"`, to keep the rule simple. The parser does not report the attribute, and reading it would take a second pass over every RSS document. Such an item has no link today, so the worst case is a page that does not exist.
- **Confirmed** (user, 2026-12-29): entries already stored without a link are not repaired. A refresh never updates a stored entry; they leave with the 30-day window, or the feed can be removed and added again.
- **Confirmed** (user, 2026-12-29): a comments address is never an entry's link. An item that has nothing else gets no link.
- **Observed**: `feed-rs` 3.1.0 lists `<comments>` and `wfw:commentRss` among the links of an item, marked only by their target. Metro took the first of them for the link of the item, even before its real `<link>`.
- **Observed**: `feed-rs` 3.1.0 copies the text of `<guid>` into the entry's ID and drops `isPermaLink`. When it makes up a missing ID, the result is a hash or a UUID, never a URL.
- **Deduction**: only a guid that is an absolute `http(s)` URL can be a link, since no other form can be opened.

No question is open.

**Readiness**: finalized.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `feed-fetching`: "Entry field normalization" gains the guid as the last source of an RSS entry's url; the new "Comments are not an entry's link" excludes the comments addresses.

## Impact

- **Code**: `fetched_entry`, the choice of a link and the module docs in `crates/metro-core/src/parse.rs`. No change in `metro-cli`, in the schema or in the dependencies.
- **Breaking changes**: none. More entries have a `url` in the output of `metro view` and `metro list unread`; an item that only has a comments address no longer has one.
- **Regression risk**: the refresh skips an entry whose URL the feed already stored. An item whose guid is the link of another item of the same feed is now skipped as a duplicate, which is the existing rule applied to a link that was unknown before.
