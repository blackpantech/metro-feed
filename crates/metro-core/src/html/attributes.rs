//! Comparison of attribute values, as HTML and HTTP define it.

use scraper::node::Element;

/// Return `true` when the space-separated attribute `name` of `element`, such
/// as `rel`, contains `token`. The case is ignored.
pub(crate) fn has_token(element: &Element, name: &str, token: &str) -> bool {
    element.attr(name).is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|candidate| candidate.eq_ignore_ascii_case(token))
    })
}

/// Return `true` when a media type, from a `type` attribute or a
/// `Content-Type` header, is one of `supported`.
///
/// Parameters such as `; charset=utf-8` are ignored and the comparison is
/// case-insensitive, matching how HTTP media types are compared.
pub(crate) fn matches_media_type(value: &str, supported: &[&str]) -> bool {
    let media_type = value.split(';').next().map_or("", str::trim);
    supported
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(media_type))
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn test_has_token_compares_whole_tokens() {
        for (rel, expected) in [
            ("alternate", true),
            ("home\n ALTERNATE", true),
            ("alternate-page", false),
            ("", false),
        ] {
            let page = Html::parse_fragment(&format!("<link rel=\"{rel}\">"));
            let link = page
                .tree
                .values()
                .find_map(|node| node.as_element().filter(|element| element.name() == "link"))
                .unwrap();
            assert_eq!(has_token(link, "rel", "alternate"), expected, "{rel:?}");
            assert!(!has_token(link, "itemprop", "alternate"));
        }
    }

    #[test]
    fn test_matches_media_type_ignores_case_and_parameters() {
        let supported = ["application/rss+xml", "text/xml"];
        for (value, expected) in [
            ("application/rss+xml", true),
            ("Application/RSS+XML; charset=utf-8", true),
            (" text/xml ;charset=utf-8", true),
            ("text/html", false),
            ("application/rss", false),
            ("", false),
        ] {
            assert_eq!(matches_media_type(value, &supported), expected, "{value:?}");
        }
    }
}
