# saved-items Specification

## Purpose
Keeps a reading queue of links saved by the user, articles and videos alike: how they are saved, recognized as duplicates, titled, sorted into folders, archived, removed and listed.

## Requirements

### Requirement: Save a link
Saving an absolute `http` or `https` URL SHALL create an unread, unarchived item holding the URL as given, its title, its kind (`article` or `video`), its folder and the time of saving. Any other URL SHALL be a usage error, reported before any request.

#### Scenario: Save an article
- **WHEN** `https://example.com/post` is saved
- **THEN** an unread item of kind `article` is created with the title of the page

#### Scenario: Save a video
- **WHEN** `https://youtu.be/abcdefghijk` is saved
- **THEN** an unread item of kind `video` is created

#### Scenario: Save a Wikipedia article
- **WHEN** `https://en.wikipedia.org/wiki/Currency` is saved
- **THEN** an unread item of kind `article` is created with the title of the page

#### Scenario: Unsupported URL
- **WHEN** `ftp://example.com/file` or `not a url` is saved
- **THEN** a usage error is returned, and nothing is requested or saved

### Requirement: Title of a saved link
The title SHALL be, in order: the one given by the user, the entry's title when an entry that has one is saved, the title of the page or video, and the URL. The title of a page SHALL be used even when the page holds no article. Nothing SHALL be requested when the title is known and no copy is asked for, or when the user asks for no request. A blank title given by the user SHALL be a usage error.

#### Scenario: Title given by the user
- **WHEN** a link is saved with the title "To read"
- **THEN** the item has that title, and nothing is requested

#### Scenario: No request wanted
- **WHEN** a link is saved with the option that makes no request
- **THEN** its title is its URL

#### Scenario: Page without an article
- **WHEN** the home page of a site, which holds no article, is saved
- **THEN** the item has the title of that page

#### Scenario: Title of a video
- **WHEN** a YouTube link is saved and YouTube gives its title
- **THEN** the item has that title

#### Scenario: Title of a video that forbids embedding
- **WHEN** a link to a public YouTube video that forbids embedding is saved
- **THEN** the item has the title of the video

### Requirement: Saving survives a failed request
A failed request SHALL NOT prevent a new link from being saved. The item SHALL be created with its URL as the title when no better one is known, and the result SHALL say what is missing and why.

#### Scenario: Save without network
- **WHEN** a link is saved without network access
- **THEN** the item is created with its URL as title, and the result gives the reason

### Requirement: Save a feed entry
Saving an entry SHALL create an item from the entry's link and title, linked to the entry. It SHALL NOT change the entry's read state, and later changes of either SHALL NOT affect the other. An unknown entry SHALL be a not-found error, and an entry without a link, or whose link is not an absolute `http` or `https` URL, SHALL be a generic error.

#### Scenario: Save an unread entry
- **WHEN** an unread entry is saved
- **THEN** an unread item is created without any request, and the entry stays unread

#### Scenario: Entry pruned later
- **GIVEN** an item saved from an entry
- **WHEN** the entry is pruned
- **THEN** the item is unchanged, except that it is no longer linked to an entry

### Requirement: Duplicate links
Two links SHALL be the same item when their normalized URLs are equal: lowercase scheme and host, no fragment, no tracking parameter, no trailing slash. Redirects SHALL NOT be followed to compare links. Saving a duplicate SHALL create nothing and SHALL return the existing item with its folder and state. A title given by the user SHALL become the title of the existing item; without one, the item SHALL keep its title.

#### Scenario: Tracking parameters
- **GIVEN** `https://example.com/post` is saved
- **WHEN** `https://EXAMPLE.com/post/?utm_source=rss#top` is saved
- **THEN** no item is created and the existing one is returned

#### Scenario: Archived duplicate
- **WHEN** the link of an archived item is saved
- **THEN** the item is returned as archived, and stays archived

#### Scenario: Move on duplicate
- **WHEN** a saved link is saved again with the folder "Later"
- **THEN** the item moves to "Later"

#### Scenario: Rename on duplicate
- **WHEN** a saved link is saved again with the title "To read"
- **THEN** the item has that title, and nothing is requested

#### Scenario: Title kept on duplicate
- **GIVEN** an item titled "To read"
- **WHEN** its link is saved again without a title
- **THEN** the item is still titled "To read"

#### Scenario: Two processes
- **WHEN** two processes save the same new link at the same time
- **THEN** one item exists, and the second process reports a duplicate

### Requirement: Duplicate videos
The forms of a YouTube video SHALL be one item: `watch?v=ID`, `youtu.be/ID`, `/shorts/ID`, `/live/ID` and `/embed/ID`, on any recognized YouTube host and whatever the other parameters. The item SHALL keep the URL as first given, so that its start time still applies when it is opened.

#### Scenario: Short link and page
- **GIVEN** `https://www.youtube.com/watch?v=abcdefghijk&t=120` is saved
- **WHEN** `https://youtu.be/abcdefghijk` is saved
- **THEN** the existing item is returned, and its URL still holds `t=120`

#### Scenario: Playlist page
- **WHEN** `https://www.youtube.com/playlist?list=PL1` is saved
- **THEN** it is saved as an `article`, since it is not a video

#### Scenario: Consent page of YouTube
- **WHEN** a YouTube playlist is saved and YouTube answers with its consent page
- **THEN** the title of the item is its URL, and the result gives the reason

### Requirement: Folder of a saved item
An item SHALL be in exactly one saved folder: the one given, or `Saved`. A folder that does not exist SHALL be a not-found error before any request. Items SHALL be movable to another saved folder, several at once.

#### Scenario: Default folder
- **WHEN** a link is saved without a folder
- **THEN** it is in `Saved`

#### Scenario: Unknown folder
- **WHEN** a link is saved into "Missing"
- **THEN** a not-found error is returned, and nothing is requested or saved

#### Scenario: Name of a feed folder
- **WHEN** a link is saved into "Tech", which only exists as a feed folder
- **THEN** a not-found error is returned

### Requirement: Archive and remove
Items SHALL be archived, unarchived and removed by ID. Archiving SHALL keep the folder and the read state. Archiving an archived item SHALL succeed. Removing an item SHALL remove its copy and SHALL NOT affect the entry it came from.

#### Scenario: Archive an item
- **WHEN** an unread item is archived
- **THEN** it leaves the saved list, appears in the archived list, and is still unread

#### Scenario: Remove an item
- **WHEN** an item is removed
- **THEN** the item and its copy no longer exist, and saving its link again creates a new item

### Requirement: Operations on several items
Moving, archiving, unarchiving, removing and marking several items SHALL be all or nothing: if one ID is unknown, a not-found error SHALL name it and nothing SHALL change.

#### Scenario: One unknown ID
- **WHEN** an existing item and an unknown one are removed together
- **THEN** a not-found error names the unknown one, and the existing one is still there

### Requirement: Item IDs are never reused
The ID of a removed item SHALL never be given to another one, so that an ID in a script or in the terminal's history cannot come to name another item.

#### Scenario: Save after a removal
- **WHEN** the newest item is removed and another link is saved
- **THEN** the new item has a higher ID than the removed one

### Requirement: List saved items
The system SHALL list the unarchived items or the archived ones, of every saved folder or of one, most recently saved first or by title ignoring case and accents, with an optional limit, which SHALL keep the most recently saved items whatever the sort. Each item SHALL come with the name of its folder and whether it has a copy. Listing SHALL change nothing.

#### Scenario: Saved list
- **GIVEN** two items, one of them archived
- **WHEN** saved items are listed
- **THEN** only the unarchived one is returned

#### Scenario: One folder by title
- **WHEN** the items of the folder "Later" are listed by title
- **THEN** only its items are returned, in alphabetical order

#### Scenario: Accented titles
- **WHEN** saved items titled "Zebra", "Éclair" and "apple" are listed by title
- **THEN** they are returned in the order "apple", "Éclair", "Zebra"

#### Scenario: Limit with the title sort
- **WHEN** 30 items are saved, the limit is 10 and the sort is by title
- **THEN** the 10 most recently saved are returned, in title order

### Requirement: Read or open a saved item
Reading a saved item SHALL follow the rules for entries of article-reading and link-opening, with its copy first if it has one (see content-cache). There SHALL be no fallback to the feed's text, even for an item saved from an entry. The item's own title SHALL be shown, with the author that its page names. Opening an item SHALL open its URL as it was saved.

#### Scenario: Site that opens in the browser
- **WHEN** a saved YouTube or Wikipedia link is read
- **THEN** the browser opens it, no page is requested, and the item becomes read

#### Scenario: Title given by the user
- **WHEN** an item saved with the title "To read" is read
- **THEN** "To read" is shown as its title

#### Scenario: Page without an article
- **WHEN** an item without a copy is read and its page holds no article
- **THEN** a generic error suggests `metro open` with the item's ID, and the item stays unread

### Requirement: Read state of a saved item
An item SHALL have its own read state, set by reading, opening or marking it, with the rules of feed entries. Marking all feed entries SHALL NOT change saved items.

#### Scenario: Read a saved item
- **WHEN** an unread item saved from an unread entry is read
- **THEN** the item is read, and the entry is still unread

#### Scenario: Mark all entries
- **WHEN** all feed entries are marked read
- **THEN** every unread item is still unread
