//! Services a plugin serves (docs/protocol.md, "Services"): named methods the
//! worker, other plugins, the chooser, and agents call through the worker,
//! which checks who may call each and carries the call to the plugin.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// A call's deadline when its method names none.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(10);
/// The longest deadline a method may declare: a half-hour recording's
/// transcription, which has ten minutes, with room for its upload.
pub const MAX_DEADLINE: Duration = Duration::from_secs(900);
/// A call's arguments when its method names no bound: 64 KiB of JSON.
pub const DEFAULT_ARGS: usize = 64 * 1024;
/// A result when its method names no bound: 1 MiB of JSON.
pub const DEFAULT_RESULT: usize = 1024 * 1024;
/// The largest arguments or result a method may declare: 32 MiB of bytes
/// as base64, with room for the JSON around them.
pub const MAX_PAYLOAD: usize = 48 * 1024 * 1024;
/// Calls of one method in flight at once when it names no bound.
pub const DEFAULT_CALLS: usize = 4;
pub const MAX_CALLS: usize = 16;
pub const MAX_SERVICES: usize = 8;
pub const MAX_METHODS: usize = 32;
/// The change events a plugin may raise for a service it serves, by kind.
pub const RAISABLE_EVENTS: [&str; 1] = ["tasks"];
/// The largest `args` a person sends the admin's copy of a method: it fits
/// an instance link's 24 MiB frame.
pub const MAX_PEOPLE_ARGS: usize = 23 * 1024 * 1024;
/// The speech service (`vendetta-speech`): transcription and narration
/// (docs/protocol.md, "Speech").
pub const SPEECH: &str = "speech";
/// The most limits one method may declare.
pub const MAX_LIMITS: usize = 8;

/// Methods the worker looks for by name in every service, whichever plugin
/// serves them (docs/protocol.md, "Methods the worker asks for").
/// `endpoint {}`: the app endpoint the plugin runs, an [`Endpoint`] or null.
pub const ENDPOINT: &str = "endpoint";
/// `bound_topics {conversation_key, process_key?}`: `{topics: [BoundTopic]}`,
/// the chats bound to that exact conversation and process; without a
/// `process_key`, to that conversation under any process.
pub const BOUND_TOPICS: &str = "bound_topics";
/// `pair {}`, owner-only, in the service of a plugin that serves the apps: a
/// new pairing code, `{code, url, public_url, expires_ms}`, as `vendetta app
/// pair --json` makes; `url` is the loopback `ws://HOST:PORT/v1` a client on
/// this host reaches.
pub const PAIR: &str = "pair";
/// `ended_chats {}`, owner-only, in the service of a plugin that serves the
/// apps: `{chats: [EndedChat]}`, the exited chats its chat list holds, in list
/// order, at most [`MAX_ENDED_CHATS`].
pub const ENDED_CHATS: &str = "ended_chats";
pub const MAX_ENDED_CHATS: usize = 2000;
/// The methods of the chat plugins' services that are the owner's alone: of
/// plugins, only one that speaks for the owner may call them.
pub const OF_THE_OWNER: &[&str] = &[
    BOUND_TOPICS,
    "delete_start",
    ENDED_CHATS,
    ENDPOINT,
    PAIR,
    "starts",
];

/// `app_chats {}`, for the worker alone, in the service of a plugin that serves the apps:
/// `{chats: [AppChat]}`, its chats that have a conversation, for the message log's check.
pub const APP_CHATS: &str = "app_chats";

/// A chat of the app and its conversation ([`APP_CHATS`]), whatever worker it runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppChat {
    pub topic: String,
    pub conversation_key: String,
    pub history: AppHistory,
}

/// A chat's earlier messages in the app ([`AppChat`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppHistory {
    #[default]
    Shown,
    /// They have their turn yet: chats nobody opened are read one at a time.
    Waits,
    /// They could not be read, or an app opened the chat and waits for them.
    Lacks,
}

/// An exited chat the apps list ([`ENDED_CHATS`]), whatever its age or worker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedChat {
    pub conversation_key: String,
    pub title: String,
    /// Its project as the list titles it, and that project's record.
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// The fleet worker it ran on, when not this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// An app endpoint a plugin runs: where it listens and the address it gives
/// devices, which the worker may move ([`ENDPOINT`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    /// `HOST:PORT`, a loopback address.
    pub listen: String,
    /// `wss://HOST[:PORT]/PATH`.
    pub public_url: String,
    /// The web app at an address of its own, where links to this endpoint open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_address: Option<String>,
}

impl Endpoint {
    pub fn port(&self) -> Option<u16> {
        self.listen.rsplit(':').next()?.parse().ok()
    }
}

/// A chat bound to a conversation, as [`BOUND_TOPICS`] answers it: the
/// [`crate::TopicRef`] a deletion carries, where it lives, and its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundTopic {
    pub account: String,
    pub owner: String,
    pub destination: crate::Destination,
    /// Where it lives, such as `telegram`: shown, never compared.
    pub platform: String,
    /// Its name as the owner knows it, without status marks.
    pub name: String,
    /// The process it is bound to.
    pub process_key: String,
    /// The service that answered, which the worker sets, never the plugin.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,
}

/// Who may call a method. The worker itself may always call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallerKind {
    /// The worker, in its own process: voice for people, its own features.
    Worker,
    /// Plugins the worker supervises.
    Plugin,
    /// The owner: a process of this user's with no agent among it and its
    /// ancestors, as the chooser or a shell.
    Owner,
    /// The configured Master's process or one of its descendants.
    Master,
    /// Any process of this user's, agents and the CLI included.
    Any,
}

/// One method of a service, as its plugin declares it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodDeclaration {
    pub name: String,
    /// Who may call it, besides the worker; none means only the worker.
    #[serde(default)]
    pub callers: Vec<CallerKind>,
    /// How long a call waits for the plugin's answer, at most `MAX_DEADLINE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// The largest `args` it takes, as JSON bytes, at most `MAX_PAYLOAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_args: Option<usize>,
    /// The largest `result` it answers, as JSON bytes, at most `MAX_PAYLOAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_result: Option<usize>,
    /// Calls of it in flight at once, at most `MAX_CALLS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_calls: Option<usize>,
    /// People the admin gives its services may call the admin's copy of it,
    /// within these bounds; none means only this worker's callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub people: Option<PeopleDeclaration>,
    /// The method's own bounds on what it takes, by name, such as the
    /// longest recording it transcribes, for callers to read; the worker
    /// checks only their shape (at most `MAX_LIMITS`, names in snake_case).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub limits: std::collections::BTreeMap<String, u64>,
    /// Which other workers may call this worker's copy (`service_call` `at`);
    /// none means no other worker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote: Vec<Remote>,
    /// Another computer's copy fills in each top-level field this one leaves
    /// null, false, or out: for what a service offers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fill: bool,
    /// Field name carrying a session id in `args` and `result`: calls with
    /// this key stay on the computer whose call returned it, never failing over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    /// With `session_key`: this method ends the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_end: bool,
}

/// A worker that may call another's copy of a method, one way only: a host
/// into its sandboxes, the admin into a person's worker. Never sideways.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Remote {
    /// The host worker of the sandbox this worker runs in; the plugin sees
    /// the call as the worker's, `on_behalf` [`ON_BEHALF_HOST`].
    Host,
    /// The admin's worker, calling a person's; `on_behalf` [`ON_BEHALF_ADMIN`].
    Admin,
}

/// `on_behalf` of a call a sandbox's host made.
pub const ON_BEHALF_HOST: &str = "host";
/// `on_behalf` of a call the admin's worker made into a person's.
pub const ON_BEHALF_ADMIN: &str = "admin";

/// Where a `service_call` goes when not to this worker's own plugins:
/// `{"sandbox": NAME}`, `{"sandboxes": "all"}`, or `{"person": NAME}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum At {
    Sandbox(String),
    Sandboxes(Every),
    Person(String),
}

/// `"all"`: every sandbox this worker links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Every {
    All,
}

/// How people under the admin's account use the admin's copy of a method
/// (docs/protocol.md, "Services for people"). The worker checks who they
/// are and these bounds; the plugin sees each call `on_behalf` of the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleDeclaration {
    /// Calls one person has in flight at once.
    pub each: usize,
    /// Calls all people have in flight at once, from `each` to `MAX_CALLS`.
    pub all: usize,
    /// The largest `args` a person sends, as JSON bytes, at most
    /// `MAX_PEOPLE_ARGS`; the method's `max_args` within that when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_args: Option<usize>,
    /// A person's own copy answers first, and the admin's fills in each
    /// top-level field it leaves null or false: for what a service offers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fill: bool,
}

/// A service, as its plugin declares it with `set_services`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceDeclaration {
    pub name: String,
    pub methods: Vec<MethodDeclaration>,
    /// Change events it raises with `raise_event`, from `RAISABLE_EVENTS`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

/// Who a call came from, as the worker found it: the plugin reads it with
/// the call and may scope its own state, such as open readings, by it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    pub kind: CallerKind,
    /// The calling plugin's name, for `plugin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// For `worker`: whom it calls for, such as a person over their link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf: Option<String>,
}

/// A call as its plugin reads it with `service_take`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceCall {
    pub call: u64,
    pub service: String,
    pub method: String,
    pub args: Value,
    pub caller: Caller,
    /// When the caller stops waiting, in milliseconds since the epoch.
    pub deadline_ms: u64,
}

/// A service or method name: a lowercase letter, then lowercase letters,
/// digits, `-`, or `_`, at most 32 bytes.
pub fn valid_service_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && name.len() <= 32
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_read_with_defaults_and_refuse_unknown_fields() {
        let declared: ServiceDeclaration = serde_json::from_value(serde_json::json!({
            "name": "hub", "events": ["tasks"],
            "methods": [{"name": "snapshot", "callers": ["master", "owner"], "deadline_ms": 20000}]
        }))
        .unwrap();
        assert_eq!(
            declared.methods[0].callers,
            [CallerKind::Master, CallerKind::Owner]
        );
        assert_eq!(declared.methods[0].max_args, None);
        assert!(
            serde_json::from_value::<ServiceDeclaration>(
                serde_json::json!({"name": "x", "methods": [], "extra": 1})
            )
            .is_err()
        );
        let shared: MethodDeclaration = serde_json::from_value(serde_json::json!({
            "name": "offer", "people": {"each": 1, "all": 4, "fill": true}
        }))
        .unwrap();
        assert_eq!(
            shared.people,
            Some(PeopleDeclaration {
                each: 1,
                all: 4,
                max_args: None,
                fill: true
            })
        );
        assert!(
            serde_json::from_value::<MethodDeclaration>(
                serde_json::json!({"name": "x", "people": {"each": 1}})
            )
            .is_err()
        );
        assert!(valid_service_name("personal-hub") && valid_service_name("transcribe_2"));
        assert!(!valid_service_name("Hub") && !valid_service_name("9x") && !valid_service_name(""));
    }
}
