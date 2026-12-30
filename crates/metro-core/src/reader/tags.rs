//! Telling the HTML of a feed from its plain text.
//!
//! Nothing in a feed says which of the two a text is. The parser cannot tell
//! either: it takes any `<` followed by a letter for a tag, and
//! `<ann@example.com>` or `if x <y` would lose their text. Only the names of
//! real elements count here. A plain text such as `if a <b` is still taken for
//! HTML.

/// The elements of the HTML standard, with the two that hold a drawing or a
/// formula.
const ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "math",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "selectedcontent",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// The elements that were removed from HTML. Feeds still use some of them.
const OBSOLETE_ELEMENTS: &[&str] = &[
    "acronym",
    "applet",
    "basefont",
    "bgsound",
    "big",
    "blink",
    "center",
    "dir",
    "font",
    "frame",
    "frameset",
    "isindex",
    "keygen",
    "listing",
    "marquee",
    "menuitem",
    "multicol",
    "nextid",
    "nobr",
    "noembed",
    "noframes",
    "param",
    "plaintext",
    "rb",
    "rtc",
    "spacer",
    "strike",
    "tt",
    "xmp",
];

/// Return `true` when a text holds the start tag or the end tag of an HTML
/// element, finished or not.
pub(super) fn holds_html_tag(text: &str) -> bool {
    text.match_indices('<')
        .any(|(start, sign)| starts_with_name(&text[start + sign.len()..]))
}

/// Return `true` when what follows a `<` is the name of an element, alone or
/// after the `/` of an end tag.
///
/// The name ends where the parser ends it: `<b@c>` is no `<b>`.
fn starts_with_name(tag: &str) -> bool {
    let tag = tag.strip_prefix('/').unwrap_or(tag);
    let end = tag
        .find(|character: char| !character.is_ascii_alphanumeric())
        .unwrap_or(tag.len());
    let (name, rest) = tag.split_at(end);
    let is_name = |element: &&str| element.eq_ignore_ascii_case(name);
    (rest.is_empty() || rest.starts_with(['>', '/', ' ', '\t', '\n', '\r', '\u{c}']))
        && ELEMENTS.iter().chain(OBSOLETE_ELEMENTS).any(is_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tags_of_html_elements_count() {
        for text in [
            "a <br> b",
            "<BR/>",
            "</p>",
            "a</P >",
            "<a href='x'>",
            "<img\nsrc=x>",
            "<img\tsrc=x>",
            "<img\rsrc=x>",
            "<img\u{c}src=x>",
            "1 < 2 <y> <h2>",
            "<Font color=red>",
            "<center>",
            "x <b",
        ] {
            assert!(holds_html_tag(text), "{text:?}");
        }
    }

    #[test]
    fn test_other_signs_do_not_count() {
        for text in [
            "",
            "a < b",
            "<",
            "</",
            "<3",
            "<>",
            "< p>",
            "</ p>",
            "<jane@example.com>",
            "<b@example.com>",
            "<a.b>",
            "if a<b<c",
            "if x <y and more",
            "<https://example.com/p>",
            "<!-- p -->",
            "&lt;p&gt;",
            "p>",
        ] {
            assert!(!holds_html_tag(text), "{text:?}");
        }
    }
}
