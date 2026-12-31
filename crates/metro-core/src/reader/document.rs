//! The bounded parse of HTML that comes from a page or a feed.
//!
//! [`parse`] gives a [`Document`] that the rest of the reader can walk without
//! further checks: its size, its depth and its attributes are known to be
//! reasonable.
//!
//! # Why the parse is bounded
//!
//! A body of 10 MiB is enough to harm a program that trusts it:
//!
//! - Some of the code that walks the tree calls itself once per level, so tens
//!   of thousands of nested elements overflow the stack, which aborts the
//!   process.
//! - The time to parse grows with the square of the depth, and with the square
//!   of the number of attributes of an element.
//! - A formatting element left open, such as `<b>`, is copied into each
//!   paragraph that follows, so 80 kB of HTML can give millions of nodes.
//! - The attributes of that element are copied too. With a thousand attributes,
//!   or with a very long one, a page of few nodes still takes gigabytes, in the
//!   tree or once it is written as HTML.
//!
//! Checking the finished tree would be too late for the last three. The text is
//! therefore given to the parser in small chunks, and the limits are checked
//! after each of them. The attributes are counted, and dropped beyond their
//! limits, as the elements are created (see `sink`). HTML beyond a limit is
//! refused as a whole: the start of an article must not pass for all of it.
//!
//! # Limits
//!
//! | Limit | Value | Largest real page measured |
//! |---|---|---|
//! | nodes: elements, texts and comments | 200,000 | about 25,000 elements |
//! | nested elements, `<html>` and `<body>` included | 512 | 25 |
//! | attributes, copies included | 500,000 | about 104,000 |
//! | attributes of one element | 1,000 | 11 |
//! | text of the attributes, names included | 16 MiB | about 3 MB |
//! | time | 5 seconds | a few milliseconds |
//!
//! The figures for the attributes come from very large pages, those of the
//! documentation of Rust that are within the limit on nodes. The limit on their
//! text also lets a page of 10 MiB hold nothing but inline images. The worst
//! pages tried within the limits make the extraction of an article use about
//! 230 MB.
//!
//! Each element has a limit of its own because the search for the article
//! compares its attributes with each other: an image with 60,000 of them takes
//! more than 8 seconds, although the page is within the other limits. This limit
//! also holds for `<html>` and `<body>`, which receive the attributes of every
//! later tag of the same name.
//!
//! # What is simplified
//!
//! - Quotes and lists nested more than [`MAX_NESTING`] deep become plain blocks,
//!   and so do headings nested that deep in other headings. Each of them puts
//!   its prefix (`>`, `#` or an indentation) on every line it holds, so many of
//!   them would turn a long text into gigabytes of prefixes. The rendering has
//!   limits of its own on them, since the number of a list item can be long.
//! - `<template>` elements are removed. Their content is not part of the tree of
//!   the page: it is a tree of its own, outside the depth measured here, that
//!   comes back when the document is written as HTML. A browser does show the
//!   content of a declarative shadow root (`<template shadowrootmode="open">`),
//!   so that text is lost.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use dom_query::{Document, NodeId, NodeRef};
use html5ever::{
    ParseOpts,
    interface::Tracer,
    tendril::{StrTendril, TendrilSink},
    tree_builder::TreeBuilderOpts,
};

use super::sink::{Attributes, CountingSink};
use crate::MetroError;

/// How much text the parser is given between two checks of the limits.
///
/// Small enough that one chunk adds a bounded number of nodes: it holds fewer
/// than 100 tags, and each of them opens again at most the formatting elements
/// left open, whose number is checked too. The attributes of these copies need
/// no smaller chunk, since [`CountingSink`] keeps none beyond the limits.
const CHUNK_BYTES: usize = 256;

/// How many quotes and lists can be nested before they become plain blocks. The
/// same goes for headings, which are counted apart.
const MAX_NESTING: usize = 8;

/// Quotes and the elements of lists whose text is indented.
const INDENTED: &[&str] = &["blockquote", "ul", "ol", "dd"];

/// Elements that are headings.
pub(super) const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];

/// How much text the attributes of a document can hold, their names included.
const MAX_ATTRIBUTE_BYTES: usize = 16 * 1024 * 1024;

/// The limits of [`parse`].
const LIMITS: Limits = Limits {
    nodes: 200_000,
    levels: 512,
    attributes: Attributes {
        count: 500_000,
        bytes: MAX_ATTRIBUTE_BYTES,
        largest: 1_000,
    },
    time: Duration::from_secs(5),
};

/// What a piece of HTML may use.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Nodes of the tree, those the parser detached from it included.
    nodes: usize,
    /// Elements inside one another, `<html>` included.
    levels: usize,
    /// Attributes of all the elements, the copies made by the parser included,
    /// and of one element.
    attributes: Attributes,
    /// Time to parse the whole text.
    time: Duration,
}

impl Limits {
    /// Refuse a tree that is too large, or that took too long since `start`.
    fn check_size(&self, sink: &CountingSink, start: Instant) -> Result<(), MetroError> {
        if sink.document().tree.len() > self.nodes {
            return Err(refused(&format!("it has more than {} nodes", self.nodes)));
        }
        let attributes = sink.attributes();
        if attributes.count > self.attributes.count {
            return Err(refused(&format!(
                "it has more than {} attributes",
                self.attributes.count
            )));
        }
        if attributes.bytes > self.attributes.bytes {
            return Err(refused(&format!(
                "its attributes hold more than {} bytes",
                self.attributes.bytes
            )));
        }
        if attributes.largest > self.attributes.largest {
            return Err(refused(&format!(
                "one of its elements has more than {} attributes",
                self.attributes.largest
            )));
        }
        if start.elapsed() > self.time {
            return Err(refused(&format!(
                "it takes more than {:?} to parse",
                self.time
            )));
        }
        Ok(())
    }

    /// The error of HTML that nests too many elements.
    fn too_deep(&self) -> MetroError {
        refused(&format!(
            "its elements are nested more than {} levels deep",
            self.levels
        ))
    }
}

/// Parse a page, or a piece of HTML, which is then the body of the document.
///
/// Malformed HTML is not an error: like a browser, the parser repairs it.
///
/// # Errors
///
/// [`MetroError::Generic`] when the HTML goes beyond one of the
/// [limits](self#limits).
pub(super) fn parse(html: &str) -> Result<Document, MetroError> {
    parse_within(html, LIMITS)
}

/// [`parse`] with other limits.
fn parse_within(html: &str, limits: Limits) -> Result<Document, MetroError> {
    let start = Instant::now();
    // Metro runs no script, so the content of `<noscript>` is part of the page.
    let options = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..TreeBuilderOpts::default()
        },
        ..ParseOpts::default()
    };
    let mut parser = html5ever::parse_document(CountingSink::new(limits.attributes), options);

    let mut rest = html;
    while !rest.is_empty() {
        let (chunk, next) = rest.split_at(rest.floor_char_boundary(CHUNK_BYTES));
        rest = next;
        parser.process(StrTendril::from_slice(chunk));

        let tree_builder = &parser.tokenizer.sink;
        let open_elements = OpenElements::default();
        tree_builder.trace_handles(&open_elements);
        // An open formatting element is counted twice, in each of the lists.
        if open_elements.count.get() > 2 * limits.levels {
            return Err(limits.too_deep());
        }
        limits.check_size(&tree_builder.sink, start)?;
    }

    // The text at the end of an unclosed table is only added here, with copies
    // of what is still open.
    let sink = parser.finish();
    limits.check_size(&sink, start)?;
    let document = sink.into_document();
    check_levels(&document, limits)?;
    simplify(&document);
    Ok(document)
}

/// Counts the elements that the parser holds: those that are open, and the
/// formatting elements that it will open again in the next paragraph.
///
/// The work and the nodes that the next chunk can cause depend on them. The
/// depth of the tree does not tell: a tree is not deep yet when formatting
/// elements wait to be opened again, and the content of a `<template>` is
/// apart.
#[derive(Default)]
struct OpenElements {
    count: Cell<usize>,
}

impl Tracer for OpenElements {
    type Handle = NodeId;

    fn trace_handle(&self, _element: &NodeId) {
        self.count.update(|count| count + 1);
    }
}

/// Refuse a tree with more levels of elements than allowed.
///
/// This goes down one level at a time, and never calls itself.
fn check_levels(document: &Document, limits: Limits) -> Result<(), MetroError> {
    let mut level = document.root().element_children();
    let mut depth = 0;
    while !level.is_empty() {
        depth += 1;
        if depth > limits.levels {
            return Err(limits.too_deep());
        }
        level = level.iter().flat_map(NodeRef::element_children).collect();
    }
    Ok(())
}

/// How many elements that put a prefix on each line hold a node.
#[derive(Debug, Clone, Copy, Default)]
struct Nesting {
    /// Elements of [`INDENTED`].
    indented: usize,
    /// Elements of [`HEADINGS`].
    headings: usize,
}

/// Remove the templates, and turn the quotes, lists and headings that are nested
/// too deep into plain blocks (see the [module
/// documentation](self#what-is-simplified)).
fn simplify(document: &Document) {
    let mut pending = vec![(document.root(), Nesting::default())];
    while let Some((node, mut nesting)) = pending.pop() {
        if node.has_name("template") {
            node.remove_from_parent();
            continue;
        }
        // `<dl>` indents nothing itself, but it is only expected to hold terms
        // and definitions, not the blocks that these become.
        if nesting.indented == MAX_NESTING && node.has_name("dl") {
            node.rename("div");
        }
        let count = if has_any_name(&node, INDENTED) {
            Some(&mut nesting.indented)
        } else if has_any_name(&node, HEADINGS) {
            Some(&mut nesting.headings)
        } else {
            None
        };
        match count {
            Some(count) if *count < MAX_NESTING => *count += 1,
            Some(_) => node.rename("div"),
            None => {}
        }
        pending.extend(
            node.element_children()
                .into_iter()
                .map(|child| (child, nesting)),
        );
    }
}

/// Return `true` when `node` is an element with one of `names`.
pub(super) fn has_any_name(node: &NodeRef<'_>, names: &[&str]) -> bool {
    names.iter().any(|name| node.has_name(name))
}

/// Refuse a parsed plain text with more lines than a page can have nodes.
///
/// It is a single node for [`parse`], but each of its lines becomes an element
/// when it is laid out, as if it ended with a `<br>`.
///
/// # Errors
///
/// [`MetroError::Generic`], like HTML beyond the [limits](self#limits).
pub(super) fn check_lines(plain_text: &Document) -> Result<(), MetroError> {
    if plain_text.text().matches('\n').count() > LIMITS.nodes {
        return Err(refused(&format!("it has more than {} lines", LIMITS.nodes)));
    }
    Ok(())
}

/// Refuse a parsed document when its `parts` would gain `bytes` of text, if that
/// is more than all the attributes can hold.
///
/// [`parse`] cannot know what its callers add. It is the address of the page,
/// for the relative addresses that become absolute (`address::BaseAddress` tells
/// what each of them gains), or what is repeated before each line of code.
///
/// # Errors
///
/// [`MetroError::Generic`], like HTML beyond the [limits](self#limits).
pub(super) fn check_added_text(parts: &str, bytes: usize) -> Result<(), MetroError> {
    if bytes > MAX_ATTRIBUTE_BYTES {
        return Err(refused(&format!(
            "its {parts} would grow by more than {MAX_ATTRIBUTE_BYTES} bytes"
        )));
    }
    Ok(())
}

/// The error of HTML beyond a limit, with the `reason`.
fn refused(reason: &str) -> MetroError {
    MetroError::Generic(format!("the HTML is not readable: {reason}"))
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;
    use crate::reader::samples;

    /// The number of elements called `name` in the document.
    fn count(document: &Document, name: &str) -> usize {
        document
            .root()
            .descendants()
            .iter()
            .filter(|node| node.has_name(name))
            .count()
    }

    /// The document type, whose identifiers are not part of the HTML written.
    fn doctype(document: &Document) -> String {
        let first = document.root().first_child().unwrap();
        first.query(|node| format!("{:?}", node.data)).unwrap()
    }

    /// Assert that `result` is a generic error whose message holds `reason`.
    fn assert_refused(result: Result<Document, MetroError>, reason: &str) {
        let error = result.map(|document| document.tree.len()).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains("not readable") && message.contains(reason)),
            "{error:?}, expected {reason:?}"
        );
    }

    /// The chunks must not show in the tree: the text is longer than one of
    /// them, and its characters of two and three bytes cross their bounds. The
    /// rest of the page needs each kind of repair that the parser makes.
    #[test]
    fn test_ordinary_page_gives_the_same_tree_as_an_unbounded_parse() {
        let text = "Un été à Kyoto, 京都の夏。 ".repeat(100);
        let page = format!(
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 3.2//EN\"><title>Été</title><!-- note -->\
             <p class=a>{text}<p>&eacute;t&eacute; <b><i>x</b></i></p>\
             <b title=y>one<div>two</b>three</div>\
             <table>moved<br><tr><td>1</table><body class=late>\
             <math><annotation-xml encoding=text/html><div>in</div></annotation-xml></math>\
             <svg viewBox='0 0 1 1'><title>t</title></svg>\
             <noscript><img src=a.png></noscript><ul><li>{text}</ul>"
        );

        let document = parse(&page).unwrap();
        let unbounded = Document::from(page.as_str());

        assert_eq!(document.html(), unbounded.html());
        assert_eq!(doctype(&document), doctype(&unbounded));
        assert_eq!(document.quirks_mode.get(), unbounded.quirks_mode.get());
        assert_eq!(count(&document, "img"), 1, "noscript is part of the page");

        let frames = "<p></p><frameset><frame src=a.html></frameset>";
        assert_eq!(
            parse(frames).unwrap().html(),
            Document::from(frames).html(),
            "the frames replace the body"
        );
    }

    #[test]
    fn test_text_without_elements_is_a_document() {
        for html in ["", "plain text"] {
            assert_eq!(parse(html).unwrap().text().as_ref(), html);
        }
    }

    /// Four nodes are always there: the document, `<html>`, `<head>` and
    /// `<body>`.
    #[test]
    fn test_nodes_are_limited() {
        let page = |nodes: usize| "<br>".repeat(nodes - 4);

        assert_eq!(parse(&page(200_000)).unwrap().tree.len(), 200_000);
        assert_refused(parse(&page(200_001)), "more than 200000 nodes");
    }

    /// `<html>` and `<body>` are two of the levels. The second page of each pair
    /// is only refused once its whole tree is known.
    #[test]
    fn test_levels_are_limited() {
        for open in ["<div>", "<span>", "<b>", "<blockquote>"] {
            assert!(parse(&samples::nested(open, 510, "x")).is_ok(), "{open}");
            assert_refused(
                parse(&samples::nested(open, 511, "x")),
                "more than 512 levels",
            );
        }
    }

    /// The parser would take 20 seconds or more for each of these pages, so the
    /// reason would be the time if the levels were only counted at the end.
    #[test]
    fn test_deep_pages_are_refused_early() {
        for open in ["<div>", "<ul><li>", "<table><tr><td>", "<template>"] {
            assert_refused(
                parse(&samples::nested(open, 100_000, "x")),
                "more than 512 levels",
            );
        }
        // These elements go before the table, which stays the last one.
        assert_refused(
            parse(&format!("<table>{}", samples::nested("<b>", 100_000, "x"))),
            "more than 512 levels",
        );
    }

    /// Without a check during the parse, this page would give 100 million
    /// nodes.
    #[test]
    fn test_unclosed_formatting_elements_are_refused_early() {
        assert_refused(
            parse(&samples::unclosed(500, 200_000)),
            "more than 200000 nodes",
        );
        assert_refused(
            parse(&samples::unclosed(5_000, 200_000)),
            "more than 512 levels",
        );
    }

    /// The attributes of an element and of its copies in the paragraphs all
    /// count.
    #[test]
    fn test_attributes_are_limited() {
        let attributes = samples::attributes(100);
        let page = |elements: usize| format!("<br {attributes}>").repeat(elements);

        assert!(parse(&page(5_000)).is_ok());
        assert!(parse(&format!("{}<br>", page(5_000))).is_ok());
        assert_refused(
            parse(&format!("{}<br a>", page(5_000))),
            "more than 500000 attributes",
        );

        let copied = |paragraphs| samples::unclosed_tag(&attributes, paragraphs);
        assert!(parse(&copied(4_999)).is_ok());
        assert_refused(parse(&copied(5_000)), "more than 500000 attributes");
    }

    /// The tags after the first `<html>` or `<body>` add their attributes to it.
    #[test]
    fn test_attributes_of_one_element_are_limited() {
        let reason = "one of its elements has more than 1000 attributes";
        let tag = |name: &str, range: Range<usize>| {
            let attributes: Vec<String> = range.map(|id| format!(" a{id}")).collect();
            format!("<{name}{}>", attributes.concat())
        };

        for name in ["img", "html", "body"] {
            assert!(parse(&tag(name, 0..1_000)).is_ok(), "{name}");
            assert_refused(parse(&tag(name, 0..1_001)), reason);
        }
        for name in ["html", "body"] {
            let start = format!("{}{}<p>x", tag(name, 0..600), tag(name, 200..1_000));
            assert!(parse(&start).is_ok(), "{name}");
            assert_refused(
                parse(&format!("{start}{}", tag(name, 1_000..1_001))),
                reason,
            );
        }
    }

    /// The name and the value of an attribute both count.
    #[test]
    fn test_text_of_attributes_is_limited() {
        const MIB: usize = 1024 * 1024;
        let reason = "its attributes hold more than 16777216 bytes";
        let title = |bytes: usize| format!("title={}", "v".repeat(bytes - "title".len()));

        assert!(parse(&format!("<br {}>", title(16 * MIB))).is_ok());
        assert_refused(parse(&format!("<br {}>", title(16 * MIB + 1))), reason);

        for attribute in [title(MIB), "n".repeat(MIB)] {
            assert!(parse(&samples::unclosed_tag(&attribute, 15)).is_ok());
            assert_refused(parse(&samples::unclosed_tag(&attribute, 16)), reason);
        }
    }

    /// Without a limit, these pages of less than 1 MB would give 60 million
    /// attributes, or 6 GB of text.
    #[test]
    fn test_unclosed_elements_with_large_attributes_are_refused_early() {
        assert_refused(
            parse(&samples::unclosed_tag(&samples::attributes(1_000), 60_000)),
            "more than 500000 attributes",
        );
        let long = format!("title={}", "v".repeat(100_000));
        assert_refused(
            parse(&samples::unclosed_tag(&long, 60_000)),
            "its attributes hold more than",
        );
    }

    /// The text of a table left open waits for the end of the page, so its copy
    /// of the element comes after the last chunk.
    #[test]
    fn test_attributes_of_the_last_copy_are_counted() {
        let limits = Limits {
            attributes: Attributes {
                count: 2,
                ..LIMITS.attributes
            },
            ..LIMITS
        };

        assert!(parse_within("<p><b a>x</p><table>", limits).is_ok());
        assert!(parse_within("<p><b a>x</p><table>y", limits).is_ok());
        assert_refused(
            parse_within("<p><b a>x</p><p>x</p><table>y", limits),
            "more than 2 attributes",
        );
    }

    /// Each attribute is compared with all those before it, so this one element
    /// would take minutes. A shorter time than the real one makes the test
    /// fast.
    #[test]
    fn test_time_is_limited() {
        let limits = Limits {
            time: Duration::from_millis(50),
            ..LIMITS
        };

        assert_refused(
            parse_within(&format!("<p {}>x", samples::attributes(1_000_000)), limits),
            "more than 50ms to parse",
        );
        assert_eq!(LIMITS.time, Duration::from_secs(5));
    }

    #[test]
    fn test_quotes_and_lists_lose_their_indentation_beyond_eight() {
        for (open, name) in [
            ("<blockquote>", "blockquote"),
            ("<ul><li>", "ul"),
            ("<ol><li>", "ol"),
            ("<dl><dd>", "dd"),
            ("<dl><dd>", "dl"),
        ] {
            let kept = parse(&samples::nested(open, 8, "text")).unwrap();
            assert_eq!(count(&kept, name), 8, "{name}");
            assert_eq!(count(&kept, "div"), 0, "{name}");

            let flattened = parse(&samples::nested(open, 20, "text")).unwrap();
            assert_eq!(count(&flattened, name), 8, "{name}");
            assert_eq!(flattened.text().as_ref(), "text", "{name}");
        }
    }

    #[test]
    fn test_text_of_every_nested_quote_is_kept() {
        let (quotes, texts): (Vec<String>, Vec<String>) = (0..30)
            .map(|level| {
                (
                    format!("<blockquote>quote {level}. "),
                    format!("quote {level}. "),
                )
            })
            .unzip();

        let document = parse(&quotes.concat()).unwrap();

        assert_eq!(count(&document, "blockquote"), 8);
        assert_eq!(document.text().as_ref(), texts.concat());
    }

    /// Quotes and lists add up, since the prefixes of both are on each line. An
    /// element after the deep ones is not deep itself.
    #[test]
    fn test_indentation_is_counted_along_each_branch() {
        let deep = "<ul><li><blockquote>".repeat(5);
        let close = "</blockquote></li></ul>".repeat(5);
        let document = parse(&format!("{deep}deep{close}<blockquote>after")).unwrap();

        assert_eq!(count(&document, "ul"), 4);
        assert_eq!(count(&document, "blockquote"), 4 + 1);
    }

    /// Headings are counted apart: one in a deep list is still a heading.
    #[test]
    fn test_headings_become_blocks_beyond_eight() {
        let nested = parse(&samples::nested("<h2><section>", 20, "text")).unwrap();
        assert_eq!(count(&nested, "h2"), 8);
        assert_eq!(nested.text().as_ref(), "text");

        let in_a_list = parse(&samples::nested("<ul><li>", 20, "<h2>text</h2>")).unwrap();
        assert_eq!(count(&in_a_list, "h2"), 1);
    }

    /// The content of a template is not in the tree, but it would be in the
    /// HTML of the document. A declarative shadow root is a template too.
    #[test]
    fn test_templates_are_removed() {
        let page = format!(
            "<p>before</p>{}{}<p>after</p>",
            samples::nested("<template><i>", 100, "hidden"),
            "</i></template>".repeat(100)
        );

        let html = parse(&page).unwrap().html();

        assert!(html.contains("before") && html.contains("after"), "{html}");
        assert!(!html.contains("template"), "{html}");
        assert!(!html.contains("hidden"), "{html}");

        let shadow = parse("<div><template shadowrootmode=open><p>lost</template>kept").unwrap();
        assert_eq!(shadow.text().as_ref(), "kept");
        assert!(!shadow.html().contains("lost"));
    }

    #[test]
    fn test_syntax_errors_are_not_kept() {
        let document = parse(&format!("<!DOCTYPE html>{}<p>x</p>", "</a>".repeat(100))).unwrap();

        assert!(document.errors.borrow().is_empty());
    }
}
