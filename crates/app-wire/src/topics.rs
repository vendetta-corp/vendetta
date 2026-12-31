//! Chat topic state, git status, pins, and tool call summaries.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// How long after the owner's Stop a chat whose agent has not exited offers
/// Force stop (`Topic::stopping_ms`); the worker's `FORCE_STOP_AFTER_MS`.
pub const FORCE_STOP_AFTER_MS: i64 = 10_000;

/// [`Topic::lacks`], none where a later version has a reason this one does not know: the chat stays.
pub fn known_lacks<'de, D: serde::Deserializer<'de>>(
    given: D,
) -> Result<Option<TopicLacks>, D::Error> {
    let given = serde_json::Value::deserialize(given)?;
    Ok(serde_json::from_value(given).unwrap_or_default())
}

/// An agent chat.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Topic {
    pub id: String,
    /// The agent's name, without status symbols, icons, or the project.
    pub title: String,
    pub state: TopicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub master: bool,
    /// The agent manages a team: the chats whose `managers` name it.
    pub manager: bool,
    /// On a manager's chat: its replies to team updates alert the owner as
    /// any reply does (its own Manager updates setting, else the global one);
    /// absent on any other chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_updates: Option<bool>,
    /// The chats of the managers whose teams this agent is in, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managers: Vec<String>,
    /// On an idle or team-working manager's chat: the member its team waits for or works
    /// through, at any depth; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_member: Option<TopicMember>,
    /// The newest message read on any device.
    pub read: String,
    pub created_ms: Millis,
    /// The picture the owner chose, shown in place of the chat's initials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Avatar>,
    /// The tool calls the running agent has started and not yet finished,
    /// oldest first, or with none open the turn's newest, done: live state,
    /// never history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolCall>,
    /// The agent's subagents its harness lists as working, oldest started
    /// first, whatever the chat's state (background ones outlive a turn):
    /// live state, never history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<Subagent>,
    /// The pages pinned to this chat, in the order they were pinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<Pin>,
    /// The agent is muted: its chat notifies no one, but for its alerts.
    pub muted: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// It goes once idle for the server's `ephemeral_after_ms`; its
    /// `deletes_ms`, live or stopped, is when, while it stays idle.
    pub ephemeral: bool,
    /// Its session reloads for new tools the admin shared once it is idle;
    /// live state, never history.
    pub reload_pending: bool,
    /// When its agent's status was last reported, while it reports no more
    /// (its harness's native bridge stopped): its state is stale since then; live
    /// state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_ms: Option<Millis>,
    /// While `limited`: when its provider's usage limit resets, where its
    /// harness knows; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_ms: Option<Millis>,
    /// While `running` only for background work its ended turn left (sub-agents,
    /// shells, tasks; not servers): clients show it as background work since the
    /// turn ended, never as a running turn; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<TopicBackground>,
    /// The commands, watchers, servers and other tasks its agent runs in the
    /// background now, in a turn or after it; not its `subagents`. `agent_jobs`
    /// tells of them; live state, never history.
    #[serde(default, skip_serializing_if = "crate::live::is_zero")]
    pub running_jobs: u32,
    /// While `running` a turn (not `background`): when the turn began, by the
    /// worker, so its elapsed time reads the same on every client and open;
    /// live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_ms: Option<Millis>,
    /// Its harness's permission mode (`default`, `plan`, …) as it reports it,
    /// for the composer; absent where the harness reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// Its agent runs without a terminal: no pane to attach to or view.
    /// Live state, never history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    /// When the model or effort its agent's next prompt runs with last changed, or
    /// its context was compacted: a client that shows them reads `info` again when
    /// this moves; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_ms: Option<Millis>,
    /// While its agent compacts its conversation, as its harness says: when that
    /// began. Clients say "Compacting…" where they show it at work, whatever its
    /// `state`; its messages stay as they are. Live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_ms: Option<Millis>,
    /// When the owner's Stop reached its agent, while it has not exited: clients
    /// show it stopping, and Force stop (`agents force_stop`) once
    /// `FORCE_STOP_AFTER_MS` passed; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopping_ms: Option<Millis>,
    /// Its agent runs an older build of its harness than a launch starts now:
    /// clients show "update available" with Restart (`agents restart`); live
    /// state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_build: Option<StaleBuild>,
    /// The owner deleted it while its computer was off, and it stays until that computer is back:
    /// clients say so (`TopicDeletion::says`) and take it back (`agents take_back_deletion`);
    /// live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion: Option<TopicDeletion>,
    /// The chat is kept in the message log: an app draws it from there, and of what comes live only
    /// what is not a row yet. Absent, it is drawn from its messages, which are those since the
    /// server started: the log has nothing of it yet, or no more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<ChatInLog>,
    /// The same of a chat someone shares, in their log: of its rows an app keeps nothing on the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_log: Option<ChatInLog>,
    /// Why its messages from before the server started are not there, while the message log has
    /// nothing of it. Clients say so, never show an empty chat; live state, never history. A reason
    /// a reader does not know is none.
    #[serde(
        default,
        deserialize_with = "known_lacks",
        skip_serializing_if = "Option::is_none"
    )]
    pub lacks: Option<TopicLacks>,
    /// Its agent exited and its conversation can't continue (its saved
    /// conversation or project is gone): why, as a sentence. Clients show it
    /// with Delete in place of the composer; live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// When auto-delete will remove this stopped conversation; absent while
    /// it is live, kept, otherwise exempt, or auto-delete is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project sandbox the agent runs in; absent for the host's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<AgentSandbox>,
    /// Another worker of the coordinator runs the agent; absent for the
    /// server's own (docs/app-protocol.md, "Workers").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<TopicWorker>,
    /// The checkout or worktree its agent works in, by which a project's
    /// chats are grouped; absent in Chats and for another person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<TopicCheckout>,
    /// The project file that declares the agent; absent for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this chat; absent for one's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// Who this chat is shared with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareTo>,
    /// A new agent's start, until it is ready: clients show it in place of
    /// the agent's state, and queue what the owner writes meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    /// The hash of the chat's conversation, as `vendetta://conversation/HASH`
    /// names it; a session's copies in other places share it, so only links
    /// go by it. Absent while none is bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// The chat's conversation in its own place, which no copy of its session
    /// elsewhere shares; every endpoint of a coordinator's fleet names it alike,
    /// though each gives the chat its own `id`. A client finds a chat an alert names, or
    /// one listed late, by this, and what acts on one chat names it by
    /// this. It changes when the worker joins or leaves a coordinator. Absent
    /// while none is bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_key: Option<String>,
    /// The harness provider ID (`claude`, `codex`, `omp`, `opencode`, …); absent while unbound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// While the owner has snoozed the chat: when it comes back, unless a
    /// question, an approval, an error or a new reply wakes it first. The
    /// owner's, the same on every device; absent once it wakes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until_ms: Option<Millis>,
    /// While the chat is settled (done with, never stopped or deleted): when
    /// and why. The owner's, the same on every device; absent once any new
    /// event brings it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<Settled>,
    /// What its agent's changes add up to and its pull request, where the
    /// worker knows them (the `diff` plugin's changes); live state, never history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<TopicGit>,
    /// The chat is a group's: who is in it, and how what was asked of them stands. No agent has
    /// this chat; it is drawn from its `log` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_chat: Option<TopicGroup>,
}

/// Where a pull request stands.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    Open,
    Merged,
    /// Closed without merging.
    Closed,
}

/// A chat's pull request.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicPull {
    pub number: u32,
    pub state: PullState,
}

/// What a row shows of its agent's work in git: the lines its open change
/// adds and removes (else its newest change's), and its pull request.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicGit {
    pub added: u32,
    pub removed: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<TopicPull>,
}

/// Why a chat settled.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettledWhy {
    /// The owner settled it.
    Manual,
    /// Its pull request merged.
    PrMerged,
    /// Its pull request closed unmerged.
    PrClosed,
    /// The owner read the final reply of an agent that exited with nothing uncommitted.
    Read,
    /// It sat idle for `[app] settle_after`.
    Idle,
}

/// A settled chat: when it settled and why.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Settled {
    pub at_ms: Millis,
    pub why: SettledWhy,
}

/// The member an idle manager's team waits for or works through, and what it needs.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicMember {
    /// Its chat, which clients open on a tap; absent where none is listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub state: TopicState,
    /// Who and what in words, as clients show it: "Spawn check codex needs a sign-in".
    pub text: String,
}

/// Background work that keeps a chat's ended turn running.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicBackground {
    /// The jobs left running, servers not counted.
    pub jobs: u32,
    /// When the turn ended.
    pub since_ms: Millis,
}

/// A page pinned to a chat, as its file now is.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The page's file name without `.html`; it stays the same as the agent
    /// rewrites the page.
    pub page: String,
    /// The page's `<title>`, or its file name made readable.
    pub title: String,
    /// The blob ID `fetch` returns the page's current content for.
    pub blob: String,
}

/// One tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub name: String,
    /// Its most telling input, shortened to one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Its result arrived: no call is open, and this was the turn's newest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// How far the deletion of a chat is that waits for its computer.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeletionState {
    /// Its computer is off: it can be taken back.
    Waits,
    /// Its computer was asked, and is deleting it.
    Sent,
    /// Its computer kept it, and nothing was deleted.
    Refused,
}

/// The owner's deletion of a chat whose computer was off.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicDeletion {
    pub state: DeletionState,
    /// Its computer's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    /// Why its computer kept it, once `refused`: a sentence without its full stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl TopicDeletion {
    /// What every client says of it.
    pub fn says(&self) -> String {
        let computer = self.computer.as_deref();
        match self.state {
            DeletionState::Waits => format!(
                "Will be deleted when {} is back",
                computer.unwrap_or("its computer")
            ),
            DeletionState::Sent => {
                format!("{} is deleting it", computer.unwrap_or("Its computer"))
            }
            DeletionState::Refused => {
                let why = self.reason.as_deref().unwrap_or("It was refused");
                match why.strip_prefix("It ") {
                    Some(rest) => format!("Not deleted: it {rest}"),
                    None => format!("Not deleted: {why}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deletion_says_what_it_waits_for_and_why_it_was_refused() {
        let says = |state, reason: Option<&str>, computer: Option<&str>| {
            let [reason, computer] = [reason, computer].map(|text| text.map(str::to_owned));
            let deletion = TopicDeletion {
                state,
                computer,
                reason,
            };
            deletion.says()
        };
        let waits = says(DeletionState::Waits, None, Some("mini"));
        assert_eq!(waits, "Will be deleted when mini is back");
        let unnamed = says(DeletionState::Sent, None, None);
        assert_eq!(unnamed, "Its computer is deleting it");
        let working = says(DeletionState::Refused, Some("It is working"), Some("mini"));
        assert_eq!(working, "Not deleted: it is working");
        let other = says(DeletionState::Refused, Some("Its project is gone"), None);
        assert_eq!(other, "Not deleted: Its project is gone");
    }
}
