//! The canvas: every live agent as a window on a board, in one frame per
//! project, positions and sizes in terminal cells. The worker keeps where
//! each window is, so the chooser and the web client draw the same board;
//! it keeps nothing else of the agents.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const FILE: &str = "canvas.json";
/// The most windows kept, and the largest saved layout.
const LIMIT: usize = 500;
const MAX_BYTES: u64 = 1024 * 1024;
/// Positions stay within this many cells of the origin.
const SPAN: i32 = 100_000;
pub(crate) const WINDOW_W: i32 = 80;
pub(crate) const WINDOW_H: i32 = 24;
/// Windows to a row in a frame, and the room between them.
const COLUMNS: usize = 3;
const GAP_X: i32 = 4;
const GAP_Y: i32 = 2;
/// A frame's margin around its windows: the sides, its header, its foot.
const SIDE: i32 = 2;
const HEADER: i32 = 3;
const FOOT: i32 = 1;
/// The room kept between frames, and how wide a row of frames grows.
const FRAME_GAP_X: i32 = 6;
const FRAME_GAP_Y: i32 = 3;
const ROW_WIDTH: i32 = 520;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    x: i32,
    y: i32,
    /// When it was placed or last moved.
    at_ms: i64,
}

type Layout = BTreeMap<String, Place>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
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

    fn grow(self, x: i32, y: i32) -> Self {
        Self {
            x: self.x - x,
            y: self.y - y,
            w: self.w + 2 * x,
            h: self.h + 2 * y,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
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
}

/// Projects in the order frames are laid out: the Master's first, then by
/// name; within a project, windows no other window of it launched first,
/// then by title.
fn ordered<'a>(members: &'a [Member], master: &str) -> Vec<(&'a str, Vec<&'a Member>)> {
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
    projects
        .into_iter()
        .map(|((_, _, project), mut windows)| {
            let keys: Vec<String> = windows.iter().map(|member| member.key.clone()).collect();
            windows.sort_by_cached_key(|member| {
                (
                    member
                        .parent
                        .as_ref()
                        .is_some_and(|parent| keys.contains(parent)),
                    member.title.to_lowercase(),
                    member.key.clone(),
                )
            });
            (project, windows)
        })
        .collect()
}

/// Every window in a fresh arrangement: one frame per project, three
/// windows to a row, frames packed left to right in rows of `ROW_WIDTH`.
fn tidied(members: &[Member], master: &str, now_ms: i64) -> Layout {
    let mut layout = Layout::new();
    let (mut x, mut y, mut row) = (0, 0, 0);
    for (_, windows) in ordered(members, master) {
        let columns = windows.len().clamp(1, COLUMNS);
        let rows = windows.len().div_ceil(columns);
        let (columns, rows) = (columns as i32, rows as i32);
        let width = columns * WINDOW_W + (columns - 1) * GAP_X + 2 * SIDE;
        let height = rows * WINDOW_H + (rows - 1) * GAP_Y + HEADER + FOOT;
        if x > 0 && x + width > ROW_WIDTH {
            (x, y, row) = (0, y + row + FRAME_GAP_Y, 0);
        }
        for (index, member) in windows.iter().enumerate() {
            let (column, line) = (index as i32 % columns, index as i32 / columns);
            layout.insert(
                member.key.clone(),
                Place {
                    x: x + SIDE + column * (WINDOW_W + GAP_X),
                    y: y + HEADER + line * (WINDOW_H + GAP_Y),
                    at_ms: now_ms,
                },
            );
        }
        x += width + FRAME_GAP_X;
        row = row.max(height);
    }
    layout
}

/// Places every live window that has no place yet and reports whether the
/// layout changed. A window keeps the place it had under its process key;
/// a new one takes the first free place in its project's frame.
fn arrange(layout: &mut Layout, members: &[Member], master: &str, now_ms: i64) -> bool {
    let mut changed = false;
    for member in members {
        if !layout.contains_key(&member.key)
            && let Some(place) = layout.remove(&member.process_key)
        {
            layout.insert(member.key.clone(), place);
            changed = true;
        }
    }
    for (project, windows) in ordered(members, master) {
        for member in windows {
            if layout.contains_key(&member.key) {
                continue;
            }
            let own = windows_of(layout, members, project);
            let frames: Vec<Rect> = frames_of(layout, members, project)
                .into_iter()
                .map(|(_, frame)| frame)
                .collect();
            let (x, y) = free_place(&own, &frames).unwrap_or_else(|| {
                // No room: a new row under its windows, moving what is below down.
                let x = own.iter().map(|rect| rect.x).min().unwrap_or_default();
                let y = own
                    .iter()
                    .map(|rect| rect.bottom())
                    .max()
                    .unwrap_or_default()
                    + GAP_Y;
                let bounds = own.iter().copied().fold(Rect::window(x, y), Rect::union);
                let band = Rect {
                    x: bounds.x - SIDE - FRAME_GAP_X,
                    y: y - GAP_Y,
                    w: bounds.w + 2 * (SIDE + FRAME_GAP_X),
                    h: GAP_Y + WINDOW_H + FOOT + FRAME_GAP_Y,
                };
                make_room(layout, members, project, band, now_ms);
                (x, y)
            });
            layout.insert(
                member.key.clone(),
                Place {
                    x,
                    y,
                    at_ms: now_ms,
                },
            );
            changed = true;
        }
    }
    changed
}

/// The placed windows of a project.
fn windows_of(layout: &Layout, members: &[Member], project: &str) -> Vec<Rect> {
    members
        .iter()
        .filter(|member| member.project == project)
        .filter_map(|member| layout.get(&member.key))
        .map(|place| Rect::window(place.x, place.y))
        .collect()
}

/// Every other project's frame.
fn frames_of<'a>(layout: &Layout, members: &'a [Member], except: &str) -> Vec<(&'a str, Rect)> {
    let mut projects: Vec<&str> = members
        .iter()
        .map(|member| member.project.as_str())
        .filter(|project| *project != except)
        .collect();
    projects.sort_unstable();
    projects.dedup();
    projects
        .into_iter()
        .filter_map(|project| Some((project, frame(windows_of(layout, members, project))?)))
        .collect()
}

/// Moves down every frame that starts in `band` until it clears it, and the
/// frames those then reach, keeping each frame's own arrangement.
fn make_room(layout: &mut Layout, members: &[Member], project: &str, band: Rect, now_ms: i64) {
    let mut bands = vec![band];
    for _ in 0..1000 {
        let Some(band) = bands.pop() else {
            return;
        };
        for (other, rect) in frames_of(layout, members, project) {
            let shift = band.bottom() - rect.y;
            if rect.y < band.y || shift <= 0 || !rect.overlaps(band) {
                continue;
            }
            for member in members.iter().filter(|member| member.project == other) {
                if let Some(place) = layout.get_mut(&member.key) {
                    place.y += shift;
                    place.at_ms = now_ms;
                }
            }
            bands.push(Rect {
                x: rect.x - FRAME_GAP_X,
                y: rect.y + shift,
                w: rect.w + 2 * FRAME_GAP_X,
                h: rect.h + FRAME_GAP_Y,
            });
        }
    }
}

/// Where a project's next window goes: the first place in its frame's grid,
/// three to a row from its top-left window, that overlaps none of its windows
/// and keeps its frame clear of the others; none when every one is blocked.
/// A project's first window starts a frame right of the last row of frames,
/// or in a new row below them all once that row is `ROW_WIDTH` wide.
fn free_place(own: &[Rect], frames: &[Rect]) -> Option<(i32, i32)> {
    let below = frames.iter().map(|frame| frame.bottom()).max();
    if own.is_empty() {
        let Some(top) = frames.iter().map(|frame| frame.y).max() else {
            return Some((SIDE, HEADER));
        };
        let left = frames.iter().map(|frame| frame.x).min().unwrap_or_default();
        let right = frames
            .iter()
            .filter(|frame| frame.bottom() > top)
            .map(|frame| frame.right())
            .max()
            .unwrap_or(left - FRAME_GAP_X);
        let candidate = Rect::window(right + FRAME_GAP_X + SIDE, top + HEADER);
        let grown = frame([candidate])
            .expect("a window has a frame")
            .grow(FRAME_GAP_X, FRAME_GAP_Y);
        if candidate.right() + SIDE - left <= ROW_WIDTH
            && frames.iter().all(|other| !grown.overlaps(*other))
        {
            return Some((candidate.x, candidate.y));
        }
        return Some((
            left + SIDE,
            below.unwrap_or_default() + FRAME_GAP_Y + HEADER,
        ));
    }
    let x = own.iter().map(|rect| rect.x).min().unwrap_or_default();
    let y = own.iter().map(|rect| rect.y).min().unwrap_or_default();
    let bounds = own.iter().copied().reduce(Rect::union);
    let rows = own.iter().map(|rect| rect.bottom()).max().unwrap_or(y) - y;
    let rows = rows / (WINDOW_H + GAP_Y) + 2;
    for slot in 0..COLUMNS * rows as usize {
        let (column, line) = ((slot % COLUMNS) as i32, (slot / COLUMNS) as i32);
        let candidate = Rect::window(
            x + column * (WINDOW_W + GAP_X),
            y + line * (WINDOW_H + GAP_Y),
        );
        if own
            .iter()
            .any(|rect| rect.grow(GAP_X / 2, GAP_Y / 2).overlaps(candidate))
        {
            continue;
        }
        let grown = frame([bounds.map_or(candidate, |bounds| bounds.union(candidate))])
            .expect("a window has a frame")
            .grow(FRAME_GAP_X, FRAME_GAP_Y);
        if frames.iter().all(|other| !grown.overlaps(*other)) {
            return Some((candidate.x, candidate.y));
        }
    }
    None
}

/// Keeps at most `LIMIT` places: those of windows not on the canvas go
/// first, the oldest first.
fn prune(layout: &mut Layout, members: &[Member]) -> bool {
    let excess = layout.len().saturating_sub(LIMIT);
    if excess == 0 {
        return false;
    }
    let mut gone: Vec<(i64, String)> = layout
        .iter()
        .filter(|(key, _)| !members.iter().any(|member| &&member.key == key))
        .map(|(key, place)| (place.at_ms, key.clone()))
        .collect();
    gone.sort();
    for (_, key) in gone.into_iter().take(excess) {
        layout.remove(&key);
    }
    true
}

/// The canvas of these live agents, as `overview` describes them with their
/// `key` and `parent`: each window with its place and size, and each
/// project's frame with its most urgent state.
pub(crate) fn build(
    mut agents: Vec<Value>,
    members: &[Member],
    master: &str,
    now_ms: i64,
) -> Result<Value> {
    let layout = update(|layout| {
        let arranged = arrange(layout, members, master, now_ms);
        prune(layout, members) || arranged
    })?;
    let mut frames: BTreeMap<String, (Vec<Rect>, u8)> = BTreeMap::new();
    for agent in &mut agents {
        let key = agent["key"].as_str().unwrap_or_default();
        let place = layout.get(key).copied().context("Unplaced canvas window")?;
        agent["x"] = json!(place.x);
        agent["y"] = json!(place.y);
        agent["w"] = json!(WINDOW_W);
        agent["h"] = json!(WINDOW_H);
        let urgency = match agent["state"].as_str().unwrap_or_default() {
            "question" | "approval" => 3,
            "running" | "starting" => 2,
            "idle" => 1,
            _ => 0,
        };
        let entry = frames
            .entry(agent["project"].as_str().unwrap_or_default().to_owned())
            .or_default();
        entry.0.push(Rect::window(place.x, place.y));
        entry.1 = entry.1.max(urgency);
    }
    let order: Vec<&str> = ordered(members, master)
        .into_iter()
        .map(|(project, _)| project)
        .collect();
    let mut frames: Vec<(String, (Vec<Rect>, u8))> = frames.into_iter().collect();
    frames.sort_by_key(|(project, _)| {
        order
            .iter()
            .position(|known| known == project)
            .unwrap_or(usize::MAX)
    });
    let frames: Vec<Value> = frames
        .into_iter()
        .filter_map(|(project, (windows, urgency))| {
            let rect = frame(windows)?;
            let state = ["unknown", "ready", "running", "attention"][usize::from(urgency)];
            Some(json!({"project": project, "state": state,
                "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h}))
        })
        .collect();
    Ok(json!({"as_of_ms": now_ms, "windows": agents, "frames": frames}))
}

/// Saves where the owner dropped live windows; others are ignored.
pub(crate) fn r#move(moves: &[Move], members: &[Member], now_ms: i64) -> Result<()> {
    ensure!(moves.len() <= LIMIT, "Too many windows moved at once");
    for moved in moves {
        ensure!(
            moved.x.abs() <= SPAN && moved.y.abs() <= SPAN,
            "A canvas window must stay within {SPAN} cells of the origin"
        );
    }
    update(|layout| {
        let mut changed = false;
        for moved in moves {
            if members.iter().any(|member| member.key == moved.key) {
                layout.insert(
                    moved.key.clone(),
                    Place {
                        x: moved.x,
                        y: moved.y,
                        at_ms: now_ms,
                    },
                );
                changed = true;
            }
        }
        changed
    })?;
    Ok(())
}

/// Lays every live window out again; places of others stay.
pub(crate) fn tidy(members: &[Member], master: &str, now_ms: i64) -> Result<()> {
    update(|layout| {
        layout.extend(tidied(members, master, now_ms));
        true
    })?;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Move {
    pub key: String,
    pub x: i32,
    pub y: i32,
}

/// Reads the layout under its lock, lets `change` edit it, and saves it when
/// `change` says it changed.
fn update(change: impl FnOnce(&mut Layout) -> bool) -> Result<Layout> {
    update_in(&muxscope_protocol::state_directory(), change)
}

fn update_in(dir: &Path, change: impl FnOnce(&mut Layout) -> bool) -> Result<Layout> {
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, "canvas.lock", true)?;
    lock.lock()?;
    let mut layout = read(dir)?;
    if change(&mut layout) {
        write(dir, &layout)?;
    }
    Ok(layout)
}

fn read(dir: &Path) -> Result<Layout> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Layout::new());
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

fn write(dir: &Path, layout: &Layout) -> Result<()> {
    let raw = serde_json::to_vec(layout)?;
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

    fn member(key: &str, project: &str) -> Member {
        Member {
            key: key.into(),
            process_key: format!("process-{key}"),
            project: project.into(),
            title: key.into(),
            parent: None,
        }
    }

    fn rects(layout: &Layout, members: &[Member], project: &str) -> Vec<Rect> {
        members
            .iter()
            .filter(|member| member.project == project)
            .map(|member| {
                let place = layout[&member.key];
                Rect::window(place.x, place.y)
            })
            .collect()
    }

    fn assert_apart(layout: &Layout, members: &[Member]) {
        let mut projects: Vec<&str> = members
            .iter()
            .map(|member| member.project.as_str())
            .collect();
        projects.sort_unstable();
        projects.dedup();
        let frames: Vec<Rect> = projects
            .iter()
            .map(|project| frame(rects(layout, members, project)).unwrap())
            .collect();
        for (index, first) in frames.iter().enumerate() {
            for second in &frames[index + 1..] {
                assert!(!first.overlaps(*second), "{first:?} overlaps {second:?}");
            }
        }
        for (index, first) in members.iter().enumerate() {
            for second in &members[index + 1..] {
                let (a, b) = (layout[&first.key], layout[&second.key]);
                assert!(
                    !Rect::window(a.x, a.y).overlaps(Rect::window(b.x, b.y)),
                    "{} overlaps {}",
                    first.key,
                    second.key
                );
            }
        }
    }

    #[test]
    fn new_windows_fill_their_projects_frame_three_to_a_row() {
        let mut members = vec![member("a1", "alpha")];
        let mut layout = Layout::new();
        assert!(arrange(&mut layout, &members, "", 1));
        assert_eq!(
            layout["a1"],
            Place {
                x: SIDE,
                y: HEADER,
                at_ms: 1
            }
        );
        for key in ["a2", "a3", "a4"] {
            members.push(member(key, "alpha"));
        }
        assert!(arrange(&mut layout, &members, "", 2));
        let step_x = WINDOW_W + GAP_X;
        assert_eq!((layout["a2"].x, layout["a2"].y), (SIDE + step_x, HEADER));
        assert_eq!(
            (layout["a3"].x, layout["a3"].y),
            (SIDE + 2 * step_x, HEADER)
        );
        assert_eq!(
            (layout["a4"].x, layout["a4"].y),
            (SIDE, HEADER + WINDOW_H + GAP_Y)
        );
        assert!(
            !arrange(&mut layout, &members, "", 3),
            "placed windows stay"
        );
        assert_apart(&layout, &members);
    }

    #[test]
    fn a_new_project_starts_a_frame_right_of_the_top_row_then_below() {
        let mut members = vec![member("a1", "alpha"), member("b1", "beta")];
        let mut layout = Layout::new();
        arrange(&mut layout, &members, "", 1);
        let alpha = frame(rects(&layout, &members, "alpha")).unwrap();
        let beta = frame(rects(&layout, &members, "beta")).unwrap();
        assert_eq!(beta.x, alpha.right() + FRAME_GAP_X);
        assert_eq!(beta.y, alpha.y);
        for (index, project) in ["gamma", "delta", "epsilon", "zeta", "eta"]
            .iter()
            .enumerate()
        {
            members.push(member(&format!("{project}{index}"), project));
        }
        arrange(&mut layout, &members, "", 2);
        assert_apart(&layout, &members);
        let lowest = members
            .iter()
            .map(|member| layout[&member.key].y)
            .max()
            .unwrap();
        assert!(lowest > HEADER, "a full row wraps below");
        // A frame that grows keeps clear of its neighbours.
        for index in 0..5 {
            members.push(member(&format!("a{}", index + 2), "alpha"));
        }
        arrange(&mut layout, &members, "", 3);
        assert_apart(&layout, &members);
    }

    #[test]
    fn a_dragged_window_keeps_its_place_and_new_ones_avoid_it() {
        let mut members = vec![member("a1", "alpha"), member("a2", "alpha")];
        let mut layout = Layout::new();
        arrange(&mut layout, &members, "", 1);
        // The owner dropped a2 where the next slot would have been.
        let next = (SIDE + 2 * (WINDOW_W + GAP_X), HEADER);
        layout.insert(
            "a2".into(),
            Place {
                x: next.0,
                y: next.1,
                at_ms: 2,
            },
        );
        members.push(member("a3", "alpha"));
        arrange(&mut layout, &members, "", 3);
        assert_eq!((layout["a2"].x, layout["a2"].y), next);
        assert_eq!(
            (layout["a3"].x, layout["a3"].y),
            (SIDE + WINDOW_W + GAP_X, HEADER)
        );
        assert_apart(&layout, &members);
    }

    #[test]
    fn a_window_keeps_its_place_once_its_conversation_is_named() {
        let mut layout = Layout::new();
        layout.insert(
            "process-a1".into(),
            Place {
                x: 400,
                y: 90,
                at_ms: 1,
            },
        );
        let members = vec![member("a1", "alpha")];
        assert!(arrange(&mut layout, &members, "", 2));
        assert_eq!(
            layout["a1"],
            Place {
                x: 400,
                y: 90,
                at_ms: 1
            }
        );
        assert!(!layout.contains_key("process-a1"));
    }

    #[test]
    fn tidy_puts_the_master_first_and_launchers_before_what_they_launched() {
        let mut child = member("child", "work");
        child.title = "aaa".into();
        child.parent = Some("lead".into());
        let mut lead = member("lead", "work");
        lead.title = "zzz".into();
        let members = vec![member("x", "apps"), child, lead, member("m", "master")];
        let layout = tidied(&members, "master", 5);
        assert_eq!(
            layout["m"],
            Place {
                x: SIDE,
                y: HEADER,
                at_ms: 5
            }
        );
        let order: Vec<&str> = ordered(&members, "master")
            .into_iter()
            .map(|(project, _)| project)
            .collect();
        assert_eq!(order, ["master", "apps", "work"]);
        assert!(layout["lead"].x < layout["child"].x);
        assert_apart(&layout, &members);
    }

    #[test]
    fn the_layout_keeps_the_newest_places_and_those_on_the_canvas() {
        let mut layout = Layout::new();
        for index in 0..LIMIT + 3 {
            layout.insert(
                format!("k{index}"),
                Place {
                    x: 0,
                    y: 0,
                    at_ms: index as i64,
                },
            );
        }
        let members = vec![member("k0", "alpha")];
        assert!(prune(&mut layout, &members));
        assert_eq!(layout.len(), LIMIT);
        assert!(layout.contains_key("k0"));
        assert!(!layout.contains_key("k1") && !layout.contains_key("k3"));
        assert!(layout.contains_key("k4"));
    }

    #[test]
    fn the_saved_layout_is_private_and_survives_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        update_in(&state, |layout| {
            layout.insert(
                "a".into(),
                Place {
                    x: 1,
                    y: 2,
                    at_ms: 3,
                },
            );
            true
        })
        .unwrap();
        let layout = update_in(&state, |_| false).unwrap();
        assert_eq!(
            layout["a"],
            Place {
                x: 1,
                y: 2,
                at_ms: 3
            }
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(state.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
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
