# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
