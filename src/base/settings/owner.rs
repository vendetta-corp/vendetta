//! `[owner]`: what agents may do in the owner's place, once confirmed.

use anyhow::{Result, ensure};
use serde::Deserialize;

/// Every method `agents_may` may name. Approvals (permission prompts, secret
/// requests and grants, the secrets policy and its confirm, vault settings)
/// and `owner_agents_confirm` are never here.
pub(crate) const DELEGABLE: &[&str] = &[
    "workflow_install",
    "workflow_update",
    "workflow_remove",
    "workflow_set",
    "trust_project",
    "approve_project_item",
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// Owner-only methods agents may call in the owner's place, once the
    /// owner confirms them (`vendetta owner confirm`).
    pub(crate) agents_may: Vec<String>,
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    for (index, name) in settings.agents_may.iter().enumerate() {
        ensure!(
            DELEGABLE.contains(&name.as_str()),
            "owner.agents_may: {name} is not one agents may be let call; it takes {}",
            DELEGABLE.join(", ")
        );
        ensure!(
            !settings.agents_may[..index].contains(name),
            "owner.agents_may names {name} twice"
        );
    }
    Ok(())
}
