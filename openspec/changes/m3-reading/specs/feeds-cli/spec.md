# Spec Delta

## MODIFIED Requirements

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

## ADDED Requirements

### Requirement: `read` command
The system SHALL expose `metro read <e-id> [--raw] [--width <n>] [--no-mark]` to print an entry's article, or open it in the browser when it is on a video site or on Wikipedia (see article-reading and link-opening). `--raw` prints the whole page. Without `--width`, the text SHALL be as wide as the terminal, from 20 to 100 columns, and 80 columns wide when stdout is not a terminal. A width below 20 SHALL be a usage error. `--no-mark` leaves the read state unchanged.

#### Scenario: Read an article
- **WHEN** `metro read e12` is run
- **THEN** the title, the feed, the author, the date and the URL are printed, then the text, then the numbered links, and the command exits with code 0

#### Scenario: Text from the feed
- **WHEN** `metro read e12` is run and the page is unavailable but the feed provided text
- **THEN** a note before the text says that it comes from the feed and why, and the command exits with code 0

#### Scenario: Unavailable article
- **WHEN** `metro read e12` is run without network access and the feed provided no text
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
The text of `metro read` SHALL keep its line breaks, in a terminal and when piped, and SHALL hold no other control character, except the tab after each label of the header when piped. With `--json`, one object SHALL be printed with `id`, `title`, `url`, `feed_title`, `author`, `published`, `source` (`page` or `feed`), `fallback_reason`, `text` and `links`. When the browser was opened instead, the object SHALL be that of `metro open`.

#### Scenario: Piped text
- **WHEN** `metro read e12 | cat` is run
- **THEN** the article is printed on several lines

#### Scenario: Article as JSON
- **WHEN** `metro read e12 --json` is run
- **THEN** one line holds one JSON object whose `links` is an array of URLs

### Requirement: `open` command
The system SHALL expose `metro open <e-id|f-id> [--no-mark]` to open an entry's link or a feed's site in the default browser, with a status line, or with `--json` an object with `id` and `url`. An ID of another kind SHALL be a usage error naming the accepted forms.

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
- **THEN** the command exits with code 2 and hints at the `e<number>` and `f<number>` forms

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
