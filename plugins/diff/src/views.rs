//! A change's views as pages: Branch vs base, one commit, and Uncommitted
//! share one shape: a header, the views' segmented control, notices, a file
//! tree, and files whose hunks are on the page or come on request. Node keys
//! follow content (a file's path, a hunk's text), so the same hunk keeps its
//! key across revisions and a new revision sends only what changed.

use crate::diff::{File, Hunk};
use serde_json::{Map, Value, json};

/// A hunk node's most, under the worker's 16 KiB.
const NODE_BUDGET: usize = 12 * 1024;
const MAX_LINE: usize = 2000;
const MAX_THREAD_TEXT: usize = 1200;
/// A file tree node's most entries, so it stays under 16 KiB.
const TREE_PART: usize = 120;
/// Files per stack of files.
const FILES_PART: usize = 400;

pub fn h12(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A line's content as comments follow it: its text without trailing space.
pub fn line_hash(text: &str) -> String {
    h12(text.trim_end())
}

pub fn file_key(path: &str) -> String {
    format!("f:{}", h12(path))
}

pub fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(most).collect();
    out.push('…');
    out
}

/// One hunk node: its key, the node, and each line's op, text, and numbers.
#[derive(Clone, Debug)]
pub struct Part {
    pub key: String,
    pub node: Value,
    pub path: String,
    pub lines: Vec<(char, String, Option<u32>, Option<u32>)>,
}

fn hunk_id(path: &str, hunk: &Hunk) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(format!("\n{} {} {}\n", hunk.old_start, hunk.new_start, hunk.header).as_bytes());
    for (op, text) in &hunk.lines {
        hasher.update([*op as u8]);
        hasher.update(text.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A file's hunks as nodes, split so each stays under the bound, the later
/// parts without a header. Keys `h:HASH:PART`, from the hunk's content.
pub fn hunk_parts(path: &str, file: &File, item: &str) -> Vec<Part> {
    let mut out = Vec::new();
    for hunk in &file.hunks {
        let id = hunk_id(path, hunk);
        let numbers = hunk.numbers();
        let mut part = 0;
        let mut start = 0;
        while start < hunk.lines.len() {
            let mut size = 0;
            let mut end = start;
            while end < hunk.lines.len() {
                let length = hunk.lines[end].1.len().min(MAX_LINE) + 24;
                if end > start && size + length > NODE_BUDGET {
                    break;
                }
                size += length;
                end += 1;
            }
            let (old_start, new_start) = numbers[start..]
                .iter()
                .fold((None, None), |(old, new), (o, n)| (old.or(*o), new.or(*n)));
            let (old_start, new_start) = (
                old_start.unwrap_or_else(|| first(hunk, &numbers, start).0),
                new_start.unwrap_or_else(|| first(hunk, &numbers, start).1),
            );
            let lines: Vec<(char, String, Option<u32>, Option<u32>)> = hunk.lines[start..end]
                .iter()
                .zip(&numbers[start..end])
                .map(|((op, text), (old, new))| (*op, text.clone(), *old, *new))
                .collect();
            let labels: Vec<String> = lines
                .iter()
                .map(|(_, _, old, new)| match (old, new) {
                    (_, Some(new)) => format!("new {new}"),
                    (Some(old), None) => format!("old {old}"),
                    _ => String::new(),
                })
                .collect();
            let mut node = json!({"kind": "diff_hunk", "old_start": old_start, "new_start": new_start,
                "lines": lines.iter().map(|(op, text, _, _)| json!([op.to_string(), cut(text, MAX_LINE)])).collect::<Vec<_>>(),
                "mark": {"item": item, "labels": labels}});
            if part == 0 {
                node["header"] = json!(hunk.header);
            }
            out.push(Part {
                key: format!("h:{id}:{part}"),
                node,
                path: path.to_owned(),
                lines,
            });
            part += 1;
            start = end;
        }
    }
    out
}

/// The numbers a part starts at when its own lines name neither side.
fn first(hunk: &Hunk, numbers: &[(Option<u32>, Option<u32>)], start: usize) -> (u32, u32) {
    let (mut old, mut new) = (hunk.old_start, hunk.new_start);
    for (o, n) in &numbers[..start] {
        if o.is_some() {
            old += 1;
        }
        if n.is_some() {
            new += 1;
        }
    }
    (old, new)
}

/// A file as a view draws it.
#[derive(Clone, Debug, Default)]
pub struct ViewFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: &'static str,
    pub add: u32,
    pub del: u32,
    /// Why it starts collapsed.
    pub reason: Option<&'static str>,
    /// Its hunks are not on the page; they come when asked for.
    pub lazy: bool,
    /// It has no hunks to show: binary, or too large to read.
    pub bare: bool,
    pub parts: Vec<Part>,
    /// Only its first hunks fit on the page.
    pub cut: bool,
}

/// A comment as a view shows it.
#[derive(Clone, Debug)]
pub struct ThreadView {
    pub key: String,
    pub number: u32,
    pub path: String,
    /// The hunk node and line index it sits on, else its file.
    pub at: Option<(String, u32)>,
    pub state: &'static str,
    pub kicker: String,
    pub items: Vec<(String, String, i64)>,
}

/// A change's views.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Branch,
    Commits,
    Uncommitted,
}

/// The segmented control that moves between a change's views.
pub fn segmented(
    selected: View,
    base: &str,
    pages: [&str; 3],
    commits: usize,
    uncommitted: Option<usize>,
) -> Value {
    let option =
        |view: View, label: &str, short: Option<&str>, page: &str, count: Option<usize>| {
            let mut option = json!({"label": label});
            if let Some(short) = short {
                option["short"] = json!(short);
            }
            if let Some(count) = count {
                option["count"] = json!(count);
            }
            if view == selected {
                option["selected"] = json!(true);
            } else {
                option["on"] = json!({"page": page});
            }
            option
        };
    json!({"kind": "segmented", "label": "Views", "options": [
        option(View::Branch, &format!("Branch vs {base}"), Some("Branch"), pages[0], None),
        option(View::Commits, "Commits", None, pages[1], Some(commits)),
        option(View::Uncommitted, "Uncommitted", None, pages[2], uncommitted),
    ]})
}

/// The file tree: entries in parts of a bounded size, the first naming the rest.
pub fn file_tree(
    nodes: &mut Map<String, Value>,
    files: &[(String, &'static str, u32, u32)],
) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let entries: Vec<Value> = files
        .iter()
        .map(|(path, status, add, del)| json!({"path": path, "status": status, "add": add, "del": del, "node": file_key(path)}))
        .collect();
    let mut chunks = entries.chunks(TREE_PART);
    let head = chunks.next().unwrap_or_default();
    let mut parts = Vec::new();
    for (i, chunk) in chunks.enumerate() {
        let key = format!("tree:{}", i + 1);
        nodes.insert(key.clone(), json!({"kind": "file_tree", "entries": chunk}));
        parts.push(key);
    }
    let mut tree = json!({"kind": "file_tree", "entries": head, "show": "wide"});
    if !parts.is_empty() {
        tree["parts"] = json!(parts);
    }
    nodes.insert("tree".into(), tree);
    Some("tree".into())
}

fn thread_node(thread: &ThreadView, file_key: &str, parts: &[String]) -> Value {
    let anchor = match &thread.at {
        Some((node, line)) if parts.contains(node) => json!({"node": node, "line": line}),
        _ => json!({"node": file_key}),
    };
    json!({"kind": "thread", "anchor": anchor, "number": thread.number, "state": thread.state,
        "kicker": thread.kicker,
        "items": thread.items.iter().map(|(who, text, time)| {
            let mut item = json!({"who": who, "text": cut(text, MAX_THREAD_TEXT)});
            if *time > 0 { item["time"] = json!(time); }
            item
        }).collect::<Vec<_>>()})
}

/// The files, each with its hunks (or a way to load them) and threads; their keys.
pub fn files(
    nodes: &mut Map<String, Value>,
    files: &[ViewFile],
    threads: &[ThreadView],
    item: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut keys = Vec::new();
    for file in files {
        let key = file_key(&file.path);
        let mut node = json!({"kind": "diff_file", "path": file.path, "status": file.status,
            "add": file.add, "del": file.del, "mark": {"item": item(&file.path)}});
        if let Some(old) = &file.old_path {
            node["old_path"] = json!(old);
        }
        if let Some(reason) = file.reason {
            node["collapsed"] = json!(true);
            node["reason"] = json!(reason);
        }
        if file.lazy && !file.bare {
            node["lazy"] = json!(true);
            node["actions"] = json!([{"label": "Load diff", "on": {"action": "load", "args": {"file": file.path}}}]);
        }
        let part_keys: Vec<String> = file.parts.iter().map(|part| part.key.clone()).collect();
        let mut children = part_keys.clone();
        for part in &file.parts {
            nodes.insert(part.key.clone(), part.node.clone());
        }
        if file.cut {
            let note = format!("more:{}", h12(&file.path));
            nodes.insert(
                note.clone(),
                json!({"kind": "text", "style": "caption",
                "text": "The rest of this file is too large to show here."}),
            );
            children.push(note);
        }
        for thread in threads.iter().filter(|t| t.path == file.path) {
            let thread_key = format!("t:{}", thread.key);
            nodes.insert(thread_key.clone(), thread_node(thread, &key, &part_keys));
            children.push(thread_key);
        }
        node["children"] = json!(children);
        nodes.insert(key.clone(), node);
        keys.push(key);
    }
    keys
}

/// A view's page: the header, the segmented control, notices, the tree, and
/// the files, under a root naming the owning conversation for marks.
pub struct Page<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub header: Value,
    /// The views' control; a commit's page, reached from Commits, has none.
    pub segmented: Option<Value>,
    pub notices: Vec<(String, Value)>,
    pub tree: Vec<(String, &'static str, u32, u32)>,
    pub files: &'a [ViewFile],
    pub threads: &'a [ThreadView],
    pub after: Vec<(String, Value)>,
    /// Nodes only others name, such as a list's rows.
    pub extra: Vec<(String, Value)>,
    pub chat_key: &'a str,
}

pub fn page(view: Page, item: impl Fn(&str) -> String) -> Value {
    let mut nodes = Map::new();
    for (key, node) in view.extra {
        nodes.insert(key, node);
    }
    nodes.insert("head".into(), view.header);
    let mut top = vec!["head".to_owned()];
    if let Some(segmented) = view.segmented {
        nodes.insert("views".into(), segmented);
        top.push("views".to_owned());
    }
    for (key, node) in view.notices {
        nodes.insert(key.clone(), node);
        top.push(key);
    }
    if let Some(tree) = file_tree(&mut nodes, &view.tree) {
        top.push(tree);
    }
    let keys = files(&mut nodes, view.files, view.threads, item);
    if !keys.is_empty() {
        // In stacks of a bounded size, so no node passes 16 KiB.
        let mut stacks = Vec::new();
        for (i, chunk) in keys.chunks(FILES_PART).enumerate() {
            let key = format!("files:{i}");
            nodes.insert(
                key.clone(),
                json!({"kind": "stack", "axis": "column", "children": chunk}),
            );
            stacks.push(key);
        }
        nodes.insert(
            "files".into(),
            json!({"kind": "stack", "axis": "column", "children": stacks}),
        );
        top.push("files".into());
    }
    for (key, node) in view.after {
        nodes.insert(key.clone(), node);
        top.push(key);
    }
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top, "chat_key": view.chat_key}),
    );
    json!({"page": view.id, "title": view.title, "root": "top", "nodes": nodes})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{File, Status};

    fn file(lines: usize) -> File {
        File {
            path: "a.rs".into(),
            old_path: None,
            status: Status::Modified,
            add: lines as u32,
            del: 0,
            hunks: vec![Hunk {
                header: "fn a()".into(),
                old_start: 5,
                new_start: 5,
                lines: std::iter::once((' ', "ctx".to_owned()))
                    .chain((0..lines).map(|i| ('+', format!("{i} {}", "x".repeat(900)))))
                    .collect(),
            }],
        }
    }

    #[test]
    fn hunks_split_under_the_bound_with_keys_from_their_content() {
        let parts = hunk_parts("a.rs", &file(60), "item");
        assert!(parts.len() > 1);
        assert!(
            parts
                .iter()
                .all(|p| serde_json::to_string(&p.node).unwrap().len() < 16 * 1024)
        );
        assert!(parts[0].node.get("header").is_some() && parts[1].node.get("header").is_none());
        assert_eq!(parts[0].lines[0], (' ', "ctx".to_owned(), Some(5), Some(5)));
        assert_eq!(parts[1].node["new_start"], parts[1].lines[0].3.unwrap());
        // The same hunk keeps its key; another file's or other content does not.
        assert_eq!(
            parts[0].key,
            hunk_parts("a.rs", &file(60), "other item")[0].key
        );
        assert_ne!(parts[0].key, hunk_parts("b.rs", &file(60), "item")[0].key);
        assert_ne!(parts[0].key, hunk_parts("a.rs", &file(59), "item")[0].key);
        assert_eq!(line_hash("x  "), line_hash("x"));
    }

    #[test]
    fn a_large_tree_comes_in_parts_under_the_bound() {
        let entries: Vec<(String, &'static str, u32, u32)> = (0..5000)
            .map(|i| {
                (
                    format!("src/mod{:02}/file{i:04}.rs", i / 100),
                    "modified",
                    40,
                    40,
                )
            })
            .collect();
        let mut nodes = Map::new();
        assert_eq!(file_tree(&mut nodes, &entries).as_deref(), Some("tree"));
        let parts = nodes["tree"]["parts"].as_array().unwrap().len();
        assert_eq!(parts, 5000 / TREE_PART);
        assert!(
            nodes
                .values()
                .all(|n| serde_json::to_string(n).unwrap().len() < 16 * 1024)
        );
        let mut empty = Map::new();
        assert_eq!(file_tree(&mut empty, &[]), None);
    }
}
