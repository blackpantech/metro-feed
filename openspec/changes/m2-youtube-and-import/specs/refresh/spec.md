# Spec Delta

## MODIFIED Requirements

### Requirement: Persist fetched feed metadata
The system SHALL update a feed's `kind` and `site_url` from the parsed feed on every 200 response (keeping the stored `site_url` when the feed declares none), and store the response's validators. A feed whose URL is a canonical YouTube channel feed SHALL get kind `youtube` instead of the parsed kind. A 304 response SHALL leave `kind`, `site_url`, and `title` unchanged.

#### Scenario: Kind and site URL follow the feed
- **WHEN** a feed stored with kind `rss` is refreshed and the server returns an Atom document
- **THEN** the feed's `kind` is updated to `atom` and its `site_url` to the document's alternate link

#### Scenario: YouTube feed keeps its kind
- **WHEN** a canonical YouTube channel feed is refreshed and the server returns its Atom document
- **THEN** the feed's `kind` stays `youtube`

#### Scenario: Stored YouTube feed with another kind is corrected
- **WHEN** a canonical YouTube channel feed stored with kind `atom` is refreshed with a 200 response
- **THEN** its `kind` becomes `youtube`
