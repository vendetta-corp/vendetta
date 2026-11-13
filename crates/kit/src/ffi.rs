//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from
//! them). Offsets into text count UTF-8 bytes.
use crate::{commands, fold, markdown, mentions};

#[uniffi::export]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

/// A project colour's name, as both apps show it.
#[uniffi::export]
pub fn project_color_name(color: u32) -> String {
    crate::canvas::project_color_name(color).to_owned()
}

#[uniffi::export]
pub fn speakable(markdown: String) -> String {
    crate::speakable::speakable(&markdown)
}

/// One tool-call line's tool and what it was given.
#[derive(uniffi::Record)]
pub struct ToolCallParts {
    pub name: String,
    pub detail: Option<String>,
}

/// One tool-call line (`⏺ Bash(cargo test)`) as its parts; none for any other line.
#[uniffi::export]
pub fn tool_call_line(line: String) -> Option<ToolCallParts> {
    markdown::tool_call(&line).map(|(name, detail)| ToolCallParts { name, detail })
}

/// What a tool does, by its name, for its icon.
#[uniffi::export]
pub fn tool_kind(name: String) -> markdown::ToolKind {
    markdown::tool_kind(&name)
}

/// The text without its tool-call lines; empty when it held only those.
#[uniffi::export]
pub fn without_tool_calls(text: String) -> String {
    markdown::without_tool_calls(&text)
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

/// The text as a search compares it: without case or diacritics.
#[uniffi::export]
pub fn fold_text(text: String) -> String {
    fold::fold(&text)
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

/// An owner message's text as shown and its mention links, as JSON
/// `{text, mentions}`; none when it has no references block.
#[uniffi::export]
pub fn mention_shown(text: String) -> Option<String> {
    mentions::shown(&text)
        .map(|(text, links)| serde_json::json!({"text": text, "mentions": links}).to_string())
}

/// A queued owner message with its shown text edited: the edit with the
/// references block's lines for the names it still has.
#[uniffi::export]
pub fn mention_edited(queued: String, edited: String) -> String {
    mentions::edited(&queued, &edited)
}

/// A team update as the apps show it, as Markdown; none when the text is not one.
#[uniffi::export]
pub fn team_shown(text: String) -> Option<String> {
    crate::team::shown(&text)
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

// MARK: Names, sharing, and providers.

use crate::{names, providers};

#[uniffi::export]
pub fn name_machine(typed: String) -> Option<String> {
    names::machine_name(&typed)
}

#[uniffi::export]
pub fn name_display_problem(name: String) -> Option<String> {
    names::display_name_problem(&name).map(str::to_owned)
}

#[uniffi::export]
pub fn name_instance_problem(name: String) -> Option<String> {
    names::instance_name_problem(&name).map(str::to_owned)
}

#[uniffi::export]
pub fn name_clone(url: String) -> String {
    names::clone_name(&url)
}

#[uniffi::export]
pub fn name_shared_with(names_: Vec<String>) -> Option<String> {
    let list: Vec<&str> = names_.iter().map(String::as_str).collect();
    names::shared_with(&list)
}

#[uniffi::export]
pub fn provider_status_line(
    status: String,
    account: Option<String>,
    detail: Option<String>,
) -> String {
    providers::status_line(&status, account.as_deref(), detail.as_deref())
}

#[uniffi::export]
pub fn provider_person_line(
    name: String,
    status: String,
    account: Option<String>,
    detail: Option<String>,
) -> String {
    providers::person_line(&name, &status, account.as_deref(), detail.as_deref())
}

fn strs(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

#[uniffi::export]
pub fn provider_known_actions(actions: Vec<String>) -> Vec<String> {
    providers::known_actions(&strs(&actions))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[uniffi::export]
pub fn provider_buttons(origin: String, actions: Vec<String>, showing_flow: bool) -> Vec<String> {
    providers::buttons(&origin, &strs(&actions), showing_flow)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[uniffi::export]
pub fn provider_switch_on(actions: Vec<String>, status: String) -> Option<bool> {
    providers::switch_on(&strs(&actions), &status)
}

/// A connect flow: `kind` is `device_code`, `open_url`, `secret`, or `unknown`.
#[derive(uniffi::Record)]
pub struct KitFlow {
    pub kind: String,
    pub code: Option<String>,
    pub url: Option<String>,
    pub expires_ms: Option<i64>,
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub help_url: Option<String>,
}

#[uniffi::export]
pub fn provider_flow(flow: KitFlow) -> KitFlow {
    let read = providers::flow(&providers::FlowIn {
        kind: &flow.kind,
        code: flow.code.as_deref(),
        url: flow.url.as_deref(),
        expires_ms: flow.expires_ms,
        label: flow.label.as_deref(),
        placeholder: flow.placeholder.as_deref(),
        help_url: flow.help_url.as_deref(),
    });
    let empty = |kind: &str| KitFlow {
        kind: kind.to_owned(),
        code: None,
        url: None,
        expires_ms: None,
        label: None,
        placeholder: None,
        help_url: None,
    };
    match read {
        providers::Flow::DeviceCode {
            code,
            url,
            expires_ms,
        } => KitFlow {
            code: Some(code),
            url: Some(url),
            expires_ms,
            ..empty("device_code")
        },
        providers::Flow::OpenUrl { url, expires_ms } => KitFlow {
            url: Some(url),
            expires_ms,
            ..empty("open_url")
        },
        providers::Flow::Secret {
            label,
            placeholder,
            help_url,
        } => KitFlow {
            label: Some(label),
            placeholder,
            help_url,
            ..empty("secret")
        },
        providers::Flow::Unknown => empty("unknown"),
    }
}

#[uniffi::export]
pub fn provider_expiry(expires_ms: Option<i64>, now_ms: f64) -> Option<String> {
    providers::expiry(expires_ms, now_ms)
}

#[uniffi::export]
pub fn provider_project_source(
    status: String,
    name: String,
    kinds: Vec<String>,
    labels: Vec<Option<String>>,
) -> Option<String> {
    let offers: Vec<(&str, Option<&str>)> = kinds
        .iter()
        .map(String::as_str)
        .zip(labels.iter().map(Option::as_deref))
        .collect();
    providers::project_source(&status, &name, &offers).map(str::to_owned)
}

#[uniffi::export]
pub fn provider_entry_status(status: String) -> Option<String> {
    providers::entry_status(&status).map(str::to_owned)
}

#[uniffi::export]
pub fn provider_entry_detail(status: String, detail: Option<String>) -> Option<String> {
    providers::entry_detail(&status, detail.as_deref()).map(str::to_owned)
}

#[uniffi::export]
pub fn provider_entry_switch(actions: Vec<String>, everyone: bool) -> Option<bool> {
    providers::entry_switch(&strs(&actions), everyone)
}

#[uniffi::export]
pub fn provider_entry_everyone(actions: Vec<String>) -> Option<bool> {
    providers::entry_everyone(&strs(&actions))
}

#[derive(uniffi::Record)]
pub struct KitEntryGroup {
    pub title: Option<String>,
    pub rows: Vec<u32>,
}

/// Rows as their titles, subtitles, and details in parallel.
#[uniffi::export]
pub fn provider_entry_groups(
    titles: Vec<String>,
    subtitles: Vec<Option<String>>,
    details: Vec<Option<String>>,
    query: String,
) -> Vec<KitEntryGroup> {
    let rows: Vec<providers::EntryIn> = titles
        .iter()
        .zip(&subtitles)
        .zip(&details)
        .map(|((title, subtitle), detail)| providers::EntryIn {
            title,
            subtitle: subtitle.as_deref(),
            detail: detail.as_deref(),
            status: "",
            actions: &[],
            everyone: false,
        })
        .collect();
    providers::entry_groups(&rows, &query)
        .into_iter()
        .map(|(title, rows)| KitEntryGroup {
            title,
            rows: rows.into_iter().map(|i| i as u32).collect(),
        })
        .collect()
}

#[uniffi::export]
pub fn provider_reload_summary(states: Vec<String>) -> String {
    providers::reload_summary(&strs(&states))
}

/// "12s", "1m 20s", "1h 3m".
#[uniffi::export]
pub fn elapsed_text(seconds: f64) -> String {
    crate::models::elapsed_text(seconds)
}

#[uniffi::export]
pub fn timer_clock(seconds: i64) -> String {
    crate::models::timer_clock(seconds)
}

#[uniffi::export]
pub fn timer_widest(seconds: i64) -> String {
    crate::models::timer_widest(seconds)
}

/// An origin card's label: a lead, and the sender's name after it.
#[derive(uniffi::Record)]
pub struct KitOriginLabel {
    pub lead: String,
    pub name: Option<String>,
}

/// `kind` as the wire names it; one the kit does not know reads as an agent's.
#[uniffi::export]
pub fn origin_label(kind: String, name: Option<String>) -> KitOriginLabel {
    let (lead, name) = crate::models::origin_label(&crate::models::origin(&kind, name));
    KitOriginLabel { lead, name }
}

#[uniffi::export]
pub fn sharing_composer_note(by: String, linked: bool) -> Option<String> {
    crate::sharing::composer_note(&by, linked)
}

#[uniffi::export]
pub fn sharing_state_note(by: String, linked: bool) -> Option<String> {
    crate::sharing::shared_state_note(&by, linked)
}

#[uniffi::export]
pub fn sharing_accessibility(by: String, linked: bool) -> String {
    crate::sharing::shared_accessibility(&by, linked)
}

#[uniffi::export]
pub fn sharing_peer_state_label(state: String) -> String {
    crate::sharing::peer_state_label(&state).to_owned()
}

#[uniffi::export]
pub fn sharing_job_title(kind: String, target: String) -> String {
    crate::sharing::job_title(&kind, &target)
}

/// A job step as the app lists it: its words, and `done`, `running`, `failed`, or `waiting`.
#[derive(uniffi::Record)]
pub struct KitJobStep {
    pub title: String,
    pub status: String,
}

#[uniffi::export]
pub fn sharing_job_steps(
    steps: Vec<String>,
    labels: Vec<String>,
    step: Option<String>,
    state: String,
) -> Vec<KitJobStep> {
    let (steps, labels) = (strs(&steps), strs(&labels));
    crate::sharing::job_steps(&steps, step.as_deref(), &state)
        .into_iter()
        .enumerate()
        .map(|(index, status)| KitJobStep {
            title: crate::sharing::step_label(&steps, &labels, index).to_owned(),
            status: status.name().to_owned(),
        })
        .collect()
}

#[uniffi::export]
pub fn sharing_instance_status(
    worker_running: bool,
    linked: bool,
    current: bool,
    state: String,
) -> String {
    crate::sharing::instance_status(worker_running, linked, current, &state)
}

#[uniffi::export]
pub fn sharing_address_shown(state: String, note: String) -> String {
    crate::sharing::address_shown(&state, &note)
}

#[uniffi::export]
pub fn sharing_name_taken(typed: String, taken: Vec<String>) -> bool {
    crate::sharing::person_name_taken(&typed, &strs(&taken))
}

#[uniffi::export]
pub fn machine_state_label(state: String) -> String {
    crate::sharing::container_state_label(&state).to_owned()
}

#[uniffi::export]
pub fn machine_change_label(change: String) -> String {
    crate::sharing::machine_change_label(&change).to_owned()
}

#[uniffi::export]
pub fn machine_change_settled(change: String, state: String) -> bool {
    crate::sharing::machine_change_settled(&change, &state)
}

#[uniffi::export]
pub fn machine_shown_state(state: String, change: Option<String>) -> String {
    crate::sharing::machine_shown_state(&state, change.as_deref()).to_owned()
}

#[uniffi::export]
pub fn machine_shown_error(
    state: String,
    error: Option<String>,
    change: Option<String>,
) -> Option<String> {
    crate::sharing::machine_shown_error(&state, error.as_deref(), change.as_deref())
        .map(str::to_owned)
}

/// What the machine panel offers in a state.
#[derive(uniffi::Record)]
pub struct KitMachineOffers {
    pub start: bool,
    pub stop: bool,
    pub fetch: bool,
}

#[uniffi::export]
pub fn machine_offers(state: String) -> KitMachineOffers {
    let (start, stop, fetch) = crate::sharing::machine_offers(&state);
    KitMachineOffers { start, stop, fetch }
}

#[uniffi::export]
pub fn machine_origin_label(origin: String) -> String {
    crate::sharing::container_origin_label(&origin).to_owned()
}

#[uniffi::export]
pub fn machine_folder_name(path: String) -> String {
    crate::sharing::folder_name(&path).to_owned()
}

#[uniffi::export]
pub fn sharing_plain_job_failure(kind: String, error: Option<String>) -> String {
    crate::sharing::plain_job_failure(&kind, error.as_deref().unwrap_or("")).to_owned()
}

/// Simple mode's confirmation of updating a machine.
#[derive(uniffi::Record)]
pub struct KitConfirm {
    pub title: String,
    pub message: String,
    pub button: String,
}

#[uniffi::export]
pub fn machine_update_confirm(project: String, running: bool) -> KitConfirm {
    let (title, message, button) = crate::sharing::machine_update_confirm(&project, running);
    KitConfirm {
        title,
        message,
        button: button.to_owned(),
    }
}

#[uniffi::export]
pub fn login_target_title(id: String, person: Option<String>, machine: Option<String>) -> String {
    crate::sharing::login_target_title(&id, person.as_deref(), machine.as_deref())
}

#[uniffi::export]
pub fn login_state_label(state: String) -> String {
    crate::sharing::login_state_label(&state)
}

#[uniffi::export]
pub fn login_usage(requests: i64, input: i64, output: i64) -> Option<String> {
    crate::sharing::login_usage(requests, input, output)
}

#[uniffi::export]
pub fn login_source_line(
    unavailable: bool,
    present: Option<bool>,
    expires_ms: Option<i64>,
    refreshed_ms: Option<i64>,
    refresh: Option<String>,
    now_ms: i64,
) -> String {
    let source = crate::sharing::LoginSource {
        unavailable,
        present,
        expires_ms,
        refreshed_ms,
        refresh: refresh.as_deref(),
    };
    crate::sharing::login_source_line(&source, now_ms)
}

#[uniffi::export]
pub fn words_tokens(count: i64) -> String {
    crate::words::tokens(count)
}

#[uniffi::export]
pub fn words_countdown(at_ms: i64, now_ms: i64) -> String {
    crate::words::countdown(at_ms, now_ms)
}

#[uniffi::export]
pub fn words_ago(ms: i64, now_ms: i64) -> String {
    crate::words::ago(ms, now_ms)
}

#[uniffi::export]
pub fn words_deletes_in(deletes_ms: i64, now_ms: i64) -> String {
    crate::words::deletes_in(deletes_ms, now_ms)
}

/// One timed line of a subtitle track.
#[derive(uniffi::Record)]
pub struct KitCue {
    pub number: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

impl From<KitCue> for crate::subtitles::Cue {
    fn from(c: KitCue) -> Self {
        crate::subtitles::Cue {
            number: c.number,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            text: c.text,
        }
    }
}

/// A rough length for new wording: seconds it takes, the cue's own, and whether it is long.
#[derive(uniffi::Record)]
pub struct KitHint {
    pub estimate: f64,
    pub own: Option<f64>,
    pub long: bool,
    pub text: String,
}

fn kit_hint(hint: crate::subtitles::Hint) -> KitHint {
    KitHint {
        text: crate::subtitles::hint_text(&hint),
        estimate: hint.estimate,
        own: hint.own,
        long: hint.long,
    }
}

#[uniffi::export]
pub fn subtitle_parse(text: String) -> Option<Vec<KitCue>> {
    crate::subtitles::parse_vtt(&text).map(|cues| {
        cues.into_iter()
            .map(|c| KitCue {
                number: c.number,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: c.text,
            })
            .collect()
    })
}

#[uniffi::export]
pub fn subtitle_hint(cue: KitCue, text: String) -> Option<KitHint> {
    crate::subtitles::hint(&cue.into(), &text).map(kit_hint)
}

#[uniffi::export]
pub fn subtitle_added_hint(text: String, cues: Vec<KitCue>) -> Option<KitHint> {
    let cues: Vec<crate::subtitles::Cue> = cues.into_iter().map(Into::into).collect();
    crate::subtitles::added_hint(&text, &cues).map(kit_hint)
}

#[uniffi::export]
pub fn subtitle_normalized(text: String) -> String {
    crate::subtitles::normalized(&text)
}

#[uniffi::export]
pub fn subtitle_track_title(label: String, language: Option<String>) -> String {
    crate::subtitles::track_title(&label, language.as_deref())
}

fn cue_edit(edit: Option<&str>) -> Option<muxscope_app_wire::CueEdit> {
    serde_json::from_value(serde_json::Value::from(edit?)).ok()
}

fn edit_name(edit: Option<muxscope_app_wire::CueEdit>) -> Option<String> {
    serde_json::to_value(edit?)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

/// What a cue mark does: `change`, `remove`, or none for a note alone, and its wording.
#[derive(uniffi::Record)]
pub struct KitCueChange {
    pub edit: Option<String>,
    pub suggest: Option<String>,
}

#[uniffi::export]
pub fn subtitle_cue_change(
    edit: Option<String>,
    cue_text: String,
    text: String,
    note: String,
    spoken: bool,
) -> Option<KitCueChange> {
    crate::subtitles::cue_change(cue_edit(edit.as_deref()), &cue_text, &text, &note, spoken).map(
        |change| KitCueChange {
            edit: edit_name(change.edit),
            suggest: change.suggest,
        },
    )
}

/// One cue mark's problem: the mark and its video as the wire has them, in JSON.
#[uniffi::export]
pub fn subtitle_cue_problem(
    mark: String,
    blob: String,
    cues: Option<Vec<KitCue>>,
    spoken: bool,
) -> Option<String> {
    let mark = serde_json::from_str(&mark).ok()?;
    let blob = serde_json::from_str(&blob).ok()?;
    let cues: Option<Vec<crate::subtitles::Cue>> =
        cues.map(|list| list.into_iter().map(Into::into).collect());
    crate::subtitles::cue_problem(&mark, &blob, cues.as_deref(), spoken)
}

/// Across the send: the marks and media as the wire has them, and the loaded
/// cues by track (`subtitles::Cue`s), in JSON.
#[uniffi::export]
pub fn subtitle_send_problem(marks: String, media: String, cues: String) -> Option<String> {
    let (marks, media, cues) = crate::subtitles::read_send(&marks, &media, &cues)?;
    crate::subtitles::send_problem(&marks, &media, &cues)
}

#[uniffi::export]
pub fn subtitle_rendered_bytes(marks: String, media: String, cues: String) -> u32 {
    crate::subtitles::read_send(&marks, &media, &cues).map_or(0, |(marks, media, cues)| {
        crate::subtitles::rendered_bytes(&marks, &media, &cues) as u32
    })
}

#[uniffi::export]
pub fn subtitle_cue_heading(
    edit: Option<String>,
    cue: u32,
    role: Option<String>,
    at_ms: Option<i64>,
) -> String {
    let role = role.and_then(|role| serde_json::from_value(serde_json::Value::from(role)).ok());
    crate::subtitles::cue_heading(cue_edit(edit.as_deref()), cue, role, at_ms)
}

#[uniffi::export]
pub fn subtitle_cue_words(
    edit: Option<String>,
    current: Option<String>,
    suggest: Option<String>,
) -> Option<String> {
    crate::subtitles::cue_words(
        cue_edit(edit.as_deref()),
        current.as_deref(),
        suggest.as_deref(),
    )
}

#[uniffi::export]
pub fn subtitle_role_words(role: Option<String>) -> String {
    let role = role.and_then(|role| serde_json::from_value(serde_json::Value::from(role)).ok());
    crate::subtitles::role_words(role).to_owned()
}

#[uniffi::export]
pub fn cron_words(cron: String) -> String {
    crate::files::cron_words(&cron)
}

#[uniffi::export]
pub fn declared_line(paused: bool, failed: Option<String>) -> Option<String> {
    crate::files::declared_line(paused, failed.as_deref())
}

fn wire_name<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::from(name)).ok()
}

#[uniffi::export]
pub fn file_state_label(state: String) -> String {
    wire_name(&state)
        .map_or("Not trusted", crate::files::file_state_label)
        .to_owned()
}

#[uniffi::export]
pub fn declared_state_label(state: String) -> String {
    wire_name(&state)
        .map_or("Not trusted", crate::files::declared_state_label)
        .to_owned()
}

#[uniffi::export]
pub fn declared_reason_label(reason: String) -> String {
    crate::files::reason_label(&reason).to_owned()
}

/// A declared agent's state with why the worker says.
#[uniffi::export]
pub fn declared_detail(state: String, reason: Option<String>) -> String {
    let label = declared_state_label(state);
    match reason {
        Some(reason) => format!("{label} · {}", crate::files::reason_label(&reason)),
        None => label,
    }
}

/// What a declared agent runs with: its provider, model, effort, and whether it leads a team.
#[uniffi::export]
pub fn declared_setup(
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    manages: bool,
) -> String {
    let mut parts = vec![provider];
    parts.extend(model);
    parts.extend(effort);
    if manages {
        parts.push("manages a team".to_owned());
    }
    parts.join(" · ")
}

/// A file schedule's run, when, and target, in words.
#[derive(uniffi::Record)]
pub struct KitScheduleWords {
    pub run: String,
    pub when: String,
    pub target: String,
}

/// A schedule a project file declares, as the wire has it.
#[derive(uniffi::Record)]
pub struct KitFileSchedule {
    pub id: String,
    pub cron: Option<String>,
    pub at: Option<String>,
    pub timezone: Option<String>,
    pub agent: Option<String>,
    pub provider: String,
    pub reuse: bool,
    pub cwd: Option<String>,
}

#[uniffi::export]
pub fn file_schedule_words(schedule: KitFileSchedule) -> KitScheduleWords {
    let schedule = muxscope_app_wire::FileSchedule {
        id: schedule.id,
        cron: schedule.cron,
        at: schedule.at,
        timezone: schedule.timezone,
        agent: schedule.agent,
        provider: schedule.provider,
        reuse: schedule.reuse,
        cwd: schedule.cwd,
    };
    KitScheduleWords {
        run: crate::files::schedule_run(&schedule),
        when: crate::files::schedule_when(&schedule),
        target: crate::files::schedule_target(&schedule),
    }
}

/// A file need's tag and what a screen reader says of it: `trust`, `invalid`, or `approval`.
#[uniffi::export]
pub fn file_need_words(need: String) -> Vec<String> {
    let need: Option<crate::files::Need> = wire_name(&need);
    need.map_or_else(Vec::new, |need| {
        vec![need.tag().to_owned(), need.spoken().to_owned()]
    })
}

/// What both apps show of a project file, worked out once.
#[derive(uniffi::Record)]
pub struct KitFileView {
    pub state_line: String,
    pub note: String,
    /// `trust`, `invalid`, or `approval`.
    pub need: Option<String>,
    pub need_tag: Option<String>,
    pub need_spoken: Option<String>,
    pub trust_summary: Vec<String>,
    /// Each agent's run and the team it joins, in the file's order.
    pub agent_runs: Vec<String>,
    pub pending: Vec<KitPendingWords>,
}

#[derive(uniffi::Record)]
pub struct KitPendingWords {
    pub label: String,
    pub run: String,
    pub summary: String,
}

/// `file` is a `ProjectFile` as the wire has it, in JSON.
#[uniffi::export]
pub fn file_view(file: String) -> Option<KitFileView> {
    let file: muxscope_app_wire::ProjectFile = serde_json::from_str(&file).ok()?;
    let view = crate::files::view(&file);
    Some(KitFileView {
        state_line: view.state_line,
        note: view.note.to_owned(),
        need: view
            .need
            .and_then(|need| serde_json::to_value(need).ok())
            .and_then(|v| v.as_str().map(str::to_owned)),
        need_tag: view.need.map(|need| need.tag().to_owned()),
        need_spoken: view.need.map(|need| need.spoken().to_owned()),
        trust_summary: view.trust_summary,
        agent_runs: view.agents.into_iter().map(|a| a.run).collect(),
        pending: view
            .pending
            .into_iter()
            .map(|p| KitPendingWords {
                label: p.label,
                run: p.run,
                summary: p.summary,
            })
            .collect(),
    })
}

/// The dashboard's lanes for the overview as the server sent it and a filter
/// `{projects, providers, query}`, as JSON (`dashboard::Dashboard`).
#[uniffi::export]
pub fn dashboard_lanes(overview: String, filter: String) -> String {
    crate::dashboard::lanes_json(&overview, &filter)
}

#[uniffi::export]
pub fn schedule_run_label(status: String) -> String {
    crate::schedules::run_label(&status)
}

#[uniffi::export]
pub fn schedule_target_label(target: String) -> String {
    crate::schedules::target_label(&target).to_owned()
}

#[uniffi::export]
pub fn schedule_target_providers(target: String) -> Vec<String> {
    crate::schedules::target_providers(&target)
        .iter()
        .map(|p| (*p).to_owned())
        .collect()
}

/// `schedules` `list` read: whether the scheduler runs, and its schedules
/// (`schedules::Schedule`s) as JSON, by title.
#[uniffi::export]
pub fn schedules_read(json: String) -> String {
    let value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    let (running, list) = crate::schedules::status(&value);
    serde_json::json!({"running": running, "schedules": list}).to_string()
}

/// A schedule's runs (`schedules::Run`s), newest first, as JSON.
#[uniffi::export]
pub fn schedule_runs_read(json: String) -> String {
    let value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    serde_json::to_string(&crate::schedules::runs(&value)).unwrap_or_default()
}

#[uniffi::export]
pub fn task_status_label(status: String) -> String {
    crate::tasks::status_label(&status).to_owned()
}

#[uniffi::export]
pub fn task_priority_label(priority: String) -> String {
    crate::tasks::priority_label(&priority).to_owned()
}

/// What ordering reads of a task.
#[derive(uniffi::Record)]
pub struct KitTaskKey {
    pub overdue: bool,
    pub due_ms: Option<i64>,
    pub priority: String,
    pub title: String,
}

#[uniffi::export]
pub fn task_order(tasks: Vec<KitTaskKey>) -> Vec<u32> {
    let keys: Vec<crate::tasks::TaskKey> = tasks
        .iter()
        .map(|t| crate::tasks::TaskKey {
            overdue: t.overdue,
            due_ms: t.due_ms,
            priority: &t.priority,
            title: &t.title,
        })
        .collect();
    crate::tasks::order(&keys)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

#[uniffi::export]
pub fn instant_parse(text: String) -> Option<i64> {
    crate::clock::parse(&text)
}

#[uniffi::export]
pub fn instant_stamp(ms: i64) -> String {
    crate::clock::stamp(ms)
}

#[uniffi::export]
pub fn words_provider_name(provider: String) -> String {
    crate::words::provider_name(&provider)
}

#[uniffi::export]
pub fn words_plan_name(plan: String) -> String {
    crate::words::plan_name(&plan)
}

/// What the chat list reads of a chat.
#[derive(uniffi::Record)]
pub struct KitTreeTopic {
    pub id: String,
    pub title: String,
    pub state: String,
    pub group: Option<String>,
    pub master: bool,
    /// Its managers' chats, oldest first.
    pub managers: Vec<String>,
    pub activity: i64,
    pub declared: bool,
}

/// A row: a chat by its index in the topics given, and how deep in teams it is.
#[derive(uniffi::Record)]
pub struct KitTreeRow {
    pub topic: u32,
    pub depth: u32,
}

#[derive(uniffi::Record)]
pub struct KitTreeSection {
    pub id: String,
    pub title: String,
    pub rows: Vec<KitTreeRow>,
}

#[derive(uniffi::Record)]
pub struct KitTree {
    pub master: Option<u32>,
    pub sections: Vec<KitTreeSection>,
}

/// A project group's ID and the title its section shows.
#[derive(uniffi::Record)]
pub struct KitGroup {
    pub id: String,
    pub title: String,
}

fn tree_topics(topics: &[KitTreeTopic]) -> Vec<crate::tree::TreeTopic<'_>> {
    topics
        .iter()
        .map(|t| crate::tree::TreeTopic {
            id: &t.id,
            title: &t.title,
            state: crate::models::AgentState::parse(&t.state),
            group: t.group.as_deref(),
            master: t.master,
            managers: t.managers.iter().map(String::as_str).collect(),
            activity: t.activity,
            declared: t.declared,
        })
        .collect()
}

fn kit_rows(rows: &[crate::tree::Row]) -> Vec<KitTreeRow> {
    rows.iter()
        .map(|r| KitTreeRow {
            topic: r.topic as u32,
            depth: r.depth,
        })
        .collect()
}

fn tree_rows(rows: &[KitTreeRow]) -> Vec<crate::tree::Row> {
    rows.iter()
        .map(|r| crate::tree::Row {
            topic: r.topic as usize,
            depth: r.depth,
        })
        .collect()
}

fn kit_tree(tree: crate::tree::Tree) -> KitTree {
    KitTree {
        master: tree.master.map(|m| m as u32),
        sections: tree
            .sections
            .into_iter()
            .map(|s| KitTreeSection {
                rows: kit_rows(&s.rows),
                id: s.id,
                title: s.title,
            })
            .collect(),
    }
}

/// The chats by project, as the list shows them; `project` keeps one project's
/// chats and their teams.
#[uniffi::export]
pub fn tree_build(
    topics: Vec<KitTreeTopic>,
    groups: Vec<KitGroup>,
    filter: String,
    exited: bool,
    starting: Vec<String>,
    project: Option<String>,
) -> KitTree {
    let list = tree_topics(&topics);
    let groups: Vec<(&str, &str)> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.title.as_str()))
        .collect();
    let starting = strs(&starting);
    let query = crate::tree::Query {
        filter: &filter,
        exited,
        starting: &starting,
        project: project.as_deref(),
    };
    kit_tree(crate::tree::tree(&list, &groups, &query))
}

/// Which chats Mark as Read covers, by ID, each once: each of `chats` with its
/// team at any depth, and each of `projects` as entering it shows it.
#[uniffi::export]
pub fn tree_read_covers(
    topics: Vec<KitTreeTopic>,
    groups: Vec<KitGroup>,
    chats: Vec<String>,
    projects: Vec<String>,
) -> Vec<String> {
    let list = tree_topics(&topics);
    let groups: Vec<(&str, &str)> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.title.as_str()))
        .collect();
    crate::tree::read_covers(&list, &groups, &strs(&chats), &strs(&projects))
        .into_iter()
        .map(|i| topics[i].id.clone())
        .collect()
}

/// Pinned projects and chats first; `ids` are the chats' IDs by the rows' indexes.
#[uniffi::export]
pub fn tree_arrange(
    tree: KitTree,
    ids: Vec<String>,
    projects: Vec<String>,
    chats: Vec<String>,
) -> KitTree {
    let topics: Vec<crate::tree::TreeTopic> = ids
        .iter()
        .map(|id| crate::tree::TreeTopic {
            id,
            title: "",
            state: crate::models::AgentState::Unknown,
            group: None,
            master: false,
            managers: Vec::new(),
            activity: 0,
            declared: false,
        })
        .collect();
    let tree = crate::tree::Tree {
        master: tree.master.map(|m| m as usize),
        sections: tree
            .sections
            .into_iter()
            .map(|s| crate::tree::Section {
                rows: tree_rows(&s.rows),
                id: s.id,
                title: s.title,
            })
            .collect(),
    };
    kit_tree(crate::tree::arrange(
        &tree,
        &topics,
        &strs(&projects),
        &strs(&chats),
    ))
}

fn titled(titles: &[String]) -> Vec<crate::tree::TreeTopic<'_>> {
    titles
        .iter()
        .map(|title| crate::tree::TreeTopic {
            id: "",
            title,
            state: crate::models::AgentState::Unknown,
            group: None,
            master: false,
            managers: Vec::new(),
            activity: 0,
            declared: false,
        })
        .collect()
}

/// The rows whose titles hold `query`, each team kept whole under a match.
#[uniffi::export]
pub fn tree_matching(rows: Vec<KitTreeRow>, titles: Vec<String>, query: String) -> Vec<KitTreeRow> {
    kit_rows(&crate::tree::matching(
        &tree_rows(&rows),
        &titled(&titles),
        &query,
    ))
}

/// Whether a title holds the query, ignoring case.
#[uniffi::export]
pub fn tree_title_matches(title: String, query: String) -> bool {
    crate::tree::title_matches(&title, &query)
}

/// A project page's teams: the live ones, then those that ended, each whole.
#[derive(uniffi::Record)]
pub struct KitLiveAndEnded {
    pub live: Vec<KitTreeRow>,
    pub ended: Vec<KitTreeRow>,
}

/// `alive` says, by the rows' topic indexes, whose agent runs or is declared.
#[uniffi::export]
pub fn tree_live_and_ended(rows: Vec<KitTreeRow>, alive: Vec<bool>) -> KitLiveAndEnded {
    let topics: Vec<crate::tree::TreeTopic> = alive
        .iter()
        .map(|alive| crate::tree::TreeTopic {
            id: "",
            title: "",
            state: if *alive {
                crate::models::AgentState::Running
            } else {
                crate::models::AgentState::Exited
            },
            group: None,
            master: false,
            managers: Vec::new(),
            activity: 0,
            declared: false,
        })
        .collect();
    let (live, ended) = crate::tree::live_and_ended(&tree_rows(&rows), &topics, &[]);
    KitLiveAndEnded {
        live: kit_rows(&live),
        ended: kit_rows(&ended),
    }
}

/// Simple mode's chats of a section: each once, newest first, and which
/// show before "Show N more".
#[derive(uniffi::Record)]
pub struct KitSimpleChats {
    pub chats: Vec<u32>,
    pub shown: Vec<bool>,
}

/// `activity` and `states` by the rows' topic indexes.
#[uniffi::export]
pub fn tree_simple(
    rows: Vec<KitTreeRow>,
    activity: Vec<i64>,
    states: Vec<String>,
    expanded: bool,
) -> KitSimpleChats {
    let topics: Vec<crate::tree::TreeTopic> = activity
        .iter()
        .zip(&states)
        .map(|(activity, state)| crate::tree::TreeTopic {
            id: "",
            title: "",
            state: crate::models::AgentState::parse(state),
            group: None,
            master: false,
            managers: Vec::new(),
            activity: *activity,
            declared: false,
        })
        .collect();
    let chats = crate::tree::simple_chats(&tree_rows(&rows), &topics);
    let shown_states: Vec<crate::models::AgentState> =
        chats.iter().map(|c| topics[*c].state).collect();
    KitSimpleChats {
        shown: crate::tree::simple_shown(&shown_states, expanded, crate::tree::SIMPLE_LIMIT),
        chats: chats.into_iter().map(|c| c as u32).collect(),
    }
}

/// What a page's viewer reads of one agent message after the sent one.
#[derive(uniffi::Record)]
pub struct KitReplyFacts {
    pub skip: bool,
    pub format: String,
    pub responses: Vec<String>,
    pub thinking: Vec<u32>,
}

/// What the agent made of a page's send: `waiting`, `working` with its line,
/// or `question` and `reply` with the reply's index.
#[derive(uniffi::Record)]
pub struct KitPageReply {
    pub kind: String,
    pub index: Option<u32>,
    pub line: Option<String>,
}

#[uniffi::export]
pub fn page_reply(replies: Vec<KitReplyFacts>) -> KitPageReply {
    let formats: Vec<crate::models::Format> = replies
        .iter()
        .map(|r| wire_name(&r.format).unwrap_or(crate::models::Format::Plain))
        .collect();
    let facts: Vec<crate::pages::ReplyFacts> = replies
        .iter()
        .zip(&formats)
        .map(|(r, format)| crate::pages::ReplyFacts {
            skip: r.skip,
            format: *format,
            responses: &r.responses,
            thinking: &r.thinking,
        })
        .collect();
    let (kind, index, line) = match crate::pages::page_reply(&facts) {
        crate::pages::PageReply::Waiting => ("waiting", None, None),
        crate::pages::PageReply::Working(line) => ("working", None, line),
        crate::pages::PageReply::Question(index) => ("question", Some(index as u32), None),
        crate::pages::PageReply::Reply(index) => ("reply", Some(index as u32), None),
    };
    KitPageReply {
        kind: kind.to_owned(),
        index,
        line,
    }
}

#[uniffi::export]
pub fn page_waiting_text(delivery: Option<String>, reason: Option<String>) -> String {
    crate::pages::waiting_text(delivery.as_deref(), reason.as_deref())
}

/// Which of Simple's chats, in their order, show before "Show N more".
#[uniffi::export]
pub fn tree_simple_shown(states: Vec<String>, expanded: bool, limit: u32) -> Vec<bool> {
    let states: Vec<crate::models::AgentState> = states
        .iter()
        .map(|s| crate::models::AgentState::parse(s))
        .collect();
    crate::tree::simple_shown(&states, expanded, limit as usize)
}
