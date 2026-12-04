//! What both apps' bindings export alike: one body, exported to the web under
//! its `js_name` (`wasm`) and to iOS under its own name (`ffi`).
//! What differs between the apps (JSON or records, UTF-16 or UTF-8 offsets,
//! times as `f64` or `i64`) stays in `wasm.rs` and `ffi.rs`.
use crate::{commands, mentions};
#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::wasm_bindgen;

pub(crate) fn strs(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

/// A value from its name as the wire writes it.
pub(crate) fn wire_name<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::from(name)).ok()
}

/// A value's name as the wire writes it.
pub(crate) fn name_of<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn cue_edit(edit: Option<&str>) -> Option<vendetta_app_wire::CueEdit> {
    wire_name(edit?)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = kitVersion))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

/// Whether a refused restart's message asks to offer Force restart.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = restartOffersForce))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn restart_offers_force(message: &str) -> bool {
    crate::restart::offers_force(message)
}

/// What Force restart asks before it runs.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = forceRestartPrompt))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn force_restart_prompt() -> String {
    crate::restart::FORCE_RESTART_PROMPT.into()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = projectColorName))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn project_color_name(color: u32) -> String {
    crate::colors::project_color_name(color).to_owned()
}

/// How a question or approval can still be answered, or why not, from its
/// wire `answerable` JSON; none while it can be answered now.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = answerableNote))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn answerable_note(answerable: &str) -> Option<String> {
    let answerable = serde_json::from_str(answerable).ok()?;
    crate::approval::answerable_note(Some(&answerable))
}

/// Whether a question's or approval's buttons show, from its wire `answerable`
/// JSON (none when it has none) and the chat's share: `linked` in another
/// person's chat, none in one's own.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = questionShowsButtons))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn question_shows_buttons(
    has_buttons: bool,
    answerable: Option<String>,
    shared: Option<bool>,
    approval: bool,
) -> bool {
    let answerable = answerable.and_then(|json| serde_json::from_str(&json).ok());
    crate::question::shows_buttons(has_buttons, answerable.as_ref(), shared, approval)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = mentionTyping))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn mention_typing(text: &str) -> Option<String> {
    mentions::typing(text).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = mentionMatches))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn mention_matches(fields: Vec<String>, term: &str) -> bool {
    mentions::matches(&strs(&fields), term)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = noteWarning))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn note_warning() -> String {
    mentions::NOTE_WARNING.to_owned()
}

/// The people of a shared chat a message names, as indexes into `names`.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = notePeopleNamed))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn note_people_named(text: &str, names: Vec<String>) -> Vec<u32> {
    mentions::people_named(text, &strs(&names))
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

/// A note's heading, from its `note` JSON: "Ana to you".
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = noteHeading))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn note_heading(note: &str) -> String {
    serde_json::from_str::<vendetta_app_wire::Note>(note)
        .map(|note| mentions::heading(&note))
        .unwrap_or_default()
}

/// An owner message's text as shown and its mention links, as JSON
/// `{text, mentions}`; none when it has no references block.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = mentionShown))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn mention_shown(text: &str) -> Option<String> {
    mentions::shown(text)
        .map(|(text, links)| serde_json::json!({"text": text, "mentions": links}).to_string())
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = slashTyping))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn slash_typing(text: &str) -> Option<String> {
    commands::typing(text).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = slashSourceLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn slash_source_label(source: &str) -> Option<String> {
    commands::source_label(source).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = markNoteLength))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn mark_note_length(note: &str) -> u32 {
    crate::marks::note_length(note) as u32
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = markFitted))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn mark_fitted(note: &str) -> String {
    crate::marks::fitted(note).to_owned()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = displayNameProblem))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn name_display_problem(name: &str) -> Option<String> {
    crate::names::display_name_problem(name).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = instanceNameProblem))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn name_instance_problem(name: &str) -> Option<String> {
    crate::names::instance_name_problem(name).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sharedWith))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn name_shared_with(names_: Vec<String>) -> Option<String> {
    crate::names::shared_with(&strs(&names_))
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = providerStatusLine))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn provider_status_line(
    status: &str,
    account: Option<String>,
    detail: Option<String>,
) -> String {
    crate::providers::status_line(status, account.as_deref(), detail.as_deref())
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = providerButtons))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn provider_buttons(origin: &str, actions: Vec<String>, showing_flow: bool) -> Vec<String> {
    crate::providers::buttons(origin, &strs(&actions), showing_flow)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = providerEntryStatus))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn provider_entry_status(status: &str) -> Option<String> {
    crate::providers::entry_status(status).map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = providerEntryDetail))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn provider_entry_detail(status: &str, detail: Option<String>) -> Option<String> {
    crate::providers::entry_detail(status, detail.as_deref()).map(str::to_owned)
}

/// An alert sound's name as settings show it; `sound` as the wire names it.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = alertLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn alert_label(sound: &str) -> String {
    wire_name(sound).map_or_else(String::new, |sound| {
        crate::models::alert_label(sound).to_owned()
    })
}

/// Whether a chat in `state` needs the owner: an approval or a question.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = agentNeedsAttention))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn agent_needs_attention(state: &str) -> bool {
    crate::models::AgentState::parse(state).needs_attention()
}

/// The origin's label as one line, for screen readers and quotes.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = originTitle))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn origin_title(kind: &str, name: Option<String>) -> String {
    crate::models::origin_title(&crate::models::origin(kind, name))
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sharingInstanceStatus))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sharing_instance_status(
    worker_running: bool,
    linked: bool,
    current: bool,
    state: &str,
) -> String {
    crate::sharing::instance_status(worker_running, linked, current, state)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxStateLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_state_label(state: &str) -> String {
    crate::sharing::sandbox_project_state_label(state).to_owned()
}

/// For web; iOS reads it through `ffi::sandbox_origin_label`.
#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = sandboxOriginLabel)]
pub fn sandbox_origin_label(origin: &str) -> String {
    crate::sharing::sandbox_origin_label(origin).to_owned()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxChangeLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_change_label(change: &str) -> String {
    crate::sharing::sandbox_change_label(change).to_owned()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxShownError))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_shown_error(
    state: &str,
    error: Option<String>,
    change: Option<String>,
) -> Option<String> {
    crate::sharing::sandbox_shown_error(state, error.as_deref(), change.as_deref())
        .map(str::to_owned)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = sandboxFolderName))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn sandbox_folder_name(path: &str) -> String {
    crate::sharing::folder_name(path).to_owned()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = subtitleTrackTitle))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn subtitle_track_title(label: &str, language: Option<String>) -> String {
    crate::subtitles::track_title(label, language.as_deref())
}

/// Across the send: the marks and media as the wire has them, and the loaded
/// cues by track (`subtitles::KitCue`s), in JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = subtitleSendProblem))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn subtitle_send_problem(marks: &str, media: &str, cues: &str) -> Option<String> {
    let (marks, media, cues) = crate::subtitles::read_send(marks, media, cues)?;
    crate::subtitles::send_problem(&marks, &media, &cues)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = subtitleCueWords))]
#[cfg_attr(feature = "ffi", uniffi::export)]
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

/// A file need's tag and what a screen reader says of it: `trust`, `invalid`, or `approval`.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = fileNeedWords))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn file_need_words(need: &str) -> Vec<String> {
    wire_name::<crate::files::Need>(need).map_or_else(Vec::new, |need| {
        vec![need.tag().to_owned(), need.spoken().to_owned()]
    })
}

/// The most pressing of a project's files' needs, each as `file_need_words` takes it.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = filesMostPressing))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn files_most_pressing(needs: Vec<String>) -> Option<String> {
    let needs = needs
        .iter()
        .filter_map(|need| wire_name::<crate::files::Need>(need));
    crate::files::most_pressing(needs).map(|need| name_of(&need))
}

/// The harness ids a target (`new`, `reuse`, `session`) can start or prompt;
/// `harnesses` is the snapshot's list, in JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = scheduleTargetProviders))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn schedule_target_providers(harnesses: &str, target: &str) -> Vec<String> {
    crate::schedules::target_providers(&crate::harnesses::read(harnesses), target)
}

/// `schedules` `list` read: whether the scheduler runs, and its schedules
/// (`schedules::Schedule`s) as JSON, by title.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = schedulesRead))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn schedules_read(json: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let (running, list) = crate::schedules::status(&value);
    serde_json::json!({"running": running, "schedules": list}).to_string()
}

/// A schedule's runs (`schedules::Run`s), newest first, as JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = scheduleRunsRead))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn schedule_runs_read(json: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    serde_json::to_string(&crate::schedules::runs(&value)).unwrap_or_default()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = taskStatusLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn task_status_label(status: &str) -> String {
    crate::tasks::status_label(status).to_owned()
}

/// `harnesses` is the snapshot's list, in JSON.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = wordsProviderName))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn words_provider_name(harnesses: &str, provider: &str) -> String {
    crate::words::provider_name(&crate::harnesses::read(harnesses), provider)
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = pageWaitingText))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn page_waiting_text(delivery: Option<String>, reason: Option<String>) -> String {
    crate::pages::waiting_text(delivery.as_deref(), reason.as_deref())
}

/// Of `photos`, the attachment numbers that are photos, those the text names.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = photoReferences))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn photo_references(text: &str, photos: Vec<u32>) -> Vec<u32> {
    mentions::photo_references(text, &photos)
}

/// A message on its way with the references lines for the photos it names.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = photoOutgoing))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn photo_outgoing(text: &str, named: Vec<u32>, attachments: u32) -> String {
    mentions::with_photo_references(text, &named, attachments as usize)
}

/// Shapes (JSON, `photo_edit::Shape`) after a quarter turn clockwise.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = photoEditRotated))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn photo_edit_rotated(shapes: &str) -> String {
    crate::photo_edit::to_json(&crate::photo_edit::rotated(&crate::photo_edit::from_json(
        shapes,
    )))
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = photoEditColors))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn photo_edit_colors() -> Vec<String> {
    crate::photo_edit::COLORS
        .iter()
        .map(|c| (*c).to_owned())
        .collect()
}

#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = photoEditWidths))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn photo_edit_widths() -> Vec<f64> {
    crate::photo_edit::WIDTHS.to_vec()
}

/// What a member's team tag reads after its glyph: `also `, the first
/// managers' names in at most `limit` characters each, then how many more.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = teamMemberNames))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn team_member_names(names: Vec<String>, also: bool, limit: u32) -> String {
    crate::team::member_names(&names, also, limit as usize)
}

/// What a member's team tag says aloud.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = teamMemberSpoken))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn team_member_spoken(names: Vec<String>, also: bool) -> String {
    crate::team::member_spoken(&names, also)
}

/// A name shortened as a team tag shortens it.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = teamShortened))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn team_shortened(name: &str, limit: u32) -> String {
    crate::team::shortened(name, limit as usize)
}
