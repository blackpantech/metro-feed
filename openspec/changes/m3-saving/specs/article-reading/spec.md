# Spec Delta

## MODIFIED Requirements

### Requirement: Read an entry's article
Reading an entry SHALL fetch its page, unless its site opens in the browser (see link-opening) or it has a copy (see content-cache), extract the main article and render it as plain text. The result SHALL carry the article's title, its author, its text, its links, and whether the text comes from the page, from a copy or from the feed. The author SHALL be the one the feed gives for the entry, else the one the page names.

#### Scenario: Article is extracted from the page
- **GIVEN** an entry whose page holds an article between a menu and a footer
- **WHEN** the entry is read
- **THEN** the text holds the article, without the menu and the footer, and its source is the page

#### Scenario: Page has no title
- **WHEN** the page declares no title and has no main heading of more than four words
- **THEN** the entry's own title is shown

#### Scenario: Title from the main heading
- **WHEN** the page declares no title and its main heading has more than four words
- **THEN** that heading is shown as the title

#### Scenario: Author named by the feed and the page
- **WHEN** the feed and the page name different authors
- **THEN** the author given by the feed is shown

#### Scenario: Author named by the page only
- **WHEN** the feed gives no author and the article is read from its page, which names one
- **THEN** the author named by the page is shown

#### Scenario: Unknown entry
- **WHEN** an entry that does not exist is read
- **THEN** a not-found error is returned and nothing is requested

### Requirement: Fall back to the feed's text
When the page of an entry cannot be fetched, is not HTML, or holds no article, and the entry has no copy (see content-cache), reading SHALL show the entry's content from the feed, or else its summary, and SHALL report why the page was not used. An entry without a link SHALL be read from the feed's text without any request, except with the raw option (see "Whole page").

#### Scenario: No network
- **GIVEN** an entry for which the feed provided its content
- **WHEN** it is read without network access
- **THEN** the feed's content is shown, its source is the feed, and the reason names the network failure

#### Scenario: Summary only
- **WHEN** the page cannot be used and the feed provided a summary but no content
- **THEN** the summary is shown

#### Scenario: Entry without a link
- **WHEN** an entry whose link is blank is read
- **THEN** the feed's text is shown and nothing is requested

#### Scenario: Plain-text summary
- **WHEN** the feed's text holds no HTML element
- **THEN** its line breaks are kept

#### Scenario: Script-driven page
- **WHEN** the page only holds a loading message or a menu, and the feed provided text
- **THEN** the feed's text is shown, and the reason says that the page holds no readable article

### Requirement: Unreadable entry
When neither the page nor the feed gives any text, and the entry has no copy (see content-cache), reading SHALL fail with the error of the page (network error for a failed request, generic error for a page without an article or a link that is not an absolute `http` or `https` URL) and SHALL suggest opening the entry in the browser, except for such a link. An entry with neither a link nor any text SHALL be a generic error.

#### Scenario: Offline without feed text
- **WHEN** an entry without content or summary is read without network access
- **THEN** a network error suggests `metro open` with the entry's ID

#### Scenario: Page without an article
- **WHEN** the page is only a script-driven shell and the feed provided no text
- **THEN** a generic error says that the page holds no readable article

#### Scenario: Link that is not a web address
- **WHEN** an entry whose link is `file:///etc/passwd` is read and the feed provided no text
- **THEN** a generic error says that the link is not a web address, without suggesting `metro open`, and nothing is requested
