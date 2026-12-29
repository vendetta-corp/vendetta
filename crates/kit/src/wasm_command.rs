//! Command mode for the web client: the words that always work, a reply's
//! agent lines, the engine's priority cards, and the line's state
//! (`CommandLine`), whose calls answer with what the app does, as JSON.
use crate::command::{self, CardButton, PriorityCard};
use crate::command_line::{Line, VoicePhase};
use crate::wasm_chat::WebChatEngine;
use serde::Serialize;
use wasm_bindgen::prelude::*;

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[wasm_bindgen(js_name = commandUnmutes)]
pub fn command_unmutes(text: &str) -> bool {
    Line::heard_while_muted(text)
}

#[wasm_bindgen(js_name = commandAgentLine)]
pub fn command_agent_line(text: &str) -> Option<String> {
    command::agent_line(text)
}

/// `[{text, label?, hash}]`.
#[wasm_bindgen(js_name = commandAgentLines)]
pub fn command_agent_lines(markdown: &str) -> String {
    json(&command::agent_lines(markdown))
}

fn cards(text: &str) -> Vec<PriorityCard> {
    serde_json::from_str::<Vec<serde_json::Value>>(text)
        .unwrap_or_default()
        .iter()
        .filter_map(read_card)
        .collect()
}

fn read_button(value: &serde_json::Value) -> Option<CardButton> {
    Some(CardButton {
        text: value.get("text")?.as_str()?.to_owned(),
        data: value.get("data")?.as_str()?.to_owned(),
        role: value
            .get("role")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    })
}

/// A card as `priorityCards` gave it.
fn read_card(value: &serde_json::Value) -> Option<PriorityCard> {
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    Some(PriorityCard {
        kind: match value.get("kind")?.as_str()? {
            "approval" => command::CardKind::Approval,
            _ => command::CardKind::Question,
        },
        topic: text("topic")?,
        message: text("message")?,
        ts: value.get("ts")?.as_f64()? as i64,
        who: text("who").or_else(|| text("title"))?,
        title: text("title")?,
        text: text("text")?,
        headline: text("headline").unwrap_or_default(),
        tool: text("tool"),
        // The line speaks of a card; only a screen draws its call.
        call: None,
        code: text("code"),
        allow: value.get("allow").and_then(read_button),
        deny: value.get("deny").and_then(read_button),
        options: value
            .get("options")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(read_button).collect())
            .unwrap_or_default(),
        announcement: text("announcement").unwrap_or_default(),
        said: value.get("said").and_then(|v| v.as_bool()) == Some(true),
        beside: value.get("beside").and_then(|v| v.as_bool()) == Some(true),
    })
}

#[wasm_bindgen(js_class = ChatEngine)]
impl WebChatEngine {
    /// Every open question and approval the command feed covers that can be answered from here,
    /// newest first, as JSON `[{kind, topic, message, ts, title, text, headline, tool?, call?,
    /// code?, allow?, deny?, options, announcement, said, who, beside?}]`. `away`: the hosts out of reach.
    #[wasm_bindgen(js_name = priorityCards)]
    pub fn priority_cards(&self, away: Vec<String>) -> String {
        json(&command::priority_cards(
            &self.chat.state.topics,
            &self.chat.state.messages,
            &away,
        ))
    }

    /// The same for every agent, a team's members too.
    #[wasm_bindgen(js_name = openCards)]
    pub fn open_cards(&self, away: Vec<String>) -> String {
        json(&command::open_cards(
            &self.chat.state.topics,
            &self.chat.state.messages,
            &away,
        ))
    }

    /// The root chat's messages, by id, whose card a computer raised itself and waits for the owner.
    #[wasm_bindgen(js_name = waitingCards)]
    pub fn waiting_cards(&self) -> Vec<String> {
        let root = self.chat.state.messages.get("");
        let waiting = crate::secret_card::waiting(root.map_or(&[], Vec::as_slice));
        waiting.iter().map(|message| message.id.clone()).collect()
    }

    /// The Notices screen's waiting decisions, alerts, and bell badge, as JSON.
    #[wasm_bindgen(js_name = notices)]
    pub fn notices(&self) -> String {
        let root = self.chat.state.messages.get("");
        json(&crate::notices::notices(
            root.map_or(&[], Vec::as_slice),
            self.chat.state.root_read,
        ))
    }

    /// A message's Markdown: its text, or a running turn's responses.
    #[wasm_bindgen(js_name = commandMarkdown)]
    pub fn command_markdown(&self, topic: Option<String>, id: &str) -> String {
        self.chat
            .find(topic.as_deref(), id)
            .map(command::markdown_of)
            .unwrap_or_default()
    }
}

/// One command-mode line's state. Calls that act answer with what the app
/// does, as JSON `[{kind, …}]` (`crates/kit/src/command_line.rs`'s `CommandAction`).
#[wasm_bindgen(js_name = CommandLine)]
pub struct WebCommandLine {
    line: Line,
}

#[wasm_bindgen(js_class = CommandLine)]
impl WebCommandLine {
    #[wasm_bindgen(constructor)]
    pub fn new(cancel_ms: f64, lag_ms: f64) -> WebCommandLine {
        WebCommandLine {
            line: Line::new(cancel_ms, lag_ms),
        }
    }

    pub fn start(&mut self, newest: f64, cards_json: &str) {
        self.line.start(newest as i64, cards(cards_json));
    }

    pub fn close(&mut self) {
        self.line.close();
    }

    /// `{card, allow, leftMs, totalMs, reading, readId}`, or none.
    pub fn pending(&self) -> Option<String> {
        self.line.pending().map(json)
    }

    #[wasm_bindgen(js_name = shownCard)]
    pub fn shown_card(&self) -> Option<String> {
        self.line.shown_card().map(|card| card.message.clone())
    }

    #[wasm_bindgen(js_name = setAside)]
    pub fn set_aside(&mut self) {
        self.line.set_aside();
    }

    pub fn update(&mut self, cards_json: &str) -> String {
        json(&self.line.update(cards(cards_json)))
    }

    pub fn phase(&mut self, phase: &str) -> String {
        json(&self.line.phase(VoicePhase::read(phase)))
    }

    pub fn hush(&mut self) -> String {
        json(&self.line.hush())
    }

    pub fn read(&mut self, id: &str, heard: bool) {
        self.line.read(id, heard);
    }

    pub fn note(&mut self, now_ms: f64, looking_at: Option<String>, seen: Vec<String>) {
        self.line.note(now_ms, looking_at.as_deref(), &seen);
    }

    #[wasm_bindgen(js_name = speechBegan)]
    pub fn speech_began(
        &mut self,
        turn: u32,
        now_ms: f64,
        looking_at: Option<String>,
        seen: Vec<String>,
    ) {
        let looking_at = looking_at.as_deref();
        self.line.speech_began(turn, now_ms, looking_at, &seen);
    }

    pub fn heard(
        &mut self,
        text: &str,
        turn: u32,
        looking_at: Option<String>,
        master_busy: bool,
        seen: Vec<String>,
    ) -> Option<String> {
        self.line
            .heard(text, turn, looking_at.as_deref(), master_busy, &seen)
            .map(|actions| json(&actions))
    }

    pub fn step(&mut self, ms: f64, phase: &str, heard: bool, on_way: bool) -> String {
        json(&self.line.step(ms, VoicePhase::read(phase), heard, on_way))
    }

    /// The card's Allow or Deny: `[action]`, or `[]` without that button.
    pub fn answer(&mut self, card_json: &str, allow: bool) -> String {
        let card = serde_json::from_str(card_json)
            .ok()
            .and_then(|v| read_card(&v));
        json(
            &card
                .and_then(|card| self.line.answer(&card, allow))
                .into_iter()
                .collect::<Vec<_>>(),
        )
    }

    /// The approval "allow" or "deny" would answer: `{actions}` to do, and the `text` to show when
    /// nothing was answered. `seen`: the approvals whose card stands on screen, by message.
    #[wasm_bindgen(js_name = answerSubject)]
    pub fn answer_subject(
        &mut self,
        allow: bool,
        looking_at: Option<String>,
        seen: Vec<String>,
    ) -> String {
        let looking_at = looking_at.as_deref();
        let (actions, text) = self.line.answer_subject(allow, looking_at, &seen);
        json(&serde_json::json!({ "actions": actions, "text": text }))
    }

    pub fn cancel(&mut self, spoken: bool) -> String {
        json(&self.line.cancel(spoken))
    }
}

/// A chat's slash commands from the `commands` reply's JSON, as JSON
/// `{live, commands: [{name, description, hint?, source}]}`; none when it is not one.
#[wasm_bindgen(js_name = slashCommandList)]
pub fn slash_command_list(json: &str) -> Option<String> {
    crate::commands::read_list(&serde_json::from_str(json).ok()?).map(|list| self::json(&list))
}
