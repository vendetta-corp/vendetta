//! Plugin pages (docs/dev/plugin-ui.md): a page's keyed nodes, the patch
//! between two of its versions, applying one, and what a viewer's filter
//! leaves visible. The worker and messaging diff with it; the apps apply
//! and filter with it.

use crate::fold::Matcher;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

/// The layer's version, which `features.plugin_ui` carries.
pub const VERSION: u32 = 1;

/// A page: its title, its root's key, and every node by key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// The nodes a filter hides, and each counting layout's visible children.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visible {
    pub hidden: Vec<String>,
    pub counts: BTreeMap<String, u32>,
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Whether a node passes: for each facet with picks, one of its values is
/// picked; with a query, one of its search texts holds it. A node that
/// declares neither always passes.
pub fn passes(node: &Value, filter: &Filter, search: &Matcher) -> bool {
    if let Some(facets) = node.get("facets").and_then(Value::as_object) {
        for (facet, picked) in &filter.facets {
            if picked.is_empty() {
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
    let mut hidden: Vec<String> = hidden.into_iter().cloned().collect();
    hidden.sort_unstable();
    Visible { hidden, counts }
}

/// [`apply`] over JSON, as the apps call it: the page back, or the page
/// unchanged when either does not read.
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
}
