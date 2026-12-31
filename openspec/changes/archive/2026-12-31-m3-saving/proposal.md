# Proposal: M3 part 2, saving links and keeping copies

## Why

Feed entries disappear after 30 days, and links found elsewhere have no place in Metro at all. This change delivers the read-it-later half of milestone M3 (product spec §10): a queue of saved articles and videos, sorted into folders, that can optionally be kept for offline reading. It also keeps a copy of the feed entries that were read, so that reading one again needs no network.

## What Changes

- **`metro save <url|e-id>`**: saves a link to the `Saved` folder or to `--folder`. By default only the link and its title are kept. `--title` sets the title, and `--no-fetch` makes no request.
- **Opt-in caching with `--cache`**: also stores the text of the article for offline reading. The copy is kept while the item is unread, for 90 days from the first reading, and for good when the item is archived. Videos and Wikipedia articles, which open in the browser, have no copy.
- **Read entries are cached**: `metro read <e-id>` keeps a copy of the article, with no flag. Reading the entry again uses the copy, even offline, and `--refresh` replaces it. The copy is deleted with its entry. Refreshing feeds never downloads an article.
- **Duplicates**: saving a known link creates nothing. It reports where the item is, moves it when `--folder` is given, renames it when `--title` is given, and adds a copy when `--cache` is given.
- **Triage**: `metro list saved|archived`, `metro move`, `metro archive`, `metro unarchive` and `metro rm`.
- **`read`, `open` and `mark` accept saved items**. `read` uses the copy when there is one and shows its date; `read --refresh` replaces it.
- **`Saved`**, the default saved folder: created on first use, neither renamable nor deletable. A saved folder that holds items cannot be deleted.
- **Migration v002** adds the tables of saved items, of their copies, and of the copies of entries. Databases of version 0.2.0 upgrade by themselves.
- **Schema rule**: a migration is frozen as soon as a published release contains it. This replaces the plan to edit v001 in place until M4.
- **Not breaking**: existing commands and data keep working.

## Capabilities

### New Capabilities

- `saved-items`: saving links and entries, duplicate detection, titles, folders, archiving, removal and listing of the reading queue.
- `content-cache`: the offline copies of articles, on request for saved items and automatic for entries that are read: when they are stored, used, replaced, and removed.

### Modified Capabilities

- `database-migrations`: the freeze rule, the v002 tables, and safe concurrent upgrades.
- `folder-management`: the protected default folder `Saved`, and refusing to delete a folder that holds saved items.
- `data-models`: the saved item.
- `article-reading`: a copy comes before the page, and before the feed's text.
- `feeds-cli`: new `save`, `move`, `archive`, `unarchive` and `rm` commands, saved items in `list`, `read`, `open` and `mark`, `read --refresh`, and `Saved` in `folders`.

## Ticket Analysis

`ticket.md` is absent from the change. This proposal is built from the product spec (`docs/metro-feed-mvp-spec.md` §3, §5, §6, §7, §10), the main specs, the repository, and the exploration held with the user on 2026-12-26.

**Business objective**: "Pocket in the terminal": keep what is worth reading or watching later, in one place with the feeds.

**Scope**:
- In scope: the commands above, the v002 migration, the copies and their expiry, YouTube duplicate detection and titles, and the matching documentation.
- Out of scope: downloading articles when feeds are refreshed (rejected by the user); search, Pocket and JSON import and export, the `metro prune` command, and config keys such as the cache duration or caching by default (M4); exposing tags; playing videos; video sites other than YouTube; `feeds remove --keep-entries` (M3.5).

**Constraints**: builds on `m3-reading`, implemented and archived on 2026-12-30; v001 is not edited; network access only in `http/`; no lock held during a request; no Google API key; tests never reach the network or launch a browser; CI covers Linux, macOS and Windows.

**Acceptance criteria summary**:
- The M3 exit criterion, adapted to opt-in caching: save with `--cache`, read offline, archive, and survive a prune.
- An entry that was read can be read again offline until it is pruned, and a refresh of feeds requests no article.
- `metro save` keeps the link even when the page cannot be fetched.
- `youtu.be/ID`, `watch?v=ID` and `shorts/ID` are one saved item.
- An unread copy never expires; a read one goes 90 days after it became read, however often it is read again; an archived one stays.
- A database created by 0.2.0 upgrades on first use and keeps its feeds and entries.

## Requirements and Uncertainties

**Confirmed requirements** (decided by the user on 2026-12-26 and 2026-12-27):
- The new tables are added by a v002 migration.
- Caching is opt-in (`--cache`) for saved items. By default only the link is saved.
- A feed entry is cached when it is read, automatically, and never when feeds are refreshed. `open`, videos, `--raw` and the feed's own text create no copy.
- The copy of an entry lives as long as the entry (the 30-day window). It has no clock of its own.
- `metro save <e-id> --cache` reuses the entry's copy when there is one.
- The 90 days start once the article is read. Reading or opening it again does not restart them. Marking it unread stops them until the next reading, which starts a full period, and unarchiving a read item starts a full period.
- Archiving never makes a request.
- When the page cannot be fetched, the link is saved anyway: exit code 0 with a note for a plain save, 5 with `--cache`.
- `list saved` and `list archived` show everything unless `--limit` is given.
- The folder of `save --folder` must exist.
- A copy added to an item that is already read gets a full 90 days.
- `read --refresh` replaces the text without restarting the 90 days, since it is a reading.
- `metro save <e-id> --cache` is how the article of a feed entry is kept after the entry is pruned.
- Decided on 2026-12-30: a Wikipedia link is saved as an `article` with its title, never has a copy, and opens in the browser when read, like a video. A copy keeps the title and the author of its page. A page without an article still gives its title. A saved item is shown under its own title, without a feed or a date of publication. `read --raw --refresh` is a usage error.
- Decided on 2026-12-31: a video that oEmbed refuses because it forbids embedding gets its title from its watch page, with a second request. Any other failure leaves the URL as the title, with the reason. The other pages of YouTube (playlists, channels) are requested with the consent cookie, and the consent page never gives a title. Saving a known link with `--title` renames the item.
- YouTube is the only video site in M3, recognized by URL and never by a flag, and others can be added in minor releases.

**Confirmed by the product spec**: duplicate rules and URL normalization (§6), `Saved` (§3 decision 6), one folder per item, independent read state of an item and its entry (§3 decision 4), permanent copies of archived items.

**Deductions** (from the repository):
- 0.2.0 is published on crates.io and its databases are at `user_version = 1`. The runner skips v001 for them (`db/migrations/mod.rs`), so an edit of v001 would never reach them.
- The runner reads the version before it opens its transaction, so two processes can start the same migration. This matters now that existing databases, possibly refreshed by cron, are upgraded.
- `delete_folder` only counts feeds, and the default folder is a single constant (`store/folders.rs`).
- SQLite reuses the ID of a deleted newest row unless the table uses `AUTOINCREMENT`.

**Provisional assumptions**: none.

**Missing information**:
- None about the source of video titles: YouTube's oEmbed endpoint gives them without a key, checked with live requests on 2026-12-31 (`design.md`, D5). It refuses videos that forbid embedding, whose watch page gives the title.

**Contradictions to flag**:
- Product spec decision 5 is replaced for saved items ("cached at save time" becomes opt-in) and holds for entries that are read, but not for `open`. Decision 12 (v001 editable until M4) and the `database-migrations` spec are replaced by the user's decisions. `--no-fetch` keeps its meaning.
- M3.5's `feeds remove --keep-entries` was planned as an edit of v001. If it needs a schema change, it now goes into v002 while M3 is unreleased, or into a v003.
- On 2026-12-24 the user chose to keep v001 editable; the decision of 2026-12-26 replaces it, 0.2.0 having been published.

## Questions

**Blocking**: none.

**Important**: none left. The user answered them on 2026-12-26, and the answers are listed under "Confirmed requirements".

**Optional**: none.

**Readiness**: ready. The source of video titles is checked, and the behaviour is settled.

## Impact

- **Core (`crates/metro-core`)**: `v002__saved_items.sql` and the migration runner; new `store/saved.rs`, `store/content.rs` and `saving/` (the save flow); `models/saved_item.rs`; `video/` and `youtube/` (video IDs and canonical URLs); `reader/` (the title of a page without an article); `http/video_title.rs`; `reading/` extended to saved items; `store/folders.rs`; the refresh pipeline (expiry of copies).
- **CLI (`crates/metro-cli`)**: new `saving/` folder; `list.rs`, `reading/`, `folders.rs`, `folder_flag.rs`, `lib.rs`.
- **Dependencies**: none beyond those of `m3-reading`.
- **Data**: databases upgrade to `user_version = 2` on first use. Version 0.2.0 can still open them.
- **Main regression risks**: the first upgrade of databases in use; the folder rules shared with feeds; the refresh pipeline, which gains a step.
