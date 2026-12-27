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
    /// The global Manager updates setting: a manager's replies to team
    /// updates alert the owner as any reply does.
    #[serde(default)]
    pub team_updates: bool,
}

/// One manager's team.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamEntry {
    pub manager: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub choices: Choices,
    /// Its replies to team updates alert the owner (its own setting, else
    /// the global one).
    #[serde(default)]
    pub team_updates: bool,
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

/// Sets whether a manager's replies to team updates alert the owner. The
/// owner's and supervised plugins' alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTeamUpdates {
    /// The manager, by conversation or process key; the global setting
    /// when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub on: bool,
}

request!(SetTeamUpdates = "set_team_updates" => TeamUpdatesSet);

/// The setting now: the manager's conversation, and the value it holds
/// (the effective one for a manager).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct TeamUpdatesSet {
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient"
    )]
    pub agent: Option<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub on: bool,
}

/// A quiet schedule is about to prompt an agent, or did not: the worker keeps
/// which turns are quiet, so the scheduler, a process of its own, asks it. The
/// owner's and supervised plugins' alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuietSchedule {
    /// The agent's conversation key.
    pub agent: String,
    /// The schedule's ID: only its own prompt leaves the turn quiet.
    pub schedule: String,
    /// True before the prompt goes out: the turn it starts is quiet, and a
    /// schedule's. False when it did not go out: the mark is undone.
    pub on: bool,
}

request!(QuietSchedule = "quiet_schedule" => QuietScheduled);

/// The agent whose quiet turn was marked, or unmarked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct QuietScheduled {
    #[serde(deserialize_with = "super::lenient")]
    pub agent: String,
    #[serde(deserialize_with = "super::lenient")]
    pub on: bool,
}

/// Reads the owner's manual agent order (canonical conversation keys).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetAgentOrder {}

request!(GetAgentOrder = "agent_order" => AgentOrder);

/// Sets the relative order of sibling agents (canonical conversation or process keys).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAgentOrder {
    pub agents: Vec<String>,
}

request!(SetAgentOrder = "set_agent_order" => AgentOrder);

/// The owner's manual agent order, in order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct AgentOrder {
    #[serde(deserialize_with = "super::lenient")]
    pub order: Vec<String>,
}

/// The owner's pins.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetPins {}

request!(GetPins = "pins" => Pins);

/// Pins or unpins one agent (a conversation or process key) or one project
/// (its name); a project pins before the pinned project `before` names.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

request!(SetPin = "set_pin" => Pins);

/// The owner's pins: agents by conversation key in the order pinned,
/// projects by name in pin order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Pins {
    #[serde(deserialize_with = "super::lenient")]
    pub agents: Vec<String>,
    #[serde(deserialize_with = "super::lenient")]
    pub projects: Vec<String>,
}

/// Reads the agents in the list order every client shows (docs/protocol.md,
/// List order), as the worker computes it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetListOrder {}

request!(GetListOrder = "list_order" => ListOrder);

/// Every agent `list_agents` lists and every conversation `list_history` lists
/// that no live agent holds, in display order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ListOrder {
    /// The Master's key, above every section; absent when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master: Option<String>,
    /// The projects in order: Chats, pinned projects in pin order, then the rest.
    #[serde(deserialize_with = "super::lenient")]
    pub sections: Vec<ListOrderSection>,
}

/// One project's agents in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListOrderSection {
    /// The project's name, as `list_agents` gives it; empty for agents in none.
    pub project: String,
    /// Its rows in display order, each manager followed by its team at any depth.
    pub rows: Vec<ListOrderRow>,
}

/// One row of a section: an agent, and where it sits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListOrderRow {
    /// Its conversation key, else its process key. An agent with several
    /// managers has a row beneath each.
    pub key: String,
    /// How many managers above it the row is listed beneath, 0 to 8; its
    /// manager is the nearest row above it one level up.
    pub depth: u32,
    /// The group it sorts in among its siblings; a reorder moves it only within it.
    pub band: vendetta_app_wire::ListBand,
    /// On a top-level row of a member none of whose managers share its
    /// project: its oldest manager's key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// On a nested row whose agent's project differs from its manager's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
}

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
    /// The agent that deletes it, by conversation or process key, for a caller
    /// no agent runs: `VENDETTA_AGENT`. The agent that runs the caller wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    /// The owner's deletion of a conversation that has exited, as
    /// `delete_history` deletes one: kept or leading a team alike, and refused
    /// while a process runs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exited: bool,
    /// How long ago the owner asked, when its computer was off then: refused if it is not proved unused since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_ms_ago: Option<i64>,
    /// When that was, by the clock of whoever noted it: refused if it was used or started again
    /// since. The earlier of the two counts: either clock may be wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unused_since_ms: Option<i64>,
    /// Refused if the owner keeps it, `exited` too: asked for one who does not speak for them. The
    /// worker or sandbox that has it decides, by what is kept there now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unless_kept: bool,
    /// Asked for its manager, on another worker or outside its sandbox: refused what a manager is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_manager: bool,
}

request!(DeleteAgent = "delete_agent" => AgentDeleted);

/// Why a manager is refused a declared agent.
pub const DECLARED: &str = "Its project's vendetta.toml declares it; only the owner deletes it";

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
    /// As [`super::agents::Closed::continues`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// Its worker is off: the deletion waits for it, and nothing is deleted yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion: Option<super::deletions::DeletionAsked>,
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
