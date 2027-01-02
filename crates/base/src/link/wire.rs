//! The lines a worker and its coordinator say on their link, beside the envelope's channels
//! and pipes, and how long it may stay silent.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use vendetta_protocol::{
    BuildInfo,
    rpc::coordinator::{
        FleetInstalls, HarnessHere, Join, Joined, Lease, LinkHello, MasterStart, MasterWorker,
        PluginsState, Proxies, Release,
    },
};

/// The link's own lines, beside the envelope's channels and pipes. A
/// worker's first line is `hello`, `join`, or `leave`; the coordinator
/// answers `welcome`, `joined`, `left`, or `refused`. `ping` and `pong` keep
/// a link alive both ways. `leases` tells a linked worker every grant, at
/// welcome and whenever they change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Own {
    Hello(LinkHello),
    Join(Join),
    Leave {
        worker_id: String,
        token: String,
    },
    Welcome {
        worker_id: String,
        build: BuildInfo,
        /// The worker that runs the Master; none while no worker can.
        #[serde(default)]
        master: Option<MasterWorker>,
        /// The proxies this coordinator runs for its workers (`proxies.rs`).
        #[serde(default)]
        proxies: Proxies,
        /// The coordinator's newest link protocol; the link speaks the older of
        /// it and the hello's (omitted when answering a protocol 6 worker).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        protocol: Option<u32>,
    },
    /// Worker to coordinator: pipe `s` of the worker's, joined to `socket`
    /// (`claude.sock`, `git.sock`, or `shared/mcp/NAME.sock`) in the folder
    /// of its proxy target `target` (`proxies.rs`).
    Connect {
        s: u32,
        target: String,
        socket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Worker to coordinator: resume pipe `id` on this new link as `s`.
    ResumePipe {
        s: u32,
        id: String,
        rx_written: u64,
        wrote_eof: bool,
    },
    /// Coordinator to worker: pipe `s` resumed, with the coordinator's received position.
    ResumedPipe {
        s: u32,
        rx_written: u64,
        wrote_eof: bool,
    },
    /// Coordinator to worker: the sockets and files the coordinator's
    /// proxies keep in each of its targets' folders, every one, whenever any
    /// changed; a folder's files only when they changed.
    ProxyFolders {
        folders: Vec<Folder>,
    },
    /// Coordinator to worker: what is offered, whenever it changes.
    Proxies(Proxies),
    /// Worker to coordinator, the holder of `plugin`'s grant at `epoch`: every
    /// folder its proxy keeps for the fleet's targets, whenever any changed; a
    /// folder's files only when they changed.
    HolderFolders {
        plugin: String,
        epoch: u64,
        folders: Vec<Folder>,
    },
    Joined(Joined),
    Left,
    Refused {
        error: String,
    },
    Leases {
        grants: Vec<Lease>,
    },
    /// The coordinator's app's paired devices, merged into a worker's own,
    /// and the token digests of those revoked through it, which go.
    Devices {
        devices: serde_json::Value,
        #[serde(default)]
        revoked: Vec<String>,
        /// The public web push key the coordinator's app pushes with.
        #[serde(default)]
        web_push_key: Option<String>,
    },
    /// A worker's own paired devices and its app's web push key, at link and
    /// whenever they change: the coordinator adopts them.
    Paired {
        devices: Vec<serde_json::Value>,
        #[serde(default)]
        web_push: Option<serde_json::Value>,
    },
    /// A linked worker's app's read markers by `fleet_key`, whole, at link and
    /// whenever they change: the coordinator's app reads its chats up to them.
    Reads {
        reads: vendetta_protocol_rt::app_reads::Reads,
    },
    /// On a worker's link: every synced credential's version, when any changed.
    Credentials {
        versions: Vec<(String, u64)>,
    },
    Ping,
    Pong,
    /// A release, a worker's own, uploaded: its archive follows as binary
    /// messages, then `upload_end`. Answered `uploaded` or `refused`.
    Upload {
        worker_id: String,
        token: String,
        release: Release,
    },
    UploadEnd,
    Uploaded {
        name: String,
    },
    /// A worker asks for `revision` for its platform: `release`, then the
    /// archive as binary messages, then `fetch_end`; or `refused`.
    Fetch {
        worker_id: String,
        token: String,
        revision: String,
    },
    Release(Release),
    FetchEnd,
    /// What a worker's apply or rollback did, for the rollout: `applied`,
    /// `rolled_back`, or `rollback_failed`. Answered `noted`.
    UpdateReport {
        worker_id: String,
        token: String,
        revision: String,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Noted,
    /// On a worker's link, from the coordinator: install `revision`.
    Update {
        revision: String,
    },
    /// On a worker's link: return to what the last update replaced.
    Rollback {
        revision: String,
    },
    /// The worker that runs the Master, told again whenever it changes.
    Master(Option<MasterWorker>),
    /// A store the coordinator holds for every worker, whole: `teams` or
    /// `mutes`, at its welcome and whenever it changes.
    Shared {
        store: String,
        version: u64,
        value: serde_json::Value,
    },
    /// Every schedule the coordinator keeps, each with its target: at
    /// welcome and whenever they change.
    Schedules {
        version: u64,
        records: Vec<vendetta_schedule::Record>,
    },
    /// `coordinator.toml`'s `[[shared]]` entries that select this worker, and
    /// every `[[placement]]` rule, at link and whenever they or its tags
    /// change; `name` is the worker's own at the coordinator, which
    /// `on.worker` selects. The worker resolves them into `shared.toml`.
    SharedSettings {
        version: u64,
        name: String,
        entries: Vec<crate::settings::shared::Entry>,
        placement: Vec<crate::settings::placement::Rule>,
    },
    /// Worker to coordinator: its plugins, whenever they change (the hello
    /// carries them first).
    PluginsState(PluginsState),
    /// Worker to coordinator: its harnesses and which can start there, at link
    /// and whenever that changes.
    Harnesses {
        harnesses: Vec<HarnessHere>,
    },
    /// Worker to coordinator: what its Master starts on there, when that is
    /// other than its hello said.
    MasterStart(MasterStart),
    /// Coordinator to worker: `installs.json`, whole, at link and whenever it
    /// changes: what each worker installs without asking again.
    Installs(FleetInstalls),
    /// Worker to coordinator: its live agents, only those that changed
    /// ([`super::agents`]).
    Agents(super::agents::Told),
    /// Coordinator to worker: its next `agents` line is to be the whole list.
    AgentsAgain {},
    /// Worker to coordinator: another of its lists, by the method that answers
    /// it, only the rows that changed ([`super::lists`]).
    List {
        list: String,
        told: super::agents::Told,
    },
    /// Coordinator to worker: that list's next line is to be the whole list.
    ListAgain {
        list: String,
    },
}

pub type Line = vendetta_link::Line<Own>;

/// How long a link may be silent, pings included, before it ends.
pub fn silence() -> Duration {
    vendetta_protocol::deadline("LINK_SILENCE", vendetta_link::SILENCE)
}

/// How often a linked worker pings.
pub(crate) fn ping_every() -> Duration {
    silence() / 3
}

// What a target's folder holds, as both sides name it.

/// One target's folder: the sockets the proxies serve in it, and its files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub target: String,
    pub sockets: Vec<String>,
    /// Every file, when they changed since this link last heard them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<File>>,
}

/// A file of a folder: its contents, base64, or a symbolic link's target;
/// with neither, a folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub mode: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The events a worker passes on to its fleet: what makes a listing change.
pub fn passed_on(event: &vendetta_protocol::Event) -> bool {
    if let vendetta_protocol::Event::Secrets { changed } = event {
        return changed.contains(&vendetta_protocol::secrets::Changed::Requests);
    }
    matches!(
        event,
        vendetta_protocol::Event::Agents
            | vendetta_protocol::Event::History
            | vendetta_protocol::Event::Sandboxes
            | vendetta_protocol::Event::Projects
            | vendetta_protocol::Event::ProjectFiles
            | vendetta_protocol::Event::Alerts
            | vendetta_protocol::Event::Live
            | vendetta_protocol::Event::Notifications
            | vendetta_protocol::Event::Notes
            | vendetta_protocol::Event::PersonNotes { .. }
            | vendetta_protocol::Event::Prompts
            | vendetta_protocol::Event::Transcript { .. }
            | vendetta_protocol::Event::ProxyTargets
            | vendetta_protocol::Event::Services
            | vendetta_protocol::Event::Ui { .. }
            | vendetta_protocol::Event::Harnesses
    )
}

/// The plugins a coordinator relays to a worker.
pub fn relayed(plugin: &str) -> Option<vendetta_plugins::Manifest> {
    vendetta_plugins::shipped_manifest(plugin)
        .filter(|manifest| manifest.serves_apps || manifest.delivers_alerts || plugin == "webhooks")
}
