//! Host provisioners: what makes a whole host, a VM or a run (a machine of a
//! service's, with no image, disks, or sizes of ours) with a worker on it that
//! joins the owner's coordinator (docs/plugin-authoring.md, "Writing a host
//! provisioner"; Forgejo #61, #62). The same program as a sandbox provisioner
//! answers these as `vendetta-provision-NAME host -`, the request on stdin, and
//! otherwise framed as a sandbox call: one request, one answer, bounded by its
//! deadline, nothing retried.

use crate::{Status, Terminal};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, net::Ipv4Addr, path::PathBuf, time::Duration};

/// A call a provisioner does not make, such as `save_command` on a VM
/// runtime or `host` on a container runtime: the error's first word.
pub const NOT_SUPPORTED: &str = "not_supported";

/// Where a host's VM reaches this host's loopback, when `host_loopback` says
/// it may: a link-local address of Vendetta's own, so it stays the same
/// whatever network this host is on.
pub const HOST_LOOPBACK: Ipv4Addr = Ipv4Addr::new(169, 254, 86, 1);

/// What `create` hands the new host's worker to join the coordinator. The
/// code is single use and short-lived; it goes on the host's seed disk
/// (0600), never an argv, an environment, or a log.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enroll {
    /// The coordinator's public URL, as `vendetta coordinator join` takes it.
    pub url: String,
    pub code: String,
    /// The worker's name in the fleet.
    pub worker_name: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl std::fmt::Debug for Enroll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enroll")
            .field("url", &self.url)
            .field("code", &"<redacted>")
            .field("worker_name", &self.worker_name)
            .field("tags", &self.tags)
            .finish()
    }
}

/// A host to make: its VM's sizes and image, or a run's repository, and how
/// its worker enrolls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSpec {
    /// The VM's name and hostname, `a-z 0-9 -`.
    pub name: String,
    /// The container image the host's disk is made from (the `host` target);
    /// it and the sizes are left out for a run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    #[serde(default, skip_serializing_if = "none")]
    pub cpus: u32,
    /// RAM, as `[vms] memory` writes it (`"4g"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub memory: String,
    /// The OS disk's most, thin (`"40G"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub disk: String,
    /// The repository a run is of: its project's clone URL, no login in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The release of Vendetta a run's machine installs: that of the worker
    /// asking (`v1.2.3`). None when that is no release: the machine then
    /// takes the one its own setup names, else `commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The commit the worker asking was built from, when it is no release: a
    /// run's machine installs GitHub's build of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The worker's config, written as `~/.config/vendetta/config.toml`
    /// inside before its first start: `[claude] login = "coordinator"` and,
    /// for a micro VM host, `[sandboxes] runtime = "none"`.
    pub config: String,
    pub enroll: Enroll,
    /// The VM reaches this host's loopback at [`HOST_LOOPBACK`]: set only
    /// when the coordinator it joins listens there. Otherwise nothing on
    /// this host's loopback is reachable from it.
    #[serde(default)]
    pub host_loopback: bool,
}

fn none(count: &u32) -> bool {
    *count == 0
}

/// A host provisioner's calls.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "method",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum HostRequest {
    /// What it can make here: [`HostDescription`].
    Describe,
    /// A run kind's: which of `repositories` (clone URLs, no login in them)
    /// it can make a run of: [`Runnable`].
    Check {
        repositories: Vec<String>,
    },
    /// Every host it made: `{NAME: HostInfo}`.
    Hosts,
    /// Makes the disks and the seed and starts the VM, or asks for the run;
    /// `null`, or [`Created`].
    Create {
        spec: HostSpec,
    },
    Start {
        name: String,
        /// Whether the VM reaches this host's loopback at [`HOST_LOOPBACK`]:
        /// set only for a host whose coordinator listens there.
        #[serde(default)]
        host_loopback: bool,
    },
    Stop {
        name: String,
    },
    /// A new OS disk on `image`'s base, the home disk kept; `null`.
    Update {
        name: String,
        image: String,
    },
    /// The VM and every disk of it; `null`.
    Destroy {
        name: String,
    },
    /// `{argv}`: a command inside as `user` (`root` unless named), on a
    /// terminal with `terminal`'s variables when given.
    ExecCommand {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
        command: Vec<String>,
        terminal: Option<Terminal>,
    },
    /// `{argv}`: builds `tag` from `context` as the sandbox contract's
    /// `build_command` does, but the image a host boots: the Dockerfile's
    /// `host` stage. The image's other calls (`image`, `image_tag`,
    /// `pull_command`, `image_remove`) are the same program's sandbox calls.
    BuildCommand {
        tag: String,
        context: PathBuf,
        args: Vec<(String, String)>,
    },
}

impl HostRequest {
    pub fn method(&self) -> &'static str {
        match self {
            Self::Describe => "describe",
            Self::Check { .. } => "check",
            Self::Hosts => "hosts",
            Self::Create { .. } => "create",
            Self::Start { .. } => "start",
            Self::Stop { .. } => "stop",
            Self::Update { .. } => "update",
            Self::Destroy { .. } => "destroy",
            Self::ExecCommand { .. } => "exec_command",
            Self::BuildCommand { .. } => "build_command",
        }
    }
}

/// One host call, as [`crate::Call`] is a sandbox one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostCall {
    #[serde(flatten)]
    pub request: HostRequest,
    /// `[vms]`, as for a VM sandbox call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
    pub deadline_ms: u64,
}

impl HostCall {
    pub fn deadline(&self) -> Duration {
        Duration::from_millis(self.deadline_ms)
    }
}

/// Bytes of the VM folder: allocated, the budget, and what the budget and
/// the filesystem's floor leave for new disks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub used: u64,
    pub total: u64,
    pub free: u64,
}

/// What a host provisioner can make here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostDescription {
    /// `vm`, `microvm`: one per provisioner today.
    pub kinds: Vec<String>,
    /// Whether it can make them here, and why not; a run kind's `check` says
    /// that instead.
    #[serde(default)]
    pub support: crate::VmSupport,
    /// Set by a kind whose hosts are runs: how people read one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunShown>,
    /// This host's CPUs and RAM in bytes, the most one host may take; these
    /// and the budget are a VM kind's.
    #[serde(default)]
    pub max_cpus: u32,
    #[serde(default)]
    pub max_memory: u64,
    #[serde(default)]
    pub budget: Budget,
}

/// A run as people read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunShown {
    /// "Acme run": apps write "New Acme run" with it.
    pub name: String,
    /// Its mark in a terminal: one Nerd Font glyph.
    pub glyph: String,
    /// Its mark elsewhere: a static square SVG in one colour, which apps
    /// tint as the text beside it.
    pub svg: String,
}

/// `check`'s answer, by repository as asked: whether a run of it can start,
/// and why not. One it makes no runs of at all, such as another service's, is
/// left out.
pub type Runnable = BTreeMap<String, crate::VmSupport>;

/// `create`'s answer for a run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    /// The run's page at its service, where people read why it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// A host it made, as `hosts` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    /// A run that ended is `stopped`, or left out.
    pub status: Status,
    /// Why a run ended, for people, when its service says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// This and the rest are a VM's.
    #[serde(default)]
    pub cpus: u32,
    /// RAM in bytes.
    #[serde(default)]
    pub memory: u64,
    /// The OS disk's most, and what its disks hold now, in bytes.
    #[serde(default)]
    pub disk: u64,
    #[serde(default)]
    pub disk_used: u64,
    /// The image id its OS disk was made from.
    #[serde(default)]
    pub image: String,
    /// Its worker joined: the seed's enrollment ran and was removed.
    #[serde(default)]
    pub enrolled: bool,
}

/// `hosts`'s answer.
pub type Hosts = BTreeMap<String, HostInfo>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_calls_frame_as_sandbox_calls_do() {
        let call = HostCall {
            request: HostRequest::Stop { name: "lab".into() },
            settings: None,
            deadline_ms: 30_000,
        };
        let text = serde_json::to_string(&call).unwrap();
        assert_eq!(
            text,
            r#"{"method":"stop","params":{"name":"lab"},"deadline_ms":30000}"#
        );
        assert_eq!(serde_json::from_str::<HostCall>(&text).unwrap(), call);
        let describe = r#"{"method":"describe","deadline_ms":1}"#;
        assert_eq!(
            serde_json::from_str::<HostCall>(describe).unwrap().request,
            HostRequest::Describe
        );
        let legacy_start = r#"{"method":"start","params":{"name":"lab"},"deadline_ms":1}"#;
        assert_eq!(
            serde_json::from_str::<HostCall>(legacy_start)
                .unwrap()
                .request,
            HostRequest::Start {
                name: "lab".into(),
                host_loopback: false,
            }
        );
        let build = HostRequest::BuildCommand {
            tag: "vendetta-host:x".into(),
            context: "/ctx".into(),
            args: vec![("REVISION".into(), "abc".into())],
        };
        assert_eq!(build.method(), "build_command");
        assert_eq!(
            serde_json::to_value(&build).unwrap(),
            serde_json::json!({"method": "build_command", "params": {
                "tag": "vendetta-host:x", "context": "/ctx", "args": [["REVISION", "abc"]]}})
        );
    }

    #[test]
    fn an_enrollment_code_never_prints() {
        let enroll = Enroll {
            url: "https://coordinator.example".into(),
            code: "SECRETCODE".into(),
            worker_name: "lab".into(),
            tags: vec![],
        };
        assert!(!format!("{enroll:?}").contains("SECRETCODE"));
    }
}
