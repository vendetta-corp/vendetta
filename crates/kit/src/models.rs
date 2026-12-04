//! The apps' local views of the wire's chats and messages, built from the
//! `vendetta-app-wire` types as the iOS kit built them, with what both apps
//! derive from them: previews, the lines a working agent shows, how a running
//! turn is displayed, albums, folded responses, and origins.
use serde::{Deserialize, Serialize};
use vendetta_app_wire as wire;

pub use wire::{BlobRef as Blob, Kind, Sender, TextFormat as Format};

/// A chat's state as the app shows it; one the app does not know is `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
            AgentState::Running => "Running",
            AgentState::Idle => "Ready",
            AgentState::Question => "Question waiting",
            AgentState::Approval => "Approval required",
            AgentState::Starting => "Starting…",
            AgentState::TeamWorking => "Team working",
            AgentState::Limited => "Usage limit",
            AgentState::Unknown => "Unknown",
            AgentState::Exited => "Exited",
        }
    }

    /// Approval and questions need the owner; they sort and badge first.
    pub fn needs_attention(self) -> bool {
        matches!(self, AgentState::Approval | AgentState::Question)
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

/// A chat's picture: an emoji, or an image blob.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Picture {
    Emoji(String),
    Image(String),
}

/// An agent chat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Topic {
    pub id: String,
    pub title: String,
    pub state: AgentState,
    pub group: Option<String>,
    pub master: bool,
    pub manager: bool,
    /// Its managers' chats, oldest first.
    pub managers: Vec<String>,
    /// The newest message read on any device.
    pub read: u64,
    pub created_ms: i64,
    pub picture: Option<Picture>,
    /// Live state, never saved.
    pub tools: Vec<ToolCall>,
    /// Its working subagents, whatever its state. Live state, never saved.
    #[serde(default)]
    pub subagents: Vec<wire::Subagent>,
    pub pins: Vec<wire::Pin>,
    pub muted: bool,
    pub kept: bool,
    /// It goes once idle for the server's `ephemeral_after_ms`.
    pub ephemeral: bool,
    /// Live state, never saved.
    pub reload_pending: bool,
    /// When its status was last reported, while it reports no more. Live
    /// state, never saved.
    #[serde(default)]
    pub stale_ms: Option<i64>,
    /// While limited: when its usage limit resets, where known. Live state,
    /// never saved.
    #[serde(default)]
    pub limit_resets_ms: Option<i64>,
    /// While running only for background work its ended turn left: how many
    /// jobs, and when the turn ended. Live state, never saved.
    #[serde(default)]
    pub background_jobs: Option<u32>,
    #[serde(default)]
    pub background_since_ms: Option<i64>,
    /// While running a turn: when it began, by the worker, for its elapsed
    /// time. Live state, never saved.
    #[serde(default)]
    pub turn_started_ms: Option<i64>,
    /// When the owner's Stop reached its agent, while it runs on. Live
    /// state, never saved.
    #[serde(default)]
    pub stopping_ms: Option<i64>,
    /// Its agent runs an older build of its harness: Restart moves it. Live
    /// state, never saved.
    #[serde(default)]
    pub stale_build: Option<wire::StaleBuild>,
    /// Its history could not be read (`failed`: "Couldn't load this chat's
    /// history" with Retry), or is read again. Live state, never saved.
    #[serde(default)]
    pub history: Option<wire::TopicHistory>,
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
}

impl Topic {
    pub fn from_wire(topic: wire::Topic) -> Topic {
        let state = AgentState::from(topic.state);
        let picture = topic
            .avatar
            .and_then(|avatar| match (avatar.emoji, avatar.image) {
                (Some(emoji), _) => Some(Picture::Emoji(emoji)),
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
            managers: topic.managers,
            read: topic.read.parse().unwrap_or(0),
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
            background_since_ms: topic
                .background
                .filter(|_| state == AgentState::Running)
                .map(|work| work.since_ms),
            turn_started_ms: topic
                .turn_started_ms
                .filter(|_| state == AgentState::Running && topic.background.is_none()),
            stopping_ms: topic.stopping_ms,
            stale_build: topic.stale_build.clone(),
            history: topic.history,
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
        }
    }

    /// The newest call in flight while the agent runs, and how many others
    /// are; with none open, the turn's newest, done, alone.
    pub fn current_tool(&self) -> Option<(&ToolCall, usize)> {
        if self.state != AgentState::Running {
            return None;
        }
        current_tool(&self.tools)
    }
}

/// The newest open call and how many more are open; with none open, the newest, done.
pub fn current_tool(tools: &[ToolCall]) -> Option<(&ToolCall, usize)> {
    let open: Vec<&ToolCall> = tools.iter().filter(|tool| !tool.done).collect();
    let call = open.last().copied().or(tools.last())?;
    Some((call, open.len().saturating_sub(1)))
}

/// A blank summary is none: the line reads "AskUserQuestion, done", never " , done".
fn tool_call(call: wire::ToolCall) -> ToolCall {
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
    /// Why the worker refused it, while `rejected`.
    pub reason: Option<String>,
    pub refusal: Option<wire::Refusal>,
    pub history: bool,
    pub transcript: Option<String>,
    pub interrupted: bool,
    pub responses: Option<Vec<String>>,
    pub thinking: Option<Vec<u32>>,
    /// One response of a running turn that is the agent's thinking.
    pub is_thinking: bool,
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
    /// A request for a secret, on the message holding its buttons.
    #[serde(default)]
    pub secret: Option<wire::SecretCard>,
    pub links: Option<Vec<String>>,
    pub same: Option<Vec<String>>,
    /// One response of a running turn, as `displayed` shows it.
    pub step: bool,
    pub alert: Option<wire::AlertSound>,
    pub page: Option<String>,
    pub timer: Option<wire::Timer>,
    pub anchor: Option<String>,
    pub refs: Option<Vec<wire::Ref>>,
    /// Who sent an owner-side message in the owner's place.
    pub origin: Option<wire::Origin>,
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
    pub rev: u64,
}

fn some_vec<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

/// How long after an alert was due it may still sound, in milliseconds.
pub const ALERT_WINDOW_MS: i64 = 60_000;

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
        let reason = message
            .reason
            .filter(|_| delivery == Some(Delivery::Rejected));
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
            reason,
            refusal: None,
            history: message.history,
            transcript: message.transcript,
            interrupted: message.interrupted,
            responses: some_vec(message.responses),
            thinking: some_vec(message.thinking),
            is_thinking: false,
            progress: message.progress,
            progress_update: message.progress_update,
            progress_item: message.progress_item,
            question: message.question,
            answered: message.answered,
            approval: message.approval,
            secret: message.secret,
            links: some_vec(message.links),
            same: some_vec(message.same),
            step: false,
            alert: message.alert,
            page: message.page,
            timer: message.timer,
            anchor: message.anchor,
            refs: some_vec(message.refs),
            origin: None,
            marks: some_vec(message.marks),
            marked: some_vec(message.marked),
            spoken: some_vec(message.spoken),
            page_marks: some_vec(message.page_marks),
            mentions: None,
            note: message.note,
            rev: message.rev,
        };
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
            // A root-chat alert or timer names what sounded it; no chat to open.
            shown.origin = Some(wire::Origin {
                kind: origin.kind,
                name: origin.name.filter(|name| !name.trim().is_empty()),
                topic: None,
                via: None,
            });
        }
        shown
    }

    /// A message frame's payload, when it is one. An origin of a kind this
    /// app does not know yet leaves the rest of the message, shown as the owner's.
    pub fn from_json(mut value: serde_json::Value) -> Option<Message> {
        if let Ok(message) = serde_json::from_value::<wire::Message>(value.clone()) {
            return Some(Message::from_wire(message));
        }
        value.as_object_mut()?.remove("origin")?;
        serde_json::from_value(value).ok().map(Message::from_wire)
    }

    pub fn is_own(&self) -> bool {
        self.from == Sender::Owner && self.origin.is_none() && self.note.is_none()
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

    fn thought(&self, index: usize) -> bool {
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
            .filter(|(index, _)| !self.thought(*index))
            .map(|(_, text)| text.as_str())
            .collect()
    }

    fn may_speak(&self) -> bool {
        self.from == Sender::Agent && self.kind == Kind::Text && !self.is_thinking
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
                        plain_line(lines(&question.prompt).next().unwrap_or("Question"))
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
                plain_line(lines(&shown).next().unwrap_or(""))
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
            .map(|(name, detail)| crate::markdown::tool_text(&name, detail.as_deref()))
            .unwrap_or_default()
    }

    /// A text message without text, media, or buttons; a timer or an alert
    /// shows without text.
    pub fn is_blank(&self) -> bool {
        self.kind == Kind::Text
            && self.text.chars().all(char::is_whitespace)
            && self.blobs.is_empty()
            && self.buttons.is_empty()
            && self.responses.as_ref().is_none_or(Vec::is_empty)
            && self.timer.is_none()
            && self.alert.is_none()
            && self.marks.as_ref().is_none_or(Vec::is_empty)
            && self.spoken.as_ref().is_none_or(Vec::is_empty)
            && self.page_marks.as_ref().is_none_or(Vec::is_empty)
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
    /// the worker refused for a project sandbox, which says why instead.
    pub fn offers_send_again(&self) -> bool {
        matches!(self.delivery, Some(Delivery::Failed | Delivery::Rejected))
            && self.refusal.is_none()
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
            response.format = Format::Markdown;
            response.responses = None;
            response.thinking = None;
            response.is_thinking = self.thought(index);
            response.buttons = Vec::new();
            response.step = true;
            // An interrupted turn is marked once, after its last response.
            response.interrupted = index == responses.len() - 1 && self.interrupted;
            shown.push(response);
        }
        let mut status = self.clone();
        status.text = String::new();
        status.responses = None;
        status.interrupted = false;
        shown.push(status);
        shown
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

/// An agent's audio file Vendetta keeps, not a voice note or spoken reply.
pub fn is_audio_file(blob: &Blob) -> bool {
    blob.mime.starts_with("audio/") && blob.id.starts_with("m-")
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

/// When the running turn began: the newest owner message, when no final
/// reply came after it, never after `seen_ms`; else `seen_ms`.
pub fn turn_start(messages: &[Message], seen_ms: i64) -> i64 {
    let Some(owner) = messages.iter().rposition(|m| m.from == Sender::Owner) else {
        return seen_ms;
    };
    if messages[owner + 1..].iter().any(Message::is_final) {
        return seen_ms;
    }
    messages[owner].ts.min(seen_ms)
}

/// A running turn's elapsed time: "12s", "1m 20s", "1h 3m".
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = elapsedText))]
pub fn elapsed_text(seconds: f64) -> String {
    let total = if seconds > 0.0 { seconds as i64 } else { 0 };
    let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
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

/// Tabs and space separators, which a preview trims.
fn is_space(c: char) -> bool {
    c == '\t'
        || (c.is_whitespace() && !matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}'))
}

/// A line as a preview shows it: links as their labels, without bold or code marks.
fn plain_line(line: &str) -> String {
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
