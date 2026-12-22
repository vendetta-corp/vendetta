//! A plugin's page (docs/dev/plugin-ui.md), drawn with the chooser's own
//! pieces from the keyed nodes the worker holds: layouts as rows, columns,
//! lanes, and tabs; elements as lines; `agent` as the chooser's agent card;
//! tones as colours. A node of a kind or route the chooser does not know is
//! skipped with its subtree. The viewer's filter, focus, and open lane stay
//! here and never reach the plugin.
use crate::dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW};
use crate::ui::Badge as _;
use crate::ui::Shown;
#[cfg(test)]
use chrono::Local;
use chrono::{DateTime, Utc};
use ratatui::{prelude::*, widgets::Paragraph};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
};
use vendetta_kit::ui::{Filter, Page, Visible};
use vendetta_ui_common::icons::{Icon, IconSet};
use vendetta_ui_common::team;

mod controls;
mod document;
mod figures;
mod lanes;
mod navigation;
mod render;
mod routes;

pub(crate) use controls::{Ask, call_params, draw_ask};
pub(crate) use document::{ADD_BG, DEL_BG, wrap};
pub(crate) use routes::{
    NARROW_BELOW, On, Route, agent_since, ago, drawable, needs_update, on, project_color, state,
    state_color, when,
};
use routes::{render, state_icon, strings, text, tone};

/// What the page's agent cards show besides the page: what this client
/// holds of each agent.
pub(crate) struct Look<'a> {
    pub icons: &'a IconSet,
    pub now: DateTime<Utc>,
    pub teams: &'a team::Roster,
    /// Each project's colour, by project and the person sharing it.
    pub colors: &'a HashMap<(String, Option<String>), u8>,
    /// The focused card's answers, as `1 Yes`, read from its agent.
    pub answers: Option<Vec<String>>,
    /// The focused card's approval, all it asks in one line.
    pub request: Option<&'a str>,
    /// Cards answered here, hidden until the page moves them on.
    pub answered: &'a HashSet<String>,
    /// Each asking agent's open secrets request, by its conversation.
    pub asks: &'a HashMap<String, crate::secrets_ui::Ask>,
}

impl Look<'_> {
    fn project(&self, project: &Value) -> Option<(String, Color)> {
        let name = text(&project["name"]);
        if name.is_empty() {
            return None;
        }
        let person = project["person"].as_str().map(str::to_owned);
        let color = self
            .colors
            .get(&(name.to_owned(), person))
            .map_or(MUTED, |color| project_color(*color));
        Some((name.to_owned(), color))
    }
}

/// How tall a node draws: so many rows, or whatever is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Height {
    Rows(u16),
    Fill,
}

/// What a key or click on the page asks the screen to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// An agent card's own open.
    Open(String),
    /// Follow a node's `on`: the node, and the item of its `actions`.
    Follow(On, String, Option<usize>),
    /// Open a page in this one's place, as a picker's choice does: Esc
    /// goes back past it to where this one came from.
    Swap(String),
    /// Ask first, then follow.
    Confirm(String, On, String),
    /// Mark the focused line: start picking, or write the note.
    Mark,
    /// Ask first: the node, the item of its `actions`, and the question.
    Ask(String, Option<usize>, controls::Ask),
    /// Say why nothing happens.
    Say(String),
    /// The focused node's actions, to pick one.
    Menu,
}

/// A page as this viewer sees it: the page, the filter, what has the focus,
/// the open lane and tabs, and where the last drawing put each node that
/// takes the focus.
#[derive(Default)]
pub(crate) struct View {
    pub page: Page,
    pub filter: Filter,
    pub focus: Option<String>,
    /// Typing into the page's search.
    pub searching: bool,
    /// The lane a narrow page shows.
    lane: Option<String>,
    /// Each `tabs` node's open tab.
    tabs: HashMap<String, usize>,
    /// Each lane's first card drawn.
    scroll: RefCell<HashMap<String, usize>>,
    drawn: RefCell<Vec<(String, Rect)>>,
    /// The focused card says all of its approval, as last drawn: it may be allowed there.
    pub said: Cell<bool>,
    narrow: std::cell::Cell<bool>,
    visible: Visible,
    pub(crate) hidden: HashSet<String>,
    /// In a document, the focused node's item: a hunk's line, a tree's
    /// file, a control's option.
    pub cursor: Option<usize>,
    /// The files folded or opened here, and the pickers open.
    opened: HashMap<String, bool>,
    /// The lazy files whose lines were asked for.
    pub loading: HashSet<String>,
    /// The owner's marks drafted on this page, numbered in order.
    pub drafts: Vec<vendetta_kit::diffs::Draft>,
    /// A mark being picked: its node and the line it started on.
    pub marking: Option<(String, usize)>,
    /// Rises with each change the document's rows show.
    generation: u64,
    built: RefCell<document::Built>,
    /// Building the document's rows, which show no focus.
    building: Cell<bool>,
    /// Whether the last drawing was a document, where, and from which row.
    document: Cell<bool>,
    document_area: Cell<Rect>,
    offset: Cell<usize>,
    /// The focus moved by a key: the next drawing brings it into view.
    follow: Cell<bool>,
    /// The lazy files in view that are open and want their lines.
    pub wanted: RefCell<Vec<String>>,
    /// A file opened from its tree, to come on top once drawn.
    pending_top: Option<String>,
    /// What took the focus in the last document drawing, with its item.
    spots: RefCell<Vec<(String, Option<usize>, Rect)>>,
    /// Switches whose flip is on its way: they show busy until it answers.
    pub busy: HashSet<String>,
    /// The agent cards whose team shows as a tree beneath them, by node key.
    pub open_trees: HashSet<String>,
    /// While a tree's card draws, its manager's conversation.
    beneath: RefCell<Option<String>>,
    /// While a document's rows are built: how many sections hold the one
    /// drawn, and where the last one-line heading ended.
    section_depth: Cell<u16>,
    heading_end: Cell<Option<usize>>,
}

impl View {
    pub(crate) fn new(page: Page, filter: Filter) -> Self {
        let mut view = Self {
            page,
            filter,
            ..Self::default()
        };
        view.refilter();
        view
    }

    /// The page after a patch or a reread: the focus stays on its node while
    /// it shows.
    pub(crate) fn set_page(&mut self, page: Page) {
        self.page = page;
        // A lazy file loads no longer once its lines came.
        let nodes = &self.page.nodes;
        self.loading.retain(|key| {
            nodes.get(key).is_some_and(|node| {
                !strings(&node["children"]).any(|child| {
                    nodes
                        .get(child)
                        .is_some_and(|child| child["kind"] == "diff_hunk")
                })
            })
        });
        self.refilter();
    }

    pub(crate) fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.refilter();
    }

    fn refilter(&mut self) {
        self.prune_filter();
        self.visible = vendetta_kit::ui::visible(&self.page, &self.filter);
        self.hidden = self.visible.hidden.iter().cloned().collect();
        self.changed();
    }

    /// Drops persisted filter facet keys no longer offered by this page's `filter_bar`.
    fn prune_filter(&mut self) {
        let Some(bar) = self
            .page
            .nodes
            .values()
            .find(|node| node["kind"] == "filter_bar")
        else {
            return;
        };
        let known: HashSet<&str> = bar["facets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|facet| text(&facet["id"]))
            .collect();
        self.filter
            .facets
            .retain(|id, _| known.contains(id.as_str()));
    }

    /// Whether `key` has the focus, as drawn: never while the document's
    /// rows are built, which show the focus over them.
    fn focused(&self, key: &str) -> bool {
        !self.building.get() && self.focus.as_deref() == Some(key)
    }

    pub(crate) fn node(&self, key: &str) -> Option<&Value> {
        self.page.nodes.get(key)
    }

    /// Whether a node draws: a known kind and route, at this width, through
    /// the filter. A button back to the page this one came from (`back`)
    /// does not: Esc goes back.
    fn shown(&self, key: &str, look: &Look) -> Option<&Value> {
        let node = self.page.nodes.get(key)?;
        let at = match text(&node["show"]) {
            "wide" => !self.narrow.get(),
            "narrow" => self.narrow.get(),
            _ => true,
        };
        let back = node["kind"] == "button" && node["back"] == true;
        (drawable(node)
            && at
            && !back
            && !self.hidden.contains(key)
            && !look.answered.contains(key))
        .then_some(node)
    }

    fn children(&self, node: &Value, field: &str, look: &Look) -> Vec<String> {
        strings(&node[field])
            .filter(|key| self.shown(key, look).is_some())
            .map(str::to_owned)
            .collect()
    }

    /// The facets the page's `filter_bar` shows, if any.
    pub(crate) fn facets(&self) -> Vec<Facet> {
        self.page
            .nodes
            .values()
            .find(|node| node["kind"] == "filter_bar")
            .map(|bar| {
                bar["facets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    // A `line` is picked by the page's rows alone.
                    .filter(|facet| facet["style"] != "line")
                    .map(|facet| Facet {
                        id: text(&facet["id"]).to_owned(),
                        label: text(&facet["label"]).to_owned(),
                        toggle: facet["style"] == "toggle",
                        options: facet["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|option| {
                                (
                                    text(&option["value"]).to_owned(),
                                    text(&option["label"]).to_owned(),
                                )
                            })
                            .filter(|(value, _)| !value.is_empty())
                            .collect(),
                    })
                    .filter(|facet| !facet.id.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The first `lanes` drawn from the root, through layouts.
    fn lanes_key(&self, look: &Look) -> Option<String> {
        let mut seen = HashSet::new();
        let mut stack = vec![self.page.root.clone()];
        while let Some(key) = stack.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let Some(node) = self.shown(&key, look) else {
                continue;
            };
            match text(&node["kind"]) {
                "lanes" => return Some(key),
                "agent" | "lane" => {}
                _ => stack.extend(self.children(node, "children", look).into_iter().rev()),
            }
        }
        None
    }

    /// Each lane and the cards it shows, in order.
    fn lanes(&self, look: &Look) -> Vec<(String, Vec<String>)> {
        let Some(key) = self.lanes_key(look) else {
            return Vec::new();
        };
        let lanes = &self.page.nodes[&key];
        self.children(lanes, "children", look)
            .into_iter()
            .filter(|lane| self.page.nodes[lane]["kind"] == "lane")
            .map(|lane| {
                let cards = self
                    .cards(&lane, look)
                    .into_iter()
                    .map(|(card, _)| card)
                    .collect();
                (lane, cards)
            })
            .collect()
    }

    /// A lane's agent cards in the order drawn, each with its depth: a card,
    /// then, while its tree is open, its team's, theirs within. A node shows
    /// once in a lane, where it comes first.
    fn cards(&self, lane: &str, look: &Look) -> Vec<(String, u16)> {
        let mut cards = Vec::new();
        let mut seen = HashSet::new();
        let top: Vec<String> = self
            .children(&self.page.nodes[lane], "children", look)
            .into_iter()
            .filter(|card| self.page.nodes[card]["kind"] == "agent")
            .collect();
        let mut stack: Vec<(String, u16)> = top.into_iter().rev().map(|key| (key, 0)).collect();
        while let Some((key, depth)) = stack.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.open_trees.contains(&key) {
                stack.extend(
                    self.team(&key, look)
                        .into_iter()
                        .rev()
                        .map(|member| (member, depth + 1)),
                );
            }
            cards.push((key, depth));
        }
        cards
    }

    /// The members of an agent card's team that pass the filter.
    pub(crate) fn team(&self, key: &str, look: &Look) -> Vec<String> {
        let Some(node) = self.page.nodes.get(key) else {
            return Vec::new();
        };
        self.children(node, "team", look)
            .into_iter()
            .filter(|member| self.page.nodes[member]["kind"] == "agent")
            .collect()
    }

    /// Whether an agent card shows a team disclosure: a member of its tree
    /// passes the filter.
    pub(crate) fn has_tree(&self, key: &str, look: &Look) -> bool {
        self.tree_shown(key) && !self.team(key, look).is_empty()
    }

    /// Whether the filter lets a member of `key`'s tree show.
    pub(crate) fn tree_shown(&self, key: &str) -> bool {
        self.visible.trees.get(key).is_some_and(|tree| tree.shown)
    }

    /// Opens or closes the focused card's tree; false when it has no team
    /// to show.
    pub(crate) fn toggle_tree(&mut self, look: &Look) -> bool {
        // A section that folds opens and closes with the same key.
        if self.toggle_section() {
            return true;
        }
        let Some(focus) = self.focus.clone() else {
            return false;
        };
        if self.open_trees.remove(&focus) {
            return true;
        }
        if !self.has_tree(&focus, look) {
            return false;
        }
        self.open_trees.insert(focus);
        true
    }

    /// The filter with the page's first switch, a `toggle` facet, flipped;
    /// none when it has none.
    pub(crate) fn switched(&self) -> Option<Filter> {
        let facet = self.facets().into_iter().find(|facet| facet.toggle)?;
        let (value, _) = facet.options.first()?;
        let mut filter = self.filter.clone();
        let picked = filter.facets.entry(facet.id.clone()).or_default();
        if let Some(at) = picked.iter().position(|known| known == value) {
            picked.remove(at);
        } else {
            picked.push(value.clone());
        }
        filter.facets.retain(|_, picked| !picked.is_empty());
        Some(filter)
    }

    fn count(&self, key: &str, node: &Value, look: &Look) -> usize {
        let counted = self
            .visible
            .counts
            .get(key)
            .map(|count| *count as usize)
            .unwrap_or_else(|| {
                strings(&node["children"])
                    .filter(|child| !self.hidden.contains(*child))
                    .count()
            });
        let answered = strings(&node["children"])
            .filter(|child| look.answered.contains(*child) && !self.hidden.contains(*child))
            .count();
        counted.saturating_sub(answered)
    }

    // MARK: Drawing
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facet {
    pub id: String,
    pub label: String,
    /// A two-way switch: its label off, its one option's on.
    pub toggle: bool,
    pub options: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[cfg(test)]
pub(crate) mod tests;
