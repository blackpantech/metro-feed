//! What the parser and the writer both need to know of XML 1.0 and OPML.

/// Name of the root element. XML names are case-sensitive.
pub(super) const ROOT_ELEMENT: &str = "opml";

/// Whether `text` is a name as XML 1.0 defines it (productions 4 to 5a).
pub(super) fn is_xml_name(text: &str) -> bool {
    let can_start = |character| {
        matches!(character,
            ':' | '_' | 'A'..='Z' | 'a'..='z'
            | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
    };
    let can_follow = |character| {
        matches!(character,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
    };
    let mut characters = text.chars();
    characters.next().is_some_and(can_start)
        && characters.all(|character| can_start(character) || can_follow(character))
}

/// Whether XML 1.0 allows a character in a document.
pub(super) fn is_xml_character(character: char) -> bool {
    !matches!(character,
        '\0'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}
