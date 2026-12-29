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
            "user" if line["isSynthetic"] == true && line["hook_feedback"]["event"] == "Stop" => {
                let text = user_text(&line["message"]["content"]);
                if vendetta_harness::native::sends_back(&text) {
                    self.sent_back(desk);
                }
            }
            "result" => {
                self.compacting = false;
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
            "content_block_stop" => {
                let Some(message) = line["api_message_id"].as_str() else {
                    return;
                };
                let Some(index) = event["index"].as_u64() else {
                    return;
                };
                self.open.retain(|block| {
                    !(block.message == message && block.index == index && !block.written)
                });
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
        let blocks = line["message"]["content"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let texts: Vec<&str> = blocks
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .filter(|text| !text.is_empty())
            .collect();
        if texts.is_empty() {
            return;
        }
        let has_words = texts.iter().any(|text| !text.trim().is_empty());
        let thinking = blocks
            .iter()
            .filter(|block| block["type"] == "thinking")
            .filter_map(|block| block["thinking"].as_str())
            .filter(|text| !text.trim().is_empty())
            .count();
        let source = has_words.then(|| row_source(uuid, thinking));
        for _ in 0..texts.len() {
            let Some(at) = self
                .open
                .iter()
                .position(|block| block.message == message && block.written)
            else {
                break;
            };
            let block = self.open.remove(at);
            if let Some(source) = &source {
                desk.host.reads.stored(block.number, source);
                self.stored.push(block.number);
            } else {
                desk.host.reads.take_back(block.number);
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

/// Plain text from a Claude user message's `content` (either a string or text blocks).
fn user_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::super::host::Host;
    use super::super::super::wire::Identity;
    use super::super::Desk;
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    const SESSION: &str = "f1bc30ff-acfd-4994-8c05-43957680a635";

    fn desk() -> (Desk, tempfile::TempDir) {
        let folder = tempfile::tempdir().unwrap();
        let identity = Identity {
            provider: "claude".into(),
            pid: 999_999_999,
            process_start: "1".into(),
            session_id: SESSION.into(),
        };
        let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
        host.headless = true;
        host.snapshot.get_or_insert_default().live = true;
        (
            Desk {
                host,
                out: Vec::new(),
                running: true,
            },
            folder,
        )
    }

    fn read_live(desk: &mut Desk, after: Option<&str>, wait_ms: u64) -> BufReader<UnixStream> {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut asked = json!({
            "v": 1,
            "identity": desk.host.identity,
            "op": "live",
            "wait_ms": wait_ms,
        });
        if let Some(after) = after {
            asked["after"] = json!(after);
        }
        (&ours).write_all(format!("{asked}\n").as_bytes()).unwrap();
        desk.host.external(theirs).unwrap();
        BufReader::new(ours)
    }

    fn told(mut reader: BufReader<UnixStream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn event(msg: &str, inner: Value) -> Value {
        json!({
            "type": "stream_event",
            "event": inner,
            "session_id": SESSION,
            "parent_tool_use_id": null,
            "api_message_id": msg,
        })
    }

    #[test]
    fn empty_text_block_dropped_on_stop_does_not_steal_next_blocks_row() {
        let (mut desk, _folder) = desk();
        let mut live = Live::default();
        let first = read_live(&mut desk, None, 10_000);

        live.heard(&mut desk, &event("msg_1", json!({"type": "message_start"})));
        live.heard(
            &mut desk,
            &event(
                "msg_1",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event("msg_1", json!({"type": "content_block_stop", "index": 0})),
        );
        assert!(live.open.is_empty());

        live.heard(
            &mut desk,
            &event(
                "msg_1",
                json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_1",
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Hello"}}),
            ),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(first);
        let block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
        assert_eq!(answer["blocks"][0]["text"], "Hello");

        let cursor = answer["cursor"].as_str().unwrap().to_owned();
        let next = read_live(&mut desk, Some(&cursor), 10_000);
        live.heard(
            &mut desk,
            &json!({
                "type": "assistant",
                "parent_tool_use_id": null,
                "session_id": SESSION,
                "uuid": "uuid-hello",
                "message": {
                    "id": "msg_1",
                    "role": "assistant",
                    "content": [
                        {"type": "text", "text": ""},
                        {"type": "text", "text": "Hello"},
                    ],
                },
            }),
        );
        live.heard(
            &mut desk,
            &json!({"type": "result", "subtype": "success", "session_id": SESSION}),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(next);
        assert_eq!(answer["blocks"].as_array().unwrap().len(), 1, "{answer}");
        assert_eq!(answer["blocks"][0]["block"], block);
        assert_eq!(answer["blocks"][0]["source"], "uuid-hello/0");
        assert!(answer["blocks"][0]["gone"].is_null());
    }

    #[test]
    fn assistant_with_thinking_and_several_texts_shares_one_log_row_source() {
        use vendetta_harness::wire::{LogRead, LogSaid, SessionRef, row_source};

        let (mut desk, folder) = desk();
        let mut live = Live::default();
        let first = read_live(&mut desk, None, 10_000);

        live.heard(
            &mut desk,
            &event("msg_think", json!({"type": "message_start"})),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_think",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_think",
                json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_think",
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "First"}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_think",
                json!({"type": "content_block_start", "index": 2, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_think",
                json!({"type": "content_block_delta", "index": 2, "delta": {"type": "text_delta", "text": "Second"}}),
            ),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(first);
        let cursor = answer["cursor"].as_str().unwrap().to_owned();
        let next = read_live(&mut desk, Some(&cursor), 10_000);

        let assistant = json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "session_id": SESSION,
            "uuid": "uuid-think",
            "timestamp": "2026-12-29T01:37:25.858Z",
            "message": {
                "id": "msg_think",
                "role": "assistant",
                "stop_reason": "end_turn",
                "content": [
                    {"type": "thinking", "thinking": "hmm"},
                    {"type": "thinking", "thinking": "   "},
                    {"type": "text", "text": "First"},
                    {"type": "text", "text": "Second"},
                ],
            },
        });
        live.heard(&mut desk, &assistant);
        desk.host.serve_reads(Instant::now());
        let answer = told(next);
        let blocks = answer["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 2, "{answer}");
        assert_eq!(blocks[0]["source"], "uuid-think/1");
        assert_eq!(blocks[1]["source"], "uuid-think/1");

        // Verify the message log gives this assistant line the exact same `row_source`.
        let transcript = folder.path().join(format!("{SESSION}.jsonl"));
        let user_row = json!({
            "type": "user",
            "isSidechain": false,
            "message": {"role": "user", "content": "hi"},
            "sessionId": SESSION,
            "uuid": "2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116",
            "timestamp": "2026-12-29T01:37:25.846Z",
            "cwd": folder.path(),
        });
        let mut stored_row = assistant;
        stored_row["isSidechain"] = json!(false);
        stored_row["sessionId"] = json!(SESSION);
        stored_row["cwd"] = json!(folder.path());
        std::fs::write(&transcript, format!("{user_row}\n{stored_row}\n")).unwrap();
        let part = vendetta_harness::Harness::log_part(
            &vendetta_harness::served::Served::new(&vendetta_harness_claude::Claude),
            &LogRead {
                session: SessionRef {
                    session_id: SESSION.into(),
                    hint: Some(transcript),
                },
                offset: 0,
                mark: 0,
            },
        )
        .unwrap()
        .unwrap();
        let log_source = part
            .records
            .iter()
            .find_map(|record| match &record.said {
                LogSaid::Reply { .. } => Some(row_source(&record.source, record.part)),
                _ => None,
            })
            .expect("reply row in message log");
        assert_eq!(log_source, "uuid-think/1");
    }

    #[test]
    fn whitespace_only_assistant_text_is_taken_back() {
        let (mut desk, _folder) = desk();
        let mut live = Live::default();
        let first = read_live(&mut desk, None, 10_000);

        live.heard(
            &mut desk,
            &event("msg_ws", json!({"type": "message_start"})),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_ws",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_ws",
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": " \n\t "}}),
            ),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(first);
        let block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
        let cursor = answer["cursor"].as_str().unwrap().to_owned();

        let next = read_live(&mut desk, Some(&cursor), 10_000);
        live.heard(
            &mut desk,
            &json!({
                "type": "assistant",
                "parent_tool_use_id": null,
                "session_id": SESSION,
                "uuid": "uuid-ws",
                "message": {
                    "id": "msg_ws",
                    "role": "assistant",
                    "content": [{"type": "text", "text": " \n\t "}],
                },
            }),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(next);
        assert_eq!(answer["blocks"][0]["block"], block);
        assert_eq!(answer["blocks"][0]["gone"], true);
        assert!(answer["blocks"][0]["source"].is_null());
    }

    #[test]
    fn result_clears_compacting() {
        let (mut desk, _folder) = desk();
        let mut live = Live::default();
        let first = read_live(&mut desk, None, 10_000);

        live.heard(
            &mut desk,
            &json!({"type": "system", "subtype": "status", "status": "compacting", "session_id": SESSION}),
        );
        live.heard(
            &mut desk,
            &json!({"type": "result", "subtype": "success", "session_id": SESSION}),
        );
        live.heard(
            &mut desk,
            &event("msg_after", json!({"type": "message_start"})),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_after",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
        );
        live.heard(
            &mut desk,
            &event(
                "msg_after",
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "After"}}),
            ),
        );
        desk.host.serve_reads(Instant::now());
        let answer = told(first);
        assert_eq!(answer["blocks"][0]["text"], "After");
    }

    #[test]
    fn synthetic_stop_hook_feedback_takes_back_live_blocks_for_links_and_commit() {
        for notice in [
            vendetta_harness::native::LINKS_NOTICE,
            vendetta_harness::native::COMMIT_NOTICE,
        ] {
            let (mut desk, _folder) = desk();
            let mut live = Live::default();
            let first = read_live(&mut desk, None, 10_000);
            live.heard(&mut desk, &event("m1", json!({"type": "message_start"})));
            live.heard(
                &mut desk,
                &event(
                    "m1",
                    json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
                ),
            );
            live.heard(
                &mut desk,
                &event(
                    "m1",
                    json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Draft"}}),
                ),
            );
            desk.host.serve_reads(Instant::now());
            let answer = told(first);
            let block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
            let cursor = answer["cursor"].as_str().unwrap().to_owned();

            let stored_read = read_live(&mut desk, Some(&cursor), 10_000);
            live.heard(
                &mut desk,
                &json!({
                    "type": "assistant",
                    "parent_tool_use_id": null,
                    "session_id": SESSION,
                    "uuid": "uuid-draft",
                    "message": {"id": "m1", "role": "assistant", "content": [{"type": "text", "text": "Draft"}]},
                }),
            );
            desk.host.serve_reads(Instant::now());
            let answer = told(stored_read);
            assert_eq!(answer["blocks"][0]["source"], "uuid-draft/0");
            let cursor = answer["cursor"].as_str().unwrap().to_owned();

            let next = read_live(&mut desk, Some(&cursor), 10_000);
            live.heard(
                &mut desk,
                &json!({
                    "type": "user",
                    "isSynthetic": true,
                    "hook_feedback": {"event": "Stop"},
                    "message": {
                        "role": "user",
                        "content": [{"type": "text", "text": format!("Stop hook feedback:\n[hook]: {notice} details")}]
                    }
                }),
            );
            desk.host.serve_reads(Instant::now());
            let answer = told(next);
            assert_eq!(answer["blocks"][0]["block"], block);
            assert_eq!(answer["blocks"][0]["gone"], true);
        }
    }
}
