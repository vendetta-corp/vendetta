//! The web client's bindings (`web/src/kit/rust.ts` loads them), where a core
//! function cannot be exported as it is. Structured results go out as JSON
//! text; offsets into text count UTF-16 units, as JavaScript strings do.
use crate::exports::{cue_edit, name_of, wire_name};
use crate::{commands, markdown, mentions};
use std::fmt::Write;
use wasm_bindgen::prelude::*;

/// Words and limits both apps show as they are (`constants`), as JSON.
#[wasm_bindgen(js_name = kitConstants)]
pub fn kit_constants() -> String {
    use crate::constants::*;
    serde_json::json!({
        "changedMessage": CHANGED_MESSAGE, "trustNote": TRUST_NOTE, "noReply": NO_REPLY,
        "voiceSeconds": VOICE_SECONDS, "answerGuardMs": ANSWER_GUARD_MS,
        "commandNoteMs": COMMAND_NOTE_MS, "chats": CHATS,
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

/// Where the agent of a topic's `start` will run (`start::start_place`); it,
/// `workers`, the wire's list, and the reply as JSON.
#[wasm_bindgen(js_name = startPlace)]
pub fn start_place(start: &str, workers: &str) -> Option<String> {
    let start = serde_json::from_str(start).ok()?;
    let workers: Vec<_> = serde_json::from_str(workers).ok()?;
    serde_json::to_string(&crate::start::start_place(&start, &workers)).ok()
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

/// A chat's Stop control, as JSON (`stop::stop_control`); a negative
/// `stopping_ms` is none.
#[wasm_bindgen(js_name = stopControl)]
pub fn stop_control(stopping_ms: f64, now_ms: f64) -> String {
    let stopping = (stopping_ms >= 0.0).then_some(stopping_ms as i64);
    serde_json::to_string(&crate::stop::stop_control(stopping, now_ms as i64)).unwrap_or_default()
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
pub fn approval_card(approval: &str, always: Option<String>, deny_words: bool) -> Option<String> {
    let approval = serde_json::from_str(approval).ok()?;
    let always: Option<vendetta_app_wire::AlwaysAllow> =
        always.as_deref().and_then(|s| serde_json::from_str(s).ok());
    serde_json::to_string(&crate::approval::card(
        &approval,
        always.as_ref(),
        deny_words,
    ))
    .ok()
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

fn mark_points(flat: &[f64]) -> Vec<marks::KitPoint> {
    flat.as_chunks::<2>()
        .0
        .iter()
        .map(|[x, y]| marks::KitPoint { x: *x, y: *y })
        .collect()
}

fn mark_rect(v: &[f64]) -> marks::KitRect {
    marks::KitRect {
        x: v[0],
        y: v[1],
        w: v[2],
        h: v[3],
    }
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
    let from = wire_name(from)?;
    let alert = alert.as_deref().and_then(wire_name);
    let ends = timer_ends_ms.map(|ms| ms as i64);
    crate::models::live_alert(from, history, alert, ts as i64, ends, now_ms as i64)
        .map(|sound| name_of(&sound))
}

/// The lead, then the sender's name when there is one.
#[wasm_bindgen(js_name = originLabel)]
pub fn origin_label(kind: &str, name: Option<String>) -> Vec<String> {
    let label = crate::models::origin_label(&crate::models::origin(kind, name));
    std::iter::once(label.lead).chain(label.name).collect()
}

#[wasm_bindgen(js_name = wordsTokens)]
pub fn words_tokens(count: f64) -> String {
    crate::words::tokens(count as i64)
}

#[wasm_bindgen(js_name = wordsCountdown)]
pub fn words_countdown(at_ms: f64, now_ms: f64) -> String {
    crate::words::countdown(at_ms as i64, now_ms as i64)
}

#[wasm_bindgen(js_name = wordsRecordedAgo)]
pub fn words_recorded_ago(at_ms: f64, now_ms: f64) -> String {
    crate::words::recorded_ago(at_ms as i64, now_ms as i64)
}

/// The list of an agent's background jobs, `agent_jobs::KitJobs` as JSON: over the one `held`, after
/// the wire's `jobs` or a read that `failed`.
#[wasm_bindgen(js_name = jobsView)]
pub fn jobs_view(
    held: Option<String>,
    jobs: Option<String>,
    failed: Option<String>,
    harness: Option<String>,
    subagents: bool,
) -> String {
    let held = held.and_then(|held| serde_json::from_str(&held).ok());
    let answer = crate::agent_jobs::answer(jobs.as_deref(), failed);
    let view = crate::agent_jobs::jobs_view(held, answer, harness.as_deref(), subagents);
    serde_json::to_string(&view).unwrap_or_default()
}

/// A row, `agent_jobs::KitJob` as JSON, opened: `agent_jobs::KitJobRead`.
#[wasm_bindgen(js_name = jobOpened)]
pub fn job_opened(job: &str) -> Option<String> {
    let job = serde_json::from_str(job).ok()?;
    serde_json::to_string(&crate::agent_jobs::job_opened(job)).ok()
}

/// The open job `held` after the wire's `jobs` or a read that `failed`.
#[wasm_bindgen(js_name = jobRead)]
pub fn job_read(held: &str, jobs: Option<String>, failed: Option<String>) -> Option<String> {
    let held = serde_json::from_str(held).ok()?;
    let answer = crate::agent_jobs::answer(jobs.as_deref(), failed);
    serde_json::to_string(&crate::agent_jobs::job_read(held, answer)).ok()
}

/// `chat_notes::ChatHolds` as JSON; its notes, a sentence each.
#[wasm_bindgen(js_name = chatNotes)]
pub fn chat_notes(chat: &str, now_ms: f64) -> Vec<String> {
    serde_json::from_str(chat)
        .map(|chat| crate::chat_notes::chat_notes(&chat, now_ms as i64))
        .unwrap_or_default()
}

#[wasm_bindgen(js_name = wordsFileSize)]
pub fn words_file_size(bytes: f64) -> String {
    crate::words::file_size(bytes.max(0.0) as u64)
}

/// `words::span_shapes` as JSON, for the web to keep and fill as its clock ticks.
#[wasm_bindgen(js_name = wordsSpanShapes)]
pub fn words_span_shapes() -> String {
    serde_json::to_string(&crate::words::span_shapes()).unwrap_or_default()
}

#[wasm_bindgen(js_name = wordsAgo)]
pub fn words_ago(ms: f64, now_ms: f64) -> String {
    crate::words::ago(ms as i64, now_ms as i64)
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

fn hint_json(hint: crate::subtitles::KitHint) -> String {
    serde_json::json!({
        "estimate": hint.estimate,
        "own": hint.own,
        "long": hint.long,
        "text": hint.text,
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

/// `[edit, suggest]` (empty for none), or none when it changes nothing.
#[wasm_bindgen(js_name = subtitleCueChange)]
pub fn subtitle_cue_change(
    edit: Option<String>,
    cue_text: &str,
    text: &str,
    note: &str,
    spoken: bool,
) -> Option<Vec<String>> {
    crate::subtitles::cue_change(cue_edit(edit.as_deref()), cue_text, text, note, spoken).map(
        |change| {
            let edit = change
                .edit
                .and_then(|edit| serde_json::to_value(edit).ok())
                .and_then(|v| v.as_str().map(str::to_owned));
            vec![edit.unwrap_or_default(), change.suggest.unwrap_or_default()]
        },
    )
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

#[wasm_bindgen(js_name = subtitleCueHeading)]
pub fn subtitle_cue_heading(
    edit: Option<String>,
    cue: u32,
    role: Option<String>,
    at_ms: Option<f64>,
) -> String {
    let role = role.and_then(|role| serde_json::from_value(serde_json::Value::from(role)).ok());
    crate::subtitles::cue_heading(
        cue_edit(edit.as_deref()),
        cue,
        role,
        at_ms.map(|ms| ms as i64),
    )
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

/// Each row as `[topic, depth]`.
fn rows_json(rows: &[crate::tree::KitTreeRow]) -> serde_json::Value {
    rows.iter()
        .map(|r| serde_json::json!([r.topic, r.depth]))
        .collect()
}

fn rows_read(rows: &[u32]) -> Vec<crate::tree::KitTreeRow> {
    rows.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| crate::tree::KitTreeRow {
            topic: pair[0],
            depth: pair[1],
            ..Default::default()
        })
        .collect()
}

/// A chat with only what a tree function reads of it set.
fn topic(state: crate::models::AgentState, activity: i64) -> crate::tree::TreeTopic<'static> {
    crate::tree::TreeTopic {
        id: "",
        title: "",
        state,
        activity,
        declared: false,
    }
}

/// A project page's teams, `{live, ended}` as `[[topic, depth], …]`; `alive`
/// by topic index: its agent runs or a file declares it.
#[wasm_bindgen(js_name = treeLiveAndEnded)]
pub fn tree_live_and_ended(rows: Vec<u32>, alive: Vec<u8>) -> String {
    let topics: Vec<crate::tree::TreeTopic> = alive
        .iter()
        .map(|alive| {
            let state = if *alive != 0 {
                crate::models::AgentState::Running
            } else {
                crate::models::AgentState::Exited
            };
            topic(state, 0)
        })
        .collect();
    let (live, ended) = crate::tree::live_and_ended(&rows_read(&rows), &topics, &[]);
    serde_json::json!({"live": rows_json(&live), "ended": rows_json(&ended)}).to_string()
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

// MARK: Photo references and edits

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

/// The jump dialog's order, as `switcher::rank` gives it: `projects[i]` is
/// entry i's project, empty for none; `flags[i]` bit 0 marks it exited, bit 1
/// a project, bit 2 the one shown now, bit 3 muted; `visited[i]` when this device last
/// showed it, negative for never; `places[i]` where it runs, empty for unnamed.
// Kept: `#[wasm_bindgen]` JS ABI export (`web/src/kit/switcher.ts`) takes flat positional arrays.
#[wasm_bindgen(js_name = switcherRank)]
#[allow(clippy::too_many_arguments)]
pub fn switcher_rank(
    titles: Vec<String>,
    projects: Vec<String>,
    places: Vec<String>,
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
                place: places.get(i).map(String::as_str).filter(|p| !p.is_empty()),
                activity: activity.get(i).copied().unwrap_or_default() as i64,
                exited: flag & 1 != 0,
                is_project: flag & 2 != 0,
                current: flag & 4 != 0,
                muted: flag & 8 != 0,
                visited: visited.get(i).filter(|at| **at >= 0.0).map(|at| *at as i64),
            }
        })
        .collect();
    crate::switcher::rank(&choices, query, limit)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

/// A list's order with its muted entries after the rest, as
/// `switcher::unmuted_first` gives it: `muted[i]` is nonzero for a muted one.
#[wasm_bindgen(js_name = unmutedFirst)]
pub fn unmuted_first(muted: Vec<u8>) -> Vec<u32> {
    let muted: Vec<bool> = muted.iter().map(|m| *m != 0).collect();
    crate::switcher::unmuted_first(&muted)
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

/// The list a server sends, for a test server (the web's mock):
/// `{chats: [{id, group?, master, managers, createdMs, declared, exited}],
/// groups: [[id, title]], order, pinned, projects, empty: [[id, title]],
/// chatsId}` in,
/// the wire `list` out.
#[wasm_bindgen(js_name = listOrder)]
pub fn list_order(json: &str) -> String {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Chat {
        id: String,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        master: bool,
        #[serde(default)]
        managers: Vec<String>,
        #[serde(default)]
        created_ms: i64,
        #[serde(default)]
        declared: bool,
        #[serde(default)]
        exited: bool,
    }
    #[derive(serde::Deserialize)]
    struct Input {
        #[serde(default)]
        chats: Vec<Chat>,
        #[serde(default)]
        groups: Vec<(String, String)>,
        #[serde(default)]
        order: Vec<String>,
        #[serde(default)]
        pinned: Vec<String>,
        #[serde(default)]
        projects: Vec<String>,
        #[serde(default)]
        empty: Vec<(String, String)>,
        /// The Chats section's ID.
        #[serde(rename = "chatsId")]
        chats_id: String,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "{}".to_owned();
    };
    let chats: Vec<vendetta_list_order::Chat> = input
        .chats
        .iter()
        .map(|c| vendetta_list_order::Chat {
            id: &c.id,
            group: c.group.as_deref(),
            master: c.master,
            managers: c.managers.iter().map(String::as_str).collect(),
            created_ms: c.created_ms,
            declared: c.declared,
            exited: c.exited,
        })
        .collect();
    fn pairs(list: &[(String, String)]) -> Vec<(&str, &str)> {
        list.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
    }
    fn strs(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }
    let (groups, empty) = (pairs(&input.groups), pairs(&input.empty));
    let (order, pinned, projects) = (
        strs(&input.order),
        strs(&input.pinned),
        strs(&input.projects),
    );
    let inputs = vendetta_list_order::Inputs {
        groups: &groups,
        order: &order,
        pinned: &pinned,
        projects: &projects,
        empty: &empty,
        chats: &input.chats_id,
    };
    serde_json::to_string(&crate::chat_list::compute(&chats, &inputs)).unwrap_or_default()
}

/// What Mark as read covers: `{list, chats: [topic], projects: [section id]}`
/// in, topic IDs out, each once.
#[wasm_bindgen(js_name = listReadCovers)]
pub fn list_read_covers(json: &str) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Input {
        list: vendetta_app_wire::ChatList,
        #[serde(default)]
        chats: Vec<String>,
        #[serde(default)]
        projects: Vec<String>,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return Vec::new();
    };
    let chats: Vec<&str> = input.chats.iter().map(String::as_str).collect();
    let projects: Vec<&str> = input.projects.iter().map(String::as_str).collect();
    crate::chat_list::read_covers(&input.list, &chats, &projects)
}

/// The rows a reorder may move the row at `at` among: `{rows: [{depth,
/// band?}], at}` in, indices out, itself included.
#[wasm_bindgen(js_name = listSiblings)]
pub fn list_siblings(json: &str) -> Vec<u32> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(default)]
        depth: u32,
        #[serde(default)]
        band: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Input {
        #[serde(default)]
        rows: Vec<Row>,
        #[serde(default)]
        at: usize,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return Vec::new();
    };
    let rows: Vec<(u32, Option<crate::tree::KitBand>)> = input
        .rows
        .iter()
        .map(|row| {
            (
                row.depth,
                row.band.as_deref().and_then(crate::tree::KitBand::parse),
            )
        })
        .collect();
    crate::chat_list::siblings(&rows, input.at)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

/// The list as a reorder shows it before the server's comes back: `{list,
/// topics}` in, the wire `list` out.
#[wasm_bindgen(js_name = listMoved)]
pub fn list_moved(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Input {
        list: vendetta_app_wire::ChatList,
        #[serde(default)]
        topics: Vec<String>,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "{}".to_owned();
    };
    let topics: Vec<&str> = input.topics.iter().map(String::as_str).collect();
    serde_json::to_string(&crate::chat_list::moved(&input.list, &topics)).unwrap_or_default()
}

/// What Mark all as read covers: `{list, everyone: [topic]}` in, topic IDs
/// out: the Master, every row, then the rest.
#[wasm_bindgen(js_name = listReadAll)]
pub fn list_read_all(json: &str) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Input {
        list: vendetta_app_wire::ChatList,
        #[serde(default)]
        everyone: Vec<String>,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return Vec::new();
    };
    let everyone: Vec<&str> = input.everyone.iter().map(String::as_str).collect();
    crate::chat_list::read_all(&input.list, &everyone)
}

/// Open code-fence state at the end of `prefix` (`0` = outside fence).
#[wasm_bindgen(js_name = paceFenceState)]
pub fn pace_fence_state(prefix: &str) -> u8 {
    crate::pace::fence_state(prefix)
}

/// How many UTF-16 code units of the unshown `tail` of a reply being written
/// to reveal now, given the current line's shown `line_prefix`, open `fence`
/// state, `dt_ms` since the last advance, and whether the reply is `finishing`.
/// Returns `[deltaUtf16, nextFence, waitingForText]`.
#[wasm_bindgen(js_name = paceAdvance)]
pub fn pace_advance(
    line_prefix: &str,
    tail: &str,
    fence: u8,
    dt_ms: f64,
    finishing: bool,
) -> Vec<u32> {
    let step = crate::pace::advance_with_context(line_prefix, tail, fence, dt_ms, finishing);
    let utf16 = tail[..step.delta].encode_utf16().count() as u32;
    vec![utf16, step.fence as u32, u32::from(step.waiting)]
}
