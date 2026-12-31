//! The chat state an app keeps of the server, as the iOS kit kept it: chats,
//! their messages merged into local history, queues, and read markers, built
//! from the app protocol's frames. Each app owns one engine; every call says
//! what it changed (`Report`), so an app updates only those chats and messages
//! in its own copy. Frames that carry no chat state (results, blobs, tasks,
//! people) pass through for the app to read itself.

mod events;
pub(crate) mod held;
mod log;
mod messages;
mod state;
mod written;

pub use held::{Held, STARTING};
pub use messages::{Asking, last_active, named};
pub(crate) use state::strip_nulls;
pub use state::{
    Changes, ChatChange, ChatReport, Effect, FORMAT, Features, MAX_MESSAGES, PAIRED, Pinned, ROOT,
    RequestResult, State, UNCONFIRMED, Unplaced, key, read_list,
};
pub use written::Written;

use crate::models::Delivery;
use events::outcome_of;
use log::Logged;
use serde::Deserialize;
use serde_json::Value;
use state::{has_null, id, seq_of, text};
use std::collections::HashMap;
use vendetta_app_wire as wire;

/// Where a send went, when it first did, and the device it went as.
type Went = (Vec<String>, Option<i64>, Option<String>);

/// The engine: the state held, and what changed since the last report.
#[derive(Default)]
pub struct Chat {
    pub state: State,
    pub(super) changes: Changes,
    /// Where each send taken out unconfirmed went, by client ID: one going
    /// again under its ID may still have run there.
    pub(super) unanswered: HashMap<String, Went>,
    /// The chats drawn from the message log, by topic, as last drawn (`log.rs`).
    logged: HashMap<String, Logged>,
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
                self.unlinked();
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
                self.unlinked();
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
                let outcome = text(frame, "outcome");
                self.confirm_sent(&client_id, &id, outcome.as_deref().and_then(outcome_of));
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
                let unsure = frame.get("unsure").and_then(Value::as_bool) == Some(true);
                let taken = |m: &crate::models::Message| {
                    matches!(m.delivery, Some(Delivery::Queued | Delivery::Delivered))
                };
                if unsure && self.find_send(&client_id).is_some_and(taken) {
                    // It has arrived: only what became of it is not known yet.
                    self.update_local(&client_id, |m| (m.due, m.unheard) = (false, 0));
                    return pass;
                }
                let starting = frame["reason"] == "starting";
                if starting && let Some(effects) = self.hold_for_start(&client_id) {
                    return pass.into_iter().chain(effects).collect();
                }
                self.update_local(&client_id, |m| {
                    m.stop_waiting();
                    m.fail(if unsure { UNCONFIRMED } else { &message });
                    m.unheard = 0;
                    m.refusal = refusal;
                    // The owner's to send again, as if for the first time.
                    m.first_ms = None;
                    if unsure {
                        m.went_to = vec![PAIRED.to_owned()];
                    } else {
                        // The server it went to last ran nothing.
                        m.went_to.pop();
                    }
                });
                vec![Effect::SendFailed { client_id, message }]
            }
            "reply_text" => {
                self.apply_text(frame);
                vec![]
            }
            "lost" => {
                let sends = frame.get("sends").and_then(Value::as_array);
                self.lost(sends.map_or(&[], Vec::as_slice));
                pass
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
            | "agent_jobs_result"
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
