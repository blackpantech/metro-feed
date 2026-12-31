# Entry Read State Specification

## Purpose

Tracks which feed entries the user has read: when reading or opening marks an entry, how entries are marked in bulk, and how unread entries are listed across feeds.

## Requirements

### Requirement: Reading and opening mark entries read
Reading or opening an entry SHALL mark it read once its text was obtained or the browser was launched. Both SHALL offer a way to leave the read state unchanged. An operation that fails SHALL leave it unchanged. Opening a feed SHALL mark nothing.

#### Scenario: Read marks the entry
- **WHEN** an unread entry is read
- **THEN** it becomes read

#### Scenario: Feed's text marks the entry too
- **WHEN** an unread entry is read from the feed's text because its page is unavailable
- **THEN** it becomes read

#### Scenario: Read without marking
- **WHEN** an unread entry is read with the option that leaves the state unchanged
- **THEN** it stays unread

#### Scenario: Failed read
- **WHEN** an unread entry cannot be read
- **THEN** it stays unread

### Requirement: Mark entries by ID
The system SHALL mark one or more entries read or unread by ID, all or nothing: if one ID is unknown, a not-found error SHALL name it and no entry SHALL change. Marking an entry with the state it already has SHALL succeed. The number of entries whose state changed SHALL be returned.

#### Scenario: Mark several entries
- **WHEN** two unread entries and one read entry are marked read
- **THEN** all three are read, and 2 is returned

#### Scenario: One unknown ID
- **WHEN** an existing entry and an unknown one are marked read together
- **THEN** a not-found error names the unknown ID, and the existing entry is unchanged

### Requirement: Bulk marking
The system SHALL mark read or unread every entry of a feed, of a feed folder, or of all feeds. An unknown feed or folder SHALL be a not-found error. Marking all SHALL only ever change feed entries.

#### Scenario: Mark a folder
- **WHEN** the feed folder "Tech" is marked read
- **THEN** every entry of its feeds is read, and the entries of other folders are unchanged

#### Scenario: Mark everything
- **WHEN** all entries are marked read
- **THEN** no unread entry is left

#### Scenario: Unknown feed
- **WHEN** the entries of a feed that does not exist are marked read
- **THEN** a not-found error is returned

### Requirement: List unread entries
The system SHALL list unread entries across all feeds or those of one feed folder, each with the title of its feed. Entries SHALL be sorted newest first with the date rule of a feed's entry list, or by title, ignoring case and accents. Every matching entry SHALL be returned unless a limit is given, which SHALL keep the newest entries whatever the sort. Listing SHALL NOT mark entries.

#### Scenario: Unread entries of several feeds
- **GIVEN** two feeds with unread entries, and one read entry
- **WHEN** unread entries are listed
- **THEN** the unread entries of both feeds are returned in one list, newest first, without the read one

#### Scenario: One folder
- **WHEN** the unread entries of the feed folder "Tech" are listed
- **THEN** only entries of its feeds are returned

#### Scenario: No limit
- **WHEN** 30 unread entries exist and no limit is given
- **THEN** the 30 entries are returned

#### Scenario: Limit
- **WHEN** 30 unread entries exist and the limit is 10
- **THEN** the 10 newest are returned

#### Scenario: Accented titles
- **WHEN** unread entries titled "Zebra", "Éclair" and "apple" are listed by title
- **THEN** they are returned in the order "apple", "Éclair", "Zebra"

#### Scenario: Limit with the title sort
- **WHEN** 30 unread entries exist, the limit is 10 and the sort is by title
- **THEN** the 10 newest are returned, in title order
