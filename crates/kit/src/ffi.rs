//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from
//! them). Offsets into text count UTF-8 bytes.
use crate::{commands, fold, markdown, mentions};

#[uniffi::export]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

#[uniffi::export]
pub fn speakable(markdown: String) -> String {
    crate::speakable::speakable(&markdown)
}

#[uniffi::export]
pub fn markdown_blocks(text: String) -> Vec<markdown::Block> {
    markdown::blocks(&text)
}

/// Whether the text has the query, ignoring case and diacritics.
#[uniffi::export]
pub fn fold_matches(query: String, text: String) -> bool {
    fold::Matcher::new(&query).matches(&text)
}

#[uniffi::export]
pub fn mention_typing(text: String) -> Option<String> {
    mentions::typing(&text).map(str::to_owned)
}

#[uniffi::export]
pub fn mention_inserted(name: String, text: String) -> String {
    mentions::inserted(&name, &text)
}

#[uniffi::export]
pub fn mention_matches(fields: Vec<String>, term: String) -> bool {
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    mentions::matches(&fields, &term)
}

/// A mention as the kit reads it: its kind, chat topic or task ID, and name.
#[derive(uniffi::Record)]
pub struct KitMention {
    pub kind: String,
    pub id: String,
    pub name: String,
}

/// The indexes of the mentions the text names, each kind and ID once.
#[uniffi::export]
pub fn mention_references(text: String, mentions: Vec<KitMention>) -> Vec<u32> {
    let list: Vec<(&str, &str, &str)> = mentions
        .iter()
        .map(|m| (m.kind.as_str(), m.id.as_str(), m.name.as_str()))
        .collect();
    mentions::references(&text, &list)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

#[uniffi::export]
pub fn slash_typing(text: String) -> Option<String> {
    commands::typing(&text).map(str::to_owned)
}

#[uniffi::export]
pub fn slash_source_label(source: String) -> Option<String> {
    commands::source_label(&source).map(str::to_owned)
}

/// A command as the kit matches it.
#[derive(uniffi::Record)]
pub struct KitCommand {
    pub name: String,
    pub description: String,
}

/// The indexes of the matching commands, best first.
#[uniffi::export]
pub fn slash_matching(query: String, commands: Vec<KitCommand>) -> Vec<u32> {
    let list: Vec<(&str, &str)> = commands
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()))
        .collect();
    commands::matching(&query, &list)
        .into_iter()
        .map(|(index, _)| index as u32)
        .collect()
}

/// A span of text in UTF-8 bytes, `[start, end)`.
#[derive(uniffi::Record)]
pub struct KitRange {
    pub start: u32,
    pub end: u32,
}

/// Where the query shows in the name.
#[uniffi::export]
pub fn slash_matched(name: String, query: String) -> Option<KitRange> {
    commands::matched(&name, &query).map(|range| KitRange {
        start: range.start as u32,
        end: range.end as u32,
    })
}

// MARK: Canvas and marks: records of their own, as MuxscopeKit's Swift types take the plain names.

#[derive(uniffi::Record)]
pub struct KitPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(uniffi::Record)]
pub struct KitRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(uniffi::Record)]
pub struct KitCamera {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

#[derive(uniffi::Record)]
pub struct KitGlide {
    pub velocity: KitPoint,
    pub duration: f64,
    pub distance: KitPoint,
}

#[derive(uniffi::Record)]
pub struct KitCurve {
    pub from: KitPoint,
    pub control1: KitPoint,
    pub control2: KitPoint,
    pub to: KitPoint,
}

#[derive(uniffi::Record)]
pub struct KitWindow {
    pub key: String,
    pub topic: Option<String>,
    pub terminal: bool,
    pub exited: bool,
    pub cells: KitRect,
}

use crate::{canvas, marks};

impl From<KitPoint> for canvas::Point {
    fn from(p: KitPoint) -> Self {
        Self { x: p.x, y: p.y }
    }
}

impl From<canvas::Point> for KitPoint {
    fn from(p: canvas::Point) -> Self {
        Self { x: p.x, y: p.y }
    }
}

impl From<KitRect> for canvas::Rect {
    fn from(r: KitRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

impl From<canvas::Rect> for KitRect {
    fn from(r: canvas::Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

impl From<KitCamera> for canvas::Camera {
    fn from(c: KitCamera) -> Self {
        Self {
            x: c.x,
            y: c.y,
            zoom: c.zoom,
        }
    }
}

impl From<canvas::Camera> for KitCamera {
    fn from(c: canvas::Camera) -> Self {
        Self {
            x: c.x,
            y: c.y,
            zoom: c.zoom,
        }
    }
}

fn size(viewport: KitPoint) -> canvas::Size {
    canvas::Size {
        w: viewport.x,
        h: viewport.y,
    }
}

fn windows(list: Vec<KitWindow>) -> Vec<canvas::Window> {
    list.into_iter()
        .map(|w| canvas::Window {
            key: w.key,
            topic: w.topic,
            terminal: w.terminal,
            exited: w.exited,
            cells: w.cells.into(),
        })
        .collect()
}

/// `viewport` and other sizes travel as points: `x` across, `y` down.
#[uniffi::export]
pub fn camera_fit(content: KitRect, viewport: KitPoint, padding: f64, most: f64) -> KitCamera {
    canvas::Camera::fit(content.into(), size(viewport), padding, most).into()
}

#[uniffi::export]
pub fn camera_reading(rect: KitRect, area: KitRect, widest: f64) -> KitCamera {
    canvas::Camera::reading(rect.into(), area.into(), widest).into()
}

#[uniffi::export]
pub fn camera_zoomed_by(camera: KitCamera, factor: f64, kept: KitPoint, at: KitPoint) -> KitCamera {
    canvas::Camera::from(camera)
        .zoomed_by(factor, kept.into(), at.into())
        .into()
}

#[uniffi::export]
pub fn camera_between(
    from: KitCamera,
    to: KitCamera,
    anchor: KitPoint,
    progress: f64,
) -> KitCamera {
    canvas::Camera::between(from.into(), to.into(), anchor.into(), progress).into()
}

#[uniffi::export]
pub fn canvas_dot_spacing(zoom: f64) -> f64 {
    canvas::dot_spacing(zoom)
}

#[uniffi::export]
pub fn canvas_glide(
    velocity: KitPoint,
    camera: KitCamera,
    content: Option<KitRect>,
    viewport: KitPoint,
) -> Option<KitGlide> {
    canvas::Glide::new(
        velocity.into(),
        camera.into(),
        content.map(Into::into),
        size(viewport),
    )
    .map(|g| KitGlide {
        velocity: g.velocity.into(),
        duration: g.duration,
        distance: g.distance.into(),
    })
}

/// How far a glide starting at `velocity` has gone `t` seconds in.
#[uniffi::export]
pub fn canvas_glide_travel(velocity: KitPoint, t: f64) -> KitPoint {
    let glide = canvas::Glide {
        velocity: velocity.into(),
        duration: 0.0,
        distance: canvas::Point::default(),
    };
    glide.travel(t).into()
}

#[uniffi::export]
pub fn canvas_edge_route(parent: KitRect, child: KitRect, bend: f64) -> KitCurve {
    let curve = canvas::edge_route(parent.into(), child.into(), bend);
    KitCurve {
        from: curve.from.into(),
        control1: curve.control1.into(),
        control2: curve.control2.into(),
        to: curve.to.into(),
    }
}

#[uniffi::export]
pub fn canvas_tree_route(parent: KitRect, child: KitRect) -> Vec<KitPoint> {
    canvas::tree_route(parent.into(), child.into())
        .into_iter()
        .map(Into::into)
        .collect()
}

/// `zoom` is the minimap's scale.
#[uniffi::export]
pub fn canvas_map_scale(area: KitRect, size_: KitPoint, margin: f64) -> KitCamera {
    canvas::map_scale(area.into(), size(size_), margin).into()
}

#[uniffi::export]
pub fn canvas_poll_order(
    windows_: Vec<KitWindow>,
    camera: KitCamera,
    viewport: KitPoint,
    selected: Option<String>,
    limit: u32,
) -> Vec<String> {
    canvas::poll_order(
        &windows(windows_),
        camera.into(),
        size(viewport),
        selected.as_deref(),
        limit as usize,
    )
}

#[uniffi::export]
pub fn canvas_movement(
    old: Vec<KitWindow>,
    new: Vec<KitWindow>,
    camera: KitCamera,
    viewport: KitPoint,
    selected: Option<String>,
) -> Option<KitPoint> {
    canvas::movement(
        &windows(old),
        &windows(new),
        camera.into(),
        size(viewport),
        selected.as_deref(),
    )
    .map(Into::into)
}

#[uniffi::export]
pub fn canvas_bar(window_height: f64, zoom: f64) -> f64 {
    canvas::bar(window_height, zoom)
}

#[uniffi::export]
pub fn canvas_rows(content: f64, columns: i64) -> i64 {
    canvas::rows(content, columns)
}

#[uniffi::export]
pub fn canvas_picture_zoom(zoom: f64) -> Option<f64> {
    canvas::picture_zoom(zoom)
}

#[uniffi::export]
pub fn canvas_detail_region(current: Option<KitRect>, visible: KitRect) -> Option<KitRect> {
    canvas::detail_region(current.map(Into::into), visible.into()).map(Into::into)
}

fn mark_points(points: Vec<KitPoint>) -> Vec<marks::MarkPoint> {
    points
        .into_iter()
        .map(|p| marks::MarkPoint { x: p.x, y: p.y })
        .collect()
}

fn mark_rect(r: KitRect) -> marks::MarkRect {
    marks::MarkRect {
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
    }
}

fn kit_rect(r: marks::MarkRect) -> KitRect {
    KitRect {
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
    }
}

#[uniffi::export]
pub fn mark_note_length(note: String) -> u32 {
    marks::note_length(&note) as u32
}

#[uniffi::export]
pub fn mark_fitted(note: String) -> String {
    marks::fitted(&note).to_owned()
}

#[uniffi::export]
pub fn mark_has_control(note: String) -> bool {
    marks::has_control(&note)
}

#[uniffi::export]
pub fn mark_rect_clamped(rect: KitRect, minimum: f64) -> KitRect {
    kit_rect(marks::rect_clamped(mark_rect(rect), minimum))
}

#[uniffi::export]
pub fn mark_rect_valid(rect: KitRect) -> bool {
    marks::rect_valid(mark_rect(rect))
}

#[uniffi::export]
pub fn mark_stroke_valid(width: f64, points: Vec<KitPoint>) -> bool {
    marks::stroke_valid(width, &mark_points(points))
}

#[uniffi::export]
pub fn mark_stroke_bounds(width: f64, points: Vec<KitPoint>, aspect: f64) -> KitRect {
    kit_rect(marks::stroke_bounds(width, &mark_points(points), aspect))
}

#[uniffi::export]
pub fn mark_stroke_width(width: f64) -> f64 {
    marks::stroke_width(width)
}

#[uniffi::export]
pub fn mark_stroke_points(points: Vec<KitPoint>, aspect: f64) -> Vec<KitPoint> {
    marks::stroke_points(&mark_points(points), aspect)
        .into_iter()
        .map(|p| KitPoint { x: p.x, y: p.y })
        .collect()
}

#[uniffi::export]
pub fn mark_simplify(points: Vec<KitPoint>, max: u32, aspect: f64) -> Vec<KitPoint> {
    marks::simplify(&mark_points(points), max as usize, aspect)
        .into_iter()
        .map(|p| KitPoint { x: p.x, y: p.y })
        .collect()
}

#[uniffi::export]
pub fn mark_format_time(ms: i64) -> String {
    marks::format_time(ms)
}

#[uniffi::export]
pub fn mark_format_duration(ms: i64) -> String {
    marks::format_duration(ms)
}

/// `at` alone is a frame, `start` and `end` a segment; `region` is `rect` or `stroke`.
#[uniffi::export]
pub fn mark_summary(
    at: Option<i64>,
    start: Option<i64>,
    end: Option<i64>,
    region: Option<String>,
) -> String {
    marks::summary(time(at, start, end), region_kind(region.as_deref()))
}

pub(crate) fn time(
    at: Option<i64>,
    start: Option<i64>,
    end: Option<i64>,
) -> Option<marks::MarkTime> {
    match (at, start, end) {
        (Some(at), _, _) => Some(marks::MarkTime::At(at)),
        (None, Some(start), Some(end)) => Some(marks::MarkTime::Segment(start, end)),
        _ => None,
    }
}

pub(crate) fn region_kind(region: Option<&str>) -> Option<marks::RegionKind> {
    match region {
        Some("rect") => Some(marks::RegionKind::Rect),
        Some("stroke") => Some(marks::RegionKind::Stroke),
        _ => None,
    }
}

/// Each clip as (seconds, bytes).
#[uniffi::export]
pub fn mark_voice_problem(seconds: Vec<i64>, bytes: Vec<i64>, max_seconds: i64) -> Option<String> {
    let clips: Vec<(i64, i64)> = seconds.into_iter().zip(bytes).collect();
    marks::voice_problem(&clips, max_seconds)
}

#[uniffi::export]
pub fn video_frame_last(duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
    marks::frames::last(duration, duration_ms, fps)
}

#[uniffi::export]
pub fn video_frame_middle(index: i64, fps: f64) -> f64 {
    marks::frames::middle(index, fps)
}

#[uniffi::export]
pub fn video_frame_index(seconds: f64, fps: f64) -> i64 {
    marks::frames::index(seconds, fps)
}

#[uniffi::export]
pub fn video_frame_clamp(time: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
    marks::frames::clamp(time, duration, duration_ms, fps)
}

#[uniffi::export]
pub fn video_frame_paused(seconds: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
    marks::frames::paused(seconds, duration, duration_ms, fps)
}

#[uniffi::export]
pub fn video_frame_play_start(time: f64, duration: f64, duration_ms: Option<i64>, fps: f64) -> f64 {
    marks::frames::play_start(time, duration, duration_ms, fps)
}

#[uniffi::export]
pub fn video_frame_attempts(time: f64, fps: f64, tries: u32) -> Vec<f64> {
    marks::frames::attempts(time, fps, tries)
}
