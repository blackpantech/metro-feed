# Spec Delta

## MODIFIED Requirements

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

## ADDED Requirements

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
