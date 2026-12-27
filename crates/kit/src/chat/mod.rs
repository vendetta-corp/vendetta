//! The chat state an app keeps of the server, as the iOS kit kept it: chats,
//! their messages merged into local history, queues, and read markers, built
//! from the app protocol's frames. Each app owns one engine; every call says
//! what it changed (`Report`), so an app updates only those chats and messages
//! in its own copy. Frames that carry no chat state (results, blobs, tasks,
//! people) pass through for the app to read itself.

mod events;
mod log;
mod messages;
mod state;

pub use messages::{Asking, last_active, named};
pub(crate) use state::strip_nulls;
pub use state::{
    Changes, ChatChange, ChatReport, Effect, FORMAT, Features, KNOWN_KEYS, MAX_MESSAGES, PAIRED,
    Pinned, ROOT, RequestResult, State, UNCONFIRMED, key, read_list,
};

use crate::models::Delivery;
use log::Logged;
use serde::Deserialize;
use serde_json::Value;
use state::{has_null, id, seq_of, text};
use std::collections::HashMap;
use vendetta_app_wire as wire;

/// The engine: the state held, and what changed since the last report.
#[derive(Default)]
pub struct Chat {
    pub state: State,
    pub(super) changes: Changes,
    /// Where each send taken out unconfirmed went, by client ID: one going
    /// again under its ID may still have run there.
    pub(super) unanswered: HashMap<String, Vec<String>>,
    /// The chats drawn from the message log, by topic, as last drawn (`log.rs`).
    logged: HashMap<String, Logged>,
    /// Chats that had messages as they got their `log`: drawn from those until its rows are read.
    unswitched: std::collections::HashSet<String>,
}

impl Chat {
    pub fn new() -> Chat {
        Chat::default()
    }

    /// What changed since the last call, taken.
    pub fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    // MARK: Frames

    /// Applies one frame as the server sent it. A null field is read as an
    /// absent one, as the apps' decoders read it.
    pub fn apply(&mut self, frame: &Value) -> Vec<Effect> {
        if has_null(frame) {
            let mut frame = frame.clone();
            strip_nulls(&mut frame);
            return self.apply_frame(&frame);
        }
        self.apply_frame(frame)
    }

    fn apply_frame(&mut self, frame: &Value) -> Vec<Effect> {
        if frame.get("type").and_then(Value::as_str) == Some("events") {
            // Several events at once, such as the missed ones after a reconnect.
            let mut effects = Vec::new();
            for (index, event) in frame
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                effects.extend(self.apply_one(event, Some(index)));
            }
            if let Some(seq) = seq_of(frame) {
                self.state.seq = self.state.seq.max(seq);
            }
            return effects;
        }
        self.apply_one(frame, None)
    }

    /// Whether a pushed frame is new: one without a sequence number always is.
    fn newer(&mut self, frame: &Value) -> bool {
        if let Some(seq) = seq_of(frame) {
            if seq <= self.state.seq {
                return false;
            }
            self.state.seq = seq;
        }
        true
    }

    fn apply_one(&mut self, frame: &Value, index: Option<usize>) -> Vec<Effect> {
        let pass = vec![Effect::Pass(index)];
        match frame.get("type").and_then(Value::as_str).unwrap_or("") {
            "paired" => {
                let (Some(device), Some(token)) = (text(frame, "device"), text(frame, "token"))
                else {
                    return vec![];
                };
                self.state.device = Some(device.clone());
                vec![Effect::Paired { device, token }]
            }
            "snapshot" => {
                // A new connection: copies asked for on the last one never come.
                self.state.awaiting.clear();
                self.forget_requests();
                self.state.reached.clear();
                let mut effects = vec![Effect::Connected, Effect::Resynced];
                effects.extend(self.apply_snapshot(frame));
                effects
            }
            "older_result" => self.apply_older(frame),
            "message_copy" => self.apply_copy(frame),
            "welcome" => {
                self.state.awaiting.clear();
                self.forget_requests();
                self.state.reached.clear();
                if let Ok(welcome) = wire::Welcome::deserialize(frame) {
                    self.state.epoch = welcome.epoch;
                    self.state.device = Some(welcome.device);
                    self.state.features.apply(welcome.features);
                }
                // The list now; the missed events follow it.
                let list = read_list(frame.get("list"));
                if list != self.state.list {
                    self.state.list = list;
                    self.changes.list = true;
                }
                let mut effects = vec![Effect::Connected];
                // A gap the last connection was filling goes on from where it got.
                let gaps: Vec<(String, u64)> = self
                    .state
                    .gaps
                    .iter()
                    .map(|(k, o)| (k.clone(), *o))
                    .collect();
                for (k, boundary) in gaps {
                    effects.extend(self.fill_gap(&k, boundary));
                }
                effects
            }
            "sent" => {
                let (Some(client_id), Some(id)) = (text(frame, "client_id"), id(frame, "id"))
                else {
                    return vec![];
                };
                self.confirm_sent(&client_id, &id);
                vec![Effect::Sent { client_id, id }]
            }
            "send_failed" => {
                let Some(client_id) = text(frame, "client_id") else {
                    return vec![];
                };
                let message = text(frame, "message").unwrap_or_else(|| "Not sent".to_owned());
                let message = crate::agent_toasts::without_cut_code(&message);
                let refusal = frame
                    .get("reason")
                    .and_then(|r| wire::Refusal::deserialize(r).ok());
                self.update_local(&client_id, |m| {
                    m.delivery = Some(Delivery::Failed);
                    m.error = Some(message.clone());
                    m.refusal = refusal;
                    // The server it went to last ran nothing.
                    m.went_to.pop();
                });
                let reason = text(frame, "reason").filter(|reason| !reason.is_empty());
                vec![Effect::SendFailed {
                    client_id,
                    message,
                    reason,
                }]
            }
            "features" => {
                if self.newer(frame)
                    && let Some(features) = frame
                        .get("features")
                        .and_then(|f| wire::Features::deserialize(f).ok())
                {
                    self.state.features.apply(features);
                }
                vec![]
            }
            "tasks" | "projects" | "workers" => {
                // Pushed whole, so a replayed one only repeats what is held.
                if self.newer(frame) { pass } else { vec![] }
            }
            "error"
            | "toast"
            | "blob"
            | "narration_part"
            | "narration_result"
            | "queue_result"
            | "timer_result"
            | "page_result"
            | "schedule_result"
            | "task_result"
            | "agents_result"
            | "projects_result"
            | "notes_result"
            | "media_result"
            | "tool_detail_result"
            | "transcribe_result"
            | "log_result"
            | "push_registered"
            | "web_push_registered"
            | "web_push_unregistered" => pass,
            "pong" => vec![],
            _ => {
                let Some(seq) = seq_of(frame) else {
                    return vec![];
                };
                if seq <= self.state.seq {
                    return vec![];
                }
                self.state.seq = seq;
                self.apply_event(frame, index)
            }
        }
    }
}
