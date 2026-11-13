//! JSON text written by hand, so the WebAssembly carries no JSON library.
use crate::markdown::{Block, BlockItem};
use std::fmt::Write;

/// A JSON string.
pub(crate) fn string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn strings(out: &mut String, items: &[String]) {
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        string(out, item);
    }
    out.push(']');
}

fn item(out: &mut String, item: &BlockItem) {
    out.push_str("{\"marker\":");
    string(out, &item.marker);
    let _ = write!(out, ",\"depth\":{},\"text\":", item.depth);
    string(out, &item.text);
    if let Some(checked) = item.checked {
        let _ = write!(out, ",\"checked\":{checked}");
    }
    out.push('}');
}

pub(crate) fn block(out: &mut String, block: &Block) {
    match block {
        Block::Heading { level, text } => {
            let _ = write!(out, "{{\"type\":\"heading\",\"level\":{level},\"text\":");
            string(out, text);
        }
        Block::Paragraph { text } => {
            out.push_str("{\"type\":\"paragraph\",\"text\":");
            string(out, text);
        }
        Block::Code { language, text } => {
            out.push_str("{\"type\":\"code\",");
            if let Some(language) = language {
                out.push_str("\"language\":");
                string(out, language);
                out.push(',');
            }
            out.push_str("\"text\":");
            string(out, text);
        }
        Block::Quote { text } => {
            out.push_str("{\"type\":\"quote\",\"text\":");
            string(out, text);
        }
        Block::List { items } => {
            out.push_str("{\"type\":\"list\",\"items\":[");
            for (index, entry) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                item(out, entry);
            }
            out.push(']');
        }
        Block::Table { header, rows } => {
            out.push_str("{\"type\":\"table\",\"header\":");
            strings(out, header);
            out.push_str(",\"rows\":[");
            for (index, row) in rows.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                strings(out, row);
            }
            out.push(']');
        }
        Block::Rule => out.push_str("{\"type\":\"rule\""),
        Block::Tool { name, detail } => {
            out.push_str("{\"type\":\"tool\",\"name\":");
            string(out, name);
            if let Some(detail) = detail {
                out.push_str(",\"detail\":");
                string(out, detail);
            }
        }
    }
    out.push('}');
}
