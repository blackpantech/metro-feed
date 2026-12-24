# YouTube Resolution Specification

## Purpose

Turns what a user types for a YouTube channel (a channel URL, an `@handle`, a legacy `/c/`, `/user/` or `/<name>` name, or a raw `UC…` id) into the channel's canonical feed URL, resolving names to channel ids from the public channel page when needed.

## Requirements

### Requirement: Channel id format
A YouTube channel id SHALL be `UC` followed by exactly 22 characters from `[A-Za-z0-9_-]` (24 characters in total). The id is case-sensitive and SHALL be kept exactly as given.

#### Scenario: Valid channel id
- **WHEN** `UCmetroFixtureChannel001` is validated
- **THEN** it is accepted as a channel id, with its case preserved

#### Scenario: Wrong length or characters
- **WHEN** a 23- or 25-character `UC…` string, a string with a character outside `[A-Za-z0-9_-]`, `UC` alone, or a string not starting with `UC` is validated
- **THEN** it is rejected as a channel id

### Requirement: Channel input classification
The system SHALL classify YouTube input without network access as a channel id (a bare `UC…` id, a `/channel/UC…` URL, or a channel feed URL), a handle (`@name` or a `/@name` URL), a legacy name (`/c/<name>`, `/user/<name>` or `/<name>` URL), an unsupported YouTube page, or non-YouTube input.

#### Scenario: Channel URL variants yield the same id
- **WHEN** `https://m.youtube.com/channel/UC…/videos`, `http://youtube.com/channel/UC…` and `https://www.youtube.com/channel/UC…?si=x` are classified
- **THEN** each is a channel id input carrying the same `UC…` id

#### Scenario: URL without a scheme
- **WHEN** `youtube.com/@foo` or `www.youtube.com/channel/UC…` is classified
- **THEN** it is classified as the same URL with `https://`

#### Scenario: Channel feed URL is channel id input
- **WHEN** `http://youtube.com/feeds/videos.xml?channel_id=UC…` is classified
- **THEN** it is a channel id input carrying that `UC…` id

#### Scenario: Handle forms
- **WHEN** `@foo` or `https://www.youtube.com/@foo/featured` is classified
- **THEN** it is a handle input for `foo`

#### Scenario: Percent-encoded handle
- **WHEN** `@caf%C3%A9`, `@café` or `https://www.youtube.com/@caf%C3%A9` is classified
- **THEN** it is a handle input for `café`

#### Scenario: Legacy names
- **WHEN** `https://www.youtube.com/c/foo` or `https://www.youtube.com/user/foo` is classified
- **THEN** it is a legacy name input for `foo`

#### Scenario: Name directly after the host
- **WHEN** `https://www.youtube.com/foo` or `https://www.youtube.com/foo/videos` is classified
- **THEN** it is a legacy name input for `foo`, while a known page of the site (`/results`, `/feed`) or a path followed by anything else than a channel tab (`/embed/<id>`) is an unsupported page

#### Scenario: Non-YouTube input
- **WHEN** `https://example.com/feed.xml` is classified
- **THEN** it is non-YouTube input, left to the regular feed and autodiscovery path

#### Scenario: Malformed channel input
- **WHEN** an empty string, `@` alone, `UC` alone, or `https://youtube.com/channel/` without an id is given as YouTube input
- **THEN** it is a usage error (exit code 2)

### Requirement: Unsupported YouTube pages
A YouTube page that is not a channel, such as a video page (`watch?v=`), a `youtu.be` link, a Short (`/shorts/<id>`), a playlist page (`playlist?list=`) or the homepage, SHALL be rejected as a usage error (exit code 2) with a hint naming the accepted channel forms, before any network access. A YouTube playlist feed URL given directly SHALL keep the regular feed behaviour.

#### Scenario: Video page is rejected
- **WHEN** `https://youtu.be/xyz` or `https://www.youtube.com/watch?v=xyz` is given as subscription input
- **THEN** a usage error with a hint is returned and no request is made

#### Scenario: Playlist feed URL is a regular feed
- **WHEN** `https://www.youtube.com/feeds/videos.xml?playlist_id=PL…` is given as subscription input
- **THEN** it is handled as a regular feed URL, not canonicalized, and keeps the parsed kind

### Requirement: Canonical channel feed URL
The feed of a channel SHALL be `https://www.youtube.com/feeds/videos.xml?channel_id=<id>`. Any YouTube channel feed URL variant (http or https, `youtube.com`, `www.` or `m.` host, extra query parameters, parameter order) SHALL map to that canonical URL, and the channel id SHALL be recoverable from it.

#### Scenario: Feed URL variants canonicalize
- **WHEN** `http://youtube.com/feeds/videos.xml?foo=1&channel_id=UC…` is canonicalized
- **THEN** the result is `https://www.youtube.com/feeds/videos.xml?channel_id=UC…`

#### Scenario: Channel id recovered from a feed URL
- **WHEN** the channel id of a canonical channel feed URL is requested
- **THEN** the `UC…` id of its `channel_id` parameter is returned

#### Scenario: Channel page URL
- **WHEN** the channel page of a channel id is requested
- **THEN** it is `https://www.youtube.com/channel/<id>`

### Requirement: Handle and legacy name resolution
Resolving a handle or legacy name SHALL make exactly one request to the channel page, following redirects, with the limits of autodiscovery (15 seconds in total), and SHALL send the consent cookie `SOCS=CAI` with the regular User-Agent. The name SHALL be percent-encoded in the page URL.

#### Scenario: One request with the consent cookie
- **WHEN** `@foo` is resolved against a channel page carrying its channel id
- **THEN** that id is returned after exactly one request, which carries `Cookie: SOCS=CAI`

#### Scenario: Consent round trip is followed
- **WHEN** the channel page request is redirected to a consent URL that redirects back to the channel page
- **THEN** the id is read from the final channel page

### Requirement: Channel id markers and their order
The channel id SHALL be read from the first of these page markers that holds a valid channel id: the canonical link (`/channel/<id>` path), the `itemprop="identifier"` meta, the RSS alternate link (`channel_id` parameter), then the `externalId` key of the inline page data. A marker holding an invalid value SHALL be skipped. Markers anywhere in the document SHALL be found.

#### Scenario: First valid marker wins
- **WHEN** a page carries the canonical link and the other markers
- **THEN** the id of the canonical link is returned

#### Scenario: Later marker used when earlier ones are missing
- **WHEN** a page carries only the RSS alternate link, or only the `externalId` key
- **THEN** the id is still found

#### Scenario: Invalid marker value is skipped
- **WHEN** the canonical link holds a value that is not a valid channel id and a later marker holds a valid one
- **THEN** the later marker's id is returned

#### Scenario: Markers after the head and at the end of a large page
- **WHEN** the link and meta markers appear after the end of the document head and the `externalId` key appears near the end of a multi-megabyte page
- **THEN** the id is still found

### Requirement: Other channel ids are never used
Ids appearing under other keys of the inline page data, such as `browseId` (featured and related channels) or `channelId`, and `UC…`-shaped substrings elsewhere in the page SHALL never be returned as the channel id.

#### Scenario: Only decoy ids on the page
- **WHEN** a page's only `UC…` values are under `browseId` or `channelId` keys or inside an encoded blob
- **THEN** resolution fails with the not-found error and its `UC…` hint

### Requirement: Resolution errors
An unknown handle or name (HTTP 404), a successful response whose final URL is on `consent.youtube.com`, or a page without a usable marker SHALL be a not-found error (exit code 3) whose message suggests passing the channel's `UC…` id instead. Transport failures, timeouts and other HTTP errors SHALL be network errors (exit code 4).

#### Scenario: Unknown handle
- **WHEN** a handle is resolved and the channel page answers 404
- **THEN** a not-found error suggesting the `UC…` id is returned

#### Scenario: Consent wall
- **WHEN** the channel page request ends on a `consent.youtube.com` URL with a successful status
- **THEN** a not-found error suggesting the `UC…` id is returned, whatever the page holds, while an error status other than 404 there is a network error

#### Scenario: Server error or timeout
- **WHEN** the channel page answers 500, or the request times out
- **THEN** a network error is returned

#### Scenario: Empty or oversized body
- **WHEN** the channel page body is empty, or larger than the response size cap
- **THEN** a not-found error is returned for the empty page and a network error for the oversized one
