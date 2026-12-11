//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from
//! them), where a core function or type cannot be exported as it is. Offsets
//! into text count UTF-8 bytes.
use crate::exports::{cue_edit, name_of, strs, wire_name};
use crate::subtitles::KitCue;
use crate::tree::{KitTree, KitTreeRow};
use crate::{commands, fold, markdown, mentions};

/// Words and limits both apps show as they are (`constants`).
#[derive(uniffi::Record)]
pub struct KitConstants {
    pub changed_message: String,
    pub trust_note: String,
    pub share_summary: String,
    pub only_sandboxes: String,
    pub no_reply: String,
    pub update_note: String,
    pub voice_seconds: i64,
    pub chats: String,
}

#[uniffi::export]
pub fn kit_constants() -> KitConstants {
    use crate::constants::*;
    KitConstants {
        changed_message: CHANGED_MESSAGE.into(),
        trust_note: TRUST_NOTE.into(),
        share_summary: SHARE_SUMMARY.into(),
        only_sandboxes: ONLY_SANDBOXES.into(),
        no_reply: NO_REPLY.into(),
        update_note: UPDATE_NOTE.into(),
        voice_seconds: VOICE_SECONDS,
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
pub fn approval_card(approval: String) -> Option<crate::approval::ApprovalCard> {
    serde_json::from_str(&approval)
        .ok()
        .map(|approval| crate::approval::card(&approval))
}

/// Where each message sits among the approvals next to it.
#[uniffi::export]
pub fn approval_group_places(approvals: Vec<bool>) -> Vec<crate::approval::GroupPlace> {
    crate::approval::group_places(&approvals)
}

/// One entry of the search popup's list (`switcher::Choice`): a chat, or a project.
#[derive(uniffi::Record)]
pub struct SwitcherChoice {
    pub title: String,
    /// A chat's project; empty for a project, the Master, or a chat in none.
    pub project: String,
    /// When it was last active, in milliseconds; a project's newest chat's.
    pub activity: i64,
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

/// Found messages' order: unmuted chats' first, each newest first, at most `limit`.
#[uniffi::export]
pub fn rank_hits(times: Vec<i64>, muted: Vec<bool>, limit: u32) -> Vec<u32> {
    crate::switcher::rank_hits(&times, &muted, limit as usize)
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

// MARK: Names, sharing, and providers.

use crate::providers;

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
pub fn sharing_name_taken(typed: String, taken: Vec<String>) -> bool {
    crate::sharing::person_name_taken(&typed, &strs(&taken))
}

#[uniffi::export]
pub fn sandbox_shown_state(state: String, change: Option<String>) -> String {
    crate::sharing::sandbox_shown_state(&state, change.as_deref()).to_owned()
}

#[uniffi::export]
pub fn sandbox_origin_label(origin: String) -> String {
    crate::sharing::sandbox_origin_label(&origin).to_owned()
}

#[uniffi::export]
pub fn sharing_plain_job_failure(kind: String, error: Option<String>) -> String {
    crate::sharing::plain_job_failure(&kind, error.as_deref().unwrap_or("")).to_owned()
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
    /// The chat has a `start`: listed whatever its state.
    #[uniffi(default = false)]
    pub start: bool,
    /// It holds unread messages the badge counts: listed even exited.
    #[uniffi(default = false)]
    pub unread: bool,
    /// Where it runs (`place_full`), which the filter matches too.
    #[uniffi(default = None)]
    pub place: Option<String>,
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
            start: t.start,
            unread: t.unread,
            place: t.place.as_deref().unwrap_or_default(),
        })
        .collect()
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
    crate::tree::tree(&list, &groups, &query)
}

/// What Mark all as read covers, by ID, each once: every chat, as home lists
/// them with exited chats shown, the Master first.
#[uniffi::export]
pub fn tree_read_all(topics: Vec<KitTreeTopic>, groups: Vec<KitGroup>) -> Vec<String> {
    let list = tree_topics(&topics);
    let groups: Vec<(&str, &str)> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.title.as_str()))
        .collect();
    crate::tree::read_all(&list, &groups)
        .into_iter()
        .map(|i| topics[i].id.clone())
        .collect()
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
            start: false,
            unread: false,
            place: "",
        })
        .collect();
    crate::tree::arrange(&tree, &topics, &strs(&projects), &strs(&chats))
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
            start: false,
            unread: false,
            place: "",
        })
        .collect()
}

/// The rows whose titles hold `query`, each team kept whole under a match.
#[uniffi::export]
pub fn tree_matching(rows: Vec<KitTreeRow>, titles: Vec<String>, query: String) -> Vec<KitTreeRow> {
    crate::tree::matching(&rows, &titled(&titles), &query)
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
            start: false,
            unread: false,
            place: "",
        })
        .collect();
    let (live, ended) = crate::tree::live_and_ended(&rows, &topics, &[]);
    KitLiveAndEnded { live, ended }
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
            start: false,
            unread: false,
            place: "",
        })
        .collect();
    let chats = crate::tree::simple_chats(&rows, &topics);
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

/// Which of Simple's chats, in their order, show before "Show N more".
#[uniffi::export]
pub fn tree_simple_shown(states: Vec<String>, expanded: bool, limit: u32) -> Vec<bool> {
    let states: Vec<crate::models::AgentState> = states
        .iter()
        .map(|s| crate::models::AgentState::parse(s))
        .collect();
    crate::tree::simple_shown(&states, expanded, limit as usize)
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

/// A harness's Login row on a place (`logins::row`); `options` is
/// `agents options`' JSON, `place` empty for the host. Empty when the
/// options do not read.
#[uniffi::export]
pub fn logins_row(
    options: String,
    place: String,
    provider: String,
) -> Vec<crate::logins::KitLoginEntry> {
    crate::logins::parse(&options)
        .map(|options| crate::logins::row(&options, &place, &provider))
        .unwrap_or_default()
}

/// What placement rules deny a harness on a place (`placement::verdict`);
/// none when the options do not read.
#[uniffi::export]
pub fn placement_verdict(
    options: String,
    place: String,
    provider: String,
) -> Option<crate::placement::KitPlacementVerdict> {
    let options = crate::logins::parse(&options)?;
    Some(crate::placement::verdict(&options, &place, &provider))
}

/// The indexes of a harness's models offered on the picked login
/// (`logins::models`).
#[uniffi::export]
pub fn logins_models(options: String, provider: String, login: String, source: String) -> Vec<u32> {
    crate::logins::parse(&options)
        .map(|options| crate::logins::models(&options, &provider, &login, &source))
        .unwrap_or_default()
}
