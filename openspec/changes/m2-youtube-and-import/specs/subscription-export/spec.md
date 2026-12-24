# Spec Delta

## Purpose

Exports feed subscriptions and their feed folders as an OPML 2.0 document, so users can take their subscription list to another reader or back into Metro.

## ADDED Requirements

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
Titles and URLs SHALL be escaped as XML, and characters that XML 1.0 forbids (such as control characters from remote titles) SHALL be removed. A folder name left blank by the removal SHALL be replaced by a placeholder name, so its feeds can be imported again. Folders and feeds SHALL be ordered deterministically (folder, then title), so exporting the same database twice produces identical documents apart from `dateCreated`.

#### Scenario: Special characters are escaped
- **WHEN** a feed title contains `&`, `<`, quotes or a control character
- **THEN** the document is well-formed, and re-reading it gives the title with the control character removed and the other characters unchanged

#### Scenario: Deterministic order
- **WHEN** the same database is exported twice
- **THEN** both documents list the same outlines in the same order

### Requirement: Export round-trips through import
Importing an export into an empty database SHALL recreate the same feed URLs, titles, kinds and folder memberships, for every feed that is still reachable (an import fetches each feed and rejects unreachable ones). The exceptions are:
- characters that XML 1.0 forbids are removed from titles and folder names;
- a YouTube channel stored under another URL comes back under its canonical one, and two feeds of one channel come back as one;
- the import refuses a file with a folder name over its length limit (see subscription-import).

#### Scenario: Round trip into an empty database
- **WHEN** a database's export is imported into an empty database while every feed is reachable
- **THEN** both databases hold the same feed URLs, titles, kinds and folder memberships

### Requirement: Export write failures
A failure to write the export SHALL be a generic error (exit code 1).

#### Scenario: Write failure
- **WHEN** the export destination fails during writing
- **THEN** a generic error is returned
