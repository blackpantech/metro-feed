# Spec Delta

## REMOVED Requirements

### Requirement: Schema freeze at v0.5 (M4)
**Reason**: 0.2.0 is published, and its databases never run v001 again, so an edit of v001 would not reach them.
**Migration**: Follow "Released migrations are frozen". Databases created by a published release upgrade through v002 on first use.

## ADDED Requirements

### Requirement: Released migrations are frozen
A migration SHALL be revisable in place (delete dev DB and re-migrate) only until a published release contains it. From then on it SHALL NOT change, and a schema change SHALL be a new migration with an upgrade path. v001 is in published releases, so it is frozen.

#### Scenario: Schema change before a release
- **WHEN** a schema change is needed while v002 is in no published release
- **THEN** v002.sql is edited directly; dev DBs are deleted and re-migrated

#### Scenario: Schema change after a release
- **WHEN** a schema change is needed and every existing migration has been published
- **THEN** a new migration is created; existing databases upgrade via migration

### Requirement: v002 schema for saved items and copies
The v002 migration SHALL add a table of saved items, a table of their copies and a table of the copies of entries, and SHALL NOT change the tables of v001. An item's normalized URL SHALL be unique. A folder that holds items SHALL NOT be deletable. Removing an item or an entry SHALL remove its copy, and removing an entry SHALL only clear the link of an item to it.

#### Scenario: Upgrade of a 0.2.0 database
- **GIVEN** a database at version 1 with folders, feeds and entries
- **WHEN** it is opened
- **THEN** it is at version 2, and its folders, feeds and entries are unchanged

#### Scenario: New database
- **WHEN** a new database is opened
- **THEN** v001 and v002 are applied, and `PRAGMA user_version` returns 2

#### Scenario: Folder with items
- **WHEN** a folder row that saved items refer to is deleted directly
- **THEN** the foreign key constraint refuses it

#### Scenario: Entry with a saved item
- **WHEN** an entry that a saved item refers to is deleted
- **THEN** the item remains, without a link to an entry

#### Scenario: Entry with a copy
- **WHEN** an entry that has a copy is deleted, directly or with its feed
- **THEN** its copy is deleted

### Requirement: Concurrent upgrades
When several processes open a database that needs a migration, each migration SHALL be applied once and no process SHALL fail because of the others, within the busy timeout.

#### Scenario: Two processes upgrade together
- **WHEN** two connections migrate the same version 1 database at the same time
- **THEN** both succeed, and the database is at version 2
