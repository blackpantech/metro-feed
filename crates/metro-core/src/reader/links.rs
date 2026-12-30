//! The addresses of the links of a document.

use ::url::Url;
use dom_query::Document;

use super::{address::BaseAddress, document};
use crate::MetroError;

/// Makes the addresses of the links of one document absolute.
///
/// The URL parser writes every address it returns, so none of them holds a
/// control character: it removes tabs and line breaks, and encodes the others
/// (an ESC becomes `%1B`).
pub(super) struct LinkResolver {
    /// What relative addresses are resolved against. `None` when nothing tells.
    base: Option<Url>,
    /// The same base, to count what the addresses gain.
    address: BaseAddress,
    /// How many bytes the relative addresses gained so far.
    growth: usize,
}

impl LinkResolver {
    /// The resolver of a `document` found at `url`.
    ///
    /// As in a browser, the `<base>` of the document replaces `url`, against
    /// which it is itself resolved. One that gives no usable address is ignored.
    pub(super) fn new(document: &Document, url: Option<&str>) -> Self {
        let page = url.and_then(|url| Url::parse(url).ok());
        let declared = document
            .base_uri()
            .and_then(|base| Url::options().base_url(page.as_ref()).parse(&base).ok())
            .filter(|base| !base.cannot_be_a_base());
        Self {
            address: BaseAddress::of(document, url.unwrap_or_default()),
            base: declared.or(page),
            growth: 0,
        }
    }

    /// The absolute address of a link, or `None` when it cannot be resolved.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] once the relative addresses resolved so far have
    /// gained more text than `document::check_added_text` allows.
    pub(super) fn resolve(&mut self, link: &str) -> Result<Option<String>, MetroError> {
        if self.base.is_some() {
            self.growth = self.growth.saturating_add(self.address.growth(link));
            document::check_added_text("relative addresses", self.growth)?;
        }
        let url = Url::options().base_url(self.base.as_ref()).parse(link);
        Ok(url.ok().map(String::from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://example.com/a/post";

    /// Resolve `link` in a page with this `<head>`, found at `url`.
    fn resolve(head: &str, url: Option<&str>, link: &str) -> Option<String> {
        let document = document::parse(head).unwrap();
        LinkResolver::new(&document, url).resolve(link).unwrap()
    }

    #[test]
    fn test_relative_links_are_resolved_against_the_page() {
        for (link, expected) in [
            ("intro", "https://example.com/a/intro"),
            (" ../intro ", "https://example.com/intro"),
            ("//cdn.example/x", "https://cdn.example/x"),
            ("?page=2", "https://example.com/a/post?page=2"),
            ("#notes", "https://example.com/a/post#notes"),
            ("https://other.example", "https://other.example/"),
            ("mailto:ann@example.com", "mailto:ann@example.com"),
            ("javascript:go()", "javascript:go()"),
        ] {
            assert_eq!(resolve("", Some(PAGE), link).as_deref(), Some(expected));
        }
    }

    #[test]
    fn test_declared_base_replaces_the_address_of_the_page() {
        for (base, url, expected) in [
            ("/docs/", Some(PAGE), Some("https://example.com/docs/intro")),
            (
                "https://b.example/x/",
                None,
                Some("https://b.example/x/intro"),
            ),
            // These give no usable base.
            ("https://[", Some(PAGE), Some("https://example.com/a/intro")),
            ("data:,x", Some(PAGE), Some("https://example.com/a/intro")),
            ("/docs/", None, None),
        ] {
            let head = format!("<base href='{base}'>");
            assert_eq!(resolve(&head, url, "intro").as_deref(), expected, "{base}");
        }
    }

    #[test]
    fn test_only_absolute_links_resolve_without_a_base() {
        for url in [None, Some(""), Some("not an address")] {
            assert_eq!(resolve("", url, "/intro"), None);
            assert_eq!(resolve("", url, "https://["), None);
            assert_eq!(
                resolve("", url, "https://b.example/").as_deref(),
                Some("https://b.example/")
            );
        }
    }

    #[test]
    fn test_addresses_hold_no_control_character() {
        let controls: String = ('\0'..='\u{9f}').filter(|c| c.is_control()).collect();
        for link in [
            format!("/a{controls}b?c{controls}d#e{controls}f"),
            format!("mailto:a{controls}b"),
            format!("other://host/{controls}"),
        ] {
            let url = resolve("", Some(PAGE), &link).unwrap();
            assert!(!url.contains(char::is_control), "{url:?}");
            assert!(url.contains("%1B") && url.contains("%C2%9B"), "{url:?}");
        }
    }

    #[test]
    fn test_growth_of_relative_addresses_is_limited() {
        let page = format!("https://example.com/{}/", "x".repeat(1024 * 1024));
        let mut links = LinkResolver::new(&document::parse("").unwrap(), Some(&page));

        for _ in 0..15 {
            assert!(links.resolve("a").unwrap().is_some());
        }
        assert!(links.resolve("https://b.example/").unwrap().is_some());
        let error = links.resolve("a").unwrap_err();
        assert!(error.to_string().contains("would grow"), "{error}");
    }
}
