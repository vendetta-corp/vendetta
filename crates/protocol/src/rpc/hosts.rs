//! Hosts a worker makes as VMs, and the VM sandbox runtimes (Forgejo #59-#62,
//! docs/hosts.md). `coordinator_invite_for`, `coordinator_cancel_invite`,
//! `coordinator_provisioned`, and `coordinator_remove_provisioned` are a
//! worker's calls on its coordinator link, never control methods.

use super::{people::JobStarted, request};
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<SandboxRuntimes>(),
        typed::<HostOptions>(),
        typed::<HostList>(),
        typed::<HostCreate>(),
        typed::<HostStart>(),
        typed::<HostStop>(),
        typed::<HostUpdate>(),
        typed::<HostDestroy>(),
    ]
}

/// A host made while agents of its worker run.
pub const HOST_BUSY: &str = "host_busy";
/// A provisioned host's worker asked for what is only the owner's workers'.
pub const PROVISIONED_HOST: &str = "provisioned_host";
/// Making a host on a worker joined to no coordinator.
pub const HOST_NEEDS_COORDINATOR: &str = "host_needs_coordinator";

/// A VM's sizes; each left out takes the `[vms]` default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VmSize {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// `"4g"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
    /// The OS disk's most, thin: `"40G"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<String>,
}

impl VmSize {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The VM folder's bytes: allocated, the budget, and what is left for new
/// disks under both the budget and the filesystem's floor.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct VmBudget {
    pub used: u64,
    pub total: u64,
    pub free: u64,
}

pub use vendetta_app_wire::RunKind;

/// One kind this worker can make, or why not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VmKind {
    /// `vm` or `microvm`.
    pub kind: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The `[vms]` defaults, all three set.
    pub defaults: VmSize,
}

// Sandbox runtimes

/// The runtimes a new sandbox project can take here, for New Sandbox
/// Project's choice.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxRuntimes {
    /// Another worker of the fleet, by name, whose they are: the owner's
    /// only, through the coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

request!(SandboxRuntimes = "sandbox_runtimes" => SandboxRuntimeList);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SandboxRuntimeList {
    /// The container runtime first, then `vm` and `microvm`.
    pub runtimes: Vec<SandboxRuntime>,
    pub budget: VmBudget,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SandboxRuntime {
    /// The provisioner's name, as `sandbox_project_create`'s `runtime` and
    /// `[sandboxes] runtime` take it: `docker`, `podman`, `vm`, `microvm`.
    pub runtime: String,
    /// What the apps call it: `container`, `vm`, or `microvm`.
    pub kind: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `[sandboxes] runtime` names it.
    pub default: bool,
    /// A VM runtime's `[vms]` defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<VmSize>,
}

// Hosts

/// What this worker can make: the kinds, their defaults, the budget, and
/// whether it can enroll one (joined to a coordinator).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostOptions {
    /// Another worker of the fleet, by name, that serves it: the owner's
    /// only, through the coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

request!(HostOptions = "host_options" => HostOptionList);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostOptionList {
    pub kinds: Vec<VmKind>,
    pub budget: VmBudget,
    /// Joined to a coordinator, which `host_create` needs.
    pub can_enroll: bool,
}

/// The hosts this worker made.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostList {
    /// Another worker of the fleet, by name, that serves it: the owner's
    /// only, through the coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

request!(HostList = "host_list" => Hosts);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Hosts {
    pub hosts: Vec<HostEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostEntry {
    pub name: String,
    /// `vm`, `microvm`, or a run's kind, whose sizes are 0.
    pub kind: String,
    /// `running`, `stopped`, `busy`, `creating`, `updating`, or `missing`
    /// (recorded, but its provisioner has no such VM).
    pub state: String,
    pub cpus: u32,
    /// Bytes.
    pub memory: u64,
    pub disk: u64,
    pub disk_used: u64,
    /// The fleet's id of its worker, once it joined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    /// Its worker is linked to the coordinator now.
    pub linked: bool,
}

/// Makes a host as a job: steps `image`, `disks`, `boot`, `enroll`,
/// `linked`. Refused `host_needs_coordinator` on a worker joined to none.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostCreate {
    /// Its VM's and its worker's name, `a-z 0-9 -`.
    pub name: String,
    /// `vm` or `microvm`.
    pub kind: String,
    #[serde(default)]
    pub size: VmSize,
    /// Its worker's `[worker] tags`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Another worker of the fleet, by name, that serves it: the owner's
    /// only, through the coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

request!(HostCreate = "host_create" => JobStarted);

/// A made host, by name: `host_start`, `host_stop`, `host_update` (a new OS
/// disk on this install's image, the home disk kept), and `host_destroy`
/// (refused `host_busy`, naming the agents, while any of its worker runs,
/// unless it is a run that is over at its service).
macro_rules! host_job {
    ($name:ident = $method:literal) => {
        #[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            pub name: String,
            /// Another worker of the fleet, by name, that made it.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub at: Option<String>,
        }
        request!($name = $method => JobStarted);
    };
}

host_job!(HostStart = "host_start");
host_job!(HostStop = "host_stop");
host_job!(HostUpdate = "host_update");
host_job!(HostDestroy = "host_destroy");

/// An invite for a host this worker makes, asked of the coordinator over the
/// worker's link (owner rights only). The coordinator marks the worker that
/// joins with it `provisioned_by` this worker: it never seals a synced
/// credential to it nor grants it a lease (`provisioned_host`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorInviteFor {
    pub name: String,
    /// The asking worker's id.
    pub provisioned_by: String,
    /// Set when the host is a run: its kind, which the coordinator shows
    /// with its worker. It gets no git proxy, no rollout, and no project's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunKind>,
}

request!(CoordinatorInviteFor = "coordinator_invite_for" => super::coordinator::Invitation);

/// Ends the asking worker's invite for its host `name`: no machine joins with
/// it any more. None pending is no error.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorCancelInvite {
    pub name: String,
}

request!(CoordinatorCancelInvite = "coordinator_cancel_invite" => super::control::Done);

/// The workers this one made, as the coordinator knows them: asked over the
/// link, answered for the asking worker's own only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorProvisioned {}

request!(CoordinatorProvisioned = "coordinator_provisioned" => ProvisionedWorkers);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProvisionedWorkers {
    pub workers: Vec<ProvisionedWorker>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProvisionedWorker {
    pub id: String,
    pub name: String,
    pub linked: bool,
    /// How long it has not been linked, as far as this coordinator has seen;
    /// 0 while it is.
    #[serde(default)]
    pub unlinked_ms: u64,
}

/// Removes a worker the asking worker made, as `coordinator remove` does:
/// refused for any other.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorRemoveProvisioned {
    pub id: String,
}

request!(CoordinatorRemoveProvisioned = "coordinator_remove_provisioned" => super::control::Done);
