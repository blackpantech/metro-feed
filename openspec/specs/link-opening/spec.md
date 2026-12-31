# Link Opening Specification

## Purpose

Decides which links Metro hands to the default browser, which sites always open there instead of being rendered, and how a missing browser is reported.

## Requirements

### Requirement: Open an entry or a feed
Opening an entry SHALL open its link in the default browser, exactly as the feed published it. Opening a feed SHALL open the feed's site. An unknown ID SHALL be a not-found error, and an entry without a link SHALL be a generic error.

#### Scenario: Open an entry
- **WHEN** an entry whose link is `https://example.com/post?id=1#part` is opened
- **THEN** the browser receives that same URL

#### Scenario: Open a feed
- **WHEN** a feed is opened
- **THEN** the browser receives the feed's site URL

#### Scenario: Entry without a link
- **WHEN** an entry whose link is blank is opened
- **THEN** a generic error says that the entry has no link, and no browser is launched

### Requirement: Only web links are opened
Only absolute `http` and `https` URLs SHALL be handed to the browser. Any other link SHALL be refused with a generic error, because links come from remote feeds and another scheme could open a local file or start another program.

#### Scenario: Local file link
- **WHEN** an entry whose link is `file:///etc/passwd` is opened
- **THEN** the operation fails and nothing is launched

#### Scenario: Script link
- **WHEN** an entry whose link is `javascript:alert(1)` is opened
- **THEN** the operation fails and nothing is launched

### Requirement: Video sites open in the browser
Reading an entry whose link is on a video site SHALL open it in the browser instead of rendering it, without requesting the page, with the raw option too. The site SHALL be recognized from the URL alone. YouTube is recognized over `http` and `https` on `youtube.com`, `www.`, `m.` and `music.youtube.com`, `youtu.be` and `www.youtube-nocookie.com`. Any page of these hosts SHALL open in the browser, a playlist or a channel included.

#### Scenario: Read a video
- **WHEN** an entry whose link is `https://www.youtube.com/watch?v=abc` is read
- **THEN** the browser opens it, no page is requested, and no text is shown

#### Scenario: Read a Short
- **WHEN** an entry whose link is `https://www.youtube.com/shorts/abc` is read
- **THEN** the browser opens that same link

#### Scenario: Article about a video
- **WHEN** an entry on another host whose article embeds a video is read
- **THEN** the article is rendered

#### Scenario: Look-alike host
- **WHEN** an entry whose link is `https://youtube.com.example.org/watch?v=abc` is read
- **THEN** it is not treated as a video site

### Requirement: Wikipedia opens in the browser
Reading an entry whose link is on Wikipedia SHALL open it in the browser as for a video site, because the extraction loses sections of its articles. Wikipedia is recognized from the URL alone, over `http` and `https`, on `wikipedia.org` and all its subdomains.

#### Scenario: Read a Wikipedia article
- **WHEN** an entry whose link is `https://fr.m.wikipedia.org/wiki/Monnaie` is read
- **THEN** the browser opens it, and no page is requested

#### Scenario: Host that only ends like Wikipedia
- **WHEN** an entry whose link is `https://notwikipedia.org/wiki/Currency` is read
- **THEN** its page is requested and rendered

### Requirement: No browser available
When the browser cannot be launched, the operation SHALL fail with a generic error that contains the URL, so that it can be opened by hand, and SHALL leave the read state unchanged.

#### Scenario: Remote session without a browser
- **WHEN** a video is read on a machine where no browser can be launched
- **THEN** the error holds the video's URL, and the entry stays unread
