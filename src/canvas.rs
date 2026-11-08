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

/// A window's height in rows, as a client draws it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Size {
    pub key: String,
    pub h: i32,
}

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
    Ok(json!({"as_of_ms": now_ms, "windows": agents, "frames": frames, "notes": notes}))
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

/// Gives a live project another of the colors, kept from then on; a
/// project not on the canvas is ignored.
pub(crate) fn recolor(project: &str, color: u32, members: &[Member], now_ms: i64) -> Result<()> {
    ensure!(
        COLORS.contains(&color),
        "A project color is 0 to {}",
        COLORS.len() - 1
    );
    if !members.iter().any(|member| member.project == project) {
        return Ok(());
    }
    update(|saved| set_color(saved, project, color, now_ms))?;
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Move {
    pub key: String,
    pub x: i32,
    pub y: i32,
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
mod tests {
    use super::*;

    #[test]
    fn a_shared_project_is_named_apart() {
        let shared = shared_project("georgi", "groceries");
        assert_ne!(shared, "groceries");
        assert_eq!(split_shared(&shared), ("groceries", Some("georgi")));
        assert_eq!(split_shared("groceries"), ("groceries", None));
    }

    fn member(key: &str, project: &str) -> Member {
        Member {
            key: key.into(),
            process_key: format!("process-{key}"),
            project: project.into(),
            title: key.into(),
            parent: None,
            note: false,
        }
    }

    fn launched(key: &str, project: &str, by: &str) -> Member {
        Member {
            parent: Some(by.into()),
            ..member(key, project)
        }
    }

    fn rect(places: &HashMap<String, (i32, i32)>, key: &str) -> Rect {
        let (x, y) = places[key];
        Rect::window(x, y)
    }

    fn frame_of(places: &HashMap<String, (i32, i32)>, members: &[Member], project: &str) -> Rect {
        frame(
            members
                .iter()
                .filter(|member| member.project == project)
                .map(|member| rect(places, &member.key)),
        )
        .unwrap()
    }

    fn overlaps(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    fn assert_apart(places: &HashMap<String, (i32, i32)>, members: &[Member]) {
        let mut projects: Vec<&str> = members
            .iter()
            .map(|member| member.project.as_str())
            .collect();
        projects.sort_unstable();
        projects.dedup();
        let frames: Vec<Rect> = projects
            .iter()
            .map(|project| frame_of(places, members, project))
            .collect();
        for (index, first) in frames.iter().enumerate() {
            for second in &frames[index + 1..] {
                assert!(!overlaps(*first, *second), "{first:?} overlaps {second:?}");
            }
        }
        for (index, first) in members.iter().enumerate() {
            for second in &members[index + 1..] {
                assert!(
                    !overlaps(rect(places, &first.key), rect(places, &second.key)),
                    "{} overlaps {}",
                    first.key,
                    second.key
                );
            }
        }
    }

    #[test]
    fn a_lone_window_sits_in_its_frame_at_the_origin() {
        let members = [member("a1", "alpha")];
        let tree = tree(&members, "", &Heights::new());
        assert_eq!(tree.places["a1"], (SIDE, HEADER));
        assert_eq!(
            frame_of(&tree.places, &members, "alpha"),
            Rect {
                x: 0,
                y: 0,
                w: WINDOW_W + 2 * SIDE,
                h: WINDOW_H + HEADER + FOOT
            }
        );
        assert!(tree.parents.is_empty());
    }

    #[test]
    fn the_master_heads_the_tree_with_the_projects_side_by_side_under_it() {
        let members = vec![
            member("b1", "beta"),
            member("m", "master"),
            member("a1", "alpha"),
            member("a2", "alpha"),
        ];
        let tree = tree(&members, "master", &Heights::new());
        assert_eq!(tree.order, ["master", "alpha", "beta"]);
        assert_eq!(tree.parents["alpha"], "master");
        assert_eq!(tree.parents["beta"], "master");
        assert!(!tree.parents.contains_key("master"));
        let (master, alpha, beta) = (
            frame_of(&tree.places, &members, "master"),
            frame_of(&tree.places, &members, "alpha"),
            frame_of(&tree.places, &members, "beta"),
        );
        assert_eq!(alpha.y, master.bottom() + FRAME_GAP_Y);
        assert_eq!(beta.y, alpha.y);
        assert_eq!(beta.x, alpha.right() + FRAME_GAP_X);
        // Centered over the frames under it.
        let middle = |rect: Rect| rect.x + rect.w / 2;
        assert!((middle(master) - (alpha.x + beta.right()) / 2).abs() <= 1);
        assert_eq!(alpha.x.min(master.x), 0);
        assert_apart(&tree.places, &members);
    }

    #[test]
    fn a_project_sits_under_the_one_whose_agent_launched_it() {
        let members = vec![
            member("m", "master"),
            launched("lead", "work", "m"),
            launched("helper", "tools", "lead"),
            member("other", "apps"),
        ];
        let tree = tree(&members, "master", &Heights::new());
        assert_eq!(tree.parents["work"], "master");
        assert_eq!(tree.parents["tools"], "work");
        assert_eq!(tree.parents["apps"], "master");
        let (work, tools) = (
            frame_of(&tree.places, &members, "work"),
            frame_of(&tree.places, &members, "tools"),
        );
        assert_eq!(tools.y, work.bottom() + FRAME_GAP_Y);
        assert_apart(&tree.places, &members);
    }

    #[test]
    fn projects_that_launched_each_other_still_hang_from_the_master() {
        let members = vec![
            member("m", "master"),
            launched("a", "alpha", "b"),
            launched("b", "beta", "a"),
        ];
        let tree = tree(&members, "master", &Heights::new());
        assert_eq!(tree.parents["alpha"], "beta");
        assert_eq!(tree.parents["beta"], "master");
        assert_eq!(tree.places.len(), 3);
        assert_apart(&tree.places, &members);
    }

    #[test]
    fn a_window_sits_over_those_its_agent_launched_and_rows_wrap_at_three() {
        let mut members = vec![member("lead", "work")];
        for key in ["c1", "c2"] {
            members.push(launched(key, "work", "lead"));
        }
        members.push(launched("grandchild", "work", "c1"));
        for key in ["r1", "r2", "r3"] {
            members.push(member(key, "work"));
        }
        let tree = tree(&members, "", &Heights::new());
        let places = &tree.places;
        let (lead, c1, c2, grandchild) = (
            rect(places, "lead"),
            rect(places, "c1"),
            rect(places, "c2"),
            rect(places, "grandchild"),
        );
        assert_eq!(c1.y, lead.bottom() + GAP_Y);
        assert_eq!((c2.y, c2.x), (c1.y, c1.right() + GAP_X));
        assert_eq!(grandchild.y, c1.bottom() + GAP_Y);
        assert_eq!(grandchild.x, c1.x);
        // Centered over what it launched.
        assert_eq!(lead.x + WINDOW_W / 2, (c1.x + c2.right()) / 2);
        // The lead's branch is two windows wide: one more root fits beside
        // it, and the rest wrap below.
        let (r1, r2, r3) = (rect(places, "r1"), rect(places, "r2"), rect(places, "r3"));
        assert_eq!((r1.y, r1.x), (lead.y, c2.right() + GAP_X));
        assert_eq!(r2.y, grandchild.bottom() + GAP_Y);
        assert_eq!((r3.y, r3.x), (r2.y, r2.right() + GAP_X));
        assert_apart(places, &members);
    }

    #[test]
    fn a_loop_of_launches_loses_no_window() {
        let members = vec![
            launched("a", "work", "b"),
            launched("b", "work", "a"),
            launched("c", "work", "c"),
        ];
        let tree = tree(&members, "", &Heights::new());
        assert_eq!(tree.places.len(), 3);
        assert_apart(&tree.places, &members);
    }

    #[test]
    fn projects_keep_distinct_colors_and_reuse_the_least_used() {
        let mut saved = Saved::default();
        let names: Vec<String> = (0..14).map(|index| format!("p{index:02}")).collect();
        assert!(color(&mut saved, &names[..3], 1));
        let colors = |saved: &Saved, names: &[String]| -> Vec<u32> {
            names
                .iter()
                .map(|name| saved.projects[name].color)
                .collect()
        };
        assert_eq!(colors(&saved, &names[..3]), [0, 6, 3]);
        assert!(!color(&mut saved, &names[..3], 2), "colors stay");
        // A project that comes back keeps its color; a new one takes the next free.
        assert!(color(&mut saved, &[names[1].clone(), names[3].clone()], 3));
        assert_eq!(saved.projects[&names[1]].color, 6);
        assert_eq!(saved.projects[&names[3]].color, 0);
        let mut saved = Saved::default();
        color(&mut saved, &names, 4);
        let all = colors(&saved, &names);
        assert_eq!(&all[..12], COLORS);
        assert_eq!(&all[12..], [0, 6]);
    }

    #[test]
    fn a_frame_moved_whole_takes_its_later_windows_along_and_tidy_clears_it() {
        let mut members = vec![
            member("m", "master"),
            member("a1", "alpha"),
            member("a2", "alpha"),
        ];
        let mut saved = Saved::default();
        let tree0 = tree(&members, "master", &Heights::new());
        let before = shown(&saved, &members, &tree0).places;
        let moves: Vec<Move> = ["a1", "a2"]
            .iter()
            .map(|key| Move {
                key: (*key).into(),
                x: before[*key].0 + 30,
                y: before[*key].1 - 5,
            })
            .collect();
        assert!(apply(&mut saved, &moves, &members, &tree0, 7));
        assert!(saved.windows.is_empty());
        assert_eq!(
            (
                saved.projects["alpha"].offset.dx,
                saved.projects["alpha"].offset.dy
            ),
            (30, -5)
        );
        let after = shown(&saved, &members, &tree0).places;
        assert_eq!(after["a1"], (before["a1"].0 + 30, before["a1"].1 - 5));
        assert_eq!(after["m"], before["m"]);
        // A window that joins later shares the frame's offset.
        members.push(member("a3", "alpha"));
        let tree1 = tree(&members, "master", &Heights::new());
        let joined = shown(&saved, &members, &tree1).places;
        assert_eq!(
            joined["a3"],
            (tree1.places["a3"].0 + 30, tree1.places["a3"].1 - 5)
        );
        clear(&mut saved, &members, 8);
        assert_eq!(
            shown(&saved, &members, &tree1).places["a3"],
            tree1.places["a3"]
        );
    }

    #[test]
    fn a_window_moved_alone_lands_where_it_was_dropped() {
        let members = vec![member("a1", "alpha"), member("a2", "alpha")];
        let mut saved = Saved::default();
        let tree = tree(&members, "", &Heights::new());
        let drop = Move {
            key: "a2".into(),
            x: 500,
            y: 90,
        };
        assert!(apply(
            &mut saved,
            &[
                drop,
                Move {
                    key: "gone".into(),
                    x: 1,
                    y: 1
                }
            ],
            &members,
            &tree,
            3
        ));
        let places = shown(&saved, &members, &tree).places;
        assert_eq!(places["a2"], (500, 90));
        assert_eq!(places["a1"], tree.places["a1"]);
        assert!(!saved.windows.contains_key("gone"));
        assert!(!saved.windows.contains_key("a1"));
        // Dropping it where it already is changes nothing.
        let still = Move {
            key: "a2".into(),
            x: 500,
            y: 90,
        };
        let colored = saved.clone();
        assert!(!apply(&mut saved, &[still], &members, &tree, 4));
        assert_eq!(saved, colored);
    }

    #[test]
    fn a_window_keeps_its_offset_once_its_conversation_is_named() {
        let mut saved = Saved::default();
        saved.windows.insert(
            "process-a1".into(),
            Offset {
                dx: 40,
                dy: 9,
                at_ms: 1,
            },
        );
        let members = vec![member("a1", "alpha")];
        assert!(rename(&mut saved, &members));
        assert_eq!(
            saved.windows["a1"],
            Offset {
                dx: 40,
                dy: 9,
                at_ms: 1
            }
        );
        assert!(!saved.windows.contains_key("process-a1"));
    }

    #[test]
    fn the_saved_state_keeps_the_newest_entries_and_those_on_the_canvas() {
        let mut saved = Saved::default();
        for index in 0..LIMIT + 3 {
            let at_ms = index as i64;
            saved.windows.insert(
                format!("k{index}"),
                Offset {
                    dx: 0,
                    dy: 0,
                    at_ms,
                },
            );
            saved.projects.insert(
                format!("p{index}"),
                Project {
                    color: 0,
                    offset: Offset {
                        at_ms,
                        ..Offset::default()
                    },
                },
            );
        }
        let members = vec![member("k0", "p0")];
        assert!(prune(&mut saved, &members));
        assert_eq!((saved.windows.len(), saved.projects.len()), (LIMIT, LIMIT));
        assert!(saved.windows.contains_key("k0") && saved.projects.contains_key("p0"));
        assert!(!saved.windows.contains_key("k1") && !saved.windows.contains_key("k3"));
        assert!(!saved.projects.contains_key("p3") && saved.projects.contains_key("p4"));
    }

    #[test]
    fn the_saved_state_is_private_and_survives_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        update_in(&state, |saved| {
            saved.windows.insert(
                "a".into(),
                Offset {
                    dx: 1,
                    dy: 2,
                    at_ms: 3,
                },
            );
            saved.projects.insert(
                "p".into(),
                Project {
                    color: 9,
                    offset: Offset {
                        dx: 4,
                        dy: 5,
                        at_ms: 6,
                    },
                },
            );
            true
        })
        .unwrap();
        let saved = update_in(&state, |_| false).unwrap();
        assert_eq!(
            saved.windows["a"],
            Offset {
                dx: 1,
                dy: 2,
                at_ms: 3
            }
        );
        assert_eq!(
            saved.projects["p"],
            Project {
                color: 9,
                offset: Offset {
                    dx: 4,
                    dy: 5,
                    at_ms: 6
                }
            }
        );
        let raw: Value = serde_json::from_slice(&fs::read(state.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            raw["projects"]["p"],
            json!({"color": 9, "dx": 4, "dy": 5, "at_ms": 6})
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(state.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    fn sized(key: &str, h: i32) -> Heights {
        Heights::from([(key.to_owned(), h)])
    }

    #[test]
    fn heights_are_kept_to_their_bounds() {
        let sizes = [
            Size {
                key: "a".into(),
                h: 2,
            },
            Size {
                key: "b".into(),
                h: 9000,
            },
            Size {
                key: "c".into(),
                h: 30,
            },
        ];
        let heights = heights(&sizes).unwrap();
        assert_eq!(
            (heights["a"], heights["b"], heights["c"]),
            (MIN_H, MAX_H, 30)
        );
        let many: Vec<Size> = (0..=LIMIT)
            .map(|index| Size {
                key: format!("k{index}"),
                h: 24,
            })
            .collect();
        assert!(super::heights(&many).is_err());
    }

    #[test]
    fn a_taller_window_makes_room_below_it() {
        let members = vec![
            member("m", "master"),
            launched("lead", "work", "m"),
            launched("child", "work", "lead"),
            member("other", "apps"),
        ];
        let tree = tree(&members, "master", &sized("lead", 60));
        let (lead, child) = (
            tree.rect("lead", tree.places["lead"]),
            tree.rect("child", tree.places["child"]),
        );
        assert_eq!(lead.h, 60);
        assert_eq!(child.y, lead.bottom() + GAP_Y);
        let shown = shown(&Saved::default(), &members, &tree);
        assert!(
            shown.windows.is_empty() && shown.frames.is_empty(),
            "the layout alone needs no clearing"
        );
        assert_clear(&shown.places, &members, &tree);
    }

    fn assert_clear(places: &HashMap<String, (i32, i32)>, members: &[Member], tree: &Tree) {
        let rect = |member: &Member| tree.rect(&member.key, places[&member.key]);
        let near = |a: Rect, b: Rect, (gx, gy): (i32, i32)| {
            a.x < b.right() + gx
                && b.x < a.right() + gx
                && a.y < b.bottom() + gy
                && b.y < a.bottom() + gy
        };
        for (index, first) in members.iter().enumerate() {
            for second in &members[index + 1..] {
                if first.project == second.project {
                    assert!(
                        !near(rect(first), rect(second), (GAP_X, GAP_Y)),
                        "{} and {} are too close",
                        first.key,
                        second.key
                    );
                }
            }
        }
        let frames: Vec<Rect> = tree
            .order
            .iter()
            .map(|project| {
                frame(
                    members
                        .iter()
                        .filter(|member| &member.project == project)
                        .map(rect),
                )
                .unwrap()
            })
            .collect();
        for (index, first) in frames.iter().enumerate() {
            for second in &frames[index + 1..] {
                assert!(
                    !near(*first, *second, FRAMES_APART),
                    "{first:?} is too close to {second:?}"
                );
            }
        }
    }

    #[test]
    fn a_window_dropped_on_another_moves_the_least_it_can_and_the_next_drop_lands() {
        let members = vec![member("a1", "alpha"), member("a2", "alpha")];
        let tree = tree(&members, "", &Heights::new());
        let mut saved = Saved::default();
        let a1 = tree.places["a1"];
        let onto = Move {
            key: "a2".into(),
            x: a1.0 + 10,
            y: a1.1,
        };
        assert!(apply(&mut saved, &[onto], &members, &tree, 5));
        let shown = shown(&saved, &members, &tree);
        assert_eq!(shown.places["a1"], a1, "the window it was dropped on stays");
        assert_eq!(shown.places["a2"], (a1.0 + 10, a1.1 + WINDOW_H + GAP_Y));
        assert_clear(&shown.places, &members, &tree);
        // Dropped again somewhere free, it lands exactly there.
        let free = Move {
            key: "a2".into(),
            x: 600,
            y: 90,
        };
        assert!(apply(&mut saved, &[free], &members, &tree, 6));
        let shown = super::shown(&saved, &members, &tree);
        assert_eq!(shown.places["a2"], (600, 90));
        assert!(shown.windows.is_empty());
    }

    #[test]
    fn a_frame_dropped_on_another_moves_whole_to_clear_it() {
        let members = vec![
            member("m", "master"),
            member("a1", "alpha"),
            member("a2", "alpha"),
            member("b1", "beta"),
        ];
        let tree = tree(&members, "master", &Heights::new());
        let mut saved = Saved::default();
        let (a1, b1) = (tree.places["a1"], tree.places["b1"]);
        let onto = Move {
            key: "b1".into(),
            x: a1.0 + 30,
            y: a1.1 + 5,
        };
        assert!(apply(&mut saved, &[onto], &members, &tree, 5));
        assert_ne!(
            saved.projects["beta"].offset,
            Offset::default(),
            "a whole frame moved"
        );
        let shown = shown(&saved, &members, &tree);
        assert_eq!(shown.places["a1"], a1, "the frame it was dropped on stays");
        assert_ne!(shown.places["b1"], b1);
        assert!(shown.frames.contains_key("beta"));
        assert_clear(&shown.places, &members, &tree);
    }

    #[test]
    fn many_drops_never_leave_windows_or_frames_overlapping() {
        let mut members = vec![member("m", "master")];
        for project in ["alpha", "beta", "gamma"] {
            for index in 0..4 {
                members.push(member(&format!("{project}{index}"), project));
            }
        }
        let tree = tree(&members, "master", &sized("alpha1", 70));
        let mut saved = Saved::default();
        // Every window dropped near the origin, one after another.
        for (index, member) in members.iter().enumerate() {
            let drop = Move {
                key: member.key.clone(),
                x: (index as i32 % 3) * 7,
                y: (index as i32 % 2) * 5,
            };
            apply(&mut saved, &[drop], &members, &tree, index as i64 + 1);
            assert_clear(&shown(&saved, &members, &tree).places, &members, &tree);
        }
    }

    #[test]
    fn a_project_takes_the_color_it_is_given() {
        let mut saved = Saved::default();
        color(&mut saved, &["alpha".to_owned()], 1);
        assert_eq!(saved.projects["alpha"].color, 0);
        assert!(set_color(&mut saved, "alpha", 7, 2));
        assert!(!set_color(&mut saved, "alpha", 7, 3));
        assert_eq!(saved.projects["alpha"].color, 7);
        assert!(
            !color(&mut saved, &["alpha".to_owned()], 4),
            "a chosen color stays"
        );
    }

    #[test]
    fn a_schedule_note_sits_above_the_windows_it_started() {
        let note = Member {
            note: true,
            ..member("schedule:daily:work", "work")
        };
        let members = vec![
            member("m", "master"),
            note,
            launched("seo", "work", "schedule:daily:work"),
            launched("audit", "work", "schedule:daily:work"),
            launched("helper", "work", "seo"),
        ];
        let tree = tree(&members, "master", &Heights::new());
        let place = |key: &str| tree.rect(key, tree.places[key]);
        let (note, seo, audit, helper) = (
            place("schedule:daily:work"),
            place("seo"),
            place("audit"),
            place("helper"),
        );
        assert_eq!(note.h, NOTE_H);
        assert_eq!(seo.y, note.bottom() + GAP_Y);
        assert_eq!(audit.y, seo.y);
        assert_eq!(helper.y, seo.bottom() + GAP_Y);
        assert_eq!(
            note.x + WINDOW_W / 2,
            (audit.x.min(seo.x) + audit.right().max(seo.right())) / 2
        );
        assert_clear(
            &shown(&Saved::default(), &members, &tree).places,
            &members,
            &tree,
        );
    }

    #[test]
    fn frames_have_room_for_their_header() {
        let rect = frame([Rect::window(10, 10), Rect::window(100, 40)]).unwrap();
        assert_eq!(
            rect,
            Rect {
                x: 8,
                y: 7,
                w: 90 + WINDOW_W + 4,
                h: 30 + WINDOW_H + 4
            }
        );
    }
}
