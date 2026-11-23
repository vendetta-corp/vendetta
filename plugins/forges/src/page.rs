//! The forges page and each item's page (docs/dev/forges.md, "Page").

use serde_json::{Value, json};
use std::collections::BTreeMap;
use vendetta_forge::{Checks, Detail, Item, ItemKind, ItemState, PullStatus, RepoId, Review};

pub const PAGE: &str = "forges";
pub const ITEM_PREFIX: &str = "item-";
/// At most this many rows, open items first: a page holds at most 4,000 nodes.
pub const MAX_ROWS: usize = 1500;
/// The Label facet offers the most used labels, at most this many.
pub const MAX_LABELS: usize = 30;

/// A description's lines on its page at most; a comment's.
const BODY_LINES: usize = 80;
const COMMENT_LINES: usize = 30;
/// A line's length at most, in characters: a node stays under the worker's
/// 16 KiB.
const LINE_CHARS: usize = 2000;

/// What an item page shows below its buttons.
pub enum Shown<'a> {
    /// Asked for, not read yet.
    Loading,
    /// Why it could not be read, in words.
    Failed(&'a str),
    Detail(&'a Detail),
}
/// At most this many bytes of rows, with their actions' drafts: a page is at most 2 MiB.
pub const MAX_ROW_BYTES: usize = 1536 * 1024;
/// The Open and Closed lists name their rows in at most this many bytes each: a
/// node stays under the worker's 16 KiB, so a long list drops its oldest rows.
const LIST_BYTES: usize = 15 * 1024;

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
    let (new_agent, forward, copy) = ons(item, project);
    let named = format!("{} {}", item.kind_word(), item.reference());
    node["actions"] = json!([
        {"label": "New agent", "icon": {"symbol": "plus"}, "on": new_agent,
            "aria": format!("New agent for {named}")},
        {"label": "Send to agent", "on": forward, "aria": format!("Send {named} to an agent")},
        {"label": "Copy link", "on": copy, "aria": format!("Copy the link to {named}")},
    ]);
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
    let mut bytes = 0;
    let (mut open_bytes, mut closed_bytes) = (0, 0);
    for item in &items {
        let key = node_key(item);
        if nodes.len() >= MAX_ROWS {
            break;
        }
        if nodes.contains_key(&key) {
            continue;
        }
        // A key in `children` is quoted and comma-separated.
        let listed = if item.state == ItemState::Open {
            &mut open_bytes
        } else {
            &mut closed_bytes
        };
        if *listed + key.len() + 3 > LIST_BYTES {
            continue;
        }
        *listed += key.len() + 3;
        let project = view.projects.get(&item.repo);
        let account = view.accounts.get(&item.repo.host).map(String::as_str);
        let node = row(item, project, account);
        bytes += key.len() + node.to_string().len();
        if bytes > MAX_ROW_BYTES {
            break;
        }
        if let Some(project) = project
            && !projects.contains(&project)
        {
            projects.push(project);
        }
        for label in &item.labels {
            *labels.entry(label.as_str()).or_default() += 1;
        }
        if item.state == ItemState::Open {
            if !item.mine(account).is_empty() {
                mine += 1;
            }
            open.push(key.clone());
        } else {
            closed.push(key.clone());
        }
        nodes.insert(key, node);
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

/// What the owner can do with an item, on its row and its page: a new agent
/// in its project with its draft, a forward with the draft, a copy of its link.
fn ons(item: &Item, project: Option<&String>) -> (Value, Value, Value) {
    let draft = item.draft();
    let mut new_agent = json!({"draft": draft});
    if let Some(project) = project {
        new_agent["project"] = json!(project);
    }
    (
        json!({"navigate": {"new_agent": new_agent}}),
        json!({"navigate": {"forward": {"draft": draft}}}),
        json!({"copy": item.url}),
    )
}

/// One item's page: what it is, what the owner can do with it, and its
/// description and latest comments as `shown`.
pub fn item(item: &Item, project: Option<&String>, shown: Shown) -> Value {
    let (new_agent, forward, copy) = ons(item, project);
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
    let mut page = json!({"page": item_page(item), "title": format!("{} {}", item.kind_word(), item.reference()),
        "root": "top", "nodes": {
        "top": {"kind": "stack", "axis": "column", "children": ["head", "meta", "actions"]},
        "head": {"kind": "header", "title": item.title, "subtitle": format!("{} {} in {} · {}",
            item.kind_word(), item.reference(), item.repo.path, state_label(item.state))},
        "meta": {"kind": "text", "style": "caption", "text": meta.join(" · ")},
        "actions": {"kind": "stack", "axis": "row",
            "children": ["new", "forward", "copy", "open"]},
        "new": {"kind": "button", "label": "New agent", "icon": {"symbol": "plus"},
            "style": "primary", "on": new_agent},
        "forward": {"kind": "button", "label": "Send to agent", "style": "secondary",
            "on": forward},
        "copy": {"kind": "button", "label": "Copy link", "style": "ghost", "on": copy},
        "open": {"kind": "button", "label": "Open", "style": "ghost", "on": {"url": item.url}},
    }});
    let nodes = page["nodes"].as_object_mut().expect("nodes");
    let mut below = Vec::new();
    match shown {
        Shown::Loading => {
            nodes.insert(
                "detail".into(),
                json!({"kind": "text", "style": "caption",
                "text": "Loading the description and comments…"}),
            );
            below.push("detail");
        }
        Shown::Failed(why) => {
            nodes.insert("detail".into(), json!({"kind": "text", "style": "caption",
                "tone": "alarm", "text": format!("Couldn't load the description and comments. {why}")}));
            below.push("detail");
        }
        Shown::Detail(detail) => {
            let mut children = lines(nodes, "body", &detail.body, BODY_LINES);
            if children.is_empty() {
                nodes.insert(
                    "body:none".into(),
                    json!({"kind": "text", "style": "caption",
                    "text": "No description"}),
                );
                children.push("body:none".into());
            }
            nodes.insert(
                "body".into(),
                json!({"kind": "section", "title": "Description",
                "children": children}),
            );
            let mut children = Vec::new();
            let shown = detail.comments.len();
            if shown == 0 {
                nodes.insert(
                    "comments:none".into(),
                    json!({"kind": "text", "style": "caption",
                    "text": "No comments"}),
                );
                children.push("comments:none".to_owned());
            } else if detail.comment_count > shown {
                nodes.insert(
                    "comments:more".into(),
                    json!({"kind": "text", "style": "caption",
                    "text": format!("The latest {shown} of {}", detail.comment_count)}),
                );
                children.push("comments:more".to_owned());
            }
            for (i, comment) in detail.comments.iter().enumerate() {
                let key = format!("c:{i}");
                let by = format!("{key}:by");
                let author = if comment.author.is_empty() {
                    "Someone"
                } else {
                    &comment.author
                };
                nodes.insert(
                    by.clone(),
                    json!({"kind": "row", "title": author,
                    "spans": [{"time": comment.created_ms, "style": "age"}]}),
                );
                let mut parts = vec![by];
                parts.extend(lines(nodes, &key, &comment.text, COMMENT_LINES));
                nodes.insert(
                    key.clone(),
                    json!({"kind": "stack", "axis": "column",
                    "children": parts}),
                );
                children.push(key);
            }
            nodes.insert(
                "comments".into(),
                json!({"kind": "section", "title": "Comments",
                "children": children}),
            );
            below.extend(["body", "comments"]);
        }
    }
    if let Some(top) = nodes.get_mut("top") {
        top["children"]
            .as_array_mut()
            .expect("children")
            .extend(below.into_iter().map(Value::from));
    }
    page
}

/// `text`'s lines as `text` nodes `PREFIX:N`, at most `max` (the last "…"
/// when cut); their keys. One node a line, since an app may draw a node's
/// newlines as spaces; blank lines go (the stack's gap parts paragraphs),
/// and lines inside a Markdown code fence are `mono`.
fn lines(
    nodes: &mut serde_json::Map<String, Value>,
    prefix: &str,
    text: &str,
    max: usize,
) -> Vec<String> {
    let mut kept: Vec<(&str, String)> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let mut short: String = line.chars().take(LINE_CHARS).collect();
        if short.len() < line.len() {
            short.push('…');
        }
        let line = short;
        kept.push((if fenced { "mono" } else { "body" }, line));
    }
    if kept.len() > max {
        kept.truncate(max.saturating_sub(1));
        kept.push(("caption", "…".into()));
    }
    kept.into_iter()
        .enumerate()
        .map(|(n, (style, line))| {
            let key = format!("{prefix}:{n}");
            nodes.insert(
                key.clone(),
                json!({"kind": "text", "style": style, "text": line}),
            );
            key
        })
        .collect()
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
        let item = fake
            .items
            .iter()
            .find(|item| item.reference() == "!2")
            .unwrap();
        let labels: Vec<_> = mr["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| &a["label"])
            .collect();
        assert_eq!(labels, ["New agent", "Send to agent", "Copy link"]);
        assert_eq!(
            mr["actions"][0]["on"]["navigate"]["new_agent"]["project"],
            "app"
        );
        assert_eq!(
            mr["actions"][0]["on"]["navigate"]["new_agent"]["draft"],
            item.draft()
        );
        assert_eq!(
            mr["actions"][1]["on"]["navigate"]["forward"]["draft"],
            item.draft()
        );
        assert_eq!(mr["actions"][2]["on"]["copy"], item.url);
        assert_eq!(mr["actions"][2]["aria"], "Copy the link to MR !2");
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
    fn a_long_list_drops_its_oldest_rows_to_stay_one_node() {
        let fake = Fake::sample(ForgeKind::Forgejo, "git.example.dev", "me", &["me/app"], 0);
        let repo = RepoId {
            path: format!("me/a-rather-long-repository-name-{}", "x".repeat(40)),
            ..fake.items[0].repo.clone()
        };
        let items: Vec<Item> = (0..MAX_ROWS as u64)
            .map(|number| Item {
                number,
                updated_ms: number,
                state: if number % 2 == 0 {
                    ItemState::Open
                } else {
                    ItemState::Closed
                },
                repo: repo.clone(),
                ..fake.items[0].clone()
            })
            .collect();
        let (projects, accounts) = (BTreeMap::new(), BTreeMap::new());
        let view = View {
            items: items.iter().collect(),
            projects: &projects,
            accounts: &accounts,
            problems: Vec::new(),
        };
        let (page, _) = build(&view);
        let nodes = page["nodes"].as_object().unwrap();
        for list in ["open", "closed"] {
            let node = &nodes[list];
            assert!(node.to_string().len() <= 16 * 1024, "{list}");
            let children = node["children"].as_array().unwrap();
            assert!(children.len() > 50, "{list}: {}", children.len());
            assert!(
                children
                    .iter()
                    .all(|key| nodes.contains_key(key.as_str().unwrap()))
            );
        }
        let newest = node_key(&items[MAX_ROWS - 1]);
        assert_eq!(nodes["closed"]["children"][0], newest.as_str());
    }

    #[test]
    fn long_titles_and_links_keep_the_page_under_its_limit() {
        let fake = Fake::sample(ForgeKind::Github, "github.com", "me", &["me/app"], 0);
        let items: Vec<Item> = (0..MAX_ROWS as u64)
            .map(|number| Item {
                number,
                title: "t".repeat(256),
                url: format!(
                    "https://github.com/me/app/issues/{number}?{}",
                    "q".repeat(400)
                ),
                ..fake.items[0].clone()
            })
            .collect();
        let (projects, accounts) = (BTreeMap::new(), BTreeMap::new());
        let view = View {
            items: items.iter().collect(),
            projects: &projects,
            accounts: &accounts,
            problems: Vec::new(),
        };
        let (page, _) = build(&view);
        assert!(page.to_string().len() < 2 * 1024 * 1024);
        let rows = page["nodes"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.starts_with("item:"))
            .count();
        assert!(rows > 100 && rows < MAX_ROWS, "{rows}");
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
        let page = super::item(item, Some(&"app".to_owned()), Shown::Loading);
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
        let unmapped = super::item(item, None, Shown::Loading);
        assert!(unmapped["nodes"]["new"]["on"]["navigate"]["new_agent"]["project"].is_null());
        assert_eq!(nodes["top"]["children"][3], "detail");
        assert_eq!(nodes["detail"]["kind"], "text");
    }

    #[test]
    fn an_item_page_shows_its_description_by_line_and_its_latest_comments() {
        let mut fake = Fake::sample(
            ForgeKind::Forgejo,
            "git.example.dev",
            "me",
            &["me/app"],
            3_600_000,
        );
        let item = fake.items[0].clone();
        let mut detail = vendetta_forge::Forge::detail(&mut fake, &item).unwrap();
        detail.comment_count = 9;
        let page = super::item(&item, None, Shown::Detail(&detail));
        let nodes = &page["nodes"];
        assert_eq!(
            nodes["top"]["children"],
            json!(["head", "meta", "actions", "body", "comments"])
        );
        let body: Vec<&str> = nodes["body"]["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| nodes[key.as_str().unwrap()]["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            body,
            [
                "Crash when the config is empty.",
                "Steps:",
                "1. Start the app",
                "2. Open the sidebar",
                "Seen on `main`."
            ]
        );
        assert_eq!(
            nodes["comments"]["children"],
            json!(["comments:more", "c:0", "c:1"])
        );
        assert_eq!(nodes["comments:more"]["text"], "The latest 2 of 9");
        assert_eq!(nodes["c:1"]["children"], json!(["c:1:by", "c:1:0"]));
        assert_eq!(nodes["c:1:by"]["title"], "me");
        assert_eq!(nodes["c:1:by"]["spans"][0]["time"], item.updated_ms);
        assert_eq!(nodes["c:0:1"]["text"], "Only after an update.");

        let failed = super::item(&item, None, Shown::Failed("Open it again to retry."));
        assert_eq!(failed["nodes"]["detail"]["tone"], "alarm");
        let empty = Detail::default();
        let bare = super::item(&item, None, Shown::Detail(&empty));
        assert_eq!(bare["nodes"]["body"]["children"], json!(["body:none"]));
        assert_eq!(
            bare["nodes"]["comments"]["children"],
            json!(["comments:none"])
        );
    }

    #[test]
    fn lines_cut_long_texts_and_keep_code_fences_mono() {
        let mut nodes = serde_json::Map::new();
        let text = "a\n```\nlet x = 1;\n```\nb\nc\nd";
        let keys = lines(&mut nodes, "t", text, 3);
        assert_eq!(keys, ["t:0", "t:1", "t:2"]);
        assert_eq!(nodes["t:1"]["style"], "mono");
        assert_eq!(nodes["t:2"]["text"], "…");
        let mut nodes = serde_json::Map::new();
        assert_eq!(lines(&mut nodes, "t", "a\nb", 2).len(), 2);
        assert_eq!(nodes["t:1"]["text"], "b");
        let long = "x".repeat(LINE_CHARS + 5);
        lines(&mut nodes, "u", &long, 2);
        assert_eq!(
            nodes["u:0"]["text"].as_str().unwrap().chars().count(),
            LINE_CHARS + 1
        );
    }
}
