# Design

## Context

See `proposal.md` for the motivation.

| Topic | Where | Today | Consequence |
|---|---|---|---|
| Link of an entry | `parse.rs::fetched_entry` | The alternate link, else the first link | The fallback goes here, so every caller gets it |
| Kind of the document | `parse.rs::feed_kind` | `FeedKind::Rss` for the three RSS versions of `feed-rs` | `fetched_entry` must be told the kind; it only receives the entry |
| Comments | `feed-rs` 3.1.0, `parser/rss/rss2/mod.rs` | `<comments>` and `wfw:commentRss` are links without `rel`, whose `Link::target` is `Comments` or `CommentsFeed` | They pass for the link of the item, and must be left out |
| Guid | `feed-rs` 3.1.0, `parser/rss/rss2/mod.rs` | The text of `<guid>`, without `isPermaLink` | The attribute cannot be honoured without another parser |
| Web address check | `url.rs::parse_http_url` | Trims, parses, refuses other schemes | Reused as it is; its error is dropped |
| Deduplication | `feed_sync/dedup.rs`, `feed_sync/writer.rs` | By guid, then by URL within the feed | Unchanged; the guid stays the key |

## Goals / Non-Goals

**Goals:** one rule, in the parser, applied before anything is stored.

**Non-Goals:** reading `isPermaLink`; repairing stored entries; giving Atom or JSON Feed entries a link from their ID.

## Decisions

### D1: The fallback is in the parser

`fetched_entry` receives the feed's kind. When the entry has no link and the kind is `FeedKind::Rss`, the guid goes through `url::parse_http_url`, and the parsed URL becomes the link, written as `feed-rs` writes the links it reads.

**Alternative**: a fallback in `Entry::link`, when a link is opened. It would also cover the stored entries, but it would not know the kind of the feed, and `view`, `list unread` and the URL deduplication would still see no link.

### D2: `isPermaLink="false"` is not honoured

`feed-rs` drops the attribute. A guid that is a web address is therefore used whatever it says. The item had no link anyway, and a wrong address ends in a failed page.

**Alternative**: a second pass with an XML reader, for every RSS document, matched with the entries by position. This is too much for a rare case.

### D3: RSS only

An Atom `id` is an identifier that often looks like a URL without being a page, and a JSON Feed has its own `url` field. RSS is the only format that says its identifier is a link.

### D4: Links to comments are left out first

A link whose `target` is `LinkTarget::Comments` or `LinkTarget::CommentsFeed` is ignored before a link is chosen, so neither the choice nor the guid fallback sees it. This holds for every format: `feed-rs` reads `wfw:commentRss` in Atom entries too.

**Alternative**: keeping the comments as the last source. Something would open, but `metro read` would show the comments as the article.

## Detailed Changes

| File | Action | Component | Change | Justification | Risks |
|---|---|---|---|---|---|
| `crates/metro-core/src/parse.rs` | Modify | `fetched_entry`, `parse_feed`, choice of the link, module docs, docs of `FetchedEntry::url` | Guid as the last source of an RSS link; no comments address | D1, D2, D3, D4 | A guid that is not a page |

## Test Strategy

| Scenario | Component | Type | Input | Expected | Location |
|---|---|---|---|---|---|
| Guid used as the link | `parse` | Unit | Item with a guid URL, with and without `isPermaLink="true"` | `url` is the guid | `parse.rs` |
| Guid marked as not a permalink | `parse` | Unit | `isPermaLink="false"` on a URL | `url` is the guid | `parse.rs` |
| Link wins | `parse` | Unit | Item with both | `url` is the link | `parse.rs` |
| Guid that is no web address | `parse` | Unit | `post-1`, `tag:`, `file:`, a relative path, no guid | No `url` | `parse.rs` |
| Comments before the link, comments and a guid, only comments | `parse` | Unit | `<comments>` and `wfw:commentRss` | The link; the guid; no `url` | `parse.rs` |
| Atom and JSON Feed | `parse` | Unit | ID that is a URL, no link | No `url` | `parse.rs` |

Persistence, migrations and performance do not apply: no stored form changes, and the check runs once for each entry without a link.

## Risks / Trade-offs

- [A guid with `isPermaLink="false"` leads to a page that does not exist] → The item had no link before; `metro read` falls back to the feed's text.
- [An RSS `<link>` that holds only spaces becomes the address of the feed, and the guid is not used] → Accepted: rare, malformed, and not new.
- [Entries already stored stay without a link] → They leave with the 30-day window.

## Summary

- **Approach**: comments left out, then one fallback in `fetched_entry`, for RSS only.
- **Constraints**: the guid stays the deduplication key; no error for an unusable guid; no new dependency.
- **References**: `specs/feed-fetching/spec.md`, `tasks.md`.
- **Remaining assumptions**: none; the user confirmed D2 and the entries left as they are.
