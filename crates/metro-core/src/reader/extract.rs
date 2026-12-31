//! Finding the article of a page.
//!
//! `dom_smoothie`, a port of the reader view of Firefox, does the search: it
//! gives a score to each block of the page, and drops the menus, the footer and
//! the other blocks around the best one. Five of its habits are corrected here:
//!
//! - It gives an article for every page that holds some text. A page that its
//!   script fills would give "Loading..." or a menu, and hide the text that the
//!   feed provides. Its own quick check of the paragraphs of the page comes
//!   first, and tells these pages apart. A genuine post of one sentence fails
//!   this check too.
//! - It drops a heading whose `id` or `class` holds a word such as "comment",
//!   which it takes for the comments of readers. In a heading, an `id` is often
//!   made from its text, so it says nothing: both attributes are removed first.
//! - It merges a block that holds nothing but another block into it, with its
//!   attributes, one level after the other. A table of one cell becomes a block
//!   too, with the attributes of the cell, and so does a paragraph that holds
//!   two line breaks in a row. The time this takes grows with the square of the
//!   number of attributes merged, so 500 nested blocks of 1,000 attributes, or
//!   many chains of blocks with 50 each, would take from seconds to minutes. A
//!   block with more attributes than any real one loses them first, and so does
//!   a block whose attributes would add up to too many with those of the blocks
//!   around it. They only serve to guess whether the block is part of the
//!   article, or names its author.
//! - It reads every description of the page in JSON-LD until one is of use.
//!   When one has both a name and a headline, it looks for the title of the
//!   page again and compares it with them, which takes a time that grows with
//!   the size of the page. Thousands of descriptions without any use, in a page
//!   of a few megabytes, would take minutes. Only the first ones are kept, and
//!   they are read once: ten of them take about 2 seconds in a page of 10 MiB. A
//!   real page has a few, and one that describes its article after ten others
//!   still has the title and the author of its other metadata.
//! - It compares the title of the page with each main heading and subheading, in
//!   up to four passes, to drop the one that repeats it. The time this takes
//!   grows with the length of the title and with the number of headings: a title
//!   of 5 MB and a thousand headings would take 40 seconds. A title longer than
//!   any real one is therefore cut, and the search does not compare it. It can
//!   come from the `<title>`, from several `<meta>`, from JSON-LD or from a
//!   heading, so its length is not checked in these places but once it is
//!   chosen. The search is then given a title that no heading repeats. The page
//!   is still read, and no heading is dropped: the article keeps the whole of
//!   the one that gives the title.
//!
//! For the last two, the title and the author of every page are read before the
//! search, which is then told not to read the descriptions again. It finds the
//! title to compare in a `<meta>` that it prefers to all the others, and learns
//! from another one that the page names its author. Without it, the search would
//! take an author from the text, and remove it from there.
//!
//! It also makes the addresses of links and pictures absolute, which can turn a
//! page of a few megabytes into gigabytes (see `address`). What they gain is
//! checked first.
//!
//! The title of a page does not depend on its article: a home page has one too.
//! [`page_title`] gives it alone, by the rules of `dom_smoothie` that also give
//! [`ExtractedArticle::title`]. Both read the page through `parse_page`, so
//! that they see the same descriptions.

use dom_query::{Document, NodeRef};
use dom_smoothie::{Config, Metadata, Readability};

use super::{
    address::BaseAddress,
    document::{self, HEADINGS},
};
use crate::{MetroError, parse};

/// Elements whose attributes can hold the addresses of pictures, sounds and
/// videos.
const MEDIA: &[&str] = &["img", "picture", "figure", "video", "audio", "source"];

/// Those of [`MEDIA`] for which the search looks for a picture in every
/// attribute.
const PICTURES: &[&str] = &["img", "picture", "figure"];

/// What the search takes for the end of the name of a picture.
const PICTURE_EXTENSIONS: &[&str] = &[".jpg", ".jpeg", ".png", ".webp", ".avif", ".gif"];

/// Elements that the search merges when one holds nothing but the other. The
/// only cell of a table, and a paragraph that holds two line breaks in a row,
/// become a `<div>` before that.
const BLOCKS: &[&str] = &["div", "section", "td", "p"];

/// How many attributes one of the [`BLOCKS`] can have: with more, it loses them
/// all. The elements of a real page have 11 at most.
const MAX_BLOCK_ATTRIBUTES: usize = 50;

/// How many attributes [`BLOCKS`] inside one another can have together, since
/// merging them can put all of these on one element. The block that would exceed
/// this loses its own. The 25 nested elements of the deepest real page measured,
/// with 11 attributes each, would have 275.
const MAX_BRANCH_ATTRIBUTES: usize = 1_000;

/// The descriptions of a page in JSON-LD, as the search selects them.
const DESCRIPTIONS: &str = r#"script[type="application/ld+json"]"#;

/// How many of the [`DESCRIPTIONS`] of a page are kept.
const MAX_DESCRIPTIONS: usize = 10;

/// How long the title of a page can be, in bytes: beyond it, it is cut. A whole
/// message of a social network, which some sites give as a title, fits in it.
/// With as many headings as a page can have, such a title takes 7 seconds.
const MAX_TITLE_BYTES: usize = 1_000;

/// What replaces the end of a title that is cut.
const CUT_MARK: &str = "\u{2026}";

/// What the search is given for a value that it must not use. This character is
/// reserved for the internal use of programs, so no real heading holds it. A
/// blank value would not do: a heading that only holds a picture and a
/// no-break space would repeat it, and be dropped with its picture.
const PLACEHOLDER: &str = "\u{ffff}";

/// The `<meta>` that the search prefers for the title of a page.
const TITLE_KEY: &str = "dc:title";

/// The `<meta>` that the search prefers for the author of a page.
const AUTHOR_KEY: &str = "dc:creator";

/// The article of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedArticle {
    /// Title of the page. Never blank. One of more than [`MAX_TITLE_BYTES`] is
    /// cut, and then ends with "…".
    ///
    /// It is the one of its metadata (`og:title`, for example), or else its
    /// `<title>`. A `<title>` with a separator or a colon may lose the name of
    /// the site or another prefix: "Rust 1.99: what is new in the release" gives
    /// "what is new in the release".
    ///
    /// Without them, or when a `<title>` with neither of these has fewer than 15
    /// or more than 150 characters, the main heading takes its place if it has
    /// more than four words.
    pub(crate) title: Option<String>,
    /// Who wrote the article, as the page says it. Never blank.
    pub(crate) byline: Option<String>,
    /// The article alone, as HTML. Its links are absolute, except those to a
    /// part of the same page (`#notes`).
    pub(crate) html: String,
}

/// Find the article in the `html` of a page.
///
/// `url` is the address of the page after redirects: the relative links of the
/// article are resolved against it.
///
/// # Errors
///
/// [`MetroError::Generic`] when the page holds no readable article, when its
/// HTML goes beyond the limits of `document::parse`, before or after its links
/// are made absolute, or when `url` is not absolute.
pub(crate) fn extract_article(html: &str, url: &str) -> Result<ExtractedArticle, MetroError> {
    let document = parse_page(html)?;
    remove_harmful_attributes(&document);
    check_addresses(&document, url)?;
    let mut page = Readability::with_document(document, Some(url), None)
        .map_err(|error| MetroError::Generic(format!("cannot read {url}: {error}")))?;
    if !page.is_probably_readable() {
        return Err(no_article());
    }
    let Metadata { title, byline, .. } = read_metadata(&mut page);
    let article = page.parse().map_err(|_| no_article())?;
    // The search looks for an author in the text when the page declares none.
    let byline = byline.or(article.byline);
    Ok(ExtractedArticle {
        title: cut_title(&title),
        byline: parse::non_blank(byline.as_deref()).map(str::to_owned),
        html: article.content.to_string(),
    })
}

/// Find the title of a page, which may hold no article.
///
/// It is the one that [`extract_article`] gives for a page with an article, see
/// [`ExtractedArticle::title`]. `None` when the page has no title, and never
/// blank.
///
/// # Errors
///
/// [`MetroError::Generic`] when the HTML goes beyond the limits of
/// `document::parse`.
pub(crate) fn page_title(html: &str) -> Result<Option<String>, MetroError> {
    // The address of the page plays no part in its title.
    let page = Readability {
        doc: parse_page(html)?,
        doc_url: None,
        config: Config::default(),
    };
    let Metadata { title, .. } = page.get_article_metadata(page.parse_json_ld());
    Ok(cut_title(&title))
}

/// Read the title and the author that a page declares, and prepare the page so
/// that the search does not look for them again (see the module documentation).
///
/// The search compares the same title with the headings as it would have found,
/// unless it is longer than [`MAX_TITLE_BYTES`].
fn read_metadata(page: &mut Readability) -> Metadata {
    let metadata = page.get_article_metadata(page.parse_json_ld());
    page.config.disable_json_ld = true;
    let compared = match parse::non_blank(Some(&metadata.title)) {
        // The search decodes the character references of a `<meta>`.
        Some(title) if title.len() <= MAX_TITLE_BYTES => title.replace('&', "&amp;"),
        _ => PLACEHOLDER.to_owned(),
    };
    declare(&page.doc, TITLE_KEY, &compared);
    if metadata.byline.is_some() {
        declare(&page.doc, AUTHOR_KEY, PLACEHOLDER);
    }
    metadata
}

/// The title of a page without the spaces around it. Beyond [`MAX_TITLE_BYTES`],
/// only its start is kept, with a mark for what is missing, in this length at
/// most. `None` for a blank title.
fn cut_title(title: &str) -> Option<String> {
    let title = parse::non_blank(Some(title))?;
    if title.len() <= MAX_TITLE_BYTES {
        return Some(title.to_owned());
    }
    let end = title.floor_char_boundary(MAX_TITLE_BYTES - CUT_MARK.len());
    Some(format!("{}{CUT_MARK}", title[..end].trim_end()))
}

/// Add a `<meta>` to a page, after all of its own: the search keeps the last one
/// of each `key`, unless its `content` is blank.
fn declare(document: &Document, key: &str, content: &str) {
    let meta = document.tree.new_element("meta");
    meta.set_attr("name", key);
    meta.set_attr("content", content);
    document.root().append_child(&meta);
}

/// Parse a page, and remove its [`DESCRIPTIONS`] beyond the first
/// [`MAX_DESCRIPTIONS`] (see the module documentation).
///
/// # Errors
///
/// Those of `document::parse`.
fn parse_page(html: &str) -> Result<Document, MetroError> {
    let document = document::parse(html)?;
    for description in document
        .select(DESCRIPTIONS)
        .nodes()
        .iter()
        .skip(MAX_DESCRIPTIONS)
    {
        description.remove_from_parent();
    }
    Ok(document)
}

/// Remove the `id` and the `class` of every heading, and the attributes of the
/// blocks that have too many, alone or with the blocks around them (see the
/// module documentation).
fn remove_harmful_attributes(document: &Document) {
    // Each node waits with the number of attributes of the blocks around it.
    let mut pending = vec![(document.root(), 0)];
    while let Some((node, mut enclosing)) = pending.pop() {
        if document::has_any_name(&node, HEADINGS) {
            node.remove_attrs(&["id", "class"]);
        } else if document::has_any_name(&node, BLOCKS) {
            let own = node.element_ref().map_or(0, |element| element.attrs.len());
            if own > MAX_BLOCK_ATTRIBUTES || enclosing + own > MAX_BRANCH_ATTRIBUTES {
                node.remove_all_attrs();
            } else {
                enclosing += own;
            }
        }
        pending.extend(
            node.element_children()
                .into_iter()
                .map(|child| (child, enclosing)),
        );
    }
}

/// Refuse a page whose addresses would take too much room once the search has
/// made them absolute.
fn check_addresses(document: &Document, url: &str) -> Result<(), MetroError> {
    let base = BaseAddress::of(document, url);
    // Without a `<base>`, a link to a part of the page stays as it is.
    let keeps_fragments = document.base_uri().is_none();
    let growth = document
        .root()
        .descendants_it()
        .map(|node| {
            if document::has_any_name(&node, MEDIA) {
                media_growth(&node, &base)
            } else if node.has_name("a") {
                node.attr("href")
                    .filter(|link| !(keeps_fragments && link.starts_with('#')))
                    .map_or(0, |link| base.growth(&link))
            } else {
                0
            }
        })
        .fold(0, usize::saturating_add);
    document::check_added_text("relative addresses", growth)
}

/// How many bytes the addresses of a picture, a sound or a video gain at most.
///
/// The search makes the `src`, the `poster` and the `srcset` absolute. Before
/// that, since pages keep the address of a picture in another attribute until a
/// script loads it, any attribute that names a picture can replace the `src` or
/// the `srcset` of an image. That of a `<figure>` goes to a new image instead.
/// Only one attribute ends up in each place: the one that gains the most counts.
fn media_growth(node: &NodeRef<'_>, base: &BaseAddress) -> usize {
    let is_picture = document::has_any_name(node, PICTURES);
    let (mut src, mut srcset, mut poster) = (0, 0, 0);
    let (mut found_src, mut found_srcset) = (0, 0);
    for attribute in node.attrs() {
        let value = attribute.value.as_ref();
        match attribute.name.local.as_ref() {
            "src" => src = base.growth(value),
            "srcset" => srcset = base.srcset_growth(value),
            "poster" => poster = base.growth(value),
            _ => {}
        }
        if is_picture {
            match pictures_named(value) {
                Named::Nothing => {}
                Named::Address => found_src = found_src.max(base.growth(value)),
                Named::Srcset => found_srcset = found_srcset.max(base.srcset_growth(value)),
            }
        }
    }
    let places = if node.has_name("figure") {
        [src, srcset, found_src.max(found_srcset), poster]
    } else {
        [src.max(found_src), srcset.max(found_srcset), 0, poster]
    };
    places.into_iter().fold(0, usize::saturating_add)
}

/// What the search takes the value of an attribute for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// It names no picture.
    Nothing,
    /// The address of one picture.
    Address,
    /// A `srcset`: the name of a picture comes before a width or a density.
    Srcset,
}

/// Tell whether the search can take `value` for the address of a picture, or for
/// a `srcset`.
fn pictures_named(value: &str) -> Named {
    let value = value.to_ascii_lowercase();
    let mut named = Named::Nothing;
    for extension in PICTURE_EXTENSIONS {
        for (start, _) in value.match_indices(extension) {
            named = Named::Address;
            if let [space, digit, ..] = value.as_bytes()[start + extension.len()..]
                && space.is_ascii_whitespace()
                && digit.is_ascii_digit()
            {
                return Named::Srcset;
            }
        }
    }
    named
}

/// The error of a page without an article, or whose article shows nothing.
pub(super) fn no_article() -> MetroError {
    MetroError::Generic("the page holds no readable article".to_string())
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;
    use crate::reader::samples::{self, PARAGRAPH};

    const URL: &str = "https://blog.example/2026/tram.html";

    /// The article of a page whose `<head>` and `<body>` hold these.
    fn extract(head: &str, body: &str) -> ExtractedArticle {
        let page = format!("<!DOCTYPE html><html><head>{head}</head><body>{body}</body></html>");
        extract_article(&page, URL).unwrap()
    }

    /// Assert that a page is refused because it holds no article.
    fn assert_no_article(page: &str) {
        let error = extract_article(page, URL).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message == "the page holds no readable article"),
            "{error:?} for {page:?}"
        );
        assert_eq!(error.exit_code(), 1);
    }

    #[test]
    fn test_title_and_byline_are_those_the_page_declares() {
        let article = extract(
            "<title> The first tram </title><meta name=author content=' Ann Fixture '>",
            PARAGRAPH,
        );

        assert_eq!(article.title.as_deref(), Some("The first tram"));
        assert_eq!(article.byline.as_deref(), Some("Ann Fixture"));
        assert!(article.html.contains("The first tram of the day"));
    }

    #[test]
    fn test_missing_or_blank_title_and_byline_are_none() {
        for head in [
            "",
            "<title></title>",
            "<title> \n </title><meta name=author content=' '>",
        ] {
            let article = extract(head, PARAGRAPH);
            assert_eq!(article.title, None, "{head:?}");
            assert_eq!(article.byline, None, "{head:?}");
        }
    }

    #[test]
    fn test_long_main_heading_replaces_a_missing_or_unusual_title() {
        let heading = "What the first tram knows";
        let ordinary = "A title of an ordinary length";
        let long = "word ".repeat(31);
        for (title, expected) in [
            ("", heading),
            ("Tram diary", heading),
            (long.trim(), heading),
            (ordinary, ordinary),
        ] {
            let article = extract(
                &format!("<title>{title}</title>"),
                &format!("<h1>{heading}</h1>{PARAGRAPH}"),
            );
            assert_eq!(article.title.as_deref(), Some(expected), "{title:?}");
        }
    }

    #[test]
    fn test_main_heading_of_four_words_is_not_a_title() {
        for (head, expected) in [
            ("", None),
            ("<title>Tram diary</title>", Some("Tram diary")),
        ] {
            let article = extract(head, &format!("<h1>What the tram knows</h1>{PARAGRAPH}"));
            assert_eq!(article.title.as_deref(), expected, "{head:?}");
        }
    }

    #[test]
    fn test_declared_title_can_lose_a_prefix_or_the_name_of_the_site() {
        for (head, expected) in [
            (
                "<title>Rust 1.99: what is new in the release</title>",
                "what is new in the release",
            ),
            (
                "<title>What the first tram knows | Tram diary</title>",
                "What the first tram knows",
            ),
            (
                "<title>Tram diary</title><meta property=og:title content='The first tram'>",
                "The first tram",
            ),
        ] {
            let article = extract(
                head,
                &format!("<h1>A heading of five words</h1>{PARAGRAPH}"),
            );
            assert_eq!(article.title.as_deref(), Some(expected), "{head:?}");
        }
    }

    /// Every rule that chooses a title, with an article and without one.
    #[test]
    fn test_title_of_a_page_does_not_depend_on_its_article() {
        let heading = "<h1>What the first tram knows</h1>";
        let data = |json: &str| format!("<script type=application/ld+json>{json}</script>");
        let named = data(
            r#"{"@context":"https://schema.org","@type":"NewsArticle","headline":"The last tram"}"#,
        );
        for (head, expected) in [
            (
                "<title> The first tram of the day </title>",
                Some("The first tram of the day"),
            ),
            (
                "<title>Tram diary</title>",
                Some("What the first tram knows"),
            ),
            (
                "<title>What the old driver knows | Tram diary</title>",
                Some("What the old driver knows"),
            ),
            (
                "<title>Tram diary</title><meta property=og:title content=' Trams &amp; I '>",
                Some("Trams & I"),
            ),
            (&named, Some("The last tram")),
            ("", Some("What the first tram knows")),
        ] {
            let page = |body: &str| format!("<html><head>{head}</head><body>{body}</body></html>");

            let with_article = page(&format!("{heading}{PARAGRAPH}"));
            let article = extract_article(&with_article, URL).unwrap();
            assert_eq!(article.title.as_deref(), expected, "{head:?}");
            assert_eq!(page_title(&with_article).unwrap(), article.title);

            let without_article = page(heading);
            assert_no_article(&without_article);
            assert_eq!(page_title(&without_article).unwrap(), article.title);
        }
    }

    /// Each of the first descriptions makes the search look for the title of
    /// the page and then go on, so thousands of them would take minutes.
    #[test]
    fn test_only_the_first_descriptions_of_a_page_are_read() {
        let data = |title: &str| {
            format!(
                "<script type=application/ld+json>{{\"@context\":\"https://schema.org\",\
                 \"@type\":\"Article\",{title}}}</script>"
            )
        };
        let useless = data(r#""name":"","headline":"zzz""#);
        let useful = data(r#""headline":"The last tram""#);
        for (before, expected) in [
            (9, "The last tram"),
            (10, "The first tram"),
            (4_000, "The first tram"),
        ] {
            let page = format!(
                "<title>The first tram</title>{}{useful}{PARAGRAPH}",
                useless.repeat(before)
            );
            let title = page_title(&page).unwrap();
            assert_eq!(title.as_deref(), Some(expected), "{before}");
            assert_eq!(extract_article(&page, URL).unwrap().title, title);
        }
    }

    /// The title that the search compares with the headings of a page, and the
    /// author that it is given.
    fn metadata_of_the_search(page: &str) -> (String, Option<String>) {
        let mut page = Readability {
            doc: parse_page(page).unwrap(),
            doc_url: None,
            config: Config::default(),
        };
        read_metadata(&mut page);
        // Reading the descriptions again would double the time they take.
        assert!(page.config.disable_json_ld);
        let article = page.parse().unwrap();
        (article.title, article.byline)
    }

    /// The search does not read the descriptions itself, and still drops the
    /// heading that repeats the title of one.
    #[test]
    fn test_heading_that_repeats_the_title_of_a_description_is_dropped() {
        let head = "<title>Tram diary, the blog of a driver</title>\
                    <meta name=dc:title content='Another tram'>\
                    <meta name=dc:creator content='Another driver'>\
                    <script type=application/ld+json>{\"@context\":\"https://schema.org\",\
                    \"@type\":\"Article\",\"headline\":\"The last tram\",\
                    \"author\":{\"name\":\"Ann Fixture\"}}</script>";
        let article = extract(
            head,
            &format!("<h2>The last tram</h2>{PARAGRAPH}<h2>Another tram</h2>{PARAGRAPH}"),
        );

        assert_eq!(article.title.as_deref(), Some("The last tram"));
        assert_eq!(article.byline.as_deref(), Some("Ann Fixture"));
        assert!(!article.html.contains("The last tram"), "{}", article.html);
        assert!(article.html.contains("Another tram"), "{}", article.html);
    }

    #[test]
    fn test_title_within_the_limit_is_compared_as_it_is() {
        for (declared, expected) in [
            ("The first tram", "The first tram"),
            ("Trams &amp; I", "Trams & I"),
            // The page shows the reference itself.
            ("The &amp;amp;lt; sign", "The &lt; sign"),
            ("&amp;nbsp;The first tram&amp;nbsp;", "The first tram"),
            ("", PLACEHOLDER),
            ("&amp;nbsp;", PLACEHOLDER),
        ] {
            let page = format!("<meta property=og:title content='{declared}'>{PARAGRAPH}");
            let (title, _) = metadata_of_the_search(&page);
            assert_eq!(title, expected, "{declared:?}");
        }
    }

    /// The text of such a heading is a no-break space, which is part of a title
    /// that holds one.
    #[test]
    fn test_heading_of_a_picture_is_kept() {
        for title in ["", "&amp;nbsp;", &"tram ".repeat(1_000)] {
            let article = extract(
                &format!("<title>{title}</title>"),
                &format!("{PARAGRAPH}<h2>&nbsp;<img src=a.png></h2>{PARAGRAPH}"),
            );
            assert!(article.html.contains("a.png"), "{}", article.html);
        }
    }

    /// The search compares its title with each heading of the page, so that a
    /// title of megabytes would take minutes, wherever it comes from.
    #[test]
    fn test_very_long_title_is_cut_wherever_it_comes_from() {
        let long = "tram & I ".repeat(1_000);
        let escaped = long.replace('&', "&amp;");
        // 997 bytes at most before the mark, and no space at the end.
        let expected = format!("{}tram &\u{2026}", "tram & I ".repeat(110));
        let data = |key: &str| {
            format!(
                "<script type=application/ld+json>{{\"@context\":\"https://schema.org\",\
                 \"@type\":\"Article\",\"{key}\":\"{long}\"}}</script>"
            )
        };
        let mut heads = vec![
            format!("<title>{escaped}</title>"),
            format!("<h1>{escaped}</h1>"),
            data("name"),
            data("headline"),
            format!("<title>The first tram</title>{}", data("headline")),
        ];
        for meta in [
            "property=dc:title",
            "property=dcterms:title",
            "property=og:title",
            "property=twitter:title",
            "name=dc:title",
            "name=dcterms:title",
            "name=og:title",
            "name=title",
            "name=twitter:title",
            "name=parsely-title",
        ] {
            heads.push(format!("<meta {meta} content='{escaped}'>"));
        }
        for head in heads {
            let source = &head[..40];
            let page = format!("{head}<h2>The old tram</h2>{PARAGRAPH}");

            assert_eq!(metadata_of_the_search(&page).0, PLACEHOLDER, "{source}");
            let article = extract_article(&page, URL).unwrap();
            assert_eq!(article.title.as_deref(), Some(&*expected), "{source}");
            assert_eq!(page_title(&page).unwrap(), article.title, "{source}");
            assert!(article.html.contains("The old tram"), "{source}");
        }
    }

    #[test]
    fn test_title_is_cut_between_two_characters() {
        let article = extract(
            &format!("<title>{}</title>", "\u{8def}".repeat(400)),
            PARAGRAPH,
        );

        let expected = format!("{}\u{2026}", "\u{8def}".repeat(332));
        assert_eq!(article.title, Some(expected));
    }

    /// A title of spaces takes as long to compare as any other.
    #[test]
    fn test_spaces_around_a_title_are_not_compared() {
        let blank = "&amp;nbsp;".repeat(2_000);
        for (title, expected) in [
            (&blank, None),
            (
                &format!("{blank}The first tram{blank}"),
                Some("The first tram"),
            ),
        ] {
            let page = format!("<title>{title}</title>{PARAGRAPH}");

            let (compared, _) = metadata_of_the_search(&page);
            assert_eq!(compared, expected.unwrap_or(PLACEHOLDER));
            let article = extract_article(&page, URL).unwrap();
            assert_eq!(article.title.as_deref(), expected);
            assert_eq!(page_title(&page).unwrap(), article.title);
        }
    }

    #[test]
    fn test_long_title_within_the_limit_is_whole() {
        let sentence = "What the first tram of the day knows about the town, and why ".repeat(5);
        for title in [sentence.trim(), &"t".repeat(MAX_TITLE_BYTES)] {
            let article = extract(
                &format!("<meta property=og:title content='{title}'>"),
                &format!("<h1>{title}</h1>{PARAGRAPH}"),
            );
            assert_eq!(article.title.as_deref(), Some(title));
            assert!(!article.html.contains(title), "{}", article.html);
        }
    }

    /// A heading a little longer than the limit is close enough to its start to
    /// pass for a copy of it, and the article would lose its end.
    #[test]
    fn test_heading_that_gives_a_very_long_title_stays_whole() {
        let heading = format!("{}and the sea", "tram ".repeat(200));
        for head in ["", &format!("<title>{heading}</title>")] {
            let article = extract(head, &format!("<h1>{heading}</h1>{PARAGRAPH}"));

            assert!(article.title.unwrap().ends_with('\u{2026}'));
            assert!(article.html.contains(&heading), "{}", article.html);
        }
    }

    /// The author is still the one that the page declares, or else the one that
    /// its text names, which is then not in the article.
    #[test]
    fn test_very_long_title_does_not_change_the_author() {
        let long = "tram ".repeat(1_000);
        let described = format!(
            "<title>{long}</title><script type=application/ld+json>\
             {{\"@context\":\"https://schema.org\",\"@type\":\"Article\",\
             \"author\":{{\"name\":\"Ann & Bob\"}}}}</script>"
        );
        let declared = format!("<title>{long}</title><meta name=author content='Ann &amp; Bob'>");
        let encoded = declared.replace("&amp;", "&amp;amp;lt;");
        let undeclared = format!("<title>{long}</title>");
        let text = format!("<p class=byline>Ann &amp; Bob</p>{PARAGRAPH}");
        for (head, body, expected) in [
            (&described, PARAGRAPH, "Ann & Bob"),
            (&declared, PARAGRAPH, "Ann & Bob"),
            (&encoded, PARAGRAPH, "Ann &lt; Bob"),
            (&undeclared, &text, "Ann & Bob"),
        ] {
            let article = extract(head, body);
            assert_eq!(article.byline.as_deref(), Some(expected), "{head:?}");
            assert!(!article.html.contains("Bob"), "{}", article.html);
        }
        // An author of megabytes is not copied into the page.
        for head in [&described, &declared, &encoded] {
            let (_, byline) = metadata_of_the_search(&format!("{head}{PARAGRAPH}"));
            assert_eq!(byline.as_deref(), Some(PLACEHOLDER), "{head:?}");
        }
        assert_eq!(extract(&undeclared, PARAGRAPH).byline, None);
    }

    #[test]
    fn test_page_without_a_title_has_none() {
        for page in [
            "",
            "<title> \n </title><p>Loading...",
            "<meta property=og:title content=' '><h1>What the tram knows</h1>",
            PARAGRAPH,
        ] {
            assert_eq!(page_title(page).unwrap(), None, "{page:?}");
        }
    }

    #[test]
    fn test_title_of_a_hostile_page_is_refused() {
        let page = format!("<title>App</title>{}", samples::nested("<div>", 1_000, ""));
        let error = page_title(&page).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message) if message.contains("not readable")),
            "{error:?}"
        );
    }

    #[test]
    fn test_text_of_deeply_nested_quotes_is_kept() {
        let quotes: Vec<String> = (0..30)
            .map(|level| format!("<blockquote><p>This is quote {level}.</p>"))
            .collect();

        let article = extract(
            "<title>The first tram</title>",
            &format!("{PARAGRAPH}{}", quotes.concat()),
        );

        for level in 0..30 {
            assert!(
                article.html.contains(&format!("This is quote {level}.")),
                "{level}: {}",
                article.html
            );
        }
    }

    #[test]
    fn test_heading_named_after_comments_is_kept() {
        for level in 2..=6 {
            for attribute in ["id=comments-of-the-driver", "class=comment"] {
                let body = format!(
                    "<article>{PARAGRAPH}<h{level} {attribute}>Comments of the driver</h{level}>\
                     {PARAGRAPH}</article>"
                );
                let article = extract("<title>The first tram</title>", &body);
                assert!(
                    article.html.contains("Comments of the driver"),
                    "h{level} {attribute}: {}",
                    article.html
                );
            }
        }
    }

    /// Only headings lose these attributes. The same block without its `id` is
    /// part of the article.
    #[test]
    fn test_comments_of_readers_are_dropped() {
        let reply = "Nice post, thank you, and my regards to the driver.";
        for (attribute, kept) in [("", true), ("id=comments", false)] {
            let body = format!(
                "<article>{PARAGRAPH}{PARAGRAPH}<div {attribute}><p>{reply}</p><p>{reply}</p>\
                 </div></article>"
            );
            let article = extract("<title>The first tram</title>", &body);
            assert_eq!(article.html.contains(reply), kept, "{}", article.html);
        }
    }

    #[test]
    fn test_relative_links_are_resolved() {
        let body = format!(
            "<article>{PARAGRAPH}<p>See <a href='../map'>the map</a>, <a href='/about'>who I \
             am</a> and <a href='https://trams.example/'>the others</a>.</p></article>"
        );

        let article = extract("<title>The first tram</title>", &body);

        for link in [
            "https://blog.example/map",
            "https://blog.example/about",
            "https://trams.example/",
        ] {
            assert!(
                article.html.contains(&format!("href=\"{link}\"")),
                "{link}: {}",
                article.html
            );
        }
    }

    #[test]
    fn test_pages_without_an_article_are_refused() {
        let menu = ["Home", "Stories", "Pictures", "Help and contact"]
            .map(|entry| format!("<li><a href=/x>{entry}</a></li>"))
            .concat();
        for page in [
            "",
            "<title>App</title><div id=root></div>",
            "<title>App</title><div id=root>Loading...</div>",
            "<title>App</title><p>Loading...</p>",
            &format!("<title>App</title><nav><ul>{menu}</ul></nav><div id=root></div>"),
            &format!("<title>App</title><ul>{}</ul>", menu.repeat(20)),
            "<title>Old site</title><frameset><frame src=a.html></frameset>",
        ] {
            assert_no_article(page);
        }
    }

    #[test]
    fn test_address_that_is_not_absolute_is_an_error() {
        let error = extract_article(PARAGRAPH, "/2026/tram.html").unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message) if message.contains("/2026/tram.html")),
            "{error:?}"
        );
    }

    /// Each of these pages would overflow the stack, or take minutes or
    /// gigabytes, without the limits of the parse.
    #[test]
    fn test_hostile_pages_are_refused() {
        samples::on_small_stack(|| {
            for page in [
                samples::nested("<div>", 100_000, PARAGRAPH),
                samples::nested("<span>", 40_000, PARAGRAPH),
                samples::nested("<ul><li>", 16_000, PARAGRAPH),
                samples::nested("<table><tr><td>", 8_000, PARAGRAPH),
                samples::unclosed(500, 200_000),
                PARAGRAPH.repeat(100_000),
                format!(
                    "{PARAGRAPH}{}",
                    samples::unclosed_tag(&samples::attributes(1_500), 60_000)
                ),
                format!(
                    "{PARAGRAPH}{}",
                    samples::unclosed_tag(&format!("title={}", "v".repeat(100_000)), 60_000)
                ),
                format!("{PARAGRAPH}<img src=a.png {}>", samples::attributes(60_000)),
            ] {
                let error = extract_article(&page, URL).unwrap_err();
                assert!(
                    matches!(&error, MetroError::Generic(message)
                        if message.contains("not readable")),
                    "{error:?} for {}",
                    &page[..40]
                );
            }
        });
    }

    /// Without a check, each of these pages would give gigabytes of addresses,
    /// although the parse accepts them.
    #[test]
    fn test_pages_with_too_many_absolute_addresses_are_refused() {
        let url = format!("https://blog.example/{}/", "u".repeat(2_000));
        let pictures = "a.png, ".repeat(1_000_000);
        let lazy = "a.png 1x, ".repeat(700_000);
        let links = "<p><a href=a>x</a></p>".repeat(30_000);
        let base = format!("<base href='/{}/'>", "b".repeat(100_000));
        for page in [
            format!("{PARAGRAPH}<img src=a.png srcset='{pictures}'>"),
            format!("{PARAGRAPH}<img data-pictures='{lazy}'>"),
            format!("{PARAGRAPH}<figure data-pictures='{lazy}'>x</figure>"),
            format!("{PARAGRAPH}<div><img src='{lazy}'></div><noscript><img src=b.png></noscript>"),
            format!("{PARAGRAPH}{links}"),
            format!("{PARAGRAPH}{}", "<img src=a>".repeat(30_000)),
            format!("{PARAGRAPH}{}", "<img data-src=a.png>".repeat(30_000)),
            format!("{PARAGRAPH}{}", "<video poster=a>x</video>".repeat(30_000)),
            format!(
                "<head>{base}</head><body>{PARAGRAPH}{}",
                &links[..links.len() / 10]
            ),
            format!(
                "<head>{base}</head><body>{PARAGRAPH}{}",
                "<a href='#a'>x</a>".repeat(3_000)
            ),
        ] {
            assert!(document::parse(&page).is_ok());
            let error = extract_article(&page, &url).unwrap_err();
            assert!(
                matches!(&error, MetroError::Generic(message)
                    if message.contains("its relative addresses would grow by more than")),
                "{error:?} for {}",
                &page[page.len() - 40..]
            );
        }
    }

    /// An ordinary number of relative addresses, and any number of those that do
    /// not grow, whatever the length of the address of the page.
    #[test]
    fn test_pages_with_many_links_are_read() {
        let directory = format!("https://blog.example/{}/", "u".repeat(2_000));
        let query = format!("https://blog.example/tram?from={}", "u".repeat(2_000));
        let resized = "https://cdn.example/w_1456,c_limit,f_auto,q_auto:good/https%3A%2F%2Fa.png";
        let picture = format!(
            "<picture><source type=image/webp sizes='(min-width: 33.3em) 50vw, 100vw' \
             srcset='{resized} 424w, {resized} 848w, {resized} 1272w, {resized} 1456w'>\
             <img src='{resized}' srcset='{resized} 424w, {resized} 848w' alt='One, two, three' \
             class='a, b' data-attrs='{{&quot;src&quot;:&quot;{resized}&quot;,&quot;a&quot;:1}}'>\
             </picture>"
        );
        let ordinary = "<img src=a.png srcset='a.png 1x, b.png 2x, c.png 3x'>";
        let data = format!(
            "<img src=\"data:image/svg+xml,{}\">",
            "M1 1,2 2,3".repeat(200_000)
        );
        for (url, content) in [
            (
                &directory,
                "<a href=https://trams.example/>x</a> ".repeat(20_000),
            ),
            (&directory, "<a href=map>x</a> ".repeat(5_000)),
            (&directory, "<a href='#note'>x</a> ".repeat(20_000)),
            (&directory, "<a href=//trams.example/>x</a> ".repeat(20_000)),
            (&directory, ordinary.repeat(500)),
            (&directory, picture.repeat(5_000)),
            (&directory, data),
            // A list without widths is not taken for a `srcset`: it is one address.
            (
                &directory,
                format!("<img data-pictures='{}'>", "a.png, ".repeat(100_000)),
            ),
            (&query, "<a href=/map>x</a> ".repeat(20_000)),
            (&query, ordinary.repeat(10_000)),
        ] {
            let page = format!("{PARAGRAPH}<p>{content}</p>{PARAGRAPH}");
            let result = extract_article(&page, url);
            assert!(result.is_ok(), "{result:?} for {}", &content[..60]);
        }
    }

    #[test]
    fn test_attributes_of_one_element_are_limited() {
        let page = |count: usize| {
            format!(
                "{PARAGRAPH}<img src=a.png {}>{PARAGRAPH}",
                samples::attributes(count - 1)
            )
        };

        assert!(extract_article(&page(1_000), URL).is_ok());
        let error = extract_article(&page(1_001), URL).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains("one of its elements has more than 1000 attributes")),
            "{error:?}"
        );
    }

    /// The search would take from seconds to minutes to merge the blocks of such
    /// pages, which are within the limits of the parse. Their text stays.
    #[test]
    fn test_nested_blocks_with_many_attributes_are_read() {
        // Block 3 has the attributes `b3a0`, `b3a1` and so on.
        let open = |before: &str, name: &str, ids: Range<usize>, attributes: usize| {
            let blocks: Vec<String> = ids
                .map(|id| {
                    let attributes: Vec<String> = (0..attributes)
                        .map(|attribute| format!(" b{id}a{attribute}"))
                        .collect();
                    format!("{before}<{name}{}>", attributes.concat())
                })
                .collect();
            blocks.concat()
        };
        let divs = |count, attributes| open("", "div", 0..count, attributes);
        let cells = |count, attributes| open("<table><tr>", "td", 0..count, attributes);
        // Without a document type, a paragraph can hold a table.
        let paragraphs = |count, attributes| {
            format!(
                "{}<p>In a paragraph.</p>{}",
                open("<br><br><table><tr><td>", "p", 0..count, attributes),
                "</td></tr></table>".repeat(count)
            )
        };
        let article = |blocks: &str| {
            let page = format!("<article>{PARAGRAPH}{blocks}<p>In the blocks.</p>{PARAGRAPH}");
            let html = extract_article(&page, URL).unwrap().html;
            assert!(html.contains("In the blocks."), "{html}");
            assert_eq!(
                html.contains("In a paragraph."),
                blocks.contains("In a paragraph."),
                "{html}"
            );
            html
        };

        // One block alone.
        assert!(article(&divs(1, 50)).contains("b0a49"));
        for blocks in [
            divs(1, 51),
            divs(500, 900),
            cells(1, 51),
            open("", "section", 0..1, 51),
            cells(120, 900),
            paragraphs(2, 51),
            paragraphs(100, 900),
        ] {
            assert!(!article(&blocks).contains("b0a0"), "{}", &blocks[..40]);
        }

        // The first 20 blocks of 50 attributes reach the limit of the branch.
        for blocks in [divs(480, 50), cells(120, 50), paragraphs(100, 50)] {
            let html = article(&blocks);
            assert!(html.contains("b19a49"), "{}", &blocks[..40]);
            assert!(!html.contains("b20a0"), "{}", &blocks[..40]);
        }

        // Each branch has its own total.
        let chains: Vec<String> = (0..4)
            .map(|chain| {
                let first = chain * 1_000;
                format!(
                    "{}<p>In chain {chain}.</p>{}",
                    open("", "div", first..first + 480, 50),
                    "</div>".repeat(480)
                )
            })
            .collect();
        let html = article(&chains.concat());
        for chain in 0..4 {
            assert!(html.contains(&format!("In chain {chain}.")), "{chain}");
            let first = chain * 1_000;
            assert!(html.contains(&format!("b{}a49", first + 19)), "{chain}");
            assert!(!html.contains(&format!("b{}a0", first + 20)), "{chain}");
        }
    }

    #[test]
    fn test_ordinary_paragraphs_keep_their_attributes() {
        let article = extract(
            "<title>The first tram</title>",
            &format!(
                "<article><p class=byline>Ann Fixture</p>{PARAGRAPH}<p {}>One more stop.</p>\
                 {PARAGRAPH}</article>",
                samples::attributes(50)
            ),
        );

        assert_eq!(article.byline.as_deref(), Some("Ann Fixture"));
        assert!(article.html.contains("a49"), "{}", article.html);
    }

    /// The search reads these values in the same way, whatever their attribute.
    #[test]
    fn test_values_that_name_pictures_are_recognized() {
        for extension in ["jpg", "jpeg", "png", "webp", "avif", "gif", "PNG"] {
            for (value, named) in [
                (format!("a.{extension}"), Named::Address),
                (
                    format!("a.{extension}?w=2, b.{extension} x"),
                    Named::Address,
                ),
                (format!("a.{extension} 2x"), Named::Srcset),
                (format!("a.{extension}, b.{extension}\n1"), Named::Srcset),
                (format!("a {extension} 2x"), Named::Nothing),
            ] {
                assert_eq!(pictures_named(&value), named, "{value:?}");
            }
        }
    }

    /// The search calls itself once per level, so the deepest page that passes
    /// the limits must fit in the stack.
    #[test]
    fn test_deepest_accepted_page_fits_in_a_small_stack() {
        samples::on_small_stack(|| {
            for open in ["<div>", "<span>", "<del>", "<blockquote>"] {
                let page = samples::nested(open, 509, PARAGRAPH);
                let article = extract_article(&page, URL).unwrap();
                assert!(article.html.contains("The first tram"), "{open}");
            }
        });
    }
}

#[cfg(all(test, feature = "test-utils"))]
mod fixture_tests {
    use super::*;
    use crate::test_utils;

    /// The page `test-fixtures/reading/<name>`.
    fn load(name: &str) -> String {
        let page = test_utils::load_fixture(&format!("reading/{name}")).unwrap();
        String::from_utf8(page).unwrap()
    }

    /// Extract the article of the page `test-fixtures/reading/<name>`.
    fn extract(name: &str) -> Result<ExtractedArticle, MetroError> {
        extract_article(&load(name), "https://garden.example/2026/tomatoes")
    }

    /// Assert that `html` holds all of `kept`, and none of `dropped`.
    fn assert_content(html: &str, kept: &[&str], dropped: &[&str]) {
        for text in kept {
            assert!(html.contains(text), "{text:?} is missing from {html}");
        }
        for text in dropped {
            assert!(!html.contains(text), "{text:?} is in {html}");
        }
    }

    #[test]
    fn test_blog_post_gives_the_article_alone() {
        let article = extract("blog-post.html").unwrap();

        assert_eq!(
            article.title.as_deref(),
            Some("Growing tomatoes on a night train")
        );
        assert_eq!(article.byline.as_deref(), Some("Odile Fixture"));
        assert_content(
            &article.html,
            &[
                "Last spring I put six tomato plants",
                "Watering between two stations",
                "Comments from the conductor",
                "I have carried dogs, cellos",
                "Turn the pots at each end of the line.",
                "somewhere between two mountains",
                "alt=\"Six pots in a luggage rack\"",
                "href=\"https://garden.example/2026/lamps\"",
                "href=\"https://gravel.example/sizes\"",
            ],
            &[
                "Plants that travel",
                "All the posts",
                "Popular posts",
                "Lettuce on a ferry",
                "No tomato was left on the platform",
                "Legal notice",
            ],
        );
    }

    #[test]
    fn test_code_and_tables_are_kept() {
        let article = extract("code-and-tables.html").unwrap();

        assert_eq!(
            article.title.as_deref(),
            Some("Teaching a kettle to count to ten")
        );
        let text = document::parse(&article.html).unwrap().text();
        assert_content(
            &text,
            &[
                "fn count(kettle: &mut Kettle) -> u32 {\n    let mut total = 0;\n\n    while",
                "{\n        kettle.boil();\n        total += 1;\n    }\n",
                "does not fit in the width of a terminal\");\n",
                "Minutes",
                "Wednesday",
                "57",
            ],
            &["Printed with cold tea"],
        );
        assert_content(&article.html, &["<pre>", "<table>", "<th>Day</th>"], &[]);
    }

    #[test]
    fn test_title_alone_is_the_one_of_the_extraction() {
        for name in ["blog-post.html", "code-and-tables.html"] {
            let title = page_title(&load(name)).unwrap();
            assert!(title.is_some(), "{name}");
            assert_eq!(title, extract(name).unwrap().title, "{name}");
        }
        let title = page_title(&load("script-shell.html")).unwrap();
        assert_eq!(title.as_deref(), Some("App"));
    }

    #[test]
    fn test_script_shell_holds_no_article() {
        let error = extract("script-shell.html").unwrap_err();

        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains("no readable article")),
            "{error:?}"
        );
    }
}
