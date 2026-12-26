//! The owner's comments: page marks read back from the owning agent's
//! transcript (docs/app-protocol.md, "Page marks"), anchored to the line
//! they were on, and placed on each revision as threads: in place, moved
//! with the code, or outdated when the code under them changed.

use crate::{
    store::Comment,
    views::{Part, line_hash},
};
use std::collections::HashMap;

/// The plugin's name, as page marks name it.
const PLUGIN: &str = "diff";
const START: &str = "Vendetta page marks: ";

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

/// What a page id shows: a revision (latest when `None`), one commit (its
/// short id), or the work tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shows {
    Revision(Option<u32>),
    Commit(String),
    Work,
    /// The work tree against its state when the agent's turn began.
    Turn,
}

/// The change a page id names, and what it shows.
pub fn page_of(page: &str) -> Option<(String, Shows)> {
    if let Some(rest) = page.strip_prefix("work-") {
        return Some((rest.to_owned(), Shows::Work));
    }
    if let Some(rest) = page.strip_prefix("turn-") {
        return Some((rest.to_owned(), Shows::Turn));
    }
    if let Some(rest) = page.strip_prefix("commit-") {
        let (id, sha) = rest.split_once('-')?;
        return Some((id.to_owned(), Shows::Commit(sha.to_owned())));
    }
    let rest = page
        .strip_prefix("change-")
        .or_else(|| page.strip_prefix("commits-"))
        .or_else(|| page.strip_prefix("file-"))?;
    let mut parts = rest.split('-');
    let id = parts.next()?.to_owned();
    let n = parts
        .next()
        .and_then(|n| n.strip_prefix('r'))
        .and_then(|n| n.parse().ok());
    Some((id, Shows::Revision(n)))
}

/// The change a page id names.
pub fn page_change(page: &str) -> Option<String> {
    page_of(page).map(|(id, _)| id)
}

/// The side, number, and content of a marked line: `-` lines are on the old side.
pub fn marked_line(part: &Part, index: u32) -> Option<(String, u32, String)> {
    let (op, text, old, new) = part.lines.get(index as usize)?;
    Some(match op {
        '-' => ("old".to_owned(), (*old)?, line_hash(text)),
        _ => ("new".to_owned(), (*new)?, line_hash(text)),
    })
}

/// Where a comment sits among a file's hunk nodes: on the line with its
/// content nearest its number; else, where the file's hunks are all here,
/// outdated (`Err`); else on the file (`Ok(None)`).
pub fn place(
    comment: &Comment,
    parts: &[&Part],
    loaded: bool,
) -> Result<Option<(String, u32)>, ()> {
    let (Some(hash), Some(side)) = (&comment.line_hash, &comment.side) else {
        return Ok(None);
    };
    let want = comment.line.unwrap_or(0);
    let mut best: Option<(u32, String, u32)> = None;
    for part in parts {
        for (i, (op, text, old, new)) in part.lines.iter().enumerate() {
            let number = match (side.as_str(), op) {
                ("new", '+' | ' ') => *new,
                ("old", '-' | ' ') => *old,
                _ => None,
            };
            let Some(number) = number else { continue };
            if line_hash(text) != *hash {
                continue;
            }
            let distance = number.abs_diff(want);
            if best.as_ref().is_none_or(|(d, _, _)| distance < *d) {
                best = Some((distance, part.key.clone(), i as u32));
            }
        }
    }
    match best {
        Some((_, key, line)) => Ok(Some((key, line))),
        None if loaded => Err(()),
        None => Ok(None),
    }
}

/// An uncommitted comment carried onto a revision: on the new line with its
/// content in the revision's diff of its file (`Some(line)`), else outdated.
pub fn carry(comment: &Comment, parts: &[&Part]) -> Option<u32> {
    let hash = comment.line_hash.as_ref()?;
    let want = comment.line.unwrap_or(0);
    parts
        .iter()
        .flat_map(|part| part.lines.iter())
        .filter(|(op, text, _, new)| {
            matches!(op, '+' | ' ') && new.is_some() && line_hash(text) == *hash
        })
        .filter_map(|(_, _, _, new)| *new)
        .min_by_key(|number| number.abs_diff(want))
}

/// What the transcript says of each comment: the owner's note, by message
/// and mark, and the agent's reply after each message.
#[derive(Default)]
pub struct Texts {
    pub notes: HashMap<(String, u32), String>,
    pub replies: HashMap<String, (String, i64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_plugins_marks_read_back_from_a_prompt() {
        let prompt = "Look\n\nVendetta page marks: the owner marked 3 places on pages. Act on each numbered note.\n\n\
            Mark 1 on \"change ab r2 · a.rs\", old 41 to new 42\n\
            - Page: diff change-ab-r2 \"h:2:0:0:0\" lines 1-3\n\
            - Lines:\n  > - x\n\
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
        assert_eq!(
            page_of("change-ab-r2"),
            Some(("ab".into(), Shows::Revision(Some(2))))
        );
        assert_eq!(
            page_of("change-ab"),
            Some(("ab".into(), Shows::Revision(None)))
        );
        assert_eq!(
            page_of("file-ab-r2-3"),
            Some(("ab".into(), Shows::Revision(Some(2))))
        );
        assert_eq!(
            page_of("commit-ab-0123456789ab"),
            Some(("ab".into(), Shows::Commit("0123456789ab".into())))
        );
        assert_eq!(page_of("work-ab"), Some(("ab".into(), Shows::Work)));
        assert_eq!(page_of("turn-ab"), Some(("ab".into(), Shows::Turn)));
        assert_eq!(
            page_of("commits-ab-r3"),
            Some(("ab".into(), Shows::Revision(Some(3))))
        );
        assert_eq!(page_change("other"), None);
        assert!(parse("no block").is_empty());
    }

    fn comment(side: &str, line: u32, text: &str) -> Comment {
        Comment {
            message: "m".into(),
            mark: 1,
            rev: 0,
            path: "a.rs".into(),
            side: Some(side.into()),
            line: Some(line),
            state: crate::store::CommentState::Open,
            sent_ms: 0,
            line_hash: Some(line_hash(text)),
            commit: None,
            work: None,
            outdated: false,
        }
    }

    fn parts(lines: &[(char, &str)], start: u32) -> Vec<Part> {
        let file = crate::diff::File {
            path: "a.rs".into(),
            old_path: None,
            status: crate::diff::Status::Modified,
            add: 0,
            del: 0,
            hunks: vec![crate::diff::Hunk {
                header: String::new(),
                old_start: start,
                new_start: start,
                lines: lines.iter().map(|(op, t)| (*op, (*t).to_owned())).collect(),
            }],
        };
        crate::views::hunk_parts("a.rs", &file, "item")
    }

    #[test]
    fn comments_sit_on_their_content_move_with_it_and_go_outdated_without_it() {
        let made = parts(&[(' ', "fn a() {"), ('+', "let n = 3;"), (' ', "}")], 10);
        let (side, number, hash) = marked_line(&made[0], 1).unwrap();
        assert_eq!((side.as_str(), number), ("new", 11));
        assert_eq!(hash, line_hash("let n = 3;"));
        // Later code moved it down two lines: it follows its content.
        let later = parts(
            &[
                (' ', "fn a() {"),
                ('+', "// a"),
                ('+', "// b"),
                ('+', "let n = 3;"),
                (' ', "}"),
            ],
            10,
        );
        let refs: Vec<&Part> = later.iter().collect();
        let c = comment("new", 11, "let n = 3;");
        assert_eq!(place(&c, &refs, true), Ok(Some((later[0].key.clone(), 3))));
        assert_eq!(carry(&c, &refs), Some(13));
        // Its line changed: outdated where the file is all here, on the file where it is not.
        let changed = parts(&[(' ', "fn a() {"), ('+', "let n = 5;"), (' ', "}")], 10);
        let refs: Vec<&Part> = changed.iter().collect();
        assert_eq!(place(&c, &refs, true), Err(()));
        assert_eq!(place(&c, &[], false), Ok(None));
        assert_eq!(carry(&c, &refs), None);
        // Of two copies, the nearer to where it was.
        let twice = parts(
            &[
                ('+', "let n = 3;"),
                (' ', "x"),
                (' ', "y"),
                ('+', "let n = 3;"),
            ],
            9,
        );
        let refs: Vec<&Part> = twice.iter().collect();
        assert_eq!(
            place(&comment("new", 12, "let n = 3;"), &refs, true),
            Ok(Some((twice[0].key.clone(), 3)))
        );
        // A removed line is on the old side.
        let removed = parts(&[('-', "gone();")], 4);
        assert_eq!(
            marked_line(&removed[0], 0).map(|(s, n, _)| (s, n)),
            Some(("old".into(), 4))
        );
    }
}
