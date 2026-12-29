//! The reply an agent writes, as the server tells it while this device shows the chat (`reply_text`:
//! docs/app-protocol.md, "A reply as it is written"). It is no message: nothing saves, counts, says
//! or searches it. `live_log::compose` draws it, and says what of it is over.

use super::Chat;
use serde::Deserialize;
use serde_json::{Value, json};
use vendetta_app_wire as wire;

/// A block of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub block: String,
    pub text: String,
    /// It is whole, and this row.
    pub source: Option<String>,
    /// UTF-8 bytes of `text` that arrived on a `reset` frame (opening mid-reply):
    /// shown at once, never typed out.
    pub settled: usize,
}

impl Chat {
    /// What to send as this device begins to show the chat `topic`, or none any more; also after each
    /// new connection. Nothing to a server that tells no text.
    pub fn live_text_frame(&self, topic: Option<&str>) -> Option<Value> {
        let mut frame = json!({"type": "live_text"});
        if let Some(topic) = topic {
            frame["topic"] = topic.into();
        }
        self.state.features.live_text.then_some(frame)
    }

    /// The link is gone: what was being written is not followed any more.
    pub fn unlinked(&mut self) {
        for (topic, _) in std::mem::take(&mut self.state.written) {
            self.changes.chat(&topic);
        }
    }

    /// The chat is another conversation, or gone.
    pub(super) fn forget_written(&mut self, topic: &str) {
        if self.state.written.remove(topic).is_some() {
            self.changes.chat(topic);
        }
    }

    pub(super) fn apply_text(&mut self, frame: &Value) {
        let Ok(told) = wire::ReplyText::deserialize(frame) else {
            return;
        };
        if !self.state.topics.contains_key(&told.topic) {
            return;
        }
        let written = self.state.written.entry(told.topic.clone()).or_default();
        let before = written.clone();
        if told.reset {
            written.retain(|block| block.source.is_some());
        }
        for new in told.blocks {
            let held = written.iter().position(|block| block.block == new.block);
            if new.gone {
                written.retain(|block| block.block != new.block);
                continue;
            }
            let is_new = held.is_none();
            let at = match held {
                Some(at) => at,
                None if new.at > 0 => continue,
                None => {
                    written.push(Written {
                        block: new.block,
                        ..Written::default()
                    });
                    written.len() - 1
                }
            };
            let block = &mut written[at];
            block.source = new.source.or(block.source.take());
            // Past what is held there is a gap: the rest of it comes with its row.
            if !block.text.is_char_boundary(new.at as usize) {
                continue;
            }
            block.text.truncate(new.at as usize);
            block.text.push_str(&new.text);
            if told.reset && is_new {
                block.settled = block.text.len();
            } else {
                block.settled = block.settled.min(new.at as usize);
            }
        }
        let is_changed = *written != before;
        if written.is_empty() {
            self.state.written.remove(&told.topic);
        }
        if is_changed {
            self.changes.chat(&told.topic);
        }
    }
}
