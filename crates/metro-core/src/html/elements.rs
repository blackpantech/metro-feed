//! Walk through the elements of a page.

use scraper::{ElementRef, Html, node::Element};

/// Every element of `page`, in document order.
///
/// Callers filter by [`Element::name`]. This needs no CSS selector, whose
/// parsing returns an error that a constant selector can never cause.
pub(crate) fn elements(page: &Html) -> impl Iterator<Item = &Element> {
    page.tree
        .root()
        .descendants()
        .filter_map(ElementRef::wrap)
        .map(|element| element.value())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_elements_are_in_document_order() {
        let page = Html::parse_document(
            "<!DOCTYPE html><html><head><title>t</title><!-- c --></head>\
             <body><div><p>text</p></div><LINK></body></html>",
        );
        let names: Vec<&str> = elements(&page).map(Element::name).collect();
        assert_eq!(names, ["html", "head", "title", "body", "div", "p", "link"]);
    }
}
