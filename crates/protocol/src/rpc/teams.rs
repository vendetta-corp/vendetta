//! Managers and their teams, mutes, and kept conversations.

use super::Request;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Every team: `{"teams": [{manager, members, choices}]}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Teams {}

impl Request for Teams {
    const METHOD: &'static str = "teams";
    type Reply = Value;
}

/// A manager's team as `muxscope agent team` shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    /// The manager's conversation; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
}

impl Request for Team {
    const METHOD: &'static str = "team";
    type Reply = Value;
}

/// What a manager's agents run with.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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

impl Request for SetTeamChoice {
    const METHOD: &'static str = "set_team_choice";
    type Reply = Value;
}

/// Puts members under a manager.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignAgents {
    /// The manager's conversation; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub members: Vec<String>,
}

impl Request for AssignAgents {
    const METHOD: &'static str = "assign_agents";
    type Reply = TeamChange;
}

/// Takes agents out of one manager's team, or, for the owner naming no
/// manager, out of every team, dismissing managers among them in none.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseAgents {
    pub agents: Vec<String>,
    /// The manager they leave; the calling agent when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
}

impl Request for ReleaseAgents {
    const METHOD: &'static str = "release_agents";
    type Reply = TeamChange;
}

/// The owner sets an agent's managers to exactly these, oldest kept first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetManagers {
    pub agent: String,
    pub managers: Vec<String>,
}

impl Request for SetManagers {
    const METHOD: &'static str = "set_managers";
    type Reply = ManagersSet;
}

/// What `set_managers` changed, and who was told.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MuteAgents {
    pub agents: Vec<String>,
    pub muted: bool,
}

impl Request for MuteAgents {
    const METHOD: &'static str = "mute_agents";
    type Reply = Muted;
}

/// The conversations muted or unmuted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Muted {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub muted: bool,
}

/// The owner, or one of its managers, deletes an agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteAgent {
    /// The agent's conversation_key or process_key.
    pub agent: String,
}

impl Request for DeleteAgent {
    const METHOD: &'static str = "delete_agent";
    type Reply = Value;
}

/// Keeps conversations from auto-delete, or stops keeping them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepAgents {
    pub agents: Vec<String>,
    pub kept: bool,
}

impl Request for KeepAgents {
    const METHOD: &'static str = "keep_agents";
    type Reply = Kept;
}

/// The conversations kept or no longer kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub kept: bool,
}

/// Makes conversations ephemeral, so they go once idle, or no longer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EphemeralAgents {
    pub agents: Vec<String>,
    pub ephemeral: bool,
}

impl Request for EphemeralAgents {
    const METHOD: &'static str = "ephemeral_agents";
    type Reply = Ephemeral;
}

/// The conversations made ephemeral or no longer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
