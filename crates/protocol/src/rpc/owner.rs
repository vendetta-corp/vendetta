//! What the owner lets agents do in their place (docs/protocol.md, "Who may
//! call"): `[owner] agents_may`, as far as the owner confirmed it; and the
//! coordinator's confirmed shared settings, which wait for the same confirm.

use super::request;
use crate::schema::{Typed, typed};
use crate::secrets::ConfigChange;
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
    /// The coordinator's confirmed shared settings that wait for the owner,
    /// the last confirmed ones in force until then; none when nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedSettings>,
}

/// Changed confirmed settings from the coordinator's `[[shared]]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedSettings {
    /// Names exactly these changes, for `owner_agents_confirm`.
    pub hash: String,
    /// Each changed key, in force now and once confirmed; long values over
    /// several lines.
    pub changes: Vec<ConfigChange>,
}

request!(OwnerAgents = "owner_agents" => OwnerAgentsState);

/// Confirms `[owner] agents_may` as shown: refused when the config now names
/// another list. With `shared`, the confirmed shared settings that wait too.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerAgentsConfirm {
    pub agents_may: Vec<String>,
    /// The `hash` of the shared settings as shown: refused when others wait
    /// now; without it, they wait on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<String>,
}

request!(OwnerAgentsConfirm = "owner_agents_confirm" => OwnerAgentsState);
