//! What the open chat and its menus show, for the iOS kit through UniFFI:
//! the chat menu ([`crate::chat_menu`]), a message read from its wire JSON,
//! agent states' labels, the running turn's start, and the current tool.
use crate::ffi_chat::{ChatEngine, KitTool};
use crate::{chat_menu, rich_text};
use std::collections::HashMap;

/// [`chat_menu::Chat`], as the kit reads it of a chat ([`chat_menu::Chat::of`]).
#[derive(uniffi::Record)]
pub struct KitMenuChat {
    pub master: bool,
    pub manager: bool,
    pub team_updates: bool,
    pub managers: Vec<String>,
    pub muted: bool,
    pub kept: bool,
    pub ephemeral: bool,
    pub snoozed: bool,
    pub settled: bool,
    pub declared: bool,
    pub startable: bool,
    pub starting: bool,
    pub retry: bool,
    pub running: bool,
    pub exited: bool,
    pub over: bool,
    pub shared: Option<bool>,
    pub stopping: bool,
    pub update: bool,
    pub delete_waits: bool,
    pub delete_sent: bool,
    pub sandbox: bool,
    pub in_turn: bool,
    pub headless: bool,
    pub group: bool,
    pub group_away: bool,
    pub group_closed: bool,
    pub group_guest: bool,
}

impl From<KitMenuChat> for chat_menu::Chat {
    fn from(chat: KitMenuChat) -> Self {
        chat_menu::Chat {
            master: chat.master,
            manager: chat.manager,
            team_updates: chat.team_updates,
            managers: chat.managers,
            muted: chat.muted,
            kept: chat.kept,
            ephemeral: chat.ephemeral,
            snoozed: chat.snoozed,
            settled: chat.settled,
            declared: chat.declared,
            startable: chat.startable,
            starting: chat.starting,
            retry: chat.retry,
            running: chat.running,
            exited: chat.exited,
            over: chat.over,
            shared: chat.shared,
            stopping: chat.stopping,
            update: chat.update,
            delete_waits: chat.delete_waits,
            delete_sent: chat.delete_sent,
            sandbox: chat.sandbox,
            in_turn: chat.in_turn,
            headless: chat.headless,
            group: chat.group,
            group_away: chat.group_away,
            group_closed: chat.group_closed,
            group_guest: chat.group_guest,
        }
    }
}

/// What the screens of a group say that never changes ([`crate::group`]).
#[derive(uniffi::Record)]
pub struct KitGroupWords {
    pub adding: String,
    pub asks_nobody: String,
    pub agents: String,
    pub deleting: String,
    pub leaving: String,
    pub no_people: String,
    pub from_now: String,
    pub all: String,
}

#[uniffi::export]
pub fn group_words() -> KitGroupWords {
    use crate::group::{ADDING, AGENTS, ALL, ASKS_NOBODY, DELETING, FROM_NOW, LEAVING, NO_PEOPLE};
    KitGroupWords {
        adding: ADDING.into(),
        asks_nobody: ASKS_NOBODY.into(),
        agents: AGENTS.into(),
        deleting: DELETING.into(),
        leaving: LEAVING.into(),
        no_people: NO_PEOPLE.into(),
        from_now: FROM_NOW.into(),
        all: ALL.into(),
    }
}

/// A new group's title from its agents' names ([`crate::group::title_of`]).
#[uniffi::export]
pub fn group_title_of(names: Vec<String>) -> String {
    crate::group::title_of(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Whether an agent's details offer another login ([`chat_menu::login_offered`]).
#[uniffi::export]
pub fn login_offered(chat: KitMenuChat, unreachable: bool, restart_login: bool) -> bool {
    chat_menu::login_offered(&chat.into(), unreachable, restart_login)
}

/// [`chat_menu::Context`].
#[derive(uniffi::Record)]
pub struct KitMenuContext {
    pub window: bool,
    pub interrupt: bool,
    pub voice: bool,
    pub voice_mode: bool,
    pub unread: bool,
    pub unreachable: bool,
    pub host_away: bool,
    pub pinned: bool,
    pub under: Option<String>,
    pub pending: Vec<String>,
    pub root: bool,
    pub can_move: bool,
    pub harness_headless: bool,
    pub restart_headless: bool,
}

/// Which of a chat's menus.
#[derive(uniffi::Enum)]
pub enum KitMenuKind {
    /// A row's, the overview's, or a board window's ([`chat_menu::menu`]).
    Row,
    /// The open chat's bar ([`chat_menu::bar`]).
    Bar,
    /// A row's swipe actions, leading then trailing ([`chat_menu::swipes`]).
    Swipes,
}

/// [`crate::deletion::Note`]; `state` is `waits`, `sent` or `refused`.
#[derive(Clone, uniffi::Record)]
pub struct KitDeletionNote {
    pub state: String,
    pub text: String,
    pub button: Option<String>,
    pub instead: bool,
}

impl From<crate::deletion::Note> for KitDeletionNote {
    fn from(note: crate::deletion::Note) -> Self {
        let state = serde_json::to_value(note.state).ok();
        KitDeletionNote {
            state: (state.as_ref().and_then(|state| state.as_str()))
                .unwrap_or_default()
                .into(),
            text: note.text,
            button: note.button,
            instead: note.instead,
        }
    }
}

impl From<KitDeletionNote> for Option<crate::deletion::Note> {
    fn from(note: KitDeletionNote) -> Self {
        Some(crate::deletion::Note {
            state: serde_json::from_value(note.state.into()).ok()?,
            text: note.text,
            button: note.button,
            instead: note.instead,
        })
    }
}

/// The note of `deletion`, a `wire::TopicDeletion` as JSON, for a chat read from its wire JSON.
#[uniffi::export]
pub fn deletion_note(deletion: &str, kept: bool) -> Option<KitDeletionNote> {
    let deletion = serde_json::from_str(deletion).ok()?;
    Some(crate::deletion::note(&deletion, kept).into())
}

/// [`chat_menu::Item`].
#[derive(uniffi::Record)]
pub struct KitMenuItem {
    pub action: String,
    pub title: String,
    pub destructive: bool,
    pub enabled: bool,
    pub badge: Option<String>,
    pub checked: Option<bool>,
}

/// A chat's menu in sections; `names` holds its managers' titles by chat.
#[uniffi::export]
pub fn chat_menu(
    kind: KitMenuKind,
    chat: KitMenuChat,
    context: KitMenuContext,
    names: HashMap<String, String>,
) -> Vec<Vec<KitMenuItem>> {
    let chat = chat_menu::Chat::from(chat);
    let context = chat_menu::Context {
        window: context.window,
        interrupt: context.interrupt,
        voice: context.voice,
        voice_mode: context.voice_mode,
        unread: context.unread,
        unreachable: context.unreachable,
        host_away: context.host_away,
        pinned: context.pinned,
        under: context.under,
        pending: context.pending,
        root: context.root,
        can_move: context.can_move,
        harness_headless: context.harness_headless,
        restart_headless: context.restart_headless,
    };
    let sections = match kind {
        KitMenuKind::Row => chat_menu::menu(&chat, &context, &|id| names.get(id).cloned()),
        KitMenuKind::Bar => chat_menu::bar(&chat, &context),
        KitMenuKind::Swipes => chat_menu::swipes(&chat, &context).into(),
    };
    items(sections)
}

/// The kit's sections as UniFFI items.
pub(crate) fn items(sections: Vec<Vec<chat_menu::Item>>) -> Vec<Vec<KitMenuItem>> {
    sections
        .into_iter()
        .map(|section| {
            section
                .into_iter()
                .map(|item| KitMenuItem {
                    action: item.action.to_owned(),
                    title: item.title,
                    destructive: item.destructive,
                    enabled: item.enabled,
                    badge: item.badge,
                    checked: item.checked,
                })
                .collect()
        })
        .collect()
}

/// What a chat's menus call an action (`chat_menu::title`).
#[uniffi::export]
pub fn chat_action_title(action: String) -> String {
    crate::chat_menu::title(&action).to_owned()
}

/// One linked computer a chat can move to (`chat_move::Target`).
#[derive(uniffi::Record)]
pub struct KitMoveTarget {
    pub id: String,
    pub name: String,
    pub os: String,
    pub icon: Option<String>,
}

/// One computer entry in Details → Host (`chat_move::HostOption`).
#[derive(uniffi::Record)]
pub struct KitHostOption {
    pub id: String,
    pub name: String,
    pub os: String,
    pub icon: Option<String>,
    pub current: bool,
    pub reason: Option<String>,
}

/// The banner shown while a chat moves (`chat_move::Banner`).
#[derive(uniffi::Record)]
pub struct KitMoveBanner {
    pub title: String,
    pub trouble: Option<String>,
    pub cancel: String,
}

/// How to handle a refusal from `agents move` (`chat_move::Decision`).
#[derive(uniffi::Record)]
pub struct KitMoveDecision {
    /// `confirmCopy`, `pickProject`, or `failed`.
    pub kind: String,
    pub knowing: Option<String>,
    pub message: String,
}

/// Linked owner computers without the one the chat is on (`chat_move::targets`).
#[uniffi::export]
pub fn chat_move_targets(
    workers_json: String,
    topic_worker_id: Option<String>,
    self_worker: Option<String>,
) -> Vec<KitMoveTarget> {
    let workers: Vec<vendetta_app_wire::WorkerAddress> =
        serde_json::from_str(&workers_json).unwrap_or_default();
    crate::chat_move::targets(&workers, topic_worker_id.as_deref(), self_worker.as_deref())
        .into_iter()
        .map(|t| KitMoveTarget {
            id: t.id,
            name: t.name,
            os: t.os,
            icon: t.icon,
        })
        .collect()
}

/// The name of the computer the chat is on (`chat_move::current_computer`).
#[uniffi::export]
pub fn chat_move_current_computer(
    workers_json: String,
    topic_worker_id: Option<String>,
    topic_worker_name: Option<String>,
    self_worker: Option<String>,
) -> Option<String> {
    let workers: Vec<vendetta_app_wire::WorkerAddress> =
        serde_json::from_str(&workers_json).unwrap_or_default();
    crate::chat_move::current_computer(
        &workers,
        topic_worker_id.as_deref(),
        topic_worker_name.as_deref(),
        self_worker.as_deref(),
    )
}

/// Whether `provider` declares `moves` (`chat_move::harness_moves`).
#[uniffi::export]
pub fn chat_move_harness_moves(provider: Option<String>, harnesses_json: String) -> bool {
    let harnesses = crate::harnesses::read(&harnesses_json);
    crate::chat_move::harness_moves(provider.as_deref(), &harnesses)
}

/// Whether Details → Host offers the move dropdown (`chat_move::can_move_chat`).
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
#[uniffi::export]
pub fn chat_move_can_move_chat(
    workers_json: String,
    harnesses_json: String,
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
        serde_json::from_str(&workers_json).unwrap_or_default();
    let harnesses = crate::harnesses::read(&harnesses_json);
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

/// Computers listed in Details → Host (`chat_move::host_options`).
#[uniffi::export]
pub fn chat_move_host_options(
    workers_json: String,
    topic_worker_id: Option<String>,
    self_worker: Option<String>,
    moving_to: Option<String>,
    project_id: Option<String>,
    project_places_json: Option<String>,
) -> Vec<KitHostOption> {
    let workers: Vec<vendetta_app_wire::WorkerAddress> =
        serde_json::from_str(&workers_json).unwrap_or_default();
    let places: Option<Vec<vendetta_app_wire::ProjectPlace>> = project_places_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    crate::chat_move::host_options(
        &workers,
        topic_worker_id.as_deref(),
        self_worker.as_deref(),
        moving_to.as_deref(),
        project_id.as_deref(),
        places.as_deref(),
    )
    .into_iter()
    .map(|o| KitHostOption {
        id: o.id,
        name: o.name,
        os: o.os,
        icon: o.icon,
        current: o.current,
        reason: o.reason,
    })
    .collect()
}

/// Short status shown beside the target host while waiting or moving (`chat_move::host_status`).
#[uniffi::export]
pub fn chat_move_host_status(state: Option<String>, waiting: Option<String>) -> String {
    crate::chat_move::host_status(state.as_deref(), waiting.as_deref())
}

/// What the confirmation step says stays behind (`chat_move::confirm_sentence`).
#[uniffi::export]
pub fn chat_move_confirm_sentence(to: String, in_turn: bool) -> String {
    crate::chat_move::confirm_sentence(&to, in_turn)
}

/// The banner shown while a chat waits to move or moves (`chat_move::banner`).
#[uniffi::export]
pub fn chat_move_banner(
    to: String,
    from: Option<String>,
    state: Option<String>,
    waiting: Option<String>,
    trouble: Option<String>,
) -> KitMoveBanner {
    let b = crate::chat_move::banner(
        &to,
        from.as_deref(),
        state.as_deref(),
        waiting.as_deref(),
        trouble.as_deref(),
    );
    KitMoveBanner {
        title: b.title,
        trouble: b.trouble,
        cancel: b.cancel,
    }
}

/// Decides how to handle a refusal from `agents move` (`chat_move::decide`).
#[uniffi::export]
pub fn chat_move_decide(reason: Option<String>, message: String) -> KitMoveDecision {
    match crate::chat_move::decide(reason.as_deref(), &message) {
        crate::chat_move::Decision::ConfirmCopy { knowing, message } => KitMoveDecision {
            kind: "confirmCopy".into(),
            knowing: Some(knowing),
            message,
        },
        crate::chat_move::Decision::PickProject { message } => KitMoveDecision {
            kind: "pickProject".into(),
            knowing: None,
            message,
        },
        crate::chat_move::Decision::Failed { message } => KitMoveDecision {
            kind: "failed".into(),
            knowing: None,
            message,
        },
    }
}

/// A wire message's one-line preview; none when it doesn't parse.
#[uniffi::export]
pub fn message_preview(json: String) -> Option<String> {
    let mut value = serde_json::from_str(&json).ok()?;
    crate::chat::strip_nulls(&mut value);
    crate::models::Message::from_json(value).map(|m| m.preview())
}

/// What an agent state reads as: "Ready", "Question waiting".
#[uniffi::export]
pub fn agent_state_label(state: String) -> String {
    crate::models::AgentState::parse(&state).label().to_owned()
}

/// [`rich_text::Run`]: `style` holds bold 1, italic 2, strike 4, code 8.
#[derive(uniffi::Record)]
pub struct KitRichRun {
    pub text: String,
    pub style: u8,
    pub link: Option<String>,
}

/// [`rich_text::Paragraph`]: `block` is `plain`, `quote`, `bullet`, or `code`.
#[derive(uniffi::Record)]
pub struct KitRichParagraph {
    pub block: String,
    pub runs: Vec<KitRichRun>,
    pub fence: Option<String>,
}

fn run_out(run: rich_text::Run) -> KitRichRun {
    KitRichRun {
        text: run.text,
        style: run.style,
        link: run.link,
    }
}

fn run_in(run: KitRichRun) -> rich_text::Run {
    rich_text::Run {
        text: run.text,
        style: run.style,
        link: run.link,
    }
}

fn block_name(block: rich_text::Block) -> &'static str {
    match block {
        rich_text::Block::Plain => "plain",
        rich_text::Block::Quote => "quote",
        rich_text::Block::Bullet => "bullet",
        rich_text::Block::Code => "code",
    }
}

fn block_of(name: &str) -> rich_text::Block {
    match name {
        "quote" => rich_text::Block::Quote,
        "bullet" => rich_text::Block::Bullet,
        "code" => rich_text::Block::Code,
        _ => rich_text::Block::Plain,
    }
}

/// A composer's Markdown as styled lines.
#[uniffi::export]
pub fn rich_parse(markdown: String) -> Vec<KitRichParagraph> {
    rich_text::parse(&markdown)
        .into_iter()
        .map(|p| KitRichParagraph {
            block: block_name(p.block).to_owned(),
            runs: p.runs.into_iter().map(run_out).collect(),
            fence: p.fence,
        })
        .collect()
}

/// Styled lines as the Markdown a composer sends.
#[uniffi::export]
pub fn rich_write(paragraphs: Vec<KitRichParagraph>) -> String {
    let paragraphs: Vec<rich_text::Paragraph> = paragraphs
        .into_iter()
        .map(|p| rich_text::Paragraph {
            block: block_of(&p.block),
            runs: p.runs.into_iter().map(run_in).collect(),
            fence: p.fence,
        })
        .collect();
    rich_text::write(&paragraphs)
}

/// One line's inline Markdown as runs.
#[uniffi::export]
pub fn rich_inline(text: String) -> Vec<KitRichRun> {
    rich_text::inline(&text).into_iter().map(run_out).collect()
}

/// One line's runs as inline Markdown.
#[uniffi::export]
pub fn rich_inline_markdown(runs: Vec<KitRichRun>) -> String {
    rich_text::inline_markdown(&runs.into_iter().map(run_in).collect::<Vec<_>>())
}

/// Neighbouring runs in the same style and link as one; empty ones gone.
#[uniffi::export]
pub fn rich_merge(runs: Vec<KitRichRun>) -> Vec<KitRichRun> {
    rich_text::merge(runs.into_iter().map(run_in).collect())
        .into_iter()
        .map(run_out)
        .collect()
}

/// A code block's colored runs (`crate::highlight`).
#[uniffi::export]
pub fn code_tokens(code: String, language: Option<String>) -> Vec<crate::highlight::CodeToken> {
    crate::highlight::highlight(&code, language.as_deref())
}

/// The reference a `vendetta://conversation/…` link names (`crate::references`).
#[uniffi::export]
pub fn reference_parse(link: String) -> Option<crate::references::Reference> {
    crate::references::parse(&link)
}

/// A reference from a hash and maybe an anchor; none without a valid hash.
#[uniffi::export]
pub fn reference_of_parts(
    hash: String,
    anchor: Option<String>,
) -> Option<crate::references::Reference> {
    crate::references::of_parts(&hash, anchor.as_deref())
}

/// The link naming a reference.
#[uniffi::export]
pub fn reference_link(reference: crate::references::Reference) -> String {
    crate::references::link(&reference)
}

/// The hash naming a conversation by its key.
#[uniffi::export]
pub fn conversation_hash(key: String) -> String {
    crate::references::conversation_hash(&key)
}

fn tools_in(tools: Vec<KitTool>) -> Vec<crate::models::ToolCall> {
    tools
        .into_iter()
        .map(|t| crate::models::ToolCall {
            name: t.name,
            detail: t.detail,
            done: t.done,
        })
        .collect()
}

fn tool_out(call: crate::models::ToolCall) -> KitTool {
    KitTool {
        name: call.name,
        detail: call.detail,
        done: call.done,
    }
}

/// [`crate::models::CurrentTool`].
#[derive(uniffi::Record)]
pub struct KitCurrentTool {
    pub call: KitTool,
    pub others: u32,
}

/// A chat's current tool while its agent, in `state`, runs
/// (`models::topic_tool`).
#[uniffi::export]
pub fn topic_tool(state: String, tools: Vec<KitTool>) -> Option<KitCurrentTool> {
    let state = crate::models::AgentState::parse(&state);
    crate::models::topic_tool(state, &tools_in(tools)).map(|current| KitCurrentTool {
        call: tool_out(current.call),
        others: current.others as u32,
    })
}

/// What a subagent is doing (`models::subagent_tool`).
#[uniffi::export]
pub fn subagent_tool(tools: Vec<KitTool>) -> Option<KitTool> {
    crate::models::subagent_tool(&tools_in(tools)).map(tool_out)
}

#[uniffi::export]
impl ChatEngine {
    /// When a chat's running turn began, in milliseconds, over every message
    /// held: the worker's `started`, else the owner's prompt, never after
    /// `seen_ms` (`models::turn_start`).
    pub fn turn_start(&self, topic: Option<String>, started: Option<i64>, seen_ms: i64) -> i64 {
        self.with(|chat| chat.turn_start(topic.as_deref(), started, seen_ms))
    }

    /// The chat held here a conversation hash names, `linked` the tapped
    /// message's refs as JSON (`references::topic_of`).
    pub fn reference_topic(&self, hash: String, linked: Option<String>) -> Option<String> {
        let linked: Vec<vendetta_app_wire::Ref> = linked
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        self.with(|chat| crate::references::topic_of(&chat.state, &hash, &linked))
    }

    /// The message a reply's anchor names in a chat (`references::reply`).
    pub fn reference_reply(&self, topic: Option<String>, anchor: String) -> Option<String> {
        self.with(|chat| chat.reference_reply(topic.as_deref(), &anchor))
    }

    /// A shown message's one-line preview, as a quote or a notification shows it.
    pub fn preview(&self, topic: Option<String>, id: String) -> Option<String> {
        self.with(|chat| chat.shown(topic.as_deref(), &id).map(|m| m.preview()))
    }

    /// What a reply's quote shows of a shown message, and who wrote it
    /// (`row_look::quote`, `row_look::sender_name`).
    pub fn quote(&self, topic: Option<String>, id: String) -> Option<KitQuote> {
        self.with(|chat| {
            chat.shown(topic.as_deref(), &id).map(|m| KitQuote {
                text: crate::row_look::quote(&m),
                from: crate::row_look::sender_name(&m, chat.group_of(topic.as_deref())),
            })
        })
    }
}

/// A reply's quote: what it shows of the message, and who wrote it.
#[derive(uniffi::Record)]
pub struct KitQuote {
    pub text: String,
    pub from: String,
}
