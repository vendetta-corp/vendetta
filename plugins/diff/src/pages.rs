//! The pages (docs/dev/plans/diff-plugin.md, "Pages and slots"): every
//! change, one agent's, one team's, and a change at one revision with its
//! commits, files, hunks, and the owner's comment threads. Pages are data
//! the apps draw; marks on hunks and files come back as page marks.

use crate::store::{Change, CommentState, State};
use crate::views::View;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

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
}

impl Context {
    pub fn title_of<'a>(&'a self, change: &'a Change) -> &'a str {
        self.title(change)
    }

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
    let title = context.title(change);
    let branch = change.branch.as_deref().unwrap_or("fixed range");
    let mut spans = vec![json!({"text": branch, "faint": true}), state_span(change)];
    if let Some(latest) = latest {
        spans.push(json!({"text": format!("+{} −{}", latest.add, latest.del), "mono": true}));
    }
    let open = change.open_comments();
    if open > 0 {
        spans.push(json!({"text": plural(open, "comment", "comments"), "tone": "ask"}));
    }
    spans.push(json!({"time": change.active_ms.max(change.created_ms), "style": "age"}));
    json!({
        "kind": "row",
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
    let commits = change.revision(n).map_or(0, |r| r.commits.len());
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
                "spans": [{"text": plural(r.commits.len(), "commit", "commits"), "faint": true},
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
    fn list_page_ids_read_back() {
        assert_eq!(wanted("changes"), Some(Wanted::Changes));
        assert_eq!(wanted("agent-0011"), Some(Wanted::Agent("0011".into())));
        assert_eq!(wanted("team-0011"), Some(Wanted::Team("0011".into())));
        assert_eq!(wanted("change-ab12cd34"), None);
        assert_eq!(wanted("other"), None);
    }
}
