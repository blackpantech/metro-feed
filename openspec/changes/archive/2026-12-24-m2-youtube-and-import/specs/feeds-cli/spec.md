# Spec Delta

## ADDED Requirements

### Requirement: `import` command
The system SHALL expose `metro import <file> [--format auto|opml|newpipe|takeout] [--folder <name>] [--dry-run]` to import feed subscriptions from a local file (see subscription-import). `--format` SHALL default to `auto`. `--folder` SHALL put every item into that feed folder, creating it when missing. Every new feed SHALL be fetched (with the default refresh concurrency), so its kind, title and entries are stored at once; duplicates SHALL not be requested.

#### Scenario: Import an OPML file
- **WHEN** `metro import subs.opml` is run with a new OPML file whose feeds are all reachable
- **THEN** its feeds are fetched and created with their entries, its folders are created, the summary is printed, and the command exits with code 0

#### Scenario: Re-import is idempotent
- **WHEN** the same `metro import subs.opml` is run again
- **THEN** no request is made, the summary reports 0 added and every item skipped, and the command exits with code 0

#### Scenario: Dry run
- **WHEN** `metro import subs.opml --dry-run` is run
- **THEN** the new feeds are fetched, the same summary as a real import is printed, and a following `metro feeds list` shows no new feed

#### Scenario: File with a failed item
- **WHEN** `metro import <file>` is run on a file with one invalid item, or one unreachable feed, among valid ones
- **THEN** the valid items are imported, the failed one is reported with its reason, and the command exits with code 5, also with `--dry-run`

#### Scenario: Missing or unreadable file
- **WHEN** `metro import missing.opml` is run for a file that does not exist
- **THEN** the command exits with code 3, and with code 1 for a file that exists but cannot be read

#### Scenario: Import path that is not Unicode
- **WHEN** `metro import <file>` is run on Linux with a path whose bytes are not valid UTF-8
- **THEN** the file is read and imported like any other

#### Scenario: Undetectable or unsupported format
- **WHEN** `metro import page.html` is run on content that matches no format, or `metro import <file> --format pocket` is run
- **THEN** the command exits with code 2, with a hint to pass `--format` for undetectable content or saying the format is not supported yet

#### Scenario: Blank folder override
- **WHEN** `metro import <file> --folder " "` is run
- **THEN** the command exits with code 2 and no request is made

#### Scenario: Folder override naming a saved folder
- **WHEN** `metro import <file> --folder Reading` is run and `Reading` exists only as a saved folder
- **THEN** the items go into a `Reading` feed folder, created for them

### Requirement: Import report output
Without `--json`, `import` SHALL print one row per skipped item (`skipped  url  existing feed id  folder`) and per failed item (`failed  location  url  reason`), then a summary line `N added, N skipped, N failed` with the number of new entries. When feeds were added without any entry, a note after the summary SHALL give their number and say that they have no entry from the retention window (30 days). With `--json`, it SHALL print one report object and no note.

#### Scenario: Summary
- **WHEN** `metro import <file>` adds 3 feeds and skips 1
- **THEN** one `skipped` row is printed, then the summary `3 added, 1 skipped, 0 failed` with the new entry count

#### Scenario: Missing values are shown as a dash
- **WHEN** a failed item has no known location or no URL, or a dry run skips an item repeating an earlier new item of the file, whose feed does not exist
- **THEN** `-` is printed in place of the location, URL or feed id

#### Scenario: Added feeds without recent entries
- **WHEN** `metro import <file>` adds 3 feeds, 2 of which only offer entries older than 30 days
- **THEN** a note after the summary says that 2 added feeds have no entry from the last 30 days, and the exit code is unchanged

#### Scenario: No note when every added feed has entries
- **WHEN** `metro import <file>` adds no feed, or every added feed has at least one new entry
- **THEN** nothing is printed after the summary

#### Scenario: Import report as JSON
- **WHEN** `metro import <file> --json` is run
- **THEN** one JSON object is printed with `added`, `skipped` and `failed` arrays, the added items carrying the new feed's prefixed `id`, kind, folder and `new_entries`, the skipped items the existing feed's prefixed `id` and folder, the failed items their reason; with `--dry-run`, the ids of new feeds are those the import would give them

### Requirement: Import progress on stderr
The `import` command SHALL draw a single progress line (`Fetching feeds: <done>/<total>`, rewritten in place) on stderr only when stderr is a terminal and `--json` is not set. stdout SHALL carry only the report. A failure to draw progress SHALL NOT fail the import.

#### Scenario: No progress when piped or in JSON mode
- **WHEN** `metro import <file> 2>log` or `metro import <file> --json` is run
- **THEN** no progress line is written

### Requirement: `export` command
The system SHALL expose `metro export [feeds] [--format opml] [-o <file>]` to export every feed and its folder as OPML (see subscription-export). Without `-o` the document SHALL be written to stdout, unchanged by `--json`. With `-o`, the file SHALL be written atomically (a failed export never truncates an existing file) and a status line SHALL report the feed and folder counts and the path, as one JSON object with `--json`. The `saved` and `all` scopes and `--format json` SHALL be usage errors.

#### Scenario: Export to stdout
- **WHEN** `metro export` is run
- **THEN** a valid OPML document is printed on stdout and the command exits with code 0

#### Scenario: Export to a file
- **WHEN** `metro export -o out.opml` is run
- **THEN** `out.opml` holds the same document and a status line reports the feed and folder counts and the path

#### Scenario: Missing target directory
- **WHEN** `metro export -o missing/out.opml` is run and `missing/` does not exist
- **THEN** the command exits with code 1 and no file is created

#### Scenario: Existing file
- **WHEN** `metro export -o out.opml` is run and `out.opml` is an existing writable file
- **THEN** it is replaced without confirmation

#### Scenario: Target that cannot be replaced
- **WHEN** the `-o` target is a directory, a read-only file or not a regular file
- **THEN** the command exits with code 1, the target is left intact and no other file is left behind

#### Scenario: Target is the database in use
- **WHEN** the `-o` target is the database Metro is using, directly or through a symbolic link, or an existing file that cannot be told apart from it
- **THEN** the command exits with code 1 and the database is left intact

#### Scenario: Export path that is not Unicode
- **WHEN** `metro export -o <file>` is run on Linux with a path whose bytes are not valid UTF-8
- **THEN** the file is written there, and the status line and the JSON object show U+FFFD in place of the invalid bytes

#### Scenario: Scope not available yet
- **WHEN** `metro export saved` or `metro export --format json` is run
- **THEN** the command exits with code 2

#### Scenario: Export then import into another database
- **WHEN** `metro export -o subs.opml` is run, then `metro --db other.db import subs.opml`
- **THEN** the second database holds the same feeds in the same folders

## MODIFIED Requirements

### Requirement: `feeds add` command
The system SHALL expose `metro feeds add <url|@handle|UC-id> [--folder <name>] [--title <t>] [--dry-run]` to subscribe through `subscribe_url` to a feed URL, a blog homepage (autodiscovery) or a YouTube channel (URL, `@handle` or `UC…` id). The feed SHALL be fetched at add time so its real kind, title and entries are stored at once; one that cannot be fetched or parsed SHALL be rejected, writing nothing. `--folder` SHALL be resolved in the feed folder namespace before any network access.

#### Scenario: Add a feed by URL
- **WHEN** `metro feeds add https://example.com/feed.xml` is run
- **THEN** the feed is added to the `Unsorted` folder and a status line reports its ID, title, kind, new entry count, and folder

#### Scenario: Add with folder specification
- **WHEN** `metro feeds add https://example.com/feed.xml --folder Tech` is run
- **THEN** the feed is added to the "Tech" folder

#### Scenario: Add with unknown folder fails before fetching
- **WHEN** `metro feeds add https://example.com/feed.xml --folder Missing` is run
- **THEN** the command exits with code 3 and no request is made

#### Scenario: Add with autodiscovery
- **WHEN** `metro feeds add https://blog.example.com` is run
- **THEN** autodiscovery finds the feed URL and adds it

#### Scenario: Homepage without feed is not found
- **WHEN** `metro feeds add https://example.com` is run on a page that advertises no feed
- **THEN** nothing is saved and the command exits with code 3

#### Scenario: Real metadata stored at add time
- **WHEN** `metro feeds add https://example.com/atom.xml` is run for a reachable Atom feed
- **THEN** the feed is stored with kind `atom` and the feed's own title, and its entries are available without a refresh

#### Scenario: Unreachable or invalid feed is rejected
- **WHEN** `metro feeds add <url>` is run and the feed fetch fails
- **THEN** no feed is saved and the command exits with code 4 for network errors or 1 for parse errors

#### Scenario: Invalid URL or blank title is a usage error
- **WHEN** `metro feeds add ftp://example.com` or `metro feeds add <url> --title " "` is run
- **THEN** the command exits with code 2 and no request is made

#### Scenario: Add duplicate feed reports existing
- **WHEN** `metro feeds add https://example.com/feed.xml` is run for an already-subscribed feed
- **THEN** the existing feed and its folder are reported, nothing changes, and the command exits with code 0

#### Scenario: Dry-run shows without saving
- **WHEN** `metro feeds add https://example.com/feed.xml --dry-run` is run
- **THEN** the feed is fetched and the detected metadata and target folder are shown, but no changes are made to the database

#### Scenario: Add result as JSON
- **WHEN** `metro feeds add <url> --json` is run
- **THEN** one JSON object is printed whose `status` is `subscribed` (with the stored feed and `new_entries`), `duplicate` (with the existing feed), or `dry_run` (with the detected metadata and `folder_name`)

#### Scenario: Add a YouTube channel by id
- **WHEN** `metro feeds add UC…` is run for a new channel
- **THEN** the canonical channel feed is added with kind `youtube`, the status line shows it and its folder, and the command exits with code 0

#### Scenario: Add a YouTube handle in dry-run JSON mode
- **WHEN** `metro feeds add @handle --dry-run --json` is run
- **THEN** one `dry_run` object with `"kind":"youtube"` is printed and nothing is written

#### Scenario: YouTube video link is a usage error
- **WHEN** `metro feeds add https://youtu.be/xyz` is run
- **THEN** the command exits with code 2 with a hint naming the accepted channel forms

#### Scenario: Unresolvable handle or network failure
- **WHEN** `metro feeds add @unknown` is run and the handle does not resolve
- **THEN** the command exits with code 3 and stderr suggests passing the channel's `UC…` id, and with code 4 when the network fails

### Requirement: `feeds add` detects feeds by content
For input that is not a YouTube channel, `metro feeds add <url>` SHALL request the URL once and parse its body as a feed whatever its `Content-Type`; for a direct feed that first response SHALL be the add-time fetch, so no second request is made.

#### Scenario: Feed served with a non-feed Content-Type is added
- **WHEN** `metro feeds add <url>` is run for a URL serving a valid RSS document as `text/html` or `text/plain`
- **THEN** the feed is subscribed with exactly one request and the command exits with code 0

### Requirement: `feeds info` command
The system SHALL expose `metro feeds info <f-id>` to display feed metadata as labelled fields: ID, title, URL, site, kind, folder, YouTube channel id (only for YouTube channel feeds), last fetch (RFC 3339 UTC, or `never`), error (or `none`), last error time (RFC 3339 UTC, or `never`), and entry count. With `--json`, timestamps SHALL be Unix seconds or `null`, and `channel_id` SHALL be the `UC…` id or `null`.

#### Scenario: Show feed info
- **WHEN** `metro feeds info f12` is run
- **THEN** the feed's URL, last fetch time, error state, last error time, and entry count are displayed

#### Scenario: Last error time of a failed feed
- **WHEN** `metro feeds info f12 --json` is run for a feed whose last fetch failed
- **THEN** the object's `error_state` holds the error message and `last_error_at` the failure time in Unix seconds

#### Scenario: Channel id of a YouTube feed
- **WHEN** `metro feeds info f12 --json` is run for a YouTube channel feed, and for a regular feed
- **THEN** the first object's `channel_id` is the channel's `UC…` id and the second's is `null`

#### Scenario: Info of unknown feed fails
- **WHEN** `metro feeds info f99` is run and f99 does not exist
- **THEN** the command exits with code 3
