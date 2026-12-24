//! One made-up channel under every URL the tests need, shared by all crates.
//! It is also the channel of the fixtures in `test-fixtures/`.

/// The channel id.
pub const CHANNEL_ID: &str = "UCmetroFixtureChannel001";

/// The channel page.
pub const CHANNEL_PAGE: &str = "https://www.youtube.com/channel/UCmetroFixtureChannel001";

/// The canonical URL of the channel feed, under which it is stored.
pub const CHANNEL_FEED: &str =
    "https://www.youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";

/// Another URL of the channel feed, as a user could type it.
pub const CHANNEL_FEED_VARIANT: &str =
    "http://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001&foo=1";

/// The channel feed under a URL that Metro 0.1.0 stored as is.
pub const LEGACY_CHANNEL_FEED: &str =
    "https://youtube.com/feeds/videos.xml?channel_id=UCmetroFixtureChannel001";
