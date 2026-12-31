# metro-feed

🚇 A local-first RSS aggregator &amp; read-it-later queue for YouTube and blogs, straight from your terminal.

`metro-feed` (command: `metro`) is a terminal-native app that unifies the two things you do with online content: **following** what publishes regularly — YouTube channels, blogs, podcasts — and **saving** articles and videos you want to read or watch later. One place, one local database, no cloud required.

## Why

Your subscriptions live in YouTube's addictive algorithm feed, your saved articles live in a cloud bookmark service, and the blogs you follow live in an RSS reader you never open. `metro-feed` puts them back together where you actually work: your terminal.

## Design principles

| Principle        | Meaning                                                                                  |
| ---------------- | ---------------------------------------------------------------------------------------- |
| **Light**        | Small binary, tiny dependency tree, minimal resource usage                               |
| **Blazing fast** | Instant startup, non-blocking refreshes, snappy scrolling                                |
| **Compatible**   | No system libraries (bundled SQLite), single binary, Linux/macOS/Windows                 |
| **Local-first**  | Your data stays on your disk, exportable at any time — sync stays optional and pluggable |

## What it will do

- **Follow** — subscribe to RSS/Atom/JSON feeds; paste a YouTube channel URL or `@handle` and it is resolved to the official channel feed automatically
- **Import** — OPML, NewPipe subscriptions, YouTube Takeout, Pocket exports
- **Save** — push any link (or any feed entry) to a read-it-later queue, from the TUI or from the shell with `metro save <url>`
- **Organize** — folders/collections, unread/read states, archive, full-text search with filters
- **Read** — articles render in an in-app reader mode (plain text, images replaced by their description); videos open in your default browser
- **Own your data** — everything exportable (OPML/JSON), retention and feed time window configurable

## Two frontends, one core

`metro-feed` ships in two stages over the same core library:

1. **A fully functional CLI** — every feature (feeds, saving, triage, reading) usable from the shell, scriptable, cron-friendly, great over SSH.
2. **A snappy TUI** — vim-style and arrow-key navigation, panes with folders/feeds/items, in-app reader — built on the proven core, with zero duplicated logic.

## Usage

### Available now (M1)

```sh
# Feeds
metro feeds add https://example.com/feed.xml              # follow a feed (RSS, Atom or JSON Feed)
metro feeds add https://example.com --folder tech         # blog homepage: feed found by autodiscovery
metro feeds add https://example.com/feed.xml --dry-run    # fetch and preview without saving
metro feeds list                                          # grouped by folder (flat with --folder)
metro feeds info f12                                      # URL, last fetch, error state, entry count
metro feeds rename f12 "My favourite blog"
metro feeds move f12 f13 --folder reading
metro feeds remove f12                                    # unsubscribes and deletes its entries

# Folders (feed folders by default, --kind saved for saved-item folders)
metro folders list
metro folders add tech
metro folders rename tech dev
metro folders remove dev                                  # refuses non-empty folders, Unsorted and Saved

# Refresh and list
metro refresh                                             # every feed, in parallel (cron-friendly)
metro refresh f12 f13 --jobs 4                            # only some feeds, 4 workers
metro refresh --folder tech                               # only one folder
metro view f12                                            # every entry, newest first
metro view f12 --unread --limit 50                        # only the 50 newest unread entries

# Scripting
metro --json feeds list | jq -r .id                       # NDJSON output; IDs are reusable as arguments
metro --db /tmp/test.db feeds list                        # use another database file
```

### Available now (M2)

```sh
# YouTube channels, followed through their official feed
metro feeds add "@ThePrimeTimeagen"                       # by handle (PowerShell needs the quotes)
metro feeds add https://www.youtube.com/@ThePrimeTimeagen # by channel URL
metro feeds add UCxxxxxxxxxxxxxxxxxxxxxx                  # by channel ID (also when a handle cannot be resolved)

# Move your subscriptions in
metro import subscriptions.opml                           # from another reader, with its folders
metro import newpipe.json                                 # from NewPipe
metro import subscriptions.csv --folder youtube           # from Google Takeout, into one folder
metro import subscriptions.opml --dry-run                 # fetch and print the report without saving

# ... and out
metro export -o subscriptions.opml                        # OPML, readable by other readers and by metro import
metro export > subscriptions.opml                         # same, but not in Windows PowerShell (see below)
```

Prefer `-o`: it replaces the file only once the export is complete. In Windows PowerShell 5.1, `>` saves the file as UTF-16, which `metro import` refuses.

An import recognizes the format by the content of the file (or takes `--format opml|newpipe|takeout`) and fetches every new feed, so recent entries are there at once. The titles of the file are kept. Feeds you already follow are skipped. Feeds that cannot be fetched are reported and not added: run the same import again to retry them.

### Available now (M3)

```sh
# Read
metro list unread                                         # unread entries of every feed, newest first
metro list unread --folder tech --sort title --limit 20   # the 20 newest of a folder, by title
metro read e4031                                          # the article as text, with its links
metro read e4031 --raw                                    # the whole page, when the article is not the right part
metro read e4031 --width 60 --no-mark                     # 60 columns wide, and the entry stays unread
metro read e4031 --refresh                                # download the page again, and replace the copy
metro open e4031                                          # in your default browser
metro open f12                                            # the site of a feed

# Read or unread
metro mark read e4031 e4032                               # by ID
metro mark unread --feed f12                              # a whole feed
metro mark read --folder tech                             # a whole folder
metro mark read --all                                     # every feed entry, but no saved item

# Save a link to read or watch it later
metro save https://example.com/article                    # the link and its title, in the folder Saved
metro save https://example.com/article --cache            # with a copy of the article, to read it offline
metro save e4031 --cache                                  # the link of a feed entry, with its article
metro folders add later --kind saved                      # a folder for saved items
metro save https://youtu.be/jNQXAC9IVRw --folder later    # a video, in this folder
metro save https://example.com/article --title "To read"  # already saved: renames it

# Sort what you saved
metro list                                                # the saved items, last saved first
metro list saved --folder later --sort title              # one folder, by title
metro read s88                                            # `read`, `open` and `mark` take saved items too
metro mark unread --folder later --kind saved             # --kind when a feed folder has the same name
metro move s88 s89 --folder later
metro archive s88                                         # out of the list, and its copy is kept for good
metro list archived
metro unarchive s88
metro rm s88                                              # removes the item and its copy
```

`metro read` and `metro open` mark the entry or the saved item read, unless you add `--no-mark`. When the page of an entry is unavailable or holds no article, and the entry has no copy, `metro read` shows the text of the feed, if there is one, and says why. With `--raw`, it never does: the command fails instead. YouTube and Wikipedia links open in your browser instead.

**Offline copies.** Reading a feed entry keeps a copy of its article, so reading it again needs no network. When `--refresh` fails, the old copy is shown, with the reason. The copy of an entry is removed with it, after 30 days or with its feed. A saved item only has a copy if you ask for one with `--cache`: it is kept while the item is unread, for 90 days once it is read, and for good while it is archived. Only the copy expires, never the item. To keep the article of a feed entry, save it with `--cache`. YouTube and Wikipedia links never have a copy.

Saving a link twice creates nothing: `metro save` tells you where the item is, moves it with `--folder`, renames it with `--title`, and adds a copy with `--cache`. When the page is unavailable, the link is saved all the same.

IDs carry a type prefix (`fo3` folder, `f12` feed, `e4031` entry, `s88` saved item), so a folder ID is never mistaken for a feed ID. Exit codes are stable for scripts: `0` ok, `1` error, `2` usage, `3` not found, `4` network, `5` partial success (e.g. some feeds failed to refresh or to import, or a link was saved without the copy you asked for).

### Upgrading from 0.2.0

The first command you run with 0.3.0 upgrades your database, and keeps your feeds, folders and entries. This was tested on a database made by 0.2.0 with 10,000 entries, but not on one in daily use. To be safe, copy the folder of the database first, while no `metro` command is running:

| System  | Folder                                |
| ------- | ------------------------------------- |
| Linux   | `~/.local/share/metro`                |
| macOS   | `~/Library/Application Support/metro` |
| Windows | `%APPDATA%\metro`                     |

If the upgrade fails, the command says so and the database stays as it was. In the worst case, or to go back to 0.2.0, replace the whole folder with your copy: only what you did since the copy is lost. Without a copy, `metro export -o subscriptions.opml` saves your subscriptions, if the database still opens.

### Coming next

```sh
metro search "rust async"
metro                                                # the TUI (later milestone)
```

## Roadmap

| Milestone                    | Content                                                                                |
| ---------------------------- | -------------------------------------------------------------------------------------- |
| M0 — Foundations             | Workspace structure, DB layer, config, CLI framework, CI                               |
| M1 — Feeds core              | Folders, feed management, autodiscovery, parallel refresh, pruning, `view`             |
| M2 — YouTube & import/export | Channel resolution, OPML import/export, NewPipe and Takeout import                     |
| M3 — Saving and reading      | `save`, saved folders, archive, triage, in-terminal reading, content cache, offline    |
| M3.5 — CLI completeness      | Remaining feed and folder options, tree view, permanent redirects, global flags        |
| M4 — Search and CLI 1.0      | Full-text search, Pocket import, full JSON export/import, completions, config commands |
| M5 — TUI shell               | Layout, navigation, background refresh, triage and folder management                   |
| M6 — TUI reader and search   | Reader pane, search UI, offline indicators, theming basics                             |
| M7 — Hardening and release   | Performance passes, large-database tests, fuzzing, packaging, v1.0                     |

Sync with other services (Linkding, Linkwarden, Inoreader...) is planned after v1.0.

## Status

✅ **M0 complete.** Workspace foundation, database layer, configuration system, and CI infrastructure.

✅ **M1 complete.** Feed subscriptions (RSS, Atom, JSON Feed, blog homepage autodiscovery), feed folders, parallel `refresh` with conditional GET and exponential backoff for failing feeds, 30-day entry pruning, and `view` — all usable from the CLI with `--json` output. Refreshing 50 feeds stays well under the 10 s budget, and a second refresh is nearly free thanks to `304 Not Modified`.

✅ **M2 complete.** YouTube channels by handle, URL or ID, `import` of OPML, NewPipe and Google Takeout subscription lists (idempotent, with `--dry-run` and a report of what was added, skipped and failed), and OPML `export`. A whole subscription list moves in one command.

✅ **M3 complete.** Reading: `read` prints an article in the terminal, `open` shows it in the browser, `mark` changes what is read, and `list unread` brings the unread entries of every feed together. Saving: `save` keeps links and feed entries in a queue sorted into folders, with `list`, `move`, `archive` and `rm`. Articles can be read again offline, from the copies of the entries you read and of the items you save with `--cache`.

**Next:** the remaining feed and folder options (M3.5), then full-text search (M4).
