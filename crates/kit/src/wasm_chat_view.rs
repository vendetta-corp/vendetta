//! What the open chat and its menus show, for the web client: the chat menu
//! ([`crate::chat_menu`]), its arguments and answer as JSON, and a message read
//! from its wire JSON, the running turn's start, and the current tool.
use crate::chat_menu;
use crate::models::{AgentState, Topic};
use crate::wasm_chat::WebChatEngine;
use serde::Deserialize;
use std::collections::HashMap;
use vendetta_app_wire as wire;
use wasm_bindgen::prelude::*;

/// What the menus read of a chat as the web holds it (`wasm_chat::topic`'s JSON).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct WebTopic {
    state: String,
    master: bool,
    manager: bool,
    team_updates: Option<bool>,
    managers: Vec<String>,
    muted: bool,
    kept: bool,
    ephemeral: bool,
    snoozed_until_ms: Option<i64>,
    settled: Option<wire::Settled>,
    stopping_ms: Option<i64>,
    stale_build: Option<wire::StaleBuild>,
    headless: bool,
    sandbox: Option<wire::AgentSandbox>,
    provider: Option<String>,
    deletion: Option<crate::deletion::Note>,
    declared: Option<wire::Declared>,
    shared: Option<wire::SharedFrom>,
    start: Option<wire::Start>,
    ended: Option<String>,
    group_chat: Option<wire::TopicGroup>,
}

/// The menus' [`chat_menu::Chat`] of a chat's web JSON; none for the root chat.
fn menu_chat(topic: Option<&str>) -> chat_menu::Chat {
    let Some(t) = topic.and_then(|json| serde_json::from_str::<WebTopic>(json).ok()) else {
        return chat_menu::Chat::default();
    };
    chat_menu::Chat::of(&Topic {
        state: AgentState::parse(&t.state),
        master: t.master,
        manager: t.manager,
        team_updates: t.team_updates,
        managers: t.managers,
        muted: t.muted,
        kept: t.kept,
        ephemeral: t.ephemeral,
        snoozed_until_ms: t.snoozed_until_ms,
        settled: t.settled,
        stopping_ms: t.stopping_ms,
        stale_build: t.stale_build,
        headless: t.headless,
        sandbox: t.sandbox,
        provider: t.provider,
        deletion: t.deletion.map(|note| wire::TopicDeletion {
            state: note.state,
            computer: None,
            reason: None,
        }),
        declared: t.declared,
        shared: t.shared,
        start: t.start,
        ended: t.ended,
        group_chat: t.group_chat,
        ..Topic::default()
    })
}

/// A chat's menu as JSON sections of `{action, title, destructive, enabled,
/// badge}`, from the chat's web JSON (none for the root chat), its
/// [`chat_menu::Context`] as JSON, and `names`, its managers' titles by chat.
/// `kind` is `row` (the default), `bar`, or `swipes` (leading, then trailing).
#[wasm_bindgen(js_name = chatMenu)]
pub fn chat_menu(kind: &str, topic: Option<String>, context: &str, names: &str) -> String {
    let chat = menu_chat(topic.as_deref());
    let context: chat_menu::Context = serde_json::from_str(context).unwrap_or_default();
    let names: HashMap<String, String> = serde_json::from_str(names).unwrap_or_default();
    let sections = match kind {
        "bar" => chat_menu::bar(&chat, &context),
        "swipes" => chat_menu::swipes(&chat, &context).into(),
        _ => chat_menu::menu(&chat, &context, &|id| names.get(id).cloned()),
    };
    serde_json::to_string(&sections).unwrap_or_default()
}

/// What the screens of a group say that never changes, as JSON `{adding, asksNobody, agents,
/// deleting, leaving, noPeople, fromNow, all}` ([`crate::group`]).
#[wasm_bindgen(js_name = groupWords)]
pub fn group_words() -> String {
    use crate::group::{ADDING, AGENTS, ALL, ASKS_NOBODY, DELETING, FROM_NOW, LEAVING, NO_PEOPLE};
    serde_json::json!({
        "adding": ADDING, "asksNobody": ASKS_NOBODY, "agents": AGENTS,
        "deleting": DELETING, "leaving": LEAVING, "noPeople": NO_PEOPLE, "fromNow": FROM_NOW,
        "all": ALL,
    })
    .to_string()
}

/// A new group's title from its agents' names ([`crate::group::title_of`]).
#[wasm_bindgen(js_name = groupTitleOf)]
pub fn group_title_of(names: Vec<String>) -> String {
    crate::group::title_of(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Whether `provider` declares the `headless` capability, from the snapshot's
/// `harnesses` JSON (`crate::harnesses::supports_headless`).
#[wasm_bindgen(js_name = harnessSupportsHeadless)]
pub fn harness_supports_headless(harnesses: &str, provider: Option<String>) -> bool {
    crate::harnesses::supports_headless(&crate::harnesses::read(harnesses), provider.as_deref())
}

/// Whether the open chat's bar offers Restart now, from the chat's web JSON
/// ([`chat_menu::restart_offered`]).
#[wasm_bindgen(js_name = chatRestartOffered)]
pub fn chat_restart_offered(topic: &str, unreachable: bool) -> bool {
    chat_menu::restart_offered(&menu_chat(Some(topic)), unreachable)
}

/// Whether an agent's details offer another login, from the chat's web JSON
/// ([`chat_menu::login_offered`]).
#[wasm_bindgen(js_name = chatLoginOffered)]
pub fn chat_login_offered(topic: &str, unreachable: bool, restart_login: bool) -> bool {
    chat_menu::login_offered(&menu_chat(Some(topic)), unreachable, restart_login)
}

/// The manager whose team Remove from manager leaves a chat, given as its web
/// JSON, drawn beneath `under` ([`chat_menu::leaving`]); none for every team.
#[wasm_bindgen(js_name = chatLeaving)]
pub fn chat_leaving(topic: &str, under: Option<String>) -> Option<String> {
    chat_menu::leaving(&menu_chat(Some(topic)), under.as_deref()).map(str::to_owned)
}

/// Linked owner computers without the one the chat is on (`chat_move::targets`), as JSON.
#[wasm_bindgen(js_name = chatMoveTargets)]
pub fn chat_move_targets(
    workers_json: &str,
    topic_worker_id: Option<String>,
    self_worker: Option<String>,
) -> String {
    let workers: Vec<wire::WorkerAddress> = serde_json::from_str(workers_json).unwrap_or_default();
    serde_json::to_string(&crate::chat_move::targets(
        &workers,
        topic_worker_id.as_deref(),
        self_worker.as_deref(),
    ))
    .unwrap_or_else(|_| "[]".into())
}

/// The name of the computer the chat is on (`chat_move::current_computer`).
#[wasm_bindgen(js_name = chatMoveCurrentComputer)]
pub fn chat_move_current_computer(
    workers_json: &str,
    topic_worker_id: Option<String>,
    topic_worker_name: Option<String>,
    self_worker: Option<String>,
) -> Option<String> {
    let workers: Vec<wire::WorkerAddress> = serde_json::from_str(workers_json).unwrap_or_default();
    crate::chat_move::current_computer(
        &workers,
        topic_worker_id.as_deref(),
        topic_worker_name.as_deref(),
        self_worker.as_deref(),
    )
}

/// Whether `provider` declares `moves` (`chat_move::harness_moves`).
#[wasm_bindgen(js_name = chatMoveHarnessMoves)]
pub fn chat_move_harness_moves(provider: Option<String>, harnesses_json: &str) -> bool {
    let harnesses = crate::harnesses::read(harnesses_json);
    crate::chat_move::harness_moves(provider.as_deref(), &harnesses)
}

/// What the confirmation step says stays behind (`chat_move::confirm_sentence`).
#[wasm_bindgen(js_name = chatMoveConfirmSentence)]
pub fn chat_move_confirm_sentence(to: &str, in_turn: bool) -> String {
    crate::chat_move::confirm_sentence(to, in_turn)
}

/// Whether Details → Host offers the move dropdown (`chat_move::can_move_chat`).
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
#[wasm_bindgen(js_name = chatMoveCanMoveChat)]
pub fn chat_move_can_move_chat(
    workers_json: &str,
    harnesses_json: &str,
    provider: Option<String>,
    topic_worker_id: Option<String>,
    self_worker: Option<String>,
    master: bool,
    has_sandbox: bool,
    declared: bool,
    shared: bool,
    starting: bool,
    move_unsupported: bool,
    moving: bool,
) -> bool {
    let workers: Vec<vendetta_app_wire::WorkerAddress> =
        serde_json::from_str(workers_json).unwrap_or_default();
    let harnesses = crate::harnesses::read(harnesses_json);
    crate::chat_move::can_move_chat(
        &workers,
        &harnesses,
        provider.as_deref(),
        topic_worker_id.as_deref(),
        self_worker.as_deref(),
        master,
        has_sandbox,
        declared,
        shared,
        starting,
        move_unsupported,
        moving,
    )
}

/// Computers listed in Details → Host (`chat_move::host_options`), as JSON.
#[wasm_bindgen(js_name = chatMoveHostOptions)]
pub fn chat_move_host_options(
    workers_json: &str,
    topic_worker_id: Option<String>,
    self_worker: Option<String>,
    moving_to: Option<String>,
    project_id: Option<String>,
    project_places_json: Option<String>,
) -> String {
    let workers: Vec<vendetta_app_wire::WorkerAddress> =
        serde_json::from_str(workers_json).unwrap_or_default();
    let places: Option<Vec<vendetta_app_wire::ProjectPlace>> = project_places_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    serde_json::to_string(&crate::chat_move::host_options(
        &workers,
        topic_worker_id.as_deref(),
        self_worker.as_deref(),
        moving_to.as_deref(),
        project_id.as_deref(),
        places.as_deref(),
    ))
    .unwrap_or_else(|_| "[]".into())
}

/// Short status shown beside the target host while waiting or moving (`chat_move::host_status`).
#[wasm_bindgen(js_name = chatMoveHostStatus)]
pub fn chat_move_host_status(state: Option<String>, waiting: Option<String>) -> String {
    crate::chat_move::host_status(state.as_deref(), waiting.as_deref())
}

/// The banner shown while a chat waits to move or moves (`chat_move::banner`), as JSON.
#[wasm_bindgen(js_name = chatMoveBanner)]
pub fn chat_move_banner(
    to: &str,
    from: Option<String>,
    state: Option<String>,
    waiting: Option<String>,
    trouble: Option<String>,
) -> String {
    serde_json::to_string(&crate::chat_move::banner(
        to,
        from.as_deref(),
        state.as_deref(),
        waiting.as_deref(),
        trouble.as_deref(),
    ))
    .unwrap_or_default()
}

/// Decides how to handle a refusal from `agents move` (`chat_move::decide`), as JSON.
#[wasm_bindgen(js_name = chatMoveDecide)]
pub fn chat_move_decide(reason: Option<String>, message: &str) -> String {
    serde_json::to_string(&crate::chat_move::decide(reason.as_deref(), message)).unwrap_or_default()
}

/// A message frame's payload as the engine reads it, as the web's `Message`
/// JSON; none when it is not one.
#[wasm_bindgen(js_name = messageFromWire)]
pub fn message_from_wire(json: &str) -> Option<String> {
    // A null field is read as an absent one, as the engine reads frames.
    let mut value = serde_json::from_str(json).ok()?;
    crate::chat::strip_nulls(&mut value);
    crate::models::Message::from_json(value).map(|m| crate::wasm_chat::message_json(&m))
}

/// What an agent state reads as: "Ready", "Question waiting".
#[wasm_bindgen(js_name = agentStateLabel)]
pub fn agent_state_label(state: &str) -> String {
    crate::models::AgentState::parse(state).label().to_owned()
}

/// A composer's Markdown as styled lines, as JSON `[{block, runs: [{text, style, link?}], fence?}]`.
#[wasm_bindgen(js_name = richParse)]
pub fn rich_parse(markdown: &str) -> String {
    serde_json::to_string(&crate::rich_text::parse(markdown)).unwrap_or_default()
}

/// Styled lines, as `richParse` gives them, as the Markdown a composer sends.
#[wasm_bindgen(js_name = richWrite)]
pub fn rich_write(paragraphs: &str) -> String {
    let paragraphs: Vec<crate::rich_text::Paragraph> =
        serde_json::from_str(paragraphs).unwrap_or_default();
    crate::rich_text::write(&paragraphs)
}

/// One line's inline Markdown as JSON runs.
#[wasm_bindgen(js_name = richInline)]
pub fn rich_inline(text: &str) -> String {
    serde_json::to_string(&crate::rich_text::inline(text)).unwrap_or_default()
}

/// JSON runs as one line's inline Markdown.
#[wasm_bindgen(js_name = richInlineMarkdown)]
pub fn rich_inline_markdown(runs: &str) -> String {
    let runs: Vec<crate::rich_text::Run> = serde_json::from_str(runs).unwrap_or_default();
    crate::rich_text::inline_markdown(&runs)
}

/// A code block's colored runs as JSON `[{text, kind}]` (`crate::highlight`).
#[wasm_bindgen(js_name = codeTokens)]
pub fn code_tokens(code: &str, language: Option<String>) -> String {
    serde_json::to_string(&crate::highlight::highlight(code, language.as_deref()))
        .unwrap_or_default()
}

/// A message's Markdown blocks and the blocks that show collapsed, from the
/// start and from the end, as JSON `{blocks, start: {start, end,
/// collapsible}, end}` (`excerpt::rendered`).
#[wasm_bindgen(js_name = markdownRendered)]
pub fn markdown_rendered(text: &str) -> String {
    serde_json::to_string(&crate::excerpt::rendered(text)).unwrap_or_default()
}

/// Plain text with its bare addresses as links, as JSON runs (`markdown::linked`).
#[wasm_bindgen(js_name = markdownLinked)]
pub fn markdown_linked(text: &str) -> String {
    serde_json::to_string(&crate::markdown::linked(text)).unwrap_or_default()
}

/// The reference a link names, as JSON `{hash, anchor?}` (`crate::references`).
#[wasm_bindgen(js_name = referenceParse)]
pub fn reference_parse(link: &str) -> Option<String> {
    crate::references::parse(link).and_then(|r| serde_json::to_string(&r).ok())
}

/// A reference from a hash and maybe an anchor, as JSON; none without a valid hash.
#[wasm_bindgen(js_name = referenceOfParts)]
pub fn reference_of_parts(hash: &str, anchor: Option<String>) -> Option<String> {
    crate::references::of_parts(hash, anchor.as_deref())
        .and_then(|r| serde_json::to_string(&r).ok())
}

/// The hash naming a conversation by its key.
#[wasm_bindgen(js_name = conversationHash)]
pub fn conversation_hash(key: &str) -> String {
    crate::references::conversation_hash(key)
}

fn tools_in(tools: &str) -> Vec<crate::models::ToolCall> {
    let tools: Vec<vendetta_app_wire::ToolCall> = serde_json::from_str(tools).unwrap_or_default();
    tools
        .into_iter()
        .map(|t| crate::models::ToolCall {
            name: t.name,
            detail: t.detail,
            done: t.done,
        })
        .collect()
}

/// A tool call as the web's `ToolCall` JSON: `{name, detail?, done?}`.
fn tool_json(call: crate::models::ToolCall) -> serde_json::Value {
    let mut out = serde_json::json!({ "name": call.name });
    if let Some(detail) = call.detail {
        out["detail"] = detail.into();
    }
    if call.done {
        out["done"] = true.into();
    }
    out
}

/// A chat's current tool while its agent, in `state`, runs, as JSON `{call,
/// others}`; `tools` its calls as JSON (`models::topic_tool`).
#[wasm_bindgen(js_name = topicTool)]
pub fn topic_tool(state: &str, tools: &str) -> Option<String> {
    let state = crate::models::AgentState::parse(state);
    crate::models::topic_tool(state, &tools_in(tools)).map(|current| {
        serde_json::json!({ "call": tool_json(current.call), "others": current.others }).to_string()
    })
}

/// What a subagent is doing as a JSON call, `tools` its calls as JSON
/// (`models::subagent_tool`).
#[wasm_bindgen(js_name = subagentTool)]
pub fn subagent_tool(tools: &str) -> Option<String> {
    crate::models::subagent_tool(&tools_in(tools)).map(|call| tool_json(call).to_string())
}

#[wasm_bindgen(js_class = ChatEngine)]
impl WebChatEngine {
    /// When a chat's running turn began, in milliseconds, over every message
    /// held: the worker's `started`, else the owner's prompt, never after
    /// `seen` (`models::turn_start`).
    #[wasm_bindgen(js_name = turnStart)]
    pub fn turn_start(&self, topic: Option<String>, started: Option<f64>, seen: f64) -> f64 {
        let started = started.map(|ms| ms as i64);
        self.chat.turn_start(topic.as_deref(), started, seen as i64) as f64
    }

    /// The chat held here a conversation hash names, `linked` the tapped
    /// message's refs as JSON (`references::topic_of`).
    #[wasm_bindgen(js_name = referenceTopic)]
    pub fn reference_topic(&self, hash: &str, linked: Option<String>) -> Option<String> {
        let linked: Vec<vendetta_app_wire::Ref> = linked
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        crate::references::topic_of(&self.chat.state, hash, &linked)
    }

    /// The message a reply's anchor names in a chat (`references::reply`).
    #[wasm_bindgen(js_name = referenceReply)]
    pub fn reference_reply(&self, topic: Option<String>, anchor: &str) -> Option<String> {
        self.chat.reference_reply(topic.as_deref(), anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::menu_chat;

    #[test]
    fn the_menu_reads_a_managers_team_updates_override() {
        let on = menu_chat(Some(r#"{"id":"a","manager":true,"teamUpdates":true}"#));
        let none = menu_chat(Some(r#"{"id":"a","manager":true}"#));
        assert!(on.team_updates);
        assert!(!none.team_updates);
    }
}
