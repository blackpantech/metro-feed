//! How much text the relative addresses of a page gain once they are absolute.
//!
//! Each of them then starts with a part of the address of the page. A `srcset`
//! can list millions of pictures, and a page can declare a very long address as
//! its `<base>`, so a page of a few megabytes would give gigabytes of
//! addresses. [`BaseAddress`] tells what an address would gain without building
//! it, so that the total can go through `document::check_added_text` before
//! anything is made absolute.
//!
//! The figures are upper bounds, as close as they can be without resolving the
//! address: a `..` in it removes a part of the base, which is counted here.

use std::iter;

use dom_query::Document;

/// The address that the relative ones of a page are resolved against.
#[derive(Debug)]
pub(super) struct BaseAddress {
    /// The whole address. Its path is never empty.
    text: String,
    /// Length of the scheme, with its colon.
    scheme: usize,
    /// Length of the scheme and the host.
    origin: usize,
    /// Length up to the last `/` of the path.
    directory: usize,
    /// Length up to the end of the path.
    path: usize,
}

impl BaseAddress {
    /// The base of the page found at the absolute address `url`: its `<base>`
    /// if it has one, else `url`.
    pub(super) fn of(document: &Document, url: &str) -> Self {
        let page = Self::new(url.to_string());
        match document.base_uri() {
            Some(base) => Self::new(format!("{}{base}", page.prefix(&base))),
            None => page,
        }
    }

    /// The parts of an absolute address.
    fn new(mut text: String) -> Self {
        let scheme = text.find(':').map_or(0, |colon| colon + 1);
        let host = text.find("://").map_or(scheme, |colon| colon + 3);
        let origin = text[host..]
            .find(['/', '?', '#'])
            .map_or(text.len(), |length| host + length);
        if !text[origin..].starts_with('/') {
            text.insert(origin, '/');
        }
        let path = text[origin..]
            .find(['?', '#'])
            .map_or(text.len(), |length| origin + length);
        let directory = text[..path].rfind('/').map_or(path, |slash| slash + 1);
        Self {
            text,
            scheme,
            origin,
            directory,
            path,
        }
    }

    /// The part of the base that goes in front of `address`. It is empty for an
    /// address that is already absolute.
    fn prefix(&self, address: &str) -> &str {
        let address = address.trim();
        let length = if is_absolute(address) {
            0
        } else if address.is_empty() {
            self.text.len()
        } else if address.starts_with("//") {
            self.scheme
        } else if address.starts_with('/') {
            self.origin
        } else if address.starts_with(['?', '#']) {
            self.path
        } else {
            self.directory
        };
        &self.text[..length]
    }

    /// How many bytes `address` gains at most once it is absolute.
    pub(super) fn growth(&self, address: &str) -> usize {
        self.prefix(address).len()
    }

    /// How many bytes the addresses of a `srcset` gain at most, all together.
    pub(super) fn srcset_growth(&self, srcset: &str) -> usize {
        srcset_addresses(srcset)
            .map(|address| self.growth(address))
            .fold(0, usize::saturating_add)
    }
}

/// Return `true` when `address` has a scheme (`https:`, `data:`, `mailto:`) with
/// something after it.
///
/// A scheme alone does not count: the search for the article takes `https://`
/// for a relative address.
fn is_absolute(address: &str) -> bool {
    address.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            && !rest.trim_start_matches([':', '/']).is_empty()
    })
}

/// The addresses of a `srcset`, without their widths or densities.
///
/// As in a browser, an address ends at a whitespace, so the commas inside it,
/// which are common in `data:` and in resized pictures, separate nothing.
fn srcset_addresses(srcset: &str) -> impl Iterator<Item = &str> {
    let mut rest = srcset;
    iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        if rest.is_empty() {
            return None;
        }
        let (address, tail) = rest
            .split_once(|c: char| c.is_ascii_whitespace())
            .unwrap_or((rest, ""));
        let alone = address.trim_end_matches(',');
        rest = if alone.len() < address.len() {
            tail
        } else {
            tail.split_once(',').map_or("", |(_, next)| next)
        };
        Some(alone)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The base of a page that declares `base`, found at `url`.
    fn base_of(base: &str, url: &str) -> BaseAddress {
        let document = Document::from(format!("<head><base href=\"{base}\"></head>"));
        BaseAddress::of(&document, url)
    }

    #[test]
    fn test_relative_address_gains_the_part_of_the_base_it_lacks() {
        let page = "https://blog.example/2026/tram.html?from=feed#top";
        let base = BaseAddress::of(&Document::default(), page);

        for (address, prefix) in [
            ("map.png", "https://blog.example/2026/"),
            (" map.png ", "https://blog.example/2026/"),
            ("a:b/map.png", ""),
            ("2:3/map.png", "https://blog.example/2026/"),
            ("https://", "https://blog.example/2026/"),
            ("/map.png", "https://blog.example"),
            ("//cdn.example/map.png", "https:"),
            ("?page=2", "https://blog.example/2026/tram.html"),
            ("#notes", "https://blog.example/2026/tram.html"),
            ("", page),
        ] {
            assert_eq!(base.prefix(address), prefix, "{address:?}");
            assert_eq!(base.growth(address), prefix.len(), "{address:?}");
        }
    }

    #[test]
    fn test_absolute_address_gains_nothing() {
        let base = BaseAddress::of(&Document::default(), "https://blog.example/a/b");

        for address in [
            "https://cdn.example/a,b.png",
            " HTTP://cdn.example/ ",
            "data:image/svg+xml,<svg viewBox='0 0 1 1'>",
            "mailto:ann@blog.example",
        ] {
            assert_eq!(base.growth(address), 0, "{address:?}");
        }
    }

    #[test]
    fn test_address_without_a_path_gains_a_slash() {
        for (url, prefix) in [
            ("https://blog.example", "https://blog.example/"),
            ("https://blog.example?a=b/c", "https://blog.example/"),
        ] {
            let base = BaseAddress::of(&Document::default(), url);
            assert_eq!(base.prefix("map.png"), prefix, "{url}");
        }
    }

    /// The declared base can itself be relative to the address of the page.
    #[test]
    fn test_declared_base_replaces_the_address_of_the_page() {
        let url = "https://blog.example/2026/tram.html";
        for (declared, prefix) in [
            ("https://cdn.example/x/", "https://cdn.example/x/"),
            ("/x/y", "https://blog.example/x/"),
            ("x/", "https://blog.example/2026/x/"),
            ("//cdn.example/x/", "https://cdn.example/x/"),
            ("", "https://blog.example/2026/"),
        ] {
            assert_eq!(
                base_of(declared, url).prefix("map.png"),
                prefix,
                "{declared:?}"
            );
        }
    }

    #[test]
    fn test_addresses_of_a_srcset_keep_their_commas() {
        for (srcset, addresses) in [
            ("", vec![]),
            (" , ,", vec![]),
            ("a.png", vec!["a.png"]),
            ("a.png 1x,b.png 2x", vec!["a.png", "b.png"]),
            ("a.png, b.png,\nc.png 3x", vec!["a.png", "b.png", "c.png"]),
            (
                "w_1,h_2/a.png 1x, w_3,h_4/b.png 2x",
                vec!["w_1,h_2/a.png", "w_3,h_4/b.png"],
            ),
            (
                "data:image/gif;base64,R0 1x, b.png 2x",
                vec!["data:image/gif;base64,R0", "b.png"],
            ),
        ] {
            let found: Vec<&str> = srcset_addresses(srcset).collect();
            assert_eq!(found, addresses, "{srcset:?}");
        }
    }

    #[test]
    fn test_growth_of_a_srcset_is_that_of_its_relative_addresses() {
        let base = BaseAddress::of(&Document::default(), "https://blog.example/");

        assert_eq!(
            base.srcset_growth("https://cdn.example/a,b.png 1x, /c.png 2x, d.png 3x"),
            "https://blog.example".len() + "https://blog.example/".len()
        );
    }
}
