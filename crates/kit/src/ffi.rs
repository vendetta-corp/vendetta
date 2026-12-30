//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from
//! them), where a core function or type cannot be exported as it is. Offsets
//! into text count UTF-8 bytes.
use crate::exports::{cue_edit, name_of, wire_name};
use crate::subtitles::KitCue;
use crate::tree::KitTreeRow;
use crate::{commands, fold, markdown, mentions};

/// Words and limits both apps show as they are (`constants`).
#[derive(uniffi::Record)]
pub struct KitConstants {
    pub changed_message: String,
    pub trust_note: String,
    pub no_reply: String,
    pub voice_seconds: i64,
    pub answer_guard_ms: i64,
    pub command_note_ms: i64,
    pub chats: String,
}

#[uniffi::export]
pub fn kit_constants() -> KitConstants {
    use crate::constants::*;
    KitConstants {
        changed_message: CHANGED_MESSAGE.into(),
        trust_note: TRUST_NOTE.into(),
        no_reply: NO_REPLY.into(),
        voice_seconds: VOICE_SECONDS,
        answer_guard_ms: ANSWER_GUARD_MS,
        command_note_ms: COMMAND_NOTE_MS,
        chats: CHATS.into(),
    }
}

/// What a chat whose agent runs an older build shows (`restart::update_label`).
#[uniffi::export]
pub fn update_label(provider: String, running: Option<String>) -> String {
    crate::restart::update_label(&provider, running.as_deref())
}

/// A chat's Stop control, from its topic's `stopping_ms` (`stop::stop_control`).
#[uniffi::export]
pub fn stop_control(stopping_ms: Option<i64>, now_ms: i64) -> crate::stop::KitStopControl {
    crate::stop::stop_control(stopping_ms, now_ms)
}

/// A project colour's name, as both apps show it.
/// `start` is a topic's `start` JSON; none when it cannot be read.
#[uniffi::export]
pub fn start_view(start: String, now_ms: i64) -> Option<crate::start::KitStartView> {
    let start = serde_json::from_str(&start).ok()?;
    Some(crate::start::start_view(&start, now_ms))
}

use vendetta_app_wire::RunKind;

/// A run's kind as the wire has it, as the bindings name it.
#[uniffi::remote(Record)]
pub struct RunKind {
    pub kind: String,
    pub name: String,
    pub glyph: String,
    pub svg: String,
    pub png: String,
}

/// Where the agent of the wire `Start` will run (`start::start_place`); it and
/// `workers`, the wire's list, as JSON.
#[uniffi::export]
pub fn start_place(start: String, workers: String) -> crate::start::KitStartPlace {
    let place = || {
        let start = serde_json::from_str(&start).ok()?;
        let workers: Vec<_> = serde_json::from_str(&workers).ok()?;
        Some(crate::start::start_place(&start, &workers))
    };
    place().unwrap_or_default()
}

/// Every view of the wire `Start`, as JSON, as time passes (`start::start_views`).
#[uniffi::export]
pub fn start_views(start: String) -> Vec<crate::start::KitTimedStart> {
    serde_json::from_str(&start)
        .map(|start| crate::start::start_views(&start))
        .unwrap_or_default()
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

/// A permission dialog's card, from its wire JSON; none when it is not one.
#[uniffi::export]
pub fn approval_card(
    approval: String,
    always: Option<String>,
    deny_words: bool,
) -> Option<crate::approval::ApprovalCard> {
    let approval = serde_json::from_str(&approval).ok()?;
    let always: Option<vendetta_app_wire::AlwaysAllow> =
        always.as_deref().and_then(|s| serde_json::from_str(s).ok());
    Some(crate::approval::card(
        &approval,
        always.as_ref(),
        deny_words,
    ))
}

/// One entry of the search popup's list (`switcher::Choice`): a chat, or a project.
#[derive(uniffi::Record)]
pub struct SwitcherChoice {
    pub title: String,
    /// A chat's project; empty for a project, the Master, or a chat in none.
    pub project: String,
    /// When it was last active, in milliseconds; a project's newest chat's.
    pub activity: i64,
    #[uniffi(default = 0)]
    pub created_ms: i64,
    pub exited: bool,
    pub muted: bool,
    pub is_project: bool,
    /// When this device last showed it, in milliseconds; none if never.
    pub visited: Option<i64>,
    /// It is the one shown now.
    pub current: bool,
    /// Where a chat runs (`place_full`); empty when unnamed.
    #[uniffi(default = "")]
    pub place: String,
}

/// The search popup's order for `query`, at most `limit`: indexes into `choices`.
#[uniffi::export]
pub fn switcher_rank(choices: Vec<SwitcherChoice>, query: String, limit: u32) -> Vec<u32> {
    let choices: Vec<crate::switcher::Choice> = choices
        .iter()
        .map(|c| crate::switcher::Choice {
            title: &c.title,
            project: Some(c.project.as_str()).filter(|p| !p.is_empty()),
            place: Some(c.place.as_str()).filter(|p| !p.is_empty()),
            activity: c.activity,
            exited: c.exited,
            muted: c.muted,
            is_project: c.is_project,
            visited: c.visited,
            current: c.current,
        })
        .collect();
    crate::switcher::rank(&choices, &query, limit as usize)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

/// A list's order with its muted entries after the rest, each keeping its order.
#[uniffi::export]
pub fn unmuted_first(muted: Vec<bool>) -> Vec<u32> {
    crate::switcher::unmuted_first(&muted)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

/// Whether the text has the query, ignoring case and diacritics.
#[uniffi::export]
pub fn fold_matches(query: String, text: String) -> bool {
    fold::Matcher::new(&query).matches(&text)
}

/// What the composer says while a message in a shared chat names a person.
/// A queued owner message with its shown text edited: the edit with the
/// references block's lines for the names it still has.
#[uniffi::export]
pub fn mention_edited(queued: String, edited: String) -> String {
    mentions::edited(&queued, &edited)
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

use crate::marks::{self, KitPoint, KitRect};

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

/// The sound an agent's alert makes when it arrives live at `now_ms`, as
/// the wire names it: within a minute of when it was due, never as history.
#[uniffi::export]
pub fn message_live_alert(
    from: String,
    history: bool,
    alert: Option<String>,
    ts: i64,
    timer_ends_ms: Option<i64>,
    now_ms: i64,
) -> Option<String> {
    let from = wire_name(&from)?;
    let alert = alert.as_deref().and_then(wire_name);
    crate::models::live_alert(from, history, alert, ts, timer_ends_ms, now_ms)
        .map(|sound| name_of(&sound))
}

/// `kind` as the wire names it; one the kit does not know reads as an agent's.
#[uniffi::export]
pub fn origin_label(kind: String, name: Option<String>) -> crate::models::KitOriginLabel {
    crate::models::origin_label(&crate::models::origin(&kind, name))
}

#[uniffi::export]
pub fn sharing_peer_state_label(state: String) -> String {
    crate::sharing::peer_state_label(&state).to_owned()
}

#[uniffi::export]
pub fn subtitle_parse(text: String) -> Option<Vec<KitCue>> {
    crate::subtitles::parse_vtt(&text)
}

#[uniffi::export]
pub fn subtitle_hint(cue: KitCue, text: String) -> Option<crate::subtitles::KitHint> {
    crate::subtitles::hint(&cue, &text)
}

#[uniffi::export]
pub fn subtitle_added_hint(text: String, cues: Vec<KitCue>) -> Option<crate::subtitles::KitHint> {
    crate::subtitles::added_hint(&text, &cues)
}

fn edit_name(edit: Option<vendetta_app_wire::CueEdit>) -> Option<String> {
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
    crate::subtitles::cue_problem(&mark, &blob, cues.as_deref(), spoken)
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
pub fn subtitle_role_words(role: Option<String>) -> String {
    let role = role.and_then(|role| serde_json::from_value(serde_json::Value::from(role)).ok());
    crate::subtitles::role_words(role).to_owned()
}

#[uniffi::export]
pub fn declared_line(paused: bool, idle_stopped: bool, failed: Option<String>) -> Option<String> {
    crate::files::declared_line(paused, idle_stopped, failed.as_deref())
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

/// The list of an agent's background jobs, over the one `held`: `jobs` is the wire's JSON, or the read `failed`.
#[uniffi::export]
pub fn jobs_view(
    held: Option<crate::agent_jobs::KitJobs>,
    jobs: Option<String>,
    failed: Option<String>,
    harness: Option<String>,
    subagents: bool,
) -> crate::agent_jobs::KitJobs {
    let answer = crate::agent_jobs::answer(jobs.as_deref(), failed);
    crate::agent_jobs::jobs_view(held, answer, harness.as_deref(), subagents)
}

/// The open job `held`, after an answer.
#[uniffi::export]
pub fn job_read(
    held: crate::agent_jobs::KitJobRead,
    jobs: Option<String>,
    failed: Option<String>,
) -> crate::agent_jobs::KitJobRead {
    crate::agent_jobs::job_read(held, crate::agent_jobs::answer(jobs.as_deref(), failed))
}

#[uniffi::export]
pub fn chat_notes(chat: crate::chat_notes::ChatHolds, now_ms: i64) -> Vec<String> {
    crate::chat_notes::chat_notes(&chat, now_ms)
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

/// `harnesses` is the snapshot's list, in JSON.
#[uniffi::export]
pub fn file_schedule_words(harnesses: String, schedule: KitFileSchedule) -> KitScheduleWords {
    let schedule = vendetta_app_wire::FileSchedule {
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
        target: crate::files::schedule_target(&crate::harnesses::read(&harnesses), &schedule),
    }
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
    let file: vendetta_app_wire::ProjectFile = serde_json::from_str(&file).ok()?;
    // Its schedules' words come from `file_schedule_words`, so no harnesses.
    let view = crate::files::view(&[], &file);
    Some(KitFileView {
        state_line: view.state_line,
        note: view.note.to_owned(),
        need: view.need.map(|need| name_of(&need)),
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

/// The page a `navigate` route opens in the viewer, the route as JSON; none
/// when it is no `page_view` of a page's name.
#[uniffi::export]
pub fn ui_page_view(route: String) -> Option<crate::ui::KitPageView> {
    crate::ui::page_view(&serde_json::from_str(&route).ok()?)
}

/// The page a `page_preview` node draws, the node as JSON; none for another kind.
#[uniffi::export]
pub fn ui_page_preview(node: String) -> Option<crate::ui::KitPagePreview> {
    crate::ui::page_preview(&serde_json::from_str(&node).ok()?)
}

/// The width a preview's page is laid out at before it is scaled to its box.
#[uniffi::export]
pub fn ui_preview_width() -> u32 {
    crate::ui::PREVIEW_WIDTH
}

#[uniffi::export]
pub fn schedule_target_label(target: String) -> String {
    crate::schedules::target_label(&target).to_owned()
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

/// A chat with only what a tree function reads of it set.
fn topic(
    title: &str,
    state: crate::models::AgentState,
    activity: i64,
) -> crate::tree::TreeTopic<'_> {
    crate::tree::TreeTopic {
        id: "",
        title,
        state,
        activity,
        declared: false,
    }
}

/// The rows whose titles hold `query`, each team kept whole under a match.
#[uniffi::export]
pub fn tree_matching(rows: Vec<KitTreeRow>, titles: Vec<String>, query: String) -> Vec<KitTreeRow> {
    let topics: Vec<crate::tree::TreeTopic> = titles
        .iter()
        .map(|title| topic(title, crate::models::AgentState::Unknown, 0))
        .collect();
    crate::tree::matching(&rows, &topics, &query)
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
        .map(|alive| {
            let state = if *alive {
                crate::models::AgentState::Running
            } else {
                crate::models::AgentState::Exited
            };
            topic("", state, 0)
        })
        .collect();
    let (live, ended) = crate::tree::live_and_ended(&rows, &topics, &[]);
    KitLiveAndEnded { live, ended }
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

// MARK: Photo references and edits

/// Shapes (JSON) on the part a crop keeps, `aspect` width over height before it.
#[uniffi::export]
pub fn photo_edit_cropped(shapes: String, crop: KitRect, aspect: f64) -> String {
    let shapes = crate::photo_edit::from_json(&shapes);
    crate::photo_edit::to_json(&crate::photo_edit::cropped(&shapes, crop, aspect))
}

/// An arrow's head in pixels: tip, two barbs, and where its line ends.
#[uniffi::export]
pub fn photo_edit_arrow_head(from: KitPoint, to: KitPoint, width: f64) -> Vec<KitPoint> {
    crate::photo_edit::arrow_head([from.x, from.y], [to.x, to.y], width)
        .into_iter()
        .map(|[x, y]| KitPoint { x, y })
        .collect()
}
/// Result of one streaming pace step (`pace::advance_with_context`).
#[derive(uniffi::Record)]
pub struct KitPaceStep {
    pub delta: u32,
    pub fence: u8,
    pub waiting: bool,
}

/// Open code-fence state at the end of `prefix` (`0` = outside fence).
#[uniffi::export]
pub fn pace_fence_state(prefix: String) -> u8 {
    crate::pace::fence_state(&prefix)
}

/// How many UTF-8 bytes of the unshown `tail` of a reply being written to
/// reveal now, given the current line's shown `line_prefix`, open `fence`
/// state, `dt_ms` since the last advance, and whether the reply is `finishing`.
#[uniffi::export]
pub fn pace_advance(
    line_prefix: String,
    tail: String,
    fence: u8,
    dt_ms: f64,
    finishing: bool,
) -> KitPaceStep {
    let step = crate::pace::advance_with_context(&line_prefix, &tail, fence, dt_ms, finishing);
    KitPaceStep {
        delta: step.delta as u32,
        fence: step.fence,
        waiting: step.waiting,
    }
}
