//! What a plugin page draws (docs/dev/plugin-ui.md), worked out once per
//! page, filter, and width rather than as each node draws: which nodes this
//! app draws, each layout's children that show, the nodes that draw
//! nothing, the first header, lanes, and filter bar, and whether the page
//! needs a newer app; and each node read for drawing, once as it arrives.
//! Both apps keep these with the page and draw from them.
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use super::figures::{self, Meter, Sparkline, Table};
use super::read::{self, Ask, NodeAction, On, PickOption, Segment, ToggleRow};
use super::{AwayLine, Filter, KitPagePreview, Page, TeamTree, page_preview, visible};

/// Every kind the apps draw; any other is skipped with its subtree.
pub const KINDS: &[&str] = &[
    "stack",
    "lanes",
    "lane",
    "list",
    "grid",
    "sections",
    "section",
    "tabs",
    "tab",
    "header",
    "text",
    "badge",
    "button",
    "row",
    "notice",
    "filter_bar",
    "empty",
    "agent",
    "usage",
    "toggle_row",
    "segmented",
    "picker",
    "file_tree",
    "diff_file",
    "diff_hunk",
    "thread",
    "page_preview",
    "meter",
    "sparkline",
    "table",
];

/// The fields a layout names its children in.
const FIELDS: [&str; 3] = ["children", "footer", "trailing"];

/// A node the apps draw: its kind known and its click one they can follow.
pub fn drawable(node: &Value) -> bool {
    node["kind"]
        .as_str()
        .is_some_and(|kind| KINDS.contains(&kind))
        && (node["on"].is_null() || read::on(&node["on"]).is_some())
}

/// A layout's children that show, by field; a field it names none in is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Shown {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub footer: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trailing: Vec<String>,
}

/// A page as it draws through a filter at a width.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Layout {
    /// What the filter hides, each counting layout's visible children, and
    /// each `agent` with a `team`'s tree ([`super::visible`]).
    pub hidden: Vec<String>,
    pub counts: BTreeMap<String, u32>,
    pub trees: BTreeMap<String, TeamTree>,
    /// Each row about cards put away, as it reads now.
    pub lines: BTreeMap<String, AwayLine>,
    /// Each layout's children that exist, draw here, show at this width, and
    /// pass the filter; with `own_back` (an app whose navigation has its own
    /// way back), a `back` button never shows.
    pub shown: BTreeMap<String, Shown>,
    /// Every node that does not show by that rule, a layout's child or not.
    pub unshown: Vec<String>,
    /// Shown nodes that draw nothing: a grid or section none of whose
    /// children draws, unless a section has a `subtitle`.
    pub blank: Vec<String>,
    /// The first `header`, `lanes`, and `filter_bar` reached from the root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lanes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_bar: Option<String>,
    /// A node reached from the root that the apps skip is marked `required`.
    pub needs_update: bool,
}

fn keys<'a>(page: &'a Page, node: &'a Value, field: &str) -> impl Iterator<Item = &'a str> {
    node[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| page.nodes.contains_key(*key))
}

/// The first node of a kind reached from the root, breadth first.
pub fn first(page: &Page, kind: &str) -> Option<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut queue = VecDeque::from([page.root.as_str()]);
    while let Some(key) = queue.pop_front() {
        let Some(node) = page.nodes.get(key) else {
            continue;
        };
        if !seen.insert(key) {
            continue;
        }
        if node["kind"] == kind {
            return Some(key.to_owned());
        }
        for field in FIELDS {
            queue.extend(keys(page, node, field));
        }
    }
    None
}

fn needs_update(page: &Page) -> bool {
    fn walk<'a>(page: &'a Page, key: &'a str, seen: &mut HashSet<&'a str>) -> bool {
        if !seen.insert(key) {
            return false;
        }
        let Some(node) = page.nodes.get(key) else {
            return false;
        };
        if !drawable(node) {
            return node["required"] == true;
        }
        FIELDS
            .iter()
            .any(|field| keys(page, node, field).any(|child| walk(page, child, seen)))
    }
    walk(page, &page.root, &mut HashSet::new())
}

/// [`Layout`] of a page through a filter, at a width. The page need carry
/// only what drawing decides by: each node's `kind`, `on`, `show`, `back`,
/// `subtitle`, `required`, its children's fields, and what [`visible`] reads.
pub fn layout(page: &Page, filter: &Filter, wide: bool, own_back: bool) -> Layout {
    let seen = visible(page, filter);
    let hidden: HashSet<&str> = seen.hidden.iter().map(String::as_str).collect();
    let drawn: HashSet<&str> = page
        .nodes
        .iter()
        .filter(|(_, node)| drawable(node))
        .map(|(key, _)| key.as_str())
        .collect();
    let shows = |key: &str| {
        let node = &page.nodes[key];
        drawn.contains(key)
            && !hidden.contains(key)
            && !(own_back && node["kind"] == "button" && node["back"] == true)
            && match node["show"].as_str() {
                Some("wide") => wide,
                Some("narrow") => !wide,
                _ => true,
            }
    };
    let mut shown = BTreeMap::new();
    for (key, node) in &page.nodes {
        let pick = |field: &str| -> Vec<String> {
            keys(page, node, field)
                .filter(|child| shows(child))
                .map(str::to_owned)
                .collect()
        };
        let row = Shown {
            children: pick("children"),
            footer: pick("footer"),
            trailing: pick("trailing"),
        };
        if row != Shown::default() {
            shown.insert(key.clone(), row);
        }
    }
    let mut draw: HashMap<&str, bool> = HashMap::new();
    fn draws<'a>(
        page: &'a Page,
        key: &'a str,
        shown: &'a BTreeMap<String, Shown>,
        memo: &mut HashMap<&'a str, bool>,
    ) -> bool {
        if let Some(known) = memo.get(key) {
            return *known;
        }
        let node = &page.nodes[key];
        let group = node["kind"] == "grid" || node["kind"] == "section";
        if !group
            || (node["kind"] == "section" && node["subtitle"].is_string())
            || keys(page, node, "children").next().is_none()
        {
            memo.insert(key, true);
            return true;
        }
        // A loop of groups draws nothing of itself.
        memo.insert(key, false);
        let answer = shown.get(key).is_some_and(|s| {
            s.children
                .iter()
                .any(|child| draws(page, child, shown, memo))
        });
        memo.insert(key, answer);
        answer
    }
    for key in page.nodes.keys() {
        draws(page, key, &shown, &mut draw);
    }
    let mut unshown: Vec<String> = page
        .nodes
        .keys()
        .filter(|key| !shows(key))
        .cloned()
        .collect();
    unshown.sort_unstable();
    let mut blank: Vec<String> = draw
        .into_iter()
        .filter(|(key, draws)| !*draws && drawn.contains(key))
        .map(|(key, _)| key.to_owned())
        .collect();
    blank.sort_unstable();
    Layout {
        hidden: seen.hidden,
        counts: seen.counts,
        trees: seen.trees,
        lines: seen.lines,
        shown,
        unshown,
        blank,
        header: first(page, "header"),
        lanes: first(page, "lanes"),
        filter_bar: first(page, "filter_bar"),
        needs_update: needs_update(page),
    }
}

/// A node read for drawing: whether the apps draw it, its click, ask, and
/// actions, and what its kind draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NodeRead {
    pub drawable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NodeAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle_row: Option<ToggleRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<Segment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<PickOption>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter: Option<Meter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sparkline: Option<Sparkline>,
    /// A table as drawn wide and narrow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Table>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrow_table: Option<Table>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<KitPagePreview>,
}

pub fn read_node(node: &Value) -> NodeRead {
    let kind = node["kind"].as_str().unwrap_or("");
    NodeRead {
        drawable: drawable(node),
        on: read::on(&node["on"]),
        ask: read::ask(&node["ask"]),
        actions: read::node_actions(node),
        toggle_row: (kind == "toggle_row").then(|| read::toggle_row(node)),
        segments: (kind == "segmented").then(|| read::segments(node)),
        options: (kind == "picker").then(|| read::pick_options(node)),
        meter: (kind == "meter").then(|| figures::meter(node)),
        sparkline: (kind == "sparkline").then(|| figures::sparkline(node)),
        table: (kind == "table").then(|| figures::table(node, false)),
        narrow_table: (kind == "table").then(|| figures::table(node, true)),
        preview: page_preview(node),
    }
}

/// Each of `{KEY: node}` read for drawing, by key; nothing for a node that
/// is `null` (one a patch removes).
#[cfg_attr(feature = "ffi", uniffi::export(name = "ui_read_nodes"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiReadNodes))]
pub fn read_nodes_json(nodes: &str) -> String {
    let nodes: serde_json::Map<String, Value> = serde_json::from_str(nodes).unwrap_or_default();
    let read: BTreeMap<&String, NodeRead> = nodes
        .iter()
        .filter(|(_, node)| !node.is_null())
        .map(|(key, node)| (key, read_node(node)))
        .collect();
    serde_json::to_string(&read).unwrap_or_else(|_| "{}".into())
}

/// [`layout`] over JSON, as the apps call it.
#[cfg_attr(feature = "ffi", uniffi::export(name = "ui_layout"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiLayout))]
pub fn layout_json(page: &str, filter: &str, wide: bool, own_back: bool) -> String {
    let page: Page = serde_json::from_str(page).unwrap_or_default();
    let filter: Filter = serde_json::from_str(filter).unwrap_or_default();
    serde_json::to_string(&layout(&page, &filter, wide, own_back)).unwrap_or_default()
}
