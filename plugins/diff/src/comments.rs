//! The owner's comments: page marks read back from the owning agent's
//! transcript (docs/app-protocol.md, "Page marks"), anchored to the line
//! they were on, and placed on each revision as threads: in place, moved
//! with the code, or outdated when the code under them changed.

use crate::{
    diff::{self, File},
    pages::{self, Rendered, Thread},
    store::{Change, Comment, CommentState},
};
use std::collections::HashMap;

/// The plugin's name, as page marks name it.
const PLUGIN: &str = "diff";
const START: &str = "Muxscope page marks: ";

/// A mark as the owner's prompt carried it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub mark: u32,
    pub page: String,
    pub node: String,
    pub lines: Option<(u32, u32)>,
    pub note: String,
}

fn json_string(text: &str) -> Option<(String, &str)> {
    if !text.starts_with('"') {
        return None;
    }
    let mut strings = serde_json::Deserializer::from_str(text).into_iter::<String>();
    let value = strings.next()?.ok()?;
    Some((value, &text[strings.byte_offset()..]))
}

/// This plugin's marks in a prompt's page marks block.
pub fn parse(prompt: &str) -> Vec<Sent> {
    let start = if prompt.starts_with(START) {
        0
    } else {
        match prompt.rfind(&format!("\n\n{START}")) {
            Some(at) => at + 2,
            None => return Vec::new(),
        }
    };
    prompt[start..]
        .split("\n\nMark ")
        .skip(1)
        .filter_map(parse_mark)
        .collect()
}

fn parse_mark(section: &str) -> Option<Sent> {
    let (number, _) = section.split_once(" on ")?;
    let mark = number.parse().ok()?;
    let mut place = None;
    let mut note = None;
    for line in section.lines().skip(1) {
        if let Some(rest) = line.strip_prefix("- Page: ") {
            let (plugin, rest) = rest.split_once(' ')?;
            if plugin != PLUGIN {
                return None;
            }
            let (page, rest) = rest.split_once(' ')?;
            let (node, rest) = json_string(rest)?;
            let lines = rest.trim().strip_prefix("lines ").and_then(|range| {
                let (a, b) = range.split_once('-')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            });
            place = Some((page.to_owned(), node, lines));
        } else if let Some(text) = line.strip_prefix("- Note: ") {
            note = Some(json_string(text)?.0);
        }
    }
    let (page, node, lines) = place?;
    Some(Sent {
        mark,
        page,
        node,
        lines,
        note: note?,
    })
}

/// The revision and file a node key names: `f:R:I` or `h:R:I:…`.
pub fn node_place(node: &str) -> Option<(u32, usize)> {
    let mut parts = node.split(':');
    let kind = parts.next()?;
    if kind != "f" && kind != "h" {
        return None;
    }
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// The change a page id names.
pub fn page_change(page: &str) -> Option<&str> {
    let rest = page
        .strip_prefix("change-")
        .or_else(|| page.strip_prefix("file-"))?;
    Some(rest.split('-').next().unwrap_or(rest))
}

/// A sent mark as a comment: its file, and the side and number of the
/// first line it marked.
pub fn comment(
    sent: &Sent,
    message: &str,
    sent_ms: i64,
    rendered: &Rendered,
    n: u32,
    index: usize,
) -> Option<Comment> {
    let file = rendered.files.get(index)?;
    let (side, line) = match sent.lines {
        None => (None, None),
        Some((first, _)) => {
            let hunk = pages::hunk_nodes(n, index, file, "")
                .into_iter()
                .find(|(key, _)| *key == sent.node)?
                .1;
            let label = hunk["mark"]["labels"][first as usize].as_str()?.to_owned();
            let (side, number) = label.split_once(' ')?;
            (Some(side.to_owned()), Some(number.parse().ok()?))
        }
    };
    Some(Comment {
        message: message.to_owned(),
        mark: sent.mark,
        rev: n,
        path: file.path.clone(),
        side,
        line,
        state: CommentState::Open,
        sent_ms,
    })
}

/// What the transcript says of each comment: the owner's note, by message
/// and mark, and the agent's reply after each message.
#[derive(Default)]
pub struct Texts {
    pub notes: HashMap<(String, u32), String>,
    pub replies: HashMap<String, (String, i64)>,
}

/// Where `comment` sits on revision `n`, as a thread; none when it was made
/// on a later one or its file is not in this one.
pub fn thread(
    change: &Change,
    index: usize,
    comment: &Comment,
    n: u32,
    rendered: &Rendered,
    later: impl Fn(&str) -> Option<Vec<diff::Hunk>>,
    texts: &Texts,
) -> Option<Thread> {
    if comment.rev > n {
        return None;
    }
    let file_index = rendered
        .files
        .iter()
        .position(|file| file.path == comment.path)?;
    let file: &File = &rendered.files[file_index];
    let state = |moved: bool| match comment.state {
        CommentState::Addressed => "addressed",
        CommentState::Open if moved => "open",
        CommentState::Open => "open",
    };
    let (at, state, kicker) = if comment.rev == n {
        let at = comment
            .side
            .as_deref()
            .zip(comment.line)
            .and_then(|(side, line)| pages::locate(n, file_index, file, side, line));
        (at, state(false), format!("Mark {}", comment.mark))
    } else {
        let followed = match (comment.side.as_deref(), comment.line) {
            (Some("new"), Some(line)) => later(&comment.path)
                .and_then(|hunks| diff::follow(line, &hunks))
                .map(|line| ("new", line)),
            (Some("old"), Some(line)) => {
                let same_base = change
                    .revision(comment.rev)
                    .zip(change.revision(n))
                    .is_some_and(|(a, b)| a.merge_base == b.merge_base);
                same_base.then_some(("old", line))
            }
            _ => later(&comment.path)
                .filter(Vec::is_empty)
                .map(|_| ("file", 0)),
        };
        match followed {
            Some(("file", _)) => (
                None,
                state(true),
                format!("Mark {} · from r{}", comment.mark, comment.rev),
            ),
            Some((side, line)) => (
                pages::locate(n, file_index, file, side, line),
                state(true),
                format!("Mark {} · from r{}", comment.mark, comment.rev),
            ),
            None => (
                None,
                "outdated",
                format!("Mark {} · on r{}, changed since", comment.mark, comment.rev),
            ),
        }
    };
    let note = texts
        .notes
        .get(&(comment.message.clone(), comment.mark))
        .cloned()
        .unwrap_or_else(|| "This note is no longer in the chat's recent history".into());
    let mut items = vec![("owner".to_owned(), note, comment.sent_ms)];
    if let Some((reply, at)) = texts.replies.get(&comment.message) {
        items.push(("agent".to_owned(), reply.clone(), *at));
    }
    Some(Thread {
        key: format!("{}:{}:{index}", change.id, comment.mark),
        number: comment.mark,
        file: file_index,
        at,
        state,
        kicker,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_plugins_marks_read_back_from_a_prompt() {
        let prompt = "Look\n\nMuxscope page marks: the owner marked 3 places on pages. Act on each numbered note.\n\n\
            Mark 1 on \"change ab r2 · a.rs\", old 41 to new 42\n\
            - Page: diff change-ab-r2 \"h:2:0:0:0\" lines 1-3\n\
            - Lines:\n  - x\n\
            - Note: \"Use \\\"config\\\"\"\n\n\
            Mark 2 on \"other\"\n- Page: notes p1 \"n\"\n- Note: \"skip\"\n\n\
            Mark 3 on \"change ab r2 · a.rs\"\n- Page: diff change-ab \"f:2:0\"\n- Note: \"Split\"";
        let sent = parse(prompt);
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0],
            Sent {
                mark: 1,
                page: "change-ab-r2".into(),
                node: "h:2:0:0:0".into(),
                lines: Some((1, 3)),
                note: "Use \"config\"".into()
            }
        );
        assert_eq!(sent[1].lines, None);
        assert_eq!(node_place(&sent[1].node), Some((2, 0)));
        assert_eq!(page_change("change-ab-r2"), Some("ab"));
        assert_eq!(page_change("file-ab-r2-3"), Some("ab"));
        assert!(parse("no block").is_empty());
    }
}
