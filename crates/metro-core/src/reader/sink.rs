//! Where the parser puts the elements it finds, with a count of their
//! attributes.
//!
//! The parser copies a formatting element left open, such as `<b>`, into each
//! paragraph that follows, with all its attributes. A tag of a few kilobytes
//! can therefore give gigabytes of attributes. The copies share the text of
//! their values, so this does not show during the parse: the text is only
//! repeated when the document is written as HTML.
//!
//! [`CountingSink`] sees each element at its creation, a copy or not, which is
//! the one place where the attributes can be counted as they come. It builds
//! the [`Document`] with the sink that `dom_query` provides, and stops keeping
//! the attributes beyond the limits. What the parser does between two checks of
//! its caller thus never matters.

use std::{
    borrow::Cow,
    cell::{Cell, Ref},
};

use dom_query::{Document, NodeId};
use html5ever::{
    Attribute, QualName,
    interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink},
    tendril::StrTendril,
};

/// How many attributes a document has, and how much text they hold.
///
/// Those of the copies made by the parser count like the others.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Attributes {
    /// Number of attributes.
    pub(super) count: usize,
    /// Bytes of their names and of their values.
    pub(super) bytes: usize,
    /// Number of attributes of the element that has the most.
    pub(super) largest: usize,
}

/// Builds a [`Document`] that holds a limited amount of attributes.
pub(super) struct CountingSink {
    document: Document,
    limit: Attributes,
    seen: Cell<Attributes>,
}

impl CountingSink {
    /// An empty document that keeps no attributes beyond `limit`.
    pub(super) fn new(limit: Attributes) -> Self {
        Self {
            document: Document::default(),
            limit,
            seen: Cell::default(),
        }
    }

    /// The document as it is now. It lacks some attributes when
    /// [`CountingSink::attributes`] is beyond the limit.
    pub(super) const fn document(&self) -> &Document {
        &self.document
    }

    /// The attributes given by the parser so far, those not kept included.
    pub(super) const fn attributes(&self) -> Attributes {
        self.seen.get()
    }

    /// The finished document.
    pub(super) fn into_document(self) -> Document {
        self.document
    }

    /// Count the `attributes` of a tag, and give them back unless they go beyond
    /// a limit.
    fn admit(&self, attributes: Vec<Attribute>) -> Vec<Attribute> {
        let mut seen = self.seen.get();
        seen.count += attributes.len();
        seen.bytes += attributes
            .iter()
            .map(|attribute| attribute.name.local.len() + attribute.value.len())
            .sum::<usize>();
        seen.largest = seen.largest.max(attributes.len());
        self.seen.set(seen);
        if seen.count > self.limit.count
            || seen.bytes > self.limit.bytes
            || seen.largest > self.limit.largest
        {
            Vec::new()
        } else {
            attributes
        }
    }
}

/// Everything goes to the sink of [`Document`], except the attributes, which are
/// counted, and the syntax errors.
impl TreeSink for CountingSink {
    type Handle = NodeId;
    type Output = Self;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Self {
        self
    }

    /// Nobody reads the syntax errors, and there can be one per character.
    fn parse_error(&self, _message: Cow<'static, str>) {}

    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        flags: ElementFlags,
    ) -> NodeId {
        self.document
            .create_element(name, self.admit(attributes), flags)
    }

    /// Called for each `<html>` or `<body>` tag after the first one, whose
    /// attributes go to the same element. Many small tags can make it large, so
    /// the attributes of the element are counted too, not only those of the tag.
    fn add_attrs_if_missing(&self, element: &NodeId, attributes: Vec<Attribute>) {
        self.document
            .add_attrs_if_missing(element, self.admit(attributes));
        let total = self.document.tree.query_node_or(element, 0, |node| {
            node.as_element().map_or(0, |element| element.attrs.len())
        });
        let mut seen = self.seen.get();
        seen.largest = seen.largest.max(total);
        self.seen.set(seen);
    }

    fn get_document(&self) -> NodeId {
        self.document.get_document()
    }

    fn elem_name<'a>(&'a self, element: &'a NodeId) -> Ref<'a, QualName> {
        self.document.elem_name(element)
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.document.create_comment(text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.document.create_pi(target, data)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        self.document.append(parent, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        previous: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        self.document
            .append_based_on_parent_node(element, previous, child);
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        self.document
            .append_doctype_to_document(name, public_id, system_id);
    }

    fn get_template_contents(&self, template: &NodeId) -> NodeId {
        self.document.get_template_contents(template)
    }

    fn same_node(&self, one: &NodeId, other: &NodeId) -> bool {
        self.document.same_node(one, other)
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.document.set_quirks_mode(mode);
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        self.document.append_before_sibling(sibling, child);
    }

    fn remove_from_parent(&self, node: &NodeId) {
        self.document.remove_from_parent(node);
    }

    fn reparent_children(&self, node: &NodeId, parent: &NodeId) {
        self.document.reparent_children(node, parent);
    }

    fn is_mathml_annotation_xml_integration_point(&self, element: &NodeId) -> bool {
        self.document
            .is_mathml_annotation_xml_integration_point(element)
    }
}

#[cfg(test)]
mod tests {
    use html5ever::{LocalName, ns};

    use super::*;

    /// An attribute called `name` that holds `value`.
    fn attribute(name: &str, value: &str) -> Attribute {
        Attribute {
            name: QualName::new(None, ns!(), LocalName::from(name)),
            value: StrTendril::from(value),
        }
    }

    /// Add a `<b>` with these `attributes`, and return how many it holds.
    fn add_element(sink: &CountingSink, attributes: Vec<Attribute>) -> usize {
        let name = QualName::new(None, ns!(html), LocalName::from("b"));
        let element = sink.create_element(name, attributes, ElementFlags::default());
        attributes_of(sink, element)
    }

    /// How many attributes `element` holds.
    fn attributes_of(sink: &CountingSink, element: NodeId) -> usize {
        sink.document()
            .tree
            .get(&element)
            .map_or(0, |node| node.attrs().len())
    }

    /// The parser can make thousands of copies before its caller checks the
    /// limits, so those beyond them must take no room.
    #[test]
    fn test_attributes_beyond_the_count_are_dropped_and_counted() {
        let sink = CountingSink::new(Attributes {
            count: 3,
            bytes: 100,
            largest: 10,
        });
        let two = || vec![attribute("a", "1"), attribute("b", "2")];

        assert_eq!(add_element(&sink, two()), 2);
        assert_eq!(add_element(&sink, vec![attribute("a", "1")]), 1);
        assert_eq!(add_element(&sink, two()), 0);
        assert_eq!(
            sink.attributes(),
            Attributes {
                count: 5,
                bytes: 10,
                largest: 2,
            }
        );
    }

    #[test]
    fn test_attributes_beyond_the_bytes_are_dropped_and_counted() {
        let sink = CountingSink::new(Attributes {
            count: 100,
            bytes: 10,
            largest: 10,
        });

        assert_eq!(add_element(&sink, vec![attribute("title", "12345")]), 1);
        assert_eq!(add_element(&sink, vec![attribute("a", "")]), 0);
        assert_eq!(
            sink.attributes(),
            Attributes {
                count: 2,
                bytes: 11,
                largest: 1,
            }
        );
    }

    /// A second `<body>` tag adds its attributes to the first one.
    #[test]
    fn test_attributes_added_later_are_limited() {
        let sink = CountingSink::new(Attributes {
            count: 2,
            bytes: 100,
            largest: 10,
        });
        let name = QualName::new(None, ns!(html), LocalName::from("body"));
        let body = sink.create_element(name, vec![attribute("a", "")], ElementFlags::default());

        sink.add_attrs_if_missing(&body, vec![attribute("b", "")]);
        assert_eq!(attributes_of(&sink, body), 2);
        sink.add_attrs_if_missing(&body, vec![attribute("c", "")]);
        assert_eq!(attributes_of(&sink, body), 2);
        assert_eq!(sink.attributes().count, 3);
    }

    #[test]
    fn test_attributes_beyond_those_of_one_element_are_dropped() {
        let sink = CountingSink::new(Attributes {
            count: 100,
            bytes: 100,
            largest: 2,
        });
        let attributes = |names: [&str; 3], count| {
            names[..count]
                .iter()
                .map(|name| attribute(name, ""))
                .collect()
        };

        assert_eq!(add_element(&sink, attributes(["a", "b", "c"], 2)), 2);
        assert_eq!(sink.attributes().largest, 2);
        assert_eq!(add_element(&sink, attributes(["a", "b", "c"], 3)), 0);
        assert_eq!(sink.attributes().largest, 3);
    }

    /// An attribute that the element already has is not added again.
    #[test]
    fn test_attributes_added_later_count_for_their_element() {
        let sink = CountingSink::new(Attributes {
            count: 100,
            bytes: 100,
            largest: 2,
        });
        let name = QualName::new(None, ns!(html), LocalName::from("body"));
        let body = sink.create_element(name, vec![attribute("a", "")], ElementFlags::default());

        for (added, largest) in [("a", 1), ("b", 2), ("b", 2), ("c", 3)] {
            sink.add_attrs_if_missing(&body, vec![attribute(added, "")]);
            assert_eq!(sink.attributes().largest, largest, "{added}");
        }
    }
}
