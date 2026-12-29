# Feed Fetching Specification

## Purpose

Fetches feed content from remote URLs using HTTP with conditional GET support, parses responses, and handles 304 Not Modified efficiently.

## Requirements

### Requirement: HTTP fetch with conditional GET
The system SHALL fetch a feed URL using `ureq`, sending `If-None-Match` when a cached ETag is available and `If-Modified-Since` when a cached Last-Modified value is available. Only absolute `http(s)` URLs SHALL be accepted; anything else is a usage error.

#### Scenario: Full fetch with no cached values
- **WHEN** a feed is fetched without a cached ETag or Last-Modified
- **THEN** a full GET request is made and the parsed feed is returned with the ETag and Last-Modified from the response

#### Scenario: 304 Not Modified returns empty entries
- **WHEN** a feed is fetched with a cached ETag and Last-Modified and the server returns 304
- **THEN** a not-modified result with no feed metadata and an empty entry list is returned, and the cached ETag/Last-Modified are preserved unless the 304 response repeats a validator, which then takes precedence

#### Scenario: New content returns updated entries
- **WHEN** a feed is fetched with a cached ETag and Last-Modified and the server returns 200 with new content
- **THEN** the entries are returned and the validators are replaced by those of the response (absent when the server no longer sends them)

#### Scenario: Invalid URL is a usage error
- **WHEN** a feed is fetched with an empty, malformed, or non-`http(s)` URL
- **THEN** a usage error (exit code 2) is returned without any request

### Requirement: Fetch timeouts and limits
The system SHALL use a 30-second connect timeout and a 60-second read timeout (applied to both the response headers and the body). Response bodies SHALL be capped at 10 MiB. At most 5 redirects SHALL be followed. Transport failures, timeouts, too many redirects, oversized bodies, and non-success HTTP statuses other than 304 SHALL be network errors (exit code 4).

#### Scenario: Connection timeout returns error
- **WHEN** a feed URL does not respond within 30 seconds
- **THEN** the fetch returns a network error

#### Scenario: Read timeout returns error
- **WHEN** a feed response takes more than 60 seconds to download
- **THEN** the fetch returns a network error

#### Scenario: Redirect limit enforced
- **WHEN** a feed URL redirects more than 5 times
- **THEN** the fetch returns a network error

#### Scenario: Oversized body rejected
- **WHEN** a feed response body exceeds the size cap
- **THEN** the fetch returns a network error

#### Scenario: HTTP error status returns network error
- **WHEN** the server responds with a status such as 404 or 500
- **THEN** the fetch returns a network error

### Requirement: Parse response with feed-rs
The system SHALL parse the fetched body using `feed-rs` (RSS 0.9x/1.0/2.0, Atom, JSON Feed) and return feed metadata (kind inferred from the parsed format, title, site URL) and normalized entries. An unparsable body SHALL be a generic error (exit code 1).

#### Scenario: RSS feed parses successfully
- **WHEN** an RSS 2.0 response is parsed
- **THEN** the kind is `rss` and entries are returned with guid, url, title, author, published date, and summary

#### Scenario: Atom feed parses successfully
- **WHEN** an Atom response is parsed
- **THEN** the kind is `atom` and entries are returned with guid, url, title, author, published date, and summary

#### Scenario: JSON Feed parses successfully
- **WHEN** a JSON Feed response is parsed
- **THEN** the kind is `json` and entries are returned with the same normalized fields

#### Scenario: Invalid body returns parse error
- **WHEN** a body that is not a supported feed is parsed
- **THEN** a generic parse error (exit code 1) is returned

### Requirement: Entry field normalization
Each parsed entry SHALL carry: guid, url (the alternate link, else the first link, resolved against the final URL; without a link, an RSS guid that is an absolute `http(s)` URL), title, author (first named author), published (Unix seconds of the published date, else the updated date), summary (the entry's summary, else its first non-blank media description), and content. Blank text values SHALL be treated as absent.

#### Scenario: Atom entry without published uses updated
- **WHEN** an Atom entry carries only `<updated>`
- **THEN** its published value is the updated date

#### Scenario: Summary falls back to the media description
- **WHEN** an entry has no summary and a media item with a non-blank `media:description`, as in a YouTube channel feed
- **THEN** its summary is that description, trimmed, and its content stays absent

#### Scenario: Summary falls back to the podcast summary
- **WHEN** an RSS item has no description and a non-blank `itunes:summary`
- **THEN** its summary is the `itunes:summary` text

#### Scenario: Blank media description stays absent
- **WHEN** an entry has no summary and an empty `media:description`
- **THEN** its summary is absent

#### Scenario: Summary wins over the media description
- **WHEN** an entry has both a summary and a `media:description`
- **THEN** its summary is the entry's summary

#### Scenario: Shorts links are kept
- **WHEN** a YouTube feed entry's alternate link is `https://www.youtube.com/shorts/<id>`
- **THEN** its url is kept as that `/shorts/` link

#### Scenario: RSS guid used as the link
- **WHEN** an RSS item has no link and its guid is `https://example.com/post`
- **THEN** its url is `https://example.com/post`

#### Scenario: RSS guid marked as not a permalink
- **WHEN** an RSS item has no link and its guid is `https://example.com/?p=12` with `isPermaLink="false"`
- **THEN** its url is that guid, since a link that may fail is more useful than none

#### Scenario: RSS link wins over the guid
- **WHEN** an RSS item has both a link and a guid that is a URL
- **THEN** its url is the link

#### Scenario: RSS guid that is not a web address
- **WHEN** an RSS item has no link and its guid is `post-1`, a relative path, or a URL of another scheme
- **THEN** its url is absent, and the entry is kept

#### Scenario: Atom ID is never a link
- **WHEN** an Atom or JSON Feed entry has no link and its ID is a URL
- **THEN** its url is absent

### Requirement: Comments are not an entry's link
An address that an entry gives for its comments, in `<comments>` or `wfw:commentRss`, SHALL NOT be used as the entry's url.

#### Scenario: Comments before the link
- **WHEN** the `<comments>` of an RSS item comes before its `<link>`
- **THEN** its url is the link

#### Scenario: Comments and a guid
- **WHEN** an RSS item has no link, a comments address, and a guid that is an absolute `http(s)` URL
- **THEN** its url is the guid

#### Scenario: Only comments
- **WHEN** an RSS item has a comments address, no link, and a guid that is not a web address
- **THEN** its url is absent

#### Scenario: Atom entry with only a comments feed
- **WHEN** the only address of an Atom entry is its `wfw:commentRss`
- **THEN** its url is absent

### Requirement: User-Agent header
The system SHALL send a polite User-Agent header: `metro-feed/<major>.<minor> (terminal; local-first)`, with the version of the running Metro.

#### Scenario: User-Agent is set
- **WHEN** a feed is fetched
- **THEN** Metro 0.2.0 includes the `User-Agent: metro-feed/0.2 (terminal; local-first)` header in the request

### Requirement: Error state on failure
Fetching SHALL have no database access. When a feed's fetch fails, the refresh pipeline SHALL record on the feed the error message (`error_state`) and the failure time (`last_error_at`, Unix seconds), and SHALL clear both on the next successful fetch (200 or 304). A failure SHALL NOT change `last_fetch`.

#### Scenario: Network error updates feed state
- **WHEN** a refresh fetch of a feed returns a network or parse error
- **THEN** the feed's `error_state` is set to the error message and its `last_error_at` to the failure time

#### Scenario: Success clears error state
- **WHEN** a feed with an `error_state` is fetched successfully (200 or 304)
- **THEN** its `error_state` and `last_error_at` are cleared

#### Scenario: Feed that never failed has no failure time
- **WHEN** a feed has never failed to fetch
- **THEN** its `last_error_at` is empty
