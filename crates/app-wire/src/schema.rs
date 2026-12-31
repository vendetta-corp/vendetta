//! The app protocol as a JSON Schema document (docs/app-protocol.md, "Schema"):
//! every wire type, the frames a client sends, each with the type it is read
//! as, and the frames the server answers with. `vendetta api schema --app` prints it, and
//! `docs/schema/app.schema.json` is it; `schema_file_is_current` keeps it so.
//! Rules and checks: docs/dev/schema.md.

use crate::*;
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Map, Value, json};

/// Every wire type, by name, for the document's `$defs`.
macro_rules! wire_types {
    ($($name:ident,)*) => {
        /// The wire types' names.
        pub const TYPES: &[&str] = &[$(stringify!($name)),*];

        fn define(generator: &mut SchemaGenerator) {
            $(generator.subschema_for::<$name>();)*
        }
    };
}

wire_types! {
    Sender, Kind, TextFormat, Outcome, Receipt, TopicState, ButtonRole, Button, BlobRef, Subtitle,
    SubtitleRole, CueEdit, Mark, PageMark, PageMarkShown, MarkRect, MarkStroke, QuestionOption,
    Question, Answerable, AnswerBy, UnanswerableReason, Answered, AnsweredItem, PlanStatus,
    ApprovalDecision, AlwaysAllow, Approval, SecretAccess, SecretText, SecretAsk, SecretChange,
    SecretConfirm, SecretScope, SecretRequester, SecretItem, SecretVault, SecretSave, SecretChoice, SecretState,
    SecretDecision, SecretCard, Progress, ProgressSummary, ProgressPhase, ProgressItem,
    ProgressChangeKind, ProgressChange, ProgressUpdate, AgentProgress, ProgressItemRef,
    ProgressItemTarget, Message, Note, NotePerson, Spoken, ProgressDelta, TopicLacks,
    GetMessage, MessageReceipt, MessageCopy, NoticeTarget, Notice, Origin, OriginVia, OriginViaKind,
    OriginKind, Ref,
    Timer, TimerState, AlertSound, Group, PeerState, SharedFrom, ShareTo,
    LoginSource, LoginProvider, AgentLogin, LaunchLogin, PlacementVerdict, DeniedLogin,
    SandboxState, Declared, ProjectFile, PendingItem, FileSchedule, ProjectFileState,
    DeclaredAgent, DeclaredState, TopicWorker, AgentSandbox, Refusal, Topic, PullState, TopicPull, TopicGit, SettledWhy, Settled, TopicMember, TopicBackground, Pin,
    ToolCall, DeletionState, TopicDeletion, EditStatus, EditFile, LiveEdit, ToolStatus, ToolDetailRequest, FieldStyle, ToolField, ToolDetail,
    ToolDetailResult, AgentJobKind, AgentJob, JobDetail, AgentJobs, AgentJobsRequest, AgentJobsResult, PartKind, Part, WorkKind, WorkCount, ToolRun, Subagent, SubagentStatus, Avatar, QueueItem, Queue, Features, VoiceCallPhase,
    VoiceCallEnd, VoiceCallStart, VoiceCallStarted, VoiceCall, VoiceCallFocus, VoiceCallProvider,
    VoiceCallStop, Harness, HarnessLogo, Harnesses, Snapshot, ChatList, ListSection, ListRow,
    ListBand, Pinned, WorkerAddress, WorkerState, Older, OlderResult, Welcome, LinkedChat, HistoryEntry,
    ProjectChoices, RunKind, ProjectChoice, ProjectPlace, PlaceKind, ProjectRefusal, ProjectCheckout,
    StaleBuild, TopicCheckout, LaunchChoice, LaunchProvider, LaunchModel, StartDefault, AgentChoiceChange,
    TeamChoices, TeamUpdates, UploadKind, Upload, UploadStart, UploadChunk, UploadCancel, UploadStatus,
    CreatedAgent, RetriedStart, StartPhase, Start, LaunchOptions, OverviewAgent, OverviewMessage,
    OverviewTask, ProjectColors, ProjectColor, TodoProgress,
    LogPlace, LogEpoch, LogComputer, LogComputers, LogChat, LogChats, LogRow, LogDecision,
    ChatInLog, ChatLine, LogFile, LogPage, LogChanges, LogFilePart,
    TopicGroup, GroupMember, GroupPerson, GroupAsk, InGroup, GroupFile, GroupPeople, GroupInvite,
}

/// A frame by its `type`, and the wire type it is read or written as.
type Frame = (&'static str, fn(&mut SchemaGenerator) -> Value);

fn of<T: JsonSchema>() -> fn(&mut SchemaGenerator) -> Value {
    |generator| generator.subschema_for::<T>().to_value()
}

/// What a client sends: authentication first, then requests.
pub const REQUESTS: &[&str] = &[
    "pair",
    "hello",
    "agent_jobs",
    "agents",
    "command",
    "fetch",
    "get_message",
    "live",
    "live_diffs",
    "live_text",
    "log",
    "media",
    "narrate",
    "notes",
    "older",
    "tool_detail",
    "page",
    "ping",
    "presence",
    "press",
    "projects",
    "push_token",
    "queue",
    "read",
    "schedule",
    "send",
    "task",
    "tasks",
    "timer",
    "transcribe",
    "ui_action",
    "ui_close",
    "ui_keys",
    "ui_open",
    "upload_cancel",
    "upload_chunk",
    "upload_start",
    "voice_focus",
    "voice_provider",
    "voice_start",
    "voice_stop",
    "web_push_subscribe",
    "web_push_unsubscribe",
];

/// The type a request frame is read as.
fn request(name: &str) -> Option<fn(&mut SchemaGenerator) -> Value> {
    Some(match name {
        "pair" => of::<Pair>(),
        "hello" => of::<Hello>(),
        "ping" | "tasks" | "web_push_unsubscribe" => of::<Bare>(),
        "get_message" => of::<GetMessage>(),
        "older" => of::<Older>(),
        "tool_detail" => of::<ToolDetailRequest>(),
        "agent_jobs" => of::<AgentJobsRequest>(),
        "send" => of::<SendRequest>(),
        "upload_start" => of::<UploadStart>(),
        "upload_chunk" => of::<UploadChunk>(),
        "upload_cancel" => of::<UploadCancel>(),
        "press" => of::<Press>(),
        "read" => of::<ReadRequest>(),
        "fetch" => of::<Fetch>(),
        "media" => of::<MediaRequest>(),
        "command" => of::<CommandMode>(),
        "presence" => of::<Presence>(),
        "live_diffs" => of::<LiveDiffs>(),
        "live_text" => of::<LiveText>(),
        "push_token" => of::<PushToken>(),
        "live" => of::<Live>(),
        "web_push_subscribe" => of::<WebPushSubscribe>(),
        "narrate" => of::<Narrate>(),
        "transcribe" => of::<Transcribe>(),
        "queue" => of::<QueueEdit>(),
        "timer" => of::<TimerRequest>(),
        "page" => of::<PageRequest>(),
        "ui_open" => of::<UiOpen>(),
        "ui_close" => of::<UiClose>(),
        "ui_keys" => of::<UiKeys>(),
        "ui_action" => of::<UiAction>(),
        "notes" => of::<NotesRequest>(),
        "log" => of::<LogRequest>(),
        "voice_start" => of::<VoiceCallStart>(),
        "voice_focus" => of::<VoiceCallFocus>(),
        "voice_provider" => of::<VoiceCallProvider>(),
        "voice_stop" => of::<VoiceCallStop>(),
        "agents" | "schedule" | "task" | "projects" => of::<ActionRequest>(),
        _ => return None,
    })
}

fn requests() -> Vec<Frame> {
    REQUESTS
        .iter()
        .map(|name| {
            let typed = request(name).unwrap_or_else(|| panic!("{name} has no wire type"));
            (*name, typed)
        })
        .collect()
}

/// Frames the server sends in reply to a request, and the welcome or
/// snapshot that opens a connection.
fn replies() -> Vec<Frame> {
    vec![
        ("paired", of::<Paired>()),
        ("error", of::<ErrorFrame>()),
        ("snapshot", of::<Snapshot>()),
        ("welcome", of::<Welcome>()),
        ("pong", of::<Bare>()),
        ("message_copy", of::<MessageCopy>()),
        ("older_result", of::<OlderResult>()),
        ("tool_detail_result", of::<ToolDetailResult>()),
        ("agent_jobs_result", of::<AgentJobsResult>()),
        ("sent", of::<Sent>()),
        ("send_failed", of::<SendFailed>()),
        ("upload_status", of::<UploadStatus>()),
        ("blob", of::<Blob>()),
        ("media_result", of::<MediaResult>()),
        ("push_registered", of::<Bare>()),
        ("live_registered", of::<LiveRegistered>()),
        ("reply_text", of::<ReplyText>()),
        ("web_push_registered", of::<Bare>()),
        ("web_push_unregistered", of::<Bare>()),
        ("tasks", of::<TaskList>()),
        ("narration_part", of::<NarrationPart>()),
        ("narration_result", of::<NarrationResult>()),
        ("transcribe_result", of::<TranscribeResult>()),
        ("queue_result", of::<QueueResult>()),
        ("timer_result", of::<TimerResult>()),
        ("page_result", of::<PageResult>()),
        ("ui_page", of::<UiPage>()),
        ("ui_action_result", of::<UiActionResult>()),
        ("agents_result", of::<ActionResult>()),
        ("schedule_result", of::<ActionResult>()),
        ("task_result", of::<ActionResult>()),
        ("projects_result", of::<ActionResult>()),
        ("notes_result", of::<ActionResult>()),
        ("log_result", of::<ActionResult>()),
        ("voice_started", of::<VoiceCallStarted>()),
    ]
}

fn frames(generator: &mut SchemaGenerator, frames: Vec<Frame>) -> Vec<Value> {
    frames
        .into_iter()
        .map(|(name, schema)| {
            let tag = json!({
                "type": "object",
                "properties": {"type": {"const": name}},
                "required": ["type"],
            });
            json!({"title": name, "allOf": [tag, schema(generator)]})
        })
        .collect()
}

/// The document.
pub fn document() -> Value {
    let mut generator = SchemaSettings::draft2020_12().into_generator();
    define(&mut generator);
    let requests = frames(&mut generator, requests());
    let replies = frames(&mut generator, replies());
    let defs: Map<String, Value> = generator.take_definitions(true).into_iter().collect();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://docs.vendetta.sh/schema/app.schema.json",
        "title": "Vendetta app protocol",
        "description": "Frames of the app transport's WebSocket, /v1: JSON objects tagged by type, 2 KiB or more sent deflated as binary. A frame the client sends is one of oneOf; x-replies are the frames the server answers with; $defs holds every wire type.",
        "oneOf": requests,
        "x-replies": replies,
        "$defs": defs,
    })
}

/// A schema document as its file holds it: the containers at `expand`
/// (`""` the document, `a/b` a member's member) one child per line, all else
/// on that child's line, so a file stays small and a change touches the lines
/// of what changed.
pub fn text(document: &Value, expand: &[&str]) -> String {
    fn write(value: &Value, path: &str, expand: &[&str], indent: usize, out: &mut String) {
        let compact = |value: &Value| serde_json::to_string(value).unwrap_or_default();
        if !expand.contains(&path) {
            out.push_str(&compact(value));
            return;
        }
        let pad = "  ".repeat(indent + 1);
        let child = |key: &str| {
            if path.is_empty() {
                key.to_owned()
            } else {
                format!("{path}/{key}")
            }
        };
        match value {
            Value::Object(map) if !map.is_empty() => {
                out.push_str("{\n");
                for (index, (key, item)) in map.iter().enumerate() {
                    out.push_str(&format!("{pad}{}: ", compact(&Value::from(key.as_str()))));
                    write(item, &child(key), expand, indent + 1, out);
                    out.push_str(if index + 1 < map.len() { ",\n" } else { "\n" });
                }
                out.push_str(&format!("{}}}", "  ".repeat(indent)));
            }
            Value::Array(items) if !items.is_empty() => {
                out.push_str("[\n");
                for (index, item) in items.iter().enumerate() {
                    out.push_str(&pad);
                    write(item, &child("*"), expand, indent + 1, out);
                    out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
                }
                out.push_str(&format!("{}]", "  ".repeat(indent)));
            }
            _ => out.push_str(&compact(value)),
        }
    }
    let mut out = String::new();
    write(document, "", expand, 0, &mut out);
    out.push('\n');
    out
}

/// What [`text`] lays out one per line in this document.
pub const EXPAND: &[&str] = &["", "oneOf", "x-replies", "$defs"];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every wire type is in `$defs`.
    #[test]
    fn every_wire_type_is_defined() {
        let declared: Vec<&str> = crate::WIRE_SOURCES
            .iter()
            .flat_map(|(_, source)| source.lines())
            .filter_map(|line| {
                line.strip_prefix("pub struct ")
                    .or_else(|| line.strip_prefix("pub enum "))
            })
            .filter_map(|rest| rest.split([' ', '(', '<', '{']).next())
            .collect();
        assert_eq!(
            declared, TYPES,
            "wire_types! in schema.rs lists every wire type in order"
        );
        let frames: Vec<&str> = include_str!("frames.rs")
            .lines()
            .filter_map(|line| {
                line.strip_prefix("pub struct ")
                    .or_else(|| line.strip_prefix("pub enum "))
            })
            .filter_map(|rest| rest.split([' ', '(', '<', '{']).next())
            .collect();
        let document = document();
        for name in TYPES.iter().chain(&frames) {
            assert!(
                document["$defs"][name].is_object(),
                "{name} is not in $defs"
            );
        }
    }

    /// Every request is read as a wire type.
    #[test]
    fn every_request_is_typed() {
        for name in REQUESTS {
            assert!(request(name).is_some(), "{name} has no wire type");
        }
    }

    /// Every request is in docs/app-protocol.md.
    #[test]
    fn every_request_is_documented() {
        let docs = include_str!("../../../docs/app-protocol.md");
        for name in REQUESTS {
            assert!(
                docs.contains(&format!("`{name} "))
                    || docs.contains(&format!("`{name}`"))
                    || docs.contains(&format!("\"type\":\"{name}\"")),
                "{name} is not in docs/app-protocol.md"
            );
        }
    }

    /// docs/schema/app.schema.json is this document; `UPDATE_SCHEMA=1` rewrites it.
    #[test]
    fn schema_file_is_current() {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../docs/schema/app.schema.json");
        let expected = text(&document(), EXPAND);
        if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &expected).unwrap();
        }
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            current == expected,
            "{} is stale; run UPDATE_SCHEMA=1 cargo test -p vendetta-app-wire schema",
            path.display()
        );
    }
}
