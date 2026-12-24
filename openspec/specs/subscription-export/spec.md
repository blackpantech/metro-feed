# Subscription Export Specification

## Purpose

Exports feed subscriptions and their feed folders as an OPML 2.0 document, so users can take their subscription list to another reader or back into Metro.

## Requirements

### Requirement: OPML 2.0 export of feeds and folders
The export SHALL be an OPML 2.0 document with a `head` holding a title and `dateCreated`. Each feed folder holding at least one feed SHALL be an outline whose `text` and `title` are the folder name, containing one outline per feed with `type="rss"`, `text`, `title`, `xmlUrl` and, when known, `htmlUrl`. Feeds of the default `Unsorted` folder SHALL be top-level outlines.

#### Scenario: Folder and default feeds
- **WHEN** feeds in `Unsorted` and in `Tech` are exported
- **THEN** the document is valid OPML 2.0, the `Tech` feeds are children of a `Tech` outline, and the `Unsorted` feeds are top-level outlines

#### Scenario: Empty folders are not exported
- **WHEN** a feed folder holds no feed
- **THEN** no outline is written for it

#### Scenario: Empty database
- **WHEN** the database holds no feed
- **THEN** a valid OPML 2.0 document with an empty body is produced

### Requirement: YouTube feeds in OPML
YouTube channel feeds SHALL be exported with `type="rss"` and their canonical channel feed URL as `xmlUrl`, so other readers can subscribe to them.

#### Scenario: YouTube feed outline
- **WHEN** a YouTube channel feed is exported
- **THEN** its outline has `type="rss"` and `xmlUrl` `https://www.youtube.com/feeds/videos.xml?channel_id=UC…`

### Requirement: Safe and deterministic output
Titles and URLs SHALL be escaped as XML, and characters that XML 1.0 forbids (such as control characters from remote titles) SHALL be removed. The control characters U+007F to U+009F, which XML 1.0 allows, SHALL be written as character references, so that printing the document cannot drive a terminal. A folder name left without a visible character SHALL be replaced by a placeholder name, so an import keeps its feeds together in a folder. Folders and feeds SHALL be ordered deterministically (folder, then title, then URL), so exporting the same database twice produces identical documents apart from `dateCreated`.

#### Scenario: Special characters are escaped
- **WHEN** a feed title contains `&`, `<`, quotes or a control character
- **THEN** the document is well-formed, and re-reading it gives the title with the control character removed and the other characters unchanged

#### Scenario: Terminal control character in a title
- **WHEN** a feed title contains U+009B, which some terminals read as the start of a command
- **THEN** the document holds `&#x9B;` instead of the character, and re-reading it gives the title unchanged

#### Scenario: Deterministic order
- **WHEN** the same database is exported twice
- **THEN** both documents list the same outlines in the same order

### Requirement: Export round-trips through import
Importing an export into an empty database SHALL recreate the same feed URLs (YouTube channels under their canonical one), titles, kinds and folder memberships, for every feed that is still reachable (an import fetches each feed and rejects unreachable ones). Only titles holding characters that XML 1.0 forbids and folder names holding control characters SHALL come back changed.

#### Scenario: Round trip into an empty database
- **WHEN** a database's export is imported into an empty database while every feed is reachable
- **THEN** both databases hold the same feed URLs, titles, kinds and folder memberships

#### Scenario: Forbidden characters in a title or folder name
- **WHEN** a title or folder name holding characters that XML 1.0 forbids is exported, then imported
- **THEN** it comes back without them and without the spaces this leaves at its edges, a title left blank becomes the one the feed declares, and folders whose names become equal are merged

#### Scenario: One channel stored under two URLs
- **WHEN** a database holds one YouTube channel twice, under two URLs, and its export is imported into an empty database
- **THEN** both feeds are in the export under the canonical URL, and the import adds the first and reports the other as a duplicate

#### Scenario: Stored folder name over the length limit
- **WHEN** an exported folder has a name over the length limit of folder names, which only a database written by v0.1.0 can hold
- **THEN** the export holds the full name, and importing it is refused with an error naming the limit

### Requirement: Export write failures
A failure to write the export SHALL be a generic error (exit code 1).

#### Scenario: Write failure
- **WHEN** the export destination fails during writing
- **THEN** a generic error is returned
