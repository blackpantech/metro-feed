# Spec Delta

## MODIFIED Requirements

### Requirement: Delete folder
The system SHALL delete a folder. Deletion SHALL fail if the folder contains feeds, so that the schema cascade never removes subscriptions or entries, or if it contains saved items, archived ones included.

#### Scenario: Delete empty folder succeeds
- **WHEN** `delete_folder(id)` is called on an empty folder
- **THEN** the folder is removed

#### Scenario: Delete non-empty folder fails
- **WHEN** `delete_folder(id)` is called on a folder with feeds
- **THEN** the operation fails with an error indicating the folder is not empty, and nothing is deleted

#### Scenario: Delete a folder with saved items fails
- **WHEN** `delete_folder(id)` is called on a saved folder whose only item is archived
- **THEN** the operation fails with an error indicating the folder is not empty, and nothing is deleted

#### Scenario: Delete unknown folder fails
- **WHEN** `delete_folder(nonexistent_id)` is called
- **THEN** the operation fails with a not-found error

### Requirement: Default folder is protected
The system SHALL refuse to delete or rename the default folders, the `Unsorted` feed folder and the saved folder `Saved` (matched case-insensitively) with a generic error (exit code 1, the same kind as refusing a non-empty folder deletion) whose message identifies it as the default folder, and SHALL leave it unchanged. A saved folder named `Unsorted` and a feed folder named `Saved` are not default folders. Renaming another folder to one of these names SHALL be governed only by the name-conflict rule.

#### Scenario: Deleting the default folder is refused
- **WHEN** `delete_folder` is called on the `Unsorted` feed folder, even when it is empty
- **THEN** the operation fails with an error naming it as the default folder, and the folder still exists

#### Scenario: Renaming the default folder is refused
- **WHEN** `rename_folder` is called on the `Unsorted` feed folder
- **THEN** the operation fails with an error naming it as the default folder, and its name is unchanged

#### Scenario: Other folders are unaffected
- **WHEN** `delete_folder` or `rename_folder` is called on an empty feed folder "Tech"
- **THEN** the operation succeeds

#### Scenario: Renaming another folder to Unsorted conflicts
- **WHEN** `rename_folder(tech_id, "unsorted")` is called while the `Unsorted` feed folder exists
- **THEN** the operation fails with a conflict error

#### Scenario: The default saved folder is protected
- **WHEN** `delete_folder` or `rename_folder` is called on the saved folder `Saved`, even when it is empty
- **THEN** the operation fails with an error naming it as the default folder, and the folder is unchanged

#### Scenario: Feed folder named Saved
- **WHEN** `delete_folder` is called on an empty feed folder named "Saved"
- **THEN** the operation succeeds

## ADDED Requirements

### Requirement: Default Saved folder
The system SHALL create a `Saved` folder of kind `Saved` on first use, idempotently, together with the first item saved without a folder. If that item is not saved, the folder SHALL NOT be created either.

#### Scenario: Default folder created on first save
- **WHEN** a link is saved without a folder specified
- **THEN** the saved folder `Saved` is created (if it does not exist) and the item is in it

#### Scenario: Existing folder in another casing
- **WHEN** a saved folder "saved" already exists and a link is saved without a folder
- **THEN** the item goes to that folder, and no other one is created
