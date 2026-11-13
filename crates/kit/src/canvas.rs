//! The canvas's math: cameras over the board (a board point `p` shows at
//! `p * zoom + (x, y)` on screen), the glide after a pan, the curves between
//! windows and frames, which screens to read, and where the view follows
//! the board when it is laid out anew. Board points are cells times 8 across
//! and 16 down.

/// The 12 project colours' names, by index: hue `45 + 30 × color` degrees,
/// amber round to orange.
pub const PROJECT_COLOR_NAMES: [&str; 12] = [
    "Amber", "Lime", "Green", "Emerald", "Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta",
    "Rose", "Orange",
];

/// A project colour's name; any index wraps round the 12.
pub fn project_color_name(color: u32) -> &'static str {
    PROJECT_COLOR_NAMES[color as usize % PROJECT_COLOR_NAMES.len()]
}

pub const CELL_WIDTH: f64 = 8.0;
pub const CELL_HEIGHT: f64 = 16.0;
pub const MIN_ZOOM: f64 = 0.08;
pub const MAX_ZOOM: f64 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn max_x(&self) -> f64 {
        self.x + self.w
    }

    fn max_y(&self) -> f64 {
        self.y + self.h
    }

    fn mid(&self) -> Point {
        Point {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }

    /// Board points from cells.
    pub fn points(&self) -> Rect {
        Rect {
            x: self.x * CELL_WIDTH,
            y: self.y * CELL_HEIGHT,
            w: self.w * CELL_WIDTH,
            h: self.h * CELL_HEIGHT,
        }
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.max_x()
            && other.x < self.max_x()
            && self.y < other.max_y()
            && other.y < self.max_y()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Camera {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

pub fn clamp_zoom(zoom: f64) -> f64 {
    zoom.clamp(MIN_ZOOM, MAX_ZOOM)
}

impl Camera {
    /// The camera that shows all of `content` centred in the viewport, never above `most`.
    pub fn fit(content: Rect, viewport: Size, padding: f64, most: f64) -> Camera {
        let room = Size {
            w: (viewport.w - 2.0 * padding).max(1.0),
            h: (viewport.h - 2.0 * padding).max(1.0),
        };
        let zoom = clamp_zoom(
            most.min(room.w / content.w.max(1.0))
                .min(room.h / content.h.max(1.0)),
        );
        Camera::centre(content.mid(), viewport, zoom)
    }

    /// The camera at this zoom with a board point in the middle of the viewport.
    pub fn centre(point: Point, viewport: Size, zoom: f64) -> Camera {
        Camera {
            x: viewport.w / 2.0 - point.x * zoom,
            y: viewport.h / 2.0 - point.y * zoom,
            zoom,
        }
    }

    /// The board point under a viewport point.
    pub fn to_board(&self, point: Point) -> Point {
        Point {
            x: (point.x - self.x) / self.zoom,
            y: (point.y - self.y) / self.zoom,
        }
    }

    /// A board rectangle in viewport points.
    pub fn to_screen(&self, rect: Rect) -> Rect {
        Rect {
            x: rect.x * self.zoom + self.x,
            y: rect.y * self.zoom + self.y,
            w: rect.w * self.zoom,
            h: rect.h * self.zoom,
        }
    }

    /// The part of the board the viewport shows, in board points.
    pub fn visible(&self, viewport: Size) -> Rect {
        let corner = self.to_board(Point::default());
        Rect {
            x: corner.x,
            y: corner.y,
            w: viewport.w / self.zoom,
            h: viewport.h / self.zoom,
        }
    }

    /// The camera that brings `rect` (board points) close enough to read in
    /// `area` (viewport points): as wide as the area less its margins, at most
    /// `widest` points; centred across, and down when it fits, else with its
    /// top at the top, to read on by panning.
    pub fn reading(rect: Rect, area: Rect, widest: f64) -> Camera {
        let width = (area.w - 2.0 * READING_MARGIN).min(widest);
        let zoom = clamp_zoom(width.max(1.0) / rect.w.max(1.0));
        let y = if rect.h * zoom <= area.h - 2.0 * READING_MARGIN {
            area.mid().y - rect.mid().y * zoom
        } else {
            area.y + READING_MARGIN - rect.y * zoom
        };
        Camera {
            x: area.mid().x - rect.mid().x * zoom,
            y,
            zoom,
        }
    }

    /// This camera's zoom times `factor`, clamped, with the board point
    /// `kept` at the viewport point `at`: as a double tap zooms where the finger is.
    pub fn zoomed_by(&self, factor: f64, kept: Point, at: Point) -> Camera {
        let zoom = clamp_zoom(self.zoom * factor);
        Camera {
            x: at.x - kept.x * zoom,
            y: at.y - kept.y * zoom,
            zoom,
        }
    }

    /// The camera `progress` (0 to 1) of the way from one to another, as an
    /// animation shows it: the zoom changes evenly in scale, and the board
    /// point under `anchor` goes straight from where it was to where it lands.
    pub fn between(from: Camera, to: Camera, anchor: Point, progress: f64) -> Camera {
        let t = progress.clamp(0.0, 1.0);
        if t >= 1.0 {
            return to;
        }
        let zoom = from.zoom * (to.zoom / from.zoom).powf(t);
        let start = from.to_board(anchor);
        let end = to.to_board(anchor);
        let kept = Point {
            x: start.x + (end.x - start.x) * t,
            y: start.y + (end.y - start.y) * t,
        };
        Camera {
            x: anchor.x - kept.x * zoom,
            y: anchor.y - kept.y * zoom,
            zoom,
        }
    }
}

/// What a window brought close to read keeps clear at the visible area's edges, in points.
pub const READING_MARGIN: f64 = 16.0;

/// How far apart the board's dots are on screen: a cell multiple that never gets too dense.
pub fn dot_spacing(zoom: f64) -> f64 {
    let mut spacing = CELL_WIDTH * 3.0 * zoom;
    if spacing <= 0.0 || !spacing.is_finite() {
        return 14.0;
    }
    while spacing < 14.0 {
        spacing *= 2.0;
    }
    spacing
}

/// The board's glide once a pan lets go moving: it keeps the finger's
/// velocity and slows as a scroll view does, each direction on its own, and
/// stops before the board's content leaves the view. All in viewport points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    /// The velocity it starts at, in viewport points per second.
    pub velocity: Point,
    /// How long it lasts, in seconds.
    pub duration: f64,
    /// How far it goes in all.
    pub distance: Point,
}

/// A scroll view's normal deceleration: the speed kept each millisecond.
pub const GLIDE_RATE: f64 = 0.998;
/// Slower than this, in points per second, a direction stops.
pub const GLIDE_LEAST_SPEED: f64 = 20.0;
/// How much of the view the content keeps filling, across and down, as a glide carries it toward an edge.
pub const GLIDE_KEPT: f64 = 0.5;

fn decay() -> f64 {
    -GLIDE_RATE.ln() * 1000.0
}

fn glide_travel(v: f64, t: f64) -> f64 {
    v / decay() * (1.0 - (-decay() * t).exp())
}

fn glide_duration(v: f64) -> f64 {
    if v.abs() > GLIDE_LEAST_SPEED {
        (v.abs() / GLIDE_LEAST_SPEED).ln() / decay()
    } else {
        0.0
    }
}

fn glide_axis(v: f64, room: Option<f64>) -> (f64, f64) {
    if v.abs() <= GLIDE_LEAST_SPEED {
        return (0.0, 0.0);
    }
    let mut speed = v.abs();
    if let Some(room) = room {
        speed = speed.min(room.max(0.0) * decay() + GLIDE_LEAST_SPEED);
    }
    if speed <= GLIDE_LEAST_SPEED + 1e-9 {
        return (0.0, 0.0);
    }
    let signed = if v < 0.0 { -speed } else { speed };
    (signed, glide_duration(signed))
}

/// How far the camera may move each way (left, right, up, down) before the
/// content (board points) fills less than `GLIDE_KEPT` of the view across or
/// down, or, when it is smaller than that, before any of it leaves the view.
pub fn glide_room(camera: Camera, content: Rect, viewport: Size) -> [f64; 4] {
    let shown = camera.to_screen(content);
    let across = shown.w.min(viewport.w * GLIDE_KEPT);
    let down = shown.h.min(viewport.h * GLIDE_KEPT);
    [
        (shown.max_x() - across).max(0.0),
        (viewport.w - across - shown.x).max(0.0),
        (shown.max_y() - down).max(0.0),
        (viewport.h - down - shown.y).max(0.0),
    ]
}

impl Glide {
    /// The glide for a pan let go at `velocity` (viewport points per second)
    /// with `camera` showing `content` (board points) in `viewport`; none
    /// when it would not move.
    pub fn new(
        velocity: Point,
        camera: Camera,
        content: Option<Rect>,
        viewport: Size,
    ) -> Option<Glide> {
        let room = content.map(|content| glide_room(camera, content, viewport));
        let x = glide_axis(
            velocity.x,
            room.map(|[left, right, _, _]| if velocity.x > 0.0 { right } else { left }),
        );
        let y = glide_axis(
            velocity.y,
            room.map(|[_, _, up, down]| if velocity.y > 0.0 { down } else { up }),
        );
        if x.0 == 0.0 && y.0 == 0.0 {
            return None;
        }
        Some(Glide {
            velocity: Point { x: x.0, y: y.0 },
            duration: x.1.max(y.1),
            distance: Point {
                x: glide_travel(x.0, x.1),
                y: glide_travel(y.0, y.1),
            },
        })
    }

    /// How far it has gone `t` seconds after letting go.
    pub fn travel(&self, t: f64) -> Point {
        let t = t.max(0.0);
        Point {
            x: glide_travel(self.velocity.x, t.min(glide_duration(self.velocity.x))),
            y: glide_travel(self.velocity.y, t.min(glide_duration(self.velocity.y))),
        }
    }
}

/// A cubic curve from `from` to `to` through two control points.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Curve {
    pub from: Point,
    pub control1: Point,
    pub control2: Point,
    pub to: Point,
}

/// A smooth curve from the middle of the parent's bottom edge to the middle
/// of the child's top. A child that is not below its parent is joined side to
/// side instead, so the line never doubles back over either window. `bend` is
/// the least a curve leaves its end straight.
pub fn edge_route(parent: Rect, child: Rect, bend: f64) -> Curve {
    if child.y >= parent.max_y() {
        let from = Point {
            x: parent.mid().x,
            y: parent.max_y(),
        };
        let to = Point {
            x: child.mid().x,
            y: child.y,
        };
        let bend = bend.max((to.y - from.y) / 2.0);
        return Curve {
            from,
            control1: Point {
                x: from.x,
                y: from.y + bend,
            },
            control2: Point {
                x: to.x,
                y: to.y - bend,
            },
            to,
        };
    }
    let right = child.mid().x >= parent.mid().x;
    let from = Point {
        x: if right { parent.max_x() } else { parent.x },
        y: parent.mid().y,
    };
    let to = Point {
        x: if right { child.x } else { child.max_x() },
        y: child.mid().y,
    };
    let bend = if right { 1.0 } else { -1.0 } * bend.max((to.x - from.x).abs() / 2.0);
    Curve {
        from,
        control1: Point {
            x: from.x + bend,
            y: from.y,
        },
        control2: Point {
            x: to.x - bend,
            y: to.y,
        },
        to,
    }
}

/// The elbow from a frame to one under it in the board's tree: down from the
/// middle of the parent's bottom edge halfway to the child's top, across, and
/// down into the middle of the child's top edge.
pub fn tree_route(parent: Rect, child: Rect) -> [Point; 4] {
    let middle = parent.max_y() + (child.y - parent.max_y()) / 2.0;
    let (from, to) = (parent.mid().x, child.mid().x);
    [
        Point {
            x: from,
            y: parent.max_y(),
        },
        Point { x: from, y: middle },
        Point { x: to, y: middle },
        Point { x: to, y: child.y },
    ]
}

/// How the minimap draws the board: `board * scale + (x, y)`, fitting `area` with a margin.
pub fn map_scale(area: Rect, size: Size, margin: f64) -> Camera {
    let scale =
        ((size.w - 2.0 * margin) / area.w.max(1.0)).min((size.h - 2.0 * margin) / area.h.max(1.0));
    Camera {
        x: size.w / 2.0 - area.mid().x * scale,
        y: size.h / 2.0 - area.mid().y * scale,
        zoom: scale,
    }
}

/// A window as the canvas's choices read it: its key, its chat, whether its
/// screen can be read, and its place in cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub key: String,
    pub topic: Option<String>,
    pub terminal: bool,
    pub exited: bool,
    pub cells: Rect,
}

/// The chats whose screens to read: live windows in view with a terminal
/// and a chat, the selected one first and then the most central, at most `limit`.
pub fn poll_order(
    windows: &[Window],
    camera: Camera,
    viewport: Size,
    selected: Option<&str>,
    limit: usize,
) -> Vec<String> {
    let shown = camera.visible(viewport);
    let middle = shown.mid();
    let mut found: Vec<(&str, bool, f64)> = windows
        .iter()
        .filter_map(|window| {
            let rect = window.cells.points();
            let topic = window.topic.as_deref()?;
            (window.terminal && !window.exited && rect.intersects(&shown)).then(|| {
                let far = (rect.mid().x - middle.x).hypot(rect.mid().y - middle.y);
                (topic, Some(window.key.as_str()) == selected, far)
            })
        })
        .collect();
    found.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
    });
    found
        .into_iter()
        .take(limit)
        .map(|(topic, _, _)| topic.to_owned())
        .collect()
}

/// How far, in board points, what the owner was looking at moved as the
/// worker laid the board out anew because a window came or went or changed
/// height: the selected window if it was in view, else the one under the
/// view's middle, else the one in view nearest it, of those still on the
/// board. None when nothing in view moved, or only places changed.
pub fn movement(
    old: &[Window],
    new: &[Window],
    camera: Camera,
    viewport: Size,
    selected: Option<&str>,
) -> Option<Point> {
    let height = |list: &[Window], key: &str| list.iter().find(|w| w.key == key).map(|w| w.cells.h);
    let relaid = old.len() != new.len()
        || old.iter().any(|w| height(new, &w.key) != Some(w.cells.h))
        || new.iter().any(|w| height(old, &w.key) != Some(w.cells.h));
    if !relaid {
        return None;
    }
    let view = camera.visible(viewport);
    let middle = view.mid();
    let distance = |rect: Rect| {
        (rect.x - middle.x)
            .max(0.0)
            .max(middle.x - rect.max_x())
            .hypot((rect.y - middle.y).max(0.0).max(middle.y - rect.max_y()))
    };
    let now = |key: &str| new.iter().find(|w| w.key == key).map(|w| w.cells.points());
    let shown: Vec<&Window> = old
        .iter()
        .filter(|w| now(&w.key).is_some() && w.cells.points().intersects(&view))
        .collect();
    let anchor = shown
        .iter()
        .find(|w| Some(w.key.as_str()) == selected)
        .or_else(|| {
            shown
                .iter()
                .fold(None, |best: Option<&&Window>, w| match best {
                    Some(b) if distance(b.cells.points()) <= distance(w.cells.points()) => Some(b),
                    _ => Some(w),
                })
        })?;
    let moved = now(&anchor.key)?;
    let was = anchor.cells.points();
    (moved.x != was.x || moved.y != was.y).then_some(Point {
        x: moved.x - was.x,
        y: moved.y - was.y,
    })
}

/// A window's title bar, in board points at full size.
pub const BAR_HEIGHT: f64 = 30.0;
/// The width a window's chat is laid out at, in points: a phone's reading width.
pub const READING_WIDTH: f64 = 360.0;
pub const LEAST_ROWS: i64 = 8;
pub const MOST_ROWS: i64 = 400;

/// A window's title bar height on screen: tall enough to read and to grab,
/// unless that takes most of a small window.
pub fn bar(window_height: f64, zoom: f64) -> f64 {
    (BAR_HEIGHT * zoom).max(20.0).min(window_height * 0.45)
}

/// A Chat view window's height in rows: its title bar, and its chat laid out
/// `content` points tall at the reading width and drawn across the window's
/// `columns`, rounded up to whole rows.
pub fn rows(content: f64, columns: i64) -> i64 {
    let points = BAR_HEIGHT + content.max(0.0) * columns as f64 * CELL_WIDTH / READING_WIDTH;
    ((points / CELL_HEIGHT).ceil() as i64).clamp(LEAST_ROWS, MOST_ROWS)
}

/// The zoom a chat window's picture is drawn at for this zoom: the far one
/// for the board seen whole, else the close one; none above the most, where
/// windows are drawn live.
pub fn picture_zoom(zoom: f64) -> Option<f64> {
    const MOST: f64 = 1.1;
    const FAR: f64 = 0.4;
    (zoom > 0.0 && zoom <= MOST).then_some(if zoom <= FAR { FAR } else { MOST })
}

/// The region to draw in detail for this view: the view with half its size
/// around it, kept while the view stays inside it and is not far smaller.
/// None keeps the current one.
pub fn detail_region(current: Option<Rect>, visible: Rect) -> Option<Rect> {
    if let Some(current) = current
        && current.x <= visible.x
        && current.max_x() >= visible.max_x()
        && current.y <= visible.y
        && current.max_y() >= visible.max_y()
        && current.w * current.h <= 16.0 * visible.w * visible.h
    {
        return None;
    }
    Some(Rect {
        x: visible.x - visible.w * 0.5,
        y: visible.y - visible.h * 0.5,
        w: visible.w * 2.0,
        h: visible.h * 2.0,
    })
}
