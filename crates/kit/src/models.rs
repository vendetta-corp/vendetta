//! The apps' local views of the wire's chats and messages, built from the
//! `vendetta-app-wire` types as the iOS kit built them, with what both apps
//! derive from them: previews, the lines a working agent shows, how a running
//! turn is displayed, albums, folded responses, and origins.
use crate::chat::PAIRED;
use serde::{Deserialize, Serialize};
use vendetta_app_wire as wire;

pub use wire::{BlobRef as Blob, Kind, Sender, TextFormat as Format};

/// A chat's state as the app shows it; one the app does not know is `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Running,
    Idle,
    Question,
    Approval,
    Starting,
    /// Idle, while an agent in its team, at any depth, works.
    TeamWorking,
    /// Its turn ended on its provider's usage limit, until that resets.
    Limited,
    #[default]
    Unknown,
    Exited,
}

impl AgentState {
    pub const ALL: [AgentState; 9] = [
        AgentState::Running,
        AgentState::Idle,
        AgentState::Question,
        AgentState::Approval,
        AgentState::Starting,
        AgentState::TeamWorking,
        AgentState::Limited,
        AgentState::Unknown,
        AgentState::Exited,
    ];

    pub fn parse(name: &str) -> AgentState {
        AgentState::ALL
            .into_iter()
            .find(|state| state.name() == name)
            .unwrap_or(AgentState::Unknown)
    }

    pub fn name(self) -> &'static str {
        match self {
            AgentState::Running => "running",
            AgentState::Idle => "idle",
            AgentState::Question => "question",
            AgentState::Approval => "approval",
            AgentState::Starting => "starting",
            AgentState::TeamWorking => "team_working",
            AgentState::Limited => "limited",
            AgentState::Unknown => "unknown",
            AgentState::Exited => "exited",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentState::Running => "Working",
            AgentState::Idle => "Ready",
            AgentState::Question => "Question waiting",
            AgentState::Approval => "Approval required",
            AgentState::Starting => "Starting…",
            AgentState::TeamWorking => "Team working",
            AgentState::Limited => "Usage limit",
            AgentState::Unknown => "Unknown",
            AgentState::Exited => "Ended",
        }
    }

    /// Approval and questions need the owner; they sort and badge first.
    pub fn needs_attention(self) -> bool {
        matches!(self, AgentState::Approval | AgentState::Question)
    }

    /// It waits on the owner, who may only have to wait for a limit's reset: what the
    /// list's Needs you holds, and what "2 need you" counts.
    pub fn waits_on_owner(self) -> bool {
        self.needs_attention() || self == AgentState::Limited
    }

    /// Its own turn has ended, so what waits for one may go: idle, or idle
    /// while its team works.
    pub fn turn_ended(self) -> bool {
        matches!(self, AgentState::Idle | AgentState::TeamWorking)
    }

    /// It or its team works: running, starting, or team working.
    pub fn working(self) -> bool {
        matches!(
            self,
            AgentState::Running | AgentState::Starting | AgentState::TeamWorking
        )
    }
}

impl From<wire::TopicState> for AgentState {
    fn from(state: wire::TopicState) -> AgentState {
        use wire::TopicState as W;
        match state {
            W::Approval => AgentState::Approval,
            W::Question => AgentState::Question,
            W::Running => AgentState::Running,
            W::Idle => AgentState::Idle,
            W::Starting => AgentState::Starting,
            W::TeamWorking => AgentState::TeamWorking,
            W::Limited => AgentState::Limited,
            W::Unknown => AgentState::Unknown,
            W::Exited => AgentState::Exited,
        }
    }
}

/// Local delivery progress for the owner's own messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Sending,
    Queued,
    Delivered,
    Accepted,
    Rejected,
    Failed,
}

/// A tool call of the running agent: `⏺ Bash(cargo test)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub detail: Option<String>,
    pub done: bool,
}

/// A chat's picture: an emoji, an image blob, or the image Vendetta drew for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Picture {
    Emoji(String),
    Image(String),
    Generated(String),
}

/// An agent chat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Topic {
    pub id: String,
    pub title: String,
    pub state: AgentState,
    pub group: Option<String>,
    pub master: bool,
    pub manager: bool,
    /// A manager's replies to team updates alert the owner (its effective
    /// Manager updates setting); absent on any other chat.
    #[serde(default)]
    pub team_updates: Option<bool>,
    /// Its managers' chats, oldest first.
    pub managers: Vec<String>,
    /// The newest message read on any device.
    pub read: u64,
    /// The newest message held that named no row of the message log as the chat first got its `log`: up
    /// to it, one that names none may have one all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unnamed: Option<u64>,
    /// While it is a manager between turns: the member its team waits for or works through.
    #[serde(default)]
    pub team_member: Option<wire::TopicMember>,
    pub created_ms: i64,
    pub picture: Option<Picture>,
    pub tools: Vec<ToolCall>,
    /// Its working subagents, whatever its state.
    #[serde(default)]
    pub subagents: Vec<wire::Subagent>,
    pub pins: Vec<wire::Pin>,
    pub muted: bool,
    pub kept: bool,
    /// It goes once idle for the server's `ephemeral_after_ms`.
    pub ephemeral: bool,
    pub reload_pending: bool,
    /// When its status was last reported, while it reports no more.
    #[serde(default)]
    pub stale_ms: Option<i64>,
    /// While limited: when its usage limit resets, where known.
    #[serde(default)]
    pub limit_resets_ms: Option<i64>,
    /// While running only for background work its ended turn left: how many
    /// jobs, and when the turn ended.
    #[serde(default)]
    pub background_jobs: Option<u32>,
    #[serde(default)]
    pub background_since_ms: Option<i64>,
    /// What its agent runs in the background now, in a turn or after it,
    /// servers too; not its `subagents`.
    #[serde(default)]
    pub running_jobs: u32,
    /// While running a turn: when it began, by the worker, for its elapsed
    /// time.
    #[serde(default)]
    pub turn_started_ms: Option<i64>,
    /// Its harness's permission mode, shown after the effort.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Its agent runs without a terminal: no pane to attach to or view.
    #[serde(default)]
    pub headless: bool,
    /// When its model or effort last changed: what shows them reads `info` again.
    pub choice_ms: Option<i64>,
    /// While its agent compacts its conversation: since when.
    #[serde(default)]
    pub compacting_ms: Option<i64>,
    /// When the owner's Stop reached its agent, while it runs on.
    #[serde(default)]
    pub stopping_ms: Option<i64>,
    /// Its agent runs an older build of its harness: Restart moves it.
    #[serde(default)]
    pub stale_build: Option<wire::StaleBuild>,
    /// The owner deleted it while its computer was off ([`Topic::deletion_note`]).
    #[serde(default)]
    pub deletion: Option<wire::TopicDeletion>,
    /// Why its earlier messages are not there.
    #[serde(default, deserialize_with = "wire::known_lacks")]
    pub lacks: Option<wire::TopicLacks>,
    /// Its exited conversation can't continue: why, shown with Delete in
    /// place of the composer.
    #[serde(default)]
    pub ended: Option<String>,
    /// While it is exited and not kept, or ephemeral and idle.
    pub deletes_ms: Option<i64>,
    pub sandbox: Option<wire::AgentSandbox>,
    /// Another worker of the coordinator runs it; none for the server's own.
    #[serde(default)]
    pub worker: Option<wire::TopicWorker>,
    /// The checkout or worktree its agent works in, by which a project's
    /// chats are grouped; none in Chats and for another person's.
    #[serde(default)]
    pub checkout: Option<wire::TopicCheckout>,
    pub declared: Option<wire::Declared>,
    pub shared: Option<wire::SharedFrom>,
    pub shares: Vec<wire::ShareTo>,
    /// A new agent's start, until it is ready.
    #[serde(default)]
    pub start: Option<wire::Start>,
    /// Its conversation's hash, while it has one.
    #[serde(default)]
    pub conversation: Option<String>,
    /// Its conversation as every endpoint of the fleet names it ([`crate::carry`]).
    #[serde(default)]
    pub fleet_key: Option<String>,
    pub provider: Option<String>,
    /// While snoozed: when the chat comes back, unless something wakes it first.
    #[serde(default)]
    pub snoozed_until_ms: Option<i64>,
    /// While settled: when and why.
    #[serde(default)]
    pub settled: Option<wire::Settled>,
    /// Its agent's change totals and pull request, where the worker knows them.
    #[serde(default)]
    pub git: Option<wire::TopicGit>,
    /// The message log keeps it: it is drawn from there (`live_log`).
    #[serde(default)]
    pub log: Option<wire::ChatInLog>,
    /// The chat is a group's (`group.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_chat: Option<wire::TopicGroup>,
}

impl Topic {
    /// What the list, the projects and "next needing you" count it as. A question or approval in a
    /// group counts once: in the chats of the members that wait, so the group is at work, or in the
    /// group itself while one of them has no chat here.
    pub fn counted(&self) -> AgentState {
        let Some(group) = (self.group_chat.as_ref()).filter(|_| self.state.needs_attention())
        else {
            return self.state;
        };
        let mut waiting = (group.members.iter()).filter(|member| {
            !member.left && matches!(member.waits_for.as_deref(), Some("question" | "approval"))
        });
        let is_seen = |member: &wire::GroupMember| member.topic.is_some();
        if waiting.clone().next().is_some() && waiting.all(is_seen) {
            AgentState::Running
        } else {
            self.state
        }
    }

    /// What it says of its deletion that waits.
    pub fn deletion_note(&self) -> Option<crate::deletion::Note> {
        let deletion = self.deletion.as_ref()?;
        Some(crate::deletion::note(deletion, self.kept))
    }

    pub fn from_wire(topic: wire::Topic) -> Topic {
        let state = AgentState::from(topic.state);
        let subagents = topic.subagents.len() as u32;
        let picture = topic
            .avatar
            .and_then(|avatar| match (avatar.emoji, avatar.image) {
                (Some(emoji), _) => Some(Picture::Emoji(emoji)),
                (None, Some(image)) if avatar.generated == Some(true) => {
                    Some(Picture::Generated(image))
                }
                (None, Some(image)) => Some(Picture::Image(image)),
                _ => None,
            });
        Topic {
            id: topic.id,
            title: topic.title,
            state,
            group: topic.group,
            master: topic.master,
            manager: topic.manager,
            team_updates: topic.team_updates,
            managers: topic.managers,
            team_member: topic.team_member.filter(|_| state.turn_ended()),
            read: topic.read.parse().unwrap_or(0),
            unnamed: None,
            created_ms: topic.created_ms,
            picture,
            tools: topic.tools.into_iter().map(tool_call).collect(),
            subagents: topic.subagents,
            pins: topic.pins,
            muted: topic.muted,
            kept: topic.kept,
            ephemeral: topic.ephemeral,
            reload_pending: topic.reload_pending,
            stale_ms: topic.stale_ms,
            limit_resets_ms: topic
                .limit_resets_ms
                .filter(|_| state == AgentState::Limited),
            background_jobs: topic
                .background
                .filter(|_| state == AgentState::Running)
                .map(|work| work.jobs),
            // A worker that counts no `running_jobs` still counts what a turn left.
            running_jobs: match state {
                AgentState::Exited => 0,
                _ => (topic.background)
                    .map_or(0, |work| work.jobs.saturating_sub(subagents))
                    .max(topic.running_jobs),
            },
            background_since_ms: topic
                .background
                .filter(|_| state == AgentState::Running)
                .map(|work| work.since_ms),
            turn_started_ms: topic
                .turn_started_ms
                .filter(|_| state == AgentState::Running && topic.background.is_none()),
            permission_mode: topic.permission_mode.clone(),
            headless: topic.headless && state != AgentState::Exited,
            choice_ms: topic.choice_ms,
            compacting_ms: topic.compacting_ms.filter(|_| state != AgentState::Exited),
            stopping_ms: topic.stopping_ms,
            stale_build: topic.stale_build.clone(),
            deletion: topic.deletion,
            lacks: topic.lacks,
            ended: topic.ended.filter(|_| state == AgentState::Exited),
            deletes_ms: topic
                .deletes_ms
                .filter(|_| topic.ephemeral || (state == AgentState::Exited && !topic.kept)),
            sandbox: topic.sandbox,
            worker: topic.worker,
            checkout: topic.checkout,
            declared: topic.declared,
            shared: topic.shared,
            shares: topic.shares,
            start: topic.start,
            conversation: topic.conversation,
            fleet_key: topic.fleet_key,
            provider: topic.provider,
            snoozed_until_ms: topic.snoozed_until_ms,
            settled: topic.settled,
            git: topic.git,
            log: topic.log.or(topic.shared_log),
            group_chat: topic.group_chat,
        }
    }
}

/// What a working line shows of a list of calls: the newest in flight and
/// how many others are, or with none open the newest, done, alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurrentTool {
    pub call: ToolCall,
    pub others: usize,
}

/// The newest call in flight and how many others are; with none open the
/// newest, done, alone.
pub fn current_tool(tools: &[ToolCall]) -> Option<CurrentTool> {
    let open = tools.iter().filter(|t| !t.done).count();
    let call = tools.iter().rev().find(|t| !t.done).or(tools.last())?;
    Some(CurrentTool {
        call: call.clone(),
        others: open.saturating_sub(1),
    })
}

/// A chat's current tool: only while its agent runs.
pub fn topic_tool(state: AgentState, tools: &[ToolCall]) -> Option<CurrentTool> {
    (state == AgentState::Running)
        .then(|| current_tool(tools))
        .flatten()
}

/// What a subagent is doing: its newest call in flight, else its newest, done.
pub fn subagent_tool(tools: &[ToolCall]) -> Option<ToolCall> {
    current_tool(tools).map(|current| current.call)
}

impl Topic {
    /// Its current tool, while its agent runs ([`topic_tool`]).
    pub fn current_tool(&self) -> Option<CurrentTool> {
        topic_tool(self.state, &self.tools)
    }

    /// Another person's chat, by whether they answer now; none in one's own
    /// (`sharing::allows`).
    pub fn linked(&self) -> Option<bool> {
        self.shared
            .as_ref()
            .map(|shared| shared.state == wire::PeerState::Linked)
    }

    /// Whether its agent hears an answer given here: its host, its sandbox and the share are all
    /// there. `away`: the hosts out of reach (`Endpoints::worker_unreachable`).
    pub fn in_reach(&self, away: &[String]) -> bool {
        let host = self.worker.as_ref();
        let sandbox = self.sandbox.as_ref();
        host.is_none_or(|host| !away.contains(&host.id))
            && sandbox.is_none_or(|sandbox| sandbox.state == wire::SandboxState::Running)
            && self.linked() != Some(false)
    }
}

/// A blank summary is none: the line reads "AskUserQuestion, done", never " , done".
pub(crate) fn tool_call(call: wire::ToolCall) -> ToolCall {
    let detail = call
        .detail
        .map(|detail| detail.trim().to_owned())
        .filter(|detail| !detail.is_empty());
    ToolCall {
        name: call.name,
        detail,
        done: call.done,
    }
}

/// A button of a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub text: String,
    pub data: String,
    pub role: Option<wire::ButtonRole>,
}

/// A message as the app holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub topic: Option<String>,
    pub from: Sender,
    pub ts: i64,
    pub kind: Kind,
    pub text: String,
    pub format: Format,
    pub bold: Vec<[u32; 2]>,
    /// Rows of buttons; none is empty.
    pub buttons: Vec<Vec<Choice>>,
    pub reply_prompt: bool,
    pub reply_to: Option<String>,
    pub blobs: Vec<Blob>,
    pub client_id: Option<String>,
    pub edited: Option<i64>,
    pub delivery: Option<Delivery>,
    pub receipt: Option<wire::Receipt>,
    /// While it waits, Vendetta can still keep it from the agent: Cancel takes it back.
    #[serde(default)]
    pub cancellable: bool,
    pub error: Option<String>,
    /// The servers the owner's send was written to that have not answered it,
    /// the last one last: `chat::PAIRED`, or a worker an earlier version of the app
    /// moved to by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub went_to: Vec<String>,
    /// Its `send`, as JSON without its attachments, while this device keeps it (`chat/held.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent: Option<String>,
    /// When it was first written to a server, by this device's clock, and the device it went as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// It goes again at the next connection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub due: bool,
    /// How often it was written since its server last answered it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unheard: u32,
    /// Why the worker refused it, while `rejected`.
    pub reason: Option<String>,
    pub refusal: Option<wire::Refusal>,
    pub history: bool,
    /// A worker's note, or a muted chat's message: shown, never unread.
    #[serde(default)]
    pub quiet: bool,
    /// A manager's unflagged reply to a team update while its updates are quiet.
    #[serde(default)]
    pub routine: bool,
    pub transcript: Option<String>,
    pub interrupted: bool,
    pub responses: Option<Vec<String>>,
    pub thinking: Option<Vec<u32>>,
    /// One response of a running turn that is the agent's thinking.
    pub is_thinking: bool,
    /// A running turn's live code changes: held on the turn's message, they
    /// tie to tool lines by key; a response shown by `displayed` carries
    /// those its text names, in order, with `edit_lines` the line of each.
    ///
    /// Never saved: the state a client keeps on disk holds none of them.
    #[serde(skip)]
    pub edits: Vec<wire::LiveEdit>,
    #[serde(skip)]
    pub edit_lines: Vec<u32>,
    /// A shown response's pieces in order (`rows::shown_of`): its text, its tool
    /// lines with their keys, its edit cards. Empty for any other message.
    #[serde(skip)]
    pub parts: Vec<wire::Part>,
    /// A running turn's tool lines that carry a key, as `(response, line, key)`:
    /// its `responses` hold no marks. A response shown by `displayed` holds its own.
    /// Saved with the chat, so its lines still open after the app does: a key is a
    /// hash of the call's ID, never content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_keys: Vec<(u32, u32, String)>,
    /// The page of the turn's full uncommitted changes, `vendetta://page/diff/work-ID`.
    #[serde(skip)]
    pub edits_link: Option<String>,
    /// A `progress_card`'s plan.
    #[serde(default)]
    pub progress: Option<wire::Progress>,
    /// A `progress_update`'s change.
    #[serde(default)]
    pub progress_update: Option<wire::ProgressUpdate>,
    /// The Progress item an owner message replied to.
    #[serde(default)]
    pub progress_item: Option<wire::ProgressItemRef>,
    pub question: Option<wire::Question>,
    pub answered: Option<wire::Answered>,
    /// A permission dialog, on the message holding its buttons.
    #[serde(default)]
    pub approval: Option<wire::Approval>,
    /// The approval's Always allow, beside its buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<wire::AlwaysAllow>,
    /// The approval's Deny takes the owner's words as its press's `value`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_words: bool,
    /// A request for a secret, on the message holding its buttons.
    #[serde(default)]
    pub secret: Option<wire::SecretCard>,
    pub links: Option<Vec<String>>,
    pub same: Option<Vec<String>>,
    /// One response of a running turn, as `displayed` shows it.
    pub step: bool,
    /// The message log's rows it becomes, one for each of `responses` or one for all of it
    /// (`live_log`), and when each was said, by its chat's own computer; 0 where that is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said_ms: Vec<i64>,
    /// The chat in the log that `sources` and `call` are of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_chat: Option<String>,
    /// The key of the tool call a card is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// The log's row it is drawn from, `CHAT.KEY`: what a reply to it names, whatever its `id`.
    #[serde(skip)]
    pub row: Option<String>,
    /// It was said, but has no row and gets none.
    #[serde(skip)]
    pub unlogged: bool,
    /// Its agent writes it now, or its row is still on its way: it is no message of the chat's yet,
    /// so nothing can be done with it.
    #[serde(skip)]
    pub writing: bool,
    /// UTF-8 bytes of a `writing` message's text that were already present when the chat opened
    /// mid-reply (`reset`): shown at once, never typed out.
    #[serde(skip)]
    pub writing_settled: u32,
    /// A `writing` message whose `source` has arrived (it is whole and waiting for its row):
    /// any remaining unshown tail runs in quickly.
    #[serde(skip)]
    pub writing_done: bool,
    pub alert: Option<wire::AlertSound>,
    pub page: Option<String>,
    pub timer: Option<wire::Timer>,
    pub anchor: Option<String>,
    pub refs: Option<Vec<wire::Ref>>,
    /// Who sent an owner-side message in the owner's place.
    pub origin: Option<wire::Origin>,
    pub notice: Option<wire::Notice>,
    pub marks: Option<Vec<wire::Mark>>,
    pub marked: Option<Vec<Blob>>,
    pub spoken: Option<Vec<wire::Spoken>>,
    #[serde(default)]
    pub page_marks: Option<Vec<wire::PageMarkShown>>,
    /// The agents and tasks an owner message names, as links.
    #[serde(default)]
    pub mentions: Option<Vec<crate::mentions::Link>>,
    /// A note between the people of a shared chat, never the agent's.
    #[serde(default)]
    pub note: Option<wire::Note>,
    /// Of a message in a group chat: who wrote it and whom it asks (`group.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_group: Option<wire::InGroup>,
    pub rev: u64,
}

/// An answer the agent took, as its card shows it: each text trimmed; blank
/// headers, choices and typed answers dropped; a cancelled question's typed
/// answer and note dropped too.
pub fn answered(answer: wire::Answered) -> wire::Answered {
    fn text(value: Option<String>) -> Option<String> {
        value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
    }
    let cancelled = answer.cancelled;
    wire::Answered {
        cancelled,
        items: answer
            .items
            .into_iter()
            .map(|item| wire::AnsweredItem {
                header: text(item.header),
                question: item.question.trim().to_owned(),
                choices: item
                    .choices
                    .into_iter()
                    .filter_map(|c| text(Some(c)))
                    .collect(),
                custom: if cancelled { None } else { text(item.custom) },
                note: if cancelled { None } else { text(item.note) },
            })
            .collect(),
    }
}

fn some_vec<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

/// How long after an alert was due it may still sound, in milliseconds.
pub const ALERT_WINDOW_MS: i64 = 60_000;

/// How the answer to `/read` starts, the agent's screen after it.
const TERMINAL_LOOK: &str = "Terminal snapshot (untrusted; read-only";

/// Whether a message belongs to a look at an agent's terminal: the owner's `/read`, or the screen
/// it brings. Both apps show it in a view of its own, and it is no part of the chat.
pub fn is_terminal_look(message: &wire::Message) -> bool {
    look(
        message.from,
        message.format == wire::TextFormat::Plain,
        &message.text,
    ) && message.kind == wire::Kind::Text
        && message.blobs.is_empty()
        && message.buttons.is_empty()
        && message.question.is_none()
        && message.approval.is_none()
        && message.secret.is_none()
        && message.alert.is_none()
        && message.timer.is_none()
        && message.marks.is_empty()
        && message.page_marks.is_empty()
}

fn look(from: Sender, plain: bool, text: &str) -> bool {
    match from {
        Sender::Owner => text.trim() == "/read",
        Sender::Agent => plain && text.starts_with(TERMINAL_LOOK),
    }
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

impl Message {
    pub fn from_wire(message: wire::Message) -> Message {
        let delivery = match message.outcome {
            Some(wire::Outcome::Accepted) => Some(Delivery::Accepted),
            Some(wire::Outcome::Rejected) => Some(Delivery::Rejected),
            None if message.from == Sender::Owner && !message.history && message.note.is_none() => {
                Some(Delivery::Queued)
            }
            None => None,
        };
        let reason = message.reason.filter(|_| {
            delivery == Some(Delivery::Rejected) || message.receipt == Some(wire::Receipt::Waiting)
        });
        let mut shown = Message {
            id: message.id,
            topic: message.topic,
            from: message.from,
            ts: message.ts,
            kind: message.kind,
            text: message.text,
            format: message.format,
            bold: message.bold,
            buttons: message
                .buttons
                .into_iter()
                .filter(|row| !row.is_empty())
                .map(|row| {
                    row.into_iter()
                        .map(|button| Choice {
                            text: button.text,
                            data: button.data,
                            role: button.role,
                        })
                        .collect()
                })
                .collect(),
            reply_prompt: message.reply_prompt,
            reply_to: message.reply_to,
            blobs: message.blobs,
            client_id: message.client_id,
            edited: message.edited,
            delivery,
            cancellable: message.cancellable && message.receipt == Some(wire::Receipt::Waiting),
            receipt: message.receipt,
            error: None,
            went_to: Vec::new(),
            unsent: None,
            first_ms: None,
            device: None,
            due: false,
            unheard: 0,
            reason,
            refusal: None,
            history: message.history,
            quiet: message.quiet,
            routine: message.routine,
            transcript: message.transcript,
            interrupted: message.interrupted,
            responses: some_vec(message.responses),
            thinking: some_vec(message.thinking),
            is_thinking: false,
            edits: message.edits,
            edit_lines: Vec::new(),
            parts: Vec::new(),
            tool_keys: Vec::new(),
            edits_link: message.edits_link,
            progress: message.progress,
            progress_update: message.progress_update,
            progress_item: message.progress_item,
            question: message.question,
            answered: message.answered.map(answered),
            approval: message.approval,
            always: message.always,
            deny_words: message.deny_words,
            secret: message.secret,
            links: some_vec(message.links),
            same: some_vec(message.same),
            step: false,
            sources: message.sources,
            said_ms: message.said,
            log_chat: message.log_chat,
            call: message.call,
            row: None,
            unlogged: false,
            writing: false,
            writing_settled: 0,
            writing_done: false,
            alert: message.alert,
            page: message.page,
            timer: message.timer,
            anchor: message.anchor,
            refs: some_vec(message.refs),
            origin: None,
            notice: None,
            marks: some_vec(message.marks),
            marked: some_vec(message.marked),
            spoken: some_vec(message.spoken),
            page_marks: some_vec(message.page_marks),
            mentions: None,
            note: message.note,
            in_group: message.in_group,
            rev: message.rev,
        };
        shown.take_marks();
        // The agent got the references block; the owner sees the names as links.
        if shown.from == Sender::Owner
            && let Some((text, links)) = crate::mentions::shown(&shown.text)
        {
            shown.text = text;
            shown.mentions = some_vec(links);
        }
        if shown.from == Sender::Owner
            && let Some(origin) = message.origin
        {
            // A prompt someone else sent is not the owner's to track.
            shown.origin = Some(wire::Origin {
                kind: origin.kind,
                name: origin.name.filter(|name| !name.trim().is_empty()),
                topic: origin.topic.filter(|topic| !topic.is_empty()),
                via: origin.via,
            });
            shown.delivery = None;
            shown.receipt = None;
            shown.cancellable = false;
            // Vendetta's own prompts are Markdown; a team update shows its
            // members' events without what only the manager needs.
            if origin.kind == wire::OriginKind::Worker {
                shown.format = wire::TextFormat::Markdown;
                if let Some(text) = crate::team::shown(&shown.text) {
                    shown.text = text;
                }
            }
        } else if shown.from != Sender::Owner
            && (shown.alert.is_some() || shown.timer.is_some())
            && let Some(origin) = message.origin
            && matches!(
                origin.kind,
                wire::OriginKind::Process | wire::OriginKind::Plugin
            )
        {
            // A root-chat alert or timer names what sounded it.
            shown.origin = Some(wire::Origin {
                kind: origin.kind,
                name: origin.name.filter(|name| !name.trim().is_empty()),
                topic: None,
                via: None,
            });
        }
        if shown.from != Sender::Owner
            && let Some(notice) = message.notice
        {
            let computer = notice.computer.filter(|name| !name.trim().is_empty());
            let target = notice.target.filter(|t| !t.kind.trim().is_empty());
            if computer.is_some() || target.is_some() {
                shown.notice = Some(wire::Notice { computer, target });
            }
        }
        shown
    }

    /// Takes the tool lines' key marks out of its text, into `tool_keys`: no
    /// message the kit holds has any, whether from a frame or a saved chat. A
    /// chat saved without marks keeps the `tool_keys` saved beside its text.
    pub(crate) fn take_marks(&mut self) {
        if let Some(responses) = &mut self.responses {
            self.tool_keys
                .extend(crate::live_edits::strip(responses, 0));
        }
        if self.text.contains(vendetta_app_wire::EDIT_MARK) {
            self.text = crate::live_edits::split(&self.text).0.into_owned();
        }
    }

    /// A message frame's payload, when it is one. An origin of a kind this
    /// app does not know yet leaves the rest of the message, shown as the owner's.
    pub fn from_json(mut value: serde_json::Value) -> Option<Message> {
        // Read in place: only a message with an origin this kit doesn't know is read twice.
        if let Ok(message) = <wire::Message as serde::Deserialize>::deserialize(&value) {
            return Some(Message::from_wire(message));
        }
        value.as_object_mut()?.remove("origin")?;
        serde_json::from_value(value).ok().map(Message::from_wire)
    }

    pub fn is_own(&self) -> bool {
        self.from == Sender::Owner && self.origin.is_none() && self.note.is_none()
    }

    /// Whether it adds to a chat's unread count: an agent's own, loud, final message.
    pub fn counts_unread(&self) -> bool {
        self.from == Sender::Agent
            && self.numeric_id() > 0
            && !self.history
            && !self.quiet
            && self.responses.as_ref().is_none_or(Vec::is_empty)
            && !matches!(
                self.format,
                Format::Progress | Format::ProgressCard | Format::ProgressUpdate
            )
    }

    /// Whether it counts in a muted chat: only what sounds despite the mute,
    /// an approval, alert or timer that is not itself quiet.
    pub fn counts_unread_muted(&self) -> bool {
        self.counts_unread()
            && (self.approval.is_some() || self.alert.is_some() || self.timer.is_some())
    }

    /// Whether it says which rows of the message log it becomes, if only that a part has none, or its
    /// call's.
    pub fn names_row(&self) -> bool {
        self.call.is_some() || !self.sources.is_empty()
    }

    pub fn numeric_id(&self) -> u64 {
        numeric_id(&self.id)
    }

    /// Shown between a prompt and its final reply: a turn's response or live progress.
    pub fn is_in_between(&self) -> bool {
        self.step || (self.format == Format::Progress && !self.text.is_empty())
    }

    /// The agent's final reply, the one that notifies; only finals are Markdown.
    pub fn is_final(&self) -> bool {
        self.from == Sender::Agent && self.format == Format::Markdown && !self.step
    }

    /// The status and plan that remain of progress once its responses are shown.
    pub fn is_status(&self) -> bool {
        self.format == Format::Progress && self.text.is_empty()
    }

    /// A status that has no responses either.
    pub fn is_bare_status(&self) -> bool {
        self.is_status() && self.responses.as_ref().is_none_or(Vec::is_empty)
    }

    /// Whether a response is the agent's thinking.
    pub fn is_thought(&self, index: usize) -> bool {
        self.thinking
            .as_ref()
            .is_some_and(|list| list.contains(&(index as u32)))
    }

    /// Its responses without the agent's thinking.
    pub fn said(&self) -> Vec<&str> {
        self.responses
            .iter()
            .flatten()
            .enumerate()
            .filter(|(index, _)| !self.is_thought(*index))
            .map(|(_, text)| text.as_str())
            .collect()
    }

    fn may_speak(&self) -> bool {
        let said = self.from == Sender::Agent && self.kind == Kind::Text;
        said && !self.is_thinking && !self.writing
    }

    /// The prose it reads aloud: of its text, or of each response of a running turn.
    pub fn spoken_text(&self) -> String {
        if !self.may_speak() {
            return String::new();
        }
        let parts = if self.format == Format::Progress {
            self.said()
        } else {
            vec![self.text.as_str()]
        };
        parts
            .into_iter()
            .map(crate::speakable::speakable)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Whether it may have prose to read aloud, without deriving it.
    pub fn may_be_spoken(&self) -> bool {
        if !self.may_speak() {
            return false;
        }
        if self.format == Format::Progress {
            self.said().iter().any(|text| !text.is_empty())
        } else {
            !self.text.is_empty()
        }
    }

    /// A one-line preview for lists and notifications.
    pub fn preview(&self) -> String {
        let first_file = || self.blobs.first().and_then(|blob| blob.file_name.clone());
        let voice = |transcript: &Option<String>| {
            transcript
                .as_ref()
                .map_or("Voice message".to_owned(), |text| format!("🎤 {text}"))
        };
        match self.kind {
            Kind::Image if self.text.is_empty() => "Photo".to_owned(),
            Kind::Image => format!("Photo · {}", self.text),
            Kind::Video if self.text.is_empty() => "Video".to_owned(),
            Kind::Video => format!("Video · {}", self.text),
            Kind::Album if self.text.is_empty() => format!("{} attachments", self.blobs.len()),
            Kind::Album => self.text.clone(),
            Kind::Speech => "Spoken reply".to_owned(),
            Kind::Audio => first_file().unwrap_or_else(|| "Audio".to_owned()),
            Kind::Voice => voice(&self.transcript),
            Kind::Document => first_file().unwrap_or_else(|| "Document".to_owned()),
            Kind::Text => {
                // A turn's newest reply, never its thinking; one that has
                // only thought so far says so.
                if self.is_thinking {
                    return "Thinking…".to_owned();
                }
                if self.text.is_empty()
                    && let Some(reply) = self.spoken.iter().flatten().find(|s| s.mark.is_none())
                {
                    return voice(&reply.transcript);
                }
                // Marks on media or on a page's lines.
                let marks = self.marks.as_ref().map_or(0, Vec::len)
                    + self.page_marks.as_ref().map_or(0, Vec::len);
                if marks > 0 && self.text.is_empty() {
                    return match marks {
                        1 => "1 mark".to_owned(),
                        count => format!("{count} marks"),
                    };
                }
                if self.alert.is_some() {
                    return format!("🔔 {}", self.text);
                }
                if self.timer.is_some() {
                    return format!("⏱ {}", self.text);
                }
                // A question card, what it asks, never its menu's text.
                if let Some(question) = &self.question {
                    return if question.review {
                        "Review answers".to_owned()
                    } else {
                        asked(&question.prompt)
                    };
                }
                // Nor its tool calls: a turn that has only called tools previews nothing.
                let shown = match &self.responses {
                    Some(_) => {
                        let said = self.said();
                        said.iter()
                            .rev()
                            .map(|text| crate::markdown::without_tool_calls(text))
                            .find(|text| !text.trim_matches(is_space).is_empty())
                            .unwrap_or_else(|| {
                                if said.is_empty() {
                                    "Thinking…".to_owned()
                                } else {
                                    String::new()
                                }
                            })
                    }
                    None if self.format == Format::Progress => {
                        crate::markdown::without_tool_calls(&self.text)
                    }
                    None => self.text.clone(),
                };
                opening(&shown)
            }
        }
    }

    /// Whether it, or its turn, has said nothing but its thinking.
    pub fn only_thought(&self) -> bool {
        self.kind == Kind::Text
            && (self.is_thinking
                || self
                    .responses
                    .as_ref()
                    .is_some_and(|list| !list.is_empty() && self.said().is_empty()))
    }

    /// What a chat's row says under its title while its agent is in `state`.
    pub fn row_preview(&self, state: AgentState) -> String {
        if state != AgentState::Running && self.only_thought() {
            return state.label().to_owned();
        }
        let preview = self.preview();
        if !preview.is_empty() {
            return preview;
        }
        // A turn that has only called tools says the newest call, without its mark.
        let newest = match &self.responses {
            Some(_) => self.said().last().copied().unwrap_or(""),
            None => &self.text,
        };
        crate::markdown::last_tool_call(newest)
            .map(|call| {
                crate::markdown::tool_text(&call.name, call.detail.as_deref(), call.described)
            })
            .unwrap_or_default()
    }

    /// A permission dialog still open, with the buttons that answer it.
    pub fn is_open_approval(&self) -> bool {
        self.from == Sender::Agent
            && !self.buttons.is_empty()
            && self
                .approval
                .as_ref()
                .is_some_and(|approval| approval.decision.is_none())
    }

    /// A permission dialog still open that only its agent's terminal answers.
    pub fn is_terminal_approval(&self) -> bool {
        let open = |approval: &wire::Approval| approval.terminal && approval.decision.is_none();
        self.from == Sender::Agent && self.approval.as_ref().is_some_and(open)
    }

    /// A question still open, with the buttons that answer it.
    pub fn is_open_question(&self) -> bool {
        self.from == Sender::Agent
            && !self.buttons.is_empty()
            && self.format == Format::Question
            && self
                .question
                .as_ref()
                .is_some_and(|question| !question.resolved)
    }

    /// A text message that carries nothing besides its text.
    fn is_text_only(&self) -> bool {
        self.kind == Kind::Text
            && self.blobs.is_empty()
            && self.buttons.is_empty()
            && self.responses.as_ref().is_none_or(Vec::is_empty)
            && self.edits.is_empty()
            && self.parts.is_empty()
            && self.timer.is_none()
            && self.alert.is_none()
            && self.marks.as_ref().is_none_or(Vec::is_empty)
            && self.spoken.as_ref().is_none_or(Vec::is_empty)
            && self.page_marks.as_ref().is_none_or(Vec::is_empty)
    }

    /// A text message without text, media, or buttons; a timer or an alert
    /// shows without text.
    pub fn is_blank(&self) -> bool {
        self.is_text_only() && self.text.chars().all(char::is_whitespace)
    }

    /// Whether a chat has nothing to draw of it: it is blank, or belongs to a look at the
    /// agent's terminal ([`is_terminal_look`]).
    pub fn is_hidden(&self) -> bool {
        self.is_blank()
            || (look(self.from, self.format == Format::Plain, &self.text)
                && self.is_text_only()
                && self.question.is_none()
                && self.approval.is_none()
                && self.secret.is_none())
    }

    /// Its photos and videos, in order: what the gallery lists.
    pub fn media(&self) -> impl Iterator<Item = &Blob> {
        self.blobs.iter().filter(|blob| is_media(blob))
    }

    /// Photos and videos alone, with nothing else to show.
    pub fn is_images_only(&self) -> bool {
        let media = self.media().count();
        matches!(self.kind, Kind::Image | Kind::Video | Kind::Album)
            && self.text.is_empty()
            && self.buttons.is_empty()
            && self.reply_to.is_none()
            && media > 0
            && media == self.blobs.len()
    }

    /// Whether a send that failed or was refused offers Send again: never one
    /// the worker refused for a project sandbox, which says why instead, nor
    /// one from a page that never went: its page sends it again.
    pub fn offers_send_again(&self) -> bool {
        matches!(self.delivery, Some(Delivery::Failed | Delivery::Rejected))
            && self.refusal.is_none()
            && !(self.delivery == Some(Delivery::Failed) && self.lost_its_page())
    }

    /// Whether it came from a page, and what it went with is not kept.
    pub(crate) fn lost_its_page(&self) -> bool {
        self.page.is_some() && self.unsent.is_none()
    }

    /// Whether it is the owner's and on no server as far as this device knows: on its way, or failed.
    pub fn is_unconfirmed(&self) -> bool {
        self.from == Sender::Owner
            && matches!(self.delivery, Some(Delivery::Sending | Delivery::Failed))
    }

    /// Whether Send again may run it twice: another server has it and never confirmed it, or its own
    /// said that it may have arrived. Only a server it went to runs its ID once.
    pub fn may_run_twice(&self) -> bool {
        let unsure = !self.went_to.is_empty() && self.first_ms.is_none();
        self.delivery == Some(Delivery::Failed) && (unsure || self.went_elsewhere())
    }

    /// Whether another server than this chat's was sent it, and may have it: an
    /// earlier version of the apps moved to a worker by itself.
    pub fn went_elsewhere(&self) -> bool {
        self.went_to.iter().any(|to| to != PAIRED)
    }

    /// What sending a dropped prompt again sends: its text, or a voice note's
    /// transcript; none when there is none.
    pub fn resend_text(&self) -> Option<String> {
        let text = match self.kind {
            Kind::Voice => self.transcript.as_deref().unwrap_or(""),
            _ => &self.text,
        };
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    /// How the chat shows it. Each response of a running turn becomes its
    /// own agent message, followed by the turn's status and plan.
    pub fn displayed(&self) -> Vec<Message> {
        let Some(responses) = self.responses.as_ref().filter(|list| !list.is_empty()) else {
            return vec![self.clone()];
        };
        let mut shown = Vec::with_capacity(responses.len() + 1);
        for (index, part) in responses.iter().enumerate() {
            let mut response = self.clone();
            response.id = format!("{}~{index}", self.id);
            response.text = part.clone();
            let live = crate::live_edits::shown(index as u32, &self.tool_keys, &self.edits);
            response.edits = live.0;
            response.edit_lines = live.1;
            response.tool_keys = self
                .tool_keys
                .iter()
                .filter(|(at, ..)| *at as usize == index)
                .cloned()
                .collect();
            response.format = Format::Markdown;
            response.responses = None;
            response.thinking = None;
            response.is_thinking = self.is_thought(index);
            response.buttons = Vec::new();
            response.step = true;
            // An interrupted turn is marked once, after its last response.
            response.interrupted = index == responses.len() - 1 && self.interrupted;
            shown.push(response);
        }
        shown.push(self.without_responses());
        shown
    }

    fn without_responses(&self) -> Message {
        Message {
            text: String::new(),
            responses: None,
            edits: Vec::new(),
            tool_keys: Vec::new(),
            interrupted: false,
            ..self.clone()
        }
    }

    /// The last of `displayed`, if that is a status.
    pub fn status(&self) -> Option<Message> {
        let has_responses = self.responses.as_ref().is_some_and(|all| !all.is_empty());
        match has_responses {
            true => Some(self.without_responses()),
            false => self.is_status().then(|| self.clone()),
        }
    }
}

/// The newest line of a message's newest response or text, as plain text:
/// what a working agent is on. Quoted reasoning counts too, without its
/// quote marks.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = latestLine))]
pub fn latest_line(text: &str) -> String {
    let line = lines(text)
        .map(|line| line.trim_start_matches(['>', ' ']))
        .rfind(|line| !line.is_empty())
        .unwrap_or("");
    plain_line(line)
}

/// A decimal message ID's number; 0 for any other.
pub fn numeric_id(id: &str) -> u64 {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    id.parse().unwrap_or(0)
}

pub fn is_image(blob: &Blob) -> bool {
    blob.mime.starts_with("image/")
}

pub fn is_video(blob: &Blob) -> bool {
    blob.mime.starts_with("video/")
}

/// A photo or video: what the viewer and gallery show.
pub fn is_media(blob: &Blob) -> bool {
    is_image(blob) || is_video(blob)
}

/// What marks can go on: a photo, a video, or an audio file, by its type and ID.
#[cfg_attr(feature = "ffi", uniffi::export(name = "blob_is_markable"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = blobIsMarkable))]
pub fn is_markable(mime: &str, id: &str) -> bool {
    mime.starts_with("image/")
        || mime.starts_with("video/")
        || (mime.starts_with("audio/") && id.starts_with("m-"))
}

/// Listed but no longer kept by Vendetta: its size is 0.
#[cfg_attr(feature = "ffi", uniffi::export(name = "blob_is_gone"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = blobIsGone))]
pub fn is_gone(size: u32) -> bool {
    size == 0
}

/// Width over height, when both are known.
#[cfg_attr(feature = "ffi", uniffi::export(name = "blob_aspect_ratio"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = blobAspectRatio))]
pub fn aspect_ratio(width: Option<u32>, height: Option<u32>) -> Option<f64> {
    match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            Some(f64::from(width) / f64::from(height))
        }
        _ => None,
    }
}

/// A page's file name without `.html`, as pins name it.
pub fn page_name(blob: &Blob) -> Option<&str> {
    let name = blob.file_name.as_deref().filter(|name| !name.is_empty())?;
    (blob.mime == "text/html").then(|| name.strip_suffix(".html").unwrap_or(name))
}

/// A video's tracks still kept, with cues to show, each once.
pub fn tracks(blob: &Blob) -> Vec<&wire::Subtitle> {
    let mut seen = Vec::new();
    blob.subtitles
        .iter()
        .filter(|track| {
            let first = track.cues > 0 && !seen.contains(&&track.id);
            if first {
                seen.push(&track.id);
            }
            first
        })
        .collect()
}

/// When the running turn began: the worker's `started` whenever it says,
/// since a turn a manager, a schedule, or background work started has no
/// owner message; else the newest owner message, when no final reply came
/// after it (else it began an earlier turn), never after `seen_ms`, when the
/// app first saw the agent run; else `seen_ms`.
pub fn turn_start(messages: &[Message], started: Option<i64>, seen_ms: i64) -> i64 {
    if let Some(started) = started {
        return started;
    }
    let Some(owner) = messages.iter().rposition(|m| m.from == Sender::Owner) else {
        return seen_ms;
    };
    if messages[owner + 1..].iter().any(Message::is_final) {
        return seen_ms;
    }
    messages[owner].ts.min(seen_ms)
}

/// How long something has run: "12s" in its first minute, then "20m", "1h 3m".
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = elapsedText))]
pub fn elapsed_text(seconds: f64) -> String {
    let ms = if seconds > 0.0 {
        (seconds * 1000.0) as i64
    } else {
        0
    };
    crate::words::fill(&crate::words::elapsed_shapes(), ms)
}

/// A timer's clock: `m:ss`, or `h:mm:ss` from an hour.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn timer_clock(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    }
}

/// The widest the clock gets counting down from `seconds`, in digits of one width.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn timer_widest(seconds: i64) -> String {
    timer_clock(seconds)
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect()
}

/// Whole seconds left at `now_ms`, rounded up, so it reads 0:00 only once due.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn timer_remaining(ends_ms: i64, now_ms: i64) -> i64 {
    ((ends_ms - now_ms) as f64 / 1000.0).ceil().max(0.0) as i64
}

/// How much of a countdown that started at `start_ms` has passed, 0 to 1.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn timer_elapsed(ends_ms: i64, now_ms: i64, start_ms: i64) -> f64 {
    let total = (ends_ms - start_ms) as f64;
    if total <= 0.0 {
        return 1.0;
    }
    ((now_ms - start_ms) as f64 / total).clamp(0.0, 1.0)
}

/// The sound an agent's alert makes when it arrives live at `now_ms`: within
/// a minute of when it was due, `timer_ends_ms` or else `ts`, never as
/// transcript history.
pub fn live_alert(
    from: Sender,
    history: bool,
    alert: Option<wire::AlertSound>,
    ts: i64,
    timer_ends_ms: Option<i64>,
    now_ms: i64,
) -> Option<wire::AlertSound> {
    if from != Sender::Agent || history {
        return None;
    }
    let alert = alert?;
    (now_ms - timer_ends_ms.unwrap_or(ts) <= ALERT_WINDOW_MS).then_some(alert)
}

pub fn alert_label(sound: wire::AlertSound) -> &'static str {
    match sound {
        wire::AlertSound::Ping => "Ping",
        wire::AlertSound::Chime => "Chime",
        wire::AlertSound::Bell => "Bell",
        wire::AlertSound::Alarm => "Alarm",
    }
}

/// An origin card's label: a lead, and the sender's name after it, which
/// opens the sender's chat when it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitOriginLabel {
    pub lead: String,
    pub name: Option<String>,
}

/// An origin card's label ([`KitOriginLabel`]).
pub fn origin_label(origin: &wire::Origin) -> KitOriginLabel {
    use wire::OriginKind as K;
    let name = origin.name.clone();
    let (lead, name) = match origin.kind {
        K::Worker => (name.unwrap_or_else(|| "Vendetta".to_owned()), None),
        K::Agent => match name {
            Some(name) => ("From".to_owned(), Some(name)),
            None => ("From another agent".to_owned(), None),
        },
        K::Schedule => ("Schedule".to_owned(), name),
        K::Dictation => ("Dictation".to_owned(), None),
        K::Plugin => (name.unwrap_or_else(|| "A plugin".to_owned()), None),
        K::Process => (
            name.map_or_else(
                || "From a process".to_owned(),
                |name| format!("From {name}"),
            ),
            None,
        ),
        K::Person => match name {
            Some(name) => ("From".to_owned(), Some(name)),
            None => ("From someone else".to_owned(), None),
        },
    };
    KitOriginLabel { lead, name }
}

/// The label as one line, for screen readers and quotes.
pub fn origin_title(origin: &wire::Origin) -> String {
    match origin_label(origin) {
        KitOriginLabel {
            lead,
            name: Some(name),
        } => format!("{lead} {name}"),
        KitOriginLabel { lead, name: None } => lead,
    }
}

/// Lines as Swift's `isNewline` splits them, empty ones left out.
fn lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split([
        '\n', '\r', '\u{0B}', '\u{0C}', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .filter(|line| !line.is_empty())
}

/// A reply's first line as its row says it. One that only leads in to a list, as "Two things:"
/// does, says nothing alone: the list's first item follows it. Neither code in a block nor a
/// table is ever the line.
fn opening(text: &str) -> String {
    let mut in_code = false;
    let mut said = lines(text)
        .filter(|line| {
            let line = line.trim_start();
            let fence = line.starts_with("```");
            in_code ^= fence;
            !fence && !in_code && !line.starts_with('|')
        })
        .map(plain_line)
        .filter(|line| !line.is_empty());
    let first = said.next().unwrap_or_default();
    match said.next() {
        Some(next) if first.ends_with(':') => format!("{first} {}", item(&next)),
        _ => first,
    }
}

/// What a question card asks, of its heading, the question and what explains it: the first line
/// that ends with a question mark, else the last.
fn asked(prompt: &str) -> String {
    let said: Vec<String> = lines(prompt)
        .map(plain_line)
        .filter(|l| !l.is_empty())
        .collect();
    said.iter()
        .find(|line| line.ends_with('?'))
        .or(said.last())
        .cloned()
        .unwrap_or_else(|| "Question".to_owned())
}

/// A list's line without its number: `Fixed it` of `1. Fixed it`, but all of `1.5 seconds`.
fn item(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_ascii_digit())
        .strip_prefix(['.', ')'])
        .filter(|rest| rest.starts_with(is_space) && rest.len() + 1 < line.len())
        .map_or(line, |rest| rest.trim_start_matches(is_space))
}

/// Tabs and space separators, which a preview trims.
fn is_space(c: char) -> bool {
    c == '\t'
        || (c.is_whitespace() && !matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}'))
}

/// A line as a preview shows it: links as their labels, without the marks of a
/// heading, a quote, a bullet, bold or code.
fn plain_line(line: &str) -> String {
    const MARKS: [&str; 14] = [
        "# ",
        "## ",
        "### ",
        "#### ",
        "##### ",
        "###### ",
        "> ",
        "- [ ] ",
        "- [x] ",
        "- [X] ",
        "- ",
        "* ",
        "+ ",
        "\u{2022} ",
    ];
    let line = line.trim_matches(is_space);
    let line = MARKS
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
        .unwrap_or(line);
    link_labels(line)
        .replace("**", "")
        .replace('`', "")
        .trim_matches(is_space)
        .to_owned()
}

/// Markdown links and images as their labels: `[label](target)`, the target
/// without spaces.
pub fn link_labels(text: &str) -> String {
    if !text.contains("](") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let bang = open > 0 && rest.as_bytes()[open - 1] == b'!';
        let after = &rest[open + 1..];
        let link = after.find(']').and_then(|close| {
            let label = &after[..close];
            let target = after[close + 1..].strip_prefix('(')?;
            let end = target.find(|c: char| c == ')' || c.is_whitespace())?;
            target[end..]
                .starts_with(')')
                .then(|| (label, close + 1 + 1 + end + 1))
        });
        match link {
            Some((label, used)) => {
                out.push_str(&rest[..if bang { open - 1 } else { open }]);
                out.push_str(label);
                rest = &after[used..];
            }
            None => {
                out.push_str(&rest[..open + 1]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// An origin of `kind`, as the wire names it; one the kit does not know reads as an agent's.
pub fn origin(kind: &str, name: Option<String>) -> wire::Origin {
    use wire::OriginKind as K;
    let kind = match kind {
        "worker" => K::Worker,
        "schedule" => K::Schedule,
        "dictation" => K::Dictation,
        "person" => K::Person,
        "plugin" => K::Plugin,
        "process" => K::Process,
        _ => K::Agent,
    };
    wire::Origin {
        kind,
        name,
        topic: None,
        via: None,
    }
}
