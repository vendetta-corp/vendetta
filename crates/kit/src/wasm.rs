//! The web client's bindings (`web/src/kit/rust.ts` loads them), where a core
//! function cannot be exported as it is. Structured results go out as JSON
//! text; offsets into text count UTF-16 units, as JavaScript strings do.
use crate::{commands, markdown, mentions};
use std::fmt::Write;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = kitVersion)]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

/// Words and limits both apps show as they are (`constants`), as JSON.
#[wasm_bindgen(js_name = kitConstants)]
pub fn kit_constants() -> String {
    use crate::constants::*;
    serde_json::json!({
        "changedMessage": CHANGED_MESSAGE, "trustNote": TRUST_NOTE, "shareSummary": SHARE_SUMMARY,
        "onlySandboxes": ONLY_SANDBOXES, "noReply": NO_REPLY, "updateNote": UPDATE_NOTE,
        "voiceSeconds": VOICE_SECONDS, "chats": CHATS,
    })
    .to_string()
}

/// A project colour's name, as both apps show it.
/// A topic's `start` as the chat shows it, as JSON (`start::start_view`);
/// none when it cannot be read.
#[wasm_bindgen(js_name = startView)]
pub fn start_view(start: &str, now_ms: f64) -> Option<String> {
    let start = serde_json::from_str(start).ok()?;
    serde_json::to_string(&crate::start::start_view(&start, now_ms as i64)).ok()
}

/// What a chat whose agent runs an older build shows (`restart::update_label`);
/// an empty `running` is unknown.
#[wasm_bindgen(js_name = updateLabel)]
pub fn update_label(provider: &str, running: &str) -> String {
    crate::restart::update_label(
        provider,
        Some(running).filter(|running| !running.is_empty()),
    )
}

#[wasm_bindgen(js_name = restartOffersForce)]
pub fn restart_offers_force(message: &str) -> bool {
    crate::restart::offers_force(message)
}

#[wasm_bindgen(js_name = forceRestartPrompt)]
pub fn force_restart_prompt() -> String {
    crate::restart::FORCE_RESTART_PROMPT.into()
}

/// A chat's Stop control, as JSON (`stop::stop_control`); a negative
/// `stopping_ms` is none.
#[wasm_bindgen(js_name = stopControl)]
pub fn stop_control(stopping_ms: f64, now_ms: f64) -> String {
    let stopping = (stopping_ms >= 0.0).then_some(stopping_ms as i64);
    serde_json::to_string(&crate::stop::stop_control(stopping, now_ms as i64)).unwrap_or_default()
}

#[wasm_bindgen(js_name = projectColorName)]
pub fn project_color_name(color: u32) -> String {
    crate::colors::project_color_name(color).to_owned()
}

/// One tool-call line (`⏺ Bash(cargo test)`) as `[name, detail?]`; none for any other line.
#[wasm_bindgen(js_name = toolCallLine)]
pub fn tool_call_line(line: &str) -> Option<Vec<String>> {
    markdown::tool_call(line).map(|(name, detail)| std::iter::once(name).chain(detail).collect())
}

/// What a tool does, by its name, for its icon: `terminal`, `read`, `edit`, `search`, `web`, `agent`, `todo`, or `other`.
#[wasm_bindgen(js_name = toolKind)]
pub fn tool_kind(name: &str) -> String {
    markdown::tool_kind(name).name().to_owned()
}

/// A permission dialog's card as JSON, from its wire JSON; none when it is not one.
#[wasm_bindgen(js_name = approvalCard)]
pub fn approval_card(approval: &str) -> Option<String> {
    let approval = serde_json::from_str(approval).ok()?;
    serde_json::to_string(&crate::approval::card(&approval)).ok()
}

/// How a question or approval can still be answered, or why not, from its
/// wire `answerable` JSON; none while it can be answered now.
#[wasm_bindgen(js_name = answerableNote)]
pub fn answerable_note(answerable: &str) -> Option<String> {
    let answerable = serde_json::from_str(answerable).ok()?;
    crate::approval::answerable_note(Some(&answerable))
}

/// Whether a question's or approval's buttons show, from its wire `answerable`
/// JSON (none when it has none) and the chat's share: `linked` in another
/// person's chat, undefined in one's own.
#[wasm_bindgen(js_name = questionShowsButtons)]
pub fn question_shows_buttons(
    has_buttons: bool,
    answerable: Option<String>,
    shared: Option<bool>,
    approval: bool,
) -> bool {
    let answerable = answerable.and_then(|json| serde_json::from_str(&json).ok());
    crate::question::shows_buttons(has_buttons, answerable.as_ref(), shared, approval)
}

/// Where each message sits among the approvals next to it: `none`, `alone`,
/// `first`, `middle`, or `last`; the flags say which are approvals (1).
#[wasm_bindgen(js_name = approvalGroupPlaces)]
pub fn approval_group_places(approvals: &[u8]) -> Vec<String> {
    let approvals: Vec<bool> = approvals.iter().map(|flag| *flag != 0).collect();
    crate::approval::group_places(&approvals)
        .iter()
        .map(|place| {
            serde_json::to_value(place)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect()
}

#[wasm_bindgen(js_name = mentionTyping)]
pub fn mention_typing(text: &str) -> Option<String> {
    mentions::typing(text).map(str::to_owned)
}

#[wasm_bindgen(js_name = mentionMatches)]
pub fn mention_matches(fields: Vec<String>, term: &str) -> bool {
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    mentions::matches(&fields, term)
}

/// The indexes of the mentions the text names; `kinds`, `ids`, and `names` run in parallel.
#[wasm_bindgen(js_name = mentionReferences)]
pub fn mention_references(
    text: &str,
    kinds: Vec<String>,
    ids: Vec<String>,
    names: Vec<String>,
) -> Vec<u32> {
    let list: Vec<(&str, &str, &str)> = kinds
        .iter()
        .zip(&ids)
        .zip(&names)
        .map(|((kind, id), name)| (kind.as_str(), id.as_str(), name.as_str()))
        .collect();
    mentions::references(text, &list)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

/// What the composer says while a message in a shared chat names a person.
#[wasm_bindgen(js_name = noteWarning)]
pub fn note_warning() -> String {
    mentions::NOTE_WARNING.to_owned()
}

/// The people of a shared chat a message names, as indexes into `names`.
#[wasm_bindgen(js_name = notePeopleNamed)]
pub fn note_people_named(text: &str, names: Vec<String>) -> Vec<u32> {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    mentions::people_named(text, &names)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

/// A note's heading, from its `note` JSON: "Ana to you".
#[wasm_bindgen(js_name = noteHeading)]
pub fn note_heading(note: &str) -> String {
    serde_json::from_str::<vendetta_app_wire::Note>(note)
        .map(|note| mentions::heading(&note))
        .unwrap_or_default()
}

/// An owner message's text as shown and its mention links, as JSON
/// `{text, mentions}`; null when it has no references block.
#[wasm_bindgen(js_name = mentionShown)]
pub fn mention_shown(text: &str) -> Option<String> {
    mentions::shown(text)
        .map(|(text, links)| serde_json::json!({"text": text, "mentions": links}).to_string())
}

/// A team update as the apps show it, as Markdown; null when the text is not one.
/// What a member's tag reads after its glyph (crate::team::member_names).
#[wasm_bindgen(js_name = teamMemberNames)]
pub fn team_member_names(names: Vec<String>, also: bool, limit: usize) -> String {
    crate::team::member_names(&names, also, limit)
}

/// What a member's tag says aloud.
#[wasm_bindgen(js_name = teamMemberSpoken)]
pub fn team_member_spoken(names: Vec<String>, also: bool) -> String {
    crate::team::member_spoken(&names, also)
}

/// A name shortened as a team tag shortens it.
#[wasm_bindgen(js_name = teamShortened)]
pub fn team_shortened(name: &str, limit: usize) -> String {
    crate::team::shortened(name, limit)
}

#[wasm_bindgen(js_name = slashTyping)]
pub fn slash_typing(text: &str) -> Option<String> {
    commands::typing(text).map(str::to_owned)
}

#[wasm_bindgen(js_name = slashSourceLabel)]
pub fn slash_source_label(source: &str) -> Option<String> {
    commands::source_label(source).map(str::to_owned)
}

fn utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

/// The matching commands as JSON `[{index, rank, span?}]`, best first; `span`
/// is the part of the name to set apart, `[start, end)`.
#[wasm_bindgen(js_name = slashMatching)]
pub fn slash_matching(query: &str, names: Vec<String>, descriptions: Vec<String>) -> String {
    let list: Vec<(&str, &str)> = names
        .iter()
        .zip(&descriptions)
        .map(|(name, description)| (name.as_str(), description.as_str()))
        .collect();
    let mut out = String::from("[");
    for (at, (index, rank)) in commands::matching(query, &list).into_iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"index\":{index},\"rank\":{rank}");
        let name = list[index].0;
        if let Some(range) = commands::matched(name, query) {
            let (start, end) = (utf16(name, range.start), utf16(name, range.end));
            let _ = write!(out, ",\"span\":[{start},{end}]");
        }
        out.push('}');
    }
    out.push(']');
    out
}

// MARK: Marks. Records go as flat numbers: a rectangle `[x, y, w, h]`, points
// `[x0, y0, x1, y1, …]`.

use crate::marks;

fn mark_points(flat: &[f64]) -> Vec<marks::MarkPoint> {
    flat.as_chunks::<2>()
        .0
        .iter()
        .map(|[x, y]| marks::MarkPoint { x: *x, y: *y })
        .collect()
}

fn mark_rect(v: &[f64]) -> marks::MarkRect {
    marks::MarkRect {
        x: v[0],
        y: v[1],
        w: v[2],
        h: v[3],
    }
}

#[wasm_bindgen(js_name = markNoteLength)]
pub fn mark_note_length(note: &str) -> u32 {
    marks::note_length(note) as u32
}

#[wasm_bindgen(js_name = markFitted)]
pub fn mark_fitted(note: &str) -> String {
    marks::fitted(note).to_owned()
}

#[wasm_bindgen(js_name = markRectClamped)]
pub fn mark_rect_clamped(rect: &[f64], minimum: f64) -> Vec<f64> {
    let r = marks::rect_clamped(mark_rect(rect), minimum);
    vec![r.x, r.y, r.w, r.h]
}

#[wasm_bindgen(js_name = markRectValid)]
pub fn mark_rect_valid(rect: &[f64]) -> bool {
    marks::rect_valid(mark_rect(rect))
}

#[wasm_bindgen(js_name = markStrokeValid)]
pub fn mark_stroke_valid(width: f64, points: &[f64]) -> bool {
    points.len().is_multiple_of(2) && marks::stroke_valid(width, &mark_points(points))
}

#[wasm_bindgen(js_name = markStrokeBounds)]
pub fn mark_stroke_bounds(width: f64, points: &[f64], aspect: f64) -> Vec<f64> {
    let r = marks::stroke_bounds(width, &mark_points(points), aspect);
    vec![r.x, r.y, r.w, r.h]
}

#[wasm_bindgen(js_name = markStrokePoints)]
pub fn mark_stroke_points(points: &[f64], aspect: f64) -> Vec<f64> {
    marks::stroke_points(&mark_points(points), aspect)
        .iter()
        .flat_map(|p| [p.x, p.y])
        .collect()
}

#[wasm_bindgen(js_name = markTime)]
pub fn mark_time(ms: f64) -> String {
    marks::format_time(ms as i64)
}

#[wasm_bindgen(js_name = markDuration)]
pub fn mark_duration(ms: f64) -> String {
    marks::format_duration(ms as i64)
}

/// `at` alone is a frame, `start` and `end` a segment; `region` is `rect` or `stroke`.
#[wasm_bindgen(js_name = markSummary)]
pub fn mark_summary(
    at: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
    region: Option<String>,
) -> String {
    let time = match (at, start, end) {
        (Some(at), _, _) => Some(marks::MarkTime::At(at as i64)),
        (None, Some(start), Some(end)) => Some(marks::MarkTime::Segment(start as i64, end as i64)),
        _ => None,
    };
    let region = match region.as_deref() {
        Some("rect") => Some(marks::RegionKind::Rect),
        Some("stroke") => Some(marks::RegionKind::Stroke),
        _ => None,
    };
    marks::summary(time, region)
}

/// Each clip's seconds and bytes, in parallel.
#[wasm_bindgen(js_name = markVoiceProblem)]
pub fn mark_voice_problem(seconds: &[f64], bytes: &[f64], max_seconds: f64) -> Option<String> {
    let clips: Vec<(i64, i64)> = seconds
        .iter()
        .zip(bytes)
        .map(|(s, b)| (*s as i64, *b as i64))
        .collect();
    marks::voice_problem(&clips, max_seconds as i64)
}

#[wasm_bindgen(js_name = videoFrameLast)]
pub fn video_frame_last(duration: f64, duration_ms: Option<f64>, fps: f64) -> f64 {
    marks::frames::last(duration, duration_ms.map(|ms| ms as i64), fps)
}

#[wasm_bindgen(js_name = videoFrameIndex)]
pub fn video_frame_index(seconds: f64, fps: f64) -> f64 {
    marks::frames::index(seconds, fps) as f64
}

#[wasm_bindgen(js_name = videoFrameMiddle)]
pub fn video_frame_middle(index: f64, fps: f64) -> f64 {
    marks::frames::middle(index as i64, fps)
}

#[wasm_bindgen(js_name = videoFrameClamp)]
pub fn video_frame_clamp(time: f64, duration: f64, duration_ms: Option<f64>, fps: f64) -> f64 {
    marks::frames::clamp(time, duration, duration_ms.map(|ms| ms as i64), fps)
}

#[wasm_bindgen(js_name = videoFramePaused)]
pub fn video_frame_paused(seconds: f64, duration: f64, duration_ms: Option<f64>, fps: f64) -> f64 {
    marks::frames::paused(seconds, duration, duration_ms.map(|ms| ms as i64), fps)
}

#[wasm_bindgen(js_name = videoFramePlayStart)]
pub fn video_frame_play_start(time: f64, duration: f64, duration_ms: Option<f64>, fps: f64) -> f64 {
    marks::frames::play_start(time, duration, duration_ms.map(|ms| ms as i64), fps)
}

// MARK: Names, sharing, and providers.

use crate::{names, providers};

fn strs(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

#[wasm_bindgen(js_name = displayNameProblem)]
pub fn display_name_problem(name: &str) -> Option<String> {
    names::display_name_problem(name).map(str::to_owned)
}

#[wasm_bindgen(js_name = instanceNameProblem)]
pub fn instance_name_problem(name: &str) -> Option<String> {
    names::instance_name_problem(name).map(str::to_owned)
}

#[wasm_bindgen(js_name = sharedWith)]
pub fn shared_with(list: Vec<String>) -> Option<String> {
    names::shared_with(&strs(&list))
}

#[wasm_bindgen(js_name = providerStatusLine)]
pub fn provider_status_line(
    status: &str,
    account: Option<String>,
    detail: Option<String>,
) -> String {
    providers::status_line(status, account.as_deref(), detail.as_deref())
}

#[wasm_bindgen(js_name = providerButtons)]
pub fn provider_buttons(origin: &str, actions: Vec<String>, showing_flow: bool) -> Vec<String> {
    providers::buttons(origin, &strs(&actions), showing_flow)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// `[kind, code, url, label, placeholder, help_url]`, empty strings for none.
#[wasm_bindgen(js_name = providerFlow)]
pub fn provider_flow(
    kind: &str,
    code: Option<String>,
    url: Option<String>,
    label: Option<String>,
    placeholder: Option<String>,
    help_url: Option<String>,
) -> Vec<String> {
    let flow = providers::flow(&providers::FlowIn {
        kind,
        code: code.as_deref(),
        url: url.as_deref(),
        expires_ms: None,
        label: label.as_deref(),
        placeholder: placeholder.as_deref(),
        help_url: help_url.as_deref(),
    });
    let row = |kind: &str, code: &str, url: &str, label: &str, placeholder: &str, help: &str| {
        [kind, code, url, label, placeholder, help]
            .map(str::to_owned)
            .to_vec()
    };
    match flow {
        providers::Flow::DeviceCode { code, url, .. } => {
            row("device_code", &code, &url, "", "", "")
        }
        providers::Flow::OpenUrl { url, .. } => row("open_url", "", &url, "", "", ""),
        providers::Flow::Secret {
            label,
            placeholder,
            help_url,
        } => row(
            "secret",
            "",
            "",
            &label,
            placeholder.as_deref().unwrap_or_default(),
            help_url.as_deref().unwrap_or_default(),
        ),
        providers::Flow::Unknown => row("unknown", "", "", "", "", ""),
    }
}

#[wasm_bindgen(js_name = providerExpiry)]
pub fn provider_expiry(expires_ms: Option<f64>, now_ms: f64) -> Option<String> {
    providers::expiry(expires_ms.map(|ms| ms as i64), now_ms)
}

#[wasm_bindgen(js_name = providerEntryStatus)]
pub fn provider_entry_status(status: &str) -> Option<String> {
    providers::entry_status(status).map(str::to_owned)
}

#[wasm_bindgen(js_name = providerEntryDetail)]
pub fn provider_entry_detail(status: &str, detail: Option<String>) -> Option<String> {
    providers::entry_detail(status, detail.as_deref()).map(str::to_owned)
}

/// For each row, the index of its group (`-1` when the query leaves it out);
/// groups in the order they first appear. Subtitles and details empty for none.
#[wasm_bindgen(js_name = providerEntryGroups)]
pub fn provider_entry_groups(
    titles: Vec<String>,
    subtitles: Vec<String>,
    details: Vec<String>,
    query: &str,
) -> Vec<i32> {
    let rows: Vec<providers::EntryIn> = titles
        .iter()
        .zip(&subtitles)
        .zip(&details)
        .map(|((title, subtitle), detail)| providers::EntryIn {
            title,
            subtitle: (!subtitle.is_empty()).then_some(subtitle.as_str()),
            detail: (!detail.is_empty()).then_some(detail.as_str()),
            status: "",
            actions: &[],
            everyone: false,
        })
        .collect();
    let mut group = vec![-1; rows.len()];
    for (index, (_, members)) in providers::entry_groups(&rows, query)
        .into_iter()
        .enumerate()
    {
        for row in members {
            group[row] = index as i32;
        }
    }
    group
}

#[wasm_bindgen(js_name = timerClock)]
pub fn timer_clock(seconds: f64) -> String {
    crate::models::timer_clock(seconds as i64)
}

/// Whole seconds left at `now_ms`, rounded up, so it reads 0:00 only once due.
#[wasm_bindgen(js_name = timerRemaining)]
pub fn timer_remaining(ends_ms: f64, now_ms: f64) -> f64 {
    crate::models::timer_remaining(ends_ms as i64, now_ms as i64) as f64
}

/// How much of a countdown that started at `start_ms` has passed, 0 to 1.
#[wasm_bindgen(js_name = timerElapsed)]
pub fn timer_elapsed(ends_ms: f64, now_ms: f64, start_ms: f64) -> f64 {
    crate::models::timer_elapsed(ends_ms as i64, now_ms as i64, start_ms as i64)
}

fn named<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::from(name)).ok()
}

fn name_of<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// An alert sound's name as settings show it; `sound` as the wire names it.
#[wasm_bindgen(js_name = alertLabel)]
pub fn alert_label(sound: &str) -> String {
    named(sound).map_or_else(String::new, |sound| {
        crate::models::alert_label(sound).to_owned()
    })
}

/// The sound an agent's alert makes when it arrives live at `now_ms`, as
/// the wire names it: within a minute of when it was due, never as history.
#[wasm_bindgen(js_name = messageLiveAlert)]
pub fn message_live_alert(
    from: &str,
    history: bool,
    alert: Option<String>,
    ts: f64,
    timer_ends_ms: Option<f64>,
    now_ms: f64,
) -> Option<String> {
    let from = named(from)?;
    let alert = alert.as_deref().and_then(named);
    let ends = timer_ends_ms.map(|ms| ms as i64);
    crate::models::live_alert(from, history, alert, ts as i64, ends, now_ms as i64)
        .map(|sound| name_of(&sound))
}

/// Whether a chat in `state` needs the owner: an approval or a question.
#[wasm_bindgen(js_name = agentNeedsAttention)]
pub fn agent_needs_attention(state: &str) -> bool {
    crate::models::AgentState::parse(state).needs_attention()
}

/// The lead, then the sender's name when there is one.
#[wasm_bindgen(js_name = originLabel)]
pub fn origin_label(kind: &str, name: Option<String>) -> Vec<String> {
    let (lead, name) = crate::models::origin_label(&crate::models::origin(kind, name));
    std::iter::once(lead).chain(name).collect()
}

/// The origin's label as one line, for screen readers and quotes.
#[wasm_bindgen(js_name = originTitle)]
pub fn origin_title(kind: &str, name: Option<String>) -> String {
    crate::models::origin_title(&crate::models::origin(kind, name))
}

/// Each step's words then status, flattened: `[title, status, title, status, …]`.
#[wasm_bindgen(js_name = sharingJobSteps)]
pub fn sharing_job_steps(
    steps: Vec<String>,
    labels: Vec<String>,
    step: Option<String>,
    state: &str,
) -> Vec<String> {
    let (steps, labels) = (strs(&steps), strs(&labels));
    crate::sharing::job_steps(&steps, step.as_deref(), state)
        .into_iter()
        .enumerate()
        .flat_map(|(index, status)| {
            [
                crate::sharing::step_label(&steps, &labels, index).to_owned(),
                status.name().to_owned(),
            ]
        })
        .collect()
}

#[wasm_bindgen(js_name = sharingInstanceStatus)]
pub fn sharing_instance_status(
    worker_running: bool,
    linked: bool,
    current: bool,
    state: &str,
) -> String {
    crate::sharing::instance_status(worker_running, linked, current, state)
}

#[wasm_bindgen(js_name = sandboxStateLabel)]
pub fn sandbox_state_label(state: &str) -> String {
    crate::sharing::sandbox_project_state_label(state).to_owned()
}

#[wasm_bindgen(js_name = sandboxChangeLabel)]
pub fn sandbox_change_label(change: &str) -> String {
    crate::sharing::sandbox_change_label(change).to_owned()
}

#[wasm_bindgen(js_name = sandboxShownError)]
pub fn sandbox_shown_error(
    state: &str,
    error: Option<String>,
    change: Option<String>,
) -> Option<String> {
    crate::sharing::sandbox_shown_error(state, error.as_deref(), change.as_deref())
        .map(str::to_owned)
}

#[wasm_bindgen(js_name = sandboxFolderName)]
pub fn sandbox_folder_name(path: &str) -> String {
    crate::sharing::folder_name(path).to_owned()
}

#[wasm_bindgen(js_name = sharingPlainJobFailure)]
pub fn sharing_plain_job_failure(kind: &str, error: &str) -> String {
    crate::sharing::plain_job_failure(kind, error).to_owned()
}

#[wasm_bindgen(js_name = wordsTokens)]
pub fn words_tokens(count: f64) -> String {
    crate::words::tokens(count as i64)
}

#[wasm_bindgen(js_name = wordsCountdown)]
pub fn words_countdown(at_ms: f64, now_ms: f64) -> String {
    crate::words::countdown(at_ms as i64, now_ms as i64)
}

#[wasm_bindgen(js_name = wordsAgo)]
pub fn words_ago(ms: f64, now_ms: f64) -> String {
    crate::words::ago(ms as i64, now_ms as i64)
}

#[wasm_bindgen(js_name = wordsStaleFor)]
pub fn words_stale_for(stale_ms: f64, now_ms: f64) -> String {
    crate::words::stale_for(stale_ms as i64, now_ms as i64)
}

#[wasm_bindgen(js_name = wordsBackground)]
pub fn words_background(jobs: u32, since_ms: Option<f64>, now_ms: f64) -> String {
    crate::words::background(jobs, since_ms.map(|ms| ms as i64), now_ms as i64)
}

#[wasm_bindgen(js_name = wordsDeletesIn)]
pub fn words_deletes_in(deletes_ms: f64, now_ms: f64) -> String {
    crate::words::deletes_in(deletes_ms as i64, now_ms as i64)
}

/// The track's cues (`subtitles::KitCue`s) as JSON; none when it is not WebVTT.
#[wasm_bindgen(js_name = subtitleParse)]
pub fn subtitle_parse(text: &str) -> Option<String> {
    crate::subtitles::parse_vtt(text).and_then(|cues| serde_json::to_string(&cues).ok())
}

fn hint_json(hint: crate::subtitles::Hint) -> String {
    serde_json::json!({
        "estimate": hint.estimate,
        "own": hint.own,
        "long": hint.long,
        "text": crate::subtitles::hint_text(&hint),
    })
    .to_string()
}

/// A changed cue's hint as JSON: `{estimate, own, long, text}`.
#[wasm_bindgen(js_name = subtitleHint)]
pub fn subtitle_hint(cue: &str, text: &str) -> Option<String> {
    let cue = serde_json::from_str(cue).ok()?;
    crate::subtitles::hint(&cue, text).map(hint_json)
}

#[wasm_bindgen(js_name = subtitleAddedHint)]
pub fn subtitle_added_hint(text: &str, cues: &str) -> Option<String> {
    let cues: Vec<crate::subtitles::KitCue> = serde_json::from_str(cues).ok()?;
    crate::subtitles::added_hint(text, &cues).map(hint_json)
}

#[wasm_bindgen(js_name = subtitleTrackTitle)]
pub fn subtitle_track_title(label: &str, language: Option<String>) -> String {
    crate::subtitles::track_title(label, language.as_deref())
}

fn cue_edit(edit: Option<String>) -> Option<vendetta_app_wire::CueEdit> {
    serde_json::from_value(serde_json::Value::from(edit?)).ok()
}

/// `[edit, suggest]` (empty for none), or none when it changes nothing.
#[wasm_bindgen(js_name = subtitleCueChange)]
pub fn subtitle_cue_change(
    edit: Option<String>,
    cue_text: &str,
    text: &str,
    note: &str,
    spoken: bool,
) -> Option<Vec<String>> {
    crate::subtitles::cue_change(cue_edit(edit), cue_text, text, note, spoken).map(|change| {
        let edit = change
            .edit
            .and_then(|edit| serde_json::to_value(edit).ok())
            .and_then(|v| v.as_str().map(str::to_owned));
        vec![edit.unwrap_or_default(), change.suggest.unwrap_or_default()]
    })
}

#[wasm_bindgen(js_name = subtitleCueProblem)]
pub fn subtitle_cue_problem(
    mark: &str,
    blob: &str,
    cues: Option<String>,
    spoken: bool,
) -> Option<String> {
    let mark = serde_json::from_str(mark).ok()?;
    let blob = serde_json::from_str(blob).ok()?;
    let cues: Option<Vec<crate::subtitles::KitCue>> = match cues {
        Some(cues) => Some(serde_json::from_str(&cues).ok()?),
        None => None,
    };
    crate::subtitles::cue_problem(&mark, &blob, cues.as_deref(), spoken)
}

#[wasm_bindgen(js_name = subtitleSendProblem)]
pub fn subtitle_send_problem(marks: &str, media: &str, cues: &str) -> Option<String> {
    let (marks, media, cues) = crate::subtitles::read_send(marks, media, cues)?;
    crate::subtitles::send_problem(&marks, &media, &cues)
}

#[wasm_bindgen(js_name = subtitleCueHeading)]
pub fn subtitle_cue_heading(
    edit: Option<String>,
    cue: u32,
    role: Option<String>,
    at_ms: Option<f64>,
) -> String {
    let role = role.and_then(|role| serde_json::from_value(serde_json::Value::from(role)).ok());
    crate::subtitles::cue_heading(cue_edit(edit), cue, role, at_ms.map(|ms| ms as i64))
}

#[wasm_bindgen(js_name = subtitleCueWords)]
pub fn subtitle_cue_words(
    edit: Option<String>,
    current: Option<String>,
    suggest: Option<String>,
) -> Option<String> {
    crate::subtitles::cue_words(cue_edit(edit), current.as_deref(), suggest.as_deref())
}

/// A `ProjectFile` as the wire has it, in JSON, to `files::FileView` in JSON.
/// `harnesses` is the snapshot's list, in JSON.
#[wasm_bindgen(js_name = fileView)]
pub fn file_view(harnesses: &str, file: &str) -> Option<String> {
    let file: vendetta_app_wire::ProjectFile = serde_json::from_str(file).ok()?;
    serde_json::to_string(&crate::files::view(
        &crate::harnesses::read(harnesses),
        &file,
    ))
    .ok()
}

/// The most pressing of a project's files' needs (`trust`, `invalid`, `approval`).
#[wasm_bindgen(js_name = filesMostPressing)]
pub fn files_most_pressing(needs: Vec<String>) -> Option<String> {
    let needs = needs
        .iter()
        .filter_map(|need| named::<crate::files::Need>(need));
    crate::files::most_pressing(needs).map(|need| name_of(&need))
}

/// A file need's tag, then what a screen reader says of it.
#[wasm_bindgen(js_name = fileNeedWords)]
pub fn file_need_words(need: &str) -> Vec<String> {
    named::<crate::files::Need>(need).map_or_else(Vec::new, |need| {
        vec![need.tag().to_owned(), need.spoken().to_owned()]
    })
}

/// A `FileSchedule` as the wire has it, in JSON: `[run, when, target]`;
/// `harnesses` is the snapshot's list, in JSON.
#[wasm_bindgen(js_name = fileScheduleWords)]
pub fn file_schedule_words(harnesses: &str, schedule: &str) -> Vec<String> {
    let Ok(schedule) = serde_json::from_str(schedule) else {
        return Vec::new();
    };
    vec![
        crate::files::schedule_run(&schedule),
        crate::files::schedule_when(&schedule),
        crate::files::schedule_target(&crate::harnesses::read(harnesses), &schedule),
    ]
}

/// A `DeclaredAgent` as the wire has it, in JSON: `[title, state label, detail, setup]`.
#[wasm_bindgen(js_name = declaredWords)]
pub fn declared_words(agent: &str) -> Vec<String> {
    let Ok(agent) = serde_json::from_str::<vendetta_app_wire::DeclaredAgent>(agent) else {
        return Vec::new();
    };
    vec![
        crate::files::agent_title(&agent).to_owned(),
        crate::files::declared_state_label(agent.state).to_owned(),
        crate::files::agent_detail(&agent),
        crate::files::agent_setup(&agent),
    ]
}

/// The harness ids a target (`new`, `reuse`, `session`) can start or prompt;
/// `harnesses` is the snapshot's list, in JSON.
#[wasm_bindgen(js_name = scheduleTargetProviders)]
pub fn schedule_target_providers(harnesses: &str, target: &str) -> Vec<String> {
    crate::schedules::target_providers(&crate::harnesses::read(harnesses), target)
}

/// `schedules` `list` read, as JSON: `{running, schedules}`, by title.
#[wasm_bindgen(js_name = schedulesRead)]
pub fn schedules_read(json: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let (running, list) = crate::schedules::status(&value);
    serde_json::json!({"running": running, "schedules": list}).to_string()
}

#[wasm_bindgen(js_name = scheduleRunsRead)]
pub fn schedule_runs_read(json: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    serde_json::to_string(&crate::schedules::runs(&value)).unwrap_or_default()
}

#[wasm_bindgen(js_name = taskStatusLabel)]
pub fn task_status_label(status: &str) -> String {
    crate::tasks::status_label(status).to_owned()
}

/// The tasks' order; the lists run in parallel, a due time of NaN being none.
#[wasm_bindgen(js_name = taskOrder)]
pub fn task_order(
    overdue: Vec<u8>,
    due_ms: Vec<f64>,
    priorities: Vec<String>,
    titles: Vec<String>,
) -> Vec<u32> {
    let keys: Vec<crate::tasks::TaskKey> = (0..titles.len())
        .map(|i| crate::tasks::TaskKey {
            overdue: overdue[i] != 0,
            due_ms: (!due_ms[i].is_nan()).then_some(due_ms[i] as i64),
            priority: &priorities[i],
            title: &titles[i],
        })
        .collect();
    crate::tasks::order(&keys)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

#[wasm_bindgen(js_name = instantParse)]
pub fn instant_parse(text: &str) -> Option<f64> {
    crate::clock::parse(text).map(|ms| ms as f64)
}

#[wasm_bindgen(js_name = instantStamp)]
pub fn instant_stamp(ms: f64) -> String {
    crate::clock::stamp(ms as i64)
}

/// `harnesses` is the snapshot's list, in JSON.
#[wasm_bindgen(js_name = wordsProviderName)]
pub fn words_provider_name(harnesses: &str, provider: &str) -> String {
    crate::words::provider_name(&crate::harnesses::read(harnesses), provider)
}

/// A chat as the list reads it, in the JSON `treeBuild` takes.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListTopic {
    id: String,
    title: String,
    state: String,
    group: Option<String>,
    #[serde(default)]
    master: bool,
    #[serde(default)]
    managers: Vec<String>,
    activity: f64,
    #[serde(default)]
    declared: bool,
    /// The chat has a `start`: listed whatever its state.
    #[serde(default)]
    start: bool,
}

#[derive(serde::Deserialize)]
struct ListQuery {
    topics: Vec<ListTopic>,
    /// Each group's ID and the title its section shows.
    groups: Vec<(String, String)>,
    #[serde(default)]
    filter: String,
    #[serde(default = "yes")]
    exited: bool,
    #[serde(default)]
    starting: Vec<String>,
    project: Option<String>,
    /// Pinned projects and chats, arranged first.
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    chats: Vec<String>,
}

fn yes() -> bool {
    true
}

/// Each row `[topic, depth]`, with a third element `{managedBy, elsewhere}`
/// holding whichever it has.
fn rows_json(rows: &[crate::tree::Row]) -> serde_json::Value {
    rows.iter()
        .map(|r| {
            let mut marks = serde_json::Map::new();
            if let Some(manager) = r.managed_by {
                marks.insert("managedBy".into(), manager.into());
            }
            if r.elsewhere {
                marks.insert("elsewhere".into(), true.into());
            }
            if marks.is_empty() {
                serde_json::json!([r.topic, r.depth])
            } else {
                serde_json::json!([r.topic, r.depth, marks])
            }
        })
        .collect()
}

fn rows_read(rows: &[u32]) -> Vec<crate::tree::Row> {
    rows.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| crate::tree::Row {
            topic: pair[0] as usize,
            depth: pair[1],
            ..Default::default()
        })
        .collect()
}

fn list_topics(topics: &[ListTopic]) -> Vec<crate::tree::TreeTopic<'_>> {
    topics
        .iter()
        .map(|t| crate::tree::TreeTopic {
            id: &t.id,
            title: &t.title,
            state: crate::models::AgentState::parse(&t.state),
            group: t.group.as_deref(),
            master: t.master,
            managers: t.managers.iter().map(String::as_str).collect(),
            activity: t.activity as i64,
            declared: t.declared,
            start: t.start,
        })
        .collect()
}

/// The chats by project, pinned ones first: `ListQuery` in, and out
/// `{master, sections: [{id, title, rows: [[topic, depth, {managedBy, elsewhere}?], …]}]}`, topics by
/// their index in the query.
#[wasm_bindgen(js_name = treeBuild)]
pub fn tree_build(json: &str) -> String {
    let Ok(query) = serde_json::from_str::<ListQuery>(json) else {
        return "{\"master\":null,\"sections\":[]}".to_owned();
    };
    let topics = list_topics(&query.topics);
    let groups: Vec<(&str, &str)> = query
        .groups
        .iter()
        .map(|(id, title)| (id.as_str(), title.as_str()))
        .collect();
    let starting = strs(&query.starting);
    let built = crate::tree::tree(
        &topics,
        &groups,
        &crate::tree::Query {
            filter: &query.filter,
            exited: query.exited,
            starting: &starting,
            project: query.project.as_deref(),
        },
    );
    let tree = crate::tree::arrange(&built, &topics, &strs(&query.projects), &strs(&query.chats));
    serde_json::json!({
        "master": tree.master,
        "sections": tree.sections.iter().map(|s| serde_json::json!({"id": s.id, "title": s.title, "rows": rows_json(&s.rows)})).collect::<Vec<_>>(),
    })
    .to_string()
}

/// The rows (`[topic, depth, …]`) whose titles hold `query`, each team whole under a match.
/// What Mark as Read covers: `{topics, groups, chats, projects}` in, the
/// covered chats' IDs out as a JSON array, each once; with `all`, what Mark
/// all as read covers: every chat.
#[wasm_bindgen(js_name = treeReadCovers)]
pub fn tree_read_covers(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Targets {
        topics: Vec<ListTopic>,
        groups: Vec<(String, String)>,
        #[serde(default)]
        chats: Vec<String>,
        #[serde(default)]
        projects: Vec<String>,
        #[serde(default)]
        all: bool,
    }
    let Ok(targets) = serde_json::from_str::<Targets>(json) else {
        return "[]".to_owned();
    };
    let topics = list_topics(&targets.topics);
    let groups: Vec<(&str, &str)> = targets
        .groups
        .iter()
        .map(|(id, title)| (id.as_str(), title.as_str()))
        .collect();
    let covered = if targets.all {
        crate::tree::read_all(&topics, &groups)
    } else {
        crate::tree::read_covers(
            &topics,
            &groups,
            &strs(&targets.chats),
            &strs(&targets.projects),
        )
    };
    serde_json::json!(covered.iter().map(|&i| topics[i].id).collect::<Vec<_>>()).to_string()
}

#[wasm_bindgen(js_name = treeMatching)]
pub fn tree_matching(rows: Vec<u32>, titles: Vec<String>, query: &str) -> Vec<u32> {
    let topics: Vec<crate::tree::TreeTopic> = titles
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
            start: false,
        })
        .collect();
    crate::tree::matching(&rows_read(&rows), &topics, query)
        .iter()
        .flat_map(|r| [r.topic as u32, r.depth])
        .collect()
}

/// A project page's teams, `{live, ended}` as `[[topic, depth], …]`; `alive`
/// by topic index: its agent runs or a file declares it.
#[wasm_bindgen(js_name = treeLiveAndEnded)]
pub fn tree_live_and_ended(rows: Vec<u32>, alive: Vec<u8>) -> String {
    let topics: Vec<crate::tree::TreeTopic> = alive
        .iter()
        .map(|alive| crate::tree::TreeTopic {
            id: "",
            title: "",
            state: if *alive != 0 {
                crate::models::AgentState::Running
            } else {
                crate::models::AgentState::Exited
            },
            group: None,
            master: false,
            managers: Vec::new(),
            activity: 0,
            declared: false,
            start: false,
        })
        .collect();
    let (live, ended) = crate::tree::live_and_ended(&rows_read(&rows), &topics, &[]);
    serde_json::json!({"live": rows_json(&live), "ended": rows_json(&ended)}).to_string()
}

/// Simple mode's chats of a section, `{chats, shown}`: each once, newest
/// first, and which show before "Show N more".
#[wasm_bindgen(js_name = treeSimple)]
pub fn tree_simple(
    rows: Vec<u32>,
    activity: Vec<f64>,
    states: Vec<String>,
    expanded: bool,
) -> String {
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
            activity: *activity as i64,
            declared: false,
            start: false,
        })
        .collect();
    let chats = crate::tree::simple_chats(&rows_read(&rows), &topics);
    let shown_states: Vec<crate::models::AgentState> =
        chats.iter().map(|c| topics[*c].state).collect();
    serde_json::json!({
        "chats": chats,
        "shown": crate::tree::simple_shown(&shown_states, expanded, crate::tree::SIMPLE_LIMIT),
    })
    .to_string()
}

/// What a page's viewer shows of the agent's replies: `[{skip, format,
/// responses, thinking}]` in, `{kind, index, line}` out.
#[wasm_bindgen(js_name = pageReply)]
pub fn page_reply(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Facts {
        skip: bool,
        format: crate::models::Format,
        #[serde(default)]
        responses: Vec<String>,
        #[serde(default)]
        thinking: Vec<u32>,
    }
    let replies: Vec<Facts> = serde_json::from_str(json).unwrap_or_default();
    let facts: Vec<crate::pages::ReplyFacts> = replies
        .iter()
        .map(|r| crate::pages::ReplyFacts {
            skip: r.skip,
            format: r.format,
            responses: &r.responses,
            thinking: &r.thinking,
        })
        .collect();
    let (kind, index, line) = match crate::pages::page_reply(&facts) {
        crate::pages::PageReply::Waiting => ("waiting", None, None),
        crate::pages::PageReply::Working(line) => ("working", None, line),
        crate::pages::PageReply::Question(index) => ("question", Some(index), None),
        crate::pages::PageReply::Reply(index) => ("reply", Some(index), None),
    };
    serde_json::json!({"kind": kind, "index": index, "line": line}).to_string()
}

#[wasm_bindgen(js_name = pageWaitingText)]
pub fn page_waiting_text(delivery: Option<String>, reason: Option<String>) -> String {
    crate::pages::waiting_text(delivery.as_deref(), reason.as_deref())
}

/// Pinned projects and chats first: `{sections: [{id, title, rows}], ids,
/// projects, chats}` in, with rows as `[[topic, depth], …]` and `ids` the
/// chats' IDs by topic index; the sections arranged out, in the same shape.
#[wasm_bindgen(js_name = treeArrange)]
pub fn tree_arrange(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Section {
        id: String,
        title: String,
        rows: Vec<(usize, u32)>,
    }
    #[derive(serde::Deserialize)]
    struct Input {
        sections: Vec<Section>,
        ids: Vec<String>,
        projects: Vec<String>,
        chats: Vec<String>,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "[]".to_owned();
    };
    let topics: Vec<crate::tree::TreeTopic> = input
        .ids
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
            start: false,
        })
        .collect();
    let tree = crate::tree::Tree {
        master: None,
        sections: input
            .sections
            .into_iter()
            .map(|s| crate::tree::Section {
                id: s.id,
                title: s.title,
                rows: s
                    .rows
                    .into_iter()
                    .map(|(topic, depth)| crate::tree::Row {
                        topic,
                        depth,
                        ..Default::default()
                    })
                    .collect(),
            })
            .collect(),
    };
    let arranged =
        crate::tree::arrange(&tree, &topics, &strs(&input.projects), &strs(&input.chats));
    serde_json::Value::from(
        arranged
            .sections
            .iter()
            .map(|s| serde_json::json!({"id": s.id, "title": s.title, "rows": rows_json(&s.rows)}))
            .collect::<Vec<_>>(),
    )
    .to_string()
}

// MARK: Photo references and edits

/// Of `photos`, the attachment numbers that are photos, those the text names.
#[wasm_bindgen(js_name = photoReferences)]
pub fn photo_references(text: &str, photos: Vec<u32>) -> Vec<u32> {
    mentions::photo_references(text, &photos)
}

/// A message on its way with the references lines for the photos it names.
#[wasm_bindgen(js_name = photoOutgoing)]
pub fn photo_outgoing(text: &str, named: Vec<u32>, attachments: u32) -> String {
    mentions::with_photo_references(text, &named, attachments as usize)
}

/// Shapes (JSON) after a quarter turn clockwise.
#[wasm_bindgen(js_name = photoEditRotated)]
pub fn photo_edit_rotated(shapes: &str) -> String {
    crate::photo_edit::to_json(&crate::photo_edit::rotated(&crate::photo_edit::from_json(
        shapes,
    )))
}

/// Shapes (JSON) on the part a crop `[x, y, w, h]` keeps.
#[wasm_bindgen(js_name = photoEditCropped)]
pub fn photo_edit_cropped(shapes: &str, crop: &[f64], aspect: f64) -> String {
    let shapes = crate::photo_edit::from_json(shapes);
    crate::photo_edit::to_json(&crate::photo_edit::cropped(
        &shapes,
        mark_rect(crop),
        aspect,
    ))
}

/// A crop `[x, y, w, h]` inside the picture, as `[x, y, w, h]`.
#[wasm_bindgen(js_name = photoEditCropClamped)]
pub fn photo_edit_crop_clamped(crop: &[f64]) -> Vec<f64> {
    let r = crate::photo_edit::crop_clamped(mark_rect(crop));
    vec![r.x, r.y, r.w, r.h]
}

/// An arrow's head in pixels as `[tipX, tipY, leftX, leftY, rightX, rightY, baseX, baseY]`.
#[wasm_bindgen(js_name = photoEditArrowHead)]
pub fn photo_edit_arrow_head(
    from_x: f64,
    from_y: f64,
    to_x: f64,
    to_y: f64,
    width: f64,
) -> Vec<f64> {
    crate::photo_edit::arrow_head([from_x, from_y], [to_x, to_y], width)
        .into_iter()
        .flatten()
        .collect()
}

#[wasm_bindgen(js_name = photoEditColors)]
pub fn photo_edit_colors() -> Vec<String> {
    crate::photo_edit::COLORS
        .iter()
        .map(|c| (*c).to_owned())
        .collect()
}

#[wasm_bindgen(js_name = photoEditWidths)]
pub fn photo_edit_widths() -> Vec<f64> {
    crate::photo_edit::WIDTHS.to_vec()
}

/// The jump dialog's order, as `switcher::rank` gives it: `projects[i]` is
/// entry i's project, empty for none; `flags[i]` bit 0 marks it exited, bit 1
/// a project, bit 2 the one shown now; `visited[i]` when this device last
/// showed it, negative for never.
#[wasm_bindgen(js_name = switcherRank)]
pub fn switcher_rank(
    titles: Vec<String>,
    projects: Vec<String>,
    activity: Vec<f64>,
    visited: Vec<f64>,
    flags: Vec<u8>,
    query: &str,
    limit: usize,
) -> Vec<u32> {
    let choices: Vec<crate::switcher::Choice> = titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let flag = flags.get(i).copied().unwrap_or_default();
            crate::switcher::Choice {
                title,
                project: projects
                    .get(i)
                    .map(String::as_str)
                    .filter(|p| !p.is_empty()),
                activity: activity.get(i).copied().unwrap_or_default() as i64,
                exited: flag & 1 != 0,
                is_project: flag & 2 != 0,
                current: flag & 4 != 0,
                visited: visited.get(i).filter(|at| **at >= 0.0).map(|at| *at as i64),
            }
        })
        .collect();
    crate::switcher::rank(&choices, query, limit)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

// MARK: Keymap (`keymap`): overrides, letters, and keys go in and out as JSON.

/// The actions as JSON: `[{id, label, group, keys}]`, in their order.
#[wasm_bindgen(js_name = keymapActions)]
pub fn keymap_actions() -> String {
    let actions: Vec<_> = crate::keymap::ACTIONS
        .iter()
        .map(|a| serde_json::json!({"id": a.name, "label": a.label, "group": a.group, "keys": a.keys}))
        .collect();
    serde_json::Value::from(actions).to_string()
}

/// The message box's own keys as JSON: `[{label, keys}]`.
#[wasm_bindgen(js_name = keymapFixed)]
pub fn keymap_fixed() -> String {
    let fixed: Vec<_> = crate::keymap::FIXED
        .iter()
        .map(|f| serde_json::json!({"label": f.label, "keys": f.keys}))
        .collect();
    serde_json::Value::from(fixed).to_string()
}

/// A binding read as `{mods, key}` JSON, modifiers in order; none when it is none.
#[wasm_bindgen(js_name = keymapParse)]
pub fn keymap_parse(text: &str, mac: bool) -> Option<String> {
    serde_json::to_string(&crate::keymap::parse(text, mac)?).ok()
}

#[wasm_bindgen(js_name = keymapNormalize)]
pub fn keymap_normalize(text: &str, mac: bool) -> Option<String> {
    crate::keymap::normalize(text, mac)
}

#[wasm_bindgen(js_name = keymapLabel)]
pub fn keymap_label(binding: &str, mac: bool) -> String {
    crate::keymap::label(binding, mac)
}

#[wasm_bindgen(js_name = keymapHint)]
pub fn keymap_hint(binding: &str, mac: bool) -> String {
    crate::keymap::hint(binding, mac)
}

fn json_or_default<T: serde::de::DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

/// Each action's then each screen's keys, as `[[id, keys]]` JSON, from the
/// overrides, screens (`[{id, title, key?}]`), and their letters (`{id: letter}`).
#[wasm_bindgen(js_name = keymapResolve)]
pub fn keymap_resolve(overrides: &str, mac: bool, navs: &str, letters: &str) -> String {
    let navs: Vec<crate::keymap::NavEntry> = json_or_default(navs);
    let keys = crate::keymap::resolve(
        &json_or_default(overrides),
        mac,
        &navs,
        &json_or_default(letters),
    );
    serde_json::to_string(&keys).unwrap_or_default()
}

/// The overrides after setting one id's keys (`keys` JSON, `null` resets), as JSON.
#[wasm_bindgen(js_name = keymapRebind)]
pub fn keymap_rebind(overrides: &str, id: &str, keys: &str, mac: bool) -> String {
    let keys: Option<Vec<String>> = json_or_default(keys);
    let next = crate::keymap::rebind(&json_or_default(overrides), id, keys.as_deref(), mac);
    serde_json::to_string(&next).unwrap_or_default()
}

/// Kept overrides (any JSON) read back, as JSON.
#[wasm_bindgen(js_name = keymapReadOverrides)]
pub fn keymap_read_overrides(raw: &str, mac: bool) -> String {
    let raw: serde_json::Value = json_or_default(raw);
    serde_json::to_string(&crate::keymap::read_overrides(&raw, mac)).unwrap_or_default()
}

#[wasm_bindgen(js_name = keymapRowKey)]
pub fn keymap_row_key(index: u32, pages: Vec<String>) -> Option<String> {
    crate::keymap::row_key(index as usize, &pages)
}

#[wasm_bindgen(js_name = keymapRowIndex)]
pub fn keymap_row_index(key: &str, pages: Vec<String>) -> Option<u32> {
    crate::keymap::row_index(key, &pages).map(|i| i as u32)
}

/// Plugin screens' letters as `{id: letter}` JSON (`keymap::nav_letters`).
#[wasm_bindgen(js_name = keymapNavLetters)]
pub fn keymap_nav_letters(navs: &str, taken: Vec<String>, kept: &str) -> String {
    let navs: Vec<crate::keymap::NavEntry> = json_or_default(navs);
    let taken = taken.into_iter().collect();
    serde_json::to_string(&crate::keymap::nav_letters(
        &navs,
        &taken,
        &json_or_default(kept),
    ))
    .unwrap_or_default()
}

/// The bare letters bound now, lower-cased (`keymap::bound_letters`).
#[wasm_bindgen(js_name = keymapBoundLetters)]
pub fn keymap_bound_letters(overrides: &str, mac: bool) -> Vec<String> {
    crate::keymap::bound_letters(&json_or_default(overrides), mac)
        .into_iter()
        .collect()
}

/// The chat Tab opens: the next of `chats` (JSON `[{id, state, unread, muted}]`,
/// in the list's order) that needs the owner most after `current`
/// (`waiting::next`); none when nothing else does.
#[wasm_bindgen(js_name = chatNextWaiting)]
pub fn chat_next_waiting(chats: &str, current: Option<String>, forward: bool) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Shown {
        id: String,
        state: String,
        #[serde(default)]
        unread: usize,
        #[serde(default)]
        muted: bool,
    }
    let shown: Vec<Shown> = serde_json::from_str(chats).ok()?;
    let chats: Vec<crate::waiting::Waiting> = shown
        .into_iter()
        .map(|s| crate::waiting::Waiting {
            id: s.id,
            state: crate::models::AgentState::parse(&s.state),
            unread: s.unread,
            muted: s.muted,
        })
        .collect();
    crate::waiting::next(&chats, current.as_deref(), forward).map(str::to_owned)
}
