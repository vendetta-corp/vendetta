//! The app protocol as a JSON Schema document (docs/app-protocol.md, "Schema"):
//! every wire type, and the frames a client sends, each with the type it is read
//! as where one is. `vendetta api schema --app` prints it, and
//! `docs/schema/app.schema.json` is it; `schema_file_is_current` keeps it so.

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
    Sender, Kind, TextFormat, Outcome, Receipt, TopicState, ButtonRole, Button, BlobRef,
    Subtitle, SubtitleRole, CueEdit, Mark, PageMark, PageMarkShown, MarkRect, MarkStroke,
    QuestionOption, Question, Answerable, AnswerBy, UnanswerableReason, Answered, AnsweredItem,
    PlanStatus, ApprovalDecision, Approval, SecretAccess, SecretScope, SecretRequester,
    SecretItem, SecretVault, SecretSave, SecretChoice, SecretState, SecretDecision, SecretCard,
    Progress, ProgressSummary, ProgressPhase, ProgressItem, ProgressChangeKind, ProgressChange,
    ProgressUpdate, AgentProgress, ProgressItemRef, ProgressItemTarget, Message, Note,
    NotePerson, Spoken, ProgressDelta, GetMessage, MessageCopy, Origin, OriginVia,
    OriginViaKind, OriginKind, Ref, Timer, TimerState, AlertSound, Group, PeerState, SharedFrom,
    ShareTo, Share, ReceivedShare, Shares, Person, Job, JobKind, JobState, PeopleOverview,
    OverviewMe, MyProject, SharedWith, EveryoneSharing, HostSharing, SharingAvailable,
    AdminSharing, PersonStatus, OverviewPerson, PersonSetup, PersonProject, AddressState,
    Address, AddressFix, FixStep, SharingKind, SharingSource, SharingState, SharingItem,
    LoginSource, SharingLogin, Connect, SharingSetResult, SharingLoginResult, SharingEntry,
    SourcesPlugin, SourceState, SharingSources, SourceItem, SharingSearch, SearchItem,
    ProviderIcon, ProviderState, ProviderFlow, ProviderItem, ContainerProject, ContainerBox,
    ContainerState, ContainerOrigin, MachineState, Declared, ProjectFile, PendingItem,
    FileSchedule, ProjectFileState, DeclaredAgent, DeclaredState, TopicWorker, AgentMachine,
    Refusal, Topic, TopicBackground, Pin, HomePin, Home, ToolCall, Subagent, SubagentStatus,
    Avatar, QueueItem, Queue, Features, Harness, HarnessLogo, Harnesses, Snapshot,
    WorkerAddress, WorkerState, Older, OlderResult, Welcome, HistoryEntry, ProjectChoices,
    ProjectChoice, ProjectPlace, ProjectRefusal, ProjectCheckout, StaleBuild, TopicCheckout,
    LaunchChoice, LaunchProvider, LaunchModel, AgentChoiceChange, TeamChoices, UploadKind,
    Upload, UploadStart, UploadChunk, UploadCancel, UploadStatus, CreatedAgent, RetriedStart,
    StartPhase, Start, LaunchOptions, OverviewAgent, OverviewMessage, OverviewTask,
    ProjectColors, ProjectColor, TodoProgress,
}

/// A frame by its `type`, and the wire type it is read or written as.
type Frame = (&'static str, Option<fn(&mut SchemaGenerator) -> Value>);

fn of<T: JsonSchema>() -> Option<fn(&mut SchemaGenerator) -> Value> {
    Some(|generator| generator.subschema_for::<T>().to_value())
}

/// What a client sends: authentication first, then requests. Those without a
/// wire type are described in docs/app-protocol.md alone.
pub const REQUESTS: &[&str] = &[
    "pair",
    "hello",
    "agents",
    "command",
    "fetch",
    "get_message",
    "jobs",
    "live",
    "media",
    "narrate",
    "notes",
    "older",
    "page",
    "people",
    "ping",
    "presence",
    "press",
    "projects",
    "push_token",
    "queue",
    "read",
    "schedule",
    "send",
    "shares",
    "sharing",
    "task",
    "tasks",
    "timer",
    "transcribe",
    "ui_action",
    "ui_close",
    "ui_open",
    "upload_cancel",
    "upload_chunk",
    "upload_start",
    "web_push_subscribe",
    "web_push_unsubscribe",
];

fn requests() -> Vec<Frame> {
    REQUESTS
        .iter()
        .map(|name| {
            let typed = match *name {
                "get_message" => of::<GetMessage>(),
                "older" => of::<Older>(),
                "upload_start" => of::<UploadStart>(),
                "upload_chunk" => of::<UploadChunk>(),
                "upload_cancel" => of::<UploadCancel>(),
                _ => None,
            };
            (*name, typed)
        })
        .collect()
}

/// Frames the server sends that a wire type carries whole.
fn replies() -> Vec<Frame> {
    vec![
        ("snapshot", of::<Snapshot>()),
        ("welcome", of::<Welcome>()),
        ("older_result", of::<OlderResult>()),
        ("message_copy", of::<MessageCopy>()),
        ("upload_status", of::<UploadStatus>()),
    ]
}

fn frames(generator: &mut SchemaGenerator, frames: Vec<Frame>) -> Vec<Value> {
    frames
        .into_iter()
        .map(|(name, typed)| {
            let tag = json!({
                "type": "object",
                "properties": {"type": {"const": name}},
                "required": ["type"],
            });
            match typed {
                Some(schema) => json!({"title": name, "allOf": [tag, schema(generator)]}),
                None => json!({
                    "title": name,
                    "allOf": [tag],
                    "description": "Fields: docs/app-protocol.md. Not typed yet.",
                    "x-typed": false,
                }),
            }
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
        "description": "Frames of the app transport's WebSocket, /v1: JSON objects tagged by type, 2 KiB or more sent deflated as binary. A frame the client sends is one of oneOf; x-replies are the server's frames a wire type carries whole; $defs holds every wire type.",
        "oneOf": requests,
        "x-replies": replies,
        "$defs": defs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every wire type is in `$defs`.
    #[test]
    fn every_wire_type_is_defined() {
        let declared: Vec<&str> = include_str!("lib.rs")
            .lines()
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
        let document = document();
        for name in TYPES {
            assert!(
                document["$defs"][name].is_object(),
                "{name} is not in $defs"
            );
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
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/schema/app.schema.json");
        let expected = format!("{}\n", serde_json::to_string_pretty(&document()).unwrap());
        if std::env::var_os("UPDATE_SCHEMA").is_some() {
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
