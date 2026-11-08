//! The overview's board: every live agent as a window in its project's
//! frame, where the worker's `canvas` places it, in terminal cells, each
//! frame in its project's color and joined to the frame above it in the
//! board's tree. The owner pans, zooms, selects by direction, and moves
//! windows or whole frames; each drop goes back through `canvas_move`.
use crate::{
    dialog::{self, BG, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    icons::{Icon, IconSet},
    overview_ui::{color, state},
    preview::{Preview, Scroll},
};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use muxscope_protocol::Provider;
use ratatui::{
    buffer::Buffer,
    prelude::*,
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// Zoom steps from real text to a glance at the whole board.
const ZOOMS: [f64; 4] = [1.0, 0.5, 0.25, 0.125];
const MIN_ZOOM: f64 = 0.125;
/// The farthest out the board goes: fitting a large board in view may go
/// past the last step.
const FLOOR: f64 = 0.01;
/// How long a dropped window keeps its place before the worker's layout
/// must show it there.
const PENDING: Duration = Duration::from_secs(5);
/// The board's dots: barely there.
const DOT: Color = Color::Rgb(62, 64, 84);
/// A window too small for a border and a title row is a tile.
const TILE_WIDTH: i32 = 12;
const TILE_HEIGHT: i32 = 4;
/// How far a tree line's color is from its parent's toward the board.
const TREE_LINE: f64 = 0.5;

/// A rectangle on the board, in cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cells {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Cells {
    fn right(self) -> i32 {
        self.x + self.w
    }

    fn bottom(self) -> i32 {
        self.y + self.h
    }

    fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }

    fn center(self) -> (f64, f64) {
        (
            f64::from(self.x) + f64::from(self.w) / 2.0,
            f64::from(self.y) + f64::from(self.h) / 2.0,
        )
    }
}

/// One of an agent's newest messages, shown when no terminal is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Message {
    pub owner: bool,
    pub response: bool,
    pub text: String,
}

/// What started agents besides the owner and other agents: a schedule,
/// which `id` names.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Note {
    pub kind: String,
    pub id: String,
    pub detail: String,
}

/// An agent on the board, live or ended, or a note for what started some.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Window {
    /// What `canvas_move` takes.
    pub key: String,
    /// The key of the window whose agent launched this one, or of the note
    /// for what did.
    pub parent: Option<String>,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: String,
    pub updated_ms: i64,
    pub pane: String,
    pub pid: u32,
    pub process_key: String,
    pub conversation_key: String,
    /// Muted: its alerts reach no one but its manager.
    pub muted: bool,
    pub peek: Vec<Message>,
    /// An ended conversation, with no terminal.
    pub exited: bool,
    /// A note rather than an agent.
    pub note: Option<Note>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Window {
    /// A note, which is drawn and moved as a window is.
    fn note(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        Some(Self {
            note: Some(Note {
                kind: text("kind"),
                id: text("id"),
                detail: text("detail"),
            }),
            state: String::new(),
            provider: String::new(),
            pane: String::new(),
            process_key: String::new(),
            pid: 0,
            ..Self::parse(value)?
        })
    }

    fn parse(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let number = |key: &str, default: i64| value[key].as_i64().unwrap_or(default);
        let cell = |key: &str, default: i64| {
            number(key, default).clamp(i64::from(i32::MIN / 4), i64::from(i32::MAX / 4)) as i32
        };
        let key = value["key"].as_str().filter(|key| !key.is_empty())?;
        Some(Self {
            key: key.to_owned(),
            parent: value["parent"]
                .as_str()
                .filter(|parent| !parent.is_empty())
                .map(str::to_owned),
            title: text("title"),
            provider: text("provider"),
            // Another person's project, as the tree names it: apart from one's own.
            project: match value["shared"]["by"].as_str() {
                Some(by) => crate::machines_ui::received_project(&text("project"), by),
                None => text("project"),
            },
            state: text("state"),
            updated_ms: number("updated_ms", 0),
            pane: text("pane"),
            // A machine agent is known by its handle, as the tree lists it.
            pid: if value["machine"].is_object() {
                crate::machines_ui::handle(&text("process_key"))
            } else {
                u32::try_from(number("pid", 0)).unwrap_or_default()
            },
            process_key: text("process_key"),
            conversation_key: text("conversation_key"),
            muted: value["muted"] == true,
            exited: value["exited"] == true,
            note: None,
            peek: value["peek"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|message| Message {
                    owner: message["owner"] == true,
                    response: message["response"] == true,
                    text: message["text"].as_str().unwrap_or_default().to_owned(),
                })
                .collect(),
            x: cell("x", 0),
            y: cell("y", 0),
            w: cell("w", 80).clamp(TILE_WIDTH, 400),
            h: cell("h", 24).clamp(TILE_HEIGHT, 200),
        })
    }

    pub(crate) fn cells(&self) -> Cells {
        Cells {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    pub(crate) fn name(&self) -> &str {
        match self.title.as_str() {
            "" if self.note.is_some() => "Schedule",
            "" => dialog::provider_name(Provider::parse(&self.provider).unwrap_or(Provider::Codex)),
            title => title,
        }
    }

    /// A live agent's window, which may show its terminal and take input.
    pub(crate) fn live(&self) -> bool {
        !self.exited && self.note.is_none()
    }

    /// The schedule a note stands for.
    pub(crate) fn schedule(&self) -> Option<&str> {
        self.note
            .as_ref()
            .filter(|note| note.kind == "schedule" && !note.id.is_empty())
            .map(|note| note.id.as_str())
    }
}

/// What a frame's header dot says: its most urgent window, least urgent
/// first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tone {
    #[default]
    Unknown,
    Ready,
    Running,
    Attention,
}

impl Tone {
    /// An agent's tone from its overview state.
    fn of(state: &str) -> Self {
        match state {
            "question" | "approval" => Self::Attention,
            "running" | "starting" => Self::Running,
            "idle" => Self::Ready,
            _ => Self::Unknown,
        }
    }

    fn parse(name: &str) -> Self {
        match name {
            "attention" => Self::Attention,
            "running" => Self::Running,
            "ready" => Self::Ready,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn color(self) -> Color {
        match self {
            Self::Attention => RED,
            Self::Running => YELLOW,
            Self::Ready => GREEN,
            Self::Unknown => MUTED,
        }
    }
}

/// A project's frame: its windows' bounds with room for its header.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Group {
    pub project: String,
    pub tone: Tone,
    /// The project's own color, 0 to 11.
    pub color: u8,
    /// The project of the frame above it in the board's tree.
    pub parent: Option<String>,
    pub cells: Cells,
    /// Another person's shared project: theirs and its name as they call it,
    /// which `canvas_color` takes.
    pub shared: Option<(String, String)>,
}

impl Group {
    pub(crate) fn hue(&self) -> Color {
        project_color(self.color)
    }
}

/// A project's color on the board: hue `45 + 30 × color` degrees, as light
/// as the chooser's other accents, so it reads on the dark board.
pub(crate) fn project_color(color: u8) -> Color {
    hsl(f64::from((45 + 30 * u32::from(color)) % 360), 0.7, 0.74)
}

/// An HSL color: hue in degrees, saturation and lightness from 0 to 1.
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

/// The worker's board as last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Board {
    pub windows: Vec<Window>,
    pub frames: Vec<Group>,
}

impl Board {
    pub(crate) fn parse(value: &Value) -> Result<Self, String> {
        let windows = value["windows"]
            .as_array()
            .ok_or("The worker's canvas has no windows")?;
        let mut seen = HashSet::new();
        let notes = value["notes"].as_array().into_iter().flatten();
        Ok(Self {
            windows: windows
                .iter()
                .filter_map(Window::parse)
                .chain(notes.filter_map(Window::note))
                .filter(|window| seen.insert(window.key.clone()))
                .collect(),
            frames: value["frames"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|frame| Group {
                    project: match (frame["person"].as_str(), frame["shared_by"].as_str()) {
                        (Some(_), Some(by)) => crate::machines_ui::received_project(
                            frame["project"].as_str().unwrap_or_default(),
                            by,
                        ),
                        _ => frame["project"].as_str().unwrap_or_default().to_owned(),
                    },
                    shared: frame["person"].as_str().map(|person| {
                        (
                            person.to_owned(),
                            frame["project"].as_str().unwrap_or_default().to_owned(),
                        )
                    }),
                    tone: Tone::parse(frame["state"].as_str().unwrap_or_default()),
                    color: frame["color"]
                        .as_u64()
                        .map_or(0, |color| (color % 12) as u8),
                    parent: frame["parent"]
                        .as_str()
                        .filter(|parent| !parent.is_empty())
                        .map(str::to_owned),
                    cells: Cells {
                        x: frame["x"].as_i64().unwrap_or_default() as i32,
                        y: frame["y"].as_i64().unwrap_or_default() as i32,
                        w: frame["w"].as_i64().unwrap_or_default() as i32,
                        h: frame["h"].as_i64().unwrap_or_default() as i32,
                    },
                })
                .collect(),
        })
    }
}

/// A frame around `windows`, as the worker draws it: their bounds widened by
/// 2 columns on each side, 3 rows above for the header, and 1 below.
pub(crate) fn frame_around<'a>(windows: impl IntoIterator<Item = &'a Window>) -> Option<Cells> {
    let bounds = windows
        .into_iter()
        .map(Window::cells)
        .reduce(Cells::union)?;
    Some(Cells {
        x: bounds.x - 2,
        y: bounds.y - 3,
        w: bounds.w + 4,
        h: bounds.h + 4,
    })
}

/// A window's new place, as `canvas_move` takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub key: String,
    pub x: i32,
    pub y: i32,
}

/// The visible part of the board: its top-left cell and how many screen
/// cells one board cell takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        }
    }
}

/// A rectangle on screen, possibly beyond the board's area: columns
/// `x0..x1`, rows `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span2 {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Span2 {
    fn width(self) -> i32 {
        self.x1 - self.x0
    }

    fn height(self) -> i32 {
        self.y1 - self.y0
    }

    fn contains(self, column: i32, row: i32) -> bool {
        (self.x0..self.x1).contains(&column) && (self.y0..self.y1).contains(&row)
    }

    fn meets(self, area: Rect) -> bool {
        self.x0 < i32::from(area.right())
            && self.x1 > i32::from(area.x)
            && self.y0 < i32::from(area.bottom())
            && self.y1 > i32::from(area.y)
    }
}

impl View {
    fn column(self, area: Rect, x: f64) -> i32 {
        i32::from(area.x) + ((x - self.x) * self.zoom).floor() as i32
    }

    fn row(self, area: Rect, y: f64) -> i32 {
        i32::from(area.y) + ((y - self.y) * self.zoom).floor() as i32
    }

    fn screen(self, area: Rect, cells: Cells) -> Span2 {
        let x0 = self.column(area, f64::from(cells.x));
        let y0 = self.row(area, f64::from(cells.y));
        // Anything on the board takes at least one cell.
        Span2 {
            x0,
            y0,
            x1: self.column(area, f64::from(cells.right())).max(x0 + 1),
            y1: self.row(area, f64::from(cells.bottom())).max(y0 + 1),
        }
    }

    /// The board cells `area` shows.
    pub(crate) fn visible(self, area: Rect) -> Cells {
        Cells {
            x: self.x.floor() as i32,
            y: self.y.floor() as i32,
            w: (f64::from(area.width) / self.zoom).ceil() as i32,
            h: (f64::from(area.height) / self.zoom).ceil() as i32,
        }
    }

    /// The board point under a screen cell's middle.
    fn point(self, area: Rect, column: u16, row: u16) -> (f64, f64) {
        (
            self.x + (f64::from(column) - f64::from(area.x) + 0.5) / self.zoom,
            self.y + (f64::from(row) - f64::from(area.y) + 0.5) / self.zoom,
        )
    }

    /// The view at `zoom` that keeps the board point `anchor` under the same
    /// screen cell.
    fn zoomed(self, zoom: f64, anchor: (f64, f64)) -> Self {
        let zoom = zoom.clamp(FLOOR, 1.0);
        let (column, row) = (
            (anchor.0 - self.x) * self.zoom,
            (anchor.1 - self.y) * self.zoom,
        );
        Self {
            x: (anchor.0 - column / zoom).round(),
            y: (anchor.1 - row / zoom).round(),
            zoom,
        }
    }

    /// The largest zoom, at most 100%, that shows `bounds` whole, centered.
    pub(crate) fn fit(area: Rect, bounds: Cells) -> Self {
        let zoom = (f64::from(area.width) / f64::from(bounds.w + 2))
            .min(f64::from(area.height) / f64::from(bounds.h + 2))
            .clamp(FLOOR, 1.0);
        Self::centered(area, bounds.center(), zoom)
    }

    fn centered(area: Rect, center: (f64, f64), zoom: f64) -> Self {
        Self {
            x: (center.0 - f64::from(area.width) / zoom / 2.0).round(),
            y: (center.1 - f64::from(area.height) / zoom / 2.0).round(),
            zoom,
        }
    }

    /// The nearest view that shows `cells` whole, or its top-left corner
    /// when it cannot.
    fn showing(self, area: Rect, cells: Cells) -> Self {
        let shown = self.visible(area);
        let place = |start: f64, size: i32, low: i32, length: i32| -> f64 {
            if length > size || low < start as i32 {
                f64::from(low)
            } else if low + length > start as i32 + size {
                f64::from(low + length - size)
            } else {
                start
            }
        };
        Self {
            x: place(self.x, shown.w, cells.x, cells.w),
            y: place(self.y, shown.h, cells.y, cells.h),
            zoom: self.zoom,
        }
    }
}

/// A move in progress: the windows, where they started, and where they are.
#[derive(Clone, Debug)]
struct Moving {
    keys: Vec<String>,
    from: Vec<(i32, i32)>,
    to: Vec<(i32, i32)>,
    /// The whole frame moves.
    frame: bool,
}

/// What a held mouse button does as it moves.
#[derive(Clone, Copy, Debug)]
enum Drag {
    Pan { column: u16, row: u16, view: View },
    Move { column: u16, row: u16 },
    Map,
}

/// A dropped window, shown where it was dropped until the worker's layout
/// agrees.
#[derive(Clone, Copy, Debug)]
struct Pending {
    x: i32,
    y: i32,
    at: Instant,
}

/// What a mouse gesture on the board asks of the overview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Gesture {
    /// The moves a drop saves.
    Drop(Vec<Move>),
    /// Open the selected note's schedule.
    Open,
}

/// What a right-click on the board is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// A window, now selected.
    Window,
    /// A frame's header, by its project.
    Header(String),
}

/// Where the minimap was drawn and which board point each cell shows.
#[derive(Clone, Copy, Debug, Default)]
struct Map {
    inner: Rect,
    x: f64,
    y: f64,
    scale: f64,
}

/// What the overview draws the board with.
pub(crate) struct Ctx<'a> {
    pub icons: &'a IconSet,
    /// Each pane's newest capture, by pane ID.
    pub shots: &'a HashMap<String, Result<Preview, String>>,
    /// The board has the keyboard, not the side panel.
    pub focused: bool,
    /// The owner types into the selected window's terminal.
    pub typing: bool,
    /// Each jump hint shown, by its window's key.
    pub hints: &'a HashMap<String, String>,
    /// Who manages whom: the board shows no agent beneath its manager, so
    /// each name carries its team's tags.
    pub teams: &'a muxscope_ui_common::team::Roster,
}

/// What a drawing showed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Drawn {
    /// The panes and processes of the windows that show a terminal.
    pub panes: Vec<(String, u32)>,
    /// Where the selected window's terminal shows at full size.
    pub terminal: Rect,
}

pub(crate) struct Canvas {
    read: Board,
    windows: Vec<Window>,
    frames: Vec<Group>,
    pending: HashMap<String, Pending>,
    /// The selected window's key and process, which outlives a key change.
    selected: Option<(String, String)>,
    view: Cell<View>,
    /// Set once the view first fits the board.
    placed: Cell<bool>,
    /// The view fits the whole board, as the fit key left it.
    fitted: Cell<bool>,
    area: Cell<Rect>,
    map: Cell<Option<Map>>,
    moving: Option<Moving>,
    drag: Option<Drag>,
    undo: Vec<Vec<Move>>,
    redo: Vec<Vec<Move>>,
    /// Project colors applied and not yet on the worker's board, with when.
    held: HashMap<String, (u8, Instant)>,
    /// The color picker's choice for a project, while it is open.
    preview: Option<(String, u8)>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self::new()
    }
}

impl Canvas {
    pub(crate) fn new() -> Self {
        Self {
            read: Board::default(),
            windows: Vec::new(),
            frames: Vec::new(),
            pending: HashMap::new(),
            selected: None,
            view: Cell::new(View::default()),
            placed: Cell::new(false),
            fitted: Cell::new(false),
            area: Cell::new(Rect::default()),
            map: Cell::new(None),
            moving: None,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            held: HashMap::new(),
            preview: None,
        }
    }

    /// Takes the worker's newest board, keeping the selection, a move in
    /// progress, and drops the worker has not shown yet.
    pub(crate) fn update(&mut self, board: Board) {
        self.pending.retain(|key, pending| {
            board.windows.iter().any(|window| {
                window.key == *key
                    && (window.x, window.y) != (pending.x, pending.y)
                    && pending.at.elapsed() < PENDING
            })
        });
        self.held.retain(|project, (color, at)| {
            board
                .frames
                .iter()
                .any(|frame| frame.project == *project && frame.color != *color)
                && at.elapsed() < PENDING
        });
        self.read = board;
        self.rebuild();
        let current = self.selected.take().and_then(|(key, process)| {
            self.windows
                .iter()
                .find(|window| window.key == key)
                .or_else(|| {
                    self.windows
                        .iter()
                        .find(|window| !process.is_empty() && window.process_key == process)
                })
                .map(|window| (window.key.clone(), window.process_key.clone()))
        });
        self.selected = current.or_else(|| self.first());
    }

    /// The live window that needs the owner most, else the newest.
    fn first(&self) -> Option<(String, String)> {
        self.windows
            .iter()
            .max_by_key(|window| (window.live(), Tone::of(&window.state), window.updated_ms))
            .map(|window| (window.key.clone(), window.process_key.clone()))
    }

    /// The windows where they show: the worker's places, then the owner's
    /// drops it has not shown yet, then a move in progress.
    fn rebuild(&mut self) {
        let mut windows = self.read.windows.clone();
        for window in &mut windows {
            if let Some(pending) = self.pending.get(&window.key) {
                (window.x, window.y) = (pending.x, pending.y);
            }
        }
        if let Some(moving) = &mut self.moving {
            let mut index = 0;
            while index < moving.keys.len() {
                match windows.iter_mut().find(|w| w.key == moving.keys[index]) {
                    Some(window) => {
                        (window.x, window.y) = moving.to[index];
                        index += 1;
                    }
                    None => {
                        moving.keys.remove(index);
                        moving.from.remove(index);
                        moving.to.remove(index);
                    }
                }
            }
            if moving.keys.is_empty() {
                self.moving = None;
            }
        }
        // A frame whose windows the owner moved follows them; the others are
        // the worker's.
        let moved: HashSet<&str> = windows
            .iter()
            .filter(|window| {
                self.pending.contains_key(&window.key)
                    || self
                        .moving
                        .as_ref()
                        .is_some_and(|moving| moving.keys.contains(&window.key))
            })
            .map(|window| window.project.as_str())
            .collect();
        let mut projects: Vec<&str> = Vec::new();
        for project in self
            .read
            .frames
            .iter()
            .map(|frame| frame.project.as_str())
            .chain(windows.iter().map(|window| window.project.as_str()))
        {
            if !projects.contains(&project) {
                projects.push(project);
            }
        }
        let mut frames: Vec<Group> = projects
            .into_iter()
            .filter_map(|project| {
                let members = || windows.iter().filter(move |w| w.project == project);
                let tone = members().map(|w| Tone::of(&w.state)).max()?;
                let read = self.read.frames.iter().find(|f| f.project == project);
                Some(match read {
                    Some(frame) if !moved.contains(project) => frame.clone(),
                    // Moved, it keeps its color and its place in the tree.
                    Some(frame) => Group {
                        cells: frame_around(members())?,
                        ..frame.clone()
                    },
                    None => Group {
                        project: project.to_owned(),
                        tone,
                        cells: frame_around(members())?,
                        ..Group::default()
                    },
                })
            })
            .collect();
        // Colors the owner chose show before the worker's board has them.
        for frame in &mut frames {
            if let Some((color, _)) = self.held.get(&frame.project) {
                frame.color = *color;
            }
            if let Some((_, color)) = self
                .preview
                .as_ref()
                .filter(|(project, _)| *project == frame.project)
            {
                frame.color = *color;
            }
        }
        self.windows = windows;
        self.frames = frames;
    }

    /// Whose shared project a frame is, and its name as they call it.
    pub(crate) fn shared(&self, project: &str) -> Option<&(String, String)> {
        self.frames
            .iter()
            .find(|frame| frame.project == project)
            .and_then(|frame| frame.shared.as_ref())
    }

    /// The color a project's frame shows, when it has one.
    pub(crate) fn color(&self, project: &str) -> Option<u8> {
        self.frames
            .iter()
            .find(|frame| frame.project == project)
            .map(|frame| frame.color)
    }

    /// Shows a project's frame in the picker's choice, or with `None` in its
    /// own color again.
    pub(crate) fn preview_color(&mut self, preview: Option<(String, u8)>) {
        self.preview = preview;
        self.rebuild();
    }

    /// Shows an applied color until the worker's board has it.
    pub(crate) fn hold_color(&mut self, project: &str, color: u8) {
        self.held
            .insert(project.to_owned(), (color % 12, Instant::now()));
        self.rebuild();
    }

    /// The worker refused or may not have saved a project's color: its
    /// frame shows the worker's again.
    pub(crate) fn color_failed(&mut self, project: &str) {
        self.held.remove(project);
        self.rebuild();
    }

    pub(crate) fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub(crate) fn zoom(&self) -> f64 {
        self.view.get().zoom
    }

    pub(crate) fn selected(&self) -> Option<&Window> {
        let (key, _) = self.selected.as_ref()?;
        self.windows.iter().find(|window| window.key == *key)
    }

    /// Selects the window whose agent runs as `process_key`, bringing it
    /// into view.
    pub(crate) fn select_process(&mut self, process_key: &str) {
        if let Some(window) = self
            .windows
            .iter()
            .find(|window| window.live() && window.process_key == process_key)
        {
            self.selected = Some((window.key.clone(), window.process_key.clone()));
            self.reveal();
        }
    }

    /// Selects a window, leaving the view as it is.
    pub(crate) fn select(&mut self, key: &str) {
        if let Some(window) = self.windows.iter().find(|window| window.key == key) {
            self.selected = Some((window.key.clone(), window.process_key.clone()));
        }
    }

    /// The windows in view, in reading order: the top row first, each row
    /// from the left.
    pub(crate) fn in_view(&self) -> Vec<String> {
        let (area, view) = (self.area.get(), self.view.get());
        let mut shown: Vec<(Span2, &str)> = self
            .windows
            .iter()
            .map(|window| (view.screen(area, window.cells()), window.key.as_str()))
            .filter(|(span, _)| span.meets(area))
            .collect();
        shown.sort_by_key(|(span, _)| (span.y0, span.x0));
        shown.into_iter().map(|(_, key)| key.to_owned()).collect()
    }

    /// A mouse button holds the board, a window, or the minimap.
    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Whether a move is in progress, and whether it moves a whole frame.
    pub(crate) fn moving(&self) -> Option<bool> {
        self.moving.as_ref().map(|moving| moving.frame)
    }

    /// Selects the nearest window in a direction: `(1, 0)` right, `(0, 1)`
    /// down. Rows are about twice as tall as columns are wide. With nothing
    /// below, down goes right, and with nothing above, up goes left.
    pub(crate) fn step(&mut self, dx: i32, dy: i32) {
        let Some(from) = self.selected().map(Window::cells) else {
            self.selected = self.first();
            return;
        };
        let visual = |cells: Cells| {
            let (x, y) = cells.center();
            (x, y * 2.0)
        };
        let (fx, fy) = visual(from);
        let toward = |dx: i32, dy: i32| {
            self.windows
                .iter()
                .filter(|window| window.cells() != from)
                .filter_map(|window| {
                    let (x, y) = visual(window.cells());
                    let (along, across) = if dx != 0 {
                        ((x - fx) * f64::from(dx), (y - fy).abs())
                    } else {
                        ((y - fy) * f64::from(dy), (x - fx).abs())
                    };
                    (along > 0.5).then_some((along + 2.0 * across, window))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, window)| (window.key.clone(), window.process_key.clone()))
        };
        let best = toward(dx, dy).or_else(|| (dy != 0).then(|| toward(dy, 0)).flatten());
        if let Some(selected) = best {
            self.selected = Some(selected);
            self.reveal();
        }
    }

    /// The next frame's first window, or with `back` the previous one's.
    pub(crate) fn next_frame(&mut self, back: bool) {
        if self.frames.is_empty() {
            return;
        }
        let current = self.selected().map(|window| window.project.clone());
        let here = current
            .and_then(|project| self.frames.iter().position(|f| f.project == project))
            .unwrap_or(0);
        let count = self.frames.len();
        let next = if back {
            (here + count - 1) % count
        } else {
            (here + 1) % count
        };
        let project = self.frames[next].project.clone();
        // A frame's first window reads first: top row, then left.
        if let Some(window) = self
            .windows
            .iter()
            .filter(|window| window.project == project)
            .min_by_key(|window| (window.y, window.x))
        {
            self.selected = Some((window.key.clone(), window.process_key.clone()));
            self.reveal();
        }
    }

    /// Keeps the selected window and its frame's margin in view.
    pub(crate) fn reveal(&self) {
        let Some(window) = self.selected() else {
            return;
        };
        let area = self.area.get();
        if area.is_empty() {
            return;
        }
        let cells = window.cells();
        let margin = Cells {
            x: cells.x - 2,
            y: cells.y - 3,
            w: cells.w + 4,
            h: cells.h + 4,
        };
        let view = self.view.get().showing(area, margin);
        if view != self.view.get() {
            self.view.set(view);
            self.fitted.set(false);
        }
    }

    /// Pans by screen cells.
    pub(crate) fn pan(&self, columns: i32, rows: i32) {
        let view = self.view.get();
        self.view.set(View {
            x: (view.x + f64::from(columns) / view.zoom).round(),
            y: (view.y + f64::from(rows) / view.zoom).round(),
            ..view
        });
        self.fitted.set(false);
    }

    /// The zoom steps, nearest first: the fixed ones, then the zoom that
    /// fits the whole board when that is farther out.
    fn steps(&self) -> Vec<f64> {
        let mut steps = ZOOMS.to_vec();
        let area = self.area.get();
        if let Some(bounds) = self.bounds().filter(|_| !area.is_empty()) {
            let fit = View::fit(area, bounds).zoom;
            if fit < MIN_ZOOM - 1e-9 {
                steps.push(fit);
            }
        }
        steps
    }

    /// One zoom step: in, onto the selected window in the middle of the
    /// board; out, keeping it, or the middle, where it is.
    pub(crate) fn zoom_step(&self, inward: bool) {
        let view = self.view.get();
        let steps = self.steps();
        if inward {
            let zoom = steps
                .iter()
                .rev()
                .find(|zoom| **zoom > view.zoom + 1e-9)
                .copied()
                .unwrap_or(1.0);
            match self.selected() {
                Some(window) => {
                    self.view.set(View::centered(
                        self.area.get(),
                        window.cells().center(),
                        zoom,
                    ));
                    self.reveal();
                    self.fitted.set(false);
                }
                None => self.zoom_to(zoom, None),
            }
        } else {
            let zoom = steps
                .iter()
                .find(|zoom| **zoom < view.zoom - 1e-9)
                .copied()
                .unwrap_or(view.zoom);
            self.zoom_to(zoom, None);
        }
    }

    fn zoom_to(&self, zoom: f64, at: Option<(u16, u16)>) {
        let area = self.area.get();
        let view = self.view.get();
        let anchor = match at {
            Some((column, row)) => view.point(area, column, row),
            None => self
                .selected()
                .map(|window| window.cells().center())
                .filter(|(x, y)| {
                    let shown = view.visible(area);
                    (f64::from(shown.x)..f64::from(shown.right())).contains(x)
                        && (f64::from(shown.y)..f64::from(shown.bottom())).contains(y)
                })
                .unwrap_or_else(|| {
                    view.point(area, area.x + area.width / 2, area.y + area.height / 2)
                }),
        };
        self.view.set(view.zoomed(zoom, anchor));
        self.fitted.set(false);
    }

    /// Every frame in view; pressed again, the selected window at 100%.
    pub(crate) fn toggle_fit(&self) {
        if self.fitted.get() {
            self.full_size();
        } else {
            self.fit();
        }
    }

    /// The selected window at 100%, in the middle of the board.
    pub(crate) fn full_size(&self) {
        let area = self.area.get();
        if let Some(window) = self.selected() {
            self.view
                .set(View::centered(area, window.cells().center(), 1.0));
            self.reveal();
        } else {
            self.zoom_to(1.0, None);
        }
        self.fitted.set(false);
    }

    fn bounds(&self) -> Option<Cells> {
        self.frames
            .iter()
            .map(|frame| frame.cells)
            .chain(self.windows.iter().map(Window::cells))
            .reduce(Cells::union)
    }

    pub(crate) fn fit(&self) {
        let area = self.area.get();
        if let Some(bounds) = self.bounds().filter(|_| !area.is_empty()) {
            self.view.set(View::fit(area, bounds));
            self.fitted.set(true);
        }
    }

    /// Starts moving the selected window, or with `frame` its whole frame.
    pub(crate) fn start_move(&mut self, frame: bool) -> bool {
        let Some(selected) = self.selected().cloned() else {
            return false;
        };
        let members: Vec<&Window> = if frame {
            self.windows
                .iter()
                .filter(|window| window.project == selected.project)
                .collect()
        } else {
            vec![&selected]
        };
        let from: Vec<(i32, i32)> = members.iter().map(|w| (w.x, w.y)).collect();
        self.moving = Some(Moving {
            keys: members.iter().map(|w| w.key.clone()).collect(),
            to: from.clone(),
            from,
            frame,
        });
        true
    }

    /// Shifts the moving windows by board cells.
    pub(crate) fn nudge(&mut self, dx: i32, dy: i32) {
        if let Some(moving) = &mut self.moving {
            for place in &mut moving.to {
                place.0 += dx;
                place.1 += dy;
            }
        }
        self.rebuild();
        self.reveal();
    }

    /// The board cells one keyboard step moves at this zoom: a coarse step
    /// is five.
    pub(crate) fn nudge_step(&self, coarse: bool) -> (i32, i32) {
        let zoom = self.zoom();
        let factor = if coarse { 5.0 } else { 1.0 };
        (
            ((2.0 * factor) / zoom).round().max(1.0) as i32,
            (factor / zoom).round().max(1.0) as i32,
        )
    }

    /// Puts the moving windows back where they started.
    pub(crate) fn cancel_move(&mut self) {
        self.moving = None;
        self.drag = None;
        self.rebuild();
    }

    /// Drops the moving windows where they are: the moves to save, also
    /// kept for undo, or nothing when none moved.
    pub(crate) fn drop_move(&mut self) -> Option<Vec<Move>> {
        let moving = self.moving.take()?;
        let (mut moves, mut before) = (Vec::new(), Vec::new());
        for ((key, from), to) in moving.keys.into_iter().zip(moving.from).zip(moving.to) {
            if from != to {
                before.push(Move {
                    key: key.clone(),
                    x: from.0,
                    y: from.1,
                });
                moves.push(Move {
                    key,
                    x: to.0,
                    y: to.1,
                });
            }
        }
        if moves.is_empty() {
            self.rebuild();
            return None;
        }
        self.undo.push(before);
        self.redo.clear();
        self.hold(&moves);
        Some(moves)
    }

    /// Shows windows at their new places until the worker's layout does.
    fn hold(&mut self, moves: &[Move]) {
        let at = Instant::now();
        for change in moves {
            self.pending.insert(
                change.key.clone(),
                Pending {
                    x: change.x,
                    y: change.y,
                    at,
                },
            );
        }
        self.rebuild();
    }

    /// The worker refused or may not have saved these moves: the board
    /// shows its own places again.
    pub(crate) fn failed(&mut self, moves: &[Move]) {
        for change in moves {
            self.pending.remove(&change.key);
        }
        self.rebuild();
    }

    /// Remembers every window's place before the worker lays them out again.
    pub(crate) fn before_tidy(&mut self) {
        self.undo.push(
            self.windows
                .iter()
                .map(|window| Move {
                    key: window.key.clone(),
                    x: window.x,
                    y: window.y,
                })
                .collect(),
        );
        self.redo.clear();
    }

    /// The moves that undo the owner's last move or tidy, for the windows
    /// still on the board.
    pub(crate) fn undo(&mut self) -> Option<Vec<Move>> {
        let entry = self.undo.pop()?;
        let (restore, now) = self.restore(entry)?;
        self.redo.push(now);
        Some(restore)
    }

    pub(crate) fn redo(&mut self) -> Option<Vec<Move>> {
        let entry = self.redo.pop()?;
        let (restore, now) = self.restore(entry)?;
        self.undo.push(now);
        Some(restore)
    }

    /// Puts windows at recorded places; returns those moves and the places
    /// they leave.
    fn restore(&mut self, entry: Vec<Move>) -> Option<(Vec<Move>, Vec<Move>)> {
        let mut now = Vec::new();
        let restore: Vec<Move> = entry
            .into_iter()
            .filter(|change| {
                let Some(window) = self.windows.iter().find(|w| w.key == change.key) else {
                    return false;
                };
                now.push(Move {
                    key: window.key.clone(),
                    x: window.x,
                    y: window.y,
                });
                (window.x, window.y) != (change.x, change.y)
            })
            .collect();
        if restore.is_empty() {
            return None;
        }
        self.hold(&restore);
        Some((restore, now))
    }

    /// The topmost window under a screen cell, and whether it is on the
    /// window's title row.
    fn window_at(&self, column: u16, row: u16) -> Option<(&Window, bool)> {
        let (area, view) = (self.area.get(), self.view.get());
        let selected = self.selected().map(|window| window.key.clone());
        // The selected window is drawn last, so on top.
        self.windows
            .iter()
            .rev()
            .filter(|window| Some(&window.key) == selected.as_ref())
            .chain(
                self.windows
                    .iter()
                    .rev()
                    .filter(|window| Some(&window.key) != selected.as_ref()),
            )
            .find_map(|window| {
                let span = view.screen(area, window.cells());
                span.contains(i32::from(column), i32::from(row))
                    .then_some((window, i32::from(row) == span.y0))
            })
    }

    /// The frame whose header is under a screen cell.
    fn header_at(&self, column: u16, row: u16) -> Option<&Group> {
        let (area, view) = (self.area.get(), self.view.get());
        self.frames.iter().find(|frame| {
            let span = self.frame_span(view, area, frame);
            span.contains(i32::from(column), i32::from(row))
                && i32::from(row) < span.y0 + margin(view, 3)
        })
    }

    /// Where a frame shows: around its windows as they show, with the
    /// contract's margins at 100% and at least a cell of each below, so
    /// rounding never lays a frame's border over a window's.
    fn frame_span(&self, view: View, area: Rect, frame: &Group) -> Span2 {
        let windows = self
            .windows
            .iter()
            .filter(|window| window.project == frame.project)
            .map(|window| view.screen(area, window.cells()))
            .reduce(|a, b| Span2 {
                x0: a.x0.min(b.x0),
                y0: a.y0.min(b.y0),
                x1: a.x1.max(b.x1),
                y1: a.y1.max(b.y1),
            });
        match windows {
            Some(inner) => Span2 {
                x0: inner.x0 - margin(view, 2),
                y0: inner.y0 - margin(view, 3),
                x1: inner.x1 + margin(view, 2),
                y1: inner.y1 + margin(view, 1),
            },
            None => view.screen(area, frame.cells),
        }
    }

    /// A right-click selects the window under it, whose actions menu opens
    /// there, or names the frame whose header is under it; the minimap, the
    /// rest of a frame, the empty board, and a move or drag in progress take
    /// none.
    pub(crate) fn context(&mut self, column: u16, row: u16) -> Option<Spot> {
        let position = Position::new(column, row);
        let on_map = self.map.get().is_some_and(|map| {
            let inner = map.inner;
            Rect::new(
                inner.x.saturating_sub(1),
                inner.y.saturating_sub(1),
                inner.width + 2,
                inner.height + 2,
            )
            .contains(position)
        });
        if on_map
            || self.moving.is_some()
            || self.drag.is_some()
            || !self.area.get().contains(position)
        {
            return None;
        }
        if let Some(key) = self
            .window_at(column, row)
            .map(|(window, _)| window.key.clone())
        {
            self.select(&key);
            return Some(Spot::Window);
        }
        self.header_at(column, row)
            .map(|frame| Spot::Header(frame.project.clone()))
    }

    /// Where the selected window shows on screen, within the board.
    pub(crate) fn selected_area(&self) -> Option<Rect> {
        let window = self.selected()?;
        let (area, view) = (self.area.get(), self.view.get());
        let span = view.screen(area, window.cells());
        let size = Rect::new(
            0,
            0,
            span.width().clamp(1, 2000) as u16,
            span.height().clamp(1, 1000) as u16,
        );
        Some(clip(size, span, area)).filter(|shown| !shown.is_empty())
    }

    fn center_on_map(&self, column: u16, row: u16) {
        let Some(map) = self.map.get() else {
            return;
        };
        let area = self.area.get();
        let point = (
            map.x + (f64::from(column) - f64::from(map.inner.x) + 0.5) / map.scale,
            map.y + (f64::from(row) - f64::from(map.inner.y) + 0.5) / map.scale,
        );
        self.view
            .set(View::centered(area, point, self.view.get().zoom));
        self.fitted.set(false);
    }

    /// A click selects, a title drags its window or note, a click on a
    /// note's body opens it, a frame's header drags the frame, and anything
    /// else the board; the wheel pans, or zooms with Ctrl.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent) -> Option<Gesture> {
        let area = self.area.get();
        let (column, row) = (mouse.column, mouse.row);
        let inside = area.contains(Position::new(column, row));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self
                    .map
                    .get()
                    .is_some_and(|map| map.inner.contains(Position::new(column, row)))
                {
                    self.center_on_map(column, row);
                    self.drag = Some(Drag::Map);
                    return None;
                }
                if !inside || self.moving.is_some() {
                    return None;
                }
                if let Some((window, title)) = self.window_at(column, row) {
                    let (key, note) = (window.key.clone(), window.note.is_some());
                    self.select(&key);
                    if title && self.start_move(false) {
                        self.drag = Some(Drag::Move { column, row });
                    } else if note {
                        return Some(Gesture::Open);
                    }
                } else if let Some(frame) = self.header_at(column, row) {
                    let project = frame.project.clone();
                    if self
                        .selected()
                        .is_none_or(|window| window.project != project)
                        && let Some(key) = self
                            .windows
                            .iter()
                            .filter(|window| window.project == project)
                            .min_by_key(|window| (window.y, window.x))
                            .map(|window| window.key.clone())
                    {
                        self.select(&key);
                    }
                    if self.start_move(true) {
                        self.drag = Some(Drag::Move { column, row });
                    }
                } else {
                    self.drag = Some(Drag::Pan {
                        column,
                        row,
                        view: self.view.get(),
                    });
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.drag {
                Some(Drag::Pan {
                    column: start_column,
                    row: start_row,
                    view,
                }) => {
                    self.view.set(View {
                        x: (view.x - (f64::from(column) - f64::from(start_column)) / view.zoom)
                            .round(),
                        y: (view.y - (f64::from(row) - f64::from(start_row)) / view.zoom).round(),
                        ..view
                    });
                    self.fitted.set(false);
                }
                Some(Drag::Move {
                    column: start_column,
                    row: start_row,
                }) => {
                    let zoom = self.zoom();
                    let dx = ((f64::from(column) - f64::from(start_column)) / zoom).round() as i32;
                    let dy = ((f64::from(row) - f64::from(start_row)) / zoom).round() as i32;
                    if let Some(moving) = &mut self.moving {
                        moving.to = moving.from.iter().map(|(x, y)| (x + dx, y + dy)).collect();
                    }
                    self.rebuild();
                }
                Some(Drag::Map) => self.center_on_map(column, row),
                None => {}
            },
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(Drag::Move { .. }) = self.drag.take() {
                    return self.drop_move().map(Gesture::Drop);
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if inside => {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                if mouse.modifiers.contains(KeyModifiers::CONTROL) {
                    let view = self.view.get();
                    let zoom = if up { view.zoom * 2.0 } else { view.zoom / 2.0 };
                    let zoom = self
                        .steps()
                        .into_iter()
                        .min_by(|a, b| (a - zoom).abs().total_cmp(&(b - zoom).abs()))
                        .unwrap_or(1.0);
                    self.zoom_to(zoom, Some((column, row)));
                } else if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    self.pan(if up { -6 } else { 6 }, 0);
                } else {
                    self.pan(0, if up { -3 } else { 3 });
                }
            }
            MouseEventKind::ScrollLeft if inside => self.pan(-6, 0),
            MouseEventKind::ScrollRight if inside => self.pan(6, 0),
            _ => {}
        }
        None
    }

    /// The lines joining each frame to its parent's, beneath the windows and
    /// their launch lines: down from the middle of the parent's bottom edge
    /// halfway to the child's top, across, and down into the middle of the
    /// child's top edge, in the parent's color, dimmed. Frames follow their
    /// windows as they show, so the lines do too while they move.
    fn tree_lines(&self, buffer: &mut Buffer, area: Rect, view: View) {
        let spans: HashMap<&str, (Span2, Color)> = self
            .frames
            .iter()
            .map(|frame| {
                let span = self.frame_span(view, area, frame);
                (frame.project.as_str(), (span, frame.hue()))
            })
            .collect();
        let middle = |a: i32, b: i32| a + (b - a) / 2;
        let mut lines = Lines::new(area);
        for frame in &self.frames {
            let Some((from, color)) = frame
                .parent
                .as_deref()
                .filter(|parent| *parent != frame.project)
                .and_then(|parent| spans.get(parent))
            else {
                continue;
            };
            let to = spans[frame.project.as_str()].0;
            let start = (middle(from.x0, from.x1), from.y1 - 1);
            let end = (middle(to.x0, to.x1), to.y0);
            let turn = middle(start.1, end.1);
            lines.trace(
                &[start, (start.0, turn), (end.0, turn), end],
                tint(*color, TREE_LINE),
            );
        }
        lines.draw(buffer);
    }

    /// Draws the board into `area`: its dots, frames, the lines joining
    /// them, the lines from each agent to those it launched, the windows,
    /// and the minimap.
    pub(crate) fn draw(&self, buffer: &mut Buffer, area: Rect, ctx: &Ctx) -> Drawn {
        self.settle(area);
        let view = self.view.get();
        dots(buffer, area, view);
        for frame in &self.frames {
            let span = self.frame_span(view, area, frame);
            if span.meets(area) {
                draw_frame(buffer, area, frame, span, view.zoom);
            }
        }
        self.tree_lines(buffer, area, view);
        let selected = self.selected().map(|window| window.key.clone());
        let places: HashMap<&str, Span2> = self
            .windows
            .iter()
            .map(|window| (window.key.as_str(), view.screen(area, window.cells())))
            .collect();
        // Lines first, then their arrowheads, which a line passing on to
        // another child must not cover.
        let mut arrows = Vec::new();
        for window in &self.windows {
            let Some(parent) = window.parent.as_deref() else {
                continue;
            };
            if let (Some(from), Some(to)) = (places.get(parent), places.get(window.key.as_str())) {
                let touches = selected
                    .as_deref()
                    .is_some_and(|key| key == parent || key == window.key);
                let style = Style::default().fg(if touches { BLUE } else { MUTED });
                arrows.extend(edge(buffer, area, *from, *to, style));
            }
        }
        for (x, y, arrow, style) in arrows {
            put(buffer, area, x, y, arrow, style);
        }
        let mut drawn = Drawn::default();
        let order = self
            .windows
            .iter()
            .filter(|window| Some(&window.key) != selected.as_ref())
            .chain(
                self.windows
                    .iter()
                    .filter(|window| Some(&window.key) == selected.as_ref()),
            );
        for window in order {
            let span = places[window.key.as_str()];
            if !span.meets(area) {
                continue;
            }
            let chosen = Some(&window.key) == selected.as_ref();
            let tile = match &window.note {
                Some(note) => {
                    let hue = self
                        .frames
                        .iter()
                        .find(|frame| frame.project == window.project)
                        .map_or(MUTED, Group::hue);
                    note_tile(window, note, span, hue, chosen, ctx)
                }
                None => window_tile(window, span, view.zoom, chosen, ctx),
            };
            blit(&tile.buffer, buffer, span, area);
            if tile.terminal {
                drawn.panes.push((window.pane.clone(), window.pid));
            }
            if chosen && tile.terminal && view.zoom >= 1.0 {
                drawn.terminal = clip(tile.body, span, area);
            }
        }
        self.map.set(self.minimap(buffer, area, view));
        // Hints last, so nothing covers one, at each window's top-left
        // corner in view.
        for window in &self.windows {
            let Some(hint) = ctx.hints.get(&window.key) else {
                continue;
            };
            let span = places[window.key.as_str()];
            let (x, y) = (
                span.x0.max(i32::from(area.x)),
                span.y0.max(i32::from(area.y)),
            );
            for (index, letter) in (0..).zip(hint.chars()) {
                if let Some(cell) = cell(buffer, area, x + index, y) {
                    cell.set_char(letter)
                        .set_style(Style::default().fg(BG).bg(YELLOW).bold());
                }
            }
        }
        drawn
    }

    /// Takes the board's area; the first time there are windows, every one
    /// in view, however far out that takes.
    pub(crate) fn settle(&self, area: Rect) {
        self.area.set(area);
        if !self.placed.get() && !self.windows.is_empty() && !area.is_empty() {
            self.placed.set(true);
            self.fit();
        }
    }

    /// The board's frames in miniature, with the part in view outlined, in
    /// the bottom-right corner when there is room.
    fn minimap(&self, buffer: &mut Buffer, area: Rect, view: View) -> Option<Map> {
        if area.width < 60 || area.height < 16 || self.frames.is_empty() {
            return None;
        }
        let width = (area.width / 5).clamp(18, 34);
        let height = (area.height / 4).clamp(6, 12);
        let rect = Rect::new(
            area.right() - width - 1,
            area.bottom() - height,
            width,
            height,
        );
        Clear.render(rect, buffer);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(SURFACE))
            .style(Style::default().bg(BG));
        let inner = block.inner(rect);
        block.render(rect, buffer);
        let shown = view.visible(area);
        let bounds = self
            .frames
            .iter()
            .map(|frame| frame.cells)
            .fold(shown, Cells::union);
        let scale = (f64::from(inner.width) / f64::from(bounds.w.max(1)))
            .min(f64::from(inner.height) / f64::from(bounds.h.max(1)));
        // Centered in the box.
        let x = f64::from(bounds.x) - (f64::from(inner.width) / scale - f64::from(bounds.w)) / 2.0;
        let y = f64::from(bounds.y) - (f64::from(inner.height) / scale - f64::from(bounds.h)) / 2.0;
        let map = Map { inner, x, y, scale };
        let place = |cells: Cells| Span2 {
            x0: i32::from(inner.x) + ((f64::from(cells.x) - x) * scale).floor() as i32,
            y0: i32::from(inner.y) + ((f64::from(cells.y) - y) * scale).floor() as i32,
            x1: (i32::from(inner.x) + ((f64::from(cells.right()) - x) * scale).floor() as i32)
                .max(i32::from(inner.x) + ((f64::from(cells.x) - x) * scale).floor() as i32 + 1),
            y1: (i32::from(inner.y) + ((f64::from(cells.bottom()) - y) * scale).floor() as i32)
                .max(i32::from(inner.y) + ((f64::from(cells.y) - y) * scale).floor() as i32 + 1),
        };
        for frame in &self.frames {
            let span = place(frame.cells);
            for row in span.y0..span.y1 {
                for column in span.x0..span.x1 {
                    if let Some(cell) = cell(buffer, inner, column, row) {
                        cell.set_symbol(" ").set_bg(tint(frame.hue(), 0.55));
                    }
                }
            }
        }
        if let Some(window) = self.selected() {
            let (cx, cy) = window.cells().center();
            let column = i32::from(inner.x) + ((cx - x) * scale).floor() as i32;
            let row = i32::from(inner.y) + ((cy - y) * scale).floor() as i32;
            if let Some(cell) = cell(buffer, inner, column, row) {
                cell.set_symbol("●").set_fg(BLUE);
            }
        }
        // The view's outline, over the frames.
        let span = place(shown);
        let (x0, y0, x1, y1) = (span.x0, span.y0, span.x1 - 1, span.y1 - 1);
        let outline = Style::default().fg(FG);
        for column in x0..=x1 {
            for row in [y0, y1] {
                let symbol = match (column == x0, column == x1, row == y0) {
                    _ if x0 == x1 && y0 == y1 => "▢",
                    (true, _, true) => "┌",
                    (_, true, true) => "┐",
                    (true, _, false) => "└",
                    (_, true, false) => "┘",
                    _ => "─",
                };
                put(buffer, inner, column, row, symbol, outline);
            }
        }
        for row in (y0 + 1)..y1 {
            for column in [x0, x1] {
                put(buffer, inner, column, row, "│", outline);
            }
        }
        Some(map)
    }
}

/// Board cells of margin on screen: at least one.
fn margin(view: View, cells: i32) -> i32 {
    ((f64::from(cells) * view.zoom).round() as i32).max(1)
}

/// The cell at a screen position when it lies within `area`.
fn cell(
    buffer: &mut Buffer,
    area: Rect,
    column: i32,
    row: i32,
) -> Option<&mut ratatui::buffer::Cell> {
    let (column, row) = (u16::try_from(column).ok()?, u16::try_from(row).ok()?);
    area.contains(Position::new(column, row))
        .then(|| buffer.cell_mut((column, row)))
        .flatten()
}

/// Writes a symbol's foreground over a cell, keeping its background.
fn put(buffer: &mut Buffer, area: Rect, column: i32, row: i32, symbol: &str, style: Style) {
    if let Some(cell) = cell(buffer, area, column, row) {
        cell.set_symbol(symbol);
        if let Some(color) = style.fg {
            cell.set_fg(color);
        }
    }
}

/// `color` mixed into the board's background.
fn tint(color: Color, amount: f64) -> Color {
    let rgb = |color: Color| match color {
        Color::Rgb(r, g, b) => (f64::from(r), f64::from(g), f64::from(b)),
        _ => (127.0, 132.0, 156.0),
    };
    let (base, mix) = (rgb(BG), rgb(color));
    let blend = |a: f64, b: f64| (a + (b - a) * amount).round() as u8;
    Color::Rgb(
        blend(base.0, mix.0),
        blend(base.1, mix.1),
        blend(base.2, mix.2),
    )
}

/// Muted dots every four columns and two rows of the screen, moving with
/// the board.
fn dots(buffer: &mut Buffer, area: Rect, view: View) {
    let x = (view.x * view.zoom).round() as i64;
    let y = (view.y * view.zoom).round() as i64;
    for row in area.top()..area.bottom() {
        if (y + i64::from(row - area.y)).rem_euclid(2) != 0 {
            continue;
        }
        for column in area.left()..area.right() {
            if (x + i64::from(column - area.x)).rem_euclid(4) == 0 {
                buffer[(column, row)].set_symbol("·").set_fg(DOT).set_bg(BG);
            }
        }
    }
}

/// Copies a drawn tile to its place on screen, inside `area` only.
fn blit(tile: &Buffer, buffer: &mut Buffer, span: Span2, area: Rect) {
    let size = tile.area;
    for row in 0..size.height {
        for column in 0..size.width {
            let (x, y) = (span.x0 + i32::from(column), span.y0 + i32::from(row));
            let source = &tile[(column, row)];
            // A wide character cut by the board's right edge would spill over it.
            let wide = dialog::width(source.symbol()) > 1 && x + 1 >= i32::from(area.right());
            if let Some(target) = cell(buffer, area, x, y) {
                *target = source.clone();
                if wide {
                    target.set_symbol(" ");
                }
            }
        }
    }
}

/// The part of a tile-relative rectangle on screen, inside `area`.
fn clip(rect: Rect, span: Span2, area: Rect) -> Rect {
    let x = span.x0 + i32::from(rect.x);
    let y = span.y0 + i32::from(rect.y);
    let left = x.max(i32::from(area.x));
    let top = y.max(i32::from(area.y));
    let right = (x + i32::from(rect.width)).min(i32::from(area.right()));
    let bottom = (y + i32::from(rect.height)).min(i32::from(area.bottom()));
    if right <= left || bottom <= top {
        return Rect::default();
    }
    Rect::new(
        left as u16,
        top as u16,
        (right - left) as u16,
        (bottom - top) as u16,
    )
}

fn sized(span: Span2) -> Buffer {
    Buffer::empty(Rect::new(
        0,
        0,
        span.width().clamp(1, 2000) as u16,
        span.height().clamp(1, 1000) as u16,
    ))
}

/// A project's frame: a rounded box in its project's color over a tint of
/// it, headed by a dot in its state's color and the project's name. Drawn
/// straight into the board, only where it shows: a frame can be far larger
/// than the screen.
fn draw_frame(buffer: &mut Buffer, area: Rect, frame: &Group, span: Span2, zoom: f64) {
    let color = frame.hue();
    let tiny = span.width() < 4 || span.height() < 3;
    let fill = tint(color, if tiny { 0.35 } else { 0.1 });
    let (x1, y1) = (span.x1 - 1, span.y1 - 1);
    for row in span.y0.max(i32::from(area.y))..span.y1.min(i32::from(area.bottom())) {
        for column in span.x0.max(i32::from(area.x))..span.x1.min(i32::from(area.right())) {
            let symbol = match (column, row) {
                _ if tiny => " ",
                (x, y) if x == span.x0 && y == span.y0 => "╭",
                (x, y) if x == x1 && y == span.y0 => "╮",
                (x, y) if x == span.x0 && y == y1 => "╰",
                (x, y) if x == x1 && y == y1 => "╯",
                (_, y) if y == span.y0 || y == y1 => "─",
                (x, _) if x == span.x0 || x == x1 => "│",
                _ => " ",
            };
            if let Some(cell) = cell(buffer, area, column, row) {
                cell.reset();
                cell.set_symbol(symbol).set_fg(color).set_bg(fill);
            }
        }
    }
    if tiny {
        return;
    }
    // Below full size the header rows shrink away: the name joins the border.
    let (x, y) = if zoom >= 1.0 {
        (span.x0 + 1, span.y0 + 1)
    } else {
        (span.x0 + 1, span.y0)
    };
    let room = usize::try_from(span.width() - 4).unwrap_or_default();
    let name = format!("{} ", dialog::head(&frame.project, room.saturating_sub(3)));
    let header = [
        (" ● ".to_owned(), Style::default().fg(frame.tone.color())),
        (name, Style::default().fg(color).bold()),
    ];
    let mut column = x;
    for (text, style) in header {
        for character in text.chars() {
            let width =
                i32::try_from(dialog::width(character.encode_utf8(&mut [0; 4]))).unwrap_or(1);
            if column + width > x1 {
                return;
            }
            if let Some(cell) = cell(buffer, area, column, y) {
                cell.set_symbol(character.encode_utf8(&mut [0; 4]))
                    .set_style(style);
            }
            column += width.max(1);
        }
    }
}

/// A drawn window: its tile, where its body is within it, and whether the
/// body shows its live terminal.
struct Tile {
    buffer: Buffer,
    body: Rect,
    terminal: bool,
}

/// A window: a rounded box titled with its state, provider, and title,
/// holding its terminal, cropped to the box at 100%; below, where letters
/// cannot shrink, its newest messages, else its terminal's newest lines;
/// a tile when there is no room for a box.
fn window_tile(window: &Window, span: Span2, zoom: f64, chosen: bool, ctx: &Ctx) -> Tile {
    let mut buffer = sized(span);
    let rect = buffer.area;
    let state = state(&window.state);
    let icon = state.map_or("·", |state| ctx.icons.state(state));
    let provider = Provider::parse(&window.provider);
    let (badge, badge_color) = ctx.icons.provider(provider);
    // An ended conversation is dimmed, with no terminal.
    let ended = window.exited;
    let typing = chosen && ctx.typing && !ended;
    let edge = match () {
        _ if typing => GREEN,
        _ if chosen && ctx.focused => BLUE,
        _ if chosen => FG,
        _ => SURFACE,
    };
    let tile = i32::from(rect.width) < TILE_WIDTH || i32::from(rect.height) < TILE_HEIGHT;
    let mut title = vec![Span::styled(
        if tile {
            format!("{icon} ")
        } else {
            format!(" {icon} ")
        },
        if ended {
            Style::default().fg(MUTED)
        } else {
            color(state).into()
        },
    )];
    // A narrow tile keeps its room for the title.
    if !tile || rect.width >= 20 {
        title.push(Span::styled(
            format!("{badge} "),
            if ended { MUTED } else { badge_color },
        ));
    }
    if window.muted {
        title.push(Span::styled(
            format!("{} ", ctx.icons.get(Icon::Muted)),
            Style::default().fg(MUTED),
        ));
    }
    let name = Style::default().fg(if ended { MUTED } else { FG });
    let mut after = Vec::new();
    if ended {
        after.push(Span::styled(" · ended", Style::default().fg(MUTED)));
    }
    if typing {
        after.push(Span::styled(" · typing", Style::default().fg(GREEN)));
    }
    after.push(Span::raw(" "));
    // The name gives way before its tags, within the border's corners.
    let used = Line::from(title.clone()).width() + Line::from(after.clone()).width();
    let room = usize::from(rect.width).saturating_sub(used + if tile { 0 } else { 2 });
    let tags = ctx.teams.tags(&window.conversation_key);
    let fitted = muxscope_ui_common::team::fit(
        &dialog::one_line(window.name()),
        tags.manager,
        ctx.icons.get(Icon::Manager),
        tags.member.as_deref(),
        room,
    );
    title.extend(crate::overview_ui::tag_spans(
        fitted,
        if chosen { name.bold() } else { name },
    ));
    title.extend(after);
    if tile {
        let fill = if chosen {
            edge
        } else if ended {
            tint(MUTED, 0.15)
        } else {
            tint(Tone::of(&window.state).color(), 0.3)
        };
        buffer.set_style(rect, Style::default().bg(fill));
        buffer.set_line(0, 0, &Line::from(title), rect.width);
        if chosen {
            buffer.set_style(rect, Style::default().fg(BG));
        }
        return Tile {
            buffer,
            body: Rect::default(),
            terminal: false,
        };
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border(chosen))
        .border_style(Style::default().fg(edge))
        .title(Line::from(title))
        .style(Style::reset());
    let body = block.inner(rect);
    block.render(rect, &mut buffer);
    if chosen {
        title_bar(&mut buffer, edge);
    }
    if zoom < 1.0 && !ended && !window.peek.is_empty() {
        contents(window, None, &mut buffer, body);
        return Tile {
            buffer,
            body,
            terminal: false,
        };
    }
    // The body as it reads at 100%, then cropped to the box.
    let full = Rect::new(
        0,
        0,
        window.w.saturating_sub(2).max(1) as u16,
        window.h.saturating_sub(2).max(1) as u16,
    );
    let shot = ctx
        .shots
        .get(&window.pane)
        .filter(|_| !ended && !window.pane.is_empty());
    let terminal = matches!(shot, Some(Ok(_)));
    let mut source = Buffer::empty(full);
    contents(window, shot, &mut source, full);
    if ended {
        for cell in source.content.iter_mut() {
            cell.set_fg(MUTED);
        }
    }
    // Smaller, the lines that end with the last one written.
    let top = if zoom < 1.0 {
        let written = (0..full.height)
            .rev()
            .find(|row| {
                (0..full.width).any(|column| {
                    let cell = &source[(column, *row)];
                    !cell.symbol().trim().is_empty() || cell.bg != Color::Reset
                })
            })
            .map_or(0, |row| row + 1);
        written.saturating_sub(body.height)
    } else {
        0
    };
    for row in 0..body.height.min(full.height - top) {
        for column in 0..body.width.min(full.width) {
            buffer[(body.x + column, body.y + row)] = source[(column, top + row)].clone();
        }
    }
    Tile {
        buffer,
        body,
        terminal: !ended && (terminal || !window.pane.is_empty()),
    }
}

/// A note: a small box in its frame's color headed by a clock and its
/// title, with its detail; a tile when there is no room for a box.
fn note_tile(
    window: &Window,
    note: &Note,
    span: Span2,
    hue: Color,
    chosen: bool,
    ctx: &Ctx,
) -> Tile {
    let mut buffer = sized(span);
    let rect = buffer.area;
    let clock = ctx.icons.get(Icon::Clock);
    let name = dialog::one_line(window.name()).into_owned();
    let edge = match () {
        _ if chosen && ctx.focused => BLUE,
        _ if chosen => FG,
        _ => hue,
    };
    let tile = i32::from(rect.width) < TILE_WIDTH || i32::from(rect.height) < TILE_HEIGHT;
    if tile {
        let fill = if chosen { edge } else { tint(hue, 0.4) };
        buffer.set_style(rect, Style::default().bg(fill));
        buffer.set_line(
            0,
            0,
            &Line::from(vec![
                Span::styled(format!("{clock} "), Style::default().fg(hue)),
                Span::styled(name, Style::default().fg(FG).bold()),
            ]),
            rect.width,
        );
        if chosen {
            buffer.set_style(rect, Style::default().fg(BG));
        }
        return Tile {
            buffer,
            body: Rect::default(),
            terminal: false,
        };
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border(chosen))
        .border_style(Style::default().fg(edge))
        .title(Line::from(vec![
            Span::styled(format!(" {clock} "), Style::default().fg(hue)),
            Span::styled(name, Style::default().fg(hue).bold()),
            Span::raw(" "),
        ]))
        .style(Style::reset().bg(tint(hue, 0.12)));
    let body = block.inner(rect);
    block.render(rect, &mut buffer);
    if chosen {
        title_bar(&mut buffer, edge);
    }
    Paragraph::new(dialog::one_line(&note.detail).into_owned())
        .style(Style::default().fg(FG))
        .wrap(Wrap { trim: true })
        .render(body, &mut buffer);
    Tile {
        buffer,
        body,
        terminal: false,
    }
}

/// The selected window's border is thick, to find it among the others.
fn border(chosen: bool) -> BorderType {
    if chosen {
        BorderType::Thick
    } else {
        BorderType::Rounded
    }
}

/// The selected window's top row as a solid bar in its border's color,
/// its title dark on it.
fn title_bar(buffer: &mut Buffer, color: Color) {
    let area = buffer.area;
    for column in area.left()..area.right() {
        let cell = &mut buffer[(column, area.y)];
        if matches!(cell.symbol(), "━" | "┏" | "┓") {
            cell.set_symbol(" ");
        }
        cell.set_style(Style::default().fg(BG).bg(color).bold());
    }
}

/// A window's body in `area`: its live terminal, cropped as the preview
/// crops, else its newest messages, else why neither shows.
fn contents(
    window: &Window,
    shot: Option<&Result<Preview, String>>,
    buffer: &mut Buffer,
    area: Rect,
) {
    match shot {
        Some(Ok(preview)) => {
            let mut scroll = Scroll::default();
            tui_term::widget::PseudoTerminal::new(&preview.viewport(&mut scroll, area))
                .style(crate::preview::style())
                .render(area, buffer);
            return;
        }
        Some(Err(error)) if window.peek.is_empty() => {
            Paragraph::new(error.as_str())
                .style(Style::default().fg(MUTED))
                .wrap(Wrap { trim: true })
                .render(area, buffer);
            return;
        }
        _ => {}
    }
    if window.peek.is_empty() {
        let text = if window.exited {
            "This conversation has ended."
        } else if window.pane.is_empty() {
            "No terminal here and no transcript to read."
        } else {
            ""
        };
        Paragraph::new(text)
            .style(Style::default().fg(MUTED))
            .wrap(Wrap { trim: true })
            .render(area, buffer);
        return;
    }
    let mut lines = Vec::new();
    for message in &window.peek {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(if message.owner {
            // A shared conversation's prompt names its sender.
            let text = match crate::machines_ui::sender(&window.process_key, &message.text) {
                Some((name, rest)) => format!("{name}: {rest}"),
                None => message.text.clone(),
            };
            Line::styled(format!("› {text}"), Style::default().fg(BLUE))
        } else if message.response {
            Line::styled(message.text.clone(), Style::default().fg(MUTED))
        } else {
            Line::styled(message.text.clone(), Style::default().fg(FG))
        });
    }
    // The newest at the bottom, scrolled into view.
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: true });
    let scroll = paragraph
        .line_count(area.width)
        .saturating_sub(usize::from(area.height));
    paragraph
        .scroll((scroll.min(usize::from(u16::MAX)) as u16, 0))
        .render(area, buffer);
}

/// The way a line leaves or enters a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heading {
    Up,
    Down,
    Left,
    Right,
}

/// A line from an agent's window to one it launched: down, across, and
/// down when the child is below, else across, down, and across, beneath
/// the windows.
fn edge(
    buffer: &mut Buffer,
    area: Rect,
    from: Span2,
    to: Span2,
    style: Style,
) -> Option<(i32, i32, &'static str, Style)> {
    let middle = |a: i32, b: i32| a + (b - a) / 2;
    let points = if to.y0 > from.y1 {
        let (start, end) = (
            (middle(from.x0, from.x1), from.y1),
            (middle(to.x0, to.x1), to.y0 - 1),
        );
        let turn = middle(start.1, end.1);
        vec![start, (start.0, turn), (end.0, turn), end]
    } else if to.y1 < from.y0 {
        let (start, end) = (
            (middle(from.x0, from.x1), from.y0 - 1),
            (middle(to.x0, to.x1), to.y1),
        );
        let turn = middle(start.1, end.1);
        vec![start, (start.0, turn), (end.0, turn), end]
    } else if to.x0 > from.x1 {
        let (start, end) = (
            (from.x1, middle(from.y0, from.y1)),
            (to.x0 - 1, middle(to.y0, to.y1)),
        );
        let turn = middle(start.0, end.0);
        vec![start, (turn, start.1), (turn, end.1), end]
    } else if to.x1 < from.x0 {
        let (start, end) = (
            (from.x0 - 1, middle(from.y0, from.y1)),
            (to.x1, middle(to.y0, to.y1)),
        );
        let turn = middle(start.0, end.0);
        vec![start, (turn, start.1), (turn, end.1), end]
    } else {
        // Overlapping windows have no room for a line.
        return None;
    };
    path(buffer, area, &points, style).map(|(x, y, arrow)| (x, y, arrow, style))
}

/// Draws an orthogonal path through `points`, its corners rounded; returns
/// the arrowhead for its end.
fn path(
    buffer: &mut Buffer,
    area: Rect,
    points: &[(i32, i32)],
    style: Style,
) -> Option<(i32, i32, &'static str)> {
    let heading = |a: (i32, i32), b: (i32, i32)| match (b.0.cmp(&a.0), b.1.cmp(&a.1)) {
        (std::cmp::Ordering::Greater, _) => Some(Heading::Right),
        (std::cmp::Ordering::Less, _) => Some(Heading::Left),
        (_, std::cmp::Ordering::Greater) => Some(Heading::Down),
        (_, std::cmp::Ordering::Less) => Some(Heading::Up),
        _ => None,
    };
    // Points that repeat say nothing about direction.
    let mut points: Vec<(i32, i32)> = points.to_vec();
    points.dedup();
    if points.len() < 2 {
        return None;
    }
    let mut last = None;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some(way) = heading(a, b) else {
            continue;
        };
        let line = match way {
            Heading::Up | Heading::Down => "│",
            Heading::Left | Heading::Right => "─",
        };
        let corner = |from: Heading, to: Heading| match (from, to) {
            (Heading::Down, Heading::Right) | (Heading::Left, Heading::Up) => "╰",
            (Heading::Down, Heading::Left) | (Heading::Right, Heading::Up) => "╯",
            (Heading::Up, Heading::Right) | (Heading::Left, Heading::Down) => "╭",
            (Heading::Up, Heading::Left) | (Heading::Right, Heading::Down) => "╮",
            _ => line,
        };
        let (mut x, mut y) = a;
        loop {
            let symbol = if (x, y) == a {
                last.map_or(line, |from| corner(from, way))
            } else {
                line
            };
            cross(buffer, area, x, y, symbol, style);
            if (x, y) == b {
                break;
            }
            match way {
                Heading::Up => y -= 1,
                Heading::Down => y += 1,
                Heading::Left => x -= 1,
                Heading::Right => x += 1,
            }
        }
        last = Some(way);
    }
    let (way, &(x, y)) = (last?, points.last()?);
    let arrow = match way {
        Heading::Up => "▲",
        Heading::Down => "▼",
        Heading::Left => "◀",
        Heading::Right => "▶",
    };
    Some((x, y, arrow))
}

/// The ways a line leaves a cell, as bits.
const UP: u8 = 1;
const DOWN: u8 = 2;
const LEFT: u8 = 4;
const RIGHT: u8 = 8;

/// The line symbol for each set of ways out of its cell.
const JOINS: [&str; 16] = [
    " ", "│", "│", "│", "─", "╯", "╮", "┤", "─", "╰", "╭", "├", "─", "┴", "┬", "┼",
];

/// The ways a line symbol leaves its cell: a straight line both ways.
fn ways(symbol: &str) -> Option<u8> {
    JOINS
        .iter()
        .rposition(|join| *join == symbol)
        .filter(|ways| *ways != 0)
        .map(|ways| ways as u8)
}

/// Orthogonal lines drawn together, so that where they meet they join:
/// each cell's ways out and color, and the ends that meet a frame's border.
struct Lines {
    area: Rect,
    cells: HashMap<(i32, i32), (u8, Color)>,
    ends: HashSet<(i32, i32)>,
}

impl Lines {
    fn new(area: Rect) -> Self {
        Self {
            area,
            cells: HashMap::new(),
            ends: HashSet::new(),
        }
    }

    /// A line through `points`, each turn a right angle, from one frame's
    /// border to another's. Only the cells in the area count, so a line
    /// across a vast board costs no more than the screen.
    fn trace(&mut self, points: &[(i32, i32)], color: Color) {
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return;
        };
        if first == last {
            return;
        }
        self.ends.extend([*first, *last]);
        let (left, right) = (i32::from(self.area.x), i32::from(self.area.right()) - 1);
        let (top, bottom) = (i32::from(self.area.y), i32::from(self.area.bottom()) - 1);
        for pair in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let cells: Vec<((i32, i32), u8)> = if y0 == y1 {
                let (low, high) = (x0.min(x1), x0.max(x1));
                if !(top..=bottom).contains(&y0) {
                    continue;
                }
                (low.max(left)..=high.min(right))
                    .map(|x| {
                        let ways =
                            if x > low { LEFT } else { 0 } | if x < high { RIGHT } else { 0 };
                        ((x, y0), ways)
                    })
                    .collect()
            } else if x0 == x1 {
                let (low, high) = (y0.min(y1), y0.max(y1));
                if !(left..=right).contains(&x0) {
                    continue;
                }
                (low.max(top)..=high.min(bottom))
                    .map(|y| {
                        let ways = if y > low { UP } else { 0 } | if y < high { DOWN } else { 0 };
                        ((x0, y), ways)
                    })
                    .collect()
            } else {
                continue;
            };
            for (place, ways) in cells.into_iter().filter(|(_, ways)| *ways != 0) {
                let cell = self.cells.entry(place).or_insert((0, color));
                *cell = (cell.0 | ways, color);
            }
        }
    }

    /// Draws the lines: a line's end joins the border it meets, in the
    /// border's color, and is left out where no border shows.
    fn draw(self, buffer: &mut Buffer) {
        for ((x, y), (out, color)) in self.cells {
            if self.ends.contains(&(x, y)) {
                if let Some(cell) = cell(buffer, self.area, x, y)
                    && let Some(border) = ways(cell.symbol())
                {
                    cell.set_symbol(JOINS[usize::from(border | out)]);
                }
                continue;
            }
            cross(
                buffer,
                self.area,
                x,
                y,
                JOINS[usize::from(out)],
                Style::default().fg(color),
            );
        }
    }
}

/// A line symbol, crossing a line already there at right angles.
fn cross(buffer: &mut Buffer, area: Rect, x: i32, y: i32, symbol: &str, style: Style) {
    let crossing = cell(buffer, area, x, y)
        .is_some_and(|cell| matches!((cell.symbol(), symbol), ("│", "─") | ("─", "│") | ("┼", _)));
    put(
        buffer,
        area,
        x,
        y,
        if crossing { "┼" } else { symbol },
        style,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Two projects: the Master orchestrating two agents in a second frame,
    /// with the worker's frames as the contract computes them.
    pub(crate) fn fixture() -> Value {
        json!({
            "as_of_ms": 0,
            "windows": [
                {"key":"m","title":"Master","provider":"claude","project":"home","state":"running","detail":"","updated_ms":3,"pane":"%1","pid":11,"process_key":"pm","conversation_key":"m","x":0,"y":0,"w":80,"h":24},
                {"key":"a","parent":"m","title":"Web app","provider":"codex","project":"shop","state":"question","detail":"","updated_ms":2,"pane":"%2","pid":12,"process_key":"pa","conversation_key":"a","x":90,"y":0,"w":80,"h":24},
                {"key":"b","parent":"m","title":"API","provider":"omp","project":"shop","state":"idle","detail":"","updated_ms":1,"pane":"","pid":13,"process_key":"pb","conversation_key":"b","x":174,"y":0,"w":80,"h":24,
                 "peek":[{"owner":true,"response":false,"text":"Add the orders endpoint","ts_ms":0},{"owner":false,"response":false,"text":"Added it with tests.","ts_ms":0}]},
            ],
            "frames": [
                {"project":"home","state":"running","x":-2,"y":-3,"w":84,"h":28},
                {"project":"shop","state":"attention","color":6,"x":88,"y":-3,"w":168,"h":28},
            ],
        })
    }

    /// The worker's tree: the Master's frame on top, two projects under it
    /// side by side, 16 columns apart, 10 rows below, and centered under it.
    fn tree() -> Value {
        json!({
            "as_of_ms": 0,
            "windows": [
                {"key":"m","title":"Master","provider":"claude","project":"home","state":"running","updated_ms":3,"pane":"","pid":11,"process_key":"pm","x":0,"y":0,"w":80,"h":24},
                {"key":"a","title":"API","provider":"codex","project":"api","state":"idle","updated_ms":2,"pane":"","pid":12,"process_key":"pa","x":-50,"y":38,"w":80,"h":24},
                {"key":"w","title":"Web","provider":"omp","project":"web","state":"question","updated_ms":1,"pane":"","pid":13,"process_key":"pw","x":50,"y":38,"w":80,"h":24},
            ],
            "frames": [
                {"project":"home","state":"running","color":0,"x":-2,"y":-3,"w":84,"h":28},
                {"project":"api","state":"ready","color":6,"parent":"home","x":-52,"y":35,"w":84,"h":28},
                {"project":"web","state":"attention","color":3,"parent":"home","x":48,"y":35,"w":84,"h":28},
            ],
        })
    }

    pub(crate) fn canvas() -> Canvas {
        let mut canvas = Canvas::new();
        canvas.update(Board::parse(&fixture()).unwrap());
        canvas
    }

    fn render(
        canvas: &Canvas,
        width: u16,
        height: u16,
        shots: &HashMap<String, Result<Preview, String>>,
    ) -> (Buffer, Drawn) {
        render_teams(canvas, width, height, shots, &Default::default())
    }

    fn render_teams(
        canvas: &Canvas,
        width: u16,
        height: u16,
        shots: &HashMap<String, Result<Preview, String>>,
        teams: &muxscope_ui_common::team::Roster,
    ) -> (Buffer, Drawn) {
        let icons = IconSet::detect(crate::config::Icons::Text);
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
        let ctx = Ctx {
            icons: &icons,
            shots,
            focused: true,
            typing: false,
            hints: &HashMap::new(),
            teams,
        };
        let area = buffer.area;
        let drawn = canvas.draw(&mut buffer, area, &ctx);
        (buffer, drawn)
    }

    fn lines(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|row| {
                (0..buffer.area.width)
                    .map(|column| buffer[(column, row)].symbol().to_owned())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn windows_tag_managers_and_name_each_members_manager() {
        let mut teams = muxscope_ui_common::team::Roster::default();
        teams.add("a", true, None, "Web app");
        teams.add("b", false, Some("a"), "API");
        let (buffer, _) = render_teams(&canvas(), 220, 60, &HashMap::new(), &teams);
        let text = lines(&buffer);
        assert!(
            text.iter().any(|line| line.contains("[Manager] Web app")),
            "{text:#?}"
        );
        assert!(
            text.iter().any(|line| line.contains("API ↳ Web app")),
            "{text:#?}"
        );
        // Without the manager listed, no member tag.
        let mut stray = muxscope_ui_common::team::Roster::default();
        stray.add("b", false, Some("a"), "API");
        let (buffer, _) = render_teams(&canvas(), 220, 60, &HashMap::new(), &stray);
        assert!(!lines(&buffer).iter().any(|line| line.contains('↳')));
    }

    #[test]
    fn a_muted_agents_window_is_marked_beside_its_state() {
        let mut fixture = fixture();
        let windows = fixture["windows"].as_array_mut().unwrap();
        windows[0]["muted"] = true.into();
        let title = windows[0]["title"].as_str().unwrap().to_owned();
        let mut canvas = Canvas::new();
        canvas.update(Board::parse(&fixture).unwrap());
        assert!(canvas.windows[0].muted && !canvas.windows[1].muted);
        let (buffer, _) = render(&canvas, 220, 60, &HashMap::new());
        let muted = IconSet::detect(crate::config::Icons::Text).get(Icon::Muted);
        let text = lines(&buffer);
        let line = text
            .iter()
            .find(|line| line.contains(&title))
            .unwrap_or_else(|| panic!("{title}: {text:?}"));
        let at = line.find(&title).unwrap();
        assert!(line[..at].contains(muted), "{line}");
        assert_eq!(text.iter().filter(|line| line.contains(muted)).count(), 1);
    }

    #[test]
    fn frames_are_recomputed_as_the_worker_computes_them() {
        let board = Board::parse(&fixture()).unwrap();
        for frame in &board.frames {
            let members = board.windows.iter().filter(|w| w.project == frame.project);
            assert_eq!(
                frame_around(members),
                Some(frame.cells),
                "{}",
                frame.project
            );
        }
        assert_eq!(board.windows[1].parent.as_deref(), Some("m"));
        assert_eq!(board.windows[2].peek.len(), 2);
    }

    #[test]
    fn the_board_draws_frames_windows_edges_and_the_minimap() {
        let mut canvas = canvas();
        // A pane's live terminal fills its window at 100%.
        let mut shots = HashMap::new();
        shots.insert(
            "%2".to_owned(),
            Ok(Preview::new(
                "$ cargo test\nrunning 3 tests\n",
                100,
                30,
                0,
                1,
                true,
            )),
        );
        let (buffer, drawn) = render(&canvas, 260, 60, &shots);
        let text = lines(&buffer).join("\n");
        // Fitted: 260 columns hold both frames at 100%.
        assert_eq!(canvas.zoom(), 1.0);
        assert!(text.contains("● home"), "{text}");
        assert!(text.contains("● shop"), "{text}");
        assert!(text.contains("Web app"));
        assert!(text.contains("running 3 tests"), "{text}");
        // Outside tmux, an agent's newest messages show instead.
        assert!(text.contains("› Add the orders endpoint"));
        assert!(text.contains("Added it with tests."));
        // The Master's line to the agents it launched, beside it, ends in arrows.
        assert!(text.contains('▶'), "{text}");
        // The minimap in the bottom-right corner outlines the view.
        let rows = lines(&buffer);
        let map = canvas.map.get().unwrap();
        assert!(map.inner.x > 200 && map.inner.bottom() == 59, "{map:?}");
        assert!(
            rows[usize::from(map.inner.y)..usize::from(map.inner.bottom())]
                .iter()
                .any(|row| row.contains('┘')),
            "{text}"
        );
        // Both children's arrowheads show, though one line runs on past the
        // first, the selected one, whose border is thick.
        assert!(text.contains("┼▶┃") && text.contains("─▶│"), "{text}");
        // The header's dot shows the frame's most urgent state, the shop's
        // question; its name and border are the project's own color.
        let header = rows.iter().position(|row| row.contains("● shop")).unwrap();
        let column = rows[header]
            .find("● shop")
            .map(|at| rows[header][..at].chars().count())
            .unwrap();
        assert_eq!(buffer[(column as u16, header as u16)].fg, RED);
        let shop = project_color(6);
        assert_eq!(buffer[(column as u16 + 2, header as u16)].fg, shop);
        assert_eq!(buffer[(column as u16 - 2, header as u16)].symbol(), "│");
        assert_eq!(buffer[(column as u16 - 2, header as u16)].fg, shop);
        // Without a color from the worker, a frame takes the first.
        let home = rows.iter().position(|row| row.contains("● home")).unwrap();
        let column = rows[home]
            .find("● home")
            .map(|at| rows[home][..at].chars().count())
            .unwrap();
        assert_eq!(
            buffer[(column as u16 + 2, home as u16)].fg,
            project_color(0)
        );
        // Frames without a parent stand alone: no tee joins a line to them.
        assert!(!text.contains('┬') && !text.contains('┴'), "{text}");
        assert!(drawn.panes.contains(&("%2".to_owned(), 12)));
        // Selected first: the agent with a question, its terminal on screen.
        assert_eq!(canvas.selected().unwrap().key, "a");
        assert!(!drawn.terminal.is_empty());
        // It stands out: its top row a solid bar, its title dark on it, the
        // others' titles on their thin borders.
        let bar = |title: &str| {
            let row = rows.iter().position(|row| row.contains(title)).unwrap();
            let column = rows[row][..rows[row].find(title).unwrap()].chars().count();
            (
                buffer[(column as u16, row as u16)].clone(),
                rows[row].clone(),
            )
        };
        let (cell, row) = bar("Web app");
        assert_eq!((cell.fg, cell.bg), (BG, BLUE), "{row}");
        assert!(!row.contains('━') && !row.contains('┏'), "{row}");
        let (cell, row) = bar("API");
        assert_ne!(cell.bg, BLUE, "{row}");
        assert!(row.contains("╭ ○ pi API ─"), "{row}");
        canvas.step(1, 0);
        assert_eq!(canvas.selected().unwrap().key, "b");
    }

    #[test]
    fn project_colors_turn_around_the_hue_circle_and_read_on_the_board() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Color::Rgb(255, 0, 0));
        assert_eq!(hsl(120.0, 1.0, 0.5), Color::Rgb(0, 255, 0));
        assert_eq!(hsl(240.0, 1.0, 0.5), Color::Rgb(0, 0, 255));
        // Color 0 is hue 45, an amber; 6 is half the circle on, a blue.
        let Color::Rgb(r, g, b) = project_color(0) else {
            unreachable!()
        };
        assert!(r > g && g > b, "{r} {g} {b}");
        let Color::Rgb(r, g, b) = project_color(6) else {
            unreachable!()
        };
        assert!(b > g && g > r, "{r} {g} {b}");
        assert_eq!(project_color(12), project_color(0));
        // Every one stands out from the board's background.
        let luminance = |color: Color| {
            let Color::Rgb(r, g, b) = color else {
                unreachable!()
            };
            let linear = |channel: u8| {
                let value = f64::from(channel) / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
        };
        let colors: HashSet<_> = (0..12)
            .map(|color| {
                let shade = project_color(color);
                let contrast = (luminance(shade) + 0.05) / (luminance(BG) + 0.05);
                assert!(contrast > 6.0, "{color}: {contrast}");
                format!("{shade:?}")
            })
            .collect();
        assert_eq!(colors.len(), 12);
    }

    #[test]
    fn tree_lines_join_each_frame_to_its_parent_and_follow_a_move() {
        let mut canvas = Canvas::new();
        canvas.update(Board::parse(&tree()).unwrap());
        let shots = HashMap::new();
        let (buffer, _) = render(&canvas, 200, 70, &shots);
        // Fitted at 100%: board column x shows at x + 60, row y at y + 5.
        let view = canvas.view.get();
        assert_eq!((view.x, view.y, view.zoom), (-60.0, -5.0, 1.0));
        let at = |buffer: &Buffer, x: u16, y: u16| buffer[(x, y)].symbol().to_owned();
        let line = tint(project_color(0), TREE_LINE);
        // Down from the middle of the Master's frame's bottom edge, halfway,
        // across to each child, and down into the middle of its top edge.
        assert_eq!(at(&buffer, 100, 29), "┬");
        assert_eq!(buffer[(100, 29)].fg, project_color(0));
        for row in 30..34 {
            assert_eq!(at(&buffer, 100, row), "│", "{row}");
            assert_eq!(buffer[(100, row)].fg, line);
        }
        assert_eq!(at(&buffer, 100, 34), "┴");
        assert_eq!(at(&buffer, 50, 34), "╭");
        assert_eq!(at(&buffer, 75, 34), "─");
        assert_eq!(at(&buffer, 150, 34), "╮");
        assert_eq!(at(&buffer, 125, 34), "─");
        assert_eq!(buffer[(125, 34)].fg, line);
        for row in 35..40 {
            assert_eq!(at(&buffer, 50, row), "│", "{row}");
            assert_eq!(at(&buffer, 150, row), "│", "{row}");
        }
        assert_eq!(at(&buffer, 50, 40), "┴");
        assert_eq!(buffer[(50, 40)].fg, project_color(6));
        assert_eq!(at(&buffer, 150, 40), "┴");
        assert_eq!(buffer[(150, 40)].fg, project_color(3));
        // Each frame in its own color, in the minimap too.
        let map = canvas.map.get().unwrap();
        let fills: HashSet<Color> = buffer
            .content()
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                let position = buffer.pos_of(*index);
                map.inner.contains(Position::new(position.0, position.1))
            })
            .map(|(_, cell)| cell.bg)
            .collect();
        for color in [0, 6, 3] {
            assert!(fills.contains(&tint(project_color(color), 0.55)), "{color}");
        }

        // Moving the API's frame 10 right and 2 down moves its line with it.
        canvas.select("a");
        assert!(canvas.start_move(true));
        canvas.nudge(10, 2);
        let (buffer, _) = render(&canvas, 200, 70, &shots);
        assert_eq!(canvas.view.get(), view);
        assert_eq!(at(&buffer, 100, 29), "┬");
        // The Web's line still turns at row 34; the API's now at 35.
        assert_eq!(at(&buffer, 100, 34), "├");
        assert_eq!(at(&buffer, 100, 35), "╯");
        assert_eq!(at(&buffer, 60, 35), "╭");
        assert_eq!(at(&buffer, 60, 42), "┴");
        assert_eq!(buffer[(60, 42)].fg, project_color(6));
        assert_eq!(ways(&at(&buffer, 50, 34)), None, "the old line is gone");
        // Put back, it is where it was.
        canvas.cancel_move();
        let (buffer, _) = render(&canvas, 200, 70, &shots);
        assert_eq!(at(&buffer, 100, 34), "┴");
        assert_eq!(at(&buffer, 50, 40), "┴");

        // A parent no longer on the board joins nothing.
        let mut board = Board::parse(&tree()).unwrap();
        board.frames[2].parent = Some("gone".into());
        canvas.update(board);
        let (buffer, _) = render(&canvas, 200, 70, &shots);
        assert_eq!(at(&buffer, 100, 34), "╯");
        assert_eq!(at(&buffer, 150, 40), "─");
    }

    /// A schedule's note above the agent it started, and an ended agent
    /// that started a live one, as the worker sends them.
    fn origins() -> Value {
        json!({
            "as_of_ms": 0,
            "windows": [
                {"key":"w","parent":"schedule:daily:work","title":"Report","provider":"codex","project":"work","state":"running","updated_ms":2,"pane":"%5","pid":15,"process_key":"pw","x":0,"y":9,"w":80,"h":24},
                {"key":"old","title":"Planner","provider":"claude","project":"work","state":"exited","updated_ms":5,"pane":"","conversation_key":"old","exited":true,"x":84,"y":0,"w":80,"h":24,
                 "peek":[{"owner":true,"response":false,"text":"Plan the release","ts_ms":0}]},
                {"key":"h","parent":"old","title":"Helper","provider":"omp","project":"work","state":"idle","updated_ms":1,"pane":"%6","pid":16,"process_key":"ph","x":84,"y":27,"w":80,"h":24},
            ],
            "notes": [
                {"key":"schedule:daily:work","kind":"schedule","id":"daily","title":"daily","detail":"Write the daily report","project":"work","x":0,"y":0,"w":80,"h":6},
            ],
            "frames": [{"project":"work","state":"running","color":3,"x":-2,"y":-3,"w":168,"h":55}],
        })
    }

    #[test]
    fn a_shared_project_is_its_own_frame_named_with_its_sharer() {
        let shared = muxscope_protocol::peer_key(
            "georgi",
            &muxscope_protocol::machine_key(
                "groceries",
                &muxscope_protocol::process_key("boot", "claude", 170, "1"),
            )
            .unwrap(),
        )
        .unwrap();
        let board = Board::parse(&json!({
            "windows": [
                {"key":"mine","title":"Mine","provider":"claude","project":"groceries","state":"idle",
                 "pane":"%1","pid":11,"process_key":"pm","x":0,"y":3,"w":80,"h":24},
                {"key":"theirs","title":"Theirs","provider":"claude","project":"groceries","state":"running",
                 "pane":"","pid":0,"process_key":shared,"machine":{"name":"groceries","state":"running"},
                 "shared":{"by":"Georgi","person":"georgi","key":"k","state":"linked"},
                 "peek":[{"owner":true,"response":false,"text":"Muxscope: from \"Ana\". Buy milk","ts_ms":0}],
                 "x":90,"y":3,"w":80,"h":24},
            ],
            "frames": [
                {"project":"groceries","state":"ready","color":1,"x":-2,"y":0,"w":84,"h":28},
                {"project":"groceries","person":"georgi","shared_by":"Georgi","state":"running",
                 "color":4,"x":88,"y":0,"w":84,"h":28},
            ],
        }))
        .unwrap();
        assert_eq!(board.windows[0].project, "groceries");
        assert_eq!(board.windows[1].project, "groceries ⇄ Georgi");
        assert!(crate::machines_ui::is_handle(board.windows[1].pid));
        let mut canvas = Canvas::new();
        canvas.update(board);
        assert_eq!(canvas.frames.len(), 2);
        assert_eq!(canvas.color("groceries ⇄ Georgi"), Some(4));
        assert_eq!(canvas.shared("groceries"), None);
        assert_eq!(
            canvas.shared("groceries ⇄ Georgi"),
            Some(&("georgi".to_owned(), "groceries".to_owned()))
        );
    }

    #[test]
    fn notes_and_ended_agents_show_what_started_each_window() {
        let board = Board::parse(&origins()).unwrap();
        let note = board
            .windows
            .iter()
            .find(|w| w.key == "schedule:daily:work")
            .unwrap();
        assert_eq!(
            note.note,
            Some(Note {
                kind: "schedule".into(),
                id: "daily".into(),
                detail: "Write the daily report".into()
            })
        );
        assert_eq!(
            (note.schedule(), note.live(), note.cells().h),
            (Some("daily"), false, 6)
        );
        let old = board.windows.iter().find(|w| w.key == "old").unwrap();
        assert!(old.exited && !old.live() && old.schedule().is_none());
        assert_eq!(frame_around(&board.windows), Some(board.frames[0].cells));
        let mut canvas = Canvas::new();
        canvas.update(board);
        // A live agent is selected first, though an ended one is newer.
        assert_eq!(canvas.selected().unwrap().key, "w");
        let mut shots = HashMap::new();
        for pane in ["%5", "%6"] {
            shots.insert(
                pane.to_owned(),
                Ok(Preview::new("live terminal\n", 80, 24, 0, 1, true)),
            );
        }
        let (buffer, drawn) = render(&canvas, 200, 70, &shots);
        let text = lines(&buffer).join("\n");
        assert_eq!(canvas.zoom(), 1.0);
        // The note: a clock, its schedule, and its prompt's first line, in
        // the frame's color.
        let (area, view) = (canvas.area.get(), canvas.view.get());
        let span = |key: &str| {
            view.screen(
                area,
                canvas
                    .windows
                    .iter()
                    .find(|w| w.key == key)
                    .unwrap()
                    .cells(),
            )
        };
        let at = |x: i32, y: i32| &buffer[(x as u16, y as u16)];
        let note = span("schedule:daily:work");
        assert!(text.contains("╭ ◷ daily ─"), "{text}");
        assert!(text.contains("│Write the daily report"), "{text}");
        assert_eq!(at(note.x0, note.y0).symbol(), "╭");
        assert_eq!(at(note.x0, note.y0).fg, project_color(3));
        assert_eq!(
            at(note.x0 + 1, note.y0 + 1).bg,
            tint(project_color(3), 0.12)
        );
        // A line runs from it down to the agent it started.
        let report = span("w");
        assert_eq!(at(note.x0 + 40, note.y1).symbol(), "│");
        assert_eq!(at(note.x0 + 40, report.y0 - 1).symbol(), "▼");
        // The ended agent: dimmed and marked, its last prompt and no
        // terminal, with a line to the agent it started.
        let planner = span("old");
        assert!(text.contains("╭ · Claude Planner · ended ─"), "{text}");
        assert_eq!(at(planner.x0 + 13, planner.y0).fg, MUTED);
        assert!(text.contains("› Plan the release"), "{text}");
        assert_eq!(at(planner.x0 + 1, planner.y0 + 1).fg, MUTED);
        let helper = span("h");
        assert_eq!(at(helper.x0 + 40, helper.y0 - 1).symbol(), "▼");
        assert_eq!(
            drawn.panes,
            vec![("%6".to_owned(), 16), ("%5".to_owned(), 15)]
        );
        // Arrows select the note and the ended agent like any window.
        canvas.step(0, -1);
        assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
        canvas.step(1, 0);
        assert_eq!(canvas.selected().unwrap().key, "old");
        // A note moves like a window.
        canvas.select("schedule:daily:work");
        assert!(canvas.start_move(false));
        canvas.nudge(-4, 0);
        assert_eq!(
            canvas.drop_move(),
            Some(vec![Move {
                key: "schedule:daily:work".into(),
                x: -4,
                y: 0
            }])
        );
    }

    #[test]
    fn a_click_on_a_notes_body_opens_it_and_its_title_drags_it() {
        let mut canvas = Canvas::new();
        canvas.update(Board::parse(&origins()).unwrap());
        render(&canvas, 200, 70, &HashMap::new());
        let (area, view) = (canvas.area.get(), canvas.view.get());
        let note = view.screen(
            area,
            canvas
                .windows
                .iter()
                .find(|w| w.note.is_some())
                .unwrap()
                .cells(),
        );
        let click = |kind, column: i32, row: i32| MouseEvent {
            kind,
            column: column as u16,
            row: row as u16,
            modifiers: KeyModifiers::empty(),
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        assert_eq!(
            canvas.mouse(click(down, note.x0 + 5, note.y0 + 2)),
            Some(Gesture::Open)
        );
        assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
        assert_eq!(canvas.mouse(click(up, note.x0 + 5, note.y0 + 2)), None);
        // Its title drags it; a click there alone moves nothing.
        canvas.select("w");
        assert_eq!(canvas.mouse(click(down, note.x0 + 5, note.y0)), None);
        assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
        assert_eq!(canvas.mouse(click(up, note.x0 + 5, note.y0)), None);
        assert_eq!(canvas.mouse(click(down, note.x0 + 5, note.y0)), None);
        canvas.mouse(click(
            MouseEventKind::Drag(MouseButton::Left),
            note.x0 + 8,
            note.y0,
        ));
        assert_eq!(
            canvas.mouse(click(up, note.x0 + 8, note.y0)),
            Some(Gesture::Drop(vec![Move {
                key: "schedule:daily:work".into(),
                x: 3,
                y: 0
            }]))
        );
        // A click on a window's body only selects it.
        let report = view.screen(
            area,
            canvas
                .windows
                .iter()
                .find(|w| w.key == "w")
                .unwrap()
                .cells(),
        );
        assert_eq!(
            canvas.mouse(click(down, report.x0 + 5, report.y0 + 5)),
            None
        );
        assert_eq!(canvas.selected().unwrap().key, "w");
    }

    #[test]
    fn small_zooms_show_newest_messages_or_lines_then_title_tiles() {
        let mut board = Board::parse(&fixture()).unwrap();
        board.windows[0].peek = vec![
            Message {
                owner: true,
                response: false,
                text: "Ship it".into(),
            },
            Message {
                owner: false,
                response: true,
                text: "Shipped the release.".into(),
            },
        ];
        let mut canvas = Canvas::new();
        canvas.update(board);
        let lines_of = |count: usize| {
            (1..=count)
                .map(|line| format!("\x1b[31mline {line:02}\x1b[0m\n"))
                .collect::<String>()
        };
        let mut shots = HashMap::new();
        for pane in ["%1", "%2"] {
            shots.insert(
                pane.to_owned(),
                Ok(Preview::new(&lines_of(20), 80, 24, 0, 20, true)),
            );
        }
        // At 100% each window shows its terminal.
        let (_, drawn) = render(&canvas, 300, 70, &shots);
        assert_eq!(canvas.zoom(), 1.0);
        assert_eq!(drawn.panes.len(), 2);
        canvas.zoom_step(false);
        assert_eq!(canvas.zoom(), 0.5);
        let (buffer, drawn) = render(&canvas, 300, 70, &shots);
        let text = lines(&buffer).join("\n");
        // Smaller, a window with messages shows the newest, and needs no
        // capture; a terminal shows its newest lines, in their colors.
        assert!(text.contains("› Ship it"), "{text}");
        assert!(text.contains("Shipped the"), "{text}");
        assert_eq!(drawn.panes, vec![("%2".to_owned(), 12)]);
        assert!(
            text.contains("line 20") && !text.contains("line 01"),
            "{text}"
        );
        let red = buffer
            .content()
            .iter()
            .any(|cell| cell.symbol() == "l" && cell.fg == Color::Indexed(1));
        assert!(red, "{text}");
        assert!(!text.contains('▀'), "{text}");
        // Far out, windows are tiles with their titles.
        canvas.zoom_step(false);
        canvas.zoom_step(false);
        assert_eq!(canvas.zoom(), MIN_ZOOM);
        canvas.zoom_step(false);
        assert_eq!(canvas.zoom(), MIN_ZOOM);
        let (buffer, drawn) = render(&canvas, 300, 70, &shots);
        assert!(drawn.panes.is_empty());
        let text = lines(&buffer).join("\n");
        assert!(text.contains("? Web app"), "{text}");
        canvas.zoom_step(true);
        assert_eq!(canvas.zoom(), 0.25);
    }

    #[test]
    fn the_first_drawing_fits_every_window_however_far_out() {
        let mut board = Board::parse(&tree()).unwrap();
        // Two more projects far to the sides: no step fits the board.
        for (key, x) in [("far-left", -1500), ("far-right", 1500)] {
            let mut window = board.windows[1].clone();
            (window.key, window.process_key, window.project, window.x) =
                (key.into(), key.into(), key.into(), x);
            board.windows.push(window);
        }
        let mut canvas = Canvas::new();
        canvas.update(board);
        let (buffer, _) = render(&canvas, 120, 40, &HashMap::new());
        let fit = canvas.zoom();
        assert!(fit < MIN_ZOOM, "{fit}");
        let shown = canvas.view.get().visible(buffer.area);
        let bounds = canvas.bounds().unwrap();
        assert!(
            shown.x <= bounds.x
                && shown.right() >= bounds.right()
                && shown.y <= bounds.y
                && shown.bottom() >= bounds.bottom(),
            "{shown:?} {bounds:?}"
        );
        // Every window is on screen.
        assert_eq!(canvas.in_view().len(), canvas.windows().len());
        // Out is as far as fitting goes; in, the steps, and out again, fit.
        canvas.zoom_step(false);
        assert_eq!(canvas.zoom(), fit);
        canvas.zoom_step(true);
        assert_eq!(canvas.zoom(), MIN_ZOOM);
        canvas.zoom_step(false);
        assert_eq!(canvas.zoom(), fit);
    }

    #[test]
    fn zooming_in_centers_the_selected_window() {
        let mut canvas = canvas();
        let area = Rect::new(0, 0, 200, 60);
        canvas.area.set(area);
        canvas.fit();
        canvas.select("b");
        canvas.zoom_step(false);
        // Looking elsewhere, zooming in still goes to the selected window.
        canvas.pan(-200, -50);
        canvas.zoom_step(true);
        let view = canvas.view.get();
        assert_eq!(view.zoom, 1.0);
        let window = canvas.selected().unwrap().cells();
        let (x, y) = window.center();
        let middle = view.point(area, area.width / 2, area.height / 2);
        assert!(
            (middle.0 - x).abs() <= 1.0 && (middle.1 - y).abs() <= 1.0,
            "{middle:?} {window:?}"
        );
    }

    #[test]
    fn hints_go_on_the_windows_in_view_in_reading_order() {
        let mut board = Board::parse(&fixture()).unwrap();
        let mut low = board.windows[1].clone();
        (low.key, low.process_key, low.x, low.y) = ("c".into(), "pc".into(), 90, 30);
        board.windows.push(low);
        let mut canvas = Canvas::new();
        canvas.update(board);
        let icons = IconSet::detect(crate::config::Icons::Text);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 300, 80));
        let area = buffer.area;
        canvas.settle(area);
        assert_eq!(canvas.in_view(), ["m", "a", "b", "c"]);
        let hints = HashMap::from([
            ("a".to_owned(), "1".to_owned()),
            ("c".to_owned(), "ab".to_owned()),
        ]);
        let ctx = Ctx {
            icons: &icons,
            shots: &HashMap::new(),
            focused: true,
            typing: false,
            hints: &hints,
            teams: &Default::default(),
        };
        canvas.draw(&mut buffer, area, &ctx);
        let view = canvas.view.get();
        for (key, hint) in [("a", "1"), ("c", "ab")] {
            let window = canvas.windows().iter().find(|w| w.key == key).unwrap();
            let span = view.screen(area, window.cells());
            for (index, letter) in hint.chars().enumerate() {
                let cell = &buffer[((span.x0 as u16) + index as u16, span.y0 as u16)];
                assert_eq!(cell.symbol(), letter.to_string(), "{key}");
                assert_eq!(cell.bg, YELLOW, "{key}");
            }
        }
        // Panned past, a window has no hint.
        canvas.pan(150, 0);
        assert_eq!(canvas.in_view(), ["a", "b", "c"]);
    }

    #[test]
    fn zoom_and_fit_keep_the_board_in_view() {
        let canvas = canvas();
        let area = Rect::new(0, 0, 100, 30);
        canvas.area.set(area);
        canvas.fit();
        let view = canvas.view.get();
        // The board is 258 columns wide with its frames: a quarter fits it.
        assert!((view.zoom - 100.0 / 260.0).abs() < 1e-9, "{view:?}");
        let shown = view.visible(area);
        let bounds = canvas.bounds().unwrap();
        assert!(
            shown.x <= bounds.x && shown.right() >= bounds.right(),
            "{shown:?} {bounds:?}"
        );
        // Fit again: the selected window at 100%, whole.
        canvas.toggle_fit();
        let view = canvas.view.get();
        assert_eq!(view.zoom, 1.0);
        let shown = view.visible(area);
        let window = canvas.selected().unwrap().cells();
        assert!(
            shown.x <= window.x && shown.right() >= window.right(),
            "{shown:?}"
        );
        // A zoom step keeps the selected window's middle where it was.
        let before = view.point(area, 50, 15);
        canvas.zoom_step(false);
        let after = canvas.view.get();
        assert_eq!(after.zoom, 0.5);
        let moved = after.point(area, 50, 15);
        assert!(
            (before.0 - moved.0).abs() <= 2.0 && (before.1 - moved.1).abs() <= 2.0,
            "{before:?} {moved:?}"
        );
        // Panning moves by screen cells, in board cells at this zoom.
        canvas.pan(10, 0);
        assert_eq!(canvas.view.get().x, after.x + 20.0);
    }

    #[test]
    fn arrows_select_the_nearest_window_that_way() {
        let mut board = Board::parse(&fixture()).unwrap();
        // A fourth window under the first two of the shop.
        let mut low = board.windows[1].clone();
        (low.key, low.process_key, low.x, low.y, low.state) =
            ("c".into(), "pc".into(), 130, 30, "running".into());
        board.windows.push(low);
        let mut canvas = Canvas::new();
        canvas.update(board);
        canvas.select("m");
        canvas.step(-1, 0);
        assert_eq!(canvas.selected().unwrap().key, "m");
        canvas.step(1, 0);
        assert_eq!(canvas.selected().unwrap().key, "a");
        canvas.step(0, 1);
        assert_eq!(canvas.selected().unwrap().key, "c");
        canvas.step(0, -1);
        assert_eq!(canvas.selected().unwrap().key, "a");
        canvas.step(1, 0);
        assert_eq!(canvas.selected().unwrap().key, "b");
        // With nothing below, down goes right, and with nothing above, up
        // goes left.
        canvas.step(0, 1);
        assert_eq!(canvas.selected().unwrap().key, "c");
        canvas.step(0, 1);
        assert_eq!(canvas.selected().unwrap().key, "b");
        canvas.select("a");
        canvas.step(0, -1);
        assert_eq!(canvas.selected().unwrap().key, "m");
        // Tab goes frame to frame.
        canvas.next_frame(false);
        assert_eq!(canvas.selected().unwrap().key, "a");
        canvas.next_frame(true);
        assert_eq!(canvas.selected().unwrap().key, "m");
    }

    #[test]
    fn moves_save_their_places_follow_the_frame_and_undo() {
        let mut canvas = canvas();
        canvas.area.set(Rect::new(0, 0, 200, 60));
        canvas.select("a");
        assert!(canvas.start_move(false));
        let (dx, dy) = canvas.nudge_step(false);
        assert_eq!((dx, dy), (2, 1));
        canvas.nudge(dx, dy);
        canvas.nudge(dx * 5, 0);
        // The frame grows around the window as it moves.
        let shop = canvas.frames.iter().find(|f| f.project == "shop").unwrap();
        assert_eq!(
            shop.cells,
            Cells {
                x: 100,
                y: -3,
                w: 156,
                h: 29
            }
        );
        let moves = canvas.drop_move().unwrap();
        assert_eq!(
            moves,
            vec![Move {
                key: "a".into(),
                x: 102,
                y: 1
            }]
        );
        // Until the worker shows it, the window stays where it was dropped.
        canvas.update(Board::parse(&fixture()).unwrap());
        assert_eq!(
            (canvas.selected().unwrap().x, canvas.selected().unwrap().y),
            (102, 1)
        );
        // A frame moves as one.
        assert!(canvas.start_move(true));
        canvas.nudge(0, -4);
        let frame_moves = canvas.drop_move().unwrap();
        assert_eq!(
            frame_moves,
            vec![
                Move {
                    key: "a".into(),
                    x: 102,
                    y: -3
                },
                Move {
                    key: "b".into(),
                    x: 174,
                    y: -4
                },
            ]
        );
        // Escape puts a move back; nothing to save.
        assert!(canvas.start_move(false));
        canvas.nudge(9, 9);
        canvas.cancel_move();
        assert_eq!(canvas.selected().unwrap().y, -3);
        assert_eq!(canvas.drop_move(), None);
        // Undo returns the frame, then the window; redo replays them.
        assert_eq!(
            canvas.undo().unwrap(),
            vec![
                Move {
                    key: "a".into(),
                    x: 102,
                    y: 1
                },
                Move {
                    key: "b".into(),
                    x: 174,
                    y: 0
                },
            ]
        );
        assert_eq!(
            canvas.undo().unwrap(),
            vec![Move {
                key: "a".into(),
                x: 90,
                y: 0
            }]
        );
        assert_eq!(canvas.undo(), None);
        assert_eq!(
            canvas.redo().unwrap(),
            vec![Move {
                key: "a".into(),
                x: 102,
                y: 1
            }]
        );
        // A refused move shows the worker's place again.
        canvas.failed(&[Move {
            key: "a".into(),
            x: 102,
            y: 1,
        }]);
        assert_eq!(canvas.selected().unwrap().x, 90);
    }

    #[test]
    fn dragging_a_title_moves_its_window_and_empty_space_pans() {
        let mut canvas = canvas();
        let shots = HashMap::new();
        render(&canvas, 260, 60, &shots);
        let area = canvas.area.get();
        let view = canvas.view.get();
        let span = view.screen(area, canvas.windows[0].cells());
        let event = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        let (column, row) = (span.x0 as u16 + 5, span.y0 as u16);
        assert_eq!(
            canvas.mouse(event(MouseEventKind::Down(MouseButton::Left), column, row)),
            None
        );
        assert_eq!(canvas.selected().unwrap().key, "m");
        canvas.mouse(event(
            MouseEventKind::Drag(MouseButton::Left),
            column + 4,
            row + 2,
        ));
        let moves = canvas.mouse(event(
            MouseEventKind::Up(MouseButton::Left),
            column + 4,
            row + 2,
        ));
        assert_eq!(
            moves,
            Some(Gesture::Drop(vec![Move {
                key: "m".into(),
                x: 4,
                y: 2
            }]))
        );
        // A click below every frame drags the board.
        let before = canvas.view.get();
        canvas.mouse(event(MouseEventKind::Down(MouseButton::Left), 10, 50));
        canvas.mouse(event(MouseEventKind::Drag(MouseButton::Left), 20, 52));
        assert_eq!(
            canvas.mouse(event(MouseEventKind::Up(MouseButton::Left), 20, 52)),
            None
        );
        let after = canvas.view.get();
        assert_eq!((after.x, after.y), (before.x - 10.0, before.y - 2.0));
    }

    #[test]
    fn a_right_click_selects_the_window_under_it_and_nothing_else() {
        let mut canvas = canvas();
        let shots = HashMap::new();
        render(&canvas, 260, 60, &shots);
        let (area, view) = (canvas.area.get(), canvas.view.get());
        let span = |canvas: &Canvas, key: &str| {
            let window = canvas.windows.iter().find(|w| w.key == key).unwrap();
            view.screen(area, window.cells())
        };
        let (api, master, shop) = (span(&canvas, "b"), span(&canvas, "m"), span(&canvas, "a"));
        assert_eq!(canvas.selected().unwrap().key, "a");
        // Inside the API window's body, well below its title.
        let (column, row) = (api.x0 as u16 + 10, api.y0 as u16 + 6);
        assert_eq!(canvas.context(column, row), Some(Spot::Window));
        assert_eq!(canvas.selected().unwrap().key, "b");
        assert_eq!(
            canvas.selected_area(),
            Some(Rect::new(
                api.x0 as u16,
                api.y0 as u16,
                api.width() as u16,
                api.height() as u16
            ))
        );
        // The Master's title row counts too.
        assert_eq!(
            canvas.context(master.x0 as u16 + 3, master.y0 as u16),
            Some(Spot::Window)
        );
        assert_eq!(canvas.selected().unwrap().key, "m");
        // A frame's header names its project, for its color, and keeps the
        // selection.
        assert_eq!(
            canvas.context(shop.x0 as u16 + 2, shop.y0 as u16 - 2),
            Some(Spot::Header("shop".into()))
        );
        assert_eq!(canvas.selected().unwrap().key, "m");
        // The empty board below every frame, a frame's side, and the
        // minimap take nothing and keep the selection.
        assert_eq!(canvas.context(10, 50), None);
        assert_eq!(canvas.context(api.x1 as u16 + 1, api.y0 as u16 + 6), None);
        let map = canvas.map.get().unwrap().inner;
        assert_eq!(canvas.context(map.x + 1, map.y + 1), None);
        assert_eq!(canvas.selected().unwrap().key, "m");
        // Nor does a window while a move is under way.
        assert!(canvas.start_move(false));
        assert_eq!(canvas.context(column, row), None);
        assert_eq!(canvas.selected().unwrap().key, "m");
    }

    #[test]
    fn a_projects_color_previews_and_holds_until_the_worker_shows_it() {
        let mut canvas = canvas();
        let shop = |canvas: &Canvas| {
            canvas
                .frames
                .iter()
                .find(|f| f.project == "shop")
                .unwrap()
                .color
        };
        assert_eq!(canvas.color("shop"), Some(6));
        assert_eq!(canvas.color("gone"), None);
        // The picker's choice shows on the frame, and goes with it.
        canvas.preview_color(Some(("shop".into(), 9)));
        assert_eq!(shop(&canvas), 9);
        assert_eq!(canvas.color("home"), Some(0));
        canvas.update(Board::parse(&fixture()).unwrap());
        assert_eq!(shop(&canvas), 9, "a reread keeps the preview");
        canvas.preview_color(None);
        assert_eq!(shop(&canvas), 6);
        // Applied, it holds until the worker's board has it.
        canvas.hold_color("shop", 2);
        assert_eq!(canvas.color("shop"), Some(2));
        canvas.update(Board::parse(&fixture()).unwrap());
        assert_eq!(canvas.color("shop"), Some(2));
        let mut recolored = fixture();
        recolored["frames"][1]["color"] = json!(2);
        canvas.update(Board::parse(&recolored).unwrap());
        assert!(canvas.held.is_empty());
        assert_eq!(canvas.color("shop"), Some(2));
        // Refused, the frame shows the worker's again.
        canvas.update(Board::parse(&fixture()).unwrap());
        canvas.hold_color("shop", 4);
        canvas.color_failed("shop");
        assert_eq!(canvas.color("shop"), Some(6));
        // And it lets go after a while even when the worker never shows it.
        canvas.hold_color("shop", 4);
        canvas.held.get_mut("shop").unwrap().1 = Instant::now() - PENDING;
        canvas.update(Board::parse(&fixture()).unwrap());
        assert_eq!(canvas.color("shop"), Some(6));
    }
}
