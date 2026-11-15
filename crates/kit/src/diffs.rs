//! Reading the code-change elements of plugin pages (docs/dev/plugin-ui-diffs.md):
//! a hunk's lines with their numbers, a file tree's rows, where a mark is in
//! words, and the owner's mark drafts as a `send` carries them. The chooser
//! draws its diffs with these; the web's `kit/ui.ts` reads the same way.
use crate::page_marks::{MAX_MARKS, MAX_NOTE, MAX_SPAN};
use muxscope_app_wire::PageMark;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A line of a `diff_hunk`: its index in the node's `lines`, its op (`' '`,
/// `'+'`, `'-'`), its text, and its numbers on each side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub index: usize,
    pub op: char,
    pub text: String,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

/// Where a hunk's numbers start: its own, else on from where the one before
/// it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HunkStart {
    pub old: u32,
    pub new: u32,
}

fn count(value: &Value) -> Option<u32> {
    value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
        .map(|number| number.floor() as u32)
}

/// A hunk's lines, numbered from its starts (or `from`, for a part that
/// continues one), and where the next part would start.
pub fn hunk_lines(node: &Value, from: Option<HunkStart>) -> (Vec<DiffLine>, HunkStart) {
    let mut old = count(&node["old_start"])
        .or(from.map(|from| from.old))
        .unwrap_or(1);
    let mut new = count(&node["new_start"])
        .or(from.map(|from| from.new))
        .unwrap_or(1);
    let mut lines = Vec::new();
    for (index, entry) in node["lines"].as_array().into_iter().flatten().enumerate() {
        let (Some(op), Some(text)) = (entry[0].as_str(), entry[1].as_str()) else {
            continue;
        };
        let op = match op {
            " " => ' ',
            "+" => '+',
            "-" => '-',
            _ => continue,
        };
        let line = DiffLine {
            index,
            op,
            text: text.to_owned(),
            old: (op != '+').then(|| {
                old += 1;
                old - 1
            }),
            new: (op != '-').then(|| {
                new += 1;
                new - 1
            }),
        };
        lines.push(line);
    }
    (lines, HunkStart { old, new })
}

/// A file a `file_tree` lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    pub path: String,
    pub status: String,
    pub add: u32,
    pub del: u32,
    pub node: Option<String>,
}

/// The files of `entries`, those without a path dropped.
pub fn tree_files(entries: &Value) -> Vec<TreeFile> {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry["path"].as_str().filter(|path| !path.is_empty())?;
            Some(TreeFile {
                path: path.to_owned(),
                status: entry["status"].as_str().unwrap_or("modified").to_owned(),
                add: count(&entry["add"]).unwrap_or(0),
                del: count(&entry["del"]).unwrap_or(0),
                node: entry["node"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

/// A `file_tree` drawn as rows: a folder, or one of its files, at its depth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Folder {
        name: String,
        depth: usize,
    },
    File {
        name: String,
        depth: usize,
        /// Its place among the tree's files.
        index: usize,
    },
}

#[derive(Default)]
struct Folder {
    folders: BTreeMap<String, Folder>,
    files: Vec<(String, usize)>,
}

/// Folders folded to their common path (`src/kit` rather than `src`, then
/// `kit`), sorted, then their files in order, each at its depth.
pub fn tree_rows(files: &[TreeFile]) -> Vec<TreeRow> {
    let mut root = Folder::default();
    for (index, file) in files.iter().enumerate() {
        let parts: Vec<&str> = file
            .path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let mut at = &mut root;
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            at = at.folders.entry((*part).to_owned()).or_default();
        }
        let name = parts.last().map_or(file.path.as_str(), |name| name);
        at.files.push((name.to_owned(), index));
    }
    fn walk(folder: &Folder, depth: usize, rows: &mut Vec<TreeRow>) {
        for (name, child) in &folder.folders {
            let mut label = name.clone();
            let mut inner = child;
            while inner.files.is_empty() && inner.folders.len() == 1 {
                let (more, next) = inner.folders.iter().next().unwrap();
                label = format!("{label}/{more}");
                inner = next;
            }
            rows.push(TreeRow::Folder { name: label, depth });
            walk(inner, depth + 1, rows);
        }
        for (name, index) in &folder.files {
            rows.push(TreeRow::File {
                name: name.clone(),
                depth,
                index: *index,
            });
        }
    }
    let mut rows = Vec::new();
    walk(&root, 0, &mut rows);
    rows
}

/// A node's `mark`: the item the plugin names it by, and a label per line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub item: String,
    pub labels: Vec<String>,
}

pub fn mark_of(node: &Value) -> Option<Mark> {
    let mark = node.get("mark")?;
    Some(Mark {
        item: mark["item"].as_str()?.to_owned(),
        labels: mark["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|label| label.as_str().unwrap_or_default().to_owned())
            .collect(),
    })
}

fn label(mark: &Mark, line: usize) -> String {
    mark.labels
        .get(line)
        .filter(|label| !label.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("line {}", line + 1))
}

/// Where a mark is in its node's labels: `new 42`, `new 42 to new 44`;
/// nothing for the node itself.
pub fn mark_where(mark: &Mark, line: Option<usize>, end: Option<usize>) -> Option<String> {
    let line = line?;
    match end.filter(|end| *end != line) {
        Some(end) => Some(format!("{} to {}", label(mark, line), label(mark, end))),
        None => Some(label(mark, line)),
    }
}

/// A range the owner picked, first line first, within [`MAX_SPAN`] of where
/// it began.
pub fn mark_range(from: usize, to: usize) -> (usize, Option<usize>) {
    let span = MAX_SPAN as usize;
    let end = if to > from {
        to.min(from + span)
    } else {
        to.max(from.saturating_sub(span))
    };
    let (line, last) = if from <= end {
        (from, end)
    } else {
        (end, from)
    };
    (line, (last != line).then_some(last))
}

/// A mark as the owner drafts it: a node, and a line or range of its lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    pub note: String,
}

impl Draft {
    /// Whether it covers line `index` of `node`.
    pub fn covers(&self, node: &str, index: usize) -> bool {
        self.node == node
            && self
                .line
                .is_some_and(|line| index >= line && index <= self.end_line.unwrap_or(line))
    }
}

/// Why these drafts can't go yet, else nothing: the server's limits.
pub fn drafts_problem(drafts: &[Draft]) -> Option<String> {
    if drafts.is_empty() {
        return Some("Mark a line first".into());
    }
    if drafts.len() > MAX_MARKS {
        return Some(format!("At most {MAX_MARKS} marks in one send"));
    }
    if let Some(empty) = drafts.iter().position(|draft| draft.note.trim().is_empty()) {
        return Some(format!("Write a note for mark {}", empty + 1));
    }
    if drafts
        .iter()
        .any(|draft| draft.note.trim().chars().count() > MAX_NOTE)
    {
        return Some(format!("A note is at most {MAX_NOTE} characters"));
    }
    None
}

/// The `page_marks` of a send, numbered 1 to N in the order drafted.
pub fn page_marks(plugin: &str, page: &str, drafts: &[Draft]) -> Vec<PageMark> {
    drafts
        .iter()
        .enumerate()
        .map(|(index, draft)| PageMark {
            number: index as u32 + 1,
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            node: draft.node.clone(),
            line: draft.line.map(|line| line as u32),
            end_line: draft
                .line
                .and(draft.end_line)
                .filter(|end| Some(*end) != draft.line)
                .map(|end| end as u32),
            note: draft.note.trim().to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_hunk_numbers_its_lines_and_a_part_goes_on_from_the_last() {
        let hunk = json!({"old_start": 40, "new_start": 41, "lines":
            [[" ", "a"], ["-", "b"], ["+", "c"], ["+", "d"], ["?", "skipped"], [" ", "e"]]});
        let (lines, next) = hunk_lines(&hunk, None);
        let numbers: Vec<(char, Option<u32>, Option<u32>)> = lines
            .iter()
            .map(|line| (line.op, line.old, line.new))
            .collect();
        assert_eq!(
            numbers,
            [
                (' ', Some(40), Some(41)),
                ('-', Some(41), None),
                ('+', None, Some(42)),
                ('+', None, Some(43)),
                (' ', Some(42), Some(44)),
            ]
        );
        assert_eq!(lines[4].index, 5, "indices are the node's own");
        assert_eq!(next, HunkStart { old: 43, new: 45 });
        let part = json!({"lines": [["+", "f"]]});
        let (lines, _) = hunk_lines(&part, Some(next));
        assert_eq!(lines[0].new, Some(45));
    }

    #[test]
    fn a_tree_folds_lone_folders_and_lists_files_under_theirs() {
        let files = tree_files(&json!([
            {"path": "src/kit/a.rs", "status": "added", "add": 3, "node": "f:0"},
            {"path": "src/kit/b.rs", "del": 1},
            {"path": "README.md"},
            {"path": ""},
        ]));
        assert_eq!(files.len(), 3);
        assert_eq!(files[1].status, "modified");
        assert_eq!(
            tree_rows(&files),
            [
                TreeRow::Folder {
                    name: "src/kit".into(),
                    depth: 0
                },
                TreeRow::File {
                    name: "a.rs".into(),
                    depth: 1,
                    index: 0
                },
                TreeRow::File {
                    name: "b.rs".into(),
                    depth: 1,
                    index: 1
                },
                TreeRow::File {
                    name: "README.md".into(),
                    depth: 0,
                    index: 2
                },
            ]
        );
    }

    #[test]
    fn drafts_are_worded_bounded_and_numbered_as_sent() {
        let mark = mark_of(&json!({"mark": {"item": "f", "labels": ["new 4", "old 5"]}})).unwrap();
        assert_eq!(
            mark_where(&mark, Some(0), Some(1)).unwrap(),
            "new 4 to old 5"
        );
        assert_eq!(mark_where(&mark, Some(2), None).unwrap(), "line 3");
        assert_eq!(mark_where(&mark, None, None), None);
        assert_eq!(mark_range(5, 2), (2, Some(5)));
        assert_eq!(mark_range(0, 80), (0, Some(50)));
        assert_eq!(mark_range(3, 3), (3, None));
        let mut drafts = vec![Draft {
            node: "h:0".into(),
            line: Some(2),
            end_line: Some(2),
            note: " ".into(),
        }];
        assert_eq!(drafts_problem(&drafts).unwrap(), "Write a note for mark 1");
        drafts[0].note = " Fix it ".into();
        assert_eq!(drafts_problem(&drafts), None);
        assert!(drafts[0].covers("h:0", 2) && !drafts[0].covers("h:0", 3));
        let sent = page_marks("diff", "change-1", &drafts);
        assert_eq!(
            (sent[0].number, sent[0].line, sent[0].end_line),
            (1, Some(2), None)
        );
        assert_eq!(sent[0].note, "Fix it");
        assert_eq!(drafts_problem(&[]).unwrap(), "Mark a line first");
    }
}
