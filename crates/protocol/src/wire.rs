//! Control socket framing, events, and handshake wire types.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{BufRead, Read, Write},
    path::PathBuf,
};

/// Bumped on incompatible wire changes; `hello` rejects any other version.
pub const PROTOCOL: u32 = 1;
/// Above the largest core result: a message read's ten base64 images
/// (about 107 MiB) plus 64 bounded texts.
pub const MAX_FRAME: usize = 160 * 1024 * 1024;
/// Plugins launched by the worker receive the exact socket through this variable.
pub const SOCKET_ENV: &str = "VENDETTA_CONTROL_SOCKET";

/// One line on the control socket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Frame {
    Request {
        id: u64,
        method: String,
        #[serde(default)]
        params: Value,
    },
    Response {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event {
        seq: u64,
        event: Event,
    },
}

/// Change hints. They carry identity, never content: subscribers reread
/// through the guarded methods, so every read keeps the core's checks.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// The live agent set or an agent's observable fields changed.
    Agents,
    /// An agent's transcript grew or was replaced, or `read_agent_messages` now gives a reply it held back.
    Transcript { process_key: String },
    /// The lifecycle history journal changed.
    History,
    /// Local deletion requests changed.
    Deletions,
    /// The personal hub's tasks or captures changed.
    Tasks,
    /// A dictation session started, changed, or ended.
    Dictation,
    /// A notification for the HUD arrived.
    Notifications,
    /// An agent's alert came due; read the fired alerts through `alerts`.
    Alerts,
    /// An agent's or plugin's Live Activity started, changed, or ended; reread `live`.
    Live,
    /// A project's colour changed.
    Canvas,
    /// A project's record changed: its name, colour, default place, or
    /// checkouts; reread `list_projects`.
    Projects,
    /// A team changed: a manager, or who it manages; reread `teams`.
    Teams,
    /// Manual agent order changed; reread `agent_order`.
    Order,
    /// The owner's pins changed; reread `pins`.
    Pins,
    /// The list order the worker computes changed; reread `list_order`.
    ListOrder,
    /// The actions the worker and plugins offer for keys changed; read them through `actions`.
    Actions,
    /// A submitted prompt was read or dropped; reread `prompts`.
    Prompts,
    /// A schedule's record or run changed, or the scheduler started;
    /// reread `schedule_snapshot`.
    Schedules,
    /// A project sandbox started or stopped, or its link or runtime changed;
    /// reread `list_sandboxes`.
    Sandboxes,
    /// A project file appeared, changed, or was trusted, or a declared agent's
    /// state changed; reread `project_files`.
    ProjectFiles,
    /// The people this worker knows, or whether their workers answer,
    /// changed; reread `people` and `people_overview`.
    People,
    /// A share was given, changed, or ended, here or by another person;
    /// reread `shares`. `agents` and `history` follow.
    Shares,
    /// The sharing store, or anything a resolved list shows, changed; reread
    /// `people_overview`.
    Sharing,
    /// A slow job (a person, a sandbox project) moved a step; reread `jobs`.
    Jobs,
    /// The proxy's targets changed; the plugin that proxies rereads
    /// `proxy_targets`.
    ProxyTargets,
    /// What is exposed changed; the plugin that exposes rereads
    /// `expose_targets`.
    ExposeTargets,
    /// A plugin's contributions or pages changed; reread `ui_contributions`
    /// and each open `ui_page` of `plugin`.
    Ui { plugin: String },
    /// An action waits for `plugin`, which reads it with `ui_take` and
    /// answers with `ui_reply`.
    UiCall { call: u64, plugin: String },
    /// A device opened `page`, which `plugin` builds on request and has not
    /// published: publish it with `ui_set_page`.
    UiWanted { plugin: String, page: String },
    /// Inside a sandbox: a plugin command waits for its host, whose link
    /// reads it with `host_take` and answers with `host_reply`.
    HostCall { call: u64 },
    /// Inside a sandbox: a call's caller went before its answer. Its host may stop
    /// the work; a reply is refused.
    HostCallEnded { call: u64 },
    /// The services plugins serve changed; reread `services`.
    Services,
    /// A call waits for the plugin that serves `service`, which reads it with
    /// `service_take` and answers with `service_reply`.
    ServiceCall { call: u64, service: String },
    /// A call's caller stopped waiting: past its deadline, or gone. Its
    /// plugin may stop the work; a reply is refused.
    ServiceCancelled { call: u64 },
    /// A one-line note for an agent's chat, such as a reload to pick up new
    /// tools; read them through `agent_notes`.
    Notes,
    /// A note between people in a shared chat was added or removed; reread
    /// `person_notes` for the conversation.
    PersonNotes { conversation_key: String },
    /// A full chooser opened or closed; reread `window_viewports`.
    Choosers,
    /// The chooser of process `pid` selects the Master: the Master key was
    /// pressed in the viewport it shows in.
    FocusMaster { pid: u32 },
    /// Secrets changed: reread what `changed` names (docs/protocol.md,
    /// "Secrets").
    Secrets {
        changed: Vec<crate::secrets::Changed>,
    },
    /// The harnesses changed: one declared, went down, or came back; reread
    /// `harnesses`.
    Harnesses,
    /// The activity feed grew to entry `seq`; read the new ones with
    /// `activity`.
    Activity { seq: u64 },
    /// This worker's link to its coordinator changed; reread `coordinator_status`.
    Coordinator,
    /// On a coordinator: a worker enrolled, linked, went unreachable, or was
    /// removed; reread `list_workers`.
    Workers,
    /// The message log has something new, on a coordinator the copy of worker `worker`'s;
    /// read it on with `chat_log_changes`.
    ChatLog {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        worker: String,
    },
    /// A group chat was made, changed or deleted; reread `group_list`.
    Groups,
    /// Supervised plugins only (topic `agent_lifecycle`): an agent's process
    /// appeared in the worker's scan, launched by it or found running. Comes
    /// for every running agent when a plugin subscribes.
    AgentStarted(AgentLifecycle),
    /// Supervised plugins only (topic `agent_lifecycle`): an agent's process
    /// left the scan.
    AgentExited(AgentLifecycle),
    /// Events were dropped for this subscriber; reread everything.
    Resync,
}

/// An agent process as `agent_started` and `agent_exited` tell of it: the
/// process (`pid` and `start_time`, its start in clock ticks since boot, as
/// `/proc/PID/stat` gives it), its keys, harness, folder, project, and the
/// terminal server it shows in (empty outside every terminal).
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct AgentLifecycle {
    pub pid: u32,
    pub start_time: String,
    pub process_key: String,
    pub conversation_key: String,
    pub provider: String,
    pub cwd: String,
    pub project: String,
    pub terminal: String,
}

impl Event {
    pub fn topic(&self) -> Topic {
        match self {
            Self::Agents => Topic::Agents,
            Self::Transcript { .. } | Self::PersonNotes { .. } => Topic::Transcripts,
            Self::History => Topic::History,
            Self::Deletions => Topic::Deletions,
            Self::Tasks => Topic::Tasks,
            Self::Dictation => Topic::Dictation,
            Self::Notifications => Topic::Notifications,
            Self::Alerts => Topic::Alerts,
            Self::Live => Topic::Live,
            Self::Canvas => Topic::Canvas,
            Self::Projects => Topic::Projects,
            Self::Teams => Topic::Teams,
            Self::Order => Topic::Order,
            Self::Pins => Topic::Pins,
            Self::ListOrder => Topic::ListOrder,
            Self::Actions => Topic::Actions,
            Self::Prompts => Topic::Prompts,
            Self::Schedules => Topic::Schedules,
            Self::Sandboxes => Topic::Sandboxes,
            Self::ProjectFiles => Topic::ProjectFiles,
            Self::People => Topic::People,
            Self::Shares => Topic::Shares,
            Self::Sharing => Topic::Sharing,
            Self::Jobs => Topic::Jobs,
            Self::ProxyTargets => Topic::Proxy,
            Self::ExposeTargets => Topic::Expose,
            Self::Ui { .. } => Topic::Ui,
            Self::UiCall { .. } | Self::UiWanted { .. } => Topic::UiCalls,
            Self::HostCall { .. } | Self::HostCallEnded { .. } => Topic::HostCalls,
            Self::Services => Topic::Services,
            Self::ServiceCall { .. } | Self::ServiceCancelled { .. } => Topic::ServiceCalls,
            Self::Notes => Topic::Notes,
            Self::Choosers | Self::FocusMaster { .. } => Topic::Choosers,
            Self::Secrets { .. } => Topic::Secrets,
            Self::Harnesses => Topic::Harnesses,
            Self::Activity { .. } => Topic::Activity,
            Self::Coordinator => Topic::Coordinator,
            Self::Workers => Topic::Workers,
            Self::ChatLog { .. } => Topic::ChatLog,
            Self::Groups => Topic::Groups,
            Self::AgentStarted(_) | Self::AgentExited(_) => Topic::AgentLifecycle,
            Self::Resync => Topic::Resync,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    Agents,
    Transcripts,
    History,
    Deletions,
    Tasks,
    Dictation,
    Notifications,
    Alerts,
    Live,
    Canvas,
    Projects,
    Teams,
    Order,
    Pins,
    ListOrder,
    Actions,
    Prompts,
    Schedules,
    Sandboxes,
    ProjectFiles,
    People,
    Shares,
    Sharing,
    Jobs,
    Proxy,
    Expose,
    Ui,
    UiCalls,
    HostCalls,
    Services,
    ServiceCalls,
    Notes,
    Choosers,
    Secrets,
    Harnesses,
    Activity,
    Coordinator,
    Workers,
    ChatLog,
    Groups,
    AgentLifecycle,
    Resync,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub plugin: String,
    pub protocol: u32,
}

/// What a worker runs: its package version, the commit `install.sh` built it
/// from (none for another build), and a hash of its executable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BuildInfo {
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub build: String,
}

/// `hello`'s answer, read leniently: a field a client cannot read is left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Welcome {
    pub protocol: u32,
    /// The tmux server this socket controls.
    pub tmux_socket: PathBuf,
    /// What the worker runs.
    #[serde(default, flatten)]
    pub build: BuildInfo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subscribe {
    pub topics: Vec<Topic>,
}

impl Frame {
    /// The response to request `id`: its result, or its error with every
    /// cause. One over the frame limit is the error `too_large` instead, so
    /// the caller gets an answer rather than a dropped connection.
    pub fn response(id: u64, result: Result<Value>, too_large: &str) -> Self {
        let frame = match result {
            Ok(result) => Self::Response {
                id,
                result: Some(result),
                error: None,
            },
            Err(error) => Self::Response {
                id,
                result: None,
                error: Some(format!("{error:#}")),
            },
        };
        if serde_json::to_vec(&frame).map_or(true, |line| line.len() >= MAX_FRAME) {
            return Self::Response {
                id,
                result: None,
                error: Some(too_large.into()),
            };
        }
        frame
    }
}

/// Write one response frame in a single serialization pass using `buf`.
pub fn write_response(
    writer: &mut impl Write,
    buf: &mut Vec<u8>,
    id: u64,
    result: Result<Value>,
    too_large: &str,
) -> Result<()> {
    buf.clear();
    let frame = match result {
        Ok(result) => Frame::Response {
            id,
            result: Some(result),
            error: None,
        },
        Err(error) => Frame::Response {
            id,
            result: None,
            error: Some(format!("{error:#}")),
        },
    };
    if serde_json::to_writer(&mut *buf, &frame).is_err() || buf.len() >= MAX_FRAME {
        buf.clear();
        let fallback = Frame::Response {
            id,
            result: None,
            error: Some(too_large.into()),
        };
        serde_json::to_writer(&mut *buf, &fallback)?;
        ensure!(buf.len() < MAX_FRAME, "Control frame is too large");
    }
    buf.push(b'\n');
    writer.write_all(buf)?;
    writer.flush()?;
    Ok(())
}

/// Write a pre-serialized JSON `result` payload in a single pass using `buf`.
pub fn write_raw_response(
    writer: &mut impl Write,
    buf: &mut Vec<u8>,
    id: u64,
    raw_result: &str,
    too_large: &str,
) -> Result<()> {
    buf.clear();
    // Its length is known: one allocation, not a doubling series of them.
    buf.reserve(raw_result.len() + 64);
    write!(
        buf,
        r#"{{"type":"response","id":{id},"result":{raw_result},"error":null}}"#
    )?;
    if buf.len() >= MAX_FRAME {
        return write_response(
            writer,
            buf,
            id,
            Err(anyhow::anyhow!("{too_large}")),
            too_large,
        );
    }
    buf.push(b'\n');
    writer.write_all(buf)?;
    writer.flush()?;
    Ok(())
}

/// Write one frame followed by a newline.
pub fn write_frame(writer: &mut impl Write, frame: &Frame) -> Result<()> {
    let mut line = serde_json::to_vec(frame)?;
    ensure!(line.len() < MAX_FRAME, "Control frame is too large");
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()?;
    Ok(())
}

/// Read one frame. `Ok(None)` is a clean end of stream between frames.
pub fn read_frame<R: BufRead>(reader: &mut R) -> Result<Option<Frame>> {
    read_frame_within(reader, MAX_FRAME)
}

/// Read one frame of at most `limit` bytes.
pub fn read_frame_within<R: BufRead>(reader: &mut R, limit: usize) -> Result<Option<Frame>> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    ensure!(line.len() <= limit, "Control frame is too large");
    ensure!(line.ends_with(b"\n"), "Control stream ended inside a frame");
    Ok(Some(
        serde_json::from_slice(&line).context("Invalid control frame")?,
    ))
}

/// The control socket of the worker of `state` whose runtime folder is
/// `runtime`, as that worker names it.
pub fn socket_path_in(runtime: &std::path::Path, state: &std::path::Path) -> PathBuf {
    runtime
        .join("vendetta/control")
        .join(format!("{}.sock", state_key(state)))
}

/// A short name for state root `state` in the runtime folder, which every
/// state root of the user shares: FNV-1a keeps a socket's path short enough
/// for sockaddr_un.
pub fn state_key(state: &std::path::Path) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in state.as_os_str().as_encoded_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn frames_round_trip_as_single_lines() {
        let frames = [
            Frame::Request {
                id: 1,
                method: "send_message".into(),
                params: json!({"id":"a1","text":"line\nbreak"}),
            },
            Frame::Response {
                id: 1,
                result: Some(json!({"submitted":true})),
                error: None,
            },
            Frame::Response {
                id: 2,
                result: None,
                error: Some("Unknown agent".into()),
            },
            Frame::Event {
                seq: 7,
                event: Event::Transcript {
                    process_key: "k".into(),
                },
            },
        ];
        let mut bytes = Vec::new();
        for frame in &frames {
            write_frame(&mut bytes, frame).unwrap();
        }
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 4);
        let mut reader = Cursor::new(bytes);
        for frame in &frames {
            assert_eq!(read_frame(&mut reader).unwrap().as_ref(), Some(frame));
        }
        assert_eq!(read_frame(&mut reader).unwrap(), None);
    }

    #[test]
    fn truncated_unknown_and_oversized_frames_fail() {
        assert!(read_frame(&mut Cursor::new(b"{\"type\":\"event\"".to_vec())).is_err());
        assert!(read_frame(&mut Cursor::new(b"{\"type\":\"other\"}\n".to_vec())).is_err());
        let mut huge = vec![b' '; MAX_FRAME + 2];
        *huge.last_mut().unwrap() = b'\n';
        assert!(read_frame(&mut Cursor::new(huge)).is_err());
    }

    #[test]
    fn event_json_is_tagged_by_kind() {
        let frame = Frame::Event {
            seq: 3,
            event: Event::Agents,
        };
        assert_eq!(
            serde_json::to_value(&frame).unwrap(),
            json!({"type":"event","seq":3,"event":{"kind":"agents"}})
        );
    }

    #[test]
    fn lifecycle_events_carry_the_agent_flat_beside_their_kind() {
        let agent = AgentLifecycle {
            pid: 42,
            start_time: "1234".into(),
            process_key: "p".into(),
            provider: "codex".into(),
            ..AgentLifecycle::default()
        };
        let event = Event::AgentStarted(agent.clone());
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["kind"], "agent_started");
        assert_eq!(value["pid"], 42);
        assert_eq!(value["start_time"], "1234");
        assert_eq!(serde_json::from_value::<Event>(value).unwrap(), event);
        assert_eq!(Event::AgentExited(agent).topic(), Topic::AgentLifecycle);
        assert_eq!(
            serde_json::to_value(Topic::AgentLifecycle).unwrap(),
            "agent_lifecycle"
        );
    }
}
