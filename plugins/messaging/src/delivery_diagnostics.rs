use super::Incoming;
use anyhow::Result;
use serde::Serialize;
use std::{fmt, io::Write, panic::Location};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Event {
    Received,
    Dispatching,
    Handled,
    Accepted,
    Rejected,
    PreflightFailed,
    HandlerFailed,
    ReactionFailed,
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
    /// The worker refused it for a project machine; nothing was sent.
    Refused,
    Unclassified,
}

impl Cause {
    fn from_error(error: &anyhow::Error) -> Self {
        for source in error.chain() {
            if let Some(control) = source.downcast_ref::<ControlFailure>() {
                return control.cause;
            }
            if source.is::<super::machines::MachineRefused>() {
                return Self::Refused;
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
            if source.is::<muxscope_protocol::Uncertain>() {
                return Self::Connection;
            }
        }
        Self::Unclassified
    }
}

// Keep the existing public error text, but retain a safe category and exact
// source boundary. Never retain the control error's text or arguments.
#[derive(Debug)]
pub(super) struct ControlFailure {
    cause: Cause,
    location: &'static Location<'static>,
}

impl ControlFailure {
    #[track_caller]
    pub(super) fn new(error: &anyhow::Error) -> Self {
        Self {
            cause: Cause::from_error(error),
            location: Location::caller(),
        }
    }
}

impl fmt::Display for ControlFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Agent control operation failed; inspect the provider terminal")
    }
}

impl std::error::Error for ControlFailure {}

#[derive(Serialize)]
struct Record<'a> {
    event: Event,
    sequence: i64,
    message_id: Option<&'a str>,
    channel: Option<&'a str>,
    thread: Option<&'a str>,
    callback: bool,
    source_file: &'static str,
    source_line: u32,
    cause: Option<Cause>,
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
    fn new(event: Event, update: &'a Incoming, error: Option<&anyhow::Error>) -> Self {
        let location = Location::caller();
        let control = error.and_then(|error| error.downcast_ref::<ControlFailure>());
        Self {
            event,
            sequence: update.sequence,
            message_id: update.message_id.as_deref().and_then(numeric_id),
            channel: numeric_id(&update.destination.channel),
            thread: update.destination.thread.as_deref().and_then(numeric_id),
            callback: update.callback.is_some(),
            source_file: location.file(),
            source_line: location.line(),
            cause: error.map(Cause::from_error),
            control_file: control.map(|control| control.location.file()),
            control_line: control.map(|control| control.location.line()),
        }
    }
}

fn write_record(writer: &mut impl Write, record: &Record<'_>) -> Result<()> {
    writer.write_all(b"messaging_delivery ")?;
    serde_json::to_writer(&mut *writer, record)?;
    writer.write_all(b"\n")?;
    Ok(())
}

#[track_caller]
pub(super) fn emit(event: Event, update: &Incoming, error: Option<&anyhow::Error>) {
    if update.authorized {
        // A closed journal/stderr must never alter submission or cause a retry.
        let _ = write_record(
            &mut std::io::stderr().lock(),
            &Record::new(event, update, error),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Destination;

    fn incoming() -> Incoming {
        Incoming {
            sequence: 123,
            message_id: Some("456".into()),
            destination: Destination {
                channel: "-100123".into(),
                thread: Some("789".into()),
                group: Some("PRIVATE_GROUP".into()),
            },
            history: None,
            authorized: true,
            text: Some("PRIVATE_PROMPT".into()),
            reply_to: Some("PRIVATE_REPLY".into()),
            photo: None,
            document: None,
            voice: None,
            reply_voice: None,
            reply_photo: None,
            reply_document: None,
            reply_text: None,
            callback: None,
            media_group_id: Some("PRIVATE_MEDIA".into()),
            album_invalid: false,
            album: Vec::new(),
            album_target: Some(("PRIVATE_CONVERSATION".into(), "PRIVATE_PROCESS".into())),
            marks: None,
            heard_voice: None,
            expected_agent: None,
            album_size: None,
        }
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
    fn a_lost_control_connection_is_a_connection_cause() {
        let lost = anyhow::Error::new(muxscope_protocol::Uncertain(
            "Control request send_message lost its connection".into(),
        ));
        assert!(matches!(Cause::from_error(&lost), Cause::Connection));
        assert!(matches!(
            Cause::from_error(&anyhow::anyhow!("Unknown agent")),
            Cause::Unclassified
        ));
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
