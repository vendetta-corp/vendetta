//! Plugin pages (docs/dev/plugin-ui.md): a page's keyed nodes, the patch
//! between two of its versions, applying one, and what a viewer's filter
//! leaves visible. The worker and messaging diff with it; the apps apply
//! and filter with it.

pub mod diff;
pub mod figures;
pub mod layout;
pub mod read;

use crate::fold::Matcher;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
pub use vendetta_plugin_ui::{
    AwayLine, FIELD_MAX, Filter, MULTILINE_MAX, PREVIEW_ASPECT, PREVIEW_WIDTH, Page, Patch, ROUTES,
    TeamTree, VERSION, Visible, apply, diff, field_text, multiline_fields, page_name,
};

/// The facet that shows the cards put away.
pub const AWAY: &str = "away";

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
    let lines: BTreeMap<String, AwayLine> = page
        .nodes
        .iter()
        .filter(|(_, node)| node["put_away"].is_object())
        .filter_map(|(key, node)| Some((key.clone(), away_line(page, node, filter, &search)?)))
        .collect();
    let mut hidden: HashSet<&String> = page
        .nodes
        .iter()
        .filter(|(_, node)| !passes(node, filter, &search))
        .map(|(key, _)| key)
        .collect();
    let idle =
        |(key, node): &(&String, &Value)| node["put_away"].is_object() && !lines.contains_key(*key);
    hidden.extend(page.nodes.iter().filter(idle).map(|(key, _)| key));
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
        lines,
    }
}

/// `put_away` of a row: how many of the cards it names pass the filter once
/// those put away show; none when no card does.
fn away_line(page: &Page, node: &Value, filter: &Filter, search: &Matcher) -> Option<AwayLine> {
    let shows = |filter: &Filter| filter.facets.get(AWAY).is_some_and(|p| !p.is_empty());
    let mut with = filter.clone();
    with.facets.insert(AWAY.into(), vec!["show".into()]);
    let count = |why: &str| {
        strings(&node["put_away"][why])
            .filter_map(|key| page.nodes.get(key))
            .filter(|card| passes(card, &with, search))
            .count()
    };
    let (snoozed, settled) = (count("snoozed"), count("settled"));
    if snoozed + settled == 0 {
        return None;
    }
    let shown = shows(filter);
    let chats = put_away_words(snoozed, settled);
    Some(AwayLine {
        title: format!("{} {chats}", if shown { "Hide" } else { "Show" }),
        pick: if shown { vec![] } else { vec!["show".into()] },
    })
}

/// `2 snoozed chats`, `1 settled chat`, `2 snoozed and 1 settled chats`.
pub fn put_away_words(snoozed: usize, settled: usize) -> String {
    let chats = if snoozed + settled == 1 {
        "chat"
    } else {
        "chats"
    };
    match (snoozed, settled) {
        (n, 0) => format!("{n} snoozed {chats}"),
        (0, n) => format!("{n} settled {chats}"),
        (a, b) => format!("{a} snoozed and {b} settled {chats}"),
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

/// `{page_view: {page, preview?}}`: a pages-folder page by name, opened in
/// the page viewer with its chat, as a `?page=NAME` link opens it; with
/// `preview`, sending and saving are off and no chat shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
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

/// The page a `navigate` route names, when it is a `page_view` with a page's
/// name; nothing for any other route or a name no page has.
pub fn page_view(route: &Value) -> Option<KitPageView> {
    vendetta_plugin_ui::page_view(route).map(|view| KitPageView {
        page: view.page,
        preview: view.preview,
        topic: view.topic,
    })
}

/// What the page viewer's Save as app puts in the page's chat's composer, never
/// sent by itself: the agent is asked to make the page an app in the owner's
/// own marketplace (docs/dev/plans/marketplace.md).
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = saveAsAppDraft))]
pub fn save_as_app_draft(title: &str, page: &str) -> String {
    vendetta_plugin_ui::save_as_app_draft(title, page)
}

/// A `page_preview` node: a pages-folder page drawn small and inert in a box of
/// `aspect` (width over height), by the client's page view in preview mode.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitPagePreview {
    pub page: String,
    pub aspect: f64,
}

/// The page a `page_preview` node draws and its box's shape; nothing for another
/// kind or a name no page has. An aspect out of 0.25 to 4 takes the phone's.
pub fn page_preview(node: &Value) -> Option<KitPagePreview> {
    vendetta_plugin_ui::page_preview(node).map(|preview| KitPagePreview {
        page: preview.page,
        aspect: preview.aspect,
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
    fn the_line_of_cards_put_away_counts_those_the_filter_leaves() {
        let card = |project: &str, provider: &str| {
            json!({"kind": "agent", "only": {"away": ["show"]},
                "facets": {"project": [project], "provider": [provider], "away": ["show"]}})
        };
        let held = page(json!({
            "a": card("web", "claude"), "b": card("web", "codex"), "c": card("api", "claude"),
            "line": {"kind": "row", "put_away": {"snoozed": ["a", "b", "gone"], "settled": ["c"]}},
            "none": {"kind": "row", "put_away": {"snoozed": [], "settled": []}},
        }));
        let filter = |facets: &[(&str, &str)]| Filter {
            facets: facets
                .iter()
                .map(|(facet, value)| ((*facet).to_owned(), vec![(*value).to_owned()]))
                .collect(),
            query: String::new(),
        };
        let line = |facets: &[(&str, &str)]| visible(&held, &filter(facets)).lines.remove("line");
        let said = |facets: &[(&str, &str)]| line(facets).map(|line| line.title);
        assert_eq!(said(&[]).unwrap(), "Show 2 snoozed and 1 settled chats");
        assert_eq!(line(&[]).unwrap().pick, ["show"]);
        let shown = line(&[("away", "show")]).unwrap();
        assert_eq!(shown.title, "Hide 2 snoozed and 1 settled chats");
        assert!(shown.pick.is_empty());
        assert_eq!(said(&[("project", "web")]).unwrap(), "Show 2 snoozed chats");
        assert_eq!(said(&[("project", "api")]).unwrap(), "Show 1 settled chat");
        // One card has the project, another the harness: none has both.
        let neither = [("project", "api"), ("provider", "codex")];
        assert_eq!(said(&neither), None);
        assert!(
            visible(&held, &filter(&neither))
                .hidden
                .contains(&"line".to_owned())
        );
        assert_eq!(
            visible(&held, &Filter::default()).hidden,
            ["a", "b", "c", "none"]
        );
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
        assert_eq!(page_view_json("nonsense"), "null");
        assert_eq!(
            page_view_json(r#"{"page_view":{"page":"log","preview":"yes"}}"#),
            r#"{"page":"log","preview":false}"#
        );
        assert_eq!(
            page_preview_json(r#"{"kind":"page_preview","page":"p","aspect":2}"#),
            r#"{"page":"p","aspect":2.0}"#
        );
        assert_eq!(page_preview_json("nope"), "null");
    }
}
