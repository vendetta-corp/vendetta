//! The forges page and each item's page (docs/dev/forges.md, "Page").

use serde_json::{Value, json};
use std::collections::BTreeMap;
use vendetta_forge::{Checks, Item, ItemKind, ItemState, PullStatus, RepoId, Review};

pub const PAGE: &str = "forges";
pub const ITEM_PREFIX: &str = "item-";
/// At most this many rows, open items first: a page holds at most 4,000 nodes.
pub const MAX_ROWS: usize = 1500;
/// The Label facet offers the most used labels, at most this many.
pub const MAX_LABELS: usize = 30;

/// What the page is built from.
pub struct View<'a> {
    pub items: Vec<&'a Item>,
    /// Each repo's Vendetta project, when one of its folders has it as a remote.
    pub projects: &'a BTreeMap<RepoId, String>,
    /// The login on each host, for `mine`.
    pub accounts: &'a BTreeMap<String, String>,
    /// A sentence per host or repo that failed, for the notices.
    pub problems: Vec<(String, String)>,
}

/// A page id for an item: stable across restarts, short, a lowercase word.
pub fn item_page(item: &Item) -> String {
    // FNV-1a: no dependency, and collisions only cost a wrong page id.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in item.key().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{ITEM_PREFIX}{hash:016x}")
}

fn node_key(item: &Item) -> String {
    format!("item:{}", item.key())
}

pub fn contributions(open: usize) -> Value {
    json!([{"id": PAGE, "slot": "nav", "label": "Issues", "icon": {"symbol": "list"},
        "badge": open, "order": 20, "on": {"page": PAGE}}])
}

fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Issue => "Issues",
        ItemKind::Pull => "Pull requests",
    }
}

fn state_label(state: ItemState) -> &'static str {
    match state {
        ItemState::Open => "Open",
        ItemState::Closed => "Closed",
        ItemState::Merged => "Merged",
    }
}

/// An open pull's CI and review as spans: words with a tone.
fn status_spans(status: &PullStatus) -> Vec<Value> {
    let mut spans = Vec::new();
    match status.checks {
        Some(Checks::Passed) => spans.push(json!({"text": "Checks passed", "tone": "ok"})),
        Some(Checks::Failed) => spans.push(json!({"text": "Checks failed", "tone": "alarm"})),
        Some(Checks::Pending) => spans.push(json!({"text": "Checks running", "faint": true})),
        None => {}
    }
    match status.review {
        Some(Review::Approved) => spans.push(json!({"text": "Approved", "tone": "ok"})),
        Some(Review::ChangesRequested) => {
            spans.push(json!({"text": "Changes requested", "tone": "alarm"}));
        }
        Some(Review::Required) => spans.push(json!({"text": "Review required", "tone": "ask"})),
        None => {}
    }
    spans
}

fn row(item: &Item, project: Option<&String>, account: Option<&str>) -> Value {
    let mut spans = vec![json!({"text": item.kind_word(), "tone": "accent"})];
    if item.draft {
        spans.push(json!({"text": "Draft", "faint": true}));
    }
    if item.state != ItemState::Open {
        spans.push(json!({"text": state_label(item.state), "tone": "muted"}));
    }
    if let Some(status) = &item.status {
        spans.extend(status_spans(status));
    }
    spans.push(json!({"text": item.author, "faint": true}));
    spans.push(json!({"time": item.updated_ms, "style": "age"}));
    let mut facets = json!({
        "kind": [item.kind.as_str()],
        "state": [item.state.as_str()],
        "mine": item.mine(account),
        "label": item.labels,
    });
    let mut node = json!({
        "kind": "row",
        "kicker": format!("{} {}", item.repo.path, item.reference()),
        "title": item.title,
        "spans": spans,
        "search": [item.title, item.repo.path, item.reference(), item.author],
        "on": {"page": item_page(item)},
    });
    if let Some(project) = project {
        facets["project"] = json!([project]);
        node["project"] = json!({"name": project});
    }
    if item.state != ItemState::Open {
        node["tone"] = json!("muted");
    }
    node["facets"] = facets;
    node
}

/// The list page, and how many open items are the owner's (the badge).
pub fn build(view: &View) -> (Value, usize) {
    let mut nodes = serde_json::Map::new();
    let mut open = Vec::new();
    let mut closed = Vec::new();
    let mut mine = 0;
    let mut items = view.items.clone();
    items.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then(a.key().cmp(&b.key())));
    let mut projects: Vec<&String> = Vec::new();
    let mut labels: BTreeMap<&str, usize> = BTreeMap::new();
    // Open first, so a cut drops the oldest closed items.
    items.sort_by_key(|item| item.state != ItemState::Open);
    for item in &items {
        let key = node_key(item);
        if nodes.len() >= MAX_ROWS {
            break;
        }
        if nodes.contains_key(&key) {
            continue;
        }
        let project = view.projects.get(&item.repo);
        if let Some(project) = project
            && !projects.contains(&project)
        {
            projects.push(project);
        }
        for label in &item.labels {
            *labels.entry(label.as_str()).or_default() += 1;
        }
        let account = view.accounts.get(&item.repo.host).map(String::as_str);
        if item.state == ItemState::Open {
            if !item.mine(account).is_empty() {
                mine += 1;
            }
            open.push(key.clone());
        } else {
            closed.push(key.clone());
        }
        nodes.insert(key, row(item, project, account));
    }
    projects.sort();
    let mut labels: Vec<(&str, usize)> = labels.into_iter().collect();
    labels.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    labels.truncate(MAX_LABELS);
    labels.sort_by_key(|(label, _)| label.to_lowercase());
    let chips = |values: &[(&str, &str)]| -> Vec<Value> {
        values
            .iter()
            .map(|(value, label)| json!({"value": value, "label": label}))
            .collect()
    };
    let subtitle = match (open.len(), mine) {
        (0, _) => "Nothing open".to_owned(),
        (open, 0) => format!("{open} open"),
        (open, mine) => format!("{open} open · {mine} yours"),
    };
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column",
        "children": ["head", "filters", "notices", "open", "closed"]}),
    );
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Issues and pull requests",
        "subtitle": subtitle, "search": true, "search_label": "Search issues and pull requests",
        "trailing": ["refresh"]}),
    );
    nodes.insert(
        "refresh".into(),
        json!({"kind": "button", "label": "Refresh",
        "style": "ghost", "on": {"action": "refresh"}}),
    );
    nodes.insert("filters".into(), json!({"kind": "filter_bar", "facets": [
        {"id": "project", "label": "Project", "style": "chips", "options": projects.iter()
            .map(|name| json!({"value": name, "label": name, "project": {"name": name}}))
            .collect::<Vec<_>>()},
        {"id": "kind", "label": "Kind", "style": "chips", "options":
            chips(&[("issue", kind_label(ItemKind::Issue)), ("pull", kind_label(ItemKind::Pull))])},
        {"id": "state", "label": "State", "style": "chips", "options":
            chips(&[("open", "Open"), ("closed", "Closed"), ("merged", "Merged")])},
        {"id": "mine", "label": "Role", "style": "chips", "options":
            chips(&[("assigned", "Assigned to me"), ("authored", "Opened by me"),
                ("review", "Review requested")])},
        {"id": "label", "label": "Label", "style": "menu", "options": labels.iter()
            .map(|(label, _)| json!({"value": label, "label": label}))
            .collect::<Vec<_>>()},
    ]}));
    let mut notices = Vec::new();
    for (i, (kicker, text)) in view.problems.iter().enumerate() {
        let key = format!("notice:{i}");
        nodes.insert(
            key.clone(),
            json!({"kind": "notice", "kicker": kicker, "text": text,
            "tone": "alarm", "on": {"navigate": {"settings": {}}}}),
        );
        notices.push(key);
    }
    nodes.insert(
        "notices".into(),
        json!({"kind": "list", "style": "notices", "children": notices}),
    );
    nodes.insert(
        "open".into(),
        json!({"kind": "list", "title": "Open",
        "empty": "Nothing open in your projects' repositories", "children": open}),
    );
    nodes.insert(
        "closed".into(),
        json!({"kind": "list",
        "title": "Closed in the last 30 days", "children": closed}),
    );
    (
        json!({"page": PAGE, "title": "Issues", "root": "top", "nodes": nodes}),
        mine,
    )
}

/// One item's page: what it is, and what the owner can do with it.
pub fn item(item: &Item, project: Option<&String>) -> Value {
    let draft = item.draft();
    let mut new_agent = json!({"draft": draft});
    if let Some(project) = project {
        new_agent["project"] = json!(project);
    }
    let mut meta = vec![format!("Opened by {}", item.author)];
    if !item.assignees.is_empty() {
        meta.push(format!("assigned to {}", item.assignees.join(", ")));
    }
    if !item.labels.is_empty() {
        meta.push(item.labels.join(", "));
    }
    if let Some(status) = &item.status {
        meta.extend(
            status_spans(status)
                .iter()
                .filter_map(|span| span["text"].as_str().map(str::to_owned)),
        );
    }
    json!({"page": item_page(item), "title": format!("{} {}", item.kind_word(), item.reference()),
        "root": "top", "nodes": {
        "top": {"kind": "stack", "axis": "column", "children": ["head", "meta", "actions"]},
        "head": {"kind": "header", "title": item.title, "subtitle": format!("{} {} in {} · {}",
            item.kind_word(), item.reference(), item.repo.path, state_label(item.state))},
        "meta": {"kind": "text", "style": "caption", "text": meta.join(" · ")},
        "actions": {"kind": "stack", "axis": "row",
            "children": ["new", "forward", "copy", "open"]},
        "new": {"kind": "button", "label": "New agent", "icon": {"symbol": "plus"},
            "style": "primary", "on": {"navigate": {"new_agent": new_agent}}},
        "forward": {"kind": "button", "label": "Send to agent", "style": "secondary",
            "on": {"navigate": {"forward": {"draft": draft}}}},
        "copy": {"kind": "button", "label": "Copy link", "style": "ghost",
            "on": {"copy": item.url}},
        "open": {"kind": "button", "label": "Open", "style": "ghost", "on": {"url": item.url}},
    }})
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_forge::{ForgeKind, fake::Fake};

    #[test]
    fn the_page_files_items_by_state_with_their_facets() {
        let fake = Fake::sample(
            ForgeKind::Gitlab,
            "gitlab.com",
            "me",
            &["me/app"],
            10 * 3_600_000,
        );
        let repo = fake.items[0].repo.clone();
        let projects = BTreeMap::from([(repo, "app".to_owned())]);
        let accounts = BTreeMap::from([("gitlab.com".to_owned(), "me".to_owned())]);
        let view = View {
            items: fake.items.iter().collect(),
            projects: &projects,
            accounts: &accounts,
            problems: vec![("gitlab.com".into(), "The token was refused".into())],
        };
        let (page, mine) = build(&view);
        let nodes = &page["nodes"];
        assert_eq!(nodes["open"]["children"].as_array().unwrap().len(), 4);
        assert_eq!(nodes["closed"]["children"].as_array().unwrap().len(), 2);
        assert_eq!(mine, 2, "authored #1, assigned #3");
        let mr = &nodes["item:gitlab.com/me/app:pull:2"];
        assert_eq!(mr["kicker"], "me/app !2");
        assert_eq!(mr["facets"]["project"], json!(["app"]));
        assert_eq!(mr["facets"]["kind"], json!(["pull"]));
        assert_eq!(nodes["filters"]["facets"][0]["options"][0]["value"], "app");
        assert_eq!(nodes["notices"]["children"], json!(["notice:0"]));
        assert!(mr["on"]["page"].as_str().unwrap().starts_with(ITEM_PREFIX));
        let labels = &nodes["filters"]["facets"][4];
        assert_eq!(labels["id"], "label");
        let values: Vec<&str> = labels["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["value"].as_str().unwrap())
            .collect();
        assert_eq!(values, ["bug", "docs", "network", "ui"]);
        assert_eq!(
            nodes["item:gitlab.com/me/app:issue:3"]["facets"]["label"],
            json!(["bug", "ui"])
        );
        let roles = &nodes["filters"]["facets"][3]["options"];
        assert_eq!(roles[2]["value"], "review");
    }

    #[test]
    fn open_pulls_show_their_ci_and_review_and_a_requested_review_is_mine() {
        let mut fake = Fake::sample(
            ForgeKind::Github,
            "github.com",
            "me",
            &["me/app"],
            10 * 3_600_000,
        );
        for item in &mut fake.items {
            item.status = fake
                .statuses
                .get(&(item.repo.path.clone(), item.number))
                .cloned();
        }
        let projects = BTreeMap::new();
        let accounts = BTreeMap::from([("github.com".to_owned(), "me".to_owned())]);
        let view = View {
            items: fake.items.iter().collect(),
            projects: &projects,
            accounts: &accounts,
            problems: vec![],
        };
        let (page, mine) = build(&view);
        let nodes = &page["nodes"];
        let texts = |key: &str| -> Vec<(String, String)> {
            nodes[key]["spans"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|span| {
                    Some((
                        span["text"].as_str()?.to_owned(),
                        span["tone"].as_str().unwrap_or("faint").to_owned(),
                    ))
                })
                .collect()
        };
        let failing = texts("item:github.com/me/app:pull:2");
        assert!(
            failing.contains(&("Checks failed".into(), "alarm".into())),
            "{failing:?}"
        );
        assert!(failing.contains(&("Changes requested".into(), "alarm".into())));
        let waiting = texts("item:github.com/me/app:pull:6");
        assert!(
            waiting.contains(&("Checks running".into(), "faint".into())),
            "{waiting:?}"
        );
        assert!(waiting.contains(&("Review required".into(), "ask".into())));
        assert_eq!(
            nodes["item:github.com/me/app:pull:6"]["facets"]["mine"],
            json!(["review"])
        );
        assert_eq!(mine, 3, "authored #1, assigned #3, review on #6");
    }

    #[test]
    fn an_item_page_offers_a_new_agent_in_its_project_and_a_forward_with_the_draft() {
        let fake = Fake::sample(
            ForgeKind::Forgejo,
            "git.example.dev",
            "me",
            &["me/app"],
            3_600_000,
        );
        let item = &fake.items[0];
        let page = super::item(item, Some(&"app".to_owned()));
        let nodes = &page["nodes"];
        assert_eq!(page["page"], item_page(item));
        assert_eq!(
            nodes["new"]["on"]["navigate"]["new_agent"]["project"],
            "app"
        );
        assert_eq!(
            nodes["new"]["on"]["navigate"]["new_agent"]["draft"],
            item.draft()
        );
        assert_eq!(
            nodes["forward"]["on"]["navigate"]["forward"]["draft"],
            item.draft()
        );
        assert_eq!(nodes["copy"]["on"]["copy"], item.url);
        let unmapped = super::item(item, None);
        assert!(unmapped["nodes"]["new"]["on"]["navigate"]["new_agent"]["project"].is_null());
    }
}
