//! Plugin pages (docs/dev/plugin-ui.md): a page's keyed nodes, the patch
//! between two of its versions, applying one, and what a viewer's filter
//! leaves visible. The worker and messaging diff with it; the apps apply
//! and filter with it.

use crate::fold::Matcher;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

/// The layer's version, which each `ui` frame carries.
pub const VERSION: u32 = 1;

/// A page: its title, its root's key, and every node by key. A node's
/// fields are its kind's (docs/dev/plugin-ui.md).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Page {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub nodes: BTreeMap<String, Value>,
}

/// What changed between two revisions: each node set, or removed (`null`),
/// and the root and title when they changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Patch {
    pub rev: u64,
    #[serde(default)]
    pub set: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The patch from `old` to `new`, numbered `rev`; none when nothing changed.
pub fn diff(old: &Page, new: &Page, rev: u64) -> Option<Patch> {
    let mut set = Map::new();
    for (key, node) in &new.nodes {
        if old.nodes.get(key) != Some(node) {
            set.insert(key.clone(), node.clone());
        }
    }
    for key in old.nodes.keys() {
        if !new.nodes.contains_key(key) {
            set.insert(key.clone(), Value::Null);
        }
    }
    let root = (old.root != new.root).then(|| new.root.clone());
    let title = (old.title != new.title).then(|| new.title.clone());
    (!set.is_empty() || root.is_some() || title.is_some()).then_some(Patch {
        rev,
        set,
        root,
        title,
    })
}

/// Applies a patch in place; its `rev` becomes the page's.
pub fn apply(page: &mut Page, patch: &Patch) {
    for (key, node) in &patch.set {
        if node.is_null() {
            page.nodes.remove(key);
        } else {
            page.nodes.insert(key.clone(), node.clone());
        }
    }
    if let Some(root) = &patch.root {
        page.root.clone_from(root);
    }
    if let Some(title) = &patch.title {
        page.title.clone_from(title);
    }
    page.rev = patch.rev;
}

/// What a viewer narrowed a page to: picked values per facet, and a search.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(default)]
    pub facets: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub query: String,
}

/// The nodes a filter hides, each counting layout's visible children, and
/// each `agent` with a `team`'s tree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visible {
    pub hidden: Vec<String>,
    pub counts: BTreeMap<String, u32>,
    #[serde(default)]
    pub trees: BTreeMap<String, TeamTree>,
}

/// An agent's team as its disclosure shows it: the members at any depth,
/// each once, how many of them work (running, starting, or team working),
/// and whether one passes the filter, without which the disclosure hides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamTree {
    pub members: u32,
    pub working: u32,
    pub shown: bool,
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Whether a node passes: for each facet of its `only`, one of those values
/// is picked; for each other facet with picks, one of its values is picked;
/// with a query, one of its search texts holds it. A node that declares none
/// always passes.
pub fn passes(node: &Value, filter: &Filter, search: &Matcher) -> bool {
    let only = node.get("only").and_then(Value::as_object);
    for (facet, values) in only.into_iter().flatten() {
        let picked = filter.facets.get(facet).map_or(&[][..], Vec::as_slice);
        if !strings(values).any(|v| picked.iter().any(|p| p == v)) {
            return false;
        }
    }
    if let Some(facets) = node.get("facets").and_then(Value::as_object) {
        for (facet, picked) in &filter.facets {
            if picked.is_empty() || only.is_some_and(|only| only.contains_key(facet)) {
                continue;
            }
            let has = facets
                .get(facet)
                .is_some_and(|values| strings(values).any(|v| picked.iter().any(|p| p == v)));
            if !has {
                return false;
            }
        }
    }
    let query = filter.query.trim();
    if !query.is_empty()
        && let Some(texts) = node.get("search").filter(|texts| texts.is_array())
    {
        return strings(texts).any(|text| search.matches(text));
    }
    true
}

/// What `filter` hides in `page`, and the visible children of each node
/// with `count: "visible"`.
pub fn visible(page: &Page, filter: &Filter) -> Visible {
    let search = Matcher::new(filter.query.trim());
    let hidden: HashSet<&String> = page
        .nodes
        .iter()
        .filter(|(_, node)| !passes(node, filter, &search))
        .map(|(key, _)| key)
        .collect();
    let counts = page
        .nodes
        .iter()
        .filter(|(_, node)| node["count"] == "visible")
        .map(|(key, node)| {
            let shown = strings(&node["children"])
                .filter(|child| {
                    page.nodes.contains_key(*child) && !hidden.contains(&child.to_string())
                })
                .count();
            (key.clone(), u32::try_from(shown).unwrap_or(u32::MAX))
        })
        .collect();
    let trees = page
        .nodes
        .iter()
        .filter(|(_, node)| node["kind"] == "agent" && !team(node).is_empty())
        .map(|(key, _)| (key.clone(), team_tree(page, key, &hidden)))
        .collect();
    let mut hidden: Vec<String> = hidden.into_iter().cloned().collect();
    hidden.sort_unstable();
    Visible {
        hidden,
        counts,
        trees,
    }
}

/// A node's `team`: its direct members' keys.
fn team(node: &Value) -> Vec<&str> {
    strings(&node["team"]).collect()
}

/// Every node in `key`'s tree, at any depth, each once; a loop ends where it
/// meets a node already reached, and keys without a node are left out.
pub fn tree_members<'a>(page: &'a Page, key: &str) -> Vec<&'a str> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut members = Vec::new();
    let Some((root, node)) = page.nodes.get_key_value(key) else {
        return members;
    };
    seen.insert(root.as_str());
    let mut pending: Vec<&str> = team(node).into_iter().rev().collect();
    while let Some(next) = pending.pop() {
        let Some((member, node)) = page.nodes.get_key_value(next) else {
            continue;
        };
        if !seen.insert(member.as_str()) {
            continue;
        }
        members.push(member.as_str());
        pending.extend(team(node).into_iter().rev());
    }
    members
}

fn team_tree(page: &Page, key: &str, hidden: &HashSet<&String>) -> TeamTree {
    let members = tree_members(page, key);
    let working = members
        .iter()
        .filter(|member| {
            let state = page.nodes[**member]["agent"]["state"]
                .as_str()
                .unwrap_or("");
            crate::models::AgentState::parse(state).working()
        })
        .count();
    let shown = members
        .iter()
        .any(|member| !hidden.contains(&member.to_string()));
    TeamTree {
        members: u32::try_from(members.len()).unwrap_or(u32::MAX),
        working: u32::try_from(working).unwrap_or(u32::MAX),
        shown,
    }
}

/// The app pages a `navigate` names (docs/dev/plugin-ui.md); a route an app
/// does not know skips its node.
pub const ROUTES: &[&str] = &[
    "chat",
    "terminal",
    "new_agent",
    "forward",
    "schedules",
    "schedule",
    "tasks",
    "task",
    "project",
    "settings",
    "home",
    "page_view",
    "plugin_page",
];

/// The longest text an `ask`'s one-line field takes or is prefilled with
/// (docs/dev/plugin-ui-providers.md#ask), and a `multiline` field's.
pub const FIELD_MAX: usize = 2000;
pub const MULTILINE_MAX: usize = 16_384;

/// Whether `text` fits an `ask` field: one line of at most [`FIELD_MAX`]
/// characters, or for a `multiline` one at most [`MULTILINE_MAX`], newlines
/// and tabs kept.
pub fn field_text(text: &str, multiline: bool) -> bool {
    if multiline {
        text.chars().count() <= MULTILINE_MAX
            && !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
    } else {
        text.chars().count() <= FIELD_MAX && !text.chars().any(char::is_control)
    }
}

/// The ids of an `ask`'s `multiline` fields.
pub fn multiline_fields(ask: &Value) -> HashSet<String> {
    ask["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|field| field["kind"] == "multiline")
        .filter_map(|field| field["id"].as_str().map(str::to_owned))
        .collect()
}

/// `{page_view: {page, preview?}}`: a pages-folder page by name, opened in
/// the page viewer with its chat, as a `?page=NAME` link opens it; with
/// `preview`, sending and saving are off and no chat shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitPageView {
    pub page: String,
    #[serde(default)]
    pub preview: bool,
    /// The page's chat as messaging names it from the node's `chat_key`, for a
    /// page never sent in one (an app in use); `open`'s chat comes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

/// Whether a name can be a pages-folder page's: 1 to 200 bytes, no leading
/// dot, no slash or control character, as messaging's `open` takes it.
pub fn page_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.chars().any(|ch| ch == '/' || ch.is_control())
}

/// The page a `navigate` route names, when it is a `page_view` with a page's
/// name; nothing for any other route or a name no page has.
pub fn page_view(route: &Value) -> Option<KitPageView> {
    let args = route.get("page_view")?;
    let page = args.get("page")?.as_str()?;
    page_name(page).then(|| KitPageView {
        page: page.to_owned(),
        preview: args.get("preview").and_then(Value::as_bool) == Some(true),
        topic: args
            .get("topic")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && t.len() <= 64)
            .map(str::to_owned),
    })
}

/// What the page viewer's Save as app puts in the page's chat's composer, never
/// sent by itself: the agent is asked to make the page an app in the owner's
/// own marketplace (docs/dev/plans/marketplace.md).
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = saveAsAppDraft))]
pub fn save_as_app_draft(title: &str, page: &str) -> String {
    format!(
        "Save the page \"{title}\" ({page}) as an app in my marketplace: run \"vendetta apps add --from-page {page}\", fill its agent notes, and check it."
    )
}

/// A `page_preview` node: a pages-folder page drawn small and inert in a box of
/// `aspect` (width over height), by the client's page view in preview mode.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitPagePreview {
    pub page: String,
    pub aspect: f64,
}

/// A phone's screen, the box a preview takes when its node names none.
pub const PREVIEW_ASPECT: f64 = 390.0 / 844.0;
/// The width a preview's page is laid out at before it is scaled to its box.
pub const PREVIEW_WIDTH: u32 = 390;

/// The page a `page_preview` node draws and its box's shape; nothing for another
/// kind or a name no page has. An aspect out of 0.25 to 4 takes the phone's.
pub fn page_preview(node: &Value) -> Option<KitPagePreview> {
    if node.get("kind")?.as_str()? != "page_preview" {
        return None;
    }
    let page = node.get("page")?.as_str()?;
    let aspect = node
        .get("aspect")
        .and_then(Value::as_f64)
        .filter(|a| (0.25..=4.0).contains(a))
        .unwrap_or(PREVIEW_ASPECT);
    page_name(page).then(|| KitPagePreview {
        page: page.to_owned(),
        aspect,
    })
}

/// [`page_preview`] over JSON: the `KitPagePreview`, or `null`.
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiPagePreview))]
pub fn page_preview_json(node: &str) -> String {
    let preview = serde_json::from_str::<Value>(node)
        .ok()
        .and_then(|node| page_preview(&node));
    serde_json::to_string(&preview).unwrap_or_else(|_| "null".to_owned())
}

/// [`page_view`] over JSON, as the apps call it: the `KitPageView`, or `null`.
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiPageView))]
pub fn page_view_json(route: &str) -> String {
    let view = serde_json::from_str::<Value>(route)
        .ok()
        .and_then(|route| page_view(&route));
    serde_json::to_string(&view).unwrap_or_else(|_| "null".to_owned())
}

/// [`apply`] over JSON, as the apps call it: the page back, or the page
/// unchanged when either does not read.
#[cfg_attr(feature = "ffi", uniffi::export(name = "ui_apply"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiApply))]
pub fn apply_json(page: &str, patch: &str) -> String {
    let (Ok(mut held), Ok(patch)) = (
        serde_json::from_str::<Page>(page),
        serde_json::from_str::<Patch>(patch),
    ) else {
        return page.to_owned();
    };
    apply(&mut held, &patch);
    serde_json::to_string(&held).unwrap_or_else(|_| page.to_owned())
}

/// [`visible`] over JSON, as the apps call it.
#[cfg_attr(feature = "ffi", uniffi::export(name = "ui_visible"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = uiVisible))]
pub fn visible_json(page: &str, filter: &str) -> String {
    let page: Page = serde_json::from_str(page).unwrap_or_default();
    let filter: Filter = serde_json::from_str(filter).unwrap_or_default();
    serde_json::to_string(&visible(&page, &filter)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(nodes: Value) -> Page {
        Page {
            rev: 1,
            title: "Overview".into(),
            root: "top".into(),
            nodes: serde_json::from_value(nodes).unwrap(),
        }
    }

    #[test]
    fn ask_fields_bound_their_text_by_kind() {
        assert!(field_text("ana", false));
        assert!(!field_text("a\nb", false));
        assert!(!field_text(&"x".repeat(FIELD_MAX + 1), false));
        assert!(field_text("a\n\tb", true));
        assert!(!field_text("a\rb", true));
        assert!(field_text(&"é".repeat(MULTILINE_MAX), true));
        assert!(!field_text(&"x".repeat(MULTILINE_MAX + 1), true));
        let ask = json!({"fields": [{"id": "name", "label": "Name"},
            {"id": "notes", "label": "Notes", "kind": "multiline"},
            {"id": "on", "label": "On", "kind": "toggle"}]});
        assert_eq!(multiline_fields(&ask), HashSet::from(["notes".to_owned()]));
        assert!(multiline_fields(&json!({})).is_empty());
    }

    #[test]
    fn a_patch_carries_only_what_changed_and_moves_keep_their_key() {
        let old = page(json!({
            "top": {"kind": "lanes", "children": ["a", "b"]},
            "a": {"kind": "lane", "children": ["agent:x"]},
            "b": {"kind": "lane", "children": []},
            "agent:x": {"kind": "agent", "agent": {"state": "running"}},
            "gone": {"kind": "text", "text": "bye"},
        }));
        let new = page(json!({
            "top": {"kind": "lanes", "children": ["a", "b"]},
            "a": {"kind": "lane", "children": []},
            "b": {"kind": "lane", "children": ["agent:x"]},
            "agent:x": {"kind": "agent", "agent": {"state": "running"}},
        }));
        let patch = diff(&old, &new, 2).unwrap();
        let keys: Vec<&String> = patch.set.keys().collect();
        assert_eq!(keys, ["a", "b", "gone"]);
        assert!(patch.set["gone"].is_null());
        assert_eq!(patch.root, None);
        let mut applied = old.clone();
        apply(&mut applied, &patch);
        assert_eq!(applied.nodes, new.nodes);
        assert_eq!(applied.rev, 2);
        assert_eq!(diff(&new, &new, 3), None);
    }

    #[test]
    fn filters_hide_by_facet_and_search_and_count_what_shows() {
        let held = page(json!({
            "lane": {"kind": "lane", "count": "visible", "children": ["one", "two", "three", "missing"]},
            "one": {"kind": "agent", "facets": {"project": ["web"], "team": ["m1", "m0"]}, "search": ["Fix the login"]},
            "two": {"kind": "agent", "facets": {"project": ["api"], "team": []}, "search": ["Écrire la doc"]},
            "three": {"kind": "header", "search": true},
        }));
        let all = visible(&held, &Filter::default());
        assert!(all.hidden.is_empty());
        assert_eq!(all.counts["lane"], 3);
        let team = Filter {
            facets: [("team".to_owned(), vec!["m0".to_owned()])].into(),
            query: String::new(),
        };
        assert_eq!(visible(&held, &team).hidden, ["two"]);
        let search = Filter {
            facets: BTreeMap::new(),
            query: " ecrire ".into(),
        };
        let shown = visible(&held, &search);
        assert_eq!(shown.hidden, ["one"]);
        assert_eq!(shown.counts["lane"], 2);
        let none = Filter {
            facets: [("project".to_owned(), vec![])].into(),
            query: String::new(),
        };
        assert!(visible(&held, &none).hidden.is_empty());
    }

    #[test]
    fn only_passes_while_its_values_are_picked() {
        let held = page(json!({
            "card": {"kind": "agent", "facets": {"level": ["top"], "project": ["web"]}},
            "member": {"kind": "agent", "only": {"level": ["top"]}, "facets": {"project": ["web"]}},
            "plain": {"kind": "agent", "facets": {"project": ["api"]}},
        }));
        assert_eq!(visible(&held, &Filter::default()).hidden, ["member"]);
        let top = Filter {
            facets: [("level".to_owned(), vec!["top".to_owned()])].into(),
            query: String::new(),
        };
        assert_eq!(visible(&held, &top).hidden, ["plain"]);
        let mut web = top.clone();
        web.facets.insert("project".into(), vec!["web".into()]);
        assert_eq!(visible(&held, &web).hidden, ["plain"]);
        web.facets.insert("project".into(), vec!["api".into()]);
        assert_eq!(visible(&held, &web).hidden, ["card", "member", "plain"]);
    }

    #[test]
    fn team_trees_count_members_once_and_show_while_one_passes() {
        let only = json!({"level": ["top"]});
        let held = page(json!({
            "agent:lead": {"kind": "agent", "agent": {"state": "team_working"},
                "team": ["team:lead:sub", "team:lead:docs"]},
            "team:lead:sub": {"kind": "agent", "only": only, "agent": {"state": "team_working"},
                "facets": {"project": ["web"]}, "team": ["team:sub:worker", "team:sub:lead"]},
            "team:lead:docs": {"kind": "agent", "only": only, "agent": {"state": "idle"},
                "facets": {"project": ["api"]}},
            "team:sub:worker": {"kind": "agent", "only": only, "agent": {"state": "running"},
                "facets": {"project": ["web"]}},
            "team:sub:lead": {"kind": "agent", "only": only, "agent": {"state": "idle"},
                "facets": {"project": ["web"]}, "team": ["team:lead:sub"]},
            "agent:solo": {"kind": "agent", "agent": {"state": "idle"}, "team": []},
        }));
        assert_eq!(
            tree_members(&held, "agent:lead"),
            [
                "team:lead:sub",
                "team:sub:worker",
                "team:sub:lead",
                "team:lead:docs"
            ]
        );
        let all = visible(&held, &Filter::default());
        assert_eq!(
            all.trees.keys().collect::<Vec<_>>(),
            ["agent:lead", "team:lead:sub", "team:sub:lead"]
        );
        assert_eq!(
            all.trees["agent:lead"],
            TeamTree {
                members: 4,
                working: 2,
                shown: false
            }
        );
        let mut top = Filter {
            facets: [("level".to_owned(), vec!["top".to_owned()])].into(),
            query: String::new(),
        };
        assert!(visible(&held, &top).trees["agent:lead"].shown);
        top.facets.insert("project".into(), vec!["api".into()]);
        let api = visible(&held, &top);
        assert!(api.trees["agent:lead"].shown);
        assert!(!api.trees["team:lead:sub"].shown);
        assert_eq!(
            api.trees["team:sub:lead"],
            TeamTree {
                members: 2,
                working: 2,
                shown: false
            }
        );
    }

    #[test]
    fn json_wrappers_keep_a_page_they_cannot_patch() {
        assert_eq!(
            apply_json("{\"root\":\"r\"}", "nonsense"),
            "{\"root\":\"r\"}"
        );
        let out = apply_json(
            "{\"rev\":1,\"title\":\"T\",\"root\":\"r\",\"nodes\":{}}",
            "{\"rev\":2,\"set\":{\"r\":{\"kind\":\"text\"}}}",
        );
        assert!(out.contains("\"rev\":2"));
        assert!(visible_json("x", "y").contains("hidden"));
    }

    #[test]
    fn page_view_names_a_pages_folder_page() {
        assert!(ROUTES.contains(&"page_view"));
        assert_eq!(
            page_view(&json!({"page_view": {"page": "gym-log-a1b2c3"}})),
            Some(KitPageView {
                page: "gym-log-a1b2c3".into(),
                preview: false,
                topic: None
            })
        );
        assert_eq!(
            page_view(&json!({"page_view": {"page": "gym-log", "preview": true}}))
                .map(|view| view.preview),
            Some(true)
        );
        for bad in [
            json!({"page_view": {}}),
            json!({"page_view": {"page": ""}}),
            json!({"page_view": {"page": "../secrets"}}),
            json!({"page_view": {"page": ".hidden"}}),
            json!({"page_view": {"page": 7}}),
            json!({"chat": {"topic": "t1"}}),
        ] {
            assert_eq!(page_view(&bad), None, "{bad}");
        }
        assert_eq!(page_view_json("nonsense"), "null");
        assert_eq!(
            page_view(&json!({"page_view": {"page": "gym-log", "topic": "t3"}}))
                .and_then(|view| view.topic),
            Some("t3".into())
        );
        assert_eq!(
            save_as_app_draft("Training log", "2026-10-31-training-log"),
            "Save the page \"Training log\" (2026-10-31-training-log) as an app in my marketplace: run \"vendetta apps add --from-page 2026-10-31-training-log\", fill its agent notes, and check it."
        );
        assert_eq!(
            page_view_json(r#"{"page_view":{"page":"log","preview":"yes"}}"#),
            r#"{"page":"log","preview":false}"#
        );
    }

    #[test]
    fn a_page_preview_names_a_page_and_a_box_a_phone_s_by_default() {
        assert_eq!(
            page_preview(
                &json!({"kind": "page_preview", "page": "preview-vendetta-gym-log", "aspect": 1.5})
            ),
            Some(KitPagePreview {
                page: "preview-vendetta-gym-log".into(),
                aspect: 1.5
            })
        );
        assert_eq!(
            page_preview(&json!({"kind": "page_preview", "page": "p"})).map(|p| p.aspect),
            Some(PREVIEW_ASPECT)
        );
        for aspect in [json!(0.1), json!(9), json!("wide")] {
            assert_eq!(
                page_preview(&json!({"kind": "page_preview", "page": "p", "aspect": aspect}))
                    .map(|p| p.aspect),
                Some(PREVIEW_ASPECT)
            );
        }
        for node in [
            json!({"kind": "page_preview", "page": "../secrets"}),
            json!({"kind": "page_preview", "page": ""}),
            json!({"kind": "page_preview"}),
            json!({"kind": "row", "page": "p"}),
        ] {
            assert_eq!(page_preview(&node), None, "{node}");
        }
        assert_eq!(
            page_preview_json(r#"{"kind":"page_preview","page":"p","aspect":2}"#),
            r#"{"page":"p","aspect":2.0}"#
        );
        assert_eq!(page_preview_json("nope"), "null");
    }
}
