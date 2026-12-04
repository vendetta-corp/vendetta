//! The owner's marks on photos, videos, and audio: notes as Vendetta counts
//! and refuses them, places on a picture (normalized 0 to 1 from its top
//! left), strokes as sent, times as they read, and which video frames can be
//! marked.

/// A point on a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[repr(C)]
pub struct KitPoint {
    pub x: f64,
    pub y: f64,
}

/// A rectangle on a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[repr(C)]
pub struct KitRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub const MAX_NOTE: usize = 1000;
pub const MAX_POINTS: usize = 64;
pub const MAX_STROKE_WIDTH: f64 = 0.25;

/// A note's length as Vendetta counts it: Unicode scalars, not characters.
pub fn note_length(note: &str) -> usize {
    note.chars().count()
}

/// A note cut to what Vendetta takes, by scalars.
pub fn fitted(note: &str) -> &str {
    match note.char_indices().nth(MAX_NOTE) {
        Some((at, _)) => &note[..at],
        None => note,
    }
}

/// As Vendetta refuses them: control characters (category Cc) but newline.
/// Joiners and other format characters, as in joined emoji, are fine.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_has_control"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = markHasControl))]
pub fn has_control(note: &str) -> bool {
    note.chars().any(|c| c != '\n' && c.is_control())
}

/// Kept inside the picture and at least `minimum` a side.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_rect_clamped"))]
pub fn rect_clamped(rect: KitRect, minimum: f64) -> KitRect {
    let w = rect.w.max(minimum).min(1.0);
    let h = rect.h.max(minimum).min(1.0);
    KitRect {
        x: rect.x.max(0.0).min(1.0 - w),
        y: rect.y.max(0.0).min(1.0 - h),
        w,
        h,
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_rect_valid"))]
pub fn rect_valid(rect: KitRect) -> bool {
    rect.x >= 0.0
        && rect.y >= 0.0
        && rect.w > 0.0
        && rect.h > 0.0
        && rect.x + rect.w <= 1.0 + 1e-9
        && rect.y + rect.h <= 1.0 + 1e-9
}

pub fn stroke_valid(width: f64, points: &[KitPoint]) -> bool {
    width > 0.0
        && width <= MAX_STROKE_WIDTH
        && (2..=MAX_POINTS).contains(&points.len())
        && points
            .iter()
            .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y))
}

/// A stroke's points' bounds, widened by half its width (in the picture's
/// height units through `aspect`, width over height), clamped to the picture.
pub fn stroke_bounds(width: f64, points: &[KitPoint], aspect: f64) -> KitRect {
    let Some(first) = points.first() else {
        return KitRect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.x, first.y, first.x, first.y);
    for point in points {
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let half = width / 2.0;
    let half_y = half * aspect;
    let x0 = (min_x - half).max(0.0);
    let y0 = (min_y - half_y).max(0.0);
    let x1 = (max_x + half).min(1.0);
    let y1 = (max_y + half_y).min(1.0);
    KitRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

/// A stroke's width as sent: within bounds.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_stroke_width"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = markStrokeWidth))]
pub fn stroke_width(width: f64) -> f64 {
    width.clamp(0.001, MAX_STROKE_WIDTH)
}

/// A stroke's points as sent: inside the picture, at most `MAX_POINTS`.
pub fn stroke_points(points: &[KitPoint], aspect: f64) -> Vec<KitPoint> {
    let clamped: Vec<KitPoint> = points
        .iter()
        .map(|p| KitPoint {
            x: p.x.clamp(0.0, 1.0),
            y: p.y.clamp(0.0, 1.0),
        })
        .collect();
    simplify(&clamped, MAX_POINTS, aspect)
}

/// Ramer–Douglas–Peucker with a growing tolerance until at most `max` points
/// remain, then even sampling. `aspect` (width over height) makes distances
/// square on the picture.
pub fn simplify(points: &[KitPoint], max: usize, aspect: f64) -> Vec<KitPoint> {
    let mut points: Vec<KitPoint> = points.iter().fold(Vec::new(), |mut out, &point| {
        if out.last() != Some(&point) {
            out.push(point);
        }
        out
    });
    if points.len() == 1 {
        points.push(points[0]);
    }
    if points.len() <= max {
        return points;
    }
    let mut tolerance = 0.002;
    let mut result = points.clone();
    for _ in 0..12 {
        result = rdp(&points, tolerance, aspect);
        if result.len() <= max {
            return result;
        }
        tolerance *= 1.8;
    }
    let step = (result.len() - 1) as f64 / (max - 1) as f64;
    (0..max)
        .map(|index| result[(index as f64 * step).round() as usize])
        .collect()
}

fn rdp(points: &[KitPoint], tolerance: f64, aspect: f64) -> Vec<KitPoint> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let mut farthest = start;
        let mut distance = 0.0;
        for index in start + 1..end {
            let d = segment_distance(points[index], points[start], points[end], aspect);
            if d > distance {
                distance = d;
                farthest = index;
            }
        }
        if distance > tolerance {
            keep[farthest] = true;
            stack.push((start, farthest));
            stack.push((farthest, end));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(point, kept)| kept.then_some(*point))
        .collect()
}

fn segment_distance(p: KitPoint, a: KitPoint, b: KitPoint, aspect: f64) -> f64 {
    // In picture-width units: y scaled by height over width.
    let (px, py, ax, ay, bx, by) = (p.x, p.y / aspect, a.x, a.y / aspect, b.x, b.y / aspect);
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
    };
    let (cx, cy) = (ax + t * dx - px, ay + t * dy - py);
    (cx * cx + cy * cy).sqrt()
}

fn clock(seconds: i64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `0:03.2`, `1:02:03.5`: tenths are enough to read.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_format_time"))]
pub fn format_time(ms: i64) -> String {
    let tenths = ms.max(0) / 100;
    format!("{}.{}", clock(tenths / 10), tenths % 10)
}

/// `0:42`: a video's length on its tile.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mark_format_duration"))]
pub fn format_duration(ms: i64) -> String {
    clock((ms.max(0) as f64 / 1000.0).round() as i64)
}

/// When in a video a mark is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkTime {
    At(i64),
    Segment(i64, i64),
}

/// Where on a picture a mark is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegionKind {
    Rect,
    Stroke,
}

/// How a mark reads in a list: its time, if any, and kind.
pub fn summary(time: Option<MarkTime>, region: Option<RegionKind>) -> String {
    let mut parts = Vec::new();
    match time {
        Some(MarkTime::At(ms)) => parts.push(format_time(ms)),
        Some(MarkTime::Segment(start, end)) => {
            parts.push(format!("{}–{}", format_time(start), format_time(end)))
        }
        None => {}
    }
    parts.push(
        match (region, time) {
            (Some(RegionKind::Rect), _) => "Area",
            (Some(RegionKind::Stroke), _) => "Highlight",
            (None, Some(MarkTime::Segment(..))) => "Segment",
            (None, Some(MarkTime::At(_))) => "Frame",
            (None, None) => "",
        }
        .to_owned(),
    );
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

pub const MAX_CLIPS: usize = 21;
pub const MAX_VOICE_BYTES: i64 = 16 * 1024 * 1024;

/// Why a send's recordings (seconds, bytes) can't go together, else none.
pub fn voice_problem(clips: &[(i64, i64)], max_seconds: i64) -> Option<String> {
    if clips.len() > MAX_CLIPS {
        return Some(format!("At most {MAX_CLIPS} recordings in one send."));
    }
    let seconds: i64 = clips.iter().map(|(seconds, _)| seconds).sum();
    if seconds > max_seconds {
        return Some(format!(
            "The recordings come to {}; one send takes at most {}. Shorten or delete some.",
            format_duration(seconds * 1000),
            format_duration(max_seconds * 1000)
        ));
    }
    let bytes: i64 = clips.iter().map(|(_, bytes)| bytes).sum();
    (bytes > MAX_VOICE_BYTES).then(|| {
        "The recordings are larger than one send takes. Shorten or delete some.".to_owned()
    })
}

/// Where frames can be marked: an exact frame at the very end usually can't
/// be read, so times stop one frame before it, within the length Vendetta gives.
pub mod frames {
    fn rate(fps: f64) -> f64 {
        fps.max(1.0)
    }

    /// The last time that can be marked; `duration` is what the player
    /// knows (0 for nothing), `duration_ms` what Vendetta gave.
    pub fn last(duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
        let known = [
            (duration > 0.0).then_some(duration),
            duration_ms.map(|ms| ms as f64 / 1000.0),
        ];
        let Some(end) = known.into_iter().flatten().reduce(f64::min) else {
            return 0.0;
        };
        (end - 0.5 / rate(fps)).max(0.0)
    }

    /// Where frame `index` is read: halfway through it, clear of rounding at
    /// its edges.
    pub fn middle(index: i64, fps: f64) -> f64 {
        (index as f64 + 0.5) / rate(fps)
    }

    /// The frame showing at `seconds`.
    pub fn index(seconds: f64, fps: f64) -> i64 {
        (seconds.max(0.0) * rate(fps) + 1e-6).floor() as i64
    }

    pub fn clamp(time: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
        time.max(0.0).min(last(duration, duration_ms, fps))
    }

    /// Where a video paused while playing stands: the middle of the frame
    /// showing at `seconds`, within the frames that can be marked.
    pub fn paused(seconds: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
        clamp(middle(index(seconds, fps), fps), duration, duration_ms, fps)
    }

    /// Where Play starts: where the owner stands, or from the start once on the last frame.
    pub fn play_start(time: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
        let end = last(duration, duration_ms, fps);
        if end <= 0.0 {
            return time.max(0.0);
        }
        if time >= end - 0.5 / rate(fps) {
            0.0
        } else {
            time.max(0.0)
        }
    }

    /// Times to read an exact frame at: the one asked, then up to `tries` frames before it.
    pub fn attempts(time: f64, fps: f64, tries: u32) -> Vec<f64> {
        let frame = 1.0 / rate(fps);
        let mut out: Vec<f64> = Vec::new();
        for attempt in 0..=tries {
            let at = (time - attempt as f64 * frame).max(0.0);
            if out.last() != Some(&at) {
                out.push(at);
            }
        }
        out
    }
}
