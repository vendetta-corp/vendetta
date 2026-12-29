//! The checks and notes a Mod adds to a session, told to a headless Claude over its pipe: links
//! (`Stop`), project files (`PostToolUse`), and the owner's note and workflows
//! (`appendSystemPrompt` in `initialize`, updated on `UserPromptSubmit` when they or the role
//! change). Every worker call runs on a thread of its own so nothing blocks the keeper loop.

use super::Desk;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use vendetta_harness::{edits::key_of, native};

const STOP_HOOK: &str = "stop";
const POST_HOOK: &str = "post";
const PROMPT_HOOKS: [&str; 8] = ["u0", "u1", "u2", "u3", "u4", "u5", "u6", "u7"];
const PIECE_CHARS: usize = 9_000;
const UPDATED_LEAD: &str = "The owner's instructions for this session now, replacing any earlier ones (including those in your system prompt):\n\n";
const CLEARED_NOTICE: &str = "The owner's workflows given to this session earlier no longer apply.";
const TRUNCATED_TAIL: &str = "\n\n(Truncated — run `vendetta workflow mine` to read the rest.)";

/// The `initialize` request for a headless Claude: registers `Stop`, `PostToolUse`, and
/// `UserPromptSubmit` hooks over the pipe and, at start (`workflows` is `Some`), appends the
/// `vendetta` skill note and the workflows that apply to the session.
pub(super) fn initialize(workflows: Option<&str>) -> Value {
    let mut request = json!({
        "subtype": "initialize",
        "hooks": {
            "Stop": [{"matcher": Value::Null, "hookCallbackIds": [STOP_HOOK], "timeout": 10}],
            "PostToolUse": [{"matcher": "Write|Edit|MultiEdit", "hookCallbackIds": [POST_HOOK], "timeout": 10}],
            "UserPromptSubmit": [{"matcher": Value::Null, "hookCallbackIds": PROMPT_HOOKS, "timeout": 10}],
        },
    });
    if let Some(workflows) = workflows {
        request["appendSystemPrompt"] = json!(native::system_prompt(workflows));
    }
    request
}

enum Done {
    Reply { request_id: String, reply: Value },
    Workflows { batch: u64, text: Option<String> },
}

struct PromptBatch {
    id: u64,
    prompt_id: Option<String>,
    /// `None` while the worker thread is still running; `Some(pieces)` once answered.
    pieces: Option<Vec<String>>,
    /// `(request_id, slot_index)` waiting for the worker thread to finish.
    waiting: Vec<(String, usize)>,
    /// Slots already seen in this batch, so a new `u0` starts the next prompt's batch.
    seen: HashSet<usize>,
}

pub(super) struct Hooks {
    /// The turn or prompt whose final reply was already checked for broken links.
    checked_turn: Option<String>,
    /// SHA-256 hex of the workflows text Claude currently has; empty string when none.
    workflows_hash: String,
    /// Whether the current workflows text came via `UserPromptSubmit` (not `appendSystemPrompt`).
    workflows_via_prompt: bool,
    /// After compaction, a prompt-delivered workflow text must be given again on the next prompt.
    reapply: bool,
    /// In-flight hook request ids (`Stop`, `PostToolUse`, or `UserPromptSubmit`).
    in_flight: HashSet<String>,
    /// Current `UserPromptSubmit` batch across `u0`..`u7`.
    batch: Option<PromptBatch>,
    next_batch: u64,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake_rx: Option<UnixStream>,
    wake_tx: Option<UnixStream>,
    check_links: fn(&str) -> Vec<(String, String)>,
    check_project: fn(&str) -> Option<String>,
    fetch_workflows: fn(&str) -> Option<String>,
}

fn default_workflows(key: &str) -> Option<String> {
    native::agent_instructions(Some(key))
}

fn workflow_hash(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        key_of(trimmed)
    }
}

fn wake_pair() -> (Option<UnixStream>, Option<UnixStream>) {
    match UnixStream::pair() {
        Ok((rx, tx)) => {
            let _ = rx.set_nonblocking(true);
            let _ = tx.set_nonblocking(true);
            (Some(rx), Some(tx))
        }
        Err(_) => (None, None),
    }
}

fn signal(wake: &Option<UnixStream>) {
    if let Some(mut tx) = wake.as_ref().and_then(|stream| stream.try_clone().ok()) {
        let _ = tx.write_all(&[1]);
    }
}

impl Default for Hooks {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Hooks {
    pub(super) fn new(initial_workflows: Option<&str>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (wake_rx, wake_tx) = wake_pair();
        Self {
            checked_turn: None,
            workflows_hash: initial_workflows.map(workflow_hash).unwrap_or_default(),
            workflows_via_prompt: false,
            reapply: false,
            in_flight: HashSet::new(),
            batch: None,
            next_batch: 0,
            tx,
            rx,
            wake_rx,
            wake_tx,
            check_links: native::broken_links,
            check_project: native::project_file_error,
            fetch_workflows: default_workflows,
        }
    }

    #[cfg(test)]
    pub(super) fn with_checks(
        initial_workflows: Option<&str>,
        check_links: fn(&str) -> Vec<(String, String)>,
        check_project: fn(&str) -> Option<String>,
        fetch_workflows: fn(&str) -> Option<String>,
    ) -> Self {
        Self {
            check_links,
            check_project,
            fetch_workflows,
            ..Self::new(initial_workflows)
        }
    }

    /// Readable fd signalled whenever a background check finishes, for `Pipes::wait`.
    pub(super) fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// Whether no background check is in flight (safe to hand over to a new build).
    pub(super) fn rests(&self) -> bool {
        self.in_flight.is_empty()
    }

    /// For the next keeper ([`super`]): only ids, hashes, and flags — never any words.
    pub(super) fn noted(&self) -> Value {
        json!({
            "checked_turn": self.checked_turn,
            "workflows_hash": self.workflows_hash,
            "workflows_via_prompt": self.workflows_via_prompt,
            "reapply": self.reapply,
        })
    }

    pub(super) fn restore(&mut self, _desk: &mut Desk, noted: &Value) {
        self.checked_turn = noted["checked_turn"].as_str().map(str::to_owned);
        self.workflows_hash = noted["workflows_hash"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.workflows_via_prompt = noted["workflows_via_prompt"] == true;
        self.reapply = noted["reapply"] == true;
    }

    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, _desk: &mut Desk, line: &Value) {
        if line["type"] == "control_cancel_request"
            && let Some(id) = line["request_id"].as_str()
        {
            self.in_flight.remove(id);
            if let Some(batch) = &mut self.batch {
                batch.waiting.retain(|(req, _)| req != id);
            }
        }
        if line["type"] == "system"
            && line["subtype"] == "compact_boundary"
            && self.workflows_via_prompt
            && !self.workflows_hash.is_empty()
        {
            self.reapply = true;
        }
    }

    /// Drains any completed background hook checks and queues their replies on `desk`.
    pub(super) fn drain(&mut self, desk: &mut Desk) -> bool {
        if let Some(rx) = &mut self.wake_rx {
            let mut buf = [0u8; 64];
            while rx.read(&mut buf).is_ok_and(|n| n > 0) {}
        }
        let mut changed = false;
        while let Ok(done) = self.rx.try_recv() {
            match done {
                Done::Reply { request_id, reply } => {
                    if self.in_flight.remove(&request_id) {
                        desk.reply(&request_id, reply);
                        changed = true;
                    }
                }
                Done::Workflows { batch, text } => {
                    if self.finish_workflows(desk, batch, text) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Handles a `hook_callback` request from Claude. Immediate no-ops reply at once; worker calls
    /// run off-thread and reply via [`Self::drain`].
    pub(super) fn callback(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
        let input = &request["input"];
        let callback_id = request["callback_id"].as_str().unwrap_or_default();
        if callback_id == STOP_HOOK {
            self.stop(desk, request_id, input);
        } else if callback_id == POST_HOOK {
            self.post_tool_use(desk, request_id, input);
        } else if let Some(slot) = PROMPT_HOOKS.iter().position(|id| *id == callback_id) {
            self.user_prompt(desk, request_id, slot, input);
        } else {
            desk.reply(request_id, json!({}));
        }
    }

    fn stop(&mut self, desk: &mut Desk, request_id: &str, input: &Value) {
        if input["agent_id"].is_string() || input["stop_hook_active"] == true {
            return desk.reply(request_id, json!({}));
        }
        let turn = input["prompt_id"]
            .as_str()
            .or(desk.snapshot().turn.as_deref())
            .map(str::to_owned);
        if turn.is_some() && self.checked_turn == turn {
            return desk.reply(request_id, json!({}));
        }
        self.checked_turn = turn;
        let reply = input["last_assistant_message"].as_str().unwrap_or_default();
        if !reply.to_ascii_lowercase().contains("vendetta://") {
            return desk.reply(request_id, json!({}));
        }
        let reply_text = reply.to_owned();
        let req_id = request_id.to_owned();
        self.in_flight.insert(req_id.clone());
        let check = self.check_links;
        let tx = self.tx.clone();
        let wake = self.wake_tx.as_ref().and_then(|s| s.try_clone().ok());
        std::thread::spawn(move || {
            let unresolved = check(&reply_text);
            let answer = if unresolved.is_empty() {
                json!({})
            } else {
                json!({
                    "decision": "block",
                    "reason": native::links_notice(&unresolved),
                })
            };
            let _ = tx.send(Done::Reply {
                request_id: req_id,
                reply: answer,
            });
            signal(&wake);
        });
    }

    fn post_tool_use(&mut self, desk: &mut Desk, request_id: &str, input: &Value) {
        let Some(path) = written_project_file(input) else {
            return desk.reply(request_id, json!({}));
        };
        let path = path.to_owned();
        let req_id = request_id.to_owned();
        self.in_flight.insert(req_id.clone());
        let check = self.check_project;
        let tx = self.tx.clone();
        let wake = self.wake_tx.as_ref().and_then(|s| s.try_clone().ok());
        std::thread::spawn(move || {
            let answer = match check(&path) {
                Some(error) => json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PostToolUse",
                        "additionalContext": native::project_file_notice(&path, &error),
                    }
                }),
                None => json!({}),
            };
            let _ = tx.send(Done::Reply {
                request_id: req_id,
                reply: answer,
            });
            signal(&wake);
        });
    }

    fn user_prompt(&mut self, desk: &mut Desk, request_id: &str, slot: usize, input: &Value) {
        let prompt_id = input["prompt_id"].as_str().map(str::to_owned);
        let starts_new = match &self.batch {
            None => true,
            Some(batch) => {
                (prompt_id.is_some() && batch.prompt_id != prompt_id) || batch.seen.contains(&slot)
            }
        };
        if starts_new {
            if let Some(old) = self.batch.take() {
                for (req_id, _) in old.waiting {
                    self.in_flight.remove(&req_id);
                }
            }
            self.next_batch += 1;
            let batch_id = self.next_batch;
            self.batch = Some(PromptBatch {
                id: batch_id,
                prompt_id,
                pieces: None,
                waiting: Vec::new(),
                seen: HashSet::new(),
            });
            let id = &desk.host.identity;
            let key = vendetta_protocol::process_key(
                vendetta_protocol_rt::process::boot_id(),
                &id.provider,
                id.pid,
                &id.process_start,
            );
            let fetch = self.fetch_workflows;
            let tx = self.tx.clone();
            let wake = self.wake_tx.as_ref().and_then(|s| s.try_clone().ok());
            std::thread::spawn(move || {
                let text = fetch(&key);
                let _ = tx.send(Done::Workflows {
                    batch: batch_id,
                    text,
                });
                signal(&wake);
            });
        }
        let batch = self.batch.as_mut().expect("batch initialized above");
        batch.seen.insert(slot);
        if let Some(pieces) = &batch.pieces {
            desk.reply(request_id, prompt_piece_reply(pieces.get(slot)));
        } else {
            self.in_flight.insert(request_id.to_owned());
            batch.waiting.push((request_id.to_owned(), slot));
        }
    }

    fn finish_workflows(&mut self, desk: &mut Desk, batch_id: u64, text: Option<String>) -> bool {
        let Some(batch) = self.batch.as_mut().filter(|b| b.id == batch_id) else {
            return false;
        };
        // Its prompt was taken back before the worker answered: the next one asks again.
        if batch.waiting.is_empty() {
            self.batch = None;
            return false;
        }
        let pieces = match text {
            None => Vec::new(),
            Some(text) => {
                let trimmed = text.trim();
                let hash = workflow_hash(trimmed);
                if hash == self.workflows_hash && !self.reapply {
                    Vec::new()
                } else if trimmed.is_empty() {
                    let had = !self.workflows_hash.is_empty();
                    self.workflows_hash.clear();
                    self.workflows_via_prompt = false;
                    self.reapply = false;
                    if had {
                        vec![CLEARED_NOTICE.to_owned()]
                    } else {
                        Vec::new()
                    }
                } else {
                    self.workflows_hash = hash;
                    self.workflows_via_prompt = true;
                    self.reapply = false;
                    split_pieces(trimmed)
                }
            }
        };
        let waiting = std::mem::take(&mut batch.waiting);
        batch.pieces = Some(pieces);
        let pieces = batch.pieces.as_ref().unwrap();
        let mut changed = false;
        for (req_id, slot) in waiting {
            if self.in_flight.remove(&req_id) {
                desk.reply(&req_id, prompt_piece_reply(pieces.get(slot)));
                changed = true;
            }
        }
        changed
    }
}

fn prompt_piece_reply(piece: Option<&String>) -> Value {
    match piece {
        Some(text) if !text.is_empty() => json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": text,
            }
        }),
        _ => json!({}),
    }
}

/// Splits updated workflow text into at most 8 pieces of at most [`PIECE_CHARS`] characters,
/// cutting at line ends where possible, with the first led by [`UPDATED_LEAD`] and an
/// overflow tail on the 8th piece.
pub(super) fn split_pieces(text: &str) -> Vec<String> {
    let full = format!("{UPDATED_LEAD}{text}");
    let max_pieces = PROMPT_HOOKS.len();
    let mut pieces = Vec::new();
    let mut rest = full.as_str();
    while !rest.is_empty() && pieces.len() < max_pieces {
        let count = rest.chars().count();
        if count <= PIECE_CHARS {
            pieces.push(rest.to_owned());
            break;
        }
        let is_last = pieces.len() + 1 == max_pieces;
        let limit = if is_last {
            PIECE_CHARS - TRUNCATED_TAIL.chars().count()
        } else {
            PIECE_CHARS
        };
        let cut = cut_at(rest, limit);
        let mut chunk = rest[..cut].to_owned();
        rest = &rest[cut..];
        if is_last && !rest.is_empty() {
            chunk.push_str(TRUNCATED_TAIL);
            rest = "";
        }
        pieces.push(chunk);
    }
    pieces
}

/// Byte offset in `text` at most `max_chars` characters in, preferring the last newline.
fn cut_at(text: &str, max_chars: usize) -> usize {
    let end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(idx, _)| idx);
    let prefix = &text[..end];
    match prefix.rfind('\n') {
        Some(nl) if nl > 0 => nl + 1,
        _ => end,
    }
}

/// The `vendetta.toml` a Write or Edit call just wrote, by its absolute path.
fn written_project_file(input: &Value) -> Option<&str> {
    let tool = input["tool_name"].as_str()?;
    if !matches!(tool, "Write" | "Edit" | "MultiEdit") {
        return None;
    }
    let path = input["tool_input"]["file_path"].as_str()?;
    if !path.starts_with('/') {
        return None;
    }
    (Path::new(path).file_name().and_then(|name| name.to_str()) == Some("vendetta.toml"))
        .then_some(path)
}
