//! Managers and their teams, mutes, and kept conversations.

use super::request;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Every team, and each member's managers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Teams {}

request!(Teams = "teams" => TeamsView);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamsView {
    #[serde(default)]
    pub teams: Vec<TeamEntry>,
    /// Each member's managers, oldest first, by its conversation.
    #[serde(default)]
    pub managers: BTreeMap<String, Vec<String>>,
}

/// One manager's team.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamEntry {
    pub manager: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub choices: Choices,
}

/// What the agents a manager creates run with, by provider, unless its
/// create names its own.
pub type Choices = BTreeMap<String, vendetta_app_wire::LaunchChoice>;

/// A manager's team as `vendetta agent team` shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Team {
    /// The manager's conversation; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
}

request!(Team = "team" => TeamView);

/// A manager's team: each agent as `list_agents` lists it, else as
/// `list_history` does, else, in no listing, as
/// `{conversation_key, state: "unknown", manager, managers, muted, kept,
/// ephemeral}`, the fleet's included.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamView {
    pub manager: Value,
    pub members: Vec<Value>,
    pub choices: Choices,
}

/// What a manager's agents run with.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTeamChoice {
    /// The manager's conversation; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    /// The configured default when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The configured default when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The configured default when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

request!(SetTeamChoice = "set_team_choice" => TeamChoiceSet);

/// The manager's choices now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamChoiceSet {
    pub manager: String,
    pub choices: Choices,
}

/// Puts members under a manager.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignAgents {
    /// The manager's conversation; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub members: Vec<String>,
}

request!(AssignAgents = "assign_agents" => TeamChange);

/// Takes agents out of one manager's team, or, for the owner naming no
/// manager, out of every team, dismissing managers among them in none.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseAgents {
    pub agents: Vec<String>,
    /// The manager they leave; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
}

request!(ReleaseAgents = "release_agents" => TeamChange);

/// The owner sets an agent's managers to exactly these, oldest kept first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetManagers {
    pub agent: String,
    pub managers: Vec<String>,
}

request!(SetManagers = "set_managers" => ManagersSet);

/// What `set_managers` changed, and who was told.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ManagersSet {
    #[serde(deserialize_with = "super::lenient")]
    pub agent: String,
    /// Its managers now, oldest first.
    #[serde(deserialize_with = "super::lenient")]
    pub managers: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub added: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub removed: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub notified: bool,
    #[serde(deserialize_with = "super::lenient")]
    pub notice_error: Option<String>,
}

/// What `assign_agents` and `release_agents` changed, and who was told.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct TeamChange {
    /// `assign_agents`: the members that joined.
    #[serde(deserialize_with = "super::lenient")]
    pub members: Vec<String>,
    /// `release_agents`: the agents that left their teams.
    #[serde(deserialize_with = "super::lenient")]
    pub released: Vec<String>,
    /// `release_agents`: the managers dismissed.
    #[serde(deserialize_with = "super::lenient")]
    pub dismissed: Vec<String>,
    /// Their manager was told.
    #[serde(deserialize_with = "super::lenient")]
    pub notified: bool,
    #[serde(deserialize_with = "super::lenient")]
    pub notice_error: Option<String>,
}

/// Mutes or unmutes agents.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MuteAgents {
    pub agents: Vec<String>,
    pub muted: bool,
}

request!(MuteAgents = "mute_agents" => Muted);

/// The conversations muted or unmuted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Muted {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub muted: bool,
}

/// A manager settles its members' reminders without prompting them: their
/// news needs nothing more from it (`vendetta agent ack`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AcknowledgeMembers {
    /// Members' conversation or process keys.
    pub agents: Vec<String>,
}

request!(AcknowledgeMembers = "acknowledge_members" => Acknowledged);

/// The members whose reminders were settled; refused when one is not the
/// caller's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Acknowledged {
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "super::off")]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The owner, or one of its managers, deletes an agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteAgent {
    /// The agent's conversation_key or process_key.
    pub agent: String,
}

request!(DeleteAgent = "delete_agent" => AgentDeleted);

/// What `delete_agent` did: deleted, or left alone and why.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentDeleted {
    /// Its conversation; the key as given when refused.
    pub agent: String,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "super::off")]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The chats and topics deleted with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topics: Option<usize>,
}

/// Keeps conversations from auto-delete, or stops keeping them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeepAgents {
    pub agents: Vec<String>,
    pub kept: bool,
}

request!(KeepAgents = "keep_agents" => Kept);

/// The conversations kept or no longer kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Kept {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub kept: bool,
}

/// Makes conversations ephemeral, so they go once idle, or no longer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EphemeralAgents {
    pub agents: Vec<String>,
    pub ephemeral: bool,
}

request!(EphemeralAgents = "ephemeral_agents" => Ephemeral);

/// The conversations made ephemeral or no longer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Ephemeral {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub ephemeral: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::Request;
    use serde_json::json;

    #[test]
    fn omitted_parts_are_not_sent_and_the_worker_refuses_unknown_ones() {
        let adopt = AssignAgents {
            manager: None,
            members: vec!["k".into()],
        };
        assert_eq!(adopt.params().unwrap(), json!({"members": ["k"]}));
        assert_eq!(Teams {}.params().unwrap(), json!({}));
        assert!(
            serde_json::from_value::<MuteAgents>(json!({"agents": [], "muted": true, "x": 1}))
                .is_err()
        );
    }

    #[test]
    fn a_reply_field_a_client_cannot_read_is_left_out() {
        let change: TeamChange =
            serde_json::from_value(json!({"members": "odd", "notified": true, "later": 1}))
                .unwrap();
        assert!(change.members.is_empty());
        assert!(change.notified);
    }
}
