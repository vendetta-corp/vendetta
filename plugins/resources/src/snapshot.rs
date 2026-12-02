//! A host's figures as the `snapshot` method answers them: what this plugin
//! reads of its own host, and what another worker's copy sends through the
//! fleet. Fields are additions only; a newer worker's extra ones are ignored.

use crate::sample::Used;
use serde::{Deserialize, Serialize};

/// Points of history: 10 s each, 15 minutes.
pub const HISTORY: usize = 90;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// The host's name.
    pub name: String,
    /// The host's figures can be read here (Linux); sandboxes show either way.
    pub supported: bool,
    /// `linux`, `macos`.
    pub os: String,
    pub cores: u32,
    pub uptime_s: u64,
    pub load: [f64; 3],
    /// Share of all cores busy over the last sample; none before the second.
    pub cpu: Option<f64>,
    /// Over the last 10 s, for the nav entry.
    pub cpu_avg: Option<f64>,
    pub per_core: Vec<f64>,
    pub memory: Option<Used>,
    pub swap: Option<Used>,
    pub disks: Vec<Disk>,
    /// Bytes a second, physical interfaces.
    pub rx: Option<f64>,
    pub tx: Option<f64>,
    pub history: History,
    /// The busiest agents, by their scopes; none read yet is `None`.
    pub agents: Option<Vec<Usage>>,
    pub processes: Vec<Usage>,
    pub sandboxes: Vec<SandboxUsage>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Disk {
    pub mount: String,
    pub free: u64,
    pub total: u64,
    /// A container runtime keeps its storage here.
    pub containers: bool,
}

impl Disk {
    pub fn used_share(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            1.0 - (self.free as f64 / self.total as f64).clamp(0.0, 1.0)
        }
    }
}

/// 10 s averages, oldest first: shares of 0 to 1, and bytes a second.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub cpu: Vec<Option<f64>>,
    pub memory: Vec<Option<f64>>,
    pub rx: Vec<Option<f64>>,
    pub tx: Vec<Option<f64>>,
}

/// An agent's or a process group's use: share of all cores, resident bytes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub name: String,
    pub project: String,
    pub cpu: f64,
    pub memory: u64,
}

/// A sandbox as the worker's `sandbox_stats` reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxUsage {
    pub name: String,
    /// `running`, `stopped`, `updating`, `unavailable`, ...
    pub state: String,
    /// Share of its CPU limit, else of the host's cores.
    pub cpu: Option<f64>,
    pub memory: Option<u64>,
    pub memory_limit: Option<u64>,
    pub disk: Option<u64>,
}
