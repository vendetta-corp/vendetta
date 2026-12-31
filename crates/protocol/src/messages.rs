//! Wire types and bounds for transcript messages, images, and progress.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_CURSOR_BYTES: usize = 8 * 1024;
pub const MAX_MESSAGE_ID_BYTES: usize = 256;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct MessageImage {
    pub mime_type: String,
    pub data: String,
}

impl std::fmt::Debug for MessageImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessageImage")
            .field("mime_type", &self.mime_type)
            .field("encoded_bytes", &self.data.len())
            .finish()
    }
}

/// Durable identity only: never contains assistant text or image data.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinalReference {
    pub provider: String,
    pub session_id: String,
    pub conversation: String,
    pub path: PathBuf,
    pub record_id: String,
    pub digest: String,
    pub offset: u64,
    pub device: u64,
    pub inode: u64,
    /// The project sandbox whose transcript `path` is: the host reads it only
    /// through that sandbox, never opening `path` itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// The person who shares the conversation: the reply is read through
    /// their worker, and nothing here opens `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    /// The worker, by id, whose transcript `path` is, as the coordinator
    /// marks another worker's reply: read through the coordinator, and
    /// nothing here opens `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

impl FinalReference {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            crate::ProviderId::new(&self.provider).is_ok(),
            "Unsupported final provider"
        );
        ensure!(
            !self.session_id.is_empty()
                && self.session_id.len() <= MAX_CURSOR_BYTES
                && !self.conversation.is_empty()
                && self.conversation.len() <= MAX_CURSOR_BYTES
                && !self.record_id.is_empty()
                && self.record_id.len() <= MAX_MESSAGE_ID_BYTES
                && self.path.is_absolute()
                && self.path.as_os_str().len() <= MAX_CURSOR_BYTES
                && self.digest.len() == 64
                && self.digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                && self
                    .sandbox
                    .as_deref()
                    .is_none_or(crate::valid_sandbox_name)
                && self.peer.as_deref().is_none_or(crate::valid_person_name)
                && self
                    .worker
                    .as_deref()
                    .is_none_or(crate::rpc::coordinator::valid_worker_id),
            "Invalid final reference"
        );
        Ok(())
    }
}

pub const MAX_PROGRESS_TEXT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ProgressContent {
    /// The agent's commentary between tool calls.
    pub commentary: bool,
    /// The reasoning the provider records, which may hold sensitive context.
    pub reasoning: bool,
    /// One line per tool call, as a terminal agent shows it: the tool and a short
    /// summary of its input. Tool output never appears. Off by default.
    pub tool_calls: bool,
    /// Show each of the agent's responses as a message of its own, as the
    /// provider's own interface does.
    ///
    /// Each separate assistant response begins with U+2029 so a client can
    /// show them as separate messages. Reasoning then is a response of its
    /// own, unquoted: U+2029 and [`THINKING`] before its text, U+2029 after it.
    pub separate_responses: bool,
    /// The code changes tool calls make, as bounded diffs (`LiveEdit`), with
    /// their status once a call is answered, and each edit tool line ending
    /// in a [`vendetta_app_wire::EDIT_MARK`] key. Needs `tool_calls`. Held in
    /// memory only; off by default. Not a setting: the app asks for it.
    #[schemars(skip)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edits: bool,
}

/// Marks a response of separated progress text as the agent's thinking. A
/// Unicode noncharacter, removed from all agent text, so it never collides.
pub const THINKING: char = '\u{FDD0}';
/// Stands around what names a response's record, before its words: `MS:SOURCE`. A Unicode
/// noncharacter, removed from all agent text. In memory only: a reader gets [`Piece`]s.
pub const SOURCE_MARK: char = '\u{FDD2}';
/// Bytes of a [`Piece::source`] at most.
pub const MAX_SOURCE_BYTES: usize = 256;

pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// What the message log calls the row of a message its sender names `request`, from before it is
/// given to its agent.
pub fn given_source(request: &str) -> String {
    let high = hash_bytes(request.as_bytes());
    let low = hash_bytes(format!("message {request}").as_bytes()) >> 8;
    format!("{high:016x}{low:014x}00")
}

/// Which record of its transcript a response of separated progress text is from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Piece {
    /// Where its words begin in the text, in bytes.
    pub at: usize,
    /// What the message log calls the row the record becomes; empty where only the time is known.
    pub source: String,
    /// The record's own time; 0 where it has none.
    #[serde(default)]
    pub ts_ms: i64,
}

impl Piece {
    fn valid(&self) -> bool {
        (!self.source.is_empty() || self.ts_ms > 0)
            && self.source.len() <= MAX_SOURCE_BYTES
            && !self.source.contains(|c: char| {
                c.is_control() || matches!(c, '\u{2029}' | '\u{FDD0}'..='\u{FDEF}')
            })
    }

    /// The marks that name it, before its words; none where it says nothing, or no source.
    pub fn mark(&self) -> String {
        match self.valid() {
            true => format!("{SOURCE_MARK}{}:{}{SOURCE_MARK}", self.ts_ms, self.source),
            false => String::new(),
        }
    }
}

/// Whether a response of progress text is thinking, the record it is from, and its words.
pub fn response_of(text: &str) -> (bool, Option<Piece>, &str) {
    let (thinking, rest) = match text.strip_prefix(THINKING) {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let named = rest
        .strip_prefix(SOURCE_MARK)
        .and_then(|named| named.split_once(SOURCE_MARK));
    let Some((name, words)) = named else {
        return (thinking, None, rest);
    };
    let piece = name.split_once(':').and_then(|(ts_ms, source)| {
        Some(Piece {
            at: 0,
            source: source.into(),
            ts_ms: ts_ms.parse().ok()?,
        })
    });
    (thinking, piece, words)
}

/// Takes the names out of progress text, and says where each stood.
pub fn take_pieces(text: &mut String) -> Vec<Piece> {
    let mut pieces = Vec::new();
    if !text.contains(SOURCE_MARK) {
        return pieces;
    }
    let mut out = String::with_capacity(text.len());
    for (index, response) in text.split('\u{2029}').enumerate() {
        if index > 0 {
            out.push('\u{2029}');
        }
        let (thinking, piece, words) = response_of(response);
        if thinking {
            out.push(THINKING);
        }
        if let Some(piece) = piece {
            pieces.push(Piece {
                at: out.len(),
                ..piece
            });
        }
        out.push_str(words);
    }
    *text = out;
    pieces
}

/// Puts the names [`take_pieces`] took back, those that fit the text.
pub fn put_pieces(text: &mut String, pieces: &[Piece]) {
    let mut before = usize::MAX;
    for piece in pieces.iter().rev() {
        if piece.at < before && text.is_char_boundary(piece.at) {
            text.insert_str(piece.at, &piece.mark());
            before = piece.at;
        }
    }
}

/// What stands before the words of `text` from `at` on, where that is within a response: its marks,
/// else when the last before it was said.
pub fn marks_at(text: &str, at: usize) -> String {
    if text[at..].starts_with('\u{2029}') {
        return String::new();
    }
    if let Some(marks) = response_marks(text, at) {
        return text[marks].to_owned();
    }
    let known = text[..at].rsplit('\u{2029}').find_map(|response| {
        let (_, piece, _) = response_of(response);
        piece.map(|piece| piece.ts_ms).filter(|ts_ms| *ts_ms > 0)
    });
    let time = Piece {
        ts_ms: known.unwrap_or_default(),
        ..Piece::default()
    };
    time.mark()
}

/// The marks before the words of the response a cut at `at` falls into: whether it is thinking and
/// its record's name, both kept by what is left of it. None for a response without any.
pub fn response_marks(text: &str, at: usize) -> Option<std::ops::Range<usize>> {
    let start = text[..at]
        .rfind('\u{2029}')
        .map_or(0, |response| response + '\u{2029}'.len_utf8());
    let response = &text[start..];
    let end = start + response.len() - response_of(response).2.len();
    (at > start && end > start).then_some(start..end)
}

impl Default for ProgressContent {
    fn default() -> Self {
        Self {
            commentary: true,
            reasoning: true,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        }
    }
}

pub fn trim_progress(text: &mut String) {
    if text.len() <= MAX_PROGRESS_TEXT_BYTES {
        return;
    }
    let mut start = text.len() - MAX_PROGRESS_TEXT_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    start = past_tool_key(text, start);
    let inside_quote = |start: usize| {
        let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
        start > line_start && text[line_start..].starts_with("> ")
    };
    let mut quoted = inside_quote(start);
    if quoted {
        // Reserve the marker, then recheck in case this crosses a line boundary.
        start += 2;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        quoted = inside_quote(start);
    }
    // A cut response keeps its marks. Room for them may cut into the next, which has its own.
    let cut = start;
    let mut marks = None;
    while let Some(held) = response_marks(text, start) {
        let mut next = held.end.max(cut + '\u{2029}'.len_utf8() + held.len());
        while !text.is_char_boundary(next) {
            next += 1;
        }
        marks = Some(format!("\u{2029}{}", &text[held]));
        if next <= start {
            break;
        }
        start = past_tool_key(text, next);
        marks.take_if(|_| response_marks(text, start).is_none());
    }
    text.drain(..start);
    if quoted {
        text.insert_str(0, "> ");
    }
    if let Some(marks) = marks {
        text.insert_str(0, &marks);
    }
}

/// Where a cut at `at` keeps text from: past a tool line's key when it falls
/// on or inside one, whose rest a client could not tell from text.
fn past_tool_key(text: &str, at: usize) -> usize {
    use vendetta_app_wire::EDIT_MARK;
    let line = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let inside = text[line..at].matches(EDIT_MARK).count() % 2 == 1;
    let key = match text[at..].strip_prefix(EDIT_MARK) {
        Some(key) if !inside => key,
        _ if inside => &text[at..],
        _ => return at,
    };
    key.split_once(EDIT_MARK)
        .map_or(at, |(_, rest)| text.len() - rest.len())
}

/// Why an agent took no input: a code clients name the case by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputBlockReason {
    Unavailable,
    AmbiguousPane,
    OwnTerminal,
    NotForeground,
    Approval,
    UnknownState,
    QuestionPending,
    NativeInspection,
    NoTerminal,
    NotRunning,
    Stopped,
    /// The agent is working, and what was asked waits for it to be idle.
    Working,
    /// A dialog in the agent's terminal waits for an answer there.
    TerminalPrompt,
    /// The message box of the agent's terminal has something else unsent in it.
    TerminalDraft,
    /// The agent's terminal shows neither its message box nor a dialog its
    /// harness knows.
    TerminalUnknown,
    /// The agent's terminal could not be read, so a dialog could be open there.
    ScreenUnread,
    /// The plugin that knows the agent's screens did not answer, so a dialog
    /// could be open there.
    HarnessUnavailable,
    /// A program that only reports its status: it is sent no prompts or answers.
    StatusOnly,
    /// The command opens a panel only the agent's terminal shows; never run.
    TerminalOnly,
    /// Send now found the message already taken into the running turn, which
    /// goes on with it; nothing was interrupted.
    Taken,
    /// Send now stopped the turn just after it took the message, which may
    /// have no answer.
    ReadAndStopped,
    /// Send now found the message still waiting, but the running turn already
    /// took an earlier one: it goes when that turn ends; nothing was
    /// interrupted.
    AfterTurn,
    /// Another key sequence is already being typed into the agent's pane.
    Busy,
    /// The agent's terminal may show another conversation than the one listed.
    ConversationUnknown,
    /// The disk of the agent's computer has no room to save the message.
    DiskFull,
    /// The agent isn't running; what waits for it goes once it runs again.
    Ended,
    /// The owner stopped the agent's sandbox after the message was sent; what waits goes once the
    /// agent runs again, which another message starts.
    SandboxStopped,
    /// A file the message names is no longer there.
    FilesGone,
    /// The agent the message was to start did not start, or ended before it took it.
    NotStarted,
    /// The message's recordings are being transcribed.
    Transcribing,
    /// They can't be transcribed now: speech, or the server that has them, can't be reached.
    NotTranscribed,
    /// Nothing could be made out in one of them, or it is gone.
    NotHeard,
}

impl InputBlockReason {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "Input is unavailable; refresh the agent status before trying again."
            }
            Self::AmbiguousPane => {
                "Multiple agents share this pane, so input cannot be safely directed."
            }
            Self::OwnTerminal => "This agent shares the control process's own terminal.",
            Self::NotForeground => "This agent does not own the foreground terminal.",
            Self::Approval => {
                "A provider approval requires human interaction in the agent terminal."
            }
            Self::UnknownState => {
                "What the agent is doing is not known this moment; send it again shortly."
            }
            Self::QuestionPending => {
                "A pending question must be answered through its native dialog."
            }
            Self::NativeInspection => {
                "The agent could not take it this moment; send it again shortly."
            }
            Self::NoTerminal => "This agent has no terminal that Vendetta can type into.",
            Self::NotRunning => "The agent isn't working on a turn.",
            Self::Working => "The agent is working on a turn; try again once it is idle.",
            Self::TerminalPrompt => {
                "A dialog in the agent's terminal holds its input; answer it from its card here, or in the terminal."
            }
            Self::TerminalDraft => {
                "Something half written stands in the message box of the agent's terminal; send or clear it there."
            }
            Self::TerminalUnknown => {
                "The agent's terminal shows something Vendetta does not recognise, and not its message box; look at the terminal."
            }
            Self::ScreenUnread => {
                "Vendetta could not read the agent's terminal, so it cannot tell whether a dialog is open there. Try again, or type it in the terminal."
            }
            Self::HarnessUnavailable => {
                "Vendetta's plugin for this agent did not answer, so a dialog could be open in its terminal. Try again, or type it in the terminal."
            }
            Self::StatusOnly => {
                "This program only reports its status; it takes no prompts from Vendetta."
            }
            Self::Taken => {
                "The agent already took this message into its turn, which goes on with it."
            }
            Self::ReadAndStopped => {
                "The agent had just read this message when its turn was stopped, so it may go unanswered. Send it again if you still need an answer."
            }
            Self::AfterTurn => {
                "This turn already took an earlier message; this one goes when it ends."
            }
            Self::TerminalOnly => {
                "This command opens a panel in the agent's terminal; run it there."
            }
            Self::Stopped => {
                "A turn or command was stopped with Escape in this agent's terminal, so this was not sent. The agent waits for its owner: a message typed there continues it."
            }
            Self::ConversationUnknown => {
                "Its terminal may show another conversation than this one; look at the terminal, or try again in a moment."
            }
            Self::DiskFull => {
                "The disk of the agent's computer is full, so the message could not be saved there. Free some room, then send it again."
            }
            Self::Ended => "The agent isn't running; the message goes once it runs again.",
            Self::SandboxStopped => {
                "The agent's sandbox was stopped; the message goes once the agent runs again. Another message starts it."
            }
            Self::FilesGone => {
                "A file of the message is no longer on the agent's computer, so nothing was sent. Send the message again."
            }
            Self::NotStarted => {
                "The agent did not start, or ended before it took the message, so nothing was sent. Start it, then send the message again."
            }
            Self::Busy => {
                "Another key sequence is being typed into the agent's pane; try again shortly."
            }
            Self::Transcribing => "Your voice is being transcribed.",
            Self::NotTranscribed => {
                "Your voice can't be transcribed right now; it goes once it can, and later messages go ahead of it."
            }
            Self::NotHeard => {
                "Your voice could not be transcribed, so nothing was sent. Record it again."
            }
        }
    }

    /// What the owner reads of a Stop refused for it: nothing was typed or
    /// interrupted.
    pub fn stop_message(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "The agent didn't take the interrupt; its turn may have just ended."
            }
            Self::ScreenUnread => {
                "Vendetta could not read the agent's terminal, so it cannot tell whether a dialog is open there. Try again, or stop it in the terminal."
            }
            Self::HarnessUnavailable => {
                "Vendetta's plugin for this agent did not answer, so a dialog could be open in its terminal. Try again, or stop it in the terminal."
            }
            why => why.message(),
        }
    }

    /// Whether what the agent's terminal shows holds its message box, which
    /// takes messages again once that is gone.
    pub fn holds_terminal(self) -> bool {
        matches!(
            self,
            Self::TerminalPrompt | Self::TerminalDraft | Self::TerminalUnknown
        )
    }

    /// Whether the message, nothing of it typed, may go at a later try: the
    /// state is not known this moment, the harness's bridge settles, someone
    /// types there just now, or something is in front of the message box.
    pub fn may_pass(self) -> bool {
        self.holds_terminal()
            || matches!(
                self,
                Self::Busy | Self::NativeInspection | Self::UnknownState | Self::Approval
            )
    }

    /// Whether it says only that the agent was not reached, or not known well enough, this
    /// moment, as just after the worker started: the same message may go a moment later.
    pub fn unreached(self) -> bool {
        matches!(
            self,
            Self::HarnessUnavailable
                | Self::ScreenUnread
                | Self::ConversationUnknown
                | Self::UnknownState
                | Self::NativeInspection
                | Self::Busy
        )
    }

    /// The reason a receipt's code names; `None` for a code that is none of them.
    pub fn from_code(code: &str) -> Option<Self> {
        serde_json::from_value(code.into()).ok()
    }

    /// What to say of a receipt's code: its sentence, or the text itself when
    /// it is no code of ours.
    pub fn words(code: &str) -> &str {
        Self::from_code(code).map_or(code, |reason| reason.message())
    }

    /// Why `receipt` says nothing went, to show a person: its own `message`,
    /// which may say more than the reason's sentence, else the reason in words.
    pub fn told(receipt: &serde_json::Value) -> Option<&str> {
        receipt["message"]
            .as_str()
            .or_else(|| receipt["reason"].as_str().map(Self::words))
    }

    pub fn from_error(error: anyhow::Error) -> Self {
        error
            .downcast_ref::<Self>()
            .copied()
            .unwrap_or(Self::Unavailable)
    }
}

impl std::fmt::Display for InputBlockReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for InputBlockReason {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reasons_code_is_said_in_words_and_other_text_as_it_is() {
        assert_eq!(
            InputBlockReason::words("unknown_state"),
            InputBlockReason::UnknownState.message()
        );
        assert_eq!(InputBlockReason::words("closed"), "closed");
        assert_eq!(InputBlockReason::from_code("closed"), None);
        let told = |receipt: serde_json::Value| InputBlockReason::told(&receipt).map(str::to_owned);
        assert_eq!(
            told(serde_json::json!({"reason": "unavailable"})).as_deref(),
            Some(InputBlockReason::Unavailable.message())
        );
        assert_eq!(
            told(serde_json::json!({"reason": "unavailable", "message": "It exited."})).as_deref(),
            Some("It exited.")
        );
        assert_eq!(told(serde_json::json!({"submitted": false})), None);
    }

    fn reference() -> FinalReference {
        FinalReference {
            provider: "omp".into(),
            session_id: "s".into(),
            conversation: "c".into(),
            path: "/tmp/transcript.jsonl".into(),
            record_id: "r".into(),
            digest: "0".repeat(64),
            offset: 1,
            device: 2,
            inode: 3,
            sandbox: None,
            peer: None,
            worker: None,
        }
    }

    #[test]
    fn final_reference_keeps_its_persisted_shape_and_validates() {
        let value = serde_json::to_value(reference()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "provider":"omp","session_id":"s","conversation":"c",
                "path":"/tmp/transcript.jsonl","record_id":"r","digest":"0".repeat(64),
                "offset":1,"device":2,"inode":3
            })
        );
        reference().validate().unwrap();
        for bad in [
            FinalReference {
                provider: "Not An Id".into(),
                ..reference()
            },
            FinalReference {
                path: "relative".into(),
                ..reference()
            },
            FinalReference {
                digest: "zz".into(),
                ..reference()
            },
            FinalReference {
                sandbox: Some("Not A Name".into()),
                ..reference()
            },
        ] {
            assert!(bad.validate().is_err());
        }
        let sandbox = FinalReference {
            sandbox: Some("groceries".into()),
            ..reference()
        };
        sandbox.validate().unwrap();
        let value = serde_json::to_value(&sandbox).unwrap();
        assert_eq!(value["sandbox"], "groceries");
        assert_eq!(
            serde_json::from_value::<FinalReference>(value).unwrap(),
            sandbox
        );
        // Another worker's, as the coordinator marks it: read, never refused.
        let mut value = serde_json::to_value(reference()).unwrap();
        value["worker"] = serde_json::json!("00112233aabbccdd");
        let worker: FinalReference = serde_json::from_value(value).unwrap();
        assert_eq!(worker.worker.as_deref(), Some("00112233aabbccdd"));
        worker.validate().unwrap();
        assert!(
            FinalReference {
                worker: Some("not-a-worker".into()),
                ..reference()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn progress_trimming_keeps_the_tail_and_quote_markers() {
        let mut short = "short".to_owned();
        trim_progress(&mut short);
        assert_eq!(short, "short");
        let mut long = format!("> {}", "é".repeat(MAX_PROGRESS_TEXT_BYTES));
        trim_progress(&mut long);
        assert!(long.len() <= MAX_PROGRESS_TEXT_BYTES + 2);
        assert!(long.starts_with("> "));
    }

    #[test]
    fn progress_trimming_keeps_a_cut_thinking_response_marked() {
        let mut text = format!(
            "\n\n\u{2029}Before\n\n\u{2029}{THINKING}{}\u{2029}\n\n\u{2029}After",
            "é".repeat(MAX_PROGRESS_TEXT_BYTES)
        );
        trim_progress(&mut text);
        assert!(text.len() <= MAX_PROGRESS_TEXT_BYTES);
        assert!(
            text.starts_with(&format!("\u{2029}{THINKING}é")),
            "{text:?}"
        );
        assert!(text.ends_with("é\u{2029}\n\n\u{2029}After"));
        assert!(response_marks(&text, text.len()).is_none());
        // Past the thinking response, a cut keeps no marker.
        let mut text = format!(
            "\u{2029}{THINKING}Old\u{2029}\n\n\u{2029}{}",
            "é".repeat(MAX_PROGRESS_TEXT_BYTES)
        );
        trim_progress(&mut text);
        assert!(!text.contains(THINKING) && text.starts_with('é'));
    }

    #[test]
    fn a_response_keeps_its_records_name_however_it_is_cut() {
        let piece = |source: &str, ts_ms| Piece {
            at: 0,
            source: source.into(),
            ts_ms,
        };
        let (first, second) = (piece("a/0", 5), piece("b/1", 7));
        let named = format!(
            "\u{2029}{THINKING}{}Thought\u{2029}\n\n\u{2029}{}{}",
            first.mark(),
            second.mark(),
            "é".repeat(300)
        );
        // Taken out and put back, it is the same.
        let mut text = named.clone();
        let pieces = take_pieces(&mut text);
        assert!(!text.contains(SOURCE_MARK));
        assert!(text[pieces[0].at..].starts_with("Thought\u{2029}"));
        assert!(text[pieces[1].at..].starts_with('é'));
        put_pieces(&mut text, &pieces);
        assert_eq!(text, named);
        // A place that is no place in the text is passed over.
        put_pieces(
            &mut text,
            &[Piece {
                at: 99_999,
                ..first.clone()
            }],
        );
        assert_eq!(text, named);

        // Cut anywhere, every response left is whole marks and words, by its own name.
        for more in 0..named.len() {
            let filler = MAX_PROGRESS_TEXT_BYTES - named.len() + more;
            let mut text = format!("{named}\u{2029}{}", "x".repeat(filler));
            trim_progress(&mut text);
            assert!(text.len() <= MAX_PROGRESS_TEXT_BYTES + 1, "{more}");
            for response in text.split('\u{2029}') {
                let (thinking, named, words) = response_of(response);
                assert!(
                    !words.contains([SOURCE_MARK, THINKING]),
                    "{more}: {words:?}"
                );
                let is = named.map(|named| (named.source, named.ts_ms));
                if thinking {
                    assert_eq!(is, Some(("a/0".into(), 5)), "{more}");
                } else if words.contains('é') {
                    assert_eq!(is, Some(("b/1".into(), 7)), "{more}");
                }
            }
        }
        let time = piece("", 5);
        let marked = format!("{}word", time.mark());
        assert_eq!(response_of(&marked), (false, Some(time.clone()), "word"));
        assert_eq!(piece("", 0).mark(), "");
        // What goes on in another message says what it is part of, or when at the earliest.
        let text = format!(
            "\u{2029}{THINKING}{}Thought\u{2029}\n\n⏺ Bash(ls)",
            first.mark()
        );
        let within = text.find("ought").unwrap();
        assert_eq!(
            marks_at(&text, within),
            format!("{THINKING}{}", first.mark())
        );
        assert_eq!(marks_at(&text, text.find("Bash").unwrap()), time.mark());
        assert_eq!(marks_at(&text, 0), "");
        assert_eq!(marks_at("no marks", 3), "");
        for bad in ["two\nlines", "\u{FDD2}", &"x".repeat(MAX_SOURCE_BYTES + 1)] {
            assert_eq!(piece(bad, 1).mark(), "");
        }
    }

    #[test]
    fn progress_trimming_never_leaves_part_of_a_tool_key() {
        let mark = vendetta_app_wire::EDIT_MARK;
        let line = format!("⏺ Bash(ls){mark}k0123456789ab{mark}");
        let rest = format!("\n\n{}", "x".repeat(MAX_PROGRESS_TEXT_BYTES));
        // Every cut from the line's start to past its end.
        for kept in 0..=line.len() {
            let mut text = format!("{line}{}", &rest[..MAX_PROGRESS_TEXT_BYTES - kept]);
            trim_progress(&mut text);
            let shown = text.split('\n').next().unwrap();
            let whole = shown.ends_with(&format!("){mark}k0123456789ab{mark}"));
            assert!(whole || !shown.contains(mark), "{kept}: {shown:?}");
            assert!(whole || !shown.contains("ab"), "{kept}: {shown:?}");
        }
    }

    #[test]
    fn block_reasons_round_trip_through_errors() {
        let error = anyhow::Error::new(InputBlockReason::Approval);
        assert_eq!(
            InputBlockReason::from_error(error),
            InputBlockReason::Approval
        );
        assert_eq!(
            InputBlockReason::from_error(anyhow::anyhow!("other")),
            InputBlockReason::Unavailable
        );
    }
}
