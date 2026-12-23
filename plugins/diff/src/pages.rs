//! The pages (docs/dev/plans/diff-plugin.md, "Pages and slots"): every
//! change, one agent's, one team's, and a change at one revision with its
//! commits, files, hunks, and the owner's comment threads. Pages are data
//! the apps draw; marks on hunks and files come back as page marks.

use crate::store::{Change, CommentState, State};
use crate::views::View;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

/// The page of every change, and the nav contribution's id.
pub const CHANGES: &str = "changes";
/// More changed lines than this start collapsed.
pub const LARGE: u32 = 1000;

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

/// A change's Commits at revision `n`; `None` for its latest.
pub fn commits_page(id: &str, n: Option<u32>) -> String {
    match n {
        Some(n) => format!("commits-{id}-r{n}"),
        None => format!("commits-{id}"),
    }
}

/// What a list page id names; a change's views are `build`'s.
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted {
    Changes,
    Agent(String),
    Team(String),
}

pub fn wanted(page: &str) -> Option<Wanted> {
    if page == CHANGES {
        return Some(Wanted::Changes);
    }
    if let Some(hash) = page.strip_prefix("agent-") {
        return Some(Wanted::Agent(hash.to_owned()));
    }
    page.strip_prefix("team-")
        .map(|hash| Wanted::Team(hash.to_owned()))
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
    /// The changes' conversations that were deleted, and don't run again.
    pub deleted: HashSet<String>,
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
    match change.state {
        State::Open if change.merged.as_ref().is_some_and(|m| m.how == "partial") => {
            json!({"text": "Partly merged"})
        }
        State::Open if change.branch_gone => json!({"text": "Branch gone", "tone": "alarm"}),
        State::Open => json!({"text": "Open"}),
        State::Merged => json!({"text": "Merged", "tone": "ok"}),
        State::Closed => json!({"text": "Closed", "tone": "muted"}),
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The open changes of deleted chats, by whether their branch is gone.
pub struct OfDeleted<'a> {
    pub gone: Vec<&'a Change>,
    pub there: Vec<&'a Change>,
}

/// The facet they carry, and its values.
const CHAT: &str = "chat";
const GONE: &str = "gone";
const THERE: &str = "there";

impl<'a> OfDeleted<'a> {
    pub fn read(all: &'a BTreeMap<String, Change>, context: &Context) -> Self {
        let (gone, there) = all
            .values()
            .filter(|change| of_deleted(change, context))
            .partition(|change| change.branch_gone);
        Self { gone, there }
    }

    fn count(&self) -> usize {
        self.gone.len() + self.there.len()
    }

    /// Names exactly these changes, so an answer to an older list closes none.
    pub fn set(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        for (value, list) in [(GONE, &self.gone), (THERE, &self.there)] {
            hasher.update(value);
            list.iter().for_each(|change| hasher.update(&change.id));
        }
        let digest = hasher.finalize();
        digest[..6].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The button that lists them, and beside it, over that list, the one that
    /// closes them, saying how many of each first.
    fn nodes(&self) -> [(String, Value); 3] {
        let (gone, there, all) = (self.gone.len(), self.there.len(), self.count());
        let changes = |count| plural(count, "change", "changes");
        let list = json!({"kind": "button", "label": format!("{all} from deleted chats"),
            "style": "secondary", "on": {"filter": {"state": ["open"], (CHAT): [GONE, THERE],
                "project": [], "agent": []}}});
        let set = self.set();
        let mut text = Vec::new();
        if gone > 0 {
            text.push(format!("Branch gone: {}.", changes(gone)));
        }
        if there > 0 {
            text.push(format!(
                "Branch still there, or not known: {}, which may hold work that is not merged.",
                changes(there)
            ));
        }
        let choice = |label: String, close: &str| {
            json!({"label": label, "on": {"action": "close_deleted",
                "args": {"set": set, "close": close}}})
        };
        let mut choices = Vec::new();
        if gone > 0 && there > 0 {
            choices.push(choice(format!("Close the {gone} with no branch"), GONE));
        }
        choices.push(choice(
            if all == 1 {
                "Close it".into()
            } else {
                format!("Close all {all}")
            },
            "all",
        ));
        let close = json!({"kind": "button", "label": format!("Close {}…", changes(all)),
            "style": "secondary", "only": {(CHAT): [GONE, THERE]},
            "ask": {"title": format!("Close {} from deleted chats?", changes(all)),
                "text": text.join(" "),
                "note": "This counts every project. No branch, work tree or commit is deleted. A closed change can't be opened again; it stays listed under Closed.",
                "cancel": "Cancel", "choices": choices}});
        // Keyed by what it closes: another set is another button.
        let (list_key, close_key) = ("deleted-list", format!("close:{set}"));
        let row = json!({"kind": "stack", "axis": "row", "children": [list_key, close_key]});
        [
            ("deleted".into(), row),
            (list_key.into(), list),
            (close_key, close),
        ]
    }
}

/// An open change whose chat was deleted.
pub fn of_deleted(change: &Change, context: &Context) -> bool {
    change.state == State::Open && context.deleted.contains(&change.owner)
}

/// A change's row in a list.
fn row(change: &Change, context: &Context) -> Value {
    let latest = change.latest();
    let title = context.title(change);
    let branch = change.branch.as_deref().unwrap_or("fixed range");
    // What matters most first: a narrow row cuts its end.
    let mut spans = vec![state_span(change)];
    let open = change.open_comments();
    if open > 0 {
        spans.push(json!({"text": plural(open, "comment", "comments"), "tone": "ask"}));
    }
    let deleted = of_deleted(change, context);
    if deleted {
        spans.push(json!({"text": "Chat deleted", "faint": true}));
    }
    if !title.is_empty() && title != change.title {
        spans.push(json!({"text": title, "faint": true}));
    }
    spans.push(json!({"text": branch, "faint": true}));
    if let Some(latest) = latest {
        spans.push(json!({"text": format!("+{} −{}", latest.add, latest.del), "mono": true}));
    }
    spans.push(json!({"time": change.active_ms.max(change.created_ms), "style": "age"}));
    let mut row = json!({
        "kind": "row",
        "title": change.title,
        "spans": spans,
        "project": {"name": change.project},
        "on": {"page": change_page(&change.id, latest.map(|r| r.n))},
        "facets": {"project": [change.project], "agent": [change.owner], "state": [change.state.word()]},
        "search": [change.title, branch, title, change.project],
    });
    if deleted {
        row["facets"][CHAT] = json!([if change.branch_gone { GONE } else { THERE }]);
    }
    row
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
    let deleted = OfDeleted::read(all, context);
    let mut top = vec![json!("head"), json!("filters")];
    if deleted.count() > 0 {
        top.push(json!("deleted"));
        nodes.extend(deleted.nodes());
    }
    // The projects and agents of the most recently active changes first, as many as
    // the worker's node bound holds; the rest are found by searching their names.
    let mut seen = HashSet::new();
    let projects: Vec<Value> = list
        .iter()
        .filter(|c| seen.insert(c.project.as_str()))
        .map(|c| json!({"value": c.project, "label": c.project, "project": {"name": c.project}}))
        .collect();
    let mut seen = HashSet::new();
    let agents: Vec<Value> = list
        .iter()
        .filter(|c| seen.insert(c.owner.as_str()))
        .map(|c| json!({"value": c.owner, "label": context.title(c)}))
        .collect();
    let projects = within(projects, FILTER_BYTES / 3);
    let used = json_len(&Value::Array(projects.clone()));
    let agents = within(agents, FILTER_BYTES.saturating_sub(used));
    let mut facets = vec![
        json!({"id": "state", "label": "State", "style": "chips", "options": [
            {"value": "open", "label": "Open"}, {"value": "merged", "label": "Merged"},
            {"value": "closed", "label": "Closed"}]}),
        json!({"id": "project", "label": "Project", "style": "menu", "options": by_label(projects)}),
        json!({"id": "agent", "label": "Agent", "style": "menu", "options": by_label(agents)}),
    ];
    if deleted.count() > 0 {
        facets.push(
            json!({"id": CHAT, "label": "Chat", "style": "menu", "options": [
            {"value": GONE, "label": "Deleted, branch gone"}, {"value": THERE, "label": "Deleted, branch there or not known"}]}),
        );
    }
    nodes.insert(
        "filters".into(),
        json!({"kind": "filter_bar", "facets": facets}),
    );
    // The most recent changes, in lists each within the node bound, as many as the
    // page's bound on nodes holds; older ones are in `vendetta diff list`.
    let shown = list.len().min(MOST_ROWS);
    let keys = rows(&mut nodes, &list[..shown], context);
    for (index, chunk) in keys.chunks(ROWS_PER_LIST).enumerate() {
        let key = if index == 0 {
            "list".to_owned()
        } else {
            format!("list:{index}")
        };
        let mut node = json!({"kind": "list", "children": chunk});
        if index == 0 {
            node["empty"] = json!("No changes yet");
        }
        nodes.insert(key.clone(), node);
        top.push(json!(key));
    }
    if keys.is_empty() {
        nodes.insert(
            "list".into(),
            json!({"kind": "list", "children": [], "empty": "No changes yet"}),
        );
        top.push(json!("list"));
    }
    if list.len() > shown {
        nodes.insert(
            "older".into(),
            json!({"kind": "text", "style": "caption", "text": format!(
                "{} older changes are not listed here: `vendetta diff list` shows them all.",
                list.len() - shown)}),
        );
        top.push(json!("older"));
    }
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"page": CHANGES, "title": "Changes", "root": "top", "nodes": nodes})
}

/// The worker's bound on one node's JSON (`crates/plugins/src/ui.rs`), less room for the
/// filter bar's own fields.
const FILTER_BYTES: usize = 16 * 1024 - 1024;
/// Rows in one list node: each key is at most about 20 bytes, well within the bound.
const ROWS_PER_LIST: usize = 500;
/// Changes listed on the page, within the worker's bound of 4000 nodes a page.
const MOST_ROWS: usize = 3000;

fn json_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// The options, in their order, as many as fit in `budget` bytes of JSON.
fn within(options: Vec<Value>, budget: usize) -> Vec<Value> {
    let mut used = 2;
    options
        .into_iter()
        .take_while(|option| {
            used += json_len(option) + 1;
            used <= budget
        })
        .collect()
}

/// Options in a menu, by their labels.
fn by_label(mut options: Vec<Value>) -> Vec<Value> {
    options.sort_by(|a, b| {
        a["label"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase()
            .cmp(&b["label"].as_str().unwrap_or_default().to_lowercase())
    });
    options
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

/// A change's state in words, as its header says it.
pub fn state_words(change: &Change) -> String {
    state_span(change)["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// What a change's Branch view says first: a newer revision, merged, or gone.
pub fn change_notices(change: &Change, n: u32, latest: u32) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = newer_notice(change, n, latest, View::Branch)
        .into_iter()
        .collect();
    let commits = change.revision(n).map_or(0, |r| r.commit_count() as usize);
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
                "{} of {commits} commits are in {}",
                merged.landed, change.base
            ),
        };
        out.push((
            "merged".into(),
            json!({"kind": "notice", "kicker": "Merged", "tone": "ok", "text": text}),
        ));
    } else if change.branch_gone && change.state == State::Open {
        let branch = change.branch.as_deref().unwrap_or("fixed range");
        out.push((
            "gone".into(),
            json!({"kind": "notice", "kicker": "Branch gone", "tone": "alarm",
            "text": format!("{branch} no longer exists; its revisions stay here")}),
        ));
    }
    out
}

/// Viewing an earlier revision: a notice saying which is newer, opening the
/// same view of it.
pub fn newer_notice(change: &Change, n: u32, latest: u32, view: View) -> Option<(String, Value)> {
    if n >= latest {
        return None;
    }
    let page = match view {
        View::Commits => commits_page(&change.id, Some(latest)),
        _ => change_page(&change.id, Some(latest)),
    };
    Some((
        "newer".into(),
        json!({"kind": "notice", "kicker": format!("r{latest} is newer"), "tone": "accent",
        "text": "This is an earlier revision of the change", "on": {"page": page}}),
    ))
}

/// The revisions to pick from, newest first, the one shown selected; none
/// for a change of one revision. Each opens the same view of its revision.
pub fn revision_picker(change: &Change, n: u32, view: View) -> Option<Value> {
    if change.revisions.len() < 2 {
        return None;
    }
    let latest = change.latest().map_or(0, |r| r.n);
    let options: Vec<Value> = change
        .revisions
        .iter()
        .rev()
        .map(|r| {
            let mut label = format!("Revision {}", r.n);
            if r.n == latest {
                label.push_str(" · latest");
            }
            let mut option = json!({"label": label,
                "spans": [{"text": plural(r.commit_count() as usize, "commit", "commits"), "faint": true},
                    {"text": format!("+{} −{}", r.add, r.del), "mono": true},
                    {"time": r.seen_ms, "style": "age"}]});
            if r.n == n {
                option["selected"] = json!(true);
            } else {
                let page = match view {
                    View::Commits => commits_page(&change.id, Some(r.n)),
                    _ => change_page(&change.id, Some(r.n)),
                };
                option["on"] = json!({"page": page});
            }
            option
        })
        .collect();
    Some(json!({"kind": "picker", "label": "Revision", "options": options}))
}

/// The nav entry and the chat menu's.
pub fn contributions(open_comments: usize) -> Value {
    json!([
        {"id": CHANGES, "slot": "nav", "label": "Changes", "icon": {"symbol": "git"},
            "order": 20, "badge": open_comments, "on": {"page": CHANGES}},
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

    /// `count` changes, each by its own agent in one of a hundred projects, with long
    /// conversation keys and titles as the owner's agents have.
    fn many(count: usize) -> (BTreeMap<String, Change>, Context) {
        let mut changes = BTreeMap::new();
        let mut context = Context::default();
        for n in 0..count {
            let owner =
                format!("vendetta:conversation:v1/6:claude/36:{n:08}-aaaa-bbbb-cccc-dddddddddddd");
            context.people.insert(
                owner.clone(),
                Who {
                    title: format!("Agent number {n} working on the long-named feature"),
                    project: format!("project-{}", n % 100),
                },
            );
            let change: Change = serde_json::from_value(json!({
                "id": format!("{n:08x}"), "title": format!("Change {n}"),
                "repo": {"common": "/r/.git", "top": "/r"}, "branch": format!("branch-{n}"),
                "base": "main", "owner": owner, "project": format!("project-{}", n % 100),
                "created_ms": n as i64, "state": if n % 3 == 0 { "open" } else { "merged" },
                "revisions": [], "comments": []}))
            .unwrap();
            changes.insert(change.id.clone(), change);
        }
        (changes, context)
    }

    #[test]
    fn the_changes_page_stays_within_the_worker_s_bounds_however_many_changes() {
        // Enough agents to put the filter bar well past 16 KiB before it was bounded.
        let (changes, context) = many(400);
        let page = super::changes(&changes, &context);
        let nodes = page["nodes"].as_object().unwrap();
        for (key, node) in nodes {
            let size = serde_json::to_vec(node).unwrap().len();
            assert!(size <= 16 * 1024, "node {key} is {size} bytes");
        }
        assert!(nodes.len() <= 4000);
        // The most recently active agents' options are kept, sorted by label.
        let agents = page["nodes"]["filters"]["facets"][2]["options"]
            .as_array()
            .unwrap();
        assert!(agents.len() > 20 && agents.len() < 400, "{}", agents.len());
        assert!(
            agents
                .iter()
                .any(|o| o["label"] == "Agent number 399 working on the long-named feature")
        );
        let labels: Vec<String> = agents
            .iter()
            .map(|o| o["label"].as_str().unwrap().to_lowercase())
            .collect();
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(labels, sorted);
        // Every change is listed, its agent found by search.
        let listed: usize = nodes
            .iter()
            .filter(|(key, node)| key.starts_with("list") && node["kind"] == "list")
            .map(|(_, node)| node["children"].as_array().unwrap().len())
            .sum();
        assert_eq!(listed, 400);
        assert!(
            nodes["c:00000000"]["search"]
                .to_string()
                .contains("Agent number 0 working")
        );
    }

    #[test]
    fn a_page_of_thousands_of_changes_lists_the_newest_and_says_where_the_rest_are() {
        let (changes, context) = many(3500);
        let page = super::changes(&changes, &context);
        let nodes = page["nodes"].as_object().unwrap();
        assert!(nodes.len() <= 4000, "{} nodes", nodes.len());
        for (key, node) in nodes {
            assert!(
                serde_json::to_vec(node).unwrap().len() <= 16 * 1024,
                "{key}"
            );
        }
        assert!(
            nodes["older"]["text"]
                .as_str()
                .unwrap()
                .starts_with("500 older changes")
        );
    }

    #[test]
    fn list_page_ids_read_back() {
        assert_eq!(wanted("changes"), Some(Wanted::Changes));
        assert_eq!(wanted("agent-0011"), Some(Wanted::Agent("0011".into())));
        assert_eq!(wanted("team-0011"), Some(Wanted::Team("0011".into())));
        assert_eq!(wanted("change-ab12cd34"), None);
        assert_eq!(wanted("other"), None);
    }
}
