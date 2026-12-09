//! A plugin's page (docs/dev/plugin-ui.md), drawn with the chooser's own
//! pieces from the keyed nodes the worker holds: layouts as rows, columns,
//! lanes, and tabs; elements as lines; `agent` as the chooser's agent card;
//! tones as colours. A node of a kind or route the chooser does not know is
//! skipped with its subtree. The viewer's filter, focus, and open lane stay
//! here and never reach the plugin.
use crate::dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW};
use crate::ui::Badge as _;
use crate::ui::Shown;
use chrono::{DateTime, Datelike, Local, Utc};
use ratatui::{
    prelude::*,
    widgets::{Paragraph, Widget},
};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
};
use vendetta_kit::ui::{Filter, Page, Visible};
use vendetta_ui_common::icons::{Icon, IconSet};
use vendetta_ui_common::team;

fn render(buf: &mut Buffer, widget: impl Widget, area: Rect) {
    widget.render(area.intersection(buf.area), buf);
}

/// Below this width a page draws narrow: one lane at a time, `show: narrow`.
pub(crate) const NARROW_BELOW: u16 = 100;

const KINDS: &[&str] = &[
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
    "segmented",
    "picker",
    "file_tree",
    "diff_file",
    "diff_hunk",
    "thread",
    "toggle_row",
    "meter",
    "sparkline",
    "table",
];

/// The app pages a `navigate` may open here.
const ROUTES: &[&str] = &[
    "new_agent",
    "forward",
    "schedules",
    "schedule",
    "tasks",
    "task",
    "project",
    "home",
    "chat",
    "terminal",
    "settings",
    "plugin_page",
];

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// What a click does, as this client follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum On {
    Page(String),
    Navigate(Route),
    Action,
    Filter(BTreeMap<String, Vec<String>>),
    /// An https page outside the chooser.
    Url(String),
    /// Text for the clipboard.
    Copy(String),
}

/// An app page a `navigate` names, as the chooser opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// The launch dialog, in `project`, its first message `draft`.
    NewAgent {
        project: Option<String>,
        draft: Option<String>,
    },
    /// An agent the owner picks, its message `draft` to finish.
    Forward(String),
    Schedules,
    Schedule(String),
    Tasks,
    Task(String),
    Project {
        name: String,
        person: Option<String>,
    },
    Home,
    /// A chat of the apps, by its topic: here, its agent's pane.
    Chat(String),
    /// The chat of the node's own `chat_key` (a conversation), which only
    /// the apps get as a topic: here, its agent's pane.
    NodeChat,
    /// A pages-folder page by name: a terminal cannot draw it, so its web
    /// link opens in the browser.
    PageView {
        page: String,
        preview: bool,
    },
    Terminal(String),
    Settings,
    /// Another plugin's page, opened as its `nav` entry opens it.
    PluginPage {
        plugin: String,
        page: String,
    },
}

/// An `on` this client can follow, or none.
pub(crate) fn on(value: &Value) -> Option<On> {
    let object = value.as_object()?;
    if let Some(page) = object.get("page").and_then(Value::as_str) {
        return Some(On::Page(page.to_owned()));
    }
    if object.contains_key("action") {
        return Some(On::Action);
    }
    if let Some(copy) = object.get("copy").and_then(Value::as_str) {
        return (!copy.is_empty()).then(|| On::Copy(copy.to_owned()));
    }
    if let Some(url) = object.get("url").and_then(Value::as_str) {
        return url.starts_with("https://").then(|| On::Url(url.to_owned()));
    }
    if let Some(filter) = object.get("filter").and_then(Value::as_object) {
        return Some(On::Filter(
            filter
                .iter()
                .map(|(facet, values)| {
                    (facet.clone(), strings(values).map(str::to_owned).collect())
                })
                .collect(),
        ));
    }
    let (name, args) = object.get("navigate")?.as_object()?.iter().next()?;
    let field = |field: &str| args[field].as_str().map(str::to_owned);
    Some(On::Navigate(match name.as_str() {
        "new_agent" => Route::NewAgent {
            project: field("project"),
            draft: field("draft"),
        },
        "forward" => Route::Forward(field("draft")?),
        "schedules" => Route::Schedules,
        "schedule" => Route::Schedule(field("id")?),
        "tasks" => Route::Tasks,
        "task" => Route::Task(field("id")?),
        "project" => Route::Project {
            name: field("name")?,
            person: field("person"),
        },
        "home" => Route::Home,
        "chat" => match field("topic") {
            Some(topic) => Route::Chat(topic),
            None => Route::NodeChat,
        },
        "page_view" => {
            let view = vendetta_kit::ui::page_view(&serde_json::json!({"page_view": args}))?;
            Route::PageView {
                page: view.page,
                preview: view.preview,
            }
        }
        "terminal" => Route::Terminal(field("topic")?),
        "settings" => Route::Settings,
        "plugin_page" => Route::PluginPage {
            plugin: field("plugin").filter(|plugin| !plugin.is_empty())?,
            page: field("page").filter(|page| !page.is_empty())?,
        },
        _ => return None,
    }))
}

/// Whether this client draws a node: a known kind, and an `on` it can
/// follow when it has one.
pub(crate) fn drawable(node: &Value) -> bool {
    let kind = text(&node["kind"]);
    if !KINDS.contains(&kind) {
        return false;
    }
    match node.get("on") {
        Some(value) if !value.is_null() => {
            on(value).is_some()
                || value["navigate"]
                    .as_object()
                    .and_then(|navigate| navigate.keys().next())
                    .is_some_and(|route| ROUTES.contains(&route.as_str()))
        }
        _ => true,
    }
}

/// A page that marks a node this client cannot draw `required`.
pub(crate) fn needs_update(page: &Page) -> bool {
    page.nodes
        .values()
        .any(|node| node["required"] == true && !drawable(node))
}

/// A project's colour: hue `45 + 30 × color` degrees, as light as the
/// chooser's other accents.
pub(crate) fn project_color(color: u8) -> Color {
    hsl(f64::from((45 + 30 * u32::from(color)) % 360), 0.7, 0.74)
}

fn hsl(hue: f64, saturation: f64, lightness: f64) -> Color {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = hue.rem_euclid(360.0) / 60.0;
    let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (r, g, b) = match sector as u8 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let base = lightness - chroma / 2.0;
    let channel = |value: f64| ((value + base) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(channel(r), channel(g), channel(b))
}

fn tone(value: &Value) -> Option<Color> {
    Some(match value.as_str()? {
        "ask" => YELLOW,
        "alarm" => RED,
        "ok" => GREEN,
        "accent" => BLUE,
        "muted" => MUTED,
        _ => return None,
    })
}

/// An overview state's glyph state; `team_working`, an idle manager whose
/// tree works, the team glyph in the running colour.
pub(crate) fn state(name: &str) -> Option<Shown> {
    Some(match name {
        "running" | "starting" => Shown::Running,
        "team_working" => Shown::TeamWorking,
        "question" => Shown::Input,
        "approval" => Shown::Approval,
        "idle" => Shown::Idle,
        "unknown" => Shown::Unknown,
        _ => return None,
    })
}

pub(crate) fn state_color(state: Option<Shown>) -> Color {
    state.map_or(MUTED, Shown::color)
}

/// A state's glyph, the exited one for none.
fn state_icon(state: Option<Shown>, icons: &IconSet) -> &'static str {
    state.map_or(icons.get(Icon::Exited), |state| state.icon(icons))
}

/// How long ago, briefly.
/// Since when an agent card's age counts: a running turn from when the worker
/// says it began, as the apps' working line does; else its state's last change.
pub(crate) fn agent_since(agent: &Value) -> i64 {
    agent["turn_started_ms"]
        .as_i64()
        .filter(|_| agent["state"] == "running")
        .or_else(|| agent["updated_ms"].as_i64())
        .unwrap_or_default()
}

pub(crate) fn ago(ms: i64, now: DateTime<Utc>) -> String {
    if ms <= 0 {
        return String::new();
    }
    let seconds = (now.timestamp_millis() - ms).max(0) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// A local time: the hour today, else its day too; an all-day time its day.
pub(crate) fn when(ms: i64, all_day: bool, now: DateTime<Utc>) -> String {
    let Some(at) = DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    let local = at.with_timezone(&Local);
    let today = now.with_timezone(&Local).date_naive();
    let days = (local.date_naive() - today).num_days();
    let day = match days {
        0 if all_day => "today".to_owned(),
        0 => String::new(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        2..=6 => local.format("%a").to_string(),
        _ if local.year() == today.year() => local.format("%a %-d %b").to_string(),
        _ => local.format("%-d %b %Y").to_string(),
    };
    match (all_day, day.is_empty()) {
        (true, _) => day,
        (false, true) => local.format("%H:%M").to_string(),
        (false, false) => format!("{day} {}", local.format("%H:%M")),
    }
}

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
    narrow: std::cell::Cell<bool>,
    visible: Visible,
    hidden: HashSet<String>,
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
        self.visible = vendetta_kit::ui::visible(&self.page, &self.filter);
        self.hidden = self.visible.hidden.iter().cloned().collect();
        self.changed();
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

    /// The page's `filter_bar`, if any.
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

    pub(crate) fn draw(&self, frame: &mut Frame, area: Rect, look: &Look) {
        self.draw_into(frame.buffer_mut(), area, look);
    }

    pub(crate) fn draw_into(&self, buf: &mut Buffer, area: Rect, look: &Look) {
        self.narrow.set(area.width < NARROW_BELOW);
        self.drawn.borrow_mut().clear();
        self.document.set(false);
        if needs_update(&self.page) {
            render(
                buf,
                Paragraph::new(Line::styled(
                    "Update Vendetta to see this page.",
                    Style::default().fg(MUTED),
                )),
                area,
            );
            return;
        }
        if self.is_document(look) {
            self.document.set(true);
            self.spots.borrow_mut().clear();
            self.draw_document(buf, area, look);
            return;
        }
        self.draw_node(buf, area, &self.page.root, look);
    }

    /// The nodes that take the focus, as last drawn.
    pub(crate) fn focusable(&self) -> Vec<(String, Rect)> {
        self.drawn.borrow().clone()
    }

    fn height(&self, key: &str, look: &Look) -> Height {
        let Some(node) = self.shown(key, look) else {
            return Height::Rows(0);
        };
        match text(&node["kind"]) {
            "stack" if node["style"] == "strip" => Height::Rows(1),
            "stack" if node["axis"] == "row" => Height::Rows(
                self.children(node, "children", look)
                    .iter()
                    .map(|child| match self.height(child, look) {
                        Height::Rows(rows) => rows,
                        Height::Fill => 1,
                    })
                    .max()
                    .unwrap_or(0),
            ),
            "stack" | "tab" => {
                let mut rows = 0u16;
                for child in self.children(node, "children", look) {
                    match self.height(&child, look) {
                        Height::Rows(child) => rows = rows.saturating_add(child),
                        Height::Fill => return Height::Fill,
                    }
                }
                Height::Rows(rows)
            }
            "lanes" | "grid" | "sections" | "tabs" => Height::Fill,
            "list" => {
                let shown = self.children(node, "children", look).len() as u16;
                if shown == 0 && text(&node["empty"]).is_empty() {
                    Height::Rows(0)
                } else {
                    let title = u16::from(!text(&node["title"]).is_empty());
                    Height::Rows(title + shown.max(1))
                }
            }
            "section" => Height::Rows(
                1 + self
                    .children(node, "children", look)
                    .iter()
                    .map(|child| match self.height(child, look) {
                        Height::Rows(rows) => rows,
                        Height::Fill => 3,
                    })
                    .sum::<u16>(),
            ),
            "empty" => Height::Rows(if text(&node["text"]).is_empty() { 1 } else { 2 }),
            "agent" => Height::Rows(self.card_height(key, node, look)),
            "toggle_row" => Height::Rows(Self::toggle_height(node)),
            "usage" => Height::Rows(0),
            "meter" | "sparkline" | "table" => {
                Height::Rows(figures::lines(node, 80, self.narrow.get()).len() as u16)
            }
            "filter_bar" if self.narrow.get() => Height::Rows(0),
            _ => Height::Rows(1),
        }
    }

    fn draw_node(&self, buf: &mut Buffer, area: Rect, key: &str, look: &Look) {
        if area.is_empty() {
            return;
        }
        let Some(node) = self.shown(key, look) else {
            return;
        };
        match text(&node["kind"]) {
            "stack" if node["style"] == "strip" => self.draw_strip(buf, area, node, look),
            "stack" if node["axis"] == "row" => {
                let children = self.children(node, "children", look);
                let parts = Layout::horizontal(
                    children
                        .iter()
                        .map(|_| Constraint::Fill(1))
                        .collect::<Vec<_>>(),
                )
                .spacing(2)
                .split(area);
                for (child, part) in children.iter().zip(parts.iter()) {
                    self.draw_node(buf, *part, child, look);
                }
            }
            "stack" | "tab" => self.draw_column(buf, area, node, look),
            "lanes" => self.draw_lanes(buf, area, key, node, look),
            "lane" => self.draw_lane(buf, area, key, node, look, true),
            "list" => self.draw_list(buf, area, node, look),
            "grid" => {
                let min = node["min_width"].as_u64().unwrap_or(30).max(10) as u16;
                let columns = (area.width / min).max(1);
                let children = self.children(node, "children", look);
                let rows = children.chunks(usize::from(columns)).count().max(1) as u16;
                let row_height = (area.height / rows).max(1);
                for (index, child) in children.iter().enumerate() {
                    let (row, column) = (index as u16 / columns, index as u16 % columns);
                    let width = area.width / columns;
                    let cell = Rect::new(
                        area.x + column * width,
                        area.y + row * row_height,
                        width.saturating_sub(1),
                        row_height,
                    )
                    .intersection(area);
                    self.draw_node(buf, cell, child, look);
                }
            }
            "sections" => self.draw_column(buf, area, node, look),
            "section" => {
                let title = Rect { height: 1, ..area };
                render(
                    buf,
                    Paragraph::new(Line::styled(
                        text(&node["title"]).to_owned(),
                        Style::default().fg(FG).bold(),
                    )),
                    title,
                );
                let rest = Rect {
                    y: area.y + 1,
                    height: area.height.saturating_sub(1),
                    ..area
                };
                self.draw_column(buf, rest, node, look);
            }
            "tabs" => self.draw_tabs(buf, area, key, node, look),
            "header" => self.draw_header(buf, area, node, look),
            "text" => {
                let style = match text(&node["style"]) {
                    "title" => Style::default().fg(FG).bold(),
                    "caption" | "kicker" => Style::default().fg(MUTED),
                    _ => Style::default().fg(FG),
                };
                let style = tone(&node["tone"]).map_or(style, |color| style.fg(color));
                render(
                    buf,
                    Paragraph::new(Line::styled(
                        dialog::one_line(text(&node["text"])).into_owned(),
                        style,
                    )),
                    area,
                );
            }
            "badge" => {
                let shown = match node["count"].as_u64() {
                    Some(count) => count.to_string(),
                    None => text(&node["text"]).to_owned(),
                };
                render(
                    buf,
                    Paragraph::new(Span::styled(
                        shown,
                        Style::default().fg(tone(&node["tone"]).unwrap_or(MUTED)),
                    )),
                    area,
                );
            }
            "button" => {
                let line = self.button_line(key, node);
                let width = line.width() as u16;
                let at = Rect {
                    width: width.min(area.width),
                    height: 1,
                    ..area
                };
                render(buf, Paragraph::new(line), at);
                self.drawn.borrow_mut().push((key.to_owned(), at));
            }
            "row" => self.draw_row(buf, area, key, node, look, false),
            "notice" => self.draw_notice(buf, area, key, node, look),
            "filter_bar" => self.draw_filter_bar(buf, area, look),
            "empty" => {
                let mut lines = vec![Line::styled(
                    text(&node["title"]).to_owned(),
                    Style::default().fg(MUTED).bold(),
                )];
                if !text(&node["text"]).is_empty() {
                    lines.push(Line::styled(
                        text(&node["text"]).to_owned(),
                        Style::default().fg(MUTED),
                    ));
                }
                render(buf, Paragraph::new(lines), area);
            }
            "agent" => self.draw_card(buf, area, key, node, look),
            "toggle_row" => self.draw_toggle(buf, area, key, node, look),
            "meter" | "sparkline" | "table" => render(
                buf,
                Paragraph::new(figures::lines(
                    node,
                    usize::from(area.width),
                    self.narrow.get(),
                )),
                area,
            ),
            _ => {}
        }
    }

    /// Children one under another, each its height and those that fill
    /// sharing the rest.
    fn draw_column(&self, buf: &mut Buffer, area: Rect, node: &Value, look: &Look) {
        let children = self.children(node, "children", look);
        let heights: Vec<Height> = children
            .iter()
            .map(|child| self.height(child, look))
            .collect();
        let constraints: Vec<Constraint> = heights
            .iter()
            .map(|height| match height {
                Height::Rows(rows) => Constraint::Length(*rows),
                Height::Fill => Constraint::Fill(1),
            })
            .collect();
        let parts = Layout::vertical(constraints).split(area);
        for (child, part) in children.iter().zip(parts.iter()) {
            self.draw_node(buf, *part, child, look);
        }
    }

    fn draw_header(&self, buf: &mut Buffer, area: Rect, node: &Value, look: &Look) {
        let mut spans = vec![Span::styled(
            text(&node["title"]).to_owned(),
            Style::default().fg(FG).bold(),
        )];
        if !self.narrow.get() && !text(&node["subtitle"]).is_empty() {
            spans.push(Span::styled(
                format!("  {}", text(&node["subtitle"])),
                Style::default().fg(MUTED),
            ));
        }
        if node["search"] == true && (self.searching || !self.filter.query.is_empty()) {
            spans.push(Span::styled("  / ", Style::default().fg(BLUE).bold()));
            spans.push(Span::styled(
                self.filter.query.clone(),
                Style::default().fg(FG),
            ));
            if self.searching {
                spans.push(Span::styled("█", Style::default().fg(BLUE)));
            }
        }
        let trailing = self.children(node, "trailing", look);
        let buttons: Vec<(String, Line)> = trailing
            .iter()
            .filter_map(|key| {
                let node = self.page.nodes.get(key)?;
                (node["kind"] == "button").then(|| (key.clone(), self.button_line(key, node)))
            })
            .collect();
        let right: u16 = buttons
            .iter()
            .map(|(_, line)| line.width() as u16 + 1)
            .sum();
        render(
            buf,
            Paragraph::new(Line::from(spans)),
            Rect {
                width: area.width.saturating_sub(right),
                height: 1,
                ..area
            },
        );
        let mut x = area.right().saturating_sub(right);
        for (key, line) in buttons {
            let width = line.width() as u16;
            let at = Rect::new(x, area.y, width, 1).intersection(area);
            render(buf, Paragraph::new(line), at);
            self.drawn.borrow_mut().push((key, at));
            x += width + 1;
        }
    }

    fn button_line(&self, key: &str, node: &Value) -> Line<'static> {
        let focused = self.focused(key);
        let label = text(&node["label"]);
        let style = match text(&node["style"]) {
            "primary" => Style::default().fg(dialog::BG).bg(BLUE).bold(),
            "ghost" => Style::default().fg(BLUE),
            _ => Style::default().fg(FG).bg(SURFACE),
        };
        let style = if focused {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        };
        let icon = if text(&node["icon"]["symbol"]) == "plus" {
            "+ "
        } else {
            ""
        };
        Line::from(Span::styled(format!(" {icon}{label} "), style))
    }

    fn draw_filter_bar(&self, buf: &mut Buffer, area: Rect, _look: &Look) {
        let mut spans = Vec::new();
        for facet in self.facets() {
            if facet.toggle
                && let Some((value, on_label)) = facet.options.first()
            {
                let on = self
                    .filter
                    .facets
                    .get(&facet.id)
                    .is_some_and(|picked| picked.contains(value));
                let side = |label: &str, active: bool| {
                    Span::styled(
                        format!(" {label} "),
                        if active {
                            Style::default().fg(BLUE).bold().reversed()
                        } else {
                            Style::default().fg(MUTED)
                        },
                    )
                };
                spans.push(side(&facet.label, !on));
                spans.push(side(on_label, on));
                spans.push(Span::raw("   "));
                continue;
            }
            let picked = self
                .filter
                .facets
                .get(&facet.id)
                .filter(|picked| !picked.is_empty());
            let words = match picked {
                Some(picked) => picked
                    .iter()
                    .map(|value| {
                        facet
                            .options
                            .iter()
                            .find(|(option, _)| option == value)
                            .map_or(value.as_str(), |(_, label)| label.as_str())
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                None => "all".to_owned(),
            };
            spans.push(Span::styled(
                format!("{}: ", facet.label),
                Style::default().fg(MUTED),
            ));
            spans.push(Span::styled(
                words,
                if picked.is_some() {
                    Style::default().fg(BLUE).bold()
                } else {
                    Style::default().fg(FG)
                },
            ));
            spans.push(Span::raw("   "));
        }
        render(buf, Paragraph::new(Line::from(spans)), area);
    }

    fn draw_list(&self, buf: &mut Buffer, area: Rect, node: &Value, look: &Look) {
        let mut area = area;
        let title = text(&node["title"]);
        if !title.is_empty() {
            render(
                buf,
                Paragraph::new(Line::styled(
                    title.to_owned(),
                    Style::default().fg(FG).bold(),
                )),
                Rect { height: 1, ..area },
            );
            area.y += 1;
            area.height = area.height.saturating_sub(1);
        }
        let children = self.children(node, "children", look);
        if children.is_empty() {
            render(
                buf,
                Paragraph::new(Line::styled(
                    format!("  {}", text(&node["empty"])),
                    Style::default().fg(MUTED),
                )),
                Rect { height: 1, ..area },
            );
            return;
        }
        for (row, child) in children.iter().enumerate() {
            let line = Rect {
                y: area.y + row as u16,
                height: 1,
                ..area
            };
            if line.y >= area.bottom() {
                break;
            }
            match self.page.nodes.get(child) {
                Some(child_node) if child_node["kind"] == "row" => {
                    self.draw_row(buf, line, child, child_node, look, true)
                }
                _ => self.draw_node(buf, line, child, look),
            }
        }
    }

    /// A row's or a strip part's inline parts.
    fn spans(&self, node: &Value, look: &Look) -> Vec<Span<'static>> {
        node["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|span| {
                let style = tone(&span["tone"])
                    .map_or(Style::default().fg(FG), |color| Style::default().fg(color));
                let style = if span["faint"] == true {
                    style.fg(MUTED)
                } else {
                    style
                };
                match span["time"].as_i64() {
                    Some(ms) => {
                        let words = match text(&span["style"]) {
                            "age" => ago(ms, look.now),
                            _ => when(ms, span["all_day"] == true, look.now),
                        };
                        Span::styled(words, style)
                    }
                    None => Span::styled(text(&span["text"]).to_owned(), style),
                }
            })
            .collect()
    }

    fn draw_row(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
        listed: bool,
    ) {
        let line = self.row_line(key, node, look, listed);
        render(buf, Paragraph::new(line), area);
        if node.get("on").is_some_and(|on| !on.is_null()) {
            self.drawn.borrow_mut().push((key.to_owned(), area));
        }
    }

    fn row_line(&self, key: &str, node: &Value, look: &Look, listed: bool) -> Line<'static> {
        let focused = self.focused(key);
        let mut spans = vec![Span::styled(
            if focused { "▌" } else { " " },
            Style::default().fg(BLUE),
        )];
        if let Some((_, color)) = look.project(&node["project"]) {
            spans.push(Span::styled("▍", Style::default().fg(color)));
        }
        let kicker = text(&node["kicker"]);
        if !kicker.is_empty() {
            spans.push(Span::styled(
                format!("{kicker} "),
                Style::default()
                    .fg(tone(&node["tone"]).unwrap_or(MUTED))
                    .bold(),
            ));
        }
        let mut parts = self.spans(node, look);
        // A row with an icon, such as an app's tile, leads with its name; the
        // others with their first part, such as when.
        let listed = listed && node.get("icon").is_none_or(Value::is_null);
        if listed && !parts.is_empty() {
            // The first part leads, in the row's tone; a faint one, such as
            // a change's branch or a commit's hash, stays faint.
            let lead = parts.remove(0);
            let faint = node["spans"][0]["faint"] == true;
            let color = tone(&node["tone"]).unwrap_or(if faint { MUTED } else { FG });
            spans.push(Span::styled(
                format!("{} ", lead.content),
                lead.style.fg(color),
            ));
        }
        let title = text(&node["title"]);
        if !title.is_empty() {
            spans.push(Span::styled(
                format!("{} ", dialog::one_line(title)),
                Style::default().fg(FG),
            ));
        }
        // Its parts a space apart, as the apps set them apart.
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(part);
        }
        if let Some((name, _)) = look.project(&node["project"]) {
            spans.push(Span::styled(
                format!(" · {name}"),
                Style::default().fg(MUTED),
            ));
        }
        let line = Line::from(spans);
        if focused {
            line.style(Style::default().bg(SURFACE))
        } else {
            line
        }
    }

    fn draw_notice(&self, buf: &mut Buffer, area: Rect, key: &str, node: &Value, look: &Look) {
        let line = self.notice_line(key, node, look);
        render(buf, Paragraph::new(line), Rect { height: 1, ..area });
        if node.get("on").is_some_and(|on| !on.is_null()) {
            self.drawn
                .borrow_mut()
                .push((key.to_owned(), Rect { height: 1, ..area }));
        }
    }

    fn notice_line(&self, key: &str, node: &Value, look: &Look) -> Line<'static> {
        let focused = self.focused(key);
        let color = tone(&node["tone"]).unwrap_or(YELLOW);
        let mut spans = vec![
            Span::styled(if focused { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(
                format!("{} ", text(&node["kicker"])),
                Style::default().fg(color).bold(),
            ),
            Span::styled(
                dialog::one_line(text(&node["text"])).into_owned(),
                Style::default().fg(FG),
            ),
        ];
        if let Some((name, project)) = look.project(&node["project"]) {
            spans.push(Span::styled("  ▍", Style::default().fg(project)));
            spans.push(Span::styled(name, Style::default().fg(MUTED)));
        }
        let line = Line::from(spans);
        if focused {
            line.style(Style::default().bg(SURFACE))
        } else {
            line
        }
    }

    /// A footer bar: each part a kicker and its parts, `│` between them.
    fn draw_strip(&self, buf: &mut Buffer, area: Rect, node: &Value, look: &Look) {
        let mut x = area.x;
        for (index, child) in self.children(node, "children", look).iter().enumerate() {
            let Some(part) = self.page.nodes.get(child) else {
                continue;
            };
            if part["kind"] != "row" {
                continue;
            }
            let focused = self.focused(child);
            let mut spans = Vec::new();
            if index > 0 {
                spans.push(Span::styled(" │ ", Style::default().fg(SURFACE)));
            }
            let kicker = text(&part["kicker"]);
            if !kicker.is_empty() {
                spans.push(Span::styled(
                    format!("{kicker} "),
                    Style::default().fg(MUTED),
                ));
            }
            let title = text(&part["title"]);
            if !title.is_empty() {
                spans.push(Span::styled(format!("{title} "), Style::default().fg(FG)));
            }
            for span in self.spans(part, look) {
                spans.push(Span::styled(format!("{} ", span.content), span.style));
            }
            let line = Line::from(spans);
            let width = (line.width() as u16).min(area.right().saturating_sub(x));
            let at = Rect::new(x, area.y, width, 1);
            let line = if focused {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            };
            render(buf, Paragraph::new(line), at);
            if part.get("on").is_some_and(|on| !on.is_null()) {
                self.drawn.borrow_mut().push((child.clone(), at));
            }
            x += width;
            if x >= area.right() {
                break;
            }
        }
    }

    fn draw_tabs(&self, buf: &mut Buffer, area: Rect, key: &str, node: &Value, look: &Look) {
        let Some((open, bar)) = self.tab_bar(key, node, look) else {
            return;
        };
        render(buf, Paragraph::new(bar), Rect { height: 1, ..area });
        let rest = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(1),
            ..area
        };
        self.draw_node(buf, rest, &open, look);
    }

    /// A tabs node's open tab, and the bar of its tabs' titles, that one
    /// marked; `None` without tabs.
    pub(super) fn tab_bar(
        &self,
        key: &str,
        node: &Value,
        look: &Look,
    ) -> Option<(String, Line<'static>)> {
        let tabs: Vec<String> = self
            .children(node, "children", look)
            .into_iter()
            .filter(|tab| self.page.nodes[tab]["kind"] == "tab")
            .collect();
        let open = self
            .tabs
            .get(key)
            .copied()
            .unwrap_or(0)
            .min(tabs.len().checked_sub(1)?);
        let spans: Vec<Span> = tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let title = format!(" {} ", text(&self.page.nodes[tab]["title"]));
                if index == open {
                    Span::styled(title, Style::default().fg(BLUE).bold().underlined())
                } else {
                    Span::styled(title, Style::default().fg(MUTED))
                }
            })
            .collect();
        Some((tabs[open].clone(), Line::from(spans)))
    }

    fn draw_lanes(&self, buf: &mut Buffer, area: Rect, key: &str, node: &Value, look: &Look) {
        let lanes: Vec<String> = self
            .children(node, "children", look)
            .into_iter()
            .filter(|lane| self.page.nodes[lane]["kind"] == "lane")
            .collect();
        if lanes.is_empty() {
            return;
        }
        if !self.narrow.get() {
            let parts = Layout::horizontal(
                lanes
                    .iter()
                    .map(|_| Constraint::Fill(1))
                    .collect::<Vec<_>>(),
            )
            .spacing(1)
            .split(area);
            for (lane, part) in lanes.iter().zip(parts.iter()) {
                self.draw_lane(buf, *part, lane, &self.page.nodes[lane], look, true);
            }
            return;
        }
        // Narrow: tabs with counts, and the open lane under them.
        let open = self.open_lane(key, &lanes, look);
        let mut spans = Vec::new();
        for lane in &lanes {
            let node = &self.page.nodes[lane];
            let title = match text(&node["tab_title"]) {
                "" => text(&node["title"]),
                title => title,
            };
            let count = if node["count"] != "none" && node["tab_count"] != false {
                format!(" {}", self.count(lane, node, look))
            } else {
                String::new()
            };
            let style = if *lane == open {
                Style::default().fg(BLUE).bold().underlined()
            } else {
                Style::default().fg(MUTED)
            };
            spans.push(Span::styled(format!(" {title}{count} "), style));
        }
        render(
            buf,
            Paragraph::new(Line::from(spans)),
            Rect { height: 1, ..area },
        );
        let rest = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(1),
            ..area
        };
        self.draw_lane(buf, rest, &open, &self.page.nodes[&open], look, false);
    }

    /// The lane a narrow page shows: the one chosen, else the page's `open`.
    fn open_lane(&self, lanes_key: &str, lanes: &[String], look: &Look) -> String {
        if let Some(lane) = self.lane.as_ref().filter(|lane| lanes.contains(lane)) {
            return lane.clone();
        }
        // The focused card's lane, then the page's.
        if let Some(focus) = &self.focus
            && let Some((lane, _)) = self
                .lanes(look)
                .into_iter()
                .find(|(_, cards)| cards.contains(focus))
        {
            return lane;
        }
        let named = text(&self.page.nodes[lanes_key]["open"]);
        lanes
            .iter()
            .find(|lane| *lane == named)
            .unwrap_or(&lanes[0])
            .clone()
    }

    fn draw_lane(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
        titled: bool,
    ) {
        let mut area = area;
        if titled {
            let glyph = state(text(&node["state"]));
            let color = tone(&node["tone"]).unwrap_or(match glyph {
                Some(state) => state_color(Some(state)),
                None => MUTED,
            });
            let mut spans = vec![
                Span::styled(
                    format!("{} ", state_icon(glyph, look.icons)),
                    Style::default().fg(color),
                ),
                Span::styled(
                    text(&node["title"]).to_owned(),
                    Style::default().fg(FG).bold(),
                ),
            ];
            if node["count"] != "none" {
                spans.push(Span::styled(
                    format!(" {}", self.count(key, node, look)),
                    Style::default().fg(MUTED),
                ));
            }
            render(
                buf,
                Paragraph::new(Line::from(spans)),
                Rect { height: 1, ..area },
            );
            area.y += 1;
            area.height = area.height.saturating_sub(1);
        }
        let children = self.children(node, "children", look);
        let cards = self.cards(key, look);
        let footer = self.children(node, "footer", look);
        let footer_rows: u16 = footer
            .iter()
            .map(|child| match self.height(child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            })
            .sum();
        let body = Rect {
            height: area.height.saturating_sub(footer_rows),
            ..area
        };
        if children.is_empty() {
            render(
                buf,
                Paragraph::new(Line::styled(
                    text(&node["empty"]).to_owned(),
                    Style::default().fg(MUTED),
                )),
                Rect { height: 1, ..body },
            );
        } else {
            // Its cards with their open trees, and anything else it holds.
            let mut drawn: Vec<(String, u16)> = Vec::new();
            for child in &children {
                if self.page.nodes[child]["kind"] == "agent" {
                    // A card shown in an open tree above stays there.
                    if let Some(at) = cards
                        .iter()
                        .position(|(card, depth)| card == child && *depth == 0)
                    {
                        let end = cards[at + 1..]
                            .iter()
                            .position(|(_, depth)| *depth == 0)
                            .map_or(cards.len(), |next| at + 1 + next);
                        drawn.extend(cards[at..end].iter().cloned());
                    }
                } else {
                    drawn.push((child.clone(), 0));
                }
            }
            self.draw_cards(buf, body, key, &drawn, look);
        }
        let mut y = area.y + body.height;
        for child in footer {
            let rows = match self.height(&child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            };
            let at = Rect {
                y,
                height: rows.min(area.bottom().saturating_sub(y)),
                ..area
            };
            self.draw_node(buf, at, &child, look);
            y += rows;
        }
    }

    /// A lane's children from its first one shown, which moves to keep the
    /// focus in view, with a line saying how many more lie above or below.
    fn draw_cards(
        &self,
        buf: &mut Buffer,
        area: Rect,
        lane: &str,
        entries: &[(String, u16)],
        look: &Look,
    ) {
        let children: Vec<&String> = entries.iter().map(|(key, _)| key).collect();
        let heights: Vec<u16> = children
            .iter()
            .map(|child| match self.height(child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            })
            .collect();
        let mut first = self
            .scroll
            .borrow()
            .get(lane)
            .copied()
            .unwrap_or(0)
            .min(children.len().saturating_sub(1));
        let focused = self
            .focus
            .as_ref()
            .and_then(|focus| children.iter().position(|child| *child == focus));
        // Room for a line above and below when they say more.
        let fits = |from: usize, to: usize| {
            let more_above = u16::from(from > 0);
            let below = u16::from(to + 1 < children.len());
            heights[from..=to].iter().sum::<u16>() + more_above + below <= area.height
        };
        if let Some(focused) = focused {
            if focused < first {
                first = focused;
            }
            while first < focused && !fits(first, focused) {
                first += 1;
            }
        }
        self.scroll.borrow_mut().insert(lane.to_owned(), first);
        let mut y = area.y;
        if first > 0 {
            render(
                buf,
                Paragraph::new(Line::styled(
                    format!("  ↑ {} more", first),
                    Style::default().fg(MUTED),
                )),
                Rect::new(area.x, y, area.width, 1),
            );
            y += 1;
        }
        for (index, child) in children.iter().enumerate().skip(first) {
            let rows = heights[index];
            let last = index + 1 == children.len();
            let room = area.bottom().saturating_sub(y + u16::from(!last));
            if rows > room {
                let rest = children.len() - index;
                render(
                    buf,
                    Paragraph::new(Line::styled(
                        format!("  ↓ {rest} more"),
                        Style::default().fg(MUTED),
                    )),
                    Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
                );
                break;
            }
            // A tree's member, indented beneath its manager, the card above
            // at one level less.
            let depth = entries[index].1;
            let indent = (depth * 2).min(area.width / 2);
            *self.beneath.borrow_mut() = (depth > 0)
                .then(|| {
                    entries[..index]
                        .iter()
                        .rev()
                        .find(|(_, above)| *above < depth)
                })
                .flatten()
                .and_then(|(manager, _)| self.page.nodes.get(manager))
                .map(|manager| text(&manager["agent"]["conversation_key"]).to_owned());
            self.draw_node(
                buf,
                Rect::new(area.x + indent, y, area.width - indent, rows),
                child,
                look,
            );
            self.beneath.borrow_mut().take();
            y += rows;
        }
    }

    fn card_height(&self, key: &str, node: &Value, look: &Look) -> u16 {
        let agent = &node["agent"];
        if let Some(ask) = look.asks.get(text(&agent["conversation_key"])) {
            // Its title, its project and provider, the request, and a gap.
            let more = if self.focused(key) { ask_rows(ask) } else { 0 };
            return 2 + 1 + more + 1;
        }
        let detail = u16::from(!detail_of(agent).is_empty());
        let answers = u16::from(self.focused(key) && look.answers.is_some());
        let team = u16::from(self.has_tree(key, look));
        // Its title, its project and provider, what it does, its team, and a gap.
        2 + detail + answers + team + 1
    }

    /// The chooser's agent card: the state glyph, title, and age; its
    /// project's mark, provider, team, and mute; what it asks or does; and,
    /// focused, the answers it can take here.
    fn draw_card(&self, buf: &mut Buffer, area: Rect, key: &str, node: &Value, look: &Look) {
        let agent = &node["agent"];
        let focused = self.focused(key);
        let width = usize::from(area.width.saturating_sub(1));
        let glyph = state(text(&agent["state"]));
        let icon = state_icon(glyph, look.icons);
        let provider = text(&agent["provider"]);
        let named;
        let title = match text(&agent["title"]) {
            "" => {
                named = crate::harnesses::name(provider);
                &named
            }
            title => title,
        };
        let age = ago(agent_since(agent), look.now);
        let tags = match self.beneath.borrow().as_deref() {
            Some(manager) => look
                .teams
                .tags_beneath(text(&agent["conversation_key"]), manager),
            None => look.teams.tags(text(&agent["conversation_key"])),
        };
        let room = width.saturating_sub(dialog::width(icon) + 2 + dialog::width(&age));
        let fitted = team::fit(
            &dialog::one_line(title),
            tags.manager,
            "",
            tags.member.as_deref(),
            room,
        );
        let gap =
            width.saturating_sub(dialog::width(icon) + 1 + fitted.width() + dialog::width(&age));
        let mut first = vec![
            Span::styled(if focused { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(format!("{icon} "), Style::default().fg(state_color(glyph))),
        ];
        first.extend(tag_spans(fitted, Style::default().fg(FG).bold()));
        first.push(Span::raw(" ".repeat(gap)));
        first.push(Span::styled(age, Style::default().fg(MUTED)));
        let mut second = vec![Span::raw(" ")];
        let project = serde_json::json!({
            "name": agent["project"],
            "person": agent["shared"]["person"],
        });
        if let Some((name, color)) = look.project(&project) {
            second.push(Span::styled("▍", Style::default().fg(color)));
            second.push(Span::styled(
                format!("{} ", dialog::head(&name, width / 2)),
                Style::default().fg(MUTED),
            ));
        }
        let (badge, badge_color) = look.icons.badge(provider);
        second.push(Span::styled(format!("{badge} "), badge_color));
        if agent["muted"] == true {
            second.push(Span::styled(
                format!("{} ", look.icons.get(Icon::Muted)),
                Style::default().fg(MUTED),
            ));
        }
        if let Some(schedule) = agent["schedule"].as_str() {
            second.push(Span::styled(
                format!("{} {schedule}", look.icons.get(Icon::Clock)),
                Style::default().fg(MUTED),
            ));
        }
        let mut lines = vec![Line::from(first), Line::from(second)];
        let detail = detail_of(agent);
        if let Some(ask) = look.asks.get(text(&agent["conversation_key"])) {
            ask_lines(&mut lines, ask, focused, width, look);
        } else if !detail.is_empty() {
            lines.push(Line::styled(
                format!(
                    " {}",
                    dialog::head(&dialog::one_line(&detail), width.saturating_sub(1))
                ),
                Style::default().fg(if matches!(glyph, Some(Shown::Input | Shown::Approval)) {
                    FG
                } else {
                    MUTED
                }),
            ));
        }
        if !look.asks.contains_key(text(&agent["conversation_key"])) && self.has_tree(key, look) {
            lines.push(self.disclosure(key, look));
        }
        if focused
            && !look.asks.contains_key(text(&agent["conversation_key"]))
            && let Some(answers) = &look.answers
        {
            let mut spans = vec![Span::raw(" ")];
            for (index, answer) in answers.iter().enumerate() {
                spans.push(Span::styled(
                    format!("{}", index + 1),
                    Style::default().fg(BLUE).bold(),
                ));
                spans.push(Span::styled(
                    format!(" {answer}  "),
                    Style::default().fg(FG),
                ));
            }
            lines.push(Line::from(spans));
        }
        let lines: Vec<Line> = if focused {
            lines
                .into_iter()
                .map(|line| line.style(Style::default().bg(SURFACE)))
                .collect()
        } else {
            lines
        };
        let card = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        render(buf, Paragraph::new(lines), card);
        self.drawn.borrow_mut().push((key.to_owned(), card));
    }

    /// A card's team disclosure: open or closed, how many members its tree
    /// has at any depth, and how many of them work, as the kit counts them.
    fn disclosure(&self, key: &str, look: &Look) -> Line<'static> {
        let open = self.open_trees.contains(key);
        let tree = self.visible.trees.get(key).copied().unwrap_or_default();
        let working = tree.working;
        let members = match tree.members {
            1 => "1 member".to_owned(),
            count => format!("{count} members"),
        };
        let mut spans = vec![
            Span::raw(" "),
            Span::styled(
                format!(
                    "{} ",
                    look.icons.get(if open {
                        Icon::Expanded
                    } else {
                        Icon::Collapsed
                    })
                ),
                Style::default().fg(BLUE),
            ),
            Span::styled(members, Style::default().fg(MUTED)),
        ];
        if working > 0 {
            spans.push(Span::styled(
                format!(" · {working} working"),
                Style::default().fg(GREEN),
            ));
        }
        Line::from(spans)
    }

    // MARK: Keys

    /// Moves the focus that way: along a lane's cards and between lanes by
    /// their order, as the apps do, else to the nearest node drawn there.
    /// Narrow, Left and Right with nothing that way switch lanes.
    /// The first card drawn, else the first notice: what the page selects
    /// as it opens.
    fn opening(&self, drawn: &[(String, Rect)]) -> Option<String> {
        let first = |kind: &str| {
            drawn
                .iter()
                .find(|(key, _)| {
                    self.page
                        .nodes
                        .get(key)
                        .is_some_and(|node| node["kind"] == kind)
                })
                .map(|(key, _)| key.clone())
        };
        let opened = first("agent").or_else(|| first("notice"));
        if self.document.get() {
            return opened
                .or_else(|| first("row"))
                .or_else(|| first("diff_file"))
                .or_else(|| first("section"));
        }
        opened
    }

    /// Selects what the page opens on once it is drawn, while nothing is
    /// selected.
    pub(crate) fn settle(&mut self) {
        if self.focus.is_none() {
            self.focus = self.opening(&self.focusable());
        }
    }

    pub(crate) fn step(&mut self, direction: Direction, look: &Look) {
        if self.document.get() {
            return self.document_step(direction);
        }
        let drawn = self.focusable();
        let lanes = self.lanes(look);
        let Some(focus) = self.focus.clone().filter(|focus| {
            drawn.iter().any(|(key, _)| key == focus)
                || lanes.iter().any(|(_, cards)| cards.contains(focus))
        }) else {
            self.focus = self
                .opening(&drawn)
                .or_else(|| drawn.first().map(|(key, _)| key.clone()));
            return;
        };
        let at_lane = lanes.iter().position(|(_, cards)| cards.contains(&focus));
        if let Some(lane) = at_lane {
            let cards = &lanes[lane].1;
            let index = cards.iter().position(|card| *card == focus).unwrap_or(0);
            match direction {
                Direction::Down if index + 1 < cards.len() => {
                    self.focus = Some(cards[index + 1].clone());
                    return;
                }
                Direction::Up if index > 0 => {
                    self.focus = Some(cards[index - 1].clone());
                    return;
                }
                Direction::Left | Direction::Right => {
                    let forward = direction == Direction::Right;
                    let others: Vec<usize> = if forward {
                        (lane + 1..lanes.len()).collect()
                    } else {
                        (0..lane).rev().collect()
                    };
                    if self.narrow.get() {
                        // The next lane opens, even with no card to focus.
                        if let Some(&next) = others.first() {
                            self.lane = Some(lanes[next].0.clone());
                            let cards = &lanes[next].1;
                            self.focus = cards
                                .get(crate::select::within(index, cards.len()))
                                .cloned();
                        }
                        return;
                    }
                    if let Some(next) = others.into_iter().find(|next| !lanes[*next].1.is_empty()) {
                        let cards = &lanes[next].1;
                        self.focus = Some(cards[index.min(cards.len() - 1)].clone());
                        return;
                    }
                }
                _ => {}
            }
        }
        // The nearest node drawn that way.
        let Some((_, from)) = drawn.iter().find(|(key, _)| *key == focus) else {
            return;
        };
        let center = |rect: &Rect| {
            (
                i32::from(rect.x) * 2 + i32::from(rect.width),
                i32::from(rect.y) * 2 + i32::from(rect.height),
            )
        };
        let (fx, fy) = center(from);
        let best = drawn
            .iter()
            .filter(|(key, _)| *key != focus)
            .filter_map(|(key, rect)| {
                let (x, y) = center(rect);
                let (dx, dy) = (x - fx, y - fy);
                let (along, across) = match direction {
                    Direction::Up => (-dy, dx),
                    Direction::Down => (dy, dx),
                    Direction::Left => (-dx, dy),
                    Direction::Right => (dx, dy),
                };
                (along > 0).then_some((along + across.abs() * 2, key))
            })
            .min_by_key(|(score, _)| *score)
            .map(|(_, key)| key.clone());
        if let Some(best) = best {
            self.focus = Some(best);
        } else if self.narrow.get()
            && matches!(direction, Direction::Left | Direction::Right)
            && let Some(lanes_key) = self.lanes_key(look)
        {
            let keys: Vec<String> = lanes.iter().map(|(lane, _)| lane.clone()).collect();
            let open = self.open_lane(&lanes_key, &keys, look);
            let at = keys.iter().position(|lane| *lane == open).unwrap_or(0);
            let next = if direction == Direction::Right {
                crate::select::down(at, keys.len())
            } else {
                at.saturating_sub(1)
            };
            self.lane = Some(keys[next].clone());
        }
    }

    /// The first or last card of the focused card's lane.
    pub(crate) fn end(&mut self, last: bool, look: &Look) {
        if self.document.get() {
            return self.document_end(last);
        }
        let lanes = self.lanes(look);
        let lane = self
            .focus
            .as_ref()
            .and_then(|focus| lanes.iter().find(|(_, cards)| cards.contains(focus)))
            .or_else(|| lanes.iter().find(|(_, cards)| !cards.is_empty()));
        if let Some((_, cards)) = lane {
            self.focus = if last { cards.last() } else { cards.first() }.cloned();
        }
    }

    /// A page on or back: in a document a screenful of rows, else five steps.
    pub(crate) fn page(&mut self, down: bool, look: &Look) {
        if self.document.get() {
            return self.document_page(down);
        }
        let direction = if down { Direction::Down } else { Direction::Up };
        for _ in 0..5 {
            self.step(direction, look);
        }
    }

    /// The wheel: a document scrolls, a page with lanes moves the focus.
    pub(crate) fn wheel(&mut self, down: bool, look: &Look) {
        if self.document.get() {
            return self.document_scroll(if down { 3 } else { -3 });
        }
        self.step(if down { Direction::Down } else { Direction::Up }, look);
    }

    /// What Enter does on the focused node.
    pub(crate) fn activate(&mut self) -> Option<Act> {
        if self.document.get() {
            return self.document_activate();
        }
        self.activate_node()
    }

    fn activate_node(&mut self) -> Option<Act> {
        let key = self.focus.clone()?;
        let node = self.page.nodes.get(&key)?;
        if node["kind"] == "agent" {
            return Some(Act::Open(key));
        }
        if node["kind"] == "toggle_row" {
            return self.toggle_act(&key, node);
        }
        if let Some(ask) = Self::button_ask(&key, node) {
            return Some(ask);
        }
        let on = on(&node["on"])?;
        let confirm = text(&node["confirm"]);
        if !confirm.is_empty() {
            return Some(Act::Confirm(confirm.to_owned(), on, key));
        }
        Some(Act::Follow(on, key, None))
    }

    /// The node a click at this cell lands on, which takes the focus.
    pub(crate) fn click(&mut self, column: u16, row: u16) -> Option<String> {
        if self.document.get() {
            return self.document_click(column, row);
        }
        let position = Position::new(column, row);
        let hit = self
            .focusable()
            .into_iter()
            .find(|(_, rect)| rect.contains(position))
            .map(|(key, _)| key)?;
        self.focus = Some(hit.clone());
        Some(hit)
    }

    /// Picks these values of facets, as a `filter` click does.
    pub(crate) fn pick(&mut self, facets: &BTreeMap<String, Vec<String>>) {
        let mut filter = self.filter.clone();
        for (facet, values) in facets {
            filter.facets.insert(facet.clone(), values.clone());
        }
        self.set_filter(filter);
    }

    /// The focused agent card's overview entry.
    pub(crate) fn agent(&self, key: &str) -> Option<&Value> {
        self.page
            .nodes
            .get(key)
            .filter(|node| node["kind"] == "agent")
            .map(|node| &node["agent"])
    }
}

/// A `filter_bar` facet: its id, label, and options as `(value, label)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facet {
    pub id: String,
    pub label: String,
    /// A two-way switch: its label off, its one option's on.
    pub toggle: bool,
    pub options: Vec<(String, String)>,
}

/// A secrets request's answers per row on its card.
const ASK_ANSWERS_PER_ROW: usize = 2;
/// A confirmation's changes its card lists; the rest are counted.
const ASK_DETAILS: usize = 6;

/// The rows a focused card's request takes below its headline: what and
/// where, the time left, the agent's reason and command, its answers, and
/// how many more wait.
fn ask_rows(ask: &crate::secrets_ui::Ask) -> u16 {
    let answers = ask.answers.len().div_ceil(ASK_ANSWERS_PER_ROW);
    (2 + ask.details.len().min(ASK_DETAILS)
        + usize::from(ask.details.len() > ASK_DETAILS)
        + usize::from(ask.reason.is_some())
        + usize::from(ask.command.is_some())
        + answers
        + usize::from(ask.more > 0)) as u16
}

/// An agent's open secrets request on its card: unfocused, what it asks
/// for; focused, also where, the agent's words, and the answers by number.
fn ask_lines(
    lines: &mut Vec<Line<'static>>,
    ask: &crate::secrets_ui::Ask,
    focused: bool,
    width: usize,
    look: &Look,
) {
    // The lock: a password manager's item.
    let icon = look.icons.get(Icon::Untrusted);
    lines.push(Line::from(vec![
        Span::styled(format!(" {icon} "), Style::default().fg(YELLOW)),
        Span::styled(
            dialog::head(
                &dialog::one_line(&ask.headline),
                width.saturating_sub(dialog::width(icon) + 2),
            ),
            Style::default().fg(YELLOW).bold(),
        ),
    ]));
    if !focused {
        return;
    }
    let indent = dialog::width(icon) + 2;
    let room = width.saturating_sub(indent);
    let pad = " ".repeat(indent);
    let left = crate::secrets_ui::left(ask.expires_ms, look.now.timestamp_millis());
    for words in [ask.place.as_str(), left.as_str()] {
        lines.push(Line::styled(
            format!("{pad}{}", dialog::head(&dialog::one_line(words), room)),
            Style::default().fg(MUTED),
        ));
    }
    // A confirmation's changes, in the worker's words.
    for detail in ask.details.iter().take(ASK_DETAILS) {
        lines.push(Line::styled(
            format!("{pad}{}", dialog::head(&dialog::one_line(detail), room)),
            Style::default().fg(FG),
        ));
    }
    if ask.details.len() > ASK_DETAILS {
        lines.push(Line::styled(
            format!(
                "{pad}{} more: vendetta secret requests",
                ask.details.len() - ASK_DETAILS
            ),
            Style::default().fg(MUTED),
        ));
    }
    // The agent's own words: quoted, and its command as a command.
    if let Some(reason) = &ask.reason {
        lines.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled(
                dialog::head(&format!("“{}”", dialog::one_line(reason)), room),
                Style::default().fg(FG).italic(),
            ),
        ]));
    }
    if let Some(command) = &ask.command {
        lines.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled("$ ", Style::default().fg(MUTED)),
            Span::styled(
                dialog::head(&dialog::one_line(command), room.saturating_sub(2)),
                Style::default().fg(FG),
            ),
        ]));
    }
    for (row, answers) in ask.answers.chunks(ASK_ANSWERS_PER_ROW).enumerate() {
        let mut spans = vec![Span::raw(pad.clone())];
        for (index, answer) in answers.iter().enumerate() {
            let number = row * ASK_ANSWERS_PER_ROW + index + 1;
            spans.push(Span::styled(
                format!("{number}"),
                Style::default().fg(BLUE).bold(),
            ));
            let color = if answer == "Deny" { RED } else { FG };
            spans.push(Span::styled(
                format!(" {answer}  "),
                Style::default().fg(color),
            ));
        }
        lines.push(Line::from(spans));
    }
    if ask.more > 0 {
        let plural = if ask.more == 1 { "" } else { "s" };
        lines.push(Line::styled(
            format!("{pad}{} more request{plural} after this", ask.more),
            Style::default().fg(MUTED),
        ));
    }
}

/// What a card says it does: its question or approval, the tool it runs,
/// or its last reply.
fn detail_of(agent: &Value) -> String {
    let detail = text(&agent["detail"]);
    if !detail.is_empty() {
        return detail.to_owned();
    }
    agent["peek"]
        .as_array()
        .and_then(|peek| peek.last())
        .map(|message| {
            let said = text(&message["text"]);
            if message["owner"] != true {
                return said.to_owned();
            }
            // A shared conversation's prompt names its sender.
            match crate::sandboxes_ui::sender(text(&agent["process_key"]), said) {
                Some((name, rest)) => format!("› {name}: {rest}"),
                None => format!("› {said}"),
            }
        })
        .unwrap_or_default()
}

/// A fitted name with its team's tags, the name in `style`.
pub(crate) fn tag_spans(fitted: team::Fitted, style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if !fitted.manager.is_empty() {
        spans.push(Span::styled(
            fitted.manager,
            Style::default().fg(crate::ui::MANAGER).bold(),
        ));
    }
    spans.push(Span::styled(fitted.name, style));
    if !fitted.member.is_empty() {
        spans.push(Span::styled(
            fitted.member,
            Style::default().fg(crate::ui::MEMBER),
        ));
    }
    spans
}

/// A way the focus moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

mod controls;
mod document;
mod figures;
pub(crate) use controls::{Ask, call_params, draw_ask};
pub(crate) use document::wrap;

#[cfg(test)]
pub(crate) mod tests;
