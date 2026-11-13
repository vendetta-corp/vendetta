//! The canvas: every live agent as a window on a board, in one frame per
//! project, positions and sizes in terminal cells. The worker lays the board
//! out as a tree, the Master's project on top and each window over those its
//! agent launched, and keeps each project's color and how far the owner
//! dragged windows from that layout, so the chooser and the clients draw the
//! same board; it keeps nothing else of the agents.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const FILE: &str = "canvas.json";
/// The most windows and projects kept, and the largest saved layout.
const LIMIT: usize = 500;
/// The longest project name `recolor` keeps, in bytes.
const MAX_PROJECT: usize = 256;
const MAX_BYTES: u64 = 1024 * 1024;
/// Positions stay within this many cells of the origin.
const SPAN: i32 = 100_000;
pub(crate) const WINDOW_W: i32 = 80;
pub(crate) const WINDOW_H: i32 = 24;
/// The widest row of windows in a frame, in windows, and the room between them.
const COLUMNS: i32 = 3;
const GAP_X: i32 = 4;
const GAP_Y: i32 = 3;
/// A frame's margin around its windows: the sides, its header, its foot.
const SIDE: i32 = 2;
const HEADER: i32 = 3;
const FOOT: i32 = 1;
/// The room between frames side by side, and above the frames under one.
const FRAME_GAP_X: i32 = 16;
const FRAME_GAP_Y: i32 = 10;
/// How wide a row of frames heading the tree grows when no Master heads it.
const ROW_WIDTH: i32 = 800;
/// A note's height, in rows.
const NOTE_H: i32 = 6;
/// The heights a client may draw a window at, in rows.
const MIN_H: i32 = 8;
const MAX_H: i32 = 400;
/// How close two frames may come once the owner's drags bring them closer.
const FRAMES_APART: (i32, i32) = (4, 2);
/// The projects' colors, each the most unlike those before it.
const COLORS: [u32; 12] = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11];

/// How far the owner dragged a window, or a whole project's frame, from
/// where the layout puts it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Offset {
    dx: i32,
    dy: i32,
    /// When it was given or last changed.
    at_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Project {
    color: u32,
    #[serde(flatten)]
    offset: Offset,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    windows: BTreeMap<String, Offset>,
    #[serde(default)]
    projects: BTreeMap<String, Project>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    #[cfg(test)]
    fn window(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            w: WINDOW_W,
            h: WINDOW_H,
        }
    }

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
}

/// The heights a client draws windows at, by key; the rest are `WINDOW_H`.
pub(crate) type Heights = HashMap<String, i32>;

pub(crate) use muxscope_protocol::rpc::canvas::{Move, Size};

/// The heights clients ask for, each kept to `MIN_H`–`MAX_H`.
pub(crate) fn heights(sizes: &[Size]) -> Result<Heights> {
    ensure!(sizes.len() <= LIMIT, "Too many canvas sizes");
    Ok(sizes
        .iter()
        .map(|size| (size.key.clone(), size.h.clamp(MIN_H, MAX_H)))
        .collect())
}

/// The frame around these windows: their bounds with room for the header.
fn frame(windows: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    let bounds = windows.into_iter().reduce(Rect::union)?;
    Some(Rect {
        x: bounds.x - SIDE,
        y: bounds.y - HEADER,
        w: bounds.w + 2 * SIDE,
        h: bounds.h + HEADER + FOOT,
    })
}

/// A live window as the layout sees it.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    pub key: String,
    /// The key it had before its provider named its conversation.
    pub process_key: String,
    pub project: String,
    pub title: String,
    pub parent: Option<String>,
    /// A note for what started windows, not an agent's window.
    pub note: bool,
}

/// Part of the board laid out: its size, and each window's place from its
/// top-left corner.
#[derive(Debug, Default)]
struct Block {
    w: i32,
    h: i32,
    windows: Vec<(String, i32, i32)>,
}

impl Block {
    /// Puts `other` in at `x`, `y`.
    fn take(&mut self, other: Block, x: i32, y: i32) {
        self.windows.extend(
            other
                .windows
                .into_iter()
                .map(|(key, left, top)| (key, x + left, y + top)),
        );
    }
}

/// Blocks side by side `gap_x` apart, in rows at most `most` wide and
/// `gap_y` apart, each row centered when `centered`.
fn rows(blocks: Vec<Block>, most: i32, (gap_x, gap_y): (i32, i32), centered: bool) -> Block {
    let mut lines: Vec<(i32, Vec<Block>)> = Vec::new();
    for block in blocks {
        match lines.last_mut() {
            Some((width, line)) if *width + gap_x + block.w <= most => {
                *width += gap_x + block.w;
                line.push(block);
            }
            _ => lines.push((block.w, vec![block])),
        }
    }
    let w = lines
        .iter()
        .map(|(width, _)| *width)
        .max()
        .unwrap_or_default();
    let mut out = Block {
        w,
        ..Block::default()
    };
    for (index, (width, line)) in lines.into_iter().enumerate() {
        if index > 0 {
            out.h += gap_y;
        }
        let (mut x, y) = (if centered { (w - width) / 2 } else { 0 }, out.h);
        let height = line.iter().map(|block| block.h).max().unwrap_or_default();
        for block in line {
            let next = x + block.w + gap_x;
            out.take(block, x, y);
            x = next;
        }
        out.h += height;
    }
    out
}

/// How wide a row of windows in a frame grows.
const ROW: i32 = COLUMNS * WINDOW_W + (COLUMNS - 1) * GAP_X;

/// A window over the branches of the windows its agent launched in its
/// project, centered over them.
fn branch(
    key: &str,
    children: &HashMap<&str, Vec<&str>>,
    heights: &Heights,
    placed: &mut HashSet<String>,
) -> Block {
    placed.insert(key.to_owned());
    let mut below = Vec::new();
    for child in children.get(key).into_iter().flatten() {
        if !placed.contains(*child) {
            below.push(branch(child, children, heights, placed));
        }
    }
    let below = rows(below, ROW, (GAP_X, GAP_Y), true);
    let (w, h) = (WINDOW_W.max(below.w), height(heights, key));
    let mut block = Block {
        w,
        h,
        windows: vec![(key.to_owned(), (w - WINDOW_W) / 2, 0)],
    };
    if !below.windows.is_empty() {
        block.h += GAP_Y + below.h;
        let x = (w - below.w) / 2;
        block.take(below, x, h + GAP_Y);
    }
    block
}

/// The height a window is drawn at.
fn height(heights: &Heights, key: &str) -> i32 {
    heights.get(key).copied().unwrap_or(WINDOW_H)
}

/// A project's windows, in order: each over those its agent launched there,
/// and these branches side by side, three windows wide to a row.
fn contents(windows: &[&Member], heights: &Heights) -> Block {
    let keys: HashSet<&str> = windows.iter().map(|member| member.key.as_str()).collect();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for member in windows {
        if let Some(parent) = within(member, &keys) {
            children
                .entry(parent)
                .or_default()
                .push(member.key.as_str());
        }
    }
    let mut placed = HashSet::new();
    let mut branches = Vec::new();
    // Those no window of the project launched, then any a loop of launches left out.
    let roots = windows
        .iter()
        .filter(|member| within(member, &keys).is_none());
    for member in roots.chain(windows) {
        if !placed.contains(&member.key) {
            branches.push(branch(&member.key, &children, heights, &mut placed));
        }
    }
    rows(branches, ROW, (GAP_X, GAP_Y), false)
}

/// The window of these that launched this one, if any.
fn within<'a>(member: &'a Member, keys: &HashSet<&str>) -> Option<&'a str> {
    member
        .parent
        .as_deref()
        .filter(|parent| keys.contains(parent) && *parent != member.key)
}

/// A project's frame over the frames of the projects under it, which sit
/// side by side and centered under it.
fn subtree<'a>(
    project: &'a str,
    children: &HashMap<&'a str, Vec<&'a str>>,
    contents: &mut HashMap<&'a str, Block>,
) -> Block {
    let inner = contents.remove(project).unwrap_or_default();
    let (width, height) = (inner.w + 2 * SIDE, inner.h + HEADER + FOOT);
    let mut below = Vec::new();
    for child in children.get(project).into_iter().flatten() {
        below.push(subtree(child, children, contents));
    }
    let below = rows(below, i32::MAX, (FRAME_GAP_X, FRAME_GAP_Y), true);
    let w = width.max(below.w);
    let mut block = Block {
        w,
        h: height,
        ..Block::default()
    };
    block.take(inner, (w - width) / 2 + SIDE, HEADER);
    if !below.windows.is_empty() {
        block.h += FRAME_GAP_Y + below.h;
        let x = (w - below.w) / 2;
        block.take(below, x, height + FRAME_GAP_Y);
    }
    block
}

/// The board laid out as a tree.
#[derive(Debug, Default)]
struct Tree {
    /// Each live window's place.
    places: HashMap<String, (i32, i32)>,
    /// The project of the frame above each project's.
    parents: HashMap<String, String>,
    /// The projects, the Master's first, then by name.
    order: Vec<String>,
    /// The heights windows are drawn at.
    heights: Heights,
}

impl Tree {
    /// A window's rectangle at this place.
    fn rect(&self, key: &str, (x, y): (i32, i32)) -> Rect {
        Rect {
            x,
            y,
            w: WINDOW_W,
            h: height(&self.heights, key),
        }
    }
}

/// The Master's project on top, if it has a window, and each other project
/// under the project of the live agent that launched one of its windows from
/// elsewhere (its first such by title), or else under the Master's.
fn tree(members: &[Member], master: &str, heights: &Heights) -> Tree {
    let mut heights = heights.clone();
    for member in members.iter().filter(|member| member.note) {
        heights.insert(member.key.clone(), NOTE_H);
    }
    let heights = &heights;
    let mut projects: BTreeMap<(bool, String, &str), Vec<&Member>> = BTreeMap::new();
    for member in members {
        projects
            .entry((
                member.project != master || master.is_empty(),
                member.project.to_lowercase(),
                member.project.as_str(),
            ))
            .or_default()
            .push(member);
    }
    let mut projects: Vec<(&str, Vec<&Member>)> = projects
        .into_iter()
        .map(|((_, _, project), mut windows)| {
            windows.sort_by_cached_key(|member| (member.title.to_lowercase(), member.key.clone()));
            (project, windows)
        })
        .collect();
    let project_of: HashMap<&str, &str> = members
        .iter()
        .map(|member| (member.key.as_str(), member.project.as_str()))
        .collect();
    let head = projects
        .first()
        .map(|(project, _)| *project)
        .filter(|project| !master.is_empty() && *project == master);
    let mut parents: HashMap<&str, &str> = HashMap::new();
    for (project, windows) in &projects {
        if Some(*project) == head {
            continue;
        }
        let launchers = windows
            .iter()
            .filter_map(|member| project_of.get(member.parent.as_deref()?).copied())
            .filter(|launcher| launcher != project);
        let mut above = None;
        for launcher in launchers {
            // Never under a project that is itself under this one.
            let mut at = Some(launcher);
            while let Some(current) = at
                && current != *project
            {
                at = parents.get(current).copied();
            }
            if at.is_none() {
                above = Some(launcher);
                break;
            }
        }
        if let Some(above) = above.or(head) {
            parents.insert(*project, above);
        }
    }
    let names: Vec<&str> = projects.iter().map(|(project, _)| *project).collect();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for project in &names {
        if let Some(above) = parents.get(project) {
            children.entry(*above).or_default().push(*project);
        }
    }
    let mut blocks: HashMap<&str, Block> = projects
        .drain(..)
        .map(|(project, windows)| (project, contents(&windows, heights)))
        .collect();
    let heads: Vec<Block> = names
        .iter()
        .filter(|project| !parents.contains_key(*project))
        .map(|project| subtree(project, &children, &mut blocks))
        .collect();
    let board = rows(heads, ROW_WIDTH, (FRAME_GAP_X, FRAME_GAP_Y), false);
    Tree {
        places: board
            .windows
            .into_iter()
            .map(|(key, x, y)| (key, (x, y)))
            .collect(),
        parents: parents
            .into_iter()
            .map(|(project, above)| (project.to_owned(), above.to_owned()))
            .collect(),
        order: names.into_iter().map(str::to_owned).collect(),
        heights: heights.clone(),
    }
}

/// Where each live window shows, and how far keeping clear moved it.
#[derive(Debug, Default)]
struct Shown {
    places: HashMap<String, (i32, i32)>,
    /// How far a window moved to clear the windows of its project placed
    /// before it.
    windows: HashMap<String, (i32, i32)>,
    /// How far a frame moved, with all its windows, to clear the frames
    /// placed before it.
    frames: HashMap<String, (i32, i32)>,
}

/// Where each live window shows: its place in the tree, moved by its
/// project's offset and its own, then kept clear of the others. Within a
/// project, a window that comes too close to one placed before it moves the
/// least it can to clear it, those the owner dragged last moving last; then
/// a frame too close to another moves whole the same way.
fn shown(saved: &Saved, members: &[Member], tree: &Tree) -> Shown {
    let project_offset = |project: &str| {
        saved
            .projects
            .get(project)
            .map(|project| project.offset)
            .unwrap_or_default()
    };
    let own = |key: &str| saved.windows.get(key).copied().unwrap_or_default();
    let dragged = |offset: Offset| {
        if (offset.dx, offset.dy) == (0, 0) {
            0
        } else {
            offset.at_ms
        }
    };
    let mut places: HashMap<String, (i32, i32)> = members
        .iter()
        .filter_map(|member| {
            let (x, y) = *tree.places.get(&member.key)?;
            let (project, own) = (project_offset(&member.project), own(&member.key));
            Some((
                member.key.clone(),
                (x + project.dx + own.dx, y + project.dy + own.dy),
            ))
        })
        .collect();
    let mut shown = Shown::default();
    let mut frames = Vec::new();
    for (index, project) in tree.order.iter().enumerate() {
        let mut windows: Vec<&Member> = members
            .iter()
            .filter(|member| &member.project == project && places.contains_key(&member.key))
            .collect();
        windows.sort_by_cached_key(|member| {
            let (x, y) = tree.places[&member.key];
            (dragged(own(&member.key)), y, x, member.key.clone())
        });
        let mut taken = Vec::new();
        for member in &windows {
            let rect = tree.rect(&member.key, places[&member.key]);
            let (x, y) = clearing(rect, &taken, (GAP_X, GAP_Y));
            if (x, y) != (rect.x, rect.y) {
                shown
                    .windows
                    .insert(member.key.clone(), (x - rect.x, y - rect.y));
                places.insert(member.key.clone(), (x, y));
            }
            taken.push(Rect { x, y, ..rect });
        }
        let latest = windows
            .iter()
            .map(|member| dragged(own(&member.key)))
            .chain([dragged(project_offset(project))])
            .max()
            .unwrap_or_default();
        if let Some(rect) = frame(taken) {
            frames.push((latest, index, project, rect));
        }
    }
    frames.sort_by_key(|(latest, index, _, _)| (*latest, *index));
    let mut taken = Vec::new();
    for (_, _, project, rect) in frames {
        let (x, y) = clearing(rect, &taken, FRAMES_APART);
        let shift = (x - rect.x, y - rect.y);
        if shift != (0, 0) {
            shown.frames.insert(project.clone(), shift);
            for member in members.iter().filter(|member| &member.project == project) {
                if let Some(place) = places.get_mut(&member.key) {
                    *place = (place.0 + shift.0, place.1 + shift.1);
                }
            }
        }
        taken.push(Rect { x, y, ..rect });
    }
    shown.places = places;
    shown
}

/// Where `rect` goes to keep `gap` from each of `taken`: where it is, or
/// else the nearest place beside one of them that is clear of all, or else
/// below them all.
fn clearing(rect: Rect, taken: &[Rect], (gap_x, gap_y): (i32, i32)) -> (i32, i32) {
    let near = |a: Rect, b: Rect| {
        a.x < b.right() + gap_x
            && b.x < a.right() + gap_x
            && a.y < b.bottom() + gap_y
            && b.y < a.bottom() + gap_y
    };
    let free = |(x, y): (i32, i32)| {
        taken
            .iter()
            .all(|other| !near(Rect { x, y, ..rect }, *other))
    };
    if free((rect.x, rect.y)) {
        return (rect.x, rect.y);
    }
    let mut beside: Vec<(i32, i32)> = taken
        .iter()
        .flat_map(|other| {
            [
                (rect.x, other.bottom() + gap_y),
                (other.right() + gap_x, rect.y),
                (other.x - gap_x - rect.w, rect.y),
                (rect.x, other.y - gap_y - rect.h),
            ]
        })
        .collect();
    // The nearest; at the same distance, below, then right, left, above.
    beside.sort_by_key(|(x, y)| (x - rect.x).abs() + (y - rect.y).abs());
    beside
        .into_iter()
        .find(|place| free(*place))
        .unwrap_or_else(|| {
            let bottom = taken.iter().map(|other| other.bottom()).max();
            (rect.x, bottom.map_or(rect.y, |bottom| bottom + gap_y))
        })
}

/// A window keeps its offset once its provider names its conversation.
fn rename(saved: &mut Saved, members: &[Member]) -> bool {
    let mut changed = false;
    for member in members {
        if member.process_key != member.key
            && !saved.windows.contains_key(&member.key)
            && let Some(offset) = saved.windows.remove(&member.process_key)
        {
            saved.windows.insert(member.key.clone(), offset);
            changed = true;
        }
    }
    changed
}

/// Gives each live project without one a color, kept from then on: the
/// first that no other live project has, or else the least used.
fn color(saved: &mut Saved, projects: &[String], now_ms: i64) -> bool {
    let mut changed = false;
    for project in projects {
        if saved.projects.contains_key(project) {
            continue;
        }
        let used: Vec<u32> = projects
            .iter()
            .filter_map(|other| saved.projects.get(other))
            .map(|other| other.color)
            .collect();
        let color = COLORS
            .into_iter()
            .min_by_key(|color| used.iter().filter(|used| *used == color).count())
            .unwrap_or_default();
        saved.projects.insert(
            project.clone(),
            Project {
                color,
                offset: Offset {
                    at_ms: now_ms,
                    ..Offset::default()
                },
            },
        );
        changed = true;
    }
    changed
}

/// Keeps at most `LIMIT` entries: those not on the canvas go first, the
/// oldest first.
fn keep<T>(
    entries: &mut BTreeMap<String, T>,
    live: impl Fn(&str) -> bool,
    at_ms: impl Fn(&T) -> i64,
) -> bool {
    let excess = entries.len().saturating_sub(LIMIT);
    if excess == 0 {
        return false;
    }
    let mut gone: Vec<(i64, String)> = entries
        .iter()
        .filter(|(key, _)| !live(key))
        .map(|(key, entry)| (at_ms(entry), key.clone()))
        .collect();
    gone.sort();
    for (_, key) in gone.into_iter().take(excess) {
        entries.remove(&key);
    }
    true
}

fn prune(saved: &mut Saved, members: &[Member]) -> bool {
    let windows = keep(
        &mut saved.windows,
        |key| members.iter().any(|member| member.key == key),
        |offset| offset.at_ms,
    );
    let projects = keep(
        &mut saved.projects,
        |project| members.iter().any(|member| member.project == project),
        |project| project.offset.at_ms,
    );
    windows || projects
}

/// The canvas of these live agents, as `overview` describes them with their
/// `key` and `parent`: each window with its place and size, and each
/// project's frame with its most urgent state, its color, and the project
/// above it.
/// The board's own name for a project another person shares: apart from a
/// same-named project of the owner's, and from anyone else's. A NUL is in no
/// project name; [`build`] shows it as the project and its person again.
pub(crate) fn shared_project(person: &str, project: &str) -> String {
    format!("{project}\0{person}")
}

fn split_shared(project: &str) -> (&str, Option<&str>) {
    match project.split_once('\0') {
        Some((name, person)) => (name, Some(person)),
        None => (project, None),
    }
}

pub(crate) fn build(
    mut agents: Vec<Value>,
    mut notes: Vec<Value>,
    members: &[Member],
    master: &str,
    heights: &Heights,
    now_ms: i64,
) -> Result<Value> {
    let tree = tree(members, master, heights);
    let saved = update(|saved| {
        let renamed = rename(saved, members);
        let colored = color(saved, &tree.order, now_ms);
        let pruned = prune(saved, members);
        renamed || colored || pruned
    })?;
    let places = shown(&saved, members, &tree).places;
    let mut frames: HashMap<String, (Vec<Rect>, u8)> = HashMap::new();
    // Who shares each shared project, by their display name.
    let mut shared_by: HashMap<String, String> = HashMap::new();
    for agent in &mut agents {
        let key = agent["key"].as_str().unwrap_or_default();
        let place = places.get(key).copied().context("Unplaced canvas window")?;
        let rect = tree.rect(key, place);
        agent["x"] = json!(rect.x);
        agent["y"] = json!(rect.y);
        agent["w"] = json!(rect.w);
        agent["h"] = json!(rect.h);
        let urgency = match agent["state"].as_str().unwrap_or_default() {
            "question" | "approval" => 3,
            "running" | "starting" => 2,
            "idle" => 1,
            _ => 0,
        };
        let project = agent["project"].as_str().unwrap_or_default().to_owned();
        if let Some(by) = agent["shared"]["by"].as_str() {
            shared_by.insert(project.clone(), by.to_owned());
        }
        let (name, person) = split_shared(&project);
        if person.is_some() {
            agent["project"] = json!(name);
        }
        let entry = frames.entry(project).or_default();
        entry.0.push(rect);
        entry.1 = entry.1.max(urgency);
    }
    for note in &mut notes {
        let key = note["key"].as_str().unwrap_or_default();
        let place = places.get(key).copied().context("Unplaced canvas note")?;
        let rect = tree.rect(key, place);
        note["x"] = json!(rect.x);
        note["y"] = json!(rect.y);
        note["w"] = json!(rect.w);
        note["h"] = json!(rect.h);
        frames
            .entry(note["project"].as_str().unwrap_or_default().to_owned())
            .or_default()
            .0
            .push(rect);
    }
    let frames: Vec<Value> = tree
        .order
        .iter()
        .filter_map(|project| {
            let (windows, urgency) = frames.remove(project)?;
            let rect = frame(windows)?;
            let state = ["unknown", "ready", "running", "attention"][usize::from(urgency)];
            let color = saved.projects.get(project).map_or(0, |saved| saved.color);
            let (name, person) = split_shared(project);
            let mut value = json!({"project": name, "state": state, "color": color,
                "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h});
            if let Some(person) = person {
                value["person"] = json!(person);
                value["shared_by"] = json!(shared_by.get(project).map_or(person, String::as_str));
            }
            // A shared project's frame is never another's parent.
            if let Some(parent) = tree.parents.get(project)
                && let (parent, None) = split_shared(parent)
            {
                value["parent"] = json!(parent);
            }
            Some(value)
        })
        .collect();
    let colors = color_list(&saved);
    Ok(
        json!({"as_of_ms": now_ms, "windows": agents, "frames": frames, "notes": notes,
        "colors": colors}),
    )
}

/// Keeps where the owner dropped live windows as offsets from the layout:
/// a project's, when every one of its windows moved by the same amount,
/// otherwise each window's own. Others are ignored.
fn apply(saved: &mut Saved, moves: &[Move], members: &[Member], tree: &Tree, now_ms: i64) -> bool {
    let mut changed = rename(saved, members);
    changed |= color(saved, &tree.order, now_ms);
    let shown = shown(saved, members, tree);
    let deltas: HashMap<&str, (i32, i32)> = moves
        .iter()
        .filter_map(|moved| {
            let (x, y) = shown.places.get(&moved.key)?;
            Some((moved.key.as_str(), (moved.x - x, moved.y - y)))
        })
        .filter(|(_, delta)| *delta != (0, 0))
        .collect();
    if deltas.is_empty() {
        return changed;
    }
    // Their offsets take in how far keeping clear moved them, so a drop
    // lands where it was dropped.
    for (key, (dx, dy)) in &shown.windows {
        let offset = saved.windows.entry(key.clone()).or_default();
        offset.dx += dx;
        offset.dy += dy;
    }
    for (project, (dx, dy)) in &shown.frames {
        if let Some(entry) = saved.projects.get_mut(project) {
            entry.offset.dx += dx;
            entry.offset.dy += dy;
        }
    }
    for project in &tree.order {
        let windows: Vec<&Member> = members
            .iter()
            .filter(|member| &member.project == project)
            .collect();
        let moved: Vec<(&str, (i32, i32))> = windows
            .iter()
            .filter_map(|member| Some((member.key.as_str(), *deltas.get(member.key.as_str())?)))
            .collect();
        let Some((_, first)) = moved.first().copied() else {
            continue;
        };
        if moved.len() == windows.len()
            && moved.iter().all(|(_, delta)| *delta == first)
            && let Some(entry) = saved.projects.get_mut(project)
        {
            entry.offset.dx += first.0;
            entry.offset.dy += first.1;
            entry.offset.at_ms = now_ms;
        } else {
            for (key, (dx, dy)) in moved {
                let offset = saved.windows.entry(key.to_owned()).or_default();
                offset.dx += dx;
                offset.dy += dy;
                offset.at_ms = now_ms;
            }
        }
        changed = true;
    }
    changed
}

/// Saves where the owner dropped live windows; others are ignored.
pub(crate) fn r#move(
    moves: &[Move],
    members: &[Member],
    master: &str,
    heights: &Heights,
    now_ms: i64,
) -> Result<()> {
    ensure!(moves.len() <= LIMIT, "Too many windows moved at once");
    for moved in moves {
        ensure!(
            moved.x.abs() <= SPAN && moved.y.abs() <= SPAN,
            "A canvas window must stay within {SPAN} cells of the origin"
        );
    }
    let tree = tree(members, master, heights);
    update(|saved| apply(saved, moves, members, &tree, now_ms))?;
    Ok(())
}

/// Drops the live windows' and projects' offsets, so the board is its tree again.
fn clear(saved: &mut Saved, members: &[Member], now_ms: i64) {
    rename(saved, members);
    for member in members {
        saved.windows.remove(&member.key);
        if let Some(project) = saved.projects.get_mut(&member.project) {
            project.offset = Offset {
                at_ms: now_ms,
                ..Offset::default()
            };
        }
    }
}

/// Lays every live window out again; offsets of others stay.
pub(crate) fn tidy(members: &[Member], now_ms: i64) -> Result<()> {
    update(|saved| {
        clear(saved, members, now_ms);
        true
    })?;
    Ok(())
}

/// Gives any project another of the colors, kept from then on, whether or
/// not it is on the canvas; at most `LIMIT` are kept, those not on it, the
/// oldest, dropped first.
pub(crate) fn recolor(project: &str, color: u32, members: &[Member], now_ms: i64) -> Result<()> {
    ensure!(
        COLORS.contains(&color),
        "A project color is 0 to {}",
        COLORS.len() - 1
    );
    let (name, _) = split_shared(project);
    ensure!(
        !name.is_empty() && name.len() <= MAX_PROJECT && !name.chars().any(char::is_control),
        "Invalid project name"
    );
    update(|saved| {
        let colored = set_color(saved, project, color, now_ms);
        colored | prune(saved, members)
    })?;
    Ok(())
}

fn set_color(saved: &mut Saved, project: &str, color: u32, now_ms: i64) -> bool {
    match saved.projects.get_mut(project) {
        Some(entry) if entry.color == color => false,
        Some(entry) => {
            entry.color = color;
            true
        }
        None => {
            saved.projects.insert(
                project.to_owned(),
                Project {
                    color,
                    offset: Offset {
                        at_ms: now_ms,
                        ..Offset::default()
                    },
                },
            );
            true
        }
    }
}

/// Every kept project colour, after giving each of `projects` without one
/// its own, as the overview sends them.
pub(crate) fn colors(projects: &[String], now_ms: i64) -> Result<Vec<Value>> {
    let saved = update(|saved| color(saved, projects, now_ms))?;
    Ok(color_list(&saved))
}

fn color_list(saved: &Saved) -> Vec<Value> {
    saved
        .projects
        .iter()
        .map(|(project, saved)| {
            let (name, person) = split_shared(project);
            let mut value = json!({"project": name, "color": saved.color});
            if let Some(person) = person {
                value["person"] = json!(person);
            }
            value
        })
        .collect()
}

/// Reads the saved offsets and colors under their lock, lets `change` edit
/// them, and saves them when `change` says they changed.
fn update(change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    update_in(&muxscope_protocol::state_directory(), change)
}

fn update_in(dir: &Path, change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, "canvas.lock", true)?;
    lock.lock()?;
    let mut saved = read(dir)?;
    if change(&mut saved) {
        write(dir, &saved)?;
    }
    Ok(saved)
}

fn read(dir: &Path) -> Result<Saved> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Saved::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "The saved canvas exceeds its size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved canvas")
}

fn write(dir: &Path, saved: &Saved) -> Result<()> {
    let raw = serde_json::to_vec(saved)?;
    let temporary = dir.join(format!(
        "{}.canvas.tmp",
        muxscope_protocol::process::uuid()?
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(FILE))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests;
