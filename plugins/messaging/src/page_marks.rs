//! The owner's marks on lines of plugin pages (docs/app-protocol.md, "Page
//! marks"): checked against the page as the worker holds it, the block the
//! agent's prompt carries, worded from each node's `mark` alone, and reading
//! that block back from a transcript, so a history copy shows the same marks.
use anyhow::{Context, Result, bail, ensure};
use muxscope_kit::ui::Page;
use serde_json::Value;
use std::{collections::HashMap, fmt::Write as _};

use crate::app_wire::{PageMark, PageMarkShown};

pub(crate) const MAX_MARKS: usize = 20;
pub(crate) const MAX_NOTE: usize = 1000;
/// The most lines past `line` one mark spans.
const MAX_SPAN: u32 = 50;
/// What the block begins with, after the owner's text and a blank line.
pub(crate) const START: &str = "Muxscope page marks: ";
/// The most of one line the agent is shown.
const MAX_LINE: usize = 300;
const MAX_ITEM: usize = 200;
const MAX_BLOCK: usize = 64 * 1024;

/// Checked page marks: what the owner's message shows and the agent's block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resolved {
    pub shown: Vec<PageMarkShown>,
    pub block: String,
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// A line of a node's `lines`: a text, or `[tag, text]`.
fn line_text(line: &Value) -> String {
    let (tag, text) = match line {
        Value::String(text) => ("", text.as_str()),
        Value::Array(parts) => (
            parts.first().and_then(Value::as_str).unwrap_or_default(),
            parts.get(1).and_then(Value::as_str).unwrap_or_default(),
        ),
        _ => ("", ""),
    };
    let text: String = single_line(text).chars().take(MAX_LINE).collect();
    let tag: String = single_line(tag).chars().take(4).collect();
    format!("{tag:<1} {text}").trim_end().to_owned()
}

fn label(mark: &Value, index: u32) -> String {
    mark["labels"]
        .get(index as usize)
        .and_then(Value::as_str)
        .map(|label| single_line(label).chars().take(40).collect())
        .unwrap_or_else(|| format!("line {}", index + 1))
}

/// Checks each mark against its page, read by `read`, and words the block.
pub(crate) fn resolve(
    marks: &[PageMark],
    mut read: impl FnMut(&str, &str) -> Result<Page>,
) -> Result<Resolved> {
    ensure!(
        (1..=MAX_MARKS).contains(&marks.len()),
        "Send 1 to {MAX_MARKS} page marks"
    );
    let mut pages: HashMap<(String, String), Page> = HashMap::new();
    let mut shown = Vec::new();
    let mut body = String::new();
    for (index, mark) in marks.iter().enumerate() {
        ensure!(
            mark.number as usize == index + 1,
            "Page marks are numbered 1 to N in order"
        );
        let note = mark.note.trim();
        ensure!(
            !note.is_empty() && note.chars().count() <= MAX_NOTE,
            "A page mark's note is 1 to {MAX_NOTE} characters"
        );
        ensure!(
            !note.chars().any(|ch| ch.is_control() && ch != '\n'),
            "A page mark's note has a control character"
        );
        let id = (mark.plugin.clone(), mark.page.clone());
        if !pages.contains_key(&id) {
            let page = read(&mark.plugin, &mark.page)
                .context("That page is gone; open it and mark it again")?;
            pages.insert(id.clone(), page);
        }
        let page = &pages[&id];
        let node = page
            .nodes
            .get(&mark.node)
            .context("The page changed; mark it again")?;
        let spec = node
            .get("mark")
            .filter(|spec| spec.is_object())
            .context("That part of the page takes no marks")?;
        let item = spec["item"]
            .as_str()
            .map(|item| single_line(item).chars().take(MAX_ITEM).collect::<String>())
            .filter(|item| !item.trim().is_empty())
            .context("That part of the page takes no marks")?;
        let mut lines = Vec::new();
        let place = match mark.line {
            None => {
                ensure!(mark.end_line.is_none(), "A page mark's end needs its line");
                None
            }
            Some(line) => {
                let end = mark.end_line.unwrap_or(line);
                ensure!(
                    end >= line && end - line <= MAX_SPAN,
                    "A page mark spans at most {MAX_SPAN} lines past its first"
                );
                let all = node["lines"]
                    .as_array()
                    .context("The page changed; mark it again")?;
                ensure!(
                    (end as usize) < all.len(),
                    "The page changed; mark it again"
                );
                lines.extend(all[line as usize..=end as usize].iter().map(line_text));
                Some((line, end))
            }
        };
        let place_words = place.map(|(line, end)| {
            if end == line {
                label(spec, line)
            } else {
                format!("{} to {}", label(spec, line), label(spec, end))
            }
        });
        let _ = write!(body, "\n\nMark {} on {}", mark.number, json(&item));
        if let Some(words) = &place_words {
            let _ = write!(body, ", {words}");
        }
        let _ = write!(
            body,
            "\n- Page: {} {} {}",
            single_line(&mark.plugin),
            single_line(&mark.page),
            json(&mark.node)
        );
        if let Some((line, end)) = place {
            let _ = write!(body, " lines {line}-{end}\n- Lines:");
            for text in &lines {
                let _ = write!(body, "\n  {text}");
            }
        }
        let _ = write!(body, "\n- Note: {}", json(note));
        shown.push(PageMarkShown {
            number: mark.number,
            plugin: mark.plugin.clone(),
            page: mark.page.clone(),
            item,
            r#where: place_words,
            note: note.to_owned(),
        });
    }
    let count = marks.len();
    let block = format!(
        "{START}the owner marked {count} {} on pages. Act on each numbered note.{body}",
        if count == 1 { "place" } else { "places" }
    );
    ensure!(
        block.len() <= MAX_BLOCK,
        "Those marks cover too many lines; send fewer"
    );
    Ok(Resolved { shown, block })
}

/// The owner's text and the block, as the agent's prompt carries them.
pub(crate) fn prompt(text: Option<&str>, block: &str) -> String {
    match text.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => format!("{text}\n\n{block}"),
        None => block.to_owned(),
    }
}

/// The content key of an owner message with page marks, over its block.
pub(crate) fn key(block: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("owner\npage marks\n{block}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}{hex}", crate::app_wire::MEDIA_KEY)
}

/// A prompt read back: the owner's text before the block, the marks, and
/// the block.
pub(crate) struct Read<'a> {
    pub before: &'a str,
    pub shown: Vec<PageMarkShown>,
    pub block: &'a str,
}

/// A JSON string at the start of `text`, and what follows it.
fn json_string(text: &str) -> Option<(String, &str)> {
    if !text.starts_with('"') {
        return None;
    }
    let mut strings = serde_json::Deserializer::from_str(text).into_iter::<String>();
    let value = strings.next()?.ok()?;
    Some((value, &text[strings.byte_offset()..]))
}

/// A prompt's page marks, or `None` when it has no block that reads back
/// whole.
pub(crate) fn parse(prompt: &str) -> Option<Read<'_>> {
    let start = if prompt.starts_with(START) {
        0
    } else {
        prompt.rfind(&format!("\n\n{START}"))? + 2
    };
    let block = &prompt[start..];
    let before = prompt[..start].trim_end();
    let mut shown = Vec::new();
    for section in block.split("\n\nMark ").skip(1) {
        shown.push(parse_mark(section)?);
    }
    (!shown.is_empty()).then_some(Read {
        before,
        shown,
        block,
    })
}

fn parse_mark(section: &str) -> Option<PageMarkShown> {
    let (head, rest) = section.split_once('\n')?;
    let (number, head) = head.split_once(" on ")?;
    let number: u32 = number.parse().ok()?;
    let (item, after) = json_string(head)?;
    let place = after
        .strip_prefix(", ")
        .map(str::to_owned)
        .filter(|words| !words.is_empty());
    let mut plugin = None;
    let mut note = None;
    for line in rest.lines() {
        if let Some(page) = line.strip_prefix("- Page: ") {
            let mut words = page.splitn(3, ' ');
            plugin = Some((words.next()?.to_owned(), words.next()?.to_owned()));
        } else if let Some(text) = line.strip_prefix("- Note: ") {
            note = Some(json_string(text)?.0);
        }
    }
    let (plugin, page) = plugin?;
    Some(PageMarkShown {
        number,
        plugin,
        page,
        item,
        r#where: place,
        note: note?,
    })
}

/// The marks a `send` carries, as sent.
pub(crate) fn from_send(value: &Value) -> Result<Vec<PageMark>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(marks) if marks.len() <= MAX_MARKS => {
            serde_json::from_value(value.clone()).context("Invalid page marks")
        }
        _ => bail!("Send 1 to {MAX_MARKS} page marks"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page() -> Page {
        serde_json::from_value(json!({"rev": 3, "title": "Login retry", "root": "top", "nodes": {
            "top": {"kind": "stack", "children": ["f:2"]},
            "f:2": {"kind": "diff_file", "path": "src/auth.rs", "children": ["h:2:0"],
                "mark": {"item": "change c-7f3a r3 · src/auth.rs"}},
            "h:2:0": {"kind": "diff_hunk", "old_start": 40, "new_start": 40,
                "lines": [[" ", "fn retry() {"], ["-", "    let n = 2;"], ["+", "    let n = 3;"], ["+", "    loop {"], [" ", "}"]],
                "mark": {"item": "change c-7f3a r3 · src/auth.rs", "labels": ["new 40", "old 41", "new 41", "new 42", "new 43"]}},
            "plain": {"kind": "text", "text": "no marks"}
        }}))
        .unwrap()
    }

    fn mark(number: u32, node: &str, line: Option<u32>, end: Option<u32>, note: &str) -> PageMark {
        PageMark {
            number,
            plugin: "diff".into(),
            page: "change-c7f3a-r3".into(),
            node: node.into(),
            line,
            end_line: end,
            note: note.into(),
        }
    }

    #[test]
    fn marks_word_their_lines_from_the_node_and_read_back() {
        let marks = [
            mark(1, "h:2:0", Some(1), Some(3), "Read this from the config"),
            mark(2, "f:2", None, None, "Split this \"file\"\nplease"),
        ];
        let mut reads = 0;
        let resolved = resolve(&marks, |plugin, id| {
            reads += 1;
            assert_eq!((plugin, id), ("diff", "change-c7f3a-r3"));
            Ok(page())
        })
        .unwrap();
        assert_eq!(reads, 1);
        assert_eq!(
            resolved.block,
            "Muxscope page marks: the owner marked 2 places on pages. Act on each numbered note.\n\n\
             Mark 1 on \"change c-7f3a r3 · src/auth.rs\", old 41 to new 42\n\
             - Page: diff change-c7f3a-r3 \"h:2:0\" lines 1-3\n\
             - Lines:\n  -     let n = 2;\n  +     let n = 3;\n  +     loop {\n\
             - Note: \"Read this from the config\"\n\n\
             Mark 2 on \"change c-7f3a r3 · src/auth.rs\"\n\
             - Page: diff change-c7f3a-r3 \"f:2\"\n\
             - Note: \"Split this \\\"file\\\"\\nplease\""
        );
        assert_eq!(
            resolved.shown[0].r#where.as_deref(),
            Some("old 41 to new 42")
        );
        assert_eq!(resolved.shown[1].r#where, None);
        let text = prompt(Some("A few things, mark 1 on \"x\""), &resolved.block);
        let read = parse(&text).unwrap();
        assert_eq!(read.before, "A few things, mark 1 on \"x\"");
        assert_eq!(read.shown, resolved.shown);
        assert_eq!(read.block, resolved.block);
        let alone = parse(&resolved.block).unwrap();
        assert_eq!(alone.before, "");
        assert!(parse("Just text").is_none());
    }

    #[test]
    fn marks_off_the_page_or_out_of_bounds_are_refused() {
        let check = |marks: &[PageMark]| resolve(marks, |_, _| Ok(page())).unwrap_err().to_string();
        assert!(check(&[mark(1, "gone", None, None, "x")]).contains("changed"));
        assert!(check(&[mark(1, "plain", None, None, "x")]).contains("no marks"));
        assert!(check(&[mark(1, "h:2:0", Some(4), Some(5), "x")]).contains("changed"));
        assert!(check(&[mark(1, "h:2:0", Some(3), Some(1), "x")]).contains("at most"));
        assert!(check(&[mark(1, "h:2:0", None, None, "  ")]).contains("1 to"));
        assert!(check(&[mark(2, "f:2", None, None, "x")]).contains("numbered"));
        assert!(check(&[mark(1, "f:2", None, Some(2), "x")]).contains("end"));
        assert!(check(&[]).contains("1 to 20"));
        let gone = resolve(&[mark(1, "f:2", None, None, "x")], |_, _| {
            bail!("ui_page_unknown")
        });
        assert!(gone.unwrap_err().to_string().contains("gone"));
    }
}
