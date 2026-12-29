//! What a headless Claude is writing right now, for `read_agent_live`, in memory alone.
//!
//! Pieces of the main conversation's text go into [`super::Desk`]'s shared [`super::super::reads::Reads`]
//! only while someone reads along. Each block is identified by `(api_message_id, index)` and
//! mapped to a rising number in `Reads`; its finished `assistant` line carries the transcript
//! row's `uuid`, ending it as `row_source(uuid, part)`. Nothing of the text is ever persisted.

use super::Desk;
use serde_json::Value;
use vendetta_harness::wire::row_source;

struct Open {
    /// The API message id (`api_message_id`) and content block index (`index`).
    message: String,
    index: u64,
    /// Rising block number in `vendetta_harness::live::Live`.
    number: u64,
    /// Whether any text of this block has been written to `Reads` yet.
    written: bool,
}

#[derive(Default)]
pub(super) struct Live {
    /// Rising block numbers for `Reads`.
    next: u64,
    /// Open text blocks of the main conversation, not yet stored as transcript rows.
    open: Vec<Open>,
    /// Block numbers of the newest response that became rows (taken back if a Stop hook sends
    /// the reply back).
    stored: Vec<u64>,
    /// Inside `/compact`: nothing streamed is a reply.
    compacting: bool,
}

impl Live {
    /// For the next keeper ([`super`]): nothing of the text is ever noted.
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) {
        if let Some(session) = line["session_id"].as_str().filter(|s| !s.is_empty())
            && session != desk.host.identity.session_id
        {
            self.clear(desk);
            return;
        }
        match line["type"].as_str().unwrap_or_default() {
            "stream_event" => self.stream_event(desk, line),
            "assistant" => self.assistant(desk, line),
            "result" => {
                self.take_back_open(desk);
                self.stored.clear();
            }
            "system" => match line["subtype"].as_str().unwrap_or_default() {
                "session_state_changed" if line["state"] == "idle" => {
                    self.compacting = false;
                    self.take_back_open(desk);
                    self.stored.clear();
                }
                "api_retry" => self.take_back_open(desk),
                "status" => {
                    let compacting = line["status"] == "compacting";
                    if compacting {
                        self.take_back_open(desk);
                    }
                    self.compacting = compacting;
                }
                "compact_boundary" => {
                    self.compacting = false;
                    self.take_back_open(desk);
                    self.stored.clear();
                }
                _ => {}
            },
            "user"
                if line["parent_tool_use_id"].is_null()
                    && line["isMeta"] == true
                    && line["message"]["content"].as_str().is_some_and(|text| {
                        text.starts_with("Stop hook feedback:")
                            && vendetta_harness::native::sends_back(text)
                    }) =>
            {
                self.sent_back(desk);
            }
            _ => {}
        }
    }

    /// The newest response goes back to the model (e.g. a Stop hook blocked it): its rows are no
    /// reply.
    pub(super) fn sent_back(&mut self, desk: &mut Desk) {
        self.take_back_open(desk);
        for number in self.stored.drain(..) {
            desk.host.reads.take_back(number);
        }
    }

    fn stream_event(&mut self, desk: &mut Desk, line: &Value) {
        if !line["parent_tool_use_id"].is_null() || self.compacting {
            return;
        }
        if !desk.host.reads.reading() {
            self.open.clear();
            self.stored.clear();
            return;
        }
        let event = &line["event"];
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                // A new request before an earlier one's blocks became rows: its unstored text goes.
                self.take_back_open(desk);
                self.stored.clear();
            }
            "content_block_start" => {
                if event["content_block"]["type"] != "text" {
                    return;
                }
                let Some(message) = line["api_message_id"].as_str() else {
                    return;
                };
                let Some(index) = event["index"].as_u64() else {
                    return;
                };
                if self
                    .open
                    .iter()
                    .any(|block| block.message == message && block.index == index)
                {
                    return;
                }
                self.next += 1;
                let number = self.next;
                let initial = event["content_block"]["text"].as_str().unwrap_or_default();
                let written = !initial.is_empty();
                if written {
                    desk.host.reads.write(number, initial, true);
                }
                self.open.push(Open {
                    message: message.to_owned(),
                    index,
                    number,
                    written,
                });
            }
            "content_block_delta" => {
                if event["delta"]["type"] != "text_delta" {
                    return;
                }
                let Some(text) = event["delta"]["text"].as_str().filter(|t| !t.is_empty()) else {
                    return;
                };
                let Some(message) = line["api_message_id"].as_str() else {
                    return;
                };
                let Some(index) = event["index"].as_u64() else {
                    return;
                };
                let Some(block) = self
                    .open
                    .iter_mut()
                    .find(|block| block.message == message && block.index == index)
                else {
                    return;
                };
                desk.host.reads.write(block.number, text, !block.written);
                block.written = true;
            }
            _ => {}
        }
    }

    fn assistant(&mut self, desk: &mut Desk, line: &Value) {
        if !line["parent_tool_use_id"].is_null() || self.open.is_empty() {
            return;
        }
        let Some(uuid) = line["uuid"].as_str().filter(|u| !u.is_empty()) else {
            return;
        };
        let Some(message) = line["message"]["id"].as_str() else {
            return;
        };
        let text_blocks = line["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .count();
        for part in 0..text_blocks {
            let Some(at) = self.open.iter().position(|block| block.message == message) else {
                break;
            };
            let block = self.open.remove(at);
            if block.written {
                desk.host
                    .reads
                    .stored(block.number, &row_source(uuid, part));
                self.stored.push(block.number);
            }
        }
    }

    fn take_back_open(&mut self, desk: &mut Desk) {
        for block in self.open.drain(..) {
            if block.written {
                desk.host.reads.take_back(block.number);
            }
        }
    }

    fn clear(&mut self, desk: &mut Desk) {
        self.open.clear();
        self.stored.clear();
        self.compacting = false;
        desk.host.reads.clear();
    }
}
