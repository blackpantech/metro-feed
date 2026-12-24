# Subscription Import Specification

## Purpose

Imports feed subscriptions from other readers and from YouTube subscription exports (OPML, NewPipe JSON, Google Takeout CSV) into Metro's feeds and feed folders. Every new feed is fetched at import time, as `metro feeds add` does, and the import is idempotent and ends with a report of what was added, skipped and failed.

## Requirements

### Requirement: Supported import formats
The system SHALL import OPML 1.0 and 2.0 documents, NewPipe subscription JSON exports, and Google Takeout `subscriptions.csv` files. Requesting any other format SHALL be a usage error (exit code 2), which for the planned `pocket` and `json` formats SHALL say that the format is not supported yet.

#### Scenario: Unsupported format requested
- **WHEN** an import is requested with format `pocket`
- **THEN** a usage error says the format is not supported yet and nothing is written

### Requirement: Format detection by content
In automatic mode the format SHALL be detected from the file content, never from its name: an `<opml>` XML root is OPML, a JSON object with a `subscriptions` array is NewPipe, and a CSV whose first data row starts with a channel id is Takeout. Leading UTF-8 BOMs or an XML comment SHALL not prevent detection, and every parser SHALL ignore the same BOMs. Undetectable content SHALL be a usage error suggesting an explicit format, or naming the encoding when the file starts with a UTF-16 BOM.

#### Scenario: Each format is detected
- **WHEN** an OPML file, a NewPipe export and a Takeout CSV (with or without a BOM or a localized header) are imported in automatic mode
- **THEN** each is detected as its format

#### Scenario: Undetectable content
- **WHEN** an HTML page, an empty file, a JSON array or random bytes are imported in automatic mode
- **THEN** a usage error suggesting an explicit format is returned and nothing is written

#### Scenario: UTF-16 file
- **WHEN** a file starting with a UTF-16 BOM is imported, in automatic mode or with an explicit format
- **THEN** the error says that the text is UTF-16 and that only UTF-8 is supported, and nothing is written

#### Scenario: Takeout file without a channel id in its first data row
- **WHEN** detection is given a Takeout file with only a header, or with a header and a first data row whose channel id is invalid
- **THEN** a usage error suggests passing `--format`, and the file is imported by the Takeout rules when `takeout` is given explicitly

#### Scenario: Explicit format contradicting the content
- **WHEN** a NewPipe export is imported with the format explicitly set to OPML
- **THEN** a generic parse error (exit code 1) is returned and nothing is written

### Requirement: OPML import rules
Every outline with an `xmlUrl` attribute (name matched case-insensitively), whatever its `type`, SHALL be a feed. Titles and folder names SHALL be `title`, else `text`. A feed's folder SHALL be the outermost enclosing outline without `xmlUrl`, so nested categories collapse into their top-level one. Outlines with neither `xmlUrl` nor children SHALL be ignored, and folders holding no feed SHALL not be created.

#### Scenario: Top-level feeds and one folder
- **WHEN** an OPML with 2 top-level feeds and a "Tech" outline holding 3 feeds is imported
- **THEN** 5 feeds are imported: 2 into the default folder and 3 into the `Tech` feed folder

#### Scenario: Nested folders collapse
- **WHEN** an OPML nests a feed under `A > B`
- **THEN** the feed is imported into folder `A`

#### Scenario: Attribute spelling and missing type
- **WHEN** an outline uses `xmlurl` or `XMLURL`, or has no `type`
- **THEN** it is still imported as a feed

#### Scenario: Blank or missing names
- **WHEN** an outline has a blank `title` and a `text`, or a folder outline has neither attribute or only blank ones
- **THEN** the `text` is used for the first, and the feeds of the second go to the default folder

#### Scenario: Empty feed URL
- **WHEN** an outline has a blank `xmlUrl`
- **THEN** it is reported as failed with its byte position and the other feeds are imported

#### Scenario: Malformed OPML
- **WHEN** a malformed, truncated or non-UTF-8 document, or an XML document whose root is not `<opml>`, is imported as OPML
- **THEN** a generic parse error (exit code 1) naming the position is returned and nothing is written

#### Scenario: Attribute given in two spellings
- **WHEN** an outline gives `xmlUrl`, `title` or `text` twice in different spellings, such as `xmlUrl` and `xmlurl`
- **THEN** the whole file is refused with a generic parse error, since one of the two values would be lost

#### Scenario: Overlong folder name
- **WHEN** a folder holding a feed has a name longer than 1,000 bytes
- **THEN** the whole file is refused with a generic parse error naming the limit

#### Scenario: Outline hidden before the root element
- **WHEN** the XML declaration or the DOCTYPE contains `<outline`, the sign that its end is missing
- **THEN** the whole file is refused with a generic parse error rather than imported without those feeds

#### Scenario: Entity expansion is refused
- **WHEN** an OPML document declares a DTD with nested entity definitions
- **THEN** the entities are never expanded: the document is imported when it uses none of them, and refused with a generic parse error otherwise

### Requirement: NewPipe import rules
Each subscription of a NewPipe export with service id `0` (YouTube) and a URL holding the channel id, such as `/channel/UC…`, SHALL become the canonical channel feed, titled with its `name`. Subscriptions of other services, and YouTube URLs without a channel id, SHALL be failed items with a reason; the latter's reason SHALL suggest adding the channel as a feed. Unknown fields SHALL be ignored.

#### Scenario: YouTube channels are imported
- **WHEN** a NewPipe export with YouTube channel subscriptions is imported
- **THEN** each channel is imported as its canonical feed with kind `youtube` and its name as title

#### Scenario: Other service is a failed item
- **WHEN** a NewPipe subscription has a non-YouTube service id
- **THEN** it is reported as failed with an "unsupported service" reason and the other subscriptions are imported

#### Scenario: YouTube URL without a channel id
- **WHEN** a NewPipe subscription has a handle URL, or a channel URL with a malformed id
- **THEN** it is reported as failed with its place in the list and a reason suggesting to add the channel as a feed, and no request is made for it

#### Scenario: Unusable entry fails alone
- **WHEN** an entry of the list is not an object, gives its service id, URL or name twice, or lacks a usable service id or URL
- **THEN** it is reported as failed with its place in the list and the other subscriptions are imported

#### Scenario: Not a NewPipe export
- **WHEN** a JSON object without a `subscriptions` array is imported as NewPipe
- **THEN** a generic error says it is not a NewPipe export

#### Scenario: Empty subscription list
- **WHEN** a NewPipe export with an empty `subscriptions` array is imported
- **THEN** nothing is imported and no error is returned

### Requirement: Takeout import rules
A Takeout `subscriptions.csv` SHALL be read by column position (channel id, channel URL, channel title), because its header is localized. A first row with neither a valid channel id nor a URL holding one SHALL be treated as the header. A UTF-8 BOM and blank lines SHALL be ignored. A row with an invalid id SHALL fall back to its URL column, and fail (with its row number) when both are unusable.

#### Scenario: English and localized exports
- **WHEN** an English Takeout file and a localized one starting with a BOM are imported
- **THEN** both import the same channels as canonical feeds with kind `youtube`, titled from the title column

#### Scenario: Invalid id with a valid URL
- **WHEN** a row has a malformed id and a `/channel/UC…` URL
- **THEN** the channel is taken from the URL

#### Scenario: Unusable row
- **WHEN** a row has neither a valid id nor a usable URL
- **THEN** it is reported as failed with its row number and the other rows are imported

#### Scenario: No header and a damaged first id
- **WHEN** a file without a header has a malformed channel id and a `/channel/UC…` URL in its first row
- **THEN** the channel is taken from the URL, like for any other row

#### Scenario: No header and an unusable first row
- **WHEN** a file without a header has neither a valid id nor a URL holding one in its first row
- **THEN** that row counts as the header and is not reported, and the other rows are imported

#### Scenario: Damaged quotes
- **WHEN** a quoted cell is not closed, is followed by text, or holds another subscription row
- **THEN** the whole file is refused with a generic parse error naming the row, rather than imported without some rows

#### Scenario: Not a Takeout file
- **WHEN** a CSV with the wrong number of columns is imported as Takeout
- **THEN** a generic error says it is not a Takeout subscriptions file

#### Scenario: Header-only or empty file
- **WHEN** a Takeout file holding only its header, or an empty file given with the Takeout format, is imported
- **THEN** nothing is imported and no error is returned

### Requirement: Imports fetch every new feed
An import SHALL fetch every item that is not a duplicate, with the regular feed fetch limits (see feed-fetching), and store it as a subscription would: the parsed kind (`youtube` for YouTube channel feeds), the feed's site URL (else the channel page or the URL origin), its entries inside the feed window, its validators and its last fetch time. Duplicates SHALL not be requested. Fetches SHALL run concurrently.

#### Scenario: New feeds are fetched and stored with real metadata
- **WHEN** a file with 3 new feeds, one of them an Atom feed, is imported
- **THEN** 3 requests are made, and the 3 feeds are stored with their parsed kinds (the Atom feed with kind `atom`), their entries and a non-NULL last fetch time

#### Scenario: Duplicates are not requested
- **WHEN** a file whose feeds are all already subscribed is imported
- **THEN** no request is made

### Requirement: Imported title wins
A non-blank title from the import file SHALL be stored as the feed's title, like an explicit `--title`. The feed's declared title SHALL be used only when the file gives none, and the URL's host when neither exists.

#### Scenario: File title kept
- **WHEN** an OPML outline titled "My Name" is imported for a feed declaring the title "Feed Name"
- **THEN** the feed's title is "My Name", also after later refreshes

#### Scenario: Declared title as fallback
- **WHEN** an item without a title, or with a blank one, is imported for a feed declaring the title "Feed Name"
- **THEN** the feed's title is "Feed Name"

### Requirement: Unfetchable feeds are rejected
An item whose fetch fails (network error, HTTP error, timeout, or a body that is not a feed) SHALL not be written. It SHALL be reported as failed with the error as its reason, and the other items SHALL still be imported.

#### Scenario: Dead feed among reachable ones
- **WHEN** a file holds one feed whose server answers 404 and two reachable feeds
- **THEN** the two reachable feeds are imported, the dead one is reported as failed with the network error, and nothing is stored for it

#### Scenario: Body that is not a feed
- **WHEN** an imported URL serves an HTML page
- **THEN** the item is reported as failed with the parse error and nothing is stored for it

#### Scenario: Unfetchable feed listed twice
- **WHEN** a file lists the same new feed twice and its fetch fails
- **THEN** one request is made, and both items are reported as failed with the same reason

### Requirement: Import deduplication
Imported URLs SHALL be normalized as feed URLs (YouTube channel feeds canonicalized) and compared with existing feeds and with earlier items of the same file. A YouTube feed URL whose channel only the fetched document identifies (see feed-management) SHALL be compared again under its canonical URL once fetched. A duplicate SHALL be skipped and reported with the existing feed and its folder, and SHALL NOT be moved.

#### Scenario: Re-import is idempotent
- **WHEN** the same file is imported twice
- **THEN** the second import adds nothing, reports every item as skipped, and leaves the database unchanged

#### Scenario: Duplicate within one file
- **WHEN** a file holds two URLs that normalize to the same feed, such as two YouTube URL variants of one channel
- **THEN** one is added and the other is skipped as a duplicate

#### Scenario: Username feed of a channel
- **WHEN** a file holds `https://www.youtube.com/feeds/videos.xml?user=<name>` and the `channel_id=` feed URL of the same new channel
- **THEN** one feed is added under the canonical URL with kind `youtube`, and the other item is skipped as its duplicate

#### Scenario: Existing feed in another folder is not moved
- **WHEN** an imported feed is already subscribed in a different folder
- **THEN** it is skipped and stays in its current folder

### Requirement: Import folders
Items without a folder SHALL go to the default `Unsorted` feed folder. Folders SHALL be resolved case-insensitively among feed folders and, when missing, created with the first feed stored in them; a saved folder of the same name SHALL not be used. A folder override SHALL put every item into that folder, ignoring per-item folders. Control characters in a per-item folder name SHALL be replaced by spaces, as listings show them, so the stored name can be typed back. A per-item folder name that is blank after that and trimming SHALL count as no folder. A folder override that is not a valid folder name (see folder-management) SHALL be a usage error for the whole import, before any request.

#### Scenario: Folder reused case-insensitively
- **WHEN** a file's folder is `tech` and a `Tech` feed folder exists
- **THEN** the items go into the existing `Tech` folder

#### Scenario: Line break in a folder name
- **WHEN** a file's folder is `My`, a line break, then `News`
- **THEN** the items go into the feed folder `My News`, which is created if missing

#### Scenario: Blank folder name
- **WHEN** a file's folder name is empty or holds only spaces and control characters
- **THEN** its items go into the default folder

#### Scenario: Blank folder override
- **WHEN** a file is imported with a blank folder override
- **THEN** one usage error is returned, no request is made and nothing is written

#### Scenario: Folder without a stored feed
- **WHEN** every item of a missing folder is a duplicate or fails
- **THEN** the folder is not created

#### Scenario: Folder override
- **WHEN** an OPML with categories is imported with a folder override `Imported`
- **THEN** every item goes into the `Imported` feed folder, which is created if missing

### Requirement: Import is atomic and supports dry run
All requests SHALL be made before any write, so no database lock is held during network access. The writes of a real import SHALL then be applied in one transaction: on a database error, nothing is written and the error is returned. A feed subscribed by another process in the meantime SHALL be skipped as a duplicate. A dry run SHALL make the same requests and produce the same report as the real import would, without writing any feed, folder or entry.

#### Scenario: Dry run fetches but writes nothing
- **WHEN** a file is imported in dry-run mode
- **THEN** the new feeds are requested, the report equals the one a real import would produce, and no feed, folder or entry row is written

#### Scenario: Database error rolls back everything
- **WHEN** a database error occurs while the fetched feeds are written
- **THEN** the error is returned and no feed, folder or entry from the import is stored

### Requirement: Import report
An import SHALL report the added items (with the stored feed, its folder and its new entry count), the skipped items (with the existing feed and its folder), and the failed items (with a reason, and the row or position when known). Invalid items SHALL not stop the other items. When any item failed, the outcome SHALL be partial success (exit code 5), dry run included.

#### Scenario: Invalid item among valid ones
- **WHEN** a file holds one item with an invalid URL among valid ones
- **THEN** the valid items are imported, the invalid one is reported as failed with a reason, and the outcome is partial success

#### Scenario: Counts
- **WHEN** 3 new items are imported
- **THEN** the report counts 3 added, 0 skipped and 0 failed
