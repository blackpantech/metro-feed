//! Rendering HTML as text for a terminal.
//!
//! [`render_page`] is for the HTML of a page or of an article, which must show
//! something, and [`render_feed_text`] for the text of a feed, which can also be
//! a plain text. Both go through the same steps:
//!
//! 1. `document::parse` reads the HTML, within its limits.
//! 2. `outline` keeps what can be shown, draws the tables and numbers the links.
//! 3. `layout` wraps the outline, with `html2text`.
//! 4. The pieces that must not be cut are put back (see `wrapping`), and the
//!    control characters are removed (see `text`).
//!
//! # The text
//!
//! | HTML | Text |
//! |---|---|
//! | heading | `## Title`, with one `#` per level |
//! | list | `* item`, or `1. item` |
//! | quote | `> quote` |
//! | emphasis, strong, code | `*text*`, `**text**`, `` `text` `` |
//! | link | `[text][1]`, the address being the first of [`RenderedText::links`] |
//! | image | `[image: alternative text]`, or nothing |
//! | simple table | columns with borders |
//! | other table | cells one below the other |
//!
//! No line is wider than asked, with two exceptions. A line of code or a word
//! that is too wide is never cut. The prefixes of quotes, lists and headings
//! always leave [`MIN_COLUMNS`] for the text.

use dom_query::Document;

use super::{
    document, extract,
    layout::{self, MIN_COLUMNS},
    outline::{LineBreaks, Outline},
    tags, text,
};
use crate::MetroError;

/// A text to show in a terminal, with its links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderedText {
    /// The text, without a line break at the end. It holds no other control
    /// character than line breaks. Empty when there is nothing to show.
    pub(crate) text: String,
    /// The absolute address of each numbered link: the first is that of `[1]`.
    /// They hold no control character, but any scheme is possible
    /// (`javascript:`).
    pub(crate) links: Vec<String>,
}

/// Render a page, or its article, as text in lines of `width` columns.
///
/// It is [`render`] for HTML that a reader is waiting for: the text is never
/// empty.
///
/// # Errors
///
/// The same as [`render`], and the [`MetroError::Generic`] of a page without an
/// article when there is nothing to show, such as an image without alternative
/// text.
pub(crate) fn render_page(
    html: &str,
    base_url: Option<&str>,
    width: usize,
) -> Result<RenderedText, MetroError> {
    let rendered = render(html, base_url, width)?;
    if rendered.text.is_empty() {
        return Err(extract::no_article());
    }
    Ok(rendered)
}

/// Render HTML as text, in lines of `width` columns.
///
/// Relative links are resolved against `base_url`, the address of the page, or
/// against the `<base>` of the page. A link that cannot be resolved is shown as
/// text, without a number.
///
/// # Errors
///
/// [`MetroError::Generic`] when the HTML goes beyond the limits of
/// `document::parse`, when its relative links would take too much room once they
/// are absolute, when its code would because of what is repeated before each
/// line, or when it cannot be laid out.
fn render(html: &str, base_url: Option<&str>, width: usize) -> Result<RenderedText, MetroError> {
    let document = document::parse(html)?;
    render_document(&document, base_url, width, LineBreaks::AreSpaces)
}

/// Render the text that a feed gives for an entry, in lines of `width` columns.
///
/// It is rendered like the HTML of [`render`] when it holds the tag of an HTML
/// element. If not, it is a plain text: its line breaks are kept, and so is each
/// `<`, as in `<ann@example.com>`. Its character references are decoded in both
/// cases, since many feeds send `[&#8230;]` without any tag.
///
/// `base_url` is the link of the entry.
///
/// # Errors
///
/// The same as [`render`], and [`MetroError::Generic`] when a plain text has too
/// many lines.
pub(crate) fn render_feed_text(
    text: &str,
    base_url: Option<&str>,
    width: usize,
) -> Result<RenderedText, MetroError> {
    if tags::holds_html_tag(text) {
        return render(text, base_url, width);
    }
    // The parser would take `<ann@example.com>` for a tag, and drop it.
    let document = document::parse(&text.replace('<', "&lt;"))?;
    document::check_lines(&document)?;
    render_document(&document, base_url, width, LineBreaks::EndLines)
}

/// Render a parsed document.
fn render_document(
    document: &Document,
    base_url: Option<&str>,
    width: usize,
    line_breaks: LineBreaks,
) -> Result<RenderedText, MetroError> {
    let mut outline = Outline::new(document, base_url, width, line_breaks)?;
    let laid_out = layout::lay_out(&outline.tree, width, MIN_COLUMNS)?;
    let mut text = String::with_capacity(laid_out.len());
    for line in laid_out.lines() {
        for line in outline.kept.put_back(line)?.split('\n') {
            text::push_safe(&mut text, line.trim_end());
            text.push('\n');
        }
    }
    Ok(RenderedText {
        text: text.trim_matches('\n').to_string(),
        links: outline.links,
    })
}

#[cfg(test)]
mod tests {
    use unicode_width::UnicodeWidthStr;

    use super::*;
    use crate::reader::samples;

    const URL: &str = "https://example.com/a/post";

    /// The text of some HTML at a width of 40 columns.
    fn text(html: &str) -> String {
        text_at(html, 40)
    }

    fn text_at(html: &str, width: usize) -> String {
        render(html, Some(URL), width).unwrap().text
    }

    /// The width of the longest line.
    fn widest_line(text: &str) -> usize {
        text.lines().map(UnicodeWidthStr::width).max().unwrap()
    }

    #[test]
    fn test_page_that_shows_nothing_is_an_error() {
        let rendered = render_page("<p>a", Some(URL), 40).unwrap();
        assert_eq!(rendered.text, "a");

        let error = render_page("<p><img src=/pixel.png></p>", Some(URL), 40).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message == "the page holds no readable article"),
            "{error:?}"
        );
    }

    #[test]
    fn test_paragraphs_are_wrapped_at_the_width() {
        let words: Vec<&str> = samples::PARAGRAPH[3..].split_whitespace().collect();
        for width in [20, 60, 100] {
            let text = text_at(&samples::PARAGRAPH.repeat(2), width);
            assert!(widest_line(&text) <= width, "{width}: {text}");
            assert!(widest_line(&text) > width - 10, "{width}: {text}");
            assert_eq!(text.matches("\n\n").count(), 1, "{text}");
            assert_eq!(text.split_whitespace().count(), 2 * words.len());
        }
    }

    #[test]
    fn test_headings_have_a_mark_for_each_level() {
        assert_eq!(
            text("<h1>One</h1>a<h3>Three</h3>b"),
            "# One\n\na\n\n### Three\n\nb"
        );
        assert_eq!(
            text_at("<h2>the first tram leaves</h2>", 23),
            "## the first tram\n## leaves"
        );
    }

    #[test]
    fn test_lists_are_indented() {
        assert_eq!(
            text_at("<p>a<ul><li>one two<ul><li>three</ul><li><p>four</ul>b", 9),
            "a\n\n* one two\n  * three\n* four\n\nb"
        );
        assert_eq!(
            text_at("<ol start=9><li>the first tram leaves<li>three</ol>", 24),
            "9.  the first tram\n    leaves\n10. three"
        );
        assert_eq!(text("<ol start=0><li>a<li>b</ol>"), "0. a\n1. b");
        assert_eq!(
            text("<dl><div><dt>term<dd>one</div><dt>other<dd>two</dl>"),
            "*term*\n  one\n*other*\n  two"
        );
    }

    #[test]
    fn test_empty_items_are_only_shown_with_a_number() {
        assert_eq!(text("<ol><li>a<li><li>c</ol>"), "1. a\n2.\n3. c");
        assert_eq!(text("<ul><li>a<li><li>c</ul>"), "* a\n* c");
    }

    /// Not valid HTML, but common.
    #[test]
    fn test_list_directly_in_a_list_belongs_to_the_item_before() {
        assert_eq!(
            text("<ol><li>a<li>b</li><ol><li>c</ol><li>d</ol>"),
            "1. a\n2. b\n   1. c\n3. d"
        );
        assert_eq!(text("<ul><ul><li>a</ul></ul>"), "* * a");
    }

    #[test]
    fn test_quotes_have_a_mark_on_each_line() {
        assert_eq!(
            text_at(
                "a<blockquote><p>the first tram leaves</p><p>three</blockquote>b",
                22
            ),
            "a\n\n> the first tram\n> leaves\n>\n> three\n\nb"
        );
    }

    #[test]
    fn test_blocks_are_on_lines_of_their_own() {
        assert_eq!(
            text("<section>a</section><section>b</section><div>c<div>d</div>e</div>"),
            "a\nb\nc\nd\ne"
        );
        assert_eq!(
            text("<p>a</p><figure><img src=x alt=y><figcaption>b</figcaption></figure><p>c"),
            "a\n\n[image: y]\nb\n\nc"
        );
        assert_eq!(text("a<br>b<br><br><br>c<br>"), "a\nb\n\nc");
        assert_eq!(text("<p>a</p><p>&nbsp;</p><p>&nbsp; b"), "a\n\nb");
        // One empty line, however many blocks start or end there.
        assert_eq!(
            text("<p>a</p><figure><blockquote><p>b</p></blockquote></figure><dl></dl><p>c"),
            "a\n\n> b\n\nc"
        );
    }

    #[test]
    fn test_content_that_a_browser_hides_is_left_out() {
        for name in [
            "title",
            "script",
            "style",
            "iframe",
            "audio",
            "video",
            "canvas",
            "noframes",
            "datalist",
            "annotation",
            "annotation-xml",
        ] {
            assert_eq!(text(&format!("a <{name}>x</{name}>b")), "a b", "{name}");
        }
        assert_eq!(text("a <!-- x -->b"), "a b");
        assert_eq!(
            text("<html><head>\n<title>x</title><style>x</style>\n</head>\n<body><p>a"),
            "a"
        );
    }

    #[test]
    fn test_long_word_can_be_broken_where_the_page_says() {
        assert_eq!(
            text_at("<p>Donau<wbr>dampf<wbr>schiff", 10),
            "Donaudampf\nschiff"
        );
        assert_eq!(text("<p>Donau<wbr>dampf<wbr>schiff"), "Donaudampfschiff");
    }

    #[test]
    fn test_prefixes_leave_a_minimum_of_columns_for_the_text() {
        let nested = "<blockquote>".repeat(8);
        let words = "tram ".repeat(8);
        for width in [1, 20, 30] {
            assert_eq!(
                text_at(&format!("{nested}{words}"), width),
                ["> > > > > > > > tram tram tram tram"; 2].join("\n"),
                "{width}"
            );
        }
        // A word that fits in the minimum is not cut, and a wider one neither.
        for word in ["x".repeat(20), "x".repeat(21)] {
            let text = text_at(&format!("{nested}{word} {word}"), 10);
            assert_eq!(
                text,
                vec![format!("{}{word}", "> ".repeat(8)); 2].join("\n")
            );
        }
    }

    #[test]
    fn test_code_keeps_its_lines_at_any_width() {
        let long = "x".repeat(30) + "  " + &"y".repeat(30);
        let code = format!("fn a() {{\n    b(<i>\"1\"</i>);\n\n    {long}\n}}");
        for width in [1, 20, 60] {
            assert_eq!(
                text_at(
                    &format!("<p>a</p><pre><code>{code}\n</code></pre><p>b"),
                    width
                ),
                format!("a\n\n{}\n\nb", code.replace("<i>", "").replace("</i>", ""))
            );
        }
        assert_eq!(text("a <code>b</code>"), "a `b`");
        assert_eq!(text("<strong><pre>\n\n  a\n b</pre></strong>"), "  a\n b");
        assert_eq!(text("a<pre>\n\n  b</pre>"), "a\n\n  b");
        assert_eq!(
            text("<pre>a<br><br><br>b<table><tr><td>c<td>d</table><pre>e</pre>f</pre>"),
            "a\n\n\nb\nc\nd\ne\nf"
        );
        assert_eq!(text("<pre><div>a</div><div>b<br>c</div></pre>"), "a\nb\nc");
    }

    #[test]
    fn test_code_in_a_quote_or_a_list_keeps_its_place() {
        let code = "<pre>a\n  b\nc</pre>";
        assert_eq!(text(&format!("<blockquote>{code}")), "> a\n>   b\n> c");
        assert_eq!(text(&format!("<ol><li>{code}")), "1. a\n     b\n   c");
    }

    /// Blogs number the lines of their code with a table.
    #[test]
    fn test_code_in_a_table_is_not_in_a_column() {
        let html = "<table><tr><td><pre>1\n2</pre><td><pre>let a;\nlet b;</pre></table>";
        assert_eq!(text_at(html, 5), "1\n2\n\nlet a;\nlet b;");
    }

    #[test]
    fn test_images_are_shown_by_their_text() {
        assert_eq!(
            text("<p><img src=a alt='A\n map'><img src=b><img src=c alt=' '>"),
            "[image: A map]"
        );
        // Such as a picture that a script loads.
        assert_eq!(text("<img alt=late>"), "[image: late]");
        assert_eq!(
            text("a <svg><title>Logo</title><text>b</text></svg> <svg><path/></svg>c"),
            "a [image: Logo] c"
        );
    }

    #[test]
    fn test_marks_and_superscripts() {
        assert_eq!(
            text(
                "<em>a</em> <strong>b</strong> <b>c</b> <i class=icon></i>x<sup>2</sup> y<sup>th</sup>"
            ),
            "*a* **b** **c** x² y^{th}"
        );
        assert_eq!(text("a<sup><a href=#n>1</a></sup>"), "a[1][1]");
    }

    #[test]
    fn test_table_has_columns_when_it_fits() {
        let table = "<p>x</p><table><caption>Cap</caption><thead><tr><th>Name<th>Day</thead>\
             <tfoot><tr><td>end<td></tfoot><tbody><tr><td>one two<td>Monday</table><p>y";
        let columns = "x\n\nCap\n\n───────┬──────\nName   │Day\n───────┼──────\nend    │\n\
             ───────┼──────\none two│Monday\n───────┴──────\n\ny";
        for width in [14, 60, 100] {
            assert_eq!(text_at(table, width), columns, "{width}");
        }
        assert_eq!(
            text("<table><tr><td colspan=2>wide<td>a<tr><td>1<td>2<td>3</table>"),
            "─────┬─\nwide │a\n──┬──┼─\n1 │2 │3\n──┴──┴─"
        );
    }

    #[test]
    fn test_table_wider_than_the_width_keeps_its_words() {
        let table = "<table><tr><td>Wednesday<td>Donaudampfschiff<td>third</table>";
        for width in [0, 1, 4, 12, 20, 30] {
            let text = text_at(table, width);
            for word in ["Wednesday", "Donaudampfschiff", "third"] {
                assert!(text.contains(word), "{width}: {text}");
            }
            assert!(widest_line(&text) <= width.max(16), "{width}: {text}");
        }
        assert!(text(table).contains("Wednesday│Donaudampfschiff│third"));
    }

    /// The marks around a word count too, although they come later.
    #[test]
    fn test_linked_word_as_wide_as_the_line_is_not_cut_in_a_table() {
        let text = text_at("<table><tr><td><a href=x>abcdefgh</a><td>i</table>", 8);
        assert!(text.contains("[abcdefgh][1]"), "{text}");
    }

    #[test]
    fn test_table_that_is_not_simple_has_no_columns() {
        for (table, expected) in [
            ("<tr><td>a<tr><td>b", "a\n\nb"),
            ("<tr><td rowspan=2>a<td>b<tr><td>c", "a\nb\n\nc"),
            ("<tr><td><table><tr><td>a</table><td>b", "a\n\nb"),
        ] {
            assert_eq!(text(&format!("<table>{table}</table>")), expected);
        }
        let long = "word ".repeat(201);
        for table in [
            format!("<tr><td>{long}<td>a"),
            "<tr><td>a<td>b".repeat(10_001),
        ] {
            assert!(!text(&format!("<table>{table}</table>")).contains('│'));
        }
        let cells = "<tr><td>word<td>word".repeat(200);
        assert!(text(&format!("<table>{cells}</table>")).contains('│'));
    }

    /// The other cells still use the width that was asked.
    #[test]
    fn test_table_with_a_word_wider_than_the_width_has_no_columns() {
        assert_eq!(
            text_at("<table><tr><td>abcdefghijkl<td>one two six</table>", 8),
            "abcdefghijkl\none two\nsix"
        );
    }

    #[test]
    fn test_each_table_has_its_own_columns() {
        let long = "x".repeat(30);
        let text = text(&format!(
            "<table><tr><td>{long}<td>a</table><table><tr><td>one two three four five six<td>one two \
             three four five six</table>"
        ));
        assert_eq!(text.matches('│').count(), 1 + 2, "{text}");
    }

    #[test]
    fn test_table_without_text_leaves_nothing() {
        assert_eq!(text("a<table><tr><td><td></table>b"), "a\nb");
    }

    #[test]
    fn test_word_wider_than_the_width_is_not_cut() {
        let word = "https://example.com/".to_string() + &"x".repeat(40);
        assert_eq!(
            text(&format!("<ul><li>see <b><a href=x>{word}</a></b>, now")),
            format!("* see\n  **[{word}][1]**,\n  now")
        );
    }

    /// Such a text has no spaces, but its lines can end anywhere.
    #[test]
    fn test_chinese_and_japanese_are_wrapped() {
        let sentence = "京都の夏はとても暑い。".repeat(10);
        let text = text(&format!("<p>{sentence}"));
        assert_eq!(widest_line(&text), 40, "{text}");
        assert_eq!(text.replace('\n', ""), sentence);
    }

    /// The crate that wraps the text counts the columns of these characters in
    /// two ways, and then panics or stops wrapping.
    #[test]
    fn test_emoji_do_not_prevent_the_wrapping() {
        let html = format!(
            "<p>{} {}",
            "\u{2764}\u{fe0f}".repeat(40),
            "word ".repeat(40)
        );
        assert_eq!(widest_line(&text(&html)), 40);
    }

    #[test]
    fn test_links_are_numbered_in_order() {
        let html = "<p>See <a href='https://b.example/x'>one</a> and <a href='two'>the \
             <b>second</b></a>, <a href='mailto:a@b.example'>write</a>, <a name=x>no link</a>.";
        let rendered = render(html, Some(URL), 100).unwrap();

        assert_eq!(
            rendered.text,
            "See [one][1] and [the **second**][2], [write][3], no link."
        );
        assert_eq!(
            rendered.links,
            [
                "https://b.example/x",
                "https://example.com/a/two",
                "mailto:a@b.example"
            ]
        );
    }

    #[test]
    fn test_link_that_cannot_be_resolved_has_no_number() {
        let html =
            "<a href='two'>a</a> <a href='https://['>b</a> <a href='https://b.example'>c</a>";
        let rendered = render(html, None, 40).unwrap();

        assert_eq!(rendered.text, "a b [c][1]");
        assert_eq!(rendered.links, ["https://b.example/"]);
    }

    #[test]
    fn test_link_without_text_is_left_out() {
        let html = "<p>a <a href=x><img src=y></a><a href=z> </a><a href=t>&#27;</a>\
             <a href=v><img src=y alt=map></a>";
        let rendered = render(html, Some(URL), 40).unwrap();

        assert_eq!(rendered.text, "a [[image: map]][1]");
        assert_eq!(rendered.links, ["https://example.com/a/v"]);
    }

    #[test]
    fn test_link_around_several_blocks_has_one_number() {
        let html = "<a href=x><h2>Title</h2><p>Summary</p></a>";
        let rendered = render(html, Some(URL), 40).unwrap();

        assert_eq!(rendered.text, "## [Title][1]\n\n[Summary][1]");
        assert_eq!(rendered.links, ["https://example.com/a/x"]);
    }

    /// The extraction resolves most links before the rendering does.
    #[test]
    fn test_article_and_raw_page_have_the_same_links() {
        for (base, intro) in [
            ("", "https://example.com/a/intro"),
            ("<base href='/docs/'>", "https://example.com/docs/intro"),
        ] {
            let page = format!(
                "<head><title>The first tram</title>{base}</head><body><article>{}<p>\
                 <a href='intro'>a</a> <a href='../b?c#d'>b</a> <a href='#notes'>c</a> \
                 <a href='//cdn.example/x y'>d</a> <a href='mailto:a@b.example'>e</a></p>",
                samples::PARAGRAPH
            );
            let raw = render(&page, Some(URL), 80).unwrap();
            let article = extract::extract_article(&page, URL).unwrap();

            assert_eq!(raw.links.len(), 5);
            assert_eq!(raw.links[0], intro);
            assert_eq!(
                render(&article.html, Some(URL), 80).unwrap().links,
                raw.links
            );
        }
    }

    #[test]
    fn test_control_characters_are_removed() {
        for control in ["\u{1b}", "&#27;", "\u{9b}", "\u{7f}", "&#7;"] {
            for html in [
                format!("<p>a{control}b"),
                format!("<pre>a{control}b</pre>"),
                format!("<img alt='a{control}b'>"),
                format!("<table><tr><td>a{control}b<td>c</table>"),
                format!("<a href='/x{control}y'>a{control}b</a>"),
            ] {
                let rendered = render(&html, Some(URL), 40).unwrap();
                assert!(rendered.text.contains("ab"), "{html:?}");
                let shown = rendered.text.replace('\n', "") + &rendered.links.concat();
                assert!(!shown.contains(char::is_control), "{html:?}: {shown:?}");
            }
        }
    }

    #[test]
    fn test_tabs_become_spaces() {
        assert_eq!(text("<p>a\tb"), "a b");
        assert_eq!(text("<pre>if a:\n\tb</pre>"), "if a:\n    b");
        assert_eq!(text_at("<pre>\t\ta\tb</pre>", 3), "        a    b");
        assert_eq!(
            render("<a href='x\ty'>a</a>", Some(URL), 40).unwrap().links,
            ["https://example.com/a/xy"]
        );
    }

    #[test]
    fn test_feed_text_without_an_element_keeps_its_lines() {
        let rendered = render_feed_text(
            "One line that is too long\r\nTwo\n\n\nThree < four [&#8230;] &amp; &#27;[2J\u{9b}\tend\n",
            Some(URL),
            16,
        )
        .unwrap();
        assert_eq!(
            rendered.text,
            "One line that is\ntoo long\nTwo\n\n\nThree < four […]\n& [2J end"
        );
        assert_eq!(rendered.links, Vec::<String>::new());
    }

    #[test]
    fn test_feed_text_with_an_element_is_html() {
        for (feed_text, expected) in [
            ("a\nb <a href=c>d</a> [&#8230;]", "a b [d][1] […]"),
            ("a\nb<br>c", "a b\nc"),
        ] {
            let rendered = render_feed_text(feed_text, Some(URL), 40).unwrap();
            assert_eq!(rendered.text, expected);
        }
        // A page is always HTML.
        assert_eq!(text("a\nb"), "a b");
    }

    #[test]
    fn test_feed_text_keeps_the_signs_that_start_no_html_tag() {
        for (feed_text, expected) in [
            (
                "Contact <jane@example.com> now\nif x <y",
                "Contact <jane@example.com> now\nif x <y",
            ),
            ("a < b\n<3 </y> <", "a < b\n<3 </y> <"),
            ("&lt;<y&amp<&#8230;<", "<<y&<…<"),
            ("<y \u{1b}&#27;\u{9b}\tz>", "<y z>"),
        ] {
            let rendered = render_feed_text(feed_text, Some(URL), 40).unwrap();
            assert_eq!(rendered.text, expected);
        }
    }

    /// With such a tag, the rest of the text is HTML too.
    #[test]
    fn test_feed_text_with_any_known_tag_is_html() {
        for (feed_text, expected) in [
            ("a\nb<BR>c", "a b\nc"),
            ("a\nb</b>", "a b"),
            ("a\nb <x>c</x> <i class='d'>e</i>", "a b c e"),
        ] {
            let rendered = render_feed_text(feed_text, Some(URL), 40).unwrap();
            assert_eq!(rendered.text, expected, "{feed_text}");
        }
    }

    #[test]
    fn test_nothing_to_show_is_an_empty_text() {
        for html in [
            "",
            " \n ",
            "<div><p></p></div>",
            "<img src=a>",
            "<pre>\n\n</pre>",
        ] {
            let empty = RenderedText {
                text: String::new(),
                links: Vec::new(),
            };
            assert_eq!(render(html, None, 40).unwrap(), empty, "{html:?}");
            assert_eq!(render_feed_text(html, None, 40).unwrap(), empty, "{html:?}");
        }
    }

    #[test]
    fn test_any_width_is_accepted() {
        let html = "<h2>ab</h2><blockquote><ul><li>ab 京都</ul></blockquote><pre>ab</pre>\
             <table><tr><td>ab<td>c</table>";
        for width in [0, 1, 2, 3, usize::MAX] {
            let text = text_at(html, width);
            assert_eq!(text.matches("ab").count(), 4, "{width}: {text}");
        }
    }

    #[test]
    fn test_hostile_html_is_refused() {
        for html in [
            samples::nested("<div>", 40_000, "x"),
            samples::unclosed(500, 200_000),
            samples::unclosed_tag(&samples::attributes(1_000), 60_000),
        ] {
            for result in [render(&html, None, 80), render_feed_text(&html, None, 80)] {
                let error = result.unwrap_err();
                assert!(
                    matches!(&error, MetroError::Generic(message)
                        if message.contains("not readable")),
                    "{error:?}"
                );
            }
        }
    }

    #[test]
    fn test_addresses_that_grow_too_much_are_refused() {
        let base = format!("<base href='/{}/'>", "x".repeat(1024 * 1024));
        let page = |link: &str| format!("{base}{}", format!("<a href='{link}'>a</a>").repeat(17));

        let error = render(&page("x"), Some(URL), 80).unwrap_err();
        assert!(error.to_string().contains("would grow"), "{error}");
        assert!(render(&page("https://b.example/"), Some(URL), 80).is_ok());
    }

    /// The numbers of these lists alone would fill a line of 80 columns.
    #[test]
    fn test_prefixes_do_not_multiply_the_size_of_the_text() {
        let lists = "<ol start=4294967295><li>".repeat(8) + &"<h6>".repeat(8);
        let html = lists + &"a ".repeat(100_000);
        for width in [1, 80, 100] {
            let text = text_at(&html, width);
            assert_eq!(text.matches('a').count(), 100_000);
            assert!(text.len() < 10 * html.len(), "{width}: {}", text.len());
        }
    }

    /// They would take gigabytes at the size limit of a feed.
    #[test]
    fn test_plain_text_with_too_many_lines_is_refused() {
        for line in ["a\n", "a&#10;"] {
            let error = render_feed_text(&line.repeat(200_001), None, 80).unwrap_err();
            assert!(error.to_string().contains("200000 lines"), "{error}");
        }
        assert!(render_feed_text(&"a\n".repeat(20_000), None, 80).is_ok());
    }

    /// The lines of code cannot be made longer to have fewer prefixes.
    #[test]
    fn test_code_whose_prefixes_take_too_much_room_is_refused() {
        let page = |lines: usize| {
            let lists = "<ol start=4294967295><li>".repeat(8);
            format!("{lists}<pre>{}", "x\n".repeat(lines))
        };
        let error = render(&page(200_000), None, 80).unwrap_err();
        assert!(
            matches!(&error, MetroError::Generic(message)
                if message.contains("its indented lines would grow")),
            "{error:?}"
        );
        assert!(render(&page(100_000), None, 80).is_ok());
    }

    /// Without columns, the text of the next tables is still there.
    #[test]
    fn test_tables_lose_their_columns_once_they_take_too_much_text() {
        // The rows after the first one are as wide as it is, but nearly empty.
        let first = format!("<tr>{}", format!("<td>{}", "x".repeat(1_000)).repeat(20));
        let wide = format!(
            "<table>{first}{}</table>",
            "<tr><td colspan=20>a".repeat(850)
        );
        let small = "<table><tr><td>one<td>two</table>";
        let columns = "───┬───\none│two\n───┴───";

        let shown = text_at(&format!("{small}{wide}{small}"), 30_000);
        assert!(shown.starts_with(columns));
        assert!(shown.ends_with("\n\none\ntwo"));
        assert!(text_at(&small.repeat(2), 30_000).ends_with(columns));
    }

    /// These are within the limits of the parse. Without the rules on tables,
    /// some would take minutes or tens of gigabytes.
    #[test]
    fn test_hostile_html_within_the_limits_is_rendered() {
        let row = |cell: &str, cells: usize| format!("<tr>{}", cell.repeat(cells));
        let pages = [
            samples::nested("<table><tr><td>a<td>", 120, "x"),
            samples::nested("<div>", 505, "x"),
            samples::nested("<blockquote><h6>", 200, &"word ".repeat(2_000)),
            format!("<table>{}", row("<td>x", 20_000)),
            format!(
                "<table>{}{}",
                row("<td>x", 5_000),
                row("<td>x", 1).repeat(5_000)
            ),
            format!(
                "<table>{}",
                row("<td colspan=1000000000>x", 2).repeat(10_000)
            ),
            format!("<table>{}", row("<td rowspan=65534>x", 1).repeat(8_000)),
            format!("<ol start=99999999999999999999>{}", "<li>x".repeat(5_000)),
            format!("<ol start=4294967295>{}", "<li>x".repeat(10)),
            format!("<pre>{}", "x\n".repeat(1_000_000)),
            "<a href=y>x</a>".repeat(20_000),
            "x".repeat(1_000_000),
        ];
        samples::on_small_stack(move || {
            for page in &pages {
                for width in [0, 80] {
                    let text = text_at(page, width);
                    assert!(text.contains('x') || text.contains("word"), "{width}");
                }
            }
        });
    }
}
