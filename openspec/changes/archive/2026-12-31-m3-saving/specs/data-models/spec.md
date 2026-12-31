# Spec Delta

## ADDED Requirements

### Requirement: Saved item model
The system SHALL define a saved item with its typed ID, URL as given, title, kind (`article` or `video`), folder ID, read state, archived state, time of saving (Unix timestamp), and the ID of the entry it came from, if any. In JSON, field names SHALL be snake_case, the kind a lowercase string, and IDs their prefixed strings.

#### Scenario: Saved item as JSON
- **WHEN** an item saved from entry e4031 is serialized
- **THEN** the object holds `"id":"s88"`, `"kind":"article"` and `"source_entry_id":"e4031"`

#### Scenario: Item without an entry
- **WHEN** an item saved from a URL is serialized
- **THEN** its `source_entry_id` is `null`
