# content-cache Specification

## Purpose
Keeps offline copies of articles for as long as they are useful: of saved items when the user asks for one, and of feed entries when they are read.

## Requirements

### Requirement: Copies of saved items are opt-in
A saved item SHALL have a copy only when the user asks for one while saving the link. Saving a link without asking, and reading an item without a copy, SHALL store no copy for the item.

#### Scenario: Plain save
- **WHEN** a link is saved without asking for a copy
- **THEN** the item has no copy

#### Scenario: Read without a copy
- **WHEN** an item without a copy is read
- **THEN** the current page is fetched and shown, and the item still has no copy

#### Scenario: Copy of an entry's article
- **WHEN** an entry is saved asking for a copy
- **THEN** the copy belongs to the saved item, and is still there after the entry is pruned

### Requirement: Entries are copied when read
Reading a feed entry SHALL store a copy of the article of its page, without being asked, whether or not the entry is marked read. Refreshing feeds, opening an entry, reading the whole page (the raw option), sites that open in the browser, and showing the text of the feed SHALL store no copy. An entry removed during the request SHALL get no copy, and its article SHALL still be shown.

#### Scenario: First reading
- **WHEN** an entry is read and its page holds an article
- **THEN** the article is shown and a copy is stored

#### Scenario: Refresh of feeds
- **WHEN** a refresh adds new entries
- **THEN** no article page is requested and no copy is stored

#### Scenario: Text from the feed
- **GIVEN** an entry that was read offline, from the text of its feed
- **WHEN** it is read again with network access
- **THEN** its page is fetched and a copy is stored

#### Scenario: Open an entry
- **WHEN** an entry is opened in the browser
- **THEN** no copy is stored

### Requirement: Lifetime of an entry's copy
The copy of an entry SHALL be kept until the entry is removed, by pruning or with its feed, and SHALL be removed with it. It SHALL have no other expiry, whatever the read state of the entry. It SHALL NOT delay the pruning of the entry.

#### Scenario: Entry pruned
- **WHEN** an entry with a copy leaves the 30-day window and feeds are refreshed
- **THEN** the entry and its copy are removed

#### Scenario: Feed removed
- **WHEN** a feed whose entries have copies is removed
- **THEN** these copies are removed

#### Scenario: Marked unread
- **WHEN** an entry with a copy is marked unread
- **THEN** its copy is kept

### Requirement: Save an entry that has a copy
Asking for a copy while saving an entry that has one SHALL give the saved item the entry's copy, with its date, without any request. The two copies SHALL then be independent.

#### Scenario: Save without network
- **GIVEN** an entry that was read
- **WHEN** it is saved asking for a copy, without network access
- **THEN** the item has the copy, and the result is a success

#### Scenario: Entry pruned after saving
- **WHEN** the entry is then pruned
- **THEN** the item can still be read offline

### Requirement: Ask for a copy
Asking for a copy SHALL fetch the page, unless the entry being saved has a copy, and store its article with the date. For a link that is already saved without a copy, the copy SHALL be added to the existing item; an existing copy SHALL be kept. If no article can be obtained, the link SHALL still be saved, and the result SHALL be a partial success that says why. Asking for a copy and for no request together SHALL be a usage error.

#### Scenario: Add a copy to a saved link
- **WHEN** a link that is saved without a copy is saved again asking for one
- **THEN** no item is created, and the existing one has a copy

#### Scenario: Page unavailable
- **WHEN** a new link is saved asking for a copy, without network access
- **THEN** the item is created without a copy, and the result is a partial success

### Requirement: Pages without a copy
A link on a site that opens in the browser, a video site or Wikipedia (see link-opening), SHALL never have a copy, because its text is never shown. Asking for one SHALL save the link, SHALL say that Metro keeps no text of this site, and SHALL be a success.

#### Scenario: Copy of a video
- **WHEN** a YouTube link is saved asking for a copy
- **THEN** the item is created without a copy, and the result says that no text is kept

#### Scenario: Copy of a Wikipedia article
- **WHEN** `https://en.wikipedia.org/wiki/Currency` is saved asking for a copy
- **THEN** the item is created with the title of the page and without a copy, and the result is a success

### Requirement: Read from the copy
Reading an item or an entry that has a copy SHALL show the copy without any request, at the requested width, with the date on which it was made. Reading an item without a copy when its page is unavailable SHALL fail with the page's error and SHALL suggest asking for a copy when saving.

#### Scenario: Read offline
- **WHEN** an item with a copy is read without network access
- **THEN** its text is shown with the date of the copy

#### Scenario: Read an entry again offline
- **GIVEN** an entry whose page was read
- **WHEN** it is read again without network access
- **THEN** the article is shown with the date of the copy, not the text of the feed

#### Scenario: Another width
- **WHEN** the same copy is read at 60 columns, then at 100
- **THEN** the text is wrapped to each width

#### Scenario: Offline without a copy
- **WHEN** an item without a copy is read without network access
- **THEN** a network error is returned, and the item stays unread

### Requirement: Title and author of a copy
A copy SHALL keep the title and the author that its page gave, so that an entry read from its copy shows the same title and author as when its page was read.

#### Scenario: Same header offline
- **GIVEN** an entry whose page gave another title than the feed, and an author that the feed does not name
- **WHEN** it is read again from its copy
- **THEN** the title and the author of the page are shown

### Requirement: Refresh a copy
Refreshing while reading SHALL fetch the page and replace the copy and its date. If no article can be obtained, the old copy SHALL be kept and shown with the reason. Refreshing SHALL NOT restart the delay of an item that is already read. For an item without a copy, it SHALL store nothing; an entry without a copy SHALL be read as usual. Reading the whole page (the raw option) SHALL neither use nor change the copy.

#### Scenario: Edited article
- **GIVEN** an item whose page changed after the copy was made
- **WHEN** it is read with the refresh option
- **THEN** the new text is shown and stored

#### Scenario: Page is gone
- **WHEN** an item with a copy is refreshed and the server answers 404
- **THEN** the old copy is shown with the reason, and is still stored

### Requirement: Expiry of the copies of saved items
The copy of an unarchived item SHALL expire 90 days after the item became read, by reading, opening or marking it. Reading or opening a read item again SHALL NOT restart the delay. The copy of an unread item SHALL never expire: marking an item unread SHALL stop the delay, and the next reading SHALL start a full one. Unarchiving a read item, or adding a copy to one, SHALL start a full delay. Expiry SHALL only remove the copy, never the item.

#### Scenario: Unread item
- **WHEN** an unread item has had a copy for a year
- **THEN** the copy is still there after a refresh

#### Scenario: Read item
- **WHEN** an item became read 91 days ago and feeds are refreshed
- **THEN** its copy is removed and the item is kept

#### Scenario: Exactly 90 days
- **WHEN** an item became read exactly 90 days ago and feeds are refreshed
- **THEN** its copy is kept

#### Scenario: Read again
- **WHEN** an item that became read 80 days ago is read or opened again
- **THEN** its copy still expires 10 days later

#### Scenario: Marked unread
- **WHEN** a read item is marked unread
- **THEN** its copy no longer expires

#### Scenario: Read after being marked unread
- **GIVEN** an item that became read 80 days ago, then was marked unread
- **WHEN** it is read
- **THEN** its copy expires 90 days after this reading

### Requirement: Archived copies are permanent
The copy of an archived item SHALL never expire. Archiving SHALL make no request: an item without a copy is archived as a link only, and the result SHALL say so.

#### Scenario: Survive a prune
- **GIVEN** an item with a copy, read, then archived
- **WHEN** feeds are refreshed a year later
- **THEN** the item can still be read offline

#### Scenario: Unarchive after a long time
- **GIVEN** an item read, then archived for a year
- **WHEN** it is unarchived and feeds are refreshed
- **THEN** its copy is still there, and expires 90 days after the unarchiving

### Requirement: When expired copies are removed
Expired copies SHALL be removed after every refresh that runs the pruning of entries, including one without any feed to fetch. They SHALL NOT be counted in the number of pruned entries.

#### Scenario: Refresh without feeds
- **WHEN** a refresh runs with no subscription and an expired copy exists
- **THEN** the copy is removed, and 0 pruned entries are reported
