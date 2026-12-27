//! Non-secret refusal codes and delivery log diagnostics.

use super::Incoming;
use anyhow::Result;
use serde::Serialize;
use std::{fmt, io::Write, panic::Location};

/// Why owner input was refused, as a short code for the delivery log. Never
/// the notice's text or anything the owner sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The chat was deleted.
    Deleted,
    /// Voice with text, photos, or a question answer.
    MixedVoice,
    /// A slash command with media or a reply.
    MixedCommand,
    InvalidCommand,
    /// /queue outside an agent that queues prompts.
    Queue,
    /// /new or /clear for a harness that resets only in its terminal.
    LocalReset,
    ResetUnconfirmed,
    /// Retry's agent is no longer the one it was for.
    RetryAgentGone,
    /// No Master to send to, or it could not start.
    NoMaster,
    /// The chat has no live agent conversation.
    NotBound,
    /// The chat is not ready yet.
    NotReady,
    Deleting,
    /// The agent was told to stop and has not exited yet.
    Stopping,
    Quarantined,
    /// An uncertain operation or a superseded identity blocks the chat.
    Blocked,
    /// The agent changed or became unavailable before anything was sent.
    AgentChanged,
    ResumeFailed,
    /// The agent waits for an approval.
    Approval,
    /// The agent's state is unknown.
    UnknownState,
    /// A provider question is open.
    QuestionOpen,
    /// A question is open and no native bridge can answer it here.
    NoQuestionBridge,
    /// A reply to a question that is no longer open.
    StaleQuestionReply,
    /// A question answer that does not fit the question.
    InvalidAnswer,
    /// The worker refused the question answer.
    AnswerRefused,
    /// The text is too long or has control characters.
    InvalidText,
    /// Too many photos or documents.
    TooMany,
    /// A photo or document over its size limit.
    TooLarge,
    /// A photo that could not be read as an image.
    UnreadablePhoto,
    /// The agent takes no native photos.
    NoImages,
    /// Documents for an agent in a project sandbox.
    SandboxDocuments,
    /// A reply whose message has no text to quote.
    EmptyQuote,
    /// The worker refused it for a project sandbox.
    SandboxRefused,
    /// Reading what the input needs failed before anything was sent.
    Preflight,
    /// The prompts held for a resuming agent are full.
    HeldFull,
    /// The voice waiting for transcription is full.
    VoiceFull,
    /// No transcriber is configured.
    NoTranscriber,
    /// A voice clip could not be read or transcribed.
    VoiceFailed,
    /// The voice is longer than one send transcribes.
    VoiceTooLong,
    /// Vendetta restarted while it transcribed.
    Restarted,
    /// Album input is pending, and this could not be kept.
    AlbumPending,
    AlbumClosed,
    AlbumFull,
    AlbumReceipts,
    Album(super::album::Rejection),
    /// The worker refused the input, for its reason.
    Worker(vendetta_protocol::InputBlockReason),
}

impl Serialize for Refusal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // The code is the variant's name in snake_case; one carrying another
        // reason adds that reason's own code.
        let name = |value: &dyn fmt::Debug| {
            let mut code = String::new();
            for ch in format!("{value:?}").chars().take_while(|ch| *ch != '(') {
                if ch.is_ascii_uppercase() && !code.is_empty() {
                    code.push('_');
                }
                code.push(ch.to_ascii_lowercase());
            }
            code
        };
        let code = match self {
            Self::Album(rejection) => format!("album_{}", name(rejection)),
            Self::Worker(reason) => format!("worker_{}", name(reason)),
            other => name(other),
        };
        serializer.serialize_str(&code)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Event {
    Received,
    /// The agents could not be listed: it waits, and goes once they can be.
    Waits,
    /// A Stop came before it was sent: it is not sent.
    TakenBack,
    Dispatching,
    Handled,
    Accepted,
    Rejected,
    PreflightFailed,
    /// Sent, but its delivery could not be confirmed: marked, never resent.
    Unconfirmed,
    HandlerFailed,
    ReactionFailed,
    /// A message of Vendetta's own to this chat was not confirmed: not repeated,
    /// unless it asks something of you.
    NoticeUnconfirmed,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Cause {
    NotFound,
    PermissionDenied,
    TimedOut,
    Connection,
    Io,
    Json,
    /// The worker refused it for a project sandbox; nothing was sent.
    Refused,
    /// The conversation can't continue: neither the worker's history nor its
    /// transcript holds it any more.
    ConversationGone,
    /// The worker answered with an error of its own, by its code: the
    /// harness was not reachable, refused the call, or its transcript
    /// moved; or the agent the call named was not known.
    HarnessUnavailable,
    Unsupported,
    Invalid,
    Changed,
    UnknownAgent,
    /// The router's connection to its worker had ended: each call fails at once until
    /// the router connects again.
    ConnectionClosed,
    /// The worker took no new connection beside one a call holds up.
    NoConnection,
    /// The time for it was up before it was asked.
    NoTime,
    /// The worker answered that the place it asked was not reached or did not answer.
    Unanswered,
    /// The worker answered with an error that has no code here.
    WorkerError,
    /// The router could not use the answer, or refused by itself.
    Router,
}

impl Cause {
    fn from_error(error: &anyhow::Error) -> Self {
        for source in error.chain() {
            if let Some(control) = source.downcast_ref::<ControlFailure>() {
                return control.cause;
            }
            if let Some(refused) = source.downcast_ref::<super::sandboxes::SandboxRefused>() {
                return if refused.gone {
                    Self::ConversationGone
                } else {
                    Self::Refused
                };
            }
            if let Some(error) = source.downcast_ref::<std::io::Error>() {
                return match error.kind() {
                    std::io::ErrorKind::NotFound => Self::NotFound,
                    std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
                    std::io::ErrorKind::TimedOut => Self::TimedOut,
                    std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::BrokenPipe => Self::Connection,
                    _ => Self::Io,
                };
            }
            if source.is::<serde_json::Error>() {
                return Self::Json;
            }
            if source.is::<vendetta_protocol_rt::Uncertain>() {
                return Self::Connection;
            }
            // Only the worker's error code is read, never its words.
            let text = source.to_string();
            for (prefix, cause) in [
                ("harness_unavailable:", Self::HarnessUnavailable),
                ("unsupported:", Self::Unsupported),
                ("invalid:", Self::Invalid),
                ("changed:", Self::Changed),
                ("not_found:", Self::NotFound),
                ("unknown_agent:", Self::UnknownAgent),
                ("Unknown agent", Self::UnknownAgent),
                ("Agent closed", Self::UnknownAgent),
                ("Control connection is closed", Self::ConnectionClosed),
                ("The worker takes no new connection", Self::NoConnection),
                ("No time is left", Self::NoTime),
            ] {
                if text.starts_with(prefix) {
                    return cause;
                }
            }
        }
        if vendetta_protocol_rt::unanswered(error) {
            Self::Unanswered
        } else if error.is::<vendetta_protocol_rt::Answered>() {
            Self::WorkerError
        } else {
            Self::Router
        }
    }
}

/// Why a control call `error` failed, as one word that names no content:
/// what a log line may say of it.
pub(crate) fn cause_of(error: &anyhow::Error) -> String {
    serde_json::to_value(Cause::from_error(error))
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

// Keep the existing public error text, but retain a safe category and exact
// source boundary. Never retain the control error's text or arguments.
#[derive(Debug)]
pub(crate) struct ControlFailure {
    cause: Cause,
    unanswered: bool,
    location: &'static Location<'static>,
}

impl ControlFailure {
    #[track_caller]
    pub(crate) fn new(error: &anyhow::Error) -> Self {
        Self {
            cause: Cause::from_error(error),
            unanswered: vendetta_protocol_rt::unanswered(error),
            location: Location::caller(),
        }
    }
}

/// Whether a read of the router's failed for want of an answer
/// (`vendetta_protocol_rt::unanswered`).
pub(crate) fn unanswered(error: &anyhow::Error) -> bool {
    if let Some(refused) = super::sandboxes::refused(error) {
        return refused.unanswered;
    }
    match error.downcast_ref::<ControlFailure>() {
        Some(failure) => failure.unanswered,
        None => vendetta_protocol_rt::unanswered(error),
    }
}

impl ControlFailure {
    /// Its safe category and the source line that called, for a log: never the error's text.
    pub(crate) fn described(&self) -> String {
        let cause = serde_json::to_value(self.cause)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "router".into());
        let file = self.location.file().rsplit('/').next().unwrap_or_default();
        format!("{cause} at {file}:{}", self.location.line())
    }
}

impl fmt::Display for ControlFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Vendetta could not reach the agent this moment")
    }
}

impl std::error::Error for ControlFailure {}

/// Whether the worker answered that it knows no such agent.
pub(crate) fn unknown_agent(error: &anyhow::Error) -> bool {
    matches!(Cause::from_error(error), Cause::UnknownAgent)
}

#[derive(Serialize)]
struct Record<'a> {
    event: Event,
    sequence: Option<i64>,
    message_id: Option<&'a str>,
    channel: Option<&'a str>,
    thread: Option<&'a str>,
    callback: bool,
    source_file: &'static str,
    source_line: u32,
    cause: Option<Cause>,
    reason: Option<Refusal>,
    control_file: Option<&'static str>,
    control_line: Option<u32>,
}

// Platform IDs are decimal numbers. Never copy arbitrary adapter metadata,
// callback payloads, media IDs, or error strings into the diagnostic stream.
fn numeric_id(value: &str) -> Option<&str> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    (value.len() <= 20 && !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(value)
}

impl<'a> Record<'a> {
    #[track_caller]
    pub(crate) fn new(event: Event, update: &'a Incoming, error: Option<&anyhow::Error>) -> Self {
        let location = Location::caller();
        let control = error.and_then(|error| error.downcast_ref::<ControlFailure>());
        Self {
            event,
            sequence: Some(update.sequence),
            message_id: update.message_id.as_deref().and_then(numeric_id),
            channel: numeric_id(&update.destination.channel),
            thread: update.destination.thread.as_deref().and_then(numeric_id),
            callback: update.callback.is_some(),
            source_file: location.file(),
            source_line: location.line(),
            cause: error.map(Cause::from_error),
            reason: None,
            control_file: control.map(|control| control.location.file()),
            control_line: control.map(|control| control.location.line()),
        }
    }
}

impl<'a> Record<'a> {
    #[track_caller]
    fn refused(update: &'a Incoming, reason: Refusal, error: Option<&anyhow::Error>) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(Event::Rejected, update, error)
        }
    }
}

/// One write per record: processes sharing stderr never split a line.
fn write_record(writer: &mut impl Write, record: &Record<'_>) -> Result<()> {
    let mut line = b"messaging_delivery ".to_vec();
    serde_json::to_writer(&mut line, record)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    Ok(())
}

#[track_caller]
pub(super) fn emit(event: Event, update: &Incoming, error: Option<&anyhow::Error>) {
    if update.authorized {
        record(&Record::new(event, update, error));
    }
}

/// The record of refused input, with why, and what failed when an error
/// refused it: its safe category, never its words.
#[track_caller]
pub(super) fn refused(update: &Incoming, reason: Refusal, error: Option<&anyhow::Error>) {
    if update.authorized {
        record(&Record::refused(update, reason, error));
    }
}

/// The record of a message of Vendetta's own to `destination`, sent from
/// `location`, that nobody confirmed.
pub(super) fn notice_unconfirmed(
    destination: &super::Destination,
    error: &anyhow::Error,
    location: &'static Location<'static>,
) {
    record(&Record {
        event: Event::NoticeUnconfirmed,
        sequence: None,
        message_id: None,
        channel: numeric_id(&destination.channel),
        thread: destination.thread.as_deref().and_then(numeric_id),
        callback: false,
        source_file: location.file(),
        source_line: location.line(),
        cause: Some(Cause::from_error(error)),
        reason: None,
        control_file: None,
        control_line: None,
    });
}

/// Writes one record to stderr, or to a test's [`capture`].
fn record(record: &Record<'_>) {
    #[cfg(test)]
    if CAPTURED.with_borrow_mut(|captured| {
        captured
            .as_mut()
            .map(|records| records.push(serde_json::to_value(record).unwrap()))
            .is_some()
    }) {
        return;
    }
    // A closed journal/stderr must never alter submission or cause a retry.
    let _ = write_record(&mut std::io::stderr().lock(), record);
}

#[cfg(test)]
thread_local! {
    static CAPTURED: std::cell::RefCell<Option<Vec<serde_json::Value>>> =
        const { std::cell::RefCell::new(None) };
}

/// The records `run` emits on this thread, in order, instead of on stderr.
#[cfg(test)]
pub(crate) fn capture(run: impl FnOnce()) -> Vec<serde_json::Value> {
    CAPTURED.with_borrow_mut(|captured| *captured = Some(Vec::new()));
    run();
    CAPTURED.with_borrow_mut(Option::take).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Destination;

    fn incoming() -> Incoming {
        Incoming {
            sequence: 123,
            message_id: Some("456".into()),
            authorized: true,
            text: Some("PRIVATE_PROMPT".into()),
            reply_to: Some("PRIVATE_REPLY".into()),
            media_group_id: Some("PRIVATE_MEDIA".into()),
            album_target: Some(("PRIVATE_CONVERSATION".into(), "PRIVATE_PROCESS".into())),
            ..Incoming::new(Destination {
                channel: "-100123".into(),
                thread: Some("789".into()),
                group: Some("PRIVATE_GROUP".into()),
            })
        }
    }

    #[test]
    fn a_failed_control_call_names_the_workers_code_and_none_of_its_words() {
        let worker = |text: &str| {
            let error = anyhow::anyhow!("{text}");
            cause_of(&ControlFailure::new(&error).into())
        };
        assert_eq!(
            worker("harness_unavailable: OMP did not answer in time PRIVATE"),
            "harness_unavailable"
        );
        assert_eq!(worker("changed: PRIVATE_PATH moved"), "changed");
        assert_eq!(worker("Unknown agent PRIVATE_KEY"), "unknown_agent");
        assert_eq!(
            worker("unknown_agent: Unknown agent PRIVATE_KEY"),
            "unknown_agent"
        );
        assert_eq!(worker("PRIVATE words of no code"), "router");
    }

    #[test]
    fn private_error_and_input_contents_cannot_enter_diagnostics() {
        let update = incoming();
        let original = anyhow::Error::new(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "PRIVATE_TOKEN https://secret.invalid/PRIVATE_ARGS",
        ))
        .context("PRIVATE_CONTEXT");
        let control_line = line!() + 1;
        let control = ControlFailure::new(&original);
        assert!(std::error::Error::source(&control).is_none());
        assert!(!format!("{control:?} {control}").contains("PRIVATE_"));
        let error = anyhow::Error::new(control).context("PRIVATE_OUTER_CONTEXT");
        let mut bytes = Vec::new();
        write_record(
            &mut bytes,
            &Record::new(Event::PreflightFailed, &update, Some(&error)),
        )
        .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert!(!output.contains("PRIVATE_"));
        assert!(!output.contains("secret.invalid"));
        let record: serde_json::Value =
            serde_json::from_str(output.strip_prefix("messaging_delivery ").unwrap()).unwrap();
        assert_eq!(record["cause"], "timed_out");
        assert_eq!(record["sequence"], 123);
        assert_eq!(record["message_id"], "456");
        assert_eq!(record["channel"], "-100123");
        assert_eq!(record["thread"], "789");
        assert_eq!(record["control_file"], file!());
        assert_eq!(record["control_line"], control_line);
    }

    #[test]
    fn a_record_is_one_write() {
        struct Writes(Vec<Vec<u8>>);
        impl Write for Writes {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.push(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writes = Writes(Vec::new());
        write_record(
            &mut writes,
            &Record::refused(&incoming(), Refusal::Deleted, None),
        )
        .unwrap();
        assert_eq!(writes.0.len(), 1);
        assert!(writes.0[0].starts_with(b"messaging_delivery {") && writes.0[0].ends_with(b"}\n"));
    }

    #[test]
    fn a_rejection_names_its_reason_as_a_short_code_and_its_line() {
        let update = incoming();
        let code = |reason| {
            let mut bytes = Vec::new();
            write_record(&mut bytes, &Record::refused(&update, reason, None)).unwrap();
            let output = String::from_utf8(bytes).unwrap();
            assert!(!output.contains("PRIVATE_"));
            let record: serde_json::Value =
                serde_json::from_str(output.strip_prefix("messaging_delivery ").unwrap()).unwrap();
            assert_eq!(record["event"], "rejected");
            assert_eq!(record["source_file"], file!());
            record["reason"].as_str().unwrap().to_owned()
        };
        assert_eq!(code(Refusal::QuestionOpen), "question_open");
        assert_eq!(code(Refusal::UnknownState), "unknown_state");
        assert_eq!(code(Refusal::Deleted), "deleted");
        assert_eq!(
            code(Refusal::Worker(
                vendetta_protocol::InputBlockReason::QuestionPending
            )),
            "worker_question_pending"
        );
        assert_eq!(
            code(Refusal::Album(
                crate::router::album::Rejection::BindingChanged
            )),
            "album_binding_changed"
        );
        let record = Record::new(Event::Received, &update, None);
        assert!(serde_json::to_value(&record).unwrap()["reason"].is_null());
    }

    #[test]
    fn a_failed_resume_logs_its_cause_and_none_of_its_words() {
        let update = incoming();
        let cause = |error: anyhow::Error| {
            let mut bytes = Vec::new();
            let record = Record::refused(&update, Refusal::ResumeFailed, Some(&error));
            write_record(&mut bytes, &record).unwrap();
            let output = String::from_utf8(bytes).unwrap();
            assert!(!output.contains("PRIVATE_"));
            let record: serde_json::Value =
                serde_json::from_str(output.strip_prefix("messaging_delivery ").unwrap()).unwrap();
            assert_eq!(record["reason"], "resume_failed");
            record["cause"].as_str().unwrap().to_owned()
        };
        let gone = crate::router::sandboxes::SandboxRefused::gone("PRIVATE_ gone");
        assert_eq!(cause(gone.into()), "conversation_gone");
        let refused = crate::router::sandboxes::SandboxRefused::new("PRIVATE_ refused");
        assert_eq!(cause(refused.into()), "refused");
        let worker = ControlFailure::new(&anyhow::anyhow!("not_found: PRIVATE_ record"));
        assert_eq!(cause(worker.into()), "not_found");
    }

    #[test]
    fn a_lost_control_connection_is_a_connection_cause() {
        let lost = anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "Control request send_message lost its connection".into(),
        ));
        assert!(matches!(Cause::from_error(&lost), Cause::Connection));
        assert!(matches!(
            Cause::from_error(&anyhow::anyhow!("Unknown agent")),
            Cause::UnknownAgent
        ));
        assert!(matches!(
            Cause::from_error(&anyhow::anyhow!("Something else")),
            Cause::Router
        ));
        let answered = |text: &str| anyhow::Error::new(vendetta_protocol_rt::Answered(text.into()));
        for (error, cause) in [
            (
                anyhow::anyhow!("Control connection is closed"),
                "connection_closed",
            ),
            (
                anyhow::anyhow!("The worker takes no new connection: PRIVATE"),
                "no_connection",
            ),
            (
                anyhow::anyhow!("No time is left to ask for list_agents"),
                "no_time",
            ),
            (answered("coordinator_busy: PRIVATE"), "unanswered"),
            (answered("PRIVATE words"), "worker_error"),
        ] {
            assert_eq!(cause_of(&error), cause);
        }
    }

    #[test]
    fn arbitrary_or_unbounded_identifiers_are_not_logged() {
        let mut update = incoming();
        update.message_id = Some("456\\nPRIVATE_INJECTION".into());
        update.destination.channel = "PRIVATE_CHANNEL".into();
        update.destination.thread = Some("1".repeat(1_000));
        let record = Record::new(Event::Received, &update, None);
        assert!(record.message_id.is_none());
        assert!(record.channel.is_none());
        assert!(record.thread.is_none());
        assert_eq!(
            numeric_id("18446744073709551615"),
            Some("18446744073709551615")
        );
        assert_eq!(
            numeric_id("-9223372036854775808"),
            Some("-9223372036854775808")
        );
        assert_eq!(numeric_id("-"), None);
    }
}
