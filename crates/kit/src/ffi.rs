//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from
//! them). Offsets into text count UTF-8 bytes.
use crate::{commands, fold, markdown, mentions};

#[uniffi::export]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

#[uniffi::export]
pub fn speakable(markdown: String) -> String {
    crate::speakable::speakable(&markdown)
}

#[uniffi::export]
pub fn markdown_blocks(text: String) -> Vec<markdown::Block> {
    markdown::blocks(&text)
}

/// Whether the text has the query, ignoring case and diacritics.
#[uniffi::export]
pub fn fold_matches(query: String, text: String) -> bool {
    fold::Matcher::new(&query).matches(&text)
}

#[uniffi::export]
pub fn mention_typing(text: String) -> Option<String> {
    mentions::typing(&text).map(str::to_owned)
}

#[uniffi::export]
pub fn mention_inserted(name: String, text: String) -> String {
    mentions::inserted(&name, &text)
}

#[uniffi::export]
pub fn mention_matches(fields: Vec<String>, term: String) -> bool {
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    mentions::matches(&fields, &term)
}

/// A mention as the kit reads it: its kind, chat topic or task ID, and name.
#[derive(uniffi::Record)]
pub struct KitMention {
    pub kind: String,
    pub id: String,
    pub name: String,
}

/// The indexes of the mentions the text names, each kind and ID once.
#[uniffi::export]
pub fn mention_references(text: String, mentions: Vec<KitMention>) -> Vec<u32> {
    let list: Vec<(&str, &str, &str)> = mentions
        .iter()
        .map(|m| (m.kind.as_str(), m.id.as_str(), m.name.as_str()))
        .collect();
    mentions::references(&text, &list)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

#[uniffi::export]
pub fn slash_typing(text: String) -> Option<String> {
    commands::typing(&text).map(str::to_owned)
}

#[uniffi::export]
pub fn slash_source_label(source: String) -> Option<String> {
    commands::source_label(&source).map(str::to_owned)
}

/// A command as the kit matches it.
#[derive(uniffi::Record)]
pub struct KitCommand {
    pub name: String,
    pub description: String,
}

/// The indexes of the matching commands, best first.
#[uniffi::export]
pub fn slash_matching(query: String, commands: Vec<KitCommand>) -> Vec<u32> {
    let list: Vec<(&str, &str)> = commands
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()))
        .collect();
    commands::matching(&query, &list)
        .into_iter()
        .map(|(index, _)| index as u32)
        .collect()
}

/// A span of text in UTF-8 bytes, `[start, end)`.
#[derive(uniffi::Record)]
pub struct KitRange {
    pub start: u32,
    pub end: u32,
}

/// Where the query shows in the name.
#[uniffi::export]
pub fn slash_matched(name: String, query: String) -> Option<KitRange> {
    commands::matched(&name, &query).map(|range| KitRange {
        start: range.start as u32,
        end: range.end as u32,
    })
}
