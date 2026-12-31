//! Group chats, a member's side: what the worker that keeps a group (its keeper) asks of the
//! worker that runs a member's agent (docs/protocol.md, "Group members"). For the owner's workers
//! alone: never an agent, a plugin, an app, a person, or a host Vendetta made.

use serde::{Deserialize, Serialize};

/// Where an agent works. A group has one place for its life, and its members all work there: no
/// text crosses a sandbox's edge.
///
/// `worker` is as the reader sees it: another worker's id, none for its own ([`Place::passed`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    /// The owner's own computers, outside every sandbox and made host.
    Own {},
    /// One sandbox: the worker that runs it, its name there, and when its record was made, so one
    /// made again under its name is another.
    Sandbox {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker: Option<String>,
        name: String,
        created_ms: i64,
    },
    /// One host Vendetta made, contained as a sandbox is.
    Host {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker: Option<String>,
    },
}

/// A worker's id as one that got it from `from` sees it on `to`.
fn passed(worker: Option<String>, from: &str, to: &str) -> Option<String> {
    let worker = worker.unwrap_or_else(|| from.to_owned());
    (worker != to).then_some(worker)
}

impl Place {
    /// This place, as worker `from` named it, for worker `to`.
    pub fn passed(self, from: &str, to: &str) -> Self {
        match self {
            Self::Own {} => self,
            Self::Sandbox {
                worker,
                name,
                created_ms,
            } => Self::Sandbox {
                worker: passed(worker, from, to),
                name,
                created_ms,
            },
            Self::Host { worker } => Self::Host {
                worker: passed(worker, from, to),
            },
        }
    }
}

/// Which member of which group a call is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub group: String,
    /// The member's number, never used again in its group.
    pub no: u32,
    /// The group's place.
    pub place: Place,
}
