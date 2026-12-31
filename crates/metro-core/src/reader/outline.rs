//! The outline of a document: the tree that `html2text` lays out.
//!
//! `html2text` wraps paragraphs, puts prefixes in front of quotes, titles and
//! lists, and draws tables. It is not given the document itself, because it
//! loses or damages the text of ordinary pages: two `<section>` run into each
//! other, the last rows (`<tfoot>`) and the caption of a table disappear, and
//! so does an image without an address. [`Outline`] builds a smaller tree, with
//! only the elements it lays out well. Every text in it is already complete,
//! with the marks and numbers of `inline`.
//!
//! # Tables
//!
//! Pages use tables for data, but also to place anything side by side. A table
//! keeps its columns when it is a simple one (see `fits_in_columns`). The cells
//! of the others are shown one below the other, each row being a paragraph.
//! That also bounds the work: `html2text` handles a cell for each row and each
//! column, even where the page has none, so a long row followed by many short
//! ones would give billions of them.
//!
//! Columns also fill each line up to the width of the table, with spaces and
//! borders, so a page made of tables could take gigabytes of text. Once the
//! tables of a page take more than [`MAX_TABLES_TEXT`], the next ones have no
//! columns either. Their text is all there, and the page is still shown.
//!
//! # Code
//!
//! Each line of a `<pre>` is kept as it is (see `wrapping`). Only links are
//! marked in it: `*` or `` ` `` would look like a part of the code.

use std::rc::Rc;

use dom_query::{Document, NodeRef};
use html2text::{Element, Handle, RcDom};
use html5ever::{
    Attribute, LocalName, QualName,
    interface::{ElementFlags, NodeOrText, TreeSink},
    ns,
};

use super::{
    document::{self, HEADINGS},
    inline::{self, InlineText, Mark},
    layout::{self, MIN_COLUMNS},
    links::LinkResolver,
    wrapping::{self, KeptPieces},
};
use crate::MetroError;

/// Elements whose content a browser does not show, or not as text.
const HIDDEN: &[&str] = &[
    "title",
    "script",
    "style",
    "iframe",
    "audio",
    "video",
    "canvas",
    "noframes",
    "datalist",
    // The source of a formula, next to the formula.
    "annotation",
    "annotation-xml",
];

/// Elements with an empty line around them, besides those that have a layout of
/// their own.
const PARAGRAPHS: &[&str] = &["p", "figure", "dl", "caption", "table", "tr"];

/// Elements on lines of their own, besides [`PARAGRAPHS`] and those that have a
/// layout of their own.
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "body",
    "center",
    "details",
    "dialog",
    "div",
    "fieldset",
    "figcaption",
    "footer",
    "form",
    "header",
    "hgroup",
    "hr",
    "legend",
    "li",
    "main",
    "nav",
    "option",
    "section",
    "summary",
    "td",
    "th",
];

/// Elements that hold list items.
const LISTS: &[&str] = &["ul", "ol"];

/// How many cells a table with columns can have, empty ones included.
const MAX_CELLS: usize = 20_000;

/// How long the text of a cell can be, in characters, in a table with columns.
const MAX_CELL_CHARS: usize = 1_000;

/// How much text the tables with columns of a page can take, in bytes, before
/// the next ones lose their columns.
const MAX_TABLES_TEXT: usize = 64 * 1024 * 1024;

/// What the line breaks in the source of a text mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineBreaks {
    /// Nothing: they are spaces, as in HTML.
    AreSpaces,
    /// The end of a line, as in a plain text.
    EndLines,
}

/// A document ready to be laid out.
pub(super) struct Outline {
    /// The tree to lay out.
    pub(super) tree: RcDom,
    /// The pieces of text to put back once the tree is laid out.
    pub(super) kept: KeptPieces,
    /// The absolute addresses of the links, in the order of their numbers.
    pub(super) links: Vec<String>,
}

impl Outline {
    /// Build the outline of a `document` found at `url`, for lines of `width`
    /// columns.
    ///
    /// # Errors
    ///
    /// [`MetroError::Generic`] when its relative links would take too much room
    /// once they are absolute.
    pub(super) fn new(
        document: &Document,
        url: Option<&str>,
        width: usize,
        line_breaks: LineBreaks,
    ) -> Result<Self, MetroError> {
        let mut builder = Builder::new(LinkResolver::new(document, url), width, line_breaks);
        // A list of steps, and not calls: the depth of the document cannot
        // overflow the stack.
        let mut steps = vec![Step::Enter(document.root())];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(node) => builder.enter(&node, &mut steps)?,
                Step::StartTable => builder.start_table(),
                Step::EndTable => builder.end_table()?,
                Step::EndBlock => builder.end_block(),
                Step::EndFrames(depth) => builder.end_frames(depth),
                Step::EndCode => builder.end_code(),
                Step::EndMark => builder.inline.close(),
            }
        }
        builder.end_block();
        Ok(Self {
            tree: builder.tree,
            kept: builder.kept,
            links: builder.inline.into_links(),
        })
    }
}

/// Something to do while the document is read.
enum Step<'a> {
    /// Read a node.
    Enter(NodeRef<'a>),
    /// Start a table with columns.
    StartTable,
    /// Draw a table with columns.
    EndTable,
    /// End the current text.
    EndBlock,
    /// End the current text, and go back to this number of frames.
    EndFrames(usize),
    /// End a block of code.
    EndCode,
    /// End the element of a mark.
    EndMark,
}

/// An element of the outline that can hold texts and other elements.
struct Frame {
    name: &'static str,
    /// Its attribute, if it needs one.
    attribute: Option<(&'static str, usize)>,
    /// How many columns its text has: at least 1, and [`MIN_COLUMNS`] after a
    /// prefix, as in the layout. `None` in a table with columns, whose widths
    /// are not known yet.
    columns: Option<usize>,
    /// The element, once it is in the tree. It is only added for a text, so
    /// that an empty element leaves no trace.
    element: Option<Handle>,
}

/// Builds the outline of a document.
struct Builder {
    tree: RcDom,
    /// The frames around the current text, the outermost first. The first one
    /// holds the whole document.
    frames: Vec<Frame>,
    inline: InlineText,
    kept: KeptPieces,
    links: LinkResolver,
    line_breaks: LineBreaks,
    /// The width of the widest word of the current table with columns.
    widest_word: usize,
    /// How many bytes the tables with columns take so far.
    tables_text: usize,
}

impl Builder {
    fn new(links: LinkResolver, width: usize, line_breaks: LineBreaks) -> Self {
        Self {
            tree: RcDom::default(),
            frames: vec![Frame {
                name: "body",
                attribute: None,
                columns: Some(width.max(1)),
                element: None,
            }],
            inline: InlineText::default(),
            kept: KeptPieces::default(),
            links,
            line_breaks,
            widest_word: 0,
            tables_text: 0,
        }
    }

    /// Read the start of a node, and add the `steps` that finish it.
    fn enter<'a>(
        &mut self,
        node: &NodeRef<'a>,
        steps: &mut Vec<Step<'a>>,
    ) -> Result<(), MetroError> {
        if node.is_text() {
            self.push_text(&node.text());
            return Ok(());
        }
        // The document itself has no name.
        let name = node.node_name().unwrap_or_default();
        match &*name {
            hidden if HIDDEN.contains(&hidden) => return Ok(()),
            "br" if self.inline.in_code => self.inline.push("\n"),
            "br" => self.inline.break_line(),
            "wbr" => self.inline.push(wrapping::BREAK),
            "img" => self.push_image(&node.attr_or("alt", "")),
            "svg" => {
                let title = node
                    .children_it(false)
                    .find(|child| child.has_name("title"));
                self.push_image(&title.map(|title| title.text()).unwrap_or_default());
                return Ok(());
            }
            "a" => {
                if let Some(link) = node.attr("href")
                    && let Some(address) = self.links.resolve(&link)?
                {
                    self.open_mark(Mark::Link(address), steps);
                }
            }
            "pre" if !self.inline.in_code => {
                self.start_frame("p", None, 0, steps);
                self.inline.in_code = true;
                steps.push(Step::EndCode);
            }
            name if self.inline.in_code => {
                if name == "pre" || PARAGRAPHS.contains(&name) || BLOCKS.contains(&name) {
                    self.start_block(steps);
                }
            }
            "em" => self.open_mark(Mark::Emphasis, steps),
            "strong" | "b" => self.open_mark(Mark::Strong, steps),
            "code" => self.open_mark(Mark::Code, steps),
            "sup" => match node.children().as_slice() {
                [only] if only.is_text() && is_number(&only.text()) => {
                    self.inline.push(&superscript(&only.text()));
                    return Ok(());
                }
                // The number of a footnote needs no other mark.
                [only] if only.has_name("a") => {}
                _ => self.open_mark(Mark::Superscript, steps),
            },
            "table" if self.fits_in_columns(node) => {
                self.start_frame("p", None, 0, steps);
                steps.push(Step::EndTable);
                let (captions, rows): (Vec<_>, Vec<_>) = node
                    .children_it(true)
                    .partition(|child| child.has_name("caption"));
                steps.extend(rows.into_iter().map(Step::Enter));
                steps.push(Step::StartTable);
                steps.extend(captions.into_iter().map(Step::Enter));
                return Ok(());
            }
            name => self.start_element(name, node, steps),
        }
        steps.extend(node.children_it(true).map(Step::Enter));
        Ok(())
    }

    /// Start an element that has a layout, or nothing for any other one.
    fn start_element(&mut self, name: &str, node: &NodeRef<'_>, steps: &mut Vec<Step<'_>>) {
        let parent = self.frames.last().map_or("", |frame| frame.name);
        match name {
            "blockquote" => self.start_frame("blockquote", None, 2, steps),
            "dd" => self.start_frame("dd", None, 2, steps),
            "dt" => {
                self.open_mark(Mark::Emphasis, steps);
                self.start_block(steps);
            }
            "ul" | "menu" | "dir" => {
                self.start_list(steps);
                self.open_frame("ul", None, 2);
            }
            "ol" => {
                let items = node.children_it(false).filter(|child| child.has_name("li"));
                let first = number(node, "start").unwrap_or(1);
                let last = first.saturating_add(items.count()).saturating_sub(1);
                self.start_list(steps);
                let prefix = format!("{last}. ").len();
                self.open_frame("ol", Some(("start", first)), prefix);
            }
            "li" if LISTS.contains(&parent) => self.start_frame("li", None, 0, steps),
            "tr" if parent == "tbody" => self.start_frame("tr", None, 0, steps),
            "td" | "th" if parent == "tr" => {
                let span = span(node, "colspan");
                self.start_frame("td", Some(("colspan", span)), 0, steps);
                // An empty cell still takes its place in the row.
                self.element();
            }
            _ => {
                if let Some(level) = HEADINGS.iter().position(|heading| *heading == name) {
                    self.start_frame(HEADINGS[level], None, level + 2, steps);
                } else if PARAGRAPHS.contains(&name) {
                    self.start_frame("p", None, 0, steps);
                } else if BLOCKS.contains(&name) {
                    self.start_block(steps);
                }
            }
        }
    }

    /// Add the text of a node to the current text.
    fn push_text(&mut self, text: &str) {
        if self.inline.in_code || self.line_breaks == LineBreaks::EndLines {
            self.inline.push(text);
        } else {
            self.inline.push(&text.replace('\n', " "));
        }
    }

    /// Add the alternative text of an image, if it has one.
    fn push_image(&mut self, alternative: &str) {
        if alternative.contains(inline::shows) {
            let words: Vec<&str> = alternative.split_whitespace().collect();
            self.inline.push(&format!("[image: {}]", words.join(" ")));
        }
    }

    /// Start an element that puts a mark around its text.
    fn open_mark(&mut self, mark: Mark, steps: &mut Vec<Step<'_>>) {
        if self.inline.open(mark) {
            steps.push(Step::EndMark);
        }
    }

    /// Start an element on lines of its own.
    fn start_block(&mut self, steps: &mut Vec<Step<'_>>) {
        self.end_block();
        steps.push(Step::EndBlock);
    }

    /// Start an element that has a frame of its own.
    fn start_frame(
        &mut self,
        name: &'static str,
        attribute: Option<(&'static str, usize)>,
        prefix: usize,
        steps: &mut Vec<Step<'_>>,
    ) {
        self.end_block();
        steps.push(Step::EndFrames(self.frames.len()));
        self.open_frame(name, attribute, prefix);
    }

    /// Start a list. `html2text` puts no empty line before one, which is right
    /// for a list inside another one only.
    fn start_list(&mut self, steps: &mut Vec<Step<'_>>) {
        self.end_block();
        steps.push(Step::EndFrames(self.frames.len()));
        if !self.frames.iter().any(|frame| LISTS.contains(&frame.name)) {
            self.open_frame("p", None, 0);
        }
    }

    /// How many columns the current text has.
    fn columns(&self) -> Option<usize> {
        self.frames.last().and_then(|frame| frame.columns)
    }

    /// Add a frame, whose lines start with a prefix of `prefix` columns.
    fn open_frame(
        &mut self,
        name: &'static str,
        attribute: Option<(&'static str, usize)>,
        prefix: usize,
    ) {
        let columns = self.columns().map(|around| match prefix {
            0 => around,
            _ => around.saturating_sub(prefix).max(MIN_COLUMNS),
        });
        self.frames.push(Frame {
            name,
            attribute,
            columns,
            element: None,
        });
    }

    /// End the current text, and add it to the outline. In code, this only ends
    /// the line.
    fn end_block(&mut self) {
        if self.inline.in_code {
            self.inline.end_line();
            return;
        }
        let Some(text) = self.inline.take() else {
            return;
        };
        let columns = self.columns();
        let text = text.trim_start_matches(|character| !inline::shows(character));
        let lines = text.split('\n').map(wrapping::mark_breaks);
        let lines = match columns {
            Some(columns) => lines
                .map(|line| self.kept.keep_wide(&line, columns))
                .collect(),
            None => lines
                .inspect(|line| {
                    self.widest_word = self.widest_word.max(wrapping::widest_piece(line));
                })
                .collect(),
        };
        self.add_lines(lines);
    }

    /// Start a table with columns. It is a tree of its own.
    fn start_table(&mut self) {
        self.widest_word = 0;
        self.frames.push(Frame {
            name: "table",
            attribute: None,
            columns: None,
            element: Some(new_element("table", None)),
        });
        self.open_frame("tbody", None, 0);
    }

    /// Draw the current table, and add its lines to the outline.
    ///
    /// Each table is laid out alone, because `html2text` has only one smallest
    /// width for all the columns it draws. One long word would take the columns
    /// away from the other tables.
    fn end_table(&mut self) -> Result<(), MetroError> {
        self.end_block();
        self.frames.pop();
        let table = self.frames.pop().and_then(|frame| frame.element);
        // A table without any text has nothing but borders.
        if let Some(table) = table
            && self.widest_word > 0
        {
            let tree = RcDom::default();
            tree.append(&tree.document, NodeOrText::AppendNode(table));
            let columns = self.columns().unwrap_or(self.widest_word);
            let width = columns.max(self.widest_word);
            let drawn = layout::lay_out(&tree, width, self.widest_word)?;
            let drawn = drawn.trim_end();
            self.tables_text = self.tables_text.saturating_add(drawn.len());
            let lines = self.kept.keep_lines(drawn);
            self.add_lines(lines);
        }
        Ok(())
    }

    /// End the current text, and go back to `depth` frames.
    fn end_frames(&mut self, depth: usize) {
        self.end_block();
        // As in a browser, an empty item has a number, and the next ones count
        // it. The space is not one of those that `html2text` drops.
        if let [.., list, item] = self.frames.as_slice()
            && (list.name, item.name) == ("ol", "li")
            && item.element.is_none()
        {
            self.add_lines(vec!["\u{a0}".to_string()]);
        }
        self.frames.truncate(depth);
    }

    /// End a block of code, and add its lines to the outline.
    fn end_code(&mut self) {
        self.inline.in_code = false;
        if let Some(code) = self.inline.take() {
            // The empty lines before the code go, but not the indentation of its
            // first line.
            let blank = code.len() - code.trim_start().len();
            let start = code[..blank].rfind('\n').map_or(0, |end| end + 1);
            let lines = self.kept.keep_lines(&code[start..]);
            self.add_lines(lines);
        }
    }

    /// Add a text to the outline, in the current frame.
    fn add_lines(&mut self, lines: Vec<String>) {
        let parent = self.element();
        let block = self.add_element(&parent, "div", None);
        for (index, line) in lines.into_iter().enumerate() {
            if index > 0 {
                self.add_element(&block, "br", None);
            }
            self.tree
                .append(&block, NodeOrText::AppendText(line.into()));
        }
    }

    /// The element of the current frame, added to the tree if it is not there
    /// yet, with those around it.
    fn element(&mut self) -> Handle {
        let known = |frame: &Frame| frame.element.is_some();
        let innermost = self.frames.iter().rposition(known).unwrap_or(0);
        let mut parent = Rc::clone(&self.tree.document);
        for index in innermost..self.frames.len() {
            let frame = &self.frames[index];
            let next = self.frames.get(index + 1).map_or("", |frame| frame.name);
            let element = match &frame.element {
                Some(element) => Rc::clone(element),
                // One empty line is enough before what starts with it.
                None if frame.name == "p" && has_empty_line(next) => continue,
                None => self.add_element(&parent, frame.name, frame.attribute),
            };
            self.frames[index].element = Some(Rc::clone(&element));
            parent = element;
        }
        parent
    }

    /// Add an element to `parent`.
    ///
    /// A list only holds items. Many pages put a list directly inside another
    /// one: it goes to the item before it, as its author meant.
    fn add_element(
        &self,
        parent: &Handle,
        name: &'static str,
        attribute: Option<(&'static str, usize)>,
    ) -> Handle {
        let element = new_element(name, attribute);
        let item = (name != "li" && LISTS.iter().any(|list| is_named(parent, list))).then(|| {
            let last = parent.children.borrow().last().map(Rc::clone);
            last.unwrap_or_else(|| self.add_element(parent, "li", None))
        });
        self.tree.append(
            item.as_ref().unwrap_or(parent),
            NodeOrText::AppendNode(Rc::clone(&element)),
        );
        element
    }

    /// Whether a table is simple enough to keep its columns.
    ///
    /// It has several columns, not too many cells, and neither a very long text
    /// nor a block of code nor another table. None of its cells spans several
    /// rows, and none of its words is wider than the line. The tables before it
    /// did not take more than [`MAX_TABLES_TEXT`].
    fn fits_in_columns(&self, table: &NodeRef<'_>) -> bool {
        let Some(width) = self.columns() else {
            return false;
        };
        if self.tables_text > MAX_TABLES_TEXT {
            return false;
        }
        let (mut rows, mut columns) = (0_usize, 0_usize);
        let (mut row_columns, mut cell_chars) = (0_usize, 0_usize);
        for node in table.descendants_it() {
            if node.is_text() {
                let text = wrapping::mark_breaks(&node.text());
                cell_chars += text.chars().count();
                if cell_chars > MAX_CELL_CHARS || wrapping::widest_piece(&text) > width {
                    return false;
                }
            } else if document::has_any_name(&node, &["table", "pre"]) {
                return false;
            } else if node.has_name("tr") {
                rows += 1;
                row_columns = 0;
            } else if document::has_any_name(&node, &["td", "th"]) {
                cell_chars = 0;
                row_columns = row_columns.saturating_add(span(&node, "colspan"));
                columns = columns.max(row_columns);
                if span(&node, "rowspan") > 1 {
                    return false;
                }
            }
        }
        columns > 1 && rows.saturating_mul(columns) <= MAX_CELLS
    }
}

/// Create an element of the outline.
fn new_element(name: &str, attribute: Option<(&'static str, usize)>) -> Handle {
    let attributes = attribute.map(|(name, value)| Attribute {
        name: QualName::new(None, ns!(), LocalName::from(name)),
        value: value.to_string().into(),
    });
    RcDom::default().create_element(
        QualName::new(None, ns!(html), LocalName::from(name)),
        attributes.into_iter().collect(),
        ElementFlags::default(),
    )
}

/// Return `true` when `element` is called `name`.
fn is_named(element: &Handle, name: &str) -> bool {
    matches!(&element.data, Element { name: found, .. } if *found.local == *name)
}

/// Return `true` when `html2text` puts an empty line before this element of the
/// outline.
fn has_empty_line(name: &str) -> bool {
    matches!(name, "p" | "blockquote") || HEADINGS.contains(&name)
}

/// The value of an attribute, if it is a number.
fn number(node: &NodeRef<'_>, attribute: &str) -> Option<usize> {
    let number: u32 = node.attr(attribute)?.trim().parse().ok()?;
    usize::try_from(number).ok()
}

/// How many columns or rows a cell takes, according to this attribute.
fn span(node: &NodeRef<'_>, attribute: &str) -> usize {
    number(node, attribute).unwrap_or(1).max(1)
}

/// Return `true` for a text made of digits.
fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The digits of a number as superscripts.
fn superscript(number: &str) -> String {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    let digits = number.chars().filter_map(|digit| digit.to_digit(10));
    digits.map(|digit| DIGITS[digit as usize]).collect()
}
