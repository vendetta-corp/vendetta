//! The web client's bindings (`web/src/kit/rust.ts` loads them). Structured
//! results go out as JSON text, written by hand so the WebAssembly carries no
//! JSON library; offsets into text count UTF-16 units, as JavaScript strings do.
use crate::{commands, fold, markdown, mentions};
use std::fmt::Write;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = kitVersion)]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

#[wasm_bindgen]
pub fn speakable(markdown: &str) -> String {
    crate::speakable::speakable(markdown)
}

/// `markdown::Block`s as JSON.
#[wasm_bindgen(js_name = markdownBlocks)]
pub fn markdown_blocks(text: &str) -> String {
    markdown::blocks_json(text)
}

#[wasm_bindgen(js_name = foldText)]
pub fn fold_text(text: &str) -> String {
    fold::fold(text)
}

#[wasm_bindgen(js_name = mentionTyping)]
pub fn mention_typing(text: &str) -> Option<String> {
    mentions::typing(text).map(str::to_owned)
}

#[wasm_bindgen(js_name = mentionInserted)]
pub fn mention_inserted(name: &str, text: &str) -> String {
    mentions::inserted(name, text)
}

#[wasm_bindgen(js_name = mentionMatches)]
pub fn mention_matches(fields: Vec<String>, term: &str) -> bool {
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    mentions::matches(&fields, term)
}

/// The indexes of the mentions the text names; `kinds`, `ids`, and `names` run in parallel.
#[wasm_bindgen(js_name = mentionReferences)]
pub fn mention_references(
    text: &str,
    kinds: Vec<String>,
    ids: Vec<String>,
    names: Vec<String>,
) -> Vec<u32> {
    let list: Vec<(&str, &str, &str)> = kinds
        .iter()
        .zip(&ids)
        .zip(&names)
        .map(|((kind, id), name)| (kind.as_str(), id.as_str(), name.as_str()))
        .collect();
    mentions::references(text, &list)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

#[wasm_bindgen(js_name = slashTyping)]
pub fn slash_typing(text: &str) -> Option<String> {
    commands::typing(text).map(str::to_owned)
}

#[wasm_bindgen(js_name = slashSourceLabel)]
pub fn slash_source_label(source: &str) -> Option<String> {
    commands::source_label(source).map(str::to_owned)
}

fn utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

/// The matching commands as JSON `[{index, rank, span?}]`, best first; `span`
/// is the part of the name to set apart, `[start, end)`.
#[wasm_bindgen(js_name = slashMatching)]
pub fn slash_matching(query: &str, names: Vec<String>, descriptions: Vec<String>) -> String {
    let list: Vec<(&str, &str)> = names
        .iter()
        .zip(&descriptions)
        .map(|(name, description)| (name.as_str(), description.as_str()))
        .collect();
    let mut out = String::from("[");
    for (at, (index, rank)) in commands::matching(query, &list).into_iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"index\":{index},\"rank\":{rank}");
        let name = list[index].0;
        if let Some(range) = commands::matched(name, query) {
            let (start, end) = (utf16(name, range.start), utf16(name, range.end));
            let _ = write!(out, ",\"span\":[{start},{end}]");
        }
        out.push('}');
    }
    out.push(']');
    out
}
