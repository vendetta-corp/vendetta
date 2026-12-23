//! Plugin pages (docs/dev/plugin-ui.md): a page's keyed nodes, the patch
//! between two of its versions, applying one, filter/visibility data types,
//! ask field bounds, and page view/preview route readers shared by the worker
//! (`vendetta-plugins`) and client kit (`vendetta-kit`).

pub mod figures;
pub mod read;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
pub use vendetta_app_wire::ui::{Page, Patch};

/// The layer's version, which each `ui` frame carries.
pub const VERSION: u32 = 1;

/// The tones a plugin UI element or status may take.
pub const TONES: &[&str] = &["ask", "alarm", "ok", "accent", "muted"];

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
    /// Each row with `put_away` some of whose cards pass, as it reads now.
    #[serde(default)]
    pub lines: BTreeMap<String, AwayLine>,
}

/// The line that shows or hides a page's cards put away: its words, and what
/// a press makes the `away` facet's picks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayLine {
    pub title: String,
    pub pick: Vec<String>,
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
pub struct PageView {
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
pub fn page_view(route: &Value) -> Option<PageView> {
    let args = route.get("page_view")?;
    let page = args.get("page")?.as_str()?;
    page_name(page).then(|| PageView {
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
pub fn save_as_app_draft(title: &str, page: &str) -> String {
    format!(
        "Save the page \"{title}\" ({page}) as an app in my marketplace: run \"vendetta apps add --from-page {page}\", fill its agent notes, and check it."
    )
}

/// A `page_preview` node: a pages-folder page drawn small and inert in a box of
/// `aspect` (width over height), by the client's page view in preview mode.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PagePreview {
    pub page: String,
    pub aspect: f64,
}

/// A phone's screen, the box a preview takes when its node names none.
pub const PREVIEW_ASPECT: f64 = 390.0 / 844.0;
/// The width a preview's page is laid out at before it is scaled to its box.
pub const PREVIEW_WIDTH: u32 = 390;

/// The page a `page_preview` node draws and its box's shape; nothing for another
/// kind or a name no page has. An aspect out of 0.25 to 4 takes the phone's.
pub fn page_preview(node: &Value) -> Option<PagePreview> {
    if node.get("kind")?.as_str()? != "page_preview" {
        return None;
    }
    let page = node.get("page")?.as_str()?;
    let aspect = node
        .get("aspect")
        .and_then(Value::as_f64)
        .filter(|a| (0.25..=4.0).contains(a))
        .unwrap_or(PREVIEW_ASPECT);
    page_name(page).then(|| PagePreview {
        page: page.to_owned(),
        aspect,
    })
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
    fn page_view_names_a_pages_folder_page() {
        assert!(ROUTES.contains(&"page_view"));
        assert_eq!(
            page_view(&json!({"page_view": {"page": "gym-log-a1b2c3"}})),
            Some(PageView {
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
        assert_eq!(
            page_view(&json!({"page_view": {"page": "gym-log", "topic": "t3"}}))
                .and_then(|view| view.topic),
            Some("t3".into())
        );
        assert_eq!(
            save_as_app_draft("Training log", "2026-10-31-training-log"),
            "Save the page \"Training log\" (2026-10-31-training-log) as an app in my marketplace: run \"vendetta apps add --from-page 2026-10-31-training-log\", fill its agent notes, and check it."
        );
    }

    #[test]
    fn a_page_preview_names_a_page_and_a_box_a_phone_s_by_default() {
        assert_eq!(
            page_preview(
                &json!({"kind": "page_preview", "page": "preview-vendetta-gym-log", "aspect": 1.5})
            ),
            Some(PagePreview {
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
    }
}
