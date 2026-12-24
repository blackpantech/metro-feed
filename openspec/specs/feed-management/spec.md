# Feed Management Specification

## Purpose

Manages feed subscriptions with CRUD operations and duplicate URL detection for RSS, Atom, and JSON Feed sources.

## Requirements

### Requirement: Add feed
The system SHALL add a new feed subscription with a URL, optional title, and optional folder. The URL SHALL be normalized before it is compared and stored. If a feed with the same normalized URL already exists, the system SHALL return the existing feed's ID with a duplicate indication and SHALL NOT modify the existing subscription. The folder, when supplied, SHALL exist and be a feed folder. An explicit title SHALL be trimmed and MUST NOT be blank.

#### Scenario: Add a new feed succeeds
- **WHEN** `add_feed("https://example.com/feed.xml", None, unsorted_folder_id)` is called
- **THEN** a new feed is created and its ID is returned

#### Scenario: Add duplicate feed returns existing
- **WHEN** `add_feed("https://example.com/feed.xml", None, unsorted_folder_id)` is called twice
- **THEN** the second call returns the same feed ID as the first, marked as not created

#### Scenario: Add feed with explicit title
- **WHEN** `add_feed("https://example.com/feed.xml", Some("My Blog"), folder_id)` is called
- **THEN** the feed's title is set to "My Blog"

#### Scenario: Add feed to default folder
- **WHEN** `add_feed(url, None, None)` is called
- **THEN** the feed is assigned to the `Unsorted` feed folder, which can be neither renamed nor deleted (see folder-management)

#### Scenario: Add feed into a saved folder is rejected
- **WHEN** `add_feed` is called with the ID of a `Saved` folder
- **THEN** the operation fails with a usage error and nothing is written

#### Scenario: Add feed into unknown folder fails
- **WHEN** `add_feed` is called with a folder ID that does not exist
- **THEN** the operation fails with a not-found error

#### Scenario: Blank explicit title is rejected
- **WHEN** `add_feed(url, Some("  "), None)` is called
- **THEN** the operation fails with a usage error

### Requirement: Provisional metadata
The network-free `add_feed` SHALL store provisional metadata until the feed is first fetched: kind `rss`, the supplied title or else the URL's lowercased host, and the URL's origin as `site_url`. When the normalized URL is a canonical YouTube channel feed, the provisional kind SHALL be `youtube` and the `site_url` the channel page. `last_fetch` SHALL be NULL.

#### Scenario: Provisional metadata on add
- **WHEN** `add_feed("https://example.com/feed.xml", None, None)` is called
- **THEN** the feed is stored with kind `rss`, title `example.com`, site_url `https://example.com`, and `last_fetch` NULL

#### Scenario: Provisional metadata of a YouTube channel feed
- **WHEN** `add_feed("http://youtube.com/feeds/videos.xml?channel_id=UC…", None, None)` is called
- **THEN** the feed is stored under `https://www.youtube.com/feeds/videos.xml?channel_id=UC…` with kind `youtube`, site_url `https://www.youtube.com/channel/UC…`, and `last_fetch` NULL

### Requirement: Subscribe with initial fetch
The system SHALL provide `subscribe_feed`, which fetches a feed before subscribing to it. On success, a single transaction SHALL insert the feed into the given folder (default `Unsorted`) with its kind (`youtube` for a YouTube channel feed, else the parsed one), site URL and final title (explicit title, else the parsed feed title, else the host placeholder), then store the fetched entries, `etag`, `last_modified`, and `last_fetch` exactly as a refresh would.

#### Scenario: Subscribe stores real metadata and entries
- **WHEN** `subscribe_feed` is called for a reachable Atom feed titled "Atom Blog"
- **THEN** the feed is stored with kind `atom`, title "Atom Blog", the feed's site URL, its entries, its validators, and a non-NULL `last_fetch`

#### Scenario: Explicit title wins
- **WHEN** `subscribe_feed` is called with title "My Blog" for a feed titled "Atom Blog"
- **THEN** the feed's title is "My Blog"

#### Scenario: YouTube channel feed
- **WHEN** `subscribe_feed` is called with any variant of a channel's feed URL, which serves an Atom document
- **THEN** the feed is stored under the canonical URL with kind `youtube`

#### Scenario: Feed without a site URL
- **WHEN** the fetched feed declares no site URL
- **THEN** the URL's origin is stored instead, or the channel page for a YouTube channel feed

### Requirement: Subscribe writes nothing unless the feed is new and fetchable
`subscribe_feed` SHALL validate the URL, the explicit title, and the target folder before any network access. It SHALL return an already-subscribed URL (after normalization) as a duplicate without fetching. When the fetch fails, it SHALL return the error (network → exit code 4, unparsable body → exit code 1) and write nothing.

#### Scenario: Fetch failure writes nothing
- **WHEN** `subscribe_feed` is called and the fetch fails with a network or parse error
- **THEN** the error is returned and no feed, folder, or entry rows are written

#### Scenario: Duplicate is returned without fetching
- **WHEN** `subscribe_feed` is called for a URL that is already subscribed
- **THEN** the existing feed is returned as a duplicate and no request is made

#### Scenario: Invalid folder fails before network access
- **WHEN** `subscribe_feed` is called with a folder that does not exist or is a saved folder
- **THEN** a not-found or usage error is returned and no request is made

### Requirement: Subscribe from user input with autodiscovery
The system SHALL provide `subscribe_url`, which accepts a feed URL, a homepage URL, or YouTube channel input (see "Subscribe from YouTube channel input"). For other input, it SHALL validate its inputs and return an already-subscribed URL as a duplicate before network access, then request it once through autodiscovery. When the body is a page advertising a feed, `subscribe_feed` SHALL be called with the discovered URL. Discovery errors SHALL be returned unchanged and nothing SHALL be written.

#### Scenario: Homepage resolves to its feed
- **WHEN** `subscribe_url` is called with a homepage advertising `https://blog.example.com/feed.xml`
- **THEN** that feed is fetched and subscribed

#### Scenario: Homepage advertising a subscribed feed is a duplicate
- **WHEN** `subscribe_url` is called with a homepage whose advertised feed is already subscribed
- **THEN** the existing feed is returned as a duplicate and nothing is written

#### Scenario: Homepage without feed fails
- **WHEN** `subscribe_url` is called with a page that advertises no feed
- **THEN** a not-found error (exit code 3) is returned and nothing is written

### Requirement: Direct feed reuses the discovery response
When the body returned by `subscribe_url`'s single request parses as a feed, whatever its `Content-Type`, that response SHALL be used as the subscription fetch and stored under the normalized input URL exactly as `subscribe_feed` would store it, without a second request.

#### Scenario: Direct feed URL is subscribed with one request
- **WHEN** `subscribe_url` is called with a URL serving an RSS document as `text/html`
- **THEN** the feed and its entries are stored from that response, and exactly one request is made

### Requirement: Subscribe dry run
In dry-run mode, `subscribe_feed` and `subscribe_url` SHALL perform discovery and the fetch and return the metadata they would store (URL, title, site URL, kind, entry count), without writing to the database — not even the default `Unsorted` folder.

#### Scenario: Dry run writes nothing
- **WHEN** `subscribe_feed` is called in dry-run mode
- **THEN** the detected metadata is returned and the database is unchanged

### Requirement: List feeds
The system SHALL return feeds sorted by folder name (case-insensitive) then by title. When a folder filter is applied, only feeds in that folder are returned; an unknown folder yields an empty list.

#### Scenario: List all feeds
- **WHEN** `list_feeds(None)` is called
- **THEN** all feeds are returned sorted by folder name then title

#### Scenario: List feeds in a folder
- **WHEN** `list_feeds(Some(folder_id))` is called
- **THEN** only feeds in that folder are returned

### Requirement: Remove feed
The system SHALL delete one or more feeds and cascade-delete their entries in a single transaction, all-or-nothing. A repeated ID SHALL be removed once. The removed feeds SHALL be returned as they were just before deletion (including their entry count).

#### Scenario: Remove a feed deletes it and its entries
- **WHEN** `remove_feed(feed_id)` is called
- **THEN** the feed is deleted and all associated entries are cascade-deleted

#### Scenario: Remove non-existent feed fails
- **WHEN** `remove_feed(nonexistent_id)` is called
- **THEN** the operation fails with a not-found error

#### Scenario: Batch remove with an unknown ID changes nothing
- **WHEN** `remove_feeds([f1, f2, f99])` is called and f99 does not exist
- **THEN** the operation fails with a not-found error and f1 and f2 are not removed

### Requirement: Move feed
The system SHALL reassign one or more feeds to a feed folder in a single transaction, all-or-nothing. A repeated ID SHALL be moved once; moving a feed into its current folder SHALL succeed.

#### Scenario: Move feed to another folder
- **WHEN** `move_feed(feed_id, new_folder_id)` is called
- **THEN** the feed's folder_id is updated to new_folder_id

#### Scenario: Move to non-existent folder fails
- **WHEN** `move_feed(feed_id, invalid_folder_id)` is called
- **THEN** the operation fails with a not-found error

#### Scenario: Move into a saved folder is rejected
- **WHEN** `move_feed(feed_id, saved_folder_id)` is called
- **THEN** the operation fails with a usage error

#### Scenario: Batch move with an unknown ID changes nothing
- **WHEN** `move_feeds([f1, f99], folder_id)` is called and f99 does not exist
- **THEN** the operation fails with a not-found error and f1 is not moved

### Requirement: Rename feed
The system SHALL update a feed's title. The title SHALL be trimmed and MUST NOT be blank.

#### Scenario: Rename a feed
- **WHEN** `rename_feed(feed_id, "New Title")` is called
- **THEN** the feed's title is updated

#### Scenario: Blank title is rejected
- **WHEN** `rename_feed(feed_id, "  ")` is called
- **THEN** the operation fails with a usage error

#### Scenario: Rename non-existent feed fails
- **WHEN** `rename_feed(nonexistent_id, "Title")` is called
- **THEN** the operation fails with a not-found error

### Requirement: Get feed info
The system SHALL return feed metadata including ID, URL, title, site URL, kind, folder ID and name, last fetch time, error state, last failure time (`last_error_at`), entry count, and the YouTube channel id (`channel_id`) derived from the feed URL, which is absent for feeds that are not YouTube channel feeds.

#### Scenario: Get feed info returns complete metadata
- **WHEN** `get_feed_info(feed_id)` is called
- **THEN** the result includes url, title, site_url, kind, folder_name, last_fetch, error_state, last_error_at, entry_count, and channel_id

#### Scenario: Channel id of a YouTube feed
- **WHEN** `get_feed_info` is called for the feed `https://www.youtube.com/feeds/videos.xml?channel_id=UC…`
- **THEN** its channel_id is that `UC…` id, while a non-YouTube feed has no channel_id

#### Scenario: Get info of non-existent feed fails
- **WHEN** `get_feed_info(nonexistent_id)` is called
- **THEN** the operation fails with a not-found error

### Requirement: Duplicate detection by normalized URL
The system SHALL normalize feed URLs before storage and comparison: lowercase the scheme and host, drop fragments, drop tracking parameters (`utm_*` and click IDs such as `fbclid`, in any case) while keeping the others in order, strip trailing slashes from the path, then replace a YouTube channel feed URL by its canonical form. A channel already stored under another URL SHALL be matched by its channel id. Only absolute `http(s)` URLs with a host SHALL be accepted; anything else is a usage error.

#### Scenario: URLs with different cases are detected as duplicates
- **WHEN** `add_feed("https://Example.com/feed.xml", ...)` and `add_feed("https://example.com/feed.xml", ...)` are called
- **THEN** the second call is treated as a duplicate

#### Scenario: URLs with tracking params are normalized
- **WHEN** `add_feed("https://example.com/feed.xml?utm_source=rss", ...)` is called
- **THEN** the tracking parameter is stripped before dedup comparison

#### Scenario: Fragment and trailing slash are dropped
- **WHEN** `https://example.com/feed/#top` is normalized
- **THEN** the result is `https://example.com/feed`

#### Scenario: Non-http URL is rejected
- **WHEN** `add_feed("ftp://example.com/feed.xml", ...)` is called
- **THEN** the operation fails with a usage error

#### Scenario: YouTube feed URL variants are duplicates
- **WHEN** `https://www.youtube.com/feeds/videos.xml?channel_id=UC…` is subscribed and `add_feed` or `subscribe_feed` is called with `http://youtube.com/feeds/videos.xml?channel_id=UC…&foo=1`
- **THEN** it is reported as a duplicate of the same feed

#### Scenario: Channel stored under another URL is a duplicate
- **WHEN** a database written by v0.1.0 holds a channel's feed under a non-canonical URL, and any variant of that feed URL is added
- **THEN** the existing feed is reported as a duplicate and keeps its stored URL

#### Scenario: Playlist feed URL is not canonicalized
- **WHEN** `https://www.youtube.com/feeds/videos.xml?playlist_id=PL…` is normalized
- **THEN** only the generic normalization applies

### Requirement: YouTube feeds identified by their document
When a fetched YouTube feed (`/feeds/videos.xml`) has a URL without a channel id, such as `?user=<name>`, and declares a `/channel/UC…` page as its alternate link, a new subscription SHALL be stored under the canonical feed URL of that channel, with kind `youtube`, and checked for a duplicate under that URL, also in a dry run. Playlist feeds (`playlist_id=`) and feeds served by other hosts SHALL keep their URL and parsed kind.

#### Scenario: Username feed is stored as its channel
- **WHEN** `https://www.youtube.com/feeds/videos.xml?user=<name>` is subscribed
- **THEN** the feed is stored under `https://www.youtube.com/feeds/videos.xml?channel_id=UC…` with kind `youtube`

#### Scenario: Username feed of a subscribed channel
- **WHEN** the `?user=<name>` feed URL of an already-subscribed channel is given, with or without a dry run
- **THEN** the feed is fetched, the existing feed is returned as a duplicate, and nothing is written

#### Scenario: Playlist feed linking to a channel
- **WHEN** a `?playlist_id=` feed whose alternate link is a channel page is subscribed
- **THEN** it is stored under its own URL with its parsed kind

### Requirement: Subscribe from YouTube channel input
`subscribe_url` SHALL route YouTube channel input to the channel's canonical feed. A channel id input SHALL be checked for a duplicate before any network access. A handle or legacy name SHALL be resolved with one channel page request, then checked for a duplicate. The canonical feed is then subscribed with the initial fetch. Unsupported YouTube pages SHALL be usage errors with no request.

#### Scenario: Channel id makes no page request
- **WHEN** `subscribe_url` is called with `UC…` or a `/channel/UC…` URL for a new channel
- **THEN** no channel page is requested, exactly one request fetches the canonical feed, and the feed is stored with kind `youtube`

#### Scenario: Handle is resolved once
- **WHEN** `subscribe_url` is called with `@handle` for a new channel
- **THEN** the channel page is requested once, then the canonical feed once, and the feed is stored with kind `youtube`

#### Scenario: Already-subscribed channel id
- **WHEN** `subscribe_url` is called with the `UC…` id of an already-subscribed channel
- **THEN** the existing feed is returned as a duplicate and no request is made

#### Scenario: Already-subscribed handle
- **WHEN** `subscribe_url` is called with a handle that resolves to an already-subscribed channel
- **THEN** the existing feed is returned as a duplicate after the page request, and the feed is not fetched

#### Scenario: Unsupported page
- **WHEN** `subscribe_url` is called with a video, `youtu.be`, Short or playlist page URL
- **THEN** a usage error is returned and no request is made

#### Scenario: Resolution or fetch failure writes nothing
- **WHEN** resolving the handle fails (not found or network), or the canonical feed fetch fails after a successful resolution
- **THEN** that error is returned unchanged and nothing is written

#### Scenario: Invalid folder fails before resolution
- **WHEN** `subscribe_url` is called with a handle and a folder that does not exist
- **THEN** a not-found error is returned and no request is made

#### Scenario: Channel title is used by default
- **WHEN** a channel is subscribed without an explicit title
- **THEN** the feed's title is the channel name declared by its feed, and an explicit title still wins
