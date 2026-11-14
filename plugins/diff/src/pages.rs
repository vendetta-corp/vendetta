//! The pages (docs/dev/plans/diff-plugin.md, "Pages and slots"): every
//! change, one agent's, one team's, and a change at one revision with its
//! commits, files, hunks, and the owner's comment threads. Pages are data
//! the apps draw; marks on hunks and files come back as page marks.

use crate::{
    diff::{self, File, Hunk},
    store::{Change, CommentState, State},
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The page of every change, and the nav contribution's id.
pub const CHANGES: &str = "changes";
/// What a change page spends on nodes before later files go to pages of
/// their own.
const BUDGET: usize = 1536 * 1024;
/// A file page's most.
const FILE_BUDGET: usize = 1900 * 1024;
/// A hunk node's most, under the worker's 16 KiB.
const NODE_BUDGET: usize = 12 * 1024;
const MAX_LINE: usize = 2000;
/// More changed lines than this start collapsed.
pub const LARGE: u32 = 1000;
/// The most files a change page lists.
const MAX_FILES: usize = 300;
const MAX_THREAD_TEXT: usize = 1200;

/// A conversation's page id part: the first 16 hex digits of its key's hash.
pub fn short(key: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(key.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A change's page at revision `n`; `None` for its latest.
pub fn change_page(id: &str, n: Option<u32>) -> String {
    match n {
        Some(n) => format!("change-{id}-r{n}"),
        None => format!("change-{id}"),
    }
}

/// What a page id names.
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted {
    Changes,
    Agent(String),
    Team(String),
    Change(String, Option<u32>),
    File(String, u32, usize),
}

pub fn wanted(page: &str) -> Option<Wanted> {
    if page == CHANGES {
        return Some(Wanted::Changes);
    }
    if let Some(hash) = page.strip_prefix("agent-") {
        return Some(Wanted::Agent(hash.to_owned()));
    }
    if let Some(hash) = page.strip_prefix("team-") {
        return Some(Wanted::Team(hash.to_owned()));
    }
    if let Some(rest) = page.strip_prefix("file-") {
        let mut parts = rest.split('-');
        let id = parts.next()?.to_owned();
        let n = parts.next()?.strip_prefix('r')?.parse().ok()?;
        let index = parts.next()?.parse().ok()?;
        return parts.next().is_none().then_some(Wanted::File(id, n, index));
    }
    let rest = page.strip_prefix("change-")?;
    match rest.split_once('-') {
        None => Some(Wanted::Change(rest.to_owned(), None)),
        Some((id, n)) => Some(Wanted::Change(
            id.to_owned(),
            Some(n.strip_prefix('r')?.parse().ok()?),
        )),
    }
}

/// A conversation as the pages name it.
#[derive(Clone, Debug, Default)]
pub struct Who {
    pub title: String,
    pub project: String,
}

/// What the pages read beside the changes.
#[derive(Default)]
pub struct Context {
    pub now_ms: i64,
    pub people: BTreeMap<String, Who>,
    /// Each conversation's managers, any depth.
    pub managers: BTreeMap<String, Vec<String>>,
    /// Branches with commits in no change, by conversation: branch and count.
    pub uncovered: BTreeMap<String, (String, usize)>,
}

impl Context {
    fn title<'a>(&'a self, change: &'a Change) -> &'a str {
        self.people
            .get(&change.owner)
            .map(|who| who.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or(change.owner_title.as_str())
    }
}

fn state_span(change: &Change) -> Value {
    let (text, tone) = match change.state {
        State::Open if change.merged.as_ref().is_some_and(|m| m.how == "partial") => {
            ("Partly merged", "accent")
        }
        State::Open if change.branch_gone => ("Branch gone", "alarm"),
        State::Open => ("Open", "accent"),
        State::Merged => ("Merged", "ok"),
        State::Closed => ("Closed", "muted"),
    };
    json!({"text": text, "tone": tone})
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// A change's row in a list.
fn row(change: &Change, context: &Context) -> Value {
    let latest = change.latest();
    let mut spans = vec![state_span(change)];
    if let Some(latest) = latest {
        spans.push(
            json!({"text": plural(latest.commits.len(), "commit", "commits"), "faint": true}),
        );
        spans.push(json!({"text": format!("+{} −{}", latest.add, latest.del), "mono": true}));
    }
    let open = change.open_comments();
    if open > 0 {
        spans.push(json!({"text": plural(open, "open comment", "open comments"), "tone": "ask"}));
    }
    spans.push(json!({"time": change.active_ms.max(change.created_ms), "style": "age"}));
    let title = context.title(change);
    let branch = change.branch.as_deref().unwrap_or("fixed range");
    json!({
        "kind": "row",
        "kicker": format!("{title} · {branch}"),
        "title": change.title,
        "spans": spans,
        "project": {"name": change.project},
        "on": {"page": change_page(&change.id, latest.map(|r| r.n))},
        "facets": {"project": [change.project], "agent": [change.owner], "state": [change.state.word()]},
        "search": [change.title, branch, title, change.project],
    })
}

fn by_activity<'a>(changes: impl Iterator<Item = &'a Change>) -> Vec<&'a Change> {
    let mut list: Vec<&Change> = changes.collect();
    list.sort_by_key(|change| {
        (
            change.state != State::Open,
            std::cmp::Reverse(change.active_ms.max(change.created_ms)),
        )
    });
    list
}

/// Every change, for the nav.
pub fn changes(all: &BTreeMap<String, Change>, context: &Context) -> Value {
    let list = by_activity(all.values());
    let mut nodes = Map::new();
    let open = list.iter().filter(|c| c.state == State::Open).count();
    let commented = list.iter().filter(|c| c.open_comments() > 0).count();
    let mut subtitle = plural(open, "open change", "open changes");
    if commented > 0 {
        subtitle.push_str(&format!(" · {commented} with open comments"));
    }
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Changes", "subtitle": subtitle, "search": true,
            "search_label": "Search changes"}),
    );
    let mut projects: Vec<&str> = list.iter().map(|c| c.project.as_str()).collect();
    projects.sort_unstable();
    projects.dedup();
    let mut agents: Vec<(&str, &str)> = list
        .iter()
        .map(|c| (c.owner.as_str(), context.title(c)))
        .collect();
    agents.sort_by(|a, b| a.1.cmp(b.1));
    agents.dedup_by(|a, b| a.0 == b.0);
    nodes.insert(
        "filters".into(),
        json!({"kind": "filter_bar", "facets": [
            {"id": "state", "label": "State", "style": "chips", "options": [
                {"value": "open", "label": "Open"}, {"value": "merged", "label": "Merged"},
                {"value": "closed", "label": "Closed"}]},
            {"id": "project", "label": "Project", "style": "menu", "options":
                projects.iter().map(|p| json!({"value": p, "label": p, "project": {"name": p}})).collect::<Vec<_>>()},
            {"id": "agent", "label": "Agent", "style": "menu", "options":
                agents.iter().map(|(key, title)| json!({"value": key, "label": title})).collect::<Vec<_>>()},
        ]}),
    );
    let keys = rows(&mut nodes, &list, context);
    nodes.insert(
        "list".into(),
        json!({"kind": "list", "children": keys, "empty": "No changes yet"}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": ["head", "filters", "list"]}),
    );
    json!({"page": CHANGES, "title": "Changes", "root": "top", "nodes": nodes})
}

fn rows(nodes: &mut Map<String, Value>, list: &[&Change], context: &Context) -> Vec<String> {
    list.iter()
        .map(|change| {
            let key = format!("c:{}", change.id);
            nodes.insert(key.clone(), row(change, context));
            key
        })
        .collect()
}

/// One conversation's changes, with a notice of commits in none.
pub fn agent(page: &str, key: &str, all: &BTreeMap<String, Change>, context: &Context) -> Value {
    let list = by_activity(all.values().filter(|c| c.owner == key));
    let title = context
        .people
        .get(key)
        .map(|who| who.title.clone())
        .or_else(|| list.first().map(|c| c.owner_title.clone()))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Agent".into());
    let mut nodes = Map::new();
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": format!("{title}'s changes"),
            "subtitle": plural(list.len(), "change", "changes"), "search": true}),
    );
    let mut top = vec!["head".to_owned()];
    if let Some((branch, count)) = context.uncovered.get(key) {
        nodes.insert(
            "uncovered".into(),
            json!({"kind": "notice", "kicker": "Not in a change", "tone": "ask",
                "text": format!("{} on {branch} are in no change yet", plural(*count, "commit", "commits"))}),
        );
        top.push("uncovered".into());
    }
    let keys = rows(&mut nodes, &list, context);
    nodes.insert(
        "list".into(),
        json!({"kind": "list", "children": keys, "empty": "No changes yet"}),
    );
    top.push("list".into());
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"page": page, "title": format!("{title}'s changes"), "root": "top", "nodes": nodes})
}

/// A manager's members' changes, member by member.
pub fn team(page: &str, manager: &str, all: &BTreeMap<String, Change>, context: &Context) -> Value {
    let title = context
        .people
        .get(manager)
        .map(|who| who.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Team".into());
    let mut members: BTreeMap<String, Vec<&Change>> = BTreeMap::new();
    for change in all.values() {
        if context
            .managers
            .get(&change.owner)
            .is_some_and(|managers| managers.iter().any(|m| m == manager))
        {
            members
                .entry(change.owner.clone())
                .or_default()
                .push(change);
        }
    }
    let mut nodes = Map::new();
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": format!("{title}'s team changes"),
            "subtitle": plural(members.values().map(Vec::len).sum(), "change", "changes"), "search": true}),
    );
    let mut sections = Vec::new();
    for (member, list) in &members {
        let list = by_activity(list.iter().copied());
        let keys = rows(&mut nodes, &list, context);
        let name = context
            .people
            .get(member)
            .map(|who| who.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| list[0].owner_title.clone());
        let mut children = keys;
        if let Some((branch, count)) = context.uncovered.get(member) {
            let key = format!("uncovered:{}", short(member));
            nodes.insert(
                key.clone(),
                json!({"kind": "notice", "kicker": "Not in a change", "tone": "ask",
                    "text": format!("{} on {branch} are in no change yet", plural(*count, "commit", "commits"))}),
            );
            children.insert(0, key);
        }
        let key = format!("member:{}", short(member));
        nodes.insert(
            key.clone(),
            json!({"kind": "section", "title": name, "children": children}),
        );
        sections.push(key);
    }
    nodes.insert(
        "members".into(),
        json!({"kind": "sections", "children": sections}),
    );
    let mut top = vec!["head", "members"];
    if members.is_empty() {
        nodes.insert(
            "none".into(),
            json!({"kind": "empty", "title": "No team changes yet"}),
        );
        top = vec!["head", "none"];
    }
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"page": page, "title": format!("{title}'s team"), "root": "top", "nodes": nodes})
}

/// A thread as a page shows it.
#[derive(Clone, Debug)]
pub struct Thread {
    pub key: String,
    pub number: u32,
    /// The file's index in this revision, and the hunk node and line when
    /// it sits on one.
    pub file: usize,
    pub at: Option<(String, u32)>,
    pub state: &'static str,
    pub kicker: String,
    pub items: Vec<(String, String, i64)>,
}

/// Where comments sit on a revision: computed by the caller from the
/// revision's files.
pub type Threads = Vec<Thread>;

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(most).collect();
    out.push('…');
    out
}

/// Each hunk's nodes: its lines split so each node stays under the bound,
/// the later parts without a header. Keys `h:R:I:J:K`.
pub fn hunk_nodes(n: u32, index: usize, file: &File, item: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for (j, hunk) in file.hunks.iter().enumerate() {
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
            let slice = &hunk.lines[start..end];
            let (old_start, new_start) = first_numbers(hunk, &numbers, start);
            let lines: Vec<Value> = slice
                .iter()
                .map(|(op, text)| json!([op.to_string(), cut(text, MAX_LINE)]))
                .collect();
            let labels: Vec<String> = numbers[start..end]
                .iter()
                .map(|(old, new)| match (old, new) {
                    (_, Some(new)) => format!("new {new}"),
                    (Some(old), None) => format!("old {old}"),
                    _ => String::new(),
                })
                .collect();
            let mut node = json!({"kind": "diff_hunk", "old_start": old_start, "new_start": new_start,
                "lines": lines, "mark": {"item": item, "labels": labels}});
            if part == 0 {
                node["header"] = json!(hunk.header);
            }
            out.push((format!("h:{n}:{index}:{j}:{part}"), node));
            part += 1;
            start = end;
        }
    }
    out
}

/// The old and new numbers a hunk part starts at.
fn first_numbers(hunk: &Hunk, numbers: &[(Option<u32>, Option<u32>)], start: usize) -> (u32, u32) {
    let mut old = hunk.old_start;
    let mut new = hunk.new_start;
    for (o, nw) in &numbers[..start] {
        if o.is_some() {
            old += 1;
        }
        if nw.is_some() {
            new += 1;
        }
    }
    (old, new)
}

/// The node and line index a file line sits at, among a file's hunk nodes.
pub fn locate(n: u32, index: usize, file: &File, side: &str, line: u32) -> Option<(String, u32)> {
    for (key, node) in hunk_nodes(n, index, file, "") {
        let (mut old, mut new) = (
            node["old_start"].as_u64()? as u32,
            node["new_start"].as_u64()? as u32,
        );
        for (i, entry) in node["lines"].as_array()?.iter().enumerate() {
            let op = entry[0].as_str()?;
            let here = match op {
                "+" => (None, Some(new)),
                "-" => (Some(old), None),
                _ => (Some(old), Some(new)),
            };
            if (side == "new" && here.1 == Some(line)) || (side == "old" && here.0 == Some(line)) {
                return Some((key, i as u32));
            }
            if here.0.is_some() {
                old += 1;
            }
            if here.1.is_some() {
                new += 1;
            }
        }
    }
    None
}

/// What a change page needs of one revision: its files and which were
/// marked generated.
pub struct Rendered {
    pub files: Vec<File>,
    pub generated: Vec<bool>,
    /// Commits on a remote, which link to it.
    pub linked: Vec<bool>,
}

fn size(value: &Value) -> usize {
    serde_json::to_string(value).map_or(0, |text| text.len())
}

fn item(change: &Change, n: u32, path: &str) -> String {
    format!("change {} r{n} · {path}", change.id)
}

fn file_node(change: &Change, n: u32, index: usize, file: &File, generated: bool) -> Value {
    let mut node = json!({"kind": "diff_file", "path": file.path, "status": file.status.word(),
        "add": file.add, "del": file.del, "children": [],
        "mark": {"item": item(change, n, &file.path)}});
    if let Some(old) = &file.old_path {
        node["old_path"] = json!(old);
    }
    if let Some(reason) = diff::collapsed(file, generated, LARGE) {
        node["collapsed"] = json!(true);
        node["reason"] = json!(reason);
    }
    let _ = index;
    node
}

fn thread_node(thread: &Thread, file_key: &str, inline: bool) -> Value {
    let anchor = match &thread.at {
        Some((node, line)) if inline => json!({"node": node, "line": line}),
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

/// A change at revision `n`, as page `page`.
pub fn change(
    page: &str,
    change: &Change,
    n: u32,
    rendered: &Rendered,
    threads: &Threads,
    forge: Option<&str>,
    context: &Context,
) -> Value {
    let revision = change.revision(n).expect("a revision the caller found");
    let latest = change.latest().map_or(n, |r| r.n);
    let mut nodes = Map::new();
    let branch = change.branch.as_deref().unwrap_or("fixed range");
    let state = state_span(change);
    let subtitle = format!(
        "{} · {branch} → {} · {} · r{n}{}",
        context.title(change),
        change.base,
        state["text"].as_str().unwrap_or_default(),
        if latest > 1 {
            format!(" of {latest}")
        } else {
            String::new()
        }
    );
    let mut trailing = Vec::new();
    if let Some(pr) = &change.pr {
        nodes.insert(
            "pr".into(),
            json!({"kind": "button", "label": format!("PR #{}", pr.number), "icon": {"symbol": "git"},
                "style": "secondary", "on": {"url": pr.url}}),
        );
        trailing.push("pr");
    }
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": change.title, "subtitle": subtitle, "trailing": trailing}),
    );
    let mut top: Vec<String> = vec!["head".into()];
    if n < latest {
        nodes.insert(
            "newer".into(),
            json!({"kind": "notice", "kicker": format!("r{latest} is newer"), "tone": "accent",
                "text": "This is an earlier revision of the change", "on": {"page": change_page(&change.id, Some(latest))}}),
        );
        top.push("newer".into());
    }
    if let Some(merged) = &change.merged {
        let text = match merged.how.as_str() {
            "ancestor" => format!("Merged into {}", change.base),
            "rebased" => format!("Merged into {}, rebased", change.base),
            "pr" => format!(
                "Merged through pull request #{}",
                change.pr.as_ref().map_or(0, |pr| pr.number)
            ),
            "squashed" => format!("Merged into {}, squashed", change.base),
            _ => format!(
                "{} of {} commits are in {}",
                merged.landed,
                revision.commits.len(),
                change.base
            ),
        };
        nodes.insert(
            "merged".into(),
            json!({"kind": "notice", "kicker": "Merged", "tone": "ok", "text": text}),
        );
        top.push("merged".into());
    } else if change.branch_gone && change.state == State::Open {
        nodes.insert(
            "gone".into(),
            json!({"kind": "notice", "kicker": "Branch gone", "tone": "alarm",
                "text": format!("{branch} no longer exists; its revisions stay here")}),
        );
        top.push("gone".into());
    }
    if change.revisions.len() > 1 {
        let mut keys = Vec::new();
        for r in change.revisions.iter().rev() {
            let key = format!("rev:{}", r.n);
            let mut row = json!({"kind": "row", "title": format!("r{}", r.n),
                "spans": [{"text": plural(r.commits.len(), "commit", "commits"), "faint": true},
                    {"text": format!("+{} −{}", r.add, r.del), "mono": true},
                    {"time": r.seen_ms, "style": "age"}]});
            if r.n == n {
                row["tone"] = json!("accent");
                row["kicker"] = json!("Showing");
            } else {
                row["on"] = json!({"page": change_page(&change.id, Some(r.n))});
            }
            nodes.insert(key.clone(), row);
            keys.push(key);
        }
        nodes.insert(
            "revisions".into(),
            json!({"kind": "list", "title": "Revisions", "children": keys}),
        );
        top.push("revisions".into());
    }
    let mut commit_keys = Vec::new();
    for (i, commit) in revision.commits.iter().enumerate().rev() {
        let key = format!("commit:{}", commit.sha);
        let mut row = json!({"kind": "row", "title": commit.subject,
            "spans": [{"text": commit.sha[..commit.sha.len().min(8)], "mono": true},
                {"time": commit.time_ms, "style": "age"}]});
        if let Some(base) = forge
            && rendered.linked.get(i).copied().unwrap_or(false)
        {
            row["on"] = json!({"url": format!("{base}/commit/{}", commit.sha)});
        }
        nodes.insert(key.clone(), row);
        commit_keys.push(key);
    }
    nodes.insert(
        "commits".into(),
        json!({"kind": "list", "title": plural(revision.commits.len(), "commit", "commits"),
            "children": commit_keys, "empty": "No commits"}),
    );
    top.push("commits".into());
    let shown = rendered.files.len().min(MAX_FILES);
    let mut entries = Vec::new();
    let mut spent: usize = nodes.values().map(size).sum();
    let mut file_keys = Vec::new();
    for (index, file) in rendered.files.iter().enumerate().take(shown) {
        let key = format!("f:{n}:{index}");
        entries.push(
            json!({"path": file.path, "status": file.status.word(), "add": file.add,
            "del": file.del, "node": key}),
        );
        let mut node = file_node(
            change,
            n,
            index,
            file,
            rendered.generated.get(index).copied().unwrap_or(false),
        );
        let hunks = hunk_nodes(n, index, file, &item(change, n, &file.path));
        let cost: usize = hunks.iter().map(|(k, v)| size(v) + k.len()).sum();
        let inline = spent + cost <= BUDGET;
        let mut children = Vec::new();
        if inline {
            for (hunk_key, hunk) in hunks {
                spent += size(&hunk) + hunk_key.len();
                children.push(hunk_key.clone());
                nodes.insert(hunk_key, hunk);
            }
        } else {
            node["collapsed"] = json!(true);
            node["reason"] = json!("large");
            node["on"] = json!({"page": format!("file-{}-r{n}-{index}", change.id)});
        }
        for thread in threads.iter().filter(|t| t.file == index) {
            let value = thread_node(thread, &key, inline);
            let thread_key = format!("t:{}", thread.key);
            children.push(thread_key.clone());
            nodes.insert(thread_key, value);
        }
        node["children"] = json!(children);
        spent += size(&node);
        nodes.insert(key.clone(), node);
        file_keys.push(key);
    }
    if rendered.files.len() > shown {
        nodes.insert(
            "more".into(),
            json!({"kind": "text", "style": "caption",
                "text": format!("{} more files", rendered.files.len() - shown)}),
        );
        file_keys.push("more".into());
    }
    nodes.insert(
        "tree".into(),
        json!({"kind": "file_tree", "entries": entries, "show": "wide"}),
    );
    nodes.insert(
        "files".into(),
        json!({"kind": "stack", "axis": "column", "children": file_keys}),
    );
    if !rendered.files.is_empty() {
        top.push("tree".into());
    }
    top.push("files".into());
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top, "chat_key": change.owner}),
    );
    json!({"page": page, "title": change.title, "root": "top", "nodes": nodes})
}

/// One file of a change too large for its page.
pub fn file(
    page: &str,
    change: &Change,
    n: u32,
    index: usize,
    file: &File,
    threads: &Threads,
) -> Value {
    let mut nodes = Map::new();
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": file.path,
            "subtitle": format!("{} · r{n} · +{} −{}", change.title, file.add, file.del)}),
    );
    let key = format!("f:{n}:{index}");
    let mut node = file_node(change, n, index, file, false);
    node.as_object_mut().map(|o| o.remove("collapsed"));
    let mut children = Vec::new();
    let mut spent = 0;
    for (hunk_key, hunk) in hunk_nodes(n, index, file, &item(change, n, &file.path)) {
        spent += size(&hunk);
        if spent > FILE_BUDGET {
            nodes.insert(
                "toolarge".into(),
                json!({"kind": "notice", "kicker": "Too large", "tone": "muted",
                    "text": "The rest of this file is too large to show here"}),
            );
            children.push("toolarge".to_owned());
            break;
        }
        children.push(hunk_key.clone());
        nodes.insert(hunk_key, hunk);
    }
    for thread in threads.iter().filter(|t| t.file == index) {
        let thread_key = format!("t:{}", thread.key);
        children.push(thread_key.clone());
        let inline = thread
            .at
            .as_ref()
            .is_some_and(|(node, _)| nodes.contains_key(node));
        nodes.insert(thread_key, thread_node(thread, &key, inline));
    }
    node["children"] = json!(children);
    nodes.insert(key.clone(), node);
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": ["head", key], "chat_key": change.owner}),
    );
    json!({"page": page, "title": file.path, "root": "top", "nodes": nodes})
}

/// The nav entry and the chat menu's.
pub fn contributions(open_comments: usize) -> Value {
    json!([
        {"id": CHANGES, "slot": "nav", "label": "Changes", "icon": {"symbol": "git"},
            "modes": ["advanced"], "order": 20, "badge": open_comments, "on": {"page": CHANGES}},
        {"id": "chat_changes", "slot": "chat_menu", "label": "Changes", "icon": {"symbol": "git"},
            "on": {"action": "chat_changes"}},
    ])
}

/// Whether a comment counts as open on the nav.
pub fn counts(change: &Change) -> bool {
    change
        .comments
        .iter()
        .any(|comment| comment.state == CommentState::Open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ids_read_back() {
        assert_eq!(wanted("changes"), Some(Wanted::Changes));
        assert_eq!(
            wanted("change-ab12cd34"),
            Some(Wanted::Change("ab12cd34".into(), None))
        );
        assert_eq!(
            wanted("change-ab12cd34-r3"),
            Some(Wanted::Change("ab12cd34".into(), Some(3)))
        );
        assert_eq!(
            wanted("file-ab12cd34-r3-7"),
            Some(Wanted::File("ab12cd34".into(), 3, 7))
        );
        assert_eq!(wanted("agent-0011"), Some(Wanted::Agent("0011".into())));
        assert_eq!(wanted("change-x-y"), None);
        assert_eq!(wanted("other"), None);
    }

    #[test]
    fn long_hunks_split_into_nodes_under_the_bound_and_lines_locate() {
        let long = "x".repeat(900);
        let file = File {
            path: "a.rs".into(),
            old_path: None,
            status: diff::Status::Modified,
            add: 60,
            del: 0,
            hunks: vec![Hunk {
                header: "fn a()".into(),
                old_start: 5,
                new_start: 5,
                lines: std::iter::once((' ', "ctx".to_owned()))
                    .chain((0..60).map(|_| ('+', long.clone())))
                    .collect(),
            }],
        };
        let nodes = hunk_nodes(2, 0, &file, "item");
        assert!(nodes.len() > 1);
        assert!(nodes.iter().all(|(_, node)| size(node) < 16 * 1024));
        assert!(nodes[0].1.get("header").is_some());
        assert!(nodes[1].1.get("header").is_none());
        let second_start = nodes[1].1["new_start"].as_u64().unwrap() as u32;
        let (key, line) = locate(2, 0, &file, "new", second_start).unwrap();
        assert_eq!((key.as_str(), line), ("h:2:0:0:1", 0));
        assert_eq!(
            locate(2, 0, &file, "new", 5).unwrap(),
            ("h:2:0:0:0".into(), 0)
        );
        assert_eq!(nodes[0].1["mark"]["labels"][1], "new 6");
    }
}
