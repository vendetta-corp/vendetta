//! What the owner lets agents do in their place (docs/protocol.md, "Who may
//! call"): `[owner] agents_may`, as far as the owner confirmed it.

use super::request;
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};

/// This group's typed methods.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![typed::<OwnerAgents>(), typed::<OwnerAgentsConfirm>()]
}

/// The owner-only methods agents may call, as the config names them and as
/// the owner confirmed them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerAgents {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OwnerAgentsState {
    /// `[owner] agents_may` in the config now.
    pub configured: Vec<String>,
    /// What the owner last confirmed.
    pub confirmed: Vec<String>,
    /// What agents may call: configured and confirmed both.
    pub effective: Vec<String>,
    /// Configured, not confirmed: applies once the owner confirms it.
    pub pending: Vec<String>,
    /// Every method the setting may name.
    pub delegable: Vec<String>,
}

request!(OwnerAgents = "owner_agents" => OwnerAgentsState);

/// Confirms `[owner] agents_may` as shown: refused when the config now names
/// another list.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerAgentsConfirm {
    pub agents_may: Vec<String>,
}

request!(OwnerAgentsConfirm = "owner_agents_confirm" => OwnerAgentsState);
