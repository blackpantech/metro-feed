# Feeds CLI Specification

## Purpose

Exposes folder and feed management operations through CLI commands with structured output, folder filtering, and proper exit codes.

## Requirements

### Requirement: Global data and output flags
The system SHALL accept the global flags `--json` (machine-readable output) and `--db <path>` (database file to use instead of the default `metro.db` in the platform data directory) on every command. The database SHALL be opened (and migrated) only by commands that need it, so `--help`, `--version`, and usage errors never create files. On Unix, `--db` SHALL accept a path that is not valid Unicode.

#### Scenario: Database override
- **WHEN** `metro --db /tmp/test.db folders list` is run
- **THEN** the command reads `/tmp/test.db` instead of the default database

#### Scenario: Database path that is not Unicode
- **WHEN** `metro --db <path> folders list` is run on Linux with a path whose bytes are not valid UTF-8
- **THEN** the command reads the database at that path

#### Scenario: Help creates no database
- **WHEN** `metro feeds --help` is run
- **THEN** no database file is created

### Requirement: Errors and exit codes
Command failures SHALL be printed to stderr as `metro: <error>` and the process SHALL exit with the code of the error kind: 1 generic, 2 usage, 3 not found, 4 network, 5 partial success. Argument parsing errors (unknown flags, malformed IDs such as a bare `12` instead of `f12` or a folder ID `fo3` where a feed ID is expected, conflicting flags, text that is not valid Unicode) SHALL exit with code 2.

#### Scenario: Malformed feed ID is a usage error
- **WHEN** `metro feeds info 12` is run
- **THEN** the command exits with code 2 and hints at the `f<number>` form

#### Scenario: Folder ID is not a feed ID
- **WHEN** `metro feeds info fo3` is run
- **THEN** the command exits with code 2 and hints at the `f<number>` form

#### Scenario: Text argument that is not Unicode is a usage error
- **WHEN** `metro folders add <name>` is run on Unix with a name whose bytes are not valid UTF-8
- **THEN** the command exits with code 2 and creates nothing

### Requirement: `folders list` command
The system SHALL expose `metro folders list [--kind feeds|saved]` to list folders of one namespace sorted by name (case-insensitive). The `--kind` flag defaults to `feeds`. Text output SHALL show one folder name per line.

#### Scenario: List feed folders
- **WHEN** `metro folders list` is run
- **THEN** feed folders are listed

#### Scenario: List saved folders
- **WHEN** `metro folders list --kind saved` is run
- **THEN** saved folders are listed

### Requirement: `folders add` command
The system SHALL expose `metro folders add <name> [--kind feeds|saved]` to create a new folder. Unlike the idempotent core creation used for the default folder, this command SHALL fail when a folder of the same kind already uses the name (case-insensitive).

#### Scenario: Create a folder
- **WHEN** `metro folders add Tech --kind feeds` is run
- **THEN** a new feed folder named "Tech" is created

#### Scenario: Duplicate folder name fails
- **WHEN** `metro folders add tech --kind feeds` is run where "Tech" already exists
- **THEN** the command fails with exit code 1 and nothing is created

#### Scenario: Empty folder name is a usage error
- **WHEN** `metro folders add "  "` is run
- **THEN** the command fails with exit code 2

### Requirement: `folders rename` command
The system SHALL expose `metro folders rename <old-name> <new-name> [--kind feeds|saved]` to rename a folder, resolving `<old-name>` case-insensitively. The default folders, the `Unsorted` feed folder and the saved folder `Saved`, SHALL NOT be renamed.

#### Scenario: Rename a folder
- **WHEN** `metro folders rename Tech Technology --kind feeds` is run
- **THEN** the folder is renamed

#### Scenario: Rename unknown folder fails
- **WHEN** `metro folders rename Missing Other` is run
- **THEN** the command fails with exit code 3

#### Scenario: Rename to an existing name fails
- **WHEN** `metro folders rename Tech News` is run where "News" already exists
- **THEN** the command fails with exit code 1

#### Scenario: Renaming the default folder fails
- **WHEN** `metro folders rename Unsorted Other` is run
- **THEN** the command fails with exit code 1, an error naming `Unsorted` as the default folder, and the folder keeps its name

#### Scenario: Renaming the default saved folder fails
- **WHEN** `metro folders rename Saved Later --kind saved` is run
- **THEN** the command fails with exit code 1 and an error naming `Saved` as the default folder

### Requirement: `folders remove` command
The system SHALL expose `metro folders remove <name> [--kind feeds|saved]` to delete an empty folder. Non-empty folders and the default folders, the `Unsorted` feed folder and the saved folder `Saved`, SHALL be rejected.

#### Scenario: Remove empty folder succeeds
- **WHEN** `metro folders remove EmptyFolder --kind feeds` is run on an empty folder
- **THEN** the folder is deleted

#### Scenario: Remove non-empty folder fails
- **WHEN** `metro folders remove Tech --kind feeds` is run on a folder with feeds
- **THEN** the command fails with exit code 1 and an error indicating the folder is not empty

#### Scenario: Remove unknown folder fails
- **WHEN** `metro folders remove Missing` is run
- **THEN** the command fails with exit code 3

#### Scenario: Removing the default folder fails
- **WHEN** `metro folders remove Unsorted` is run, even when the folder is empty
- **THEN** the command fails with exit code 1, an error naming `Unsorted` as the default folder, and the folder still exists

#### Scenario: Remove a folder with saved items fails
- **WHEN** `metro folders remove Later --kind saved` is run on a folder with a saved or archived item
- **THEN** the command fails with exit code 1 and an error indicating the folder is not empty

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

### Requirement: `feeds list` command
The system SHALL expose `metro feeds list [--folder <name>]`. Without `--folder` it SHALL list every feed, one per line, ordered by folder then title with the folder name as the first column (`folder  id  title  url`). With `--folder` it SHALL list only that folder's feeds flat (`id  title  url`).

#### Scenario: List all feeds grouped
- **WHEN** `metro feeds list` is run
- **THEN** feeds are listed ordered by folder, each line starting with its folder name

#### Scenario: List feeds in a folder flat
- **WHEN** `metro feeds list --folder Tech` is run
- **THEN** feeds in the "Tech" folder are listed without a folder column

#### Scenario: List unknown folder fails
- **WHEN** `metro feeds list --folder Missing` is run
- **THEN** the command exits with code 3

### Requirement: `feeds remove` command
The system SHALL expose `metro feeds remove <f-id>...` to delete one or more feeds and their entries, all-or-nothing, reporting each removed feed with its deleted entry count.

#### Scenario: Remove a feed
- **WHEN** `metro feeds remove f12` is run
- **THEN** feed f12 and its entries are deleted

#### Scenario: Remove with an unknown ID changes nothing
- **WHEN** `metro feeds remove f12 f99` is run and f99 does not exist
- **THEN** the command exits with code 3 and f12 is not removed

### Requirement: `feeds move` command
The system SHALL expose `metro feeds move <f-id>... --folder <name>` to reassign one or more feeds to a feed folder, all-or-nothing.

#### Scenario: Move feed to folder
- **WHEN** `metro feeds move f12 --folder Tech` is run
- **THEN** feed f12 is moved to the "Tech" folder

#### Scenario: Move with an unknown ID or folder changes nothing
- **WHEN** `metro feeds move f12 f99 --folder Tech` is run and f99 does not exist, or "Tech" does not exist
- **THEN** the command exits with code 3 and no feed is moved

### Requirement: `feeds rename` command
The system SHALL expose `metro feeds rename <f-id> <title>` to update a feed's title.

#### Scenario: Rename a feed
- **WHEN** `metro feeds rename f12 "New Feed Title"` is run
- **THEN** the feed's title is updated

#### Scenario: Blank title is a usage error
- **WHEN** `metro feeds rename f12 " "` is run
- **THEN** the command exits with code 2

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

### Requirement: `refresh` command
The system SHALL expose `metro refresh [<f-id>...] [--folder <name>] [--jobs|-j <n>]` to fetch all feeds, the listed feeds, or one feed folder's feeds. Feed IDs and `--folder` are mutually exclusive. After printing its report, the command SHALL exit with 0 when no fetched feed failed (including when nothing was due), 5 when some fetched feeds failed and at least one succeeded, and 1 when every fetched feed failed.

#### Scenario: Refresh all feeds
- **WHEN** `metro refresh` is run
- **THEN** all subscribed feeds that are not in backoff are fetched in parallel

#### Scenario: Refresh specific feeds
- **WHEN** `metro refresh f12 f13` is run
- **THEN** only feeds f12 and f13 are refreshed

#### Scenario: Refresh a folder
- **WHEN** `metro refresh --folder Tech` is run
- **THEN** only feeds in the "Tech" folder are refreshed

#### Scenario: Refresh with job limit
- **WHEN** `metro refresh --jobs 4` is run
- **THEN** at most 4 concurrent fetch workers are used

#### Scenario: Invalid refresh arguments are usage errors
- **WHEN** `metro refresh --jobs 0` or `metro refresh f12 --folder Tech` is run
- **THEN** the command exits with code 2 and nothing is fetched

#### Scenario: Unknown target fails before fetching
- **WHEN** `metro refresh f99` or `metro refresh --folder Missing` is run for a target that does not exist
- **THEN** the command exits with code 3 and nothing is fetched

#### Scenario: Exit code on partial success
- **WHEN** `metro refresh` is run and some feeds fail while others succeed
- **THEN** the report is printed and the process exits with code 5

#### Scenario: Exit code when every feed fails
- **WHEN** `metro refresh` is run and every fetched feed fails
- **THEN** the report is printed and the process exits with code 1

### Requirement: Refresh report
The `refresh` command SHALL print its report on stdout: one row per failed feed (`id  failed  title  error`) and per feed skipped for backoff (`id  skipped  title  retry time`), followed by a summary line with the fetched, ok, failed, and skipped feed counts and the new and pruned entry counts. Successful feeds are only counted.

#### Scenario: Refresh report lists problems and totals
- **WHEN** `metro refresh` is run and one of three feeds fails
- **THEN** one `failed` row is printed for that feed, followed by a summary line reporting 3 feeds, 2 ok, 1 failed

#### Scenario: Refresh report as JSON
- **WHEN** `metro refresh --json` is run
- **THEN** one JSON object is printed with `fetched`, `succeeded`, `failed`, `skipped`, `new_entries`, `pruned`, `workers`, and a `feeds` array holding every fetched or skipped feed with its `id`, `title`, and `status` (`updated` with `new_entries`, `not_modified`, `failed` with `error` and `exit_code`, `skipped` with `next_retry`)

### Requirement: Refresh progress on stderr
The `refresh` command SHALL draw a single progress line (`Refreshing feeds: <done>/<total>`, rewritten in place) on stderr only when stderr is a terminal and `--json` is not set. stdout SHALL carry only the report. A failure to draw progress SHALL NOT fail the refresh.

#### Scenario: No progress when piped or in JSON mode
- **WHEN** `metro refresh 2>log` or `metro refresh --json` is run
- **THEN** no progress line is written

### Requirement: `view` command
The system SHALL expose `metro view <f-id> [--unread] [--limit <n>]` to list one feed's entries. It SHALL list every entry, or with `--unread` every unread entry, unless `--limit <n>` is given, which SHALL list at most the `n` most recent of them. Listing SHALL NOT mark entries read.

#### Scenario: View recent entries
- **WHEN** `metro view f12` is run
- **THEN** the most recent entry from feed f12 is listed first

#### Scenario: View all entries
- **WHEN** `metro view f12` is run on a feed with 30 entries
- **THEN** the 30 entries are listed

#### Scenario: View unread entries only
- **WHEN** `metro view f12 --unread` is run
- **THEN** every unread entry from feed f12 is listed, and no read one

#### Scenario: View limited entries
- **WHEN** `metro view f12 --limit 10` is run
- **THEN** at most the 10 most recent entries are displayed

#### Scenario: Invalid view arguments are usage errors
- **WHEN** `metro view f12 --all` or `metro view f12 --limit 0` is run
- **THEN** the command exits with code 2

#### Scenario: View unknown feed fails
- **WHEN** `metro view f99` is run and f99 does not exist
- **THEN** the command exits with code 3

### Requirement: View ordering and columns
`metro view` SHALL list entries newest first by published date (else first-seen time), with undated entries last and ties broken by most recently inserted. Text output SHALL show one entry per line: `id  published  read-state  title  url` (published as RFC 3339 UTC, or `-`).

#### Scenario: Entries without published date use first-seen
- **WHEN** a feed has an entry without a published date first seen today and an entry published yesterday
- **THEN** `metro view` lists the undated entry first

### Requirement: `read` command
The system SHALL expose `metro read <e-id|s-id> [--refresh] [--raw] [--width <n>] [--no-mark]` to print the article of an entry or of a saved item, or open it in the browser when it is on a video site or on Wikipedia (see article-reading and link-opening). `--refresh` fetches the page again instead of using the copy (see "Copies in `read`"). `--raw` prints the whole page. Without `--width`, the text SHALL be as wide as the terminal, from 20 to 100 columns, and 80 columns wide when stdout is not a terminal. A width below 20 SHALL be a usage error. `--no-mark` leaves the read state unchanged.

#### Scenario: Read an article
- **WHEN** `metro read e12` is run
- **THEN** the title, the feed, the author, the date and the URL are printed, then the text, then the numbered links, and the command exits with code 0

#### Scenario: Text from the feed
- **WHEN** `metro read e12` is run on an entry without a copy, and the page is unavailable but the feed provided text
- **THEN** a note before the text says that it comes from the feed and why, and the command exits with code 0

#### Scenario: Unavailable article
- **WHEN** `metro read e12` is run without network access on an entry without a copy, and the feed provided no text
- **THEN** the command exits with code 4

#### Scenario: Read a video
- **WHEN** `metro read e12` is run on an entry of a YouTube feed
- **THEN** the browser opens the video, a status line names it, and the command exits with code 0

#### Scenario: Invalid width
- **WHEN** `metro read e12 --width 10` is run
- **THEN** the command exits with code 2 and creates no database

#### Scenario: Unknown entry
- **WHEN** `metro read e999` is run and e999 does not exist
- **THEN** the command exits with code 3

### Requirement: `read` output
The text of `metro read` SHALL keep its line breaks, in a terminal and when piped, and SHALL hold no other control character, except the tab after each label of the header when piped. With `--json`, one object SHALL be printed with `id`, `title`, `url`, `feed_title`, `author`, `published`, `source` (`page`, `copy` or `feed`), `copied_at`, `fallback_reason`, `text` and `links`. When the browser was opened instead, the object SHALL be that of `metro open`.

#### Scenario: Piped text
- **WHEN** `metro read e12 | cat` is run
- **THEN** the article is printed on several lines

#### Scenario: Article as JSON
- **WHEN** `metro read e12 --json` is run
- **THEN** one line holds one JSON object whose `links` is an array of URLs

### Requirement: `open` command
The system SHALL expose `metro open <e-id|f-id|s-id> [--no-mark]` to open an entry's link, a feed's site or a saved item's URL in the default browser, with a status line, or with `--json` an object with `id` and `url`. An ID of another kind SHALL be a usage error naming the accepted forms.

#### Scenario: Open an entry
- **WHEN** `metro open e12` is run
- **THEN** the browser opens the entry's link, the entry becomes read, and the command exits with code 0

#### Scenario: Open a feed
- **WHEN** `metro open f12` is run
- **THEN** the browser opens the feed's site, and no entry changes

#### Scenario: No browser
- **WHEN** `metro open e12` is run where no browser can be launched
- **THEN** the URL is printed in the error, and the command exits with code 1

#### Scenario: Bare number
- **WHEN** `metro open 12` is run
- **THEN** the command exits with code 2 and hints at the `e<number>`, `f<number>` and `s<number>` forms

### Requirement: `mark` command
The system SHALL expose `metro mark <read|unread> <e-id>... | --feed <f-id> | --folder <name> | --all` (see entry-read-state). Exactly one way of choosing the entries SHALL be given, otherwise the command is a usage error. A status line SHALL report how many entries changed; with `--json`, one object SHALL hold `state` and `changed`.

#### Scenario: Mark entries read
- **WHEN** `metro mark read e12 e13` is run
- **THEN** both entries are read, and the status line gives the number of entries that changed

#### Scenario: Mark everything read
- **WHEN** `metro mark read --all` is run, then `metro list unread`
- **THEN** the list is empty

#### Scenario: No selection, or two
- **WHEN** `metro mark read` or `metro mark read e12 --all` is run
- **THEN** the command exits with code 2 and nothing changes

#### Scenario: Unknown ID
- **WHEN** `metro mark read e12 e999` is run and e999 does not exist
- **THEN** the command exits with code 3 and e12 is unchanged

### Requirement: `list` command
The system SHALL expose `metro list unread [--folder <name>] [--limit <n>] [--sort date|title]` to list unread entries, with `--folder` naming a feed folder, and `metro list feeds [--folder <name>]` as an alias of `metro feeds list`. Every matching entry SHALL be printed, or the `n` newest with `--limit`. Text output of `list unread` SHALL show `id  published  feed title  title  url`, one entry per line. A limit of 0, or an option that the chosen list does not have, SHALL be a usage error.

#### Scenario: List unread entries
- **WHEN** `metro list unread` is run
- **THEN** every unread entry of all feeds is printed, newest first

#### Scenario: Limited list
- **WHEN** `metro list unread --limit 10` is run
- **THEN** at most the 10 newest unread entries are printed, with `--sort title` too

#### Scenario: Unread entries as JSON
- **WHEN** `metro list unread --json` is run
- **THEN** each line is an entry object as printed by `metro view --json`, with its `feed_title`

#### Scenario: Alias
- **WHEN** `metro list feeds` and `metro feeds list` are run
- **THEN** both print the same

#### Scenario: Unknown folder
- **WHEN** `metro list unread --folder Missing` is run
- **THEN** the command exits with code 3

#### Scenario: Option of another list
- **WHEN** `metro list feeds --limit 5` is run
- **THEN** the command exits with code 2

### Requirement: Machine-readable output
With `--json`, list commands (`folders list`, `feeds list`, `view`) SHALL print NDJSON (one JSON object per record per line), and single-result commands SHALL print one JSON object per line (one per affected feed for batch `remove`/`move`). Typed IDs SHALL appear as their prefixed strings (`"fo3"`, `"f12"`, `"e4031"`), and an `id` value copied from JSON output SHALL be accepted verbatim as a command argument. An empty list SHALL print nothing. Control characters in strings, U+007F to U+009F included, SHALL be written as escape sequences, so that printing the output cannot drive a terminal.

#### Scenario: JSON output format
- **WHEN** `metro feeds list --json` is run
- **THEN** the output is valid NDJSON, one feed object (with its `folder_name`) per line

#### Scenario: Folder JSON shape
- **WHEN** `metro folders list --json` is run
- **THEN** each line is an object like `{"id":"fo3","name":"Tech","kind":"feeds"}`

#### Scenario: Entries JSON
- **WHEN** `metro view f12 --json` is run
- **THEN** each line is one entry object with prefixed `id` (`"e…"`) and `feed_id` (`"f12"`) strings

#### Scenario: Control characters are escaped in JSON
- **WHEN** a JSON record holds a string with U+009B
- **THEN** it is written as `\u009b`, and parsing the line gives the original string

#### Scenario: JSON IDs round-trip as arguments
- **WHEN** the `id` of a line of `metro feeds list --json` (e.g. `"f12"`) is passed to `metro feeds info`
- **THEN** the command accepts it and shows that feed

### Requirement: Output format
Without `--json`, the system SHALL output plain text with one record per line: columns aligned with spaces when stdout is a terminal, and tab-separated when stdout is piped. Control characters in displayed text (including terminal escape sequences from remote feed content) SHALL be replaced with spaces. A closed stdout pipe SHALL NOT be reported as an error.

#### Scenario: Human-readable output
- **WHEN** `metro feeds list` is run in a terminal (no --json)
- **THEN** output is plain text, one record per line, with aligned columns

#### Scenario: Piped output is tab-separated
- **WHEN** `metro feeds list | cat` is run
- **THEN** each line's fields are separated by tabs

#### Scenario: Control characters are stripped
- **WHEN** a feed title contains an escape sequence or a newline
- **THEN** the text output shows it on one line with the control characters replaced by spaces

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
- **THEN** the command exits with code 3, and with code 1 for a file that exists but cannot be read, and no database is created

#### Scenario: Import path that is not Unicode
- **WHEN** `metro import <file>` is run on Linux with a path whose bytes are not valid UTF-8
- **THEN** the file is read and imported like any other

#### Scenario: Undetectable or unsupported format
- **WHEN** `metro import page.html` is run on content that matches no format, or `metro import <file> --format pocket` is run
- **THEN** the command exits with code 2, with a hint to pass `--format` for undetectable content or saying the format is not supported yet

#### Scenario: Blank folder override
- **WHEN** `metro import <file> --folder " "` is run
- **THEN** the command exits with code 2, no request is made and no database is created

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

#### Scenario: Target is a side file of the database in use
- **WHEN** the `-o` target has the name of the write-ahead log (`-wal`), its index (`-shm`) or the rollback journal (`-journal`) of the database Metro is using, whether that file exists or not
- **THEN** the command exits with code 1, nothing is written, and changes that are only in the log are kept

#### Scenario: Export path that is not Unicode
- **WHEN** `metro export -o <file>` is run on Linux with a path whose bytes are not valid UTF-8
- **THEN** the file is written there, and the status line and the JSON object show U+FFFD in place of the invalid bytes

#### Scenario: Scope not available yet
- **WHEN** `metro export saved` or `metro export --format json` is run
- **THEN** the command exits with code 2

#### Scenario: Export then import into another database
- **WHEN** `metro export -o subs.opml` is run, then `metro --db other.db import subs.opml`
- **THEN** the second database holds the same feeds in the same folders

### Requirement: `save` command
The system SHALL expose `metro save <url|e-id> [--folder <name>] [--title <t>] [--cache] [--no-fetch]` to save a link or the link of an entry (see saved-items and content-cache). `--cache` with `--no-fetch` SHALL be a usage error. A saved link SHALL exit with code 0, even when its title could not be fetched, and with code 5 when the copy asked for could not be made.

#### Scenario: Save a link
- **WHEN** `metro save https://example.com/post` is run
- **THEN** a status line gives the ID, title, kind and folder of the item, and the command exits with code 0

#### Scenario: Save an entry with its article
- **WHEN** `metro save e34 --cache` is run
- **THEN** the item is created with a copy, which the status line mentions, and e34 keeps its read state

#### Scenario: Title unavailable
- **WHEN** `metro save https://example.com/post` is run without network access
- **THEN** the link is saved, a note says that its title is missing and why, and the command exits with code 0

#### Scenario: Copy unavailable
- **WHEN** `metro save https://example.com/post --cache` is run without network access
- **THEN** the link is saved, the error says that no copy was made, and the command exits with code 5

#### Scenario: Usage errors create no database
- **WHEN** `metro save ftp://example.com/x`, `metro save 12` or `metro save https://example.com --cache --no-fetch` is run
- **THEN** the command exits with code 2 and creates no database

### Requirement: `save` on a duplicate
Saving a link that is already saved SHALL exit with code 0, or with code 5 when the copy asked for could not be made, and SHALL say that it is already saved, with its ID, folder, read state and archived state, and whether it was moved, renamed or given a copy. With `--json`, the object SHALL hold the item, `duplicate`, `moved`, `renamed`, `cached` and `fetch_error`, for a new item as well.

#### Scenario: Already saved
- **WHEN** `metro save https://example.com/post` is run twice
- **THEN** the second run names the existing item and its folder, and exits with code 0

#### Scenario: Move a duplicate
- **WHEN** a saved link is saved again with `--folder Later`
- **THEN** the status line says that the item moved to "Later"

#### Scenario: Rename a duplicate
- **WHEN** a saved link is saved again with `--title "To read"`
- **THEN** the item has that title, and the status line says that it was renamed

### Requirement: `move`, `archive`, `unarchive` and `rm` commands
The system SHALL expose `metro move <s-id>... --folder <name>`, `metro archive <s-id>...`, `metro unarchive <s-id>...` and `metro rm <s-id>...`, each all or nothing, with one status line or JSON object per item. `--folder` SHALL name an existing saved folder. An unknown ID or folder SHALL exit with code 3.

#### Scenario: Move items
- **WHEN** `metro move s88 s89 --folder Later` is run
- **THEN** both items are in "Later"

#### Scenario: Archive without a copy
- **WHEN** `metro archive s88` is run on an item without a copy
- **THEN** the item is archived, and the status line says that only the link is kept

#### Scenario: Unknown item
- **WHEN** `metro rm s88 s999` is run and s999 does not exist
- **THEN** the command exits with code 3 and s88 still exists

#### Scenario: Entry ID
- **WHEN** `metro rm e12` is run
- **THEN** the command exits with code 2 and hints at the `s<number>` form

### Requirement: Saved items in `list`
The system SHALL expose `metro list [saved|archived] [--folder <name>] [--limit <n>] [--sort date|title]`, where `metro list` alone means `metro list saved` and `--folder` names a saved folder. Every matching item SHALL be printed unless `--limit` is given, which SHALL keep the most recently saved items whatever the sort. Text output SHALL show `id  saved date  read-state  kind  folder  copy  title  url`, where `copy` is `cached` or `-`.

#### Scenario: Default list
- **WHEN** `metro list` is run
- **THEN** every unarchived item is printed, most recently saved first

#### Scenario: Archived items as JSON
- **WHEN** `metro list archived --json` is run
- **THEN** each line is an archived item with its `folder_name` and `cached`

### Requirement: Saved items in `read`, `open` and `mark`
`metro read`, `metro open` and `metro mark` SHALL also accept saved item IDs, with the options they have for entries. For a saved item, `metro read` SHALL leave the feed and the date of publication out of the header, and `feed_title` and `published` SHALL be `null` in JSON. `metro mark` SHALL accept entry and saved item IDs together, all or nothing.

#### Scenario: Read a copy
- **WHEN** `metro read s88` is run without network access on an item with a copy
- **THEN** the text is printed with the date of the copy, and the command exits with code 0

#### Scenario: Read an uncached item offline
- **WHEN** `metro read s88` is run without network access on an item without a copy
- **THEN** the command exits with code 4 and mentions `metro save --cache`

#### Scenario: Saved item as JSON
- **WHEN** `metro read s88 --json` is run
- **THEN** the object holds `"id":"s88"`, and its `feed_title` and `published` are `null`

#### Scenario: Open a saved video
- **WHEN** `metro open s90` is run
- **THEN** the browser opens the URL as it was saved, and the item becomes read

#### Scenario: Mark both kinds
- **WHEN** `metro mark read e12 s88` is run
- **THEN** the entry and the item are read

### Requirement: Copies in `read`
`metro read` SHALL use the copy of an entry or of a saved item when there is one, and SHALL print its date. `--refresh` SHALL fetch the page again and replace the copy (see content-cache); with `--raw`, it SHALL be a usage error. When the refresh fails, a note SHALL say why the old copy is shown. With `--json`, `source` SHALL be `copy` when the text comes from a copy, `copied_at` SHALL hold its date, or `null` otherwise, and `fallback_reason` SHALL say why a refresh failed.

#### Scenario: Read an entry twice
- **WHEN** `metro read e12` is run twice, the second time without network access
- **THEN** the second run prints the article with the date of the copy, and exits with code 0

#### Scenario: Refresh an entry
- **WHEN** `metro read e12 --refresh` is run on an entry with a copy
- **THEN** the current page is fetched and printed, and replaces the copy

#### Scenario: Refresh that fails
- **WHEN** `metro read e12 --refresh` is run without network access on an entry with a copy
- **THEN** a note gives the reason, the old copy is printed with its date, and the command exits with code 0

#### Scenario: Refresh of the whole page
- **WHEN** `metro read e12 --refresh --raw` is run
- **THEN** the command exits with code 2 and creates no database

#### Scenario: Copy as JSON
- **WHEN** `metro read e12 --json` is run on an entry with a copy
- **THEN** the object holds `"source":"copy"` and a `copied_at` date

### Requirement: Folder names in `mark`
`metro mark --folder <name>` SHALL look the name up among feed folders and saved folders, and mark the entries or the items of the one it finds. If both exist, the command SHALL be a usage error that suggests `--kind`. `--kind feeds|saved` SHALL restrict the lookup, and SHALL be a usage error without `--folder`.

#### Scenario: Saved folder
- **WHEN** `metro mark read --folder Later` is run and "Later" is only a saved folder
- **THEN** its items are read, archived ones included

#### Scenario: Ambiguous name
- **WHEN** `metro mark read --folder Tech` is run and both a feed folder and a saved folder have that name
- **THEN** the command exits with code 2, nothing changes, and the error suggests `--kind`
