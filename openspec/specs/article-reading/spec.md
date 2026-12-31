# Article Reading Specification

## Purpose

Turns the web page of an entry into text that reads well in a terminal: fetching, decoding, extracting the article, and falling back to the feed's own text when the page is unavailable.

## Requirements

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

### Requirement: Whole page
Reading with the raw option SHALL render the whole page instead of the extracted article, for pages on which the extraction picks the wrong part, under the entry's own title and author. It SHALL NOT fall back to the feed's text: an entry without a link SHALL be a generic error, since it has no page, and so SHALL a link that is not an absolute `http` or `https` URL.

#### Scenario: Raw page keeps every part
- **WHEN** an entry is read with the raw option
- **THEN** the text also holds the menu and the footer of the page, and the title is the one of the entry

#### Scenario: Raw page cannot be fetched
- **WHEN** an entry with feed content is read with the raw option without network access
- **THEN** a network error is returned

#### Scenario: Raw entry without a link
- **WHEN** an entry with feed content whose link is blank is read with the raw option
- **THEN** a generic error says that the entry has no link, nothing is requested, and the entry stays unread

### Requirement: Page request limits
Fetching a page SHALL use the limits of autodiscovery: a 10 MiB body, 5 redirects, 15 seconds overall, and Metro's User-Agent. A response whose `Content-Type` names something other than HTML or XHTML SHALL be refused as not readable, before its body is downloaded; a response without a `Content-Type` SHALL be read as HTML.

#### Scenario: Server that does not answer
- **WHEN** the server keeps the connection open without answering
- **THEN** the page is reported as unavailable after 15 seconds at most

#### Scenario: PDF document
- **WHEN** the link leads to `application/pdf`
- **THEN** the page is not used, and the reason names the type

#### Scenario: PDF document over the size limit
- **WHEN** the link leads to an `application/pdf` document larger than 10 MiB
- **THEN** the reason names the type, not the size

### Requirement: Page encoding
A page SHALL be decoded with the encoding given by, in order: its byte order mark, the `charset` of its `Content-Type`, the encoding declared in its first 1,024 bytes by a `<meta>` tag, else by the XML declaration, UTF-8 if the whole page is valid UTF-8, and windows-1252 otherwise. An unknown or unsupported encoding name SHALL be ignored, and so SHALL UTF-16 declared in the page itself, since the declaration could not be read if it were true. Decoding SHALL never fail.

#### Scenario: Encoding from the header
- **WHEN** a page is served with `Content-Type: text/html; charset=iso-8859-1` and holds the byte `0xE9`
- **THEN** the text shows `é`

#### Scenario: Encoding declared in the page
- **WHEN** the header names no charset and the page starts with `<meta charset="shift_jis">`
- **THEN** its Japanese text is shown correctly

#### Scenario: Encoding in the XML declaration
- **WHEN** the header names no charset and an XHTML page without a `<meta>` encoding starts with `<?xml version="1.0" encoding="Shift_JIS"?>`
- **THEN** its Japanese text is shown correctly

#### Scenario: Page that wrongly declares UTF-16
- **WHEN** the header names no charset and a page in UTF-8 starts with `<meta charset="utf-16">`
- **THEN** it is decoded as UTF-8

#### Scenario: Undeclared legacy encoding
- **WHEN** a page declares nothing and is not valid UTF-8
- **THEN** it is decoded as windows-1252

### Requirement: Rendered text
The article SHALL be rendered at a given width with paragraphs, headings, lists, quotes, code blocks and simple tables kept distinct. Lines of code blocks SHALL NOT be reflowed. An image SHALL appear as `[image: <alt>]`, and an image without alternative text SHALL be left out. A line of a code block and any other text that does not fit the width SHALL be shown on a longer line rather than fail.

#### Scenario: Text is wrapped
- **WHEN** a long paragraph is rendered at 60 columns
- **THEN** none of its lines is longer than 60 columns

#### Scenario: Code block keeps its lines
- **WHEN** a code block holds indented lines
- **THEN** its line breaks and indentation are kept

#### Scenario: Long code line
- **WHEN** a line of a code block is longer than the width
- **THEN** it stays on one line

#### Scenario: Images
- **WHEN** the article holds an image with the alternative text "A map" and one without any
- **THEN** the text holds `[image: A map]` once, and nothing for the other image

### Requirement: Plain feed text
In a feed's text without any HTML element, line breaks SHALL be kept and character references SHALL be decoded. Only the tags of known HTML elements count: any other `<` SHALL be shown as it is.

#### Scenario: Character reference in a feed's plain text
- **WHEN** a feed's text without any HTML element holds `[&#8230;]`
- **THEN** the text shows `[…]`

#### Scenario: Less-than sign that starts no HTML tag
- **WHEN** a feed's text holds `Contact <jane@example.com> now`, a line break and `if x <y`
- **THEN** both lines are shown as they are

### Requirement: Numbered links
Each link of the article SHALL be marked with a number in the text, and the result SHALL list the absolute URL of each number in order. Relative links SHALL be resolved against the `<base>` of the page if it has one, else its final URL, or against the entry's link for the feed's text; one that cannot be resolved SHALL be shown without a number. A link without any text to show SHALL be left out and SHALL get no number.

#### Scenario: Link list
- **WHEN** an article holds two links, one of them relative
- **THEN** the text marks them `[1]` and `[2]`, and the list gives both absolute URLs in that order

#### Scenario: Page with its own base
- **WHEN** a page at `https://example.com/a/post` declares `<base href="/docs/">` and holds a link to `intro`
- **THEN** the list gives `https://example.com/docs/intro`, with the raw option or not

#### Scenario: Link around an image without alternative text
- **WHEN** a link holds nothing but an image without alternative text
- **THEN** neither the text nor the list holds it

### Requirement: Safe text
Text and links produced by reading SHALL hold no control character other than the line break, whether they come from a page or a feed, so that printing them cannot drive a terminal.

#### Scenario: Escape sequence in an article
- **WHEN** an article holds an ESC character, written as it is or as a character reference
- **THEN** the rendered text does not hold it

#### Scenario: Escape sequence in a link
- **WHEN** the address of a link holds a control character
- **THEN** the link list does not hold it

### Requirement: Hostile pages
HTML built to exhaust the reader, from a page or a feed, SHALL result in an error or in the feed's text, never in a crash. HTML of more than 200,000 nodes, 512 levels, 500,000 attributes, 1,000 attributes on one element or 16 MiB of attribute text, or that takes more than 5 seconds to parse, SHALL be refused as not readable, with the raw option too. The copies that the parser makes of unclosed elements count.

#### Scenario: Deeply nested page
- **WHEN** a page within the size limit nests tens of thousands of elements
- **THEN** reading ends without a crash, with the raw option or not

#### Scenario: Unclosed elements
- **WHEN** a page leaves thousands of formatting elements unclosed
- **THEN** it is refused before it uses up the memory

#### Scenario: Unclosed element with many or long attributes
- **WHEN** a page leaves a formatting element with thousands of attributes, or with a very long one, unclosed before thousands of paragraphs
- **THEN** it is refused before it uses up the memory, and reading ends without a crash

#### Scenario: Element with too many attributes
- **WHEN** one image of a page has 60,000 attributes
- **THEN** the page is refused, without the seconds that its extraction would take

### Requirement: Growth of addresses
A page whose relative addresses would add more than 16 MiB of text once absolute SHALL be refused as not readable. Addresses that are already absolute or hold their own data (`data:`) SHALL NOT count.

#### Scenario: Relative addresses that grow
- **WHEN** a page holds so many relative addresses that making them absolute would add more than 16 MiB
- **THEN** it is refused before it uses up the memory

#### Scenario: Addresses that do not grow
- **WHEN** a page holds many images whose addresses are already absolute or hold their own data
- **THEN** these addresses do not count, and the page is read

### Requirement: Growth of rendered text
A plain feed text of more than 200,000 lines, or HTML whose code and table lines would repeat more than 16 MiB of indentation, SHALL be refused as not readable. Once the tables of a page take more than 64 MiB of text, the next ones SHALL show their cells one below the other, without losing text.

#### Scenario: Plain feed text with too many lines
- **WHEN** a feed's text without any HTML element has more than 200,000 lines
- **THEN** it is refused before it uses up the memory

#### Scenario: Code behind nested lists
- **WHEN** a page holds millions of lines of code in nested lists with very large numbers
- **THEN** it is refused before it uses up the memory

#### Scenario: Tables that take too much text
- **WHEN** the tables of a page already take more than 64 MiB of text
- **THEN** the cells of the next tables are shown one below the other, and none of their text is lost

### Requirement: Simplified structures
Reading MAY simplify structures that no ordinary article needs: quotes and lists nested more than 8 deep MAY lose their indentation, headings nested more than 8 deep in other headings MAY be shown as ordinary text, and the content of `<template>` elements MAY be left out. These simplifications SHALL NOT remove any other text.

#### Scenario: Deeply nested quotes
- **WHEN** an article nests quotes more than 8 deep
- **THEN** the text of every quote is kept

### Requirement: Very long titles
The title of a page SHALL NOT be cut up to 1,000 bytes of UTF-8. A longer one SHALL be cut to this length at most, between two characters, and SHALL then end with "…", wherever the page gives it: its metadata, its `<title>` or its main heading. The page SHALL still be read.

#### Scenario: Very long title
- **WHEN** a page whose title has several megabytes, and which holds an article, is read or saved
- **THEN** its title is cut and ends with "…", and the article is given

#### Scenario: Ordinary long title
- **WHEN** a page declares a title of 300 characters
- **THEN** the title is whole

### Requirement: Headings of a page with a very long title
When the title of a page exceeds 1,000 bytes, no heading SHALL be dropped from the article for repeating it: a main heading that gives such a title SHALL stay whole. The comparison of the title with the headings SHALL NOT take longer because the title exceeds this limit, whatever its length and the number of headings.

#### Scenario: Very long main heading
- **WHEN** the main heading of a page gives a title of more than 1,000 bytes
- **THEN** the title is cut, and the article holds the whole heading

#### Scenario: Very long title and many headings
- **WHEN** a page with a title of several megabytes and thousands of headings is read or saved
- **THEN** the article is given, and the time to compare the title with the headings does not depend on the length of the title

#### Scenario: Heading that only holds a picture
- **WHEN** a page with a title of more than 1,000 bytes has a heading that holds a no-break space and a picture
- **THEN** the article holds the picture
