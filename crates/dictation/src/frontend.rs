//! The line protocol between a session and its desktop frontend: one JSON
//! object per line each way. The session sends events and requests and ends
//! with `finished`; the frontend sends controls, answers each request, and
//! may say which process had focus as recording began, so the session can
//! submit the transcript to the agent running there instead of pasting it.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{BufRead, Read, Write};

/// The longest line either side may send; a transcript is at most 64 KiB.
pub const MAX_LINE: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Start,
    Stop,
    Toggle,
    Cancel,
}

/// Where the transcript may go: pasted into the window that had focus when
/// recording began, or only onto the clipboard.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    CapturedTarget,
    ClipboardOnly,
}

/// What the frontend did with a delivered transcript. Every outcome but
/// `pasted` leaves it on the clipboard.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pasted,
    Copied,
    FocusChanged,
    Multiline,
    Blocked,
    TargetUnavailable,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Event {
    Listening {
        recording_ms: u64,
        /// The microphone's perceptual level, 0–1000.
        input_level: u16,
        message: Option<String>,
    },
    Transcribing,
    Completed {
        title: String,
        message: String,
    },
    Error {
        message: String,
    },
    Canceled,
}

// No Debug: a delivery carries the transcript.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    /// Give up keyboard focus so a paste reaches the captured window.
    ReleaseKeyboard,
    Deliver {
        transcript: String,
        intent: Intent,
    },
}

/// From the session to the frontend.
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Output {
    Event {
        event: Event,
    },
    Request {
        id: u64,
        request: Request,
    },
    /// The session ended; the frontend may close once it has shown the result.
    Finished {
        ok: bool,
    },
}

/// From the frontend to the session.
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Control {
        control: Control,
    },
    /// The process of the window that had focus as recording began; sent
    /// once, at the start.
    Focus {
        pid: u32,
    },
    Response {
        id: u64,
        ok: bool,
        #[serde(default)]
        outcome: Option<Outcome>,
        #[serde(default)]
        error: Option<String>,
    },
}

pub fn send(writer: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()?;
    Ok(())
}

/// The next line, or `None` at the end of the stream.
pub fn receive<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = Vec::new();
    reader.take(MAX_LINE + 1).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    ensure!(
        line.len() as u64 <= MAX_LINE && line.ends_with(b"\n"),
        "Dictation frontend line is too long or incomplete"
    );
    serde_json::from_slice(&line)
        .map(Some)
        .context("Invalid dictation frontend line")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn lines_match_the_documented_shapes() {
        let mut buffer = Vec::new();
        send(
            &mut buffer,
            &Output::Event {
                event: Event::Listening {
                    recording_ms: 841,
                    input_level: 618,
                    message: None,
                },
            },
        )
        .unwrap();
        send(
            &mut buffer,
            &Output::Request {
                id: 2,
                request: Request::Deliver {
                    transcript: "hello".into(),
                    intent: Intent::CapturedTarget,
                },
            },
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(buffer).unwrap(),
            concat!(
                r#"{"type":"event","event":{"phase":"listening","recording_ms":841,"input_level":618,"message":null}}"#,
                "\n",
                r#"{"type":"request","id":2,"request":{"kind":"deliver","transcript":"hello","intent":"captured_target"}}"#,
                "\n"
            )
        );
        let mut input = Cursor::new(concat!(
            r#"{"type":"focus","pid":4242}"#,
            "\n",
            r#"{"type":"control","control":"cancel"}"#,
            "\n",
            r#"{"type":"response","id":2,"ok":true,"outcome":"focus_changed"}"#,
            "\n"
        ));
        assert!(matches!(
            receive(&mut input).unwrap(),
            Some(Input::Focus { pid: 4242 })
        ));
        assert!(matches!(
            receive(&mut input).unwrap(),
            Some(Input::Control {
                control: Control::Cancel
            })
        ));
        assert!(matches!(
            receive(&mut input).unwrap(),
            Some(Input::Response {
                id: 2,
                ok: true,
                outcome: Some(Outcome::FocusChanged),
                error: None
            })
        ));
        assert!(receive::<Input>(&mut input).unwrap().is_none());
    }

    #[test]
    fn oversized_partial_and_unknown_lines_are_errors() {
        let long = format!("{}\n", "x".repeat(MAX_LINE as usize + 1));
        assert!(receive::<Input>(&mut Cursor::new(long)).is_err());
        assert!(
            receive::<Input>(&mut Cursor::new(r#"{"type":"control","control":"stop"}"#)).is_err()
        );
        assert!(
            receive::<Input>(&mut Cursor::new(
                "{\"type\":\"control\",\"control\":\"stop\",\"extra\":1}\n"
            ))
            .is_err()
        );
    }
}
