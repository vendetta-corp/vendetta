//! Command mode for the iOS kit, through UniFFI: the words that always work,
//! a reply's agent lines, the engine's priority cards, and the line's state
//! (`CommandLine`), whose calls say what the app does.
use crate::command::{self, AgentLine, CardButton, PriorityCard};
use crate::command_line::{CommandAction, Line, PendingAnswer, VoicePhase};
use crate::ffi_chat::ChatEngine;
use std::sync::{Arc, Mutex};

/// While muted, whether what was said was "unmute" on its own.
#[uniffi::export]
pub fn command_unmutes(text: String) -> bool {
    Line::heard_while_muted(&text)
}

#[uniffi::export]
pub fn command_agent_line(text: String) -> Option<String> {
    command::agent_line(&text)
}

#[uniffi::export]
pub fn command_agent_lines(markdown: String) -> Vec<AgentLine> {
    command::agent_lines(&markdown)
}

#[uniffi::export]
pub fn command_without_agent_lines(
    markdown: String,
    spoken: String,
    only: Option<Vec<String>>,
) -> String {
    command::without_agent_lines(&markdown, &spoken, only.as_deref())
}

#[uniffi::export]
impl ChatEngine {
    /// Every open question and approval the command feed covers that can be answered from here,
    /// newest first. `away`: the hosts out of reach.
    pub fn priority_cards(&self, away: Vec<String>) -> Vec<PriorityCard> {
        self.with(|chat| command::priority_cards(&chat.state.topics, &chat.state.messages, &away))
    }

    /// The root chat's messages, by id, whose card a computer raised itself and waits for the owner.
    pub fn waiting_cards(&self) -> Vec<String> {
        self.with(|chat| {
            let root = chat.state.messages.get("");
            let waiting = crate::secret_card::waiting(root.map_or(&[], Vec::as_slice));
            waiting.iter().map(|message| message.id.clone()).collect()
        })
    }

    /// The Notices screen's waiting decisions, alerts, and bell badge.
    pub fn notices(&self) -> crate::notices::KitNotices {
        self.with(|chat| {
            let root = chat.state.messages.get("");
            crate::notices::notices(root.map_or(&[], Vec::as_slice), chat.state.root_read)
        })
    }

    /// A message's agent lines, as its Markdown writes them.
    pub fn command_agent_lines(&self, topic: Option<String>, id: String) -> Vec<AgentLine> {
        self.with(|chat| {
            chat.find(topic.as_deref(), &id)
                .map(|message| command::agent_lines(&command::markdown_of(message)))
                .unwrap_or_default()
        })
    }

    /// What of a message is shown large: its speakable text without the
    /// agent lines its Markdown shows as rows, those `only` names or all.
    pub fn command_spoken(
        &self,
        topic: Option<String>,
        id: String,
        only: Option<Vec<String>>,
    ) -> String {
        self.with(|chat| {
            // A running turn's response is `id~index`: its turn's Markdown.
            let own = id.split('~').next().unwrap_or(&id);
            let Some(message) = chat.find(topic.as_deref(), own) else {
                return String::new();
            };
            let markdown = command::markdown_of(message);
            let spoken = chat.spoken_text(topic.as_deref(), &id, true);
            command::without_agent_lines(&markdown, &spoken, only.as_deref())
        })
    }
}

/// One command-mode line's state.
#[derive(uniffi::Object)]
pub struct KitCommandLine {
    line: Mutex<Line>,
}

impl KitCommandLine {
    fn with<T>(&self, f: impl FnOnce(&mut Line) -> T) -> T {
        f(&mut self.line.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[uniffi::export]
impl KitCommandLine {
    #[uniffi::constructor]
    pub fn new(cancel_ms: f64, lag_ms: f64) -> Arc<KitCommandLine> {
        Arc::new(KitCommandLine {
            line: Mutex::new(Line::new(cancel_ms, lag_ms)),
        })
    }

    pub fn start(&self, newest: i64, cards: Vec<PriorityCard>) {
        self.with(|line| line.start(newest, cards));
    }

    pub fn close(&self) {
        self.with(Line::close);
    }

    pub fn cards(&self) -> Vec<PriorityCard> {
        self.with(|line| line.cards().to_vec())
    }

    pub fn pending(&self) -> Option<PendingAnswer> {
        self.with(|line| line.pending().cloned())
    }

    pub fn shown_card(&self) -> Option<PriorityCard> {
        self.with(|line| line.shown_card().cloned())
    }

    pub fn set_aside(&self) {
        self.with(Line::set_aside);
    }

    pub fn update(&self, cards: Vec<PriorityCard>) -> Vec<CommandAction> {
        self.with(|line| line.update(cards))
    }

    pub fn phase(&self, phase: VoicePhase) -> Vec<CommandAction> {
        self.with(|line| line.phase(phase))
    }

    pub fn hush(&self) -> Vec<CommandAction> {
        self.with(Line::hush)
    }

    pub fn read(&self, id: String, heard: bool) {
        self.with(|line| line.read(&id, heard));
    }

    pub fn note(&self, now_ms: f64, looking_at: Option<String>, seen: Vec<String>) {
        self.with(|line| line.note(now_ms, looking_at.as_deref(), &seen));
    }

    pub fn speech_began(
        &self,
        turn: u32,
        now_ms: f64,
        looking_at: Option<String>,
        seen: Vec<String>,
    ) {
        self.with(|line| line.speech_began(turn, now_ms, looking_at.as_deref(), &seen));
    }

    pub fn heard(
        &self,
        text: String,
        turn: u32,
        looking_at: Option<String>,
        master_busy: bool,
        seen: Vec<String>,
    ) -> Option<Vec<CommandAction>> {
        self.with(|line| line.heard(&text, turn, looking_at.as_deref(), master_busy, &seen))
    }

    pub fn step(
        &self,
        ms: f64,
        phase: VoicePhase,
        heard: bool,
        on_way: bool,
    ) -> Vec<CommandAction> {
        self.with(|line| line.step(ms, phase, heard, on_way))
    }

    pub fn answer(&self, card: PriorityCard, allow: bool) -> Option<CommandAction> {
        self.with(|line| line.answer(&card, allow))
    }

    pub fn press(&self, card: PriorityCard, button: CardButton) -> CommandAction {
        self.with(|line| line.press(&card, button))
    }

    pub fn cancel(&self, spoken: bool) -> Vec<CommandAction> {
        self.with(|line| line.cancel(spoken))
    }
}

/// A slash command as `commands::SlashCommand` reads it.
#[derive(uniffi::Record)]
pub struct KitSlashCommand {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    pub source: String,
}

/// A chat's slash commands, as `agents commands` answers.
#[derive(uniffi::Record)]
pub struct KitSlashCommandList {
    pub live: bool,
    pub commands: Vec<KitSlashCommand>,
}

/// A chat's slash commands from the `commands` reply's JSON; none when it is not one.
#[uniffi::export]
pub fn slash_command_list(json: String) -> Option<KitSlashCommandList> {
    let list = crate::commands::read_list(&serde_json::from_str(&json).ok()?)?;
    Some(KitSlashCommandList {
        live: list.live,
        commands: list
            .commands
            .into_iter()
            .map(|c| KitSlashCommand {
                name: c.name,
                description: c.description,
                hint: c.hint,
                source: c.source,
            })
            .collect(),
    })
}
