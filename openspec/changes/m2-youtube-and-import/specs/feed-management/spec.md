# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: Provisional metadata
The network-free `add_feed` SHALL store provisional metadata until the feed is first fetched: kind `rss`, the supplied title or else the URL's lowercased host, and the URL's origin as `site_url`. When the normalized URL is a canonical YouTube channel feed, the provisional kind SHALL be `youtube` and the `site_url` the channel page. `last_fetch` SHALL be NULL.

#### Scenario: Provisional metadata on add
- **WHEN** `add_feed("https://example.com/feed.xml", None, None)` is called
- **THEN** the feed is stored with kind `rss`, title `example.com`, site_url `https://example.com`, and `last_fetch` NULL

#### Scenario: Provisional metadata of a YouTube channel feed
- **WHEN** `add_feed("http://youtube.com/feeds/videos.xml?channel_id=UC…", None, None)` is called
- **THEN** the feed is stored under `https://www.youtube.com/feeds/videos.xml?channel_id=UC…` with kind `youtube`, site_url `https://www.youtube.com/channel/UC…`, and `last_fetch` NULL

### Requirement: Subscribe from user input with autodiscovery
The system SHALL provide `subscribe_url`, which accepts a feed URL, a homepage URL, or YouTube channel input (see "Subscribe from YouTube channel input"). For non-YouTube input, it SHALL validate its inputs and short-circuit an already-subscribed input URL as a duplicate before network access, then request the input URL once through autodiscovery. When the body is a page advertising a feed, `subscribe_feed` SHALL be called with the discovered URL (which re-checks for a duplicate). Discovery errors SHALL be returned unchanged and nothing SHALL be written.

#### Scenario: Homepage resolves to its feed
- **WHEN** `subscribe_url` is called with a homepage advertising `https://blog.example.com/feed.xml`
- **THEN** that feed is fetched and subscribed

#### Scenario: Homepage advertising a subscribed feed is a duplicate
- **WHEN** `subscribe_url` is called with a homepage whose advertised feed is already subscribed
- **THEN** the existing feed is returned as a duplicate and nothing is written

#### Scenario: Homepage without feed fails
- **WHEN** `subscribe_url` is called with a page that advertises no feed
- **THEN** a not-found error (exit code 3) is returned and nothing is written

### Requirement: Get feed info
The system SHALL return feed metadata including ID, URL, title, site URL, kind, folder ID and name, last fetch time, error state, last failure time (`last_error_at`), entry count, and the YouTube channel id (`channel_id`) derived from the feed URL, which is absent for feeds that are not canonical YouTube channel feeds.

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
The system SHALL normalize feed URLs before storage and comparison: lowercase the scheme and host, drop fragments, drop tracking query parameters (any `utm_*` key plus well-known click IDs such as `fbclid`, compared case-insensitively) while keeping the remaining parameters in order, and strip trailing slashes from the path. A YouTube channel feed URL SHALL then be replaced by its canonical form, so variants of one channel's feed are duplicates. Only absolute `http(s)` URLs with a host SHALL be accepted; anything else is a usage error.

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

#### Scenario: Playlist feed URL is not canonicalized
- **WHEN** `https://www.youtube.com/feeds/videos.xml?playlist_id=PL…` is normalized
- **THEN** only the generic normalization applies
