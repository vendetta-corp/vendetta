//! The activity feed: what agents did that may alert, and where it went, for
//! any supervised plugin to page through (docs/protocol.md, "Activity").

use serde::{Deserialize, Serialize};

/// How many entries the worker keeps; older ones are gone.
pub const ACTIVITY_ENTRIES: usize = 512;

/// The entries after `after`, oldest first. Supervised plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivityRead {
    #[serde(default)]
    pub after: u64,
}

super::request!(ActivityRead = "activity" => Activity);

/// What [`ActivityRead`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Activity {
    #[serde(default)]
    pub events: Vec<ActivityEntry>,
    /// Entries after `after` are gone, or `after` is from an earlier worker:
    /// `events` holds all that are left.
    #[serde(default)]
    pub lost: bool,
    /// The newest entry's number, or 0 before any; page on with it.
    #[serde(default)]
    pub seq: u64,
    /// When this worker's feed began, in Unix milliseconds: another time says
    /// a restarted worker numbers its entries from 1 again.
    #[serde(default)]
    pub began_ms: i64,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    #[default]
    Finished,
    Question,
    Approval,
    Error,
    /// It hit its provider's usage limit; `text` says when it resets.
    Limited,
    Exited,
}

/// One thing an agent did, whether or not it alerted anyone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ActivityEntry {
    pub seq: u64,
    /// When the agent's state changed, in Unix milliseconds.
    pub at_ms: i64,
    pub kind: ActivityKind,
    pub conversation_key: String,
    pub process_key: String,
    pub provider: String,
    pub project: String,
    pub title: String,
    /// A finished turn's reply or what a question or error says, as one
    /// plain paragraph of at most 400 characters; empty when unknown.
    pub text: String,
    /// A finished turn's reply anchor; empty when unknown.
    pub anchor: String,
    pub route: ActivityRoute,
}

/// Where the worker sent it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ActivityRoute {
    /// The owner was alerted.
    pub owner: bool,
    /// The managers it was relayed to.
    pub managers: Vec<String>,
    /// The owner muted the agent.
    pub muted: bool,
    /// The agent is a team member, or a manager.
    pub member: bool,
    pub manager: bool,
    /// The agent is the Master.
    pub master: bool,
    /// A manager's reply to a team update its worker sent quietly: the
    /// worker hearing it from a sandbox alerts nobody for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// The turn is a group chat's: no manager hears of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group: bool,
}

#[cfg(test)]
mod quiet_tests {
    use super::*;

    #[test]
    fn a_route_says_quiet_only_when_it_is() {
        let quiet = ActivityRoute {
            quiet: true,
            ..ActivityRoute::default()
        };
        let sent = serde_json::to_value(&quiet).unwrap();
        assert_eq!(sent["quiet"], true);
        assert_eq!(
            serde_json::from_value::<ActivityRoute>(sent).unwrap(),
            quiet
        );
        let plain = serde_json::to_value(ActivityRoute::default()).unwrap();
        assert!(plain.get("quiet").is_none(), "{plain}");
        let older = serde_json::from_value::<ActivityRoute>(
            serde_json::json!({"owner": true, "managers": [], "muted": false, "member": false,
                "manager": false, "master": false}),
        )
        .unwrap();
        assert!(!older.quiet);
    }
}
