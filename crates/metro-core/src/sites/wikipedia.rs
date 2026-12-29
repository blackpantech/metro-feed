//! Wikipedia, whose articles lose sections when their text is extracted.

use ::url::Url;

/// Domain of the site. Each language has a subdomain, and so have its mobile
/// pages (`fr.m.wikipedia.org`).
const DOMAIN: &str = "wikipedia.org";

/// Return `true` when `url`, an `http(s)` URL, is on Wikipedia, in any
/// language.
pub(super) fn is_wikipedia_page(url: &Url) -> bool {
    url.host_str()
        .and_then(|host| host.strip_suffix(DOMAIN))
        .is_some_and(|subdomain| subdomain.is_empty() || subdomain.ends_with('.'))
}
