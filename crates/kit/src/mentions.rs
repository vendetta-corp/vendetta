//! Naming an agent or task with @ in a message: the message keeps the
//! readable `@Name`, and the server adds a references block for each one the
//! text still names.

/// The @ word being typed at the end of the text: after a space or at the
/// start, up to the end, with no space in it yet.
pub fn typing(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    if text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let term = &text[at + 1..];
    (term.chars().count() <= 40 && !term.contains(char::is_whitespace)).then_some(term)
}

/// The text with the @ word being typed replaced by this name.
pub fn inserted(name: &str, text: &str) -> String {
    match typing(text).and(text.rfind('@')) {
        Some(at) => format!("{}@{name} ", &text[..at]),
        None => format!("{text}@{name} "),
    }
}

/// Whether the name or one of its details has the term, ignoring case.
pub fn matches(fields: &[&str], term: &str) -> bool {
    let term = term.to_lowercase();
    term.is_empty()
        || fields
            .iter()
            .any(|field| field.to_lowercase().contains(&term))
}

/// The indexes of the mentions a sent message names, each kind and ID once,
/// for the server's references block.
pub fn references(text: &str, mentions: &[(&str, &str, &str)]) -> Vec<usize> {
    let mut named: Vec<usize> = Vec::new();
    for (index, (kind, id, name)) in mentions.iter().enumerate() {
        let seen = named
            .iter()
            .any(|&other| (mentions[other].0, mentions[other].1) == (*kind, *id));
        if !seen && text.contains(&format!("@{name}")) {
            named.push(index);
        }
    }
    named
}
