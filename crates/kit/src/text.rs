//! Character classes the ported Swift code relies on.

/// `CharacterSet.whitespaces`: tab and the Unicode space separators, never a line break.
pub(crate) fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// `trimmingCharacters(in: .whitespaces)`.
pub(crate) fn trim_spaces(text: &str) -> &str {
    text.trim_matches(is_space)
}
