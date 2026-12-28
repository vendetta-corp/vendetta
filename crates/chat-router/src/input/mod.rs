//! An input's way to its agent, in stages that run in this order: callbacks,
//! then slash commands, then the target conversation, then the exact agent
//! with every guard, then the guarded submission. Each stage ends the input
//! (`None`) where it is answered or refused, and the order of its checks is
//! the order the rules in `crates/chat-router/AGENTS.md` rely on.

use super::*;

/// What a prompt whose delivery could not be confirmed says on its message.
pub(super) const UNCONFIRMED: &str = "Vendetta couldn't confirm this reached the agent, so it may not have arrived. It won't be sent again on its own; check the agent's reply before resending it.";
/// Bounds one off-thread `send_message` wait past worker `LOCK_WAIT + clear_prompt + paste + confirm`,
/// so a hung worker settles the chat unconfirmed instead of wedging it.
pub(super) const OFF_THREAD_SEND_TIMEOUT: Duration = Duration::from_secs(55);

/// A stage that answered or refused the input: it goes no further.
fn done<T>(result: Result<()>) -> Result<Option<T>> {
    result.map(|()| None)
}

/// What a chat says of a recording that ran on past the seconds `heard` of it.
pub(super) fn cut_line(what: &str, ran: Option<u32>, heard: u32) -> String {
    let heard_for = crate::spoken::clock(heard);
    let ran = match ran.filter(|ran| *ran > heard) {
        Some(ran) => format!("ran {}", crate::spoken::clock(ran)),
        None => format!("ran past {heard_for}"),
    };
    format!("{what} {ran}; the first {heard_for} was transcribed and sent. The rest was not.")
}

/// The input's text and the command it names.
pub(super) struct Command<'u> {
    text: std::borrow::Cow<'u, str>,
    command: Option<&'static str>,
    slash: bool,
    queue: bool,
    photo_path: Option<&'u str>,
}

/// What came of a send off the router's thread.
pub(super) struct Sent {
    pub(super) result: Result<Value>,
    /// How one that failed stands with its worker.
    pub(super) standing: crate::backend::Standing,
    /// What came of taking it back instead, as [`crate::backend::Backend::take_back`] says.
    pub(super) back: Option<std::result::Result<(), String>>,
}

/// A `send_message` call running off the router thread (e.g. an agy send
/// waiting on its pane typing lock, `clear_prompt`, or screen confirmation)
/// and any later input to that same chat held in order behind it.
pub(super) struct InFlightSend {
    pub(super) update: Incoming,
    pub(super) key: String,
    pub(super) agent: Agent,
    pub(super) images_empty: bool,
    pub(super) voice_transcript: Option<String>,
    pub(super) cut: Vec<(&'static str, Option<u32>, u32)>,
    pub(super) receiver: Option<std::sync::mpsc::Receiver<Sent>>,
    pub(super) held: std::collections::VecDeque<Incoming>,
    /// What it sends, where the worker saves it under a request: sent again until that answers.
    pub(super) again: Option<crate::backend::Prompt>,
    /// How often the worker answered that it has no such message.
    pub(super) missed: u8,
    /// Why it waits, while its worker can't say how it stands.
    pub(super) why: &'static str,
    /// The owner cancelled it: it is taken back where its worker may have it.
    pub(super) cancel: bool,
    /// A stop took back what waits: it is not sent again.
    pub(super) dropped: bool,
}

impl InFlightSend {
    /// Whether it was sent once its agent had ended or was being stopped: that drops nothing of it.
    pub(super) fn after_stop(&self) -> bool {
        self.again.as_ref().is_some_and(|prompt| prompt.ended)
    }
}

/// The conversation an input goes to.
pub(super) struct Target {
    root: bool,
    key: String,
    index: usize,
    ordinary_prompt: bool,
    /// The Master, ended by a restart under way: its worker saves the message, which starts it.
    restarting: Option<Agent>,
}

impl Router {
    /// Buttons: approvals, deletions, voice retries, the dashboard, and status cards.
    pub(super) fn input_callback(&mut self, update: &Incoming) -> Result<Option<()>> {
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("a:"))
        {
            return done(self.approval_callback(update));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("x:"))
        {
            return done(self.delete_callback(update));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("k:"))
        {
            return done(self.secret_callback(update));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data == crate::SEND_NOW)
        {
            return done(self.send_now(update));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data == crate::CANCEL_WAITING)
        {
            return done(self.cancel_waiting(update));
        }
        // The app itself stops the agent.
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data == crate::STOP_WAITING)
        {
            return done(self.drop_waiting_at(&update.destination));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("vr:"))
        {
            return done(self.voice_retry_callback(update));
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("d:"))
        {
            if self.dashboard_callback(update).is_err() {
                self.callback_refusal(
                    update,
                    "This dashboard view is unavailable or expired. Reopen the pinned control dashboard.",
                );
            }
            self.active()?;
            return Ok(None);
        }
        if update
            .callback
            .as_ref()
            .is_some_and(|callback| callback.data.starts_with("s:"))
        {
            let result = self.status_callback(update);
            if result.is_err() {
                self.callback_refusal(
                    update,
                    "Status control rejected; inspect the current card and agent terminal.",
                );
            }
            self.active()?;
            // Rejected display controls get only an ephemeral acknowledgment;
            // they must never become text input or an uncertain notice.
            return Ok(None);
        }
        Ok(Some(()))
    }

    /// Guards before any command, then the slash commands answered here.
    pub(super) fn input_command<'u>(
        &mut self,
        update: &'u Incoming,
        initial: Option<&Agent>,
    ) -> Result<Option<Command<'u>>> {
        if self
            .state
            .topics
            .iter()
            .any(|topic| topic.deleted && topic.destination.as_ref() == Some(&update.destination))
        {
            self.refuse_input(update, Refusal::Deleted)?;
            return Ok(None);
        }
        if update.voice.is_some()
            && (update.photo.is_some()
                || update.document.is_some()
                || update.callback.is_some()
                || update.text.is_some())
        {
            return done(self.rejected_input(update, Refusal::MixedVoice, "Send voice notes separately from text, photos, and question answers. Nothing was submitted."));
        }
        let raw_text = update.text.as_deref().unwrap_or_default();
        let parsed = commands::parse(raw_text, self.transport.bot_username());
        let (local, normalized, arguments, slash) = match parsed {
            // Released to its agent: no command of this chat, but by its full
            // name, as omp's own `/q` quits.
            commands::Parsed::Slash { text, .. } if initial.is_some() => (None, text, "", false),
            _ if initial.is_some() => (None, std::borrow::Cow::Borrowed(raw_text), "", false),
            commands::Parsed::Plain => (None, std::borrow::Cow::Borrowed(raw_text), "", false),
            commands::Parsed::OtherBot => return Ok(None),
            commands::Parsed::Invalid(message) => {
                return done(self.rejected_input(update, Refusal::InvalidCommand, &message));
            }
            commands::Parsed::Slash {
                local,
                text,
                arguments,
            } => (local, text, arguments, true),
        };
        if slash
            && (update.photo.is_some()
                || update.voice.is_some()
                || update.callback.is_some()
                || update.reply_voice.is_some()
                || update.reply_photo.is_some()
                || update.document.is_some()
                || update.reply_document.is_some()
                || update.reply_text.is_some()
                || update.reply_item.is_some()
                || update.reply_to.is_some()
                || update.marks.is_some())
        {
            return done(self.rejected_input(
                update,
                Refusal::MixedCommand,
                "Send slash commands separately from media and replies. Nothing was sent.",
            ));
        }
        let command = local.map(|name| match name {
            "help" => "/help",
            "session" => "/session",
            "agents" => "/agents",
            "status" => "/status",
            "read" => "/read",
            "progress" => "/progress",
            "stop" => "/stop",
            "delete" => "/delete",
            "undelete" => "/undelete",
            "photo" => "/photo",
            "queue" => "/queue",
            "mute" => "/mute",
            "unmute" => "/unmute",
            "keep" => "/keep",
            "unkeep" => "/unkeep",
            "usage" => "/usage",
            _ => unreachable!(),
        });
        let queue = local == Some("queue");
        if queue && update.destination.thread.is_none() {
            return done(self.rejected_input(
                update,
                Refusal::Queue,
                "Use /queue <prompt> inside the topic of a live agent that queues prompts. Nothing was sent.",
            ));
        }
        let photo_path = (local == Some("photo")).then_some(arguments);
        if command == Some("/session") {
            return done(self.notice(
                &update.destination,
                "Session creation is available on Telegram only.",
            ));
        }
        if command == Some("/help") {
            return done(self.notice(&update.destination, &commands::help()));
        }
        if command == Some("/usage") {
            ensure!(update.authorized, "Unauthorized usage inspection");
            return done(self.usage_command(&update.destination));
        }
        if command == Some("/progress") {
            ensure!(update.authorized, "Unauthorized Progress inspection");
            return done(self.progress_command(&update.destination));
        }
        if let Some(word @ ("/mute" | "/unmute")) = command {
            ensure!(update.authorized, "Unauthorized mute");
            return done(self.flag_command(
                &update.destination,
                chats::Flag::Mute,
                word == "/mute",
            ));
        }
        if command == Some("/undelete") {
            ensure!(update.authorized, "Unauthorized undelete");
            return done(self.undelete_command(&update.destination));
        }
        if let Some(word @ ("/keep" | "/unkeep")) = command {
            ensure!(update.authorized, "Unauthorized keep");
            return done(self.flag_command(
                &update.destination,
                chats::Flag::Keep,
                word == "/keep",
            ));
        }
        if command == Some("/agents") {
            let agents = self.discover()?;
            let master = self.master(&agents).map(|agent| agent.id.as_str());
            let mut lines = vec!["Live agents (read-only discovery):".to_owned()];
            for agent in &agents {
                let name = topic_name(agent, master == Some(agent.id.as_str()));
                lines.push(format!(
                    "{} [{}] — {}{}{}",
                    name,
                    agent.provider,
                    agent_state_label(agent),
                    if unique(&agents, agent) {
                        ""
                    } else {
                        " (ambiguous; blocked)"
                    },
                    if self.state.topics.iter().any(|topic| {
                        topic.conversation_key == agent.conversation_key && topic.rename.is_some()
                    }) {
                        " (topic title uncertain; routing unaffected)"
                    } else {
                        ""
                    }
                ));
            }
            if agents.is_empty() {
                lines.push("No live agents.".into());
            }
            lines.push(self.idle_scope_status());
            for agent in &agents {
                lines.push(format!(
                    "{}: {}",
                    agent.title,
                    self.idle_agent_reason(agent)
                ));
            }
            for topic in &self.state.topics {
                if let Some(summary) = self.idle_topic_status(topic) {
                    lines.push(format!("{}: {summary}", topic.title));
                }
            }
            return done(self.notice(&update.destination, &lines.join("\n")));
        }
        Ok(Some(Command {
            text: normalized,
            command,
            slash,
            queue,
            photo_path,
        }))
    }
}

mod guards;
mod outcomes;
mod sending;
mod submit;
mod target;

/// An input refused by a check before anything was sent: nothing is uncertain.
#[derive(Debug)]
pub(crate) struct PreflightRefused;

impl std::fmt::Display for PreflightRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Nothing was sent: the agent could not be checked first")
    }
}

impl std::error::Error for PreflightRefused {}

/// Whether `error` is an input's refusal before anything was sent.
pub(crate) fn preflight_refused(error: &anyhow::Error) -> bool {
    error.downcast_ref::<PreflightRefused>().is_some()
}
