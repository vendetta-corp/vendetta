//! Group chats, a member's side: what the worker that keeps a group (its
//! keeper) asks of the worker that runs a member's agent (docs/protocol.md,
//! "Group members"). For a keeper alone: never an agent, a person, or a host
//! Vendetta made.

use super::{off, request};
use crate::rpc::control::Done;
use serde::{Deserialize, Serialize};

/// Where an agent works. A group has one place for its life, and its members
/// all work there: no text crosses a sandbox's edge.
///
/// `worker` is as the reader sees it: another worker's id, none for its own
/// ([`Place::passed`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    /// The owner's own computers, outside every sandbox and made host.
    Own {},
    /// One sandbox: the worker that runs it, its name there, and when its
    /// record was made, so one made again under its name is another.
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

/// Who passes a group call on, and to whom, as the coordinator says it with
/// every one: never the caller's own word.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    /// The keeper's worker, one of the owner's own.
    pub caller: String,
    /// The worker called.
    pub worker: String,
    /// The worker called runs on a host Vendetta made.
    #[serde(default, skip_serializing_if = "off")]
    pub made: bool,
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

/// Why an agent cannot join, or its turn did not start. Clients have the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It works, or a prompt waits for it.
    Working,
    Question,
    Approval,
    /// At its usage limit, until `resets_ms`.
    Limit,
    /// At a usage limit whose reset is not known.
    LimitUnknown,
    /// Its limit reset, and Vendetta's own prompt to go on comes first.
    Resuming,
    /// Its terminal or harness does not take input now.
    NoInput,
    /// Escape was pressed in its terminal: it takes prompts again once
    /// something is typed there.
    Escaped,
    Starting,
    /// It is in another conversation than the prompt was written for.
    Conversation,
    /// Its file sent with the turn is not here.
    Files,
    /// The turn was stopped before it came.
    Stopped,
    /// Its call came again without its text, and nothing was sent before.
    Unsent,
    /// It exited, and is not started: nobody who may start it asks
    /// ([`Resume`]), or its start failed.
    Exited,
    /// The owner stopped it, or it kept failing: only the owner's ask starts
    /// it.
    Paused,
    /// Nothing runs it and it cannot be resumed.
    Gone,
    /// Not in this group, or no longer.
    NotMember,
    /// It works in another place than the group.
    Place,
    Master,
    /// Another person's agent, shared with the owner.
    Shared,
    /// Its harness keeps no transcripts.
    NoTranscripts,
}

/// Whether an agent may join a group, and with `join`, its joining.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupMember {
    /// Its conversation or process key, as its worker has it.
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Member>,
}

request!(GroupMember = "group_member" => MemberState);

/// What a keeper learns of an agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemberState {
    /// It may join; with `join`, it did.
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Why>,
    /// Where it works; none when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub conversation: String,
    #[serde(flatten)]
    pub standing: Standing,
    /// With `join`: where reading its replies starts, none at its
    /// conversation's start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// What holds of a member now, said with every answer about it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Standing {
    /// Its mode is known to ask the owner before it acts.
    #[serde(default, skip_serializing_if = "off")]
    pub asks: bool,
    /// The people its project is shared with, who read its chat.
    #[serde(default)]
    pub shared_with: Vec<String>,
}

// In order: the later one starts more.
/// Whose word a turn brings, where its agent exited.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Resume {
    /// A person's: it starts again, unless the owner stopped it.
    Person,
    /// The owner's: it starts again, and one they stopped is stopped no
    /// longer.
    Owner,
}

/// Starts a turn: one prompt from the group. Asked again under the same
/// `turn`, it is submitted once and answers the same. Without `text` it only
/// asks what became of the turn: one never sent is refused for good.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupTurnStart {
    /// Its conversation or process key, as its worker has it.
    pub agent: String,
    pub member: Member,
    /// 16 lowercase hex digits, standing for this exact text.
    pub turn: String,
    /// The conversation the text was written for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conversation: String,
    /// The whole prompt ([`crate::group_prompt`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Files sent before ([`GroupFile`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TurnFile>,
    /// Who may start the agent if it exited; none for an ask of an agent's,
    /// which starts nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
}

request!(GroupTurnStart = "group_turn_start" => TurnStarted);

/// A piece of a file a turn will carry, sent before it: at most 4 MiB, in
/// order, the first without `upload`. Kept a day.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupFile {
    /// Its conversation or process key, as its worker has it.
    pub agent: String,
    pub member: Member,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<String>,
    pub offset: u64,
    /// The whole file's size.
    pub size: u64,
    /// 1 to 16 letters and digits.
    pub extension: String,
    /// The piece, base64.
    pub data: String,
}

request!(GroupFile = "group_file" => GroupFileStaged);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupFileStaged {
    pub upload: String,
    /// All of it is here.
    #[serde(default)]
    pub whole: bool,
}

/// A file of a turn's message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnFile {
    /// The message it came with, by its place in the prompt, from 0.
    pub entry: usize,
    /// The upload that brought it.
    pub upload: String,
}

/// What became of a turn: exactly one of `taken`, `rejected`, `not_confirmed`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TurnStarted {
    /// The agent took it.
    #[serde(default, skip_serializing_if = "off")]
    pub taken: bool,
    /// Nothing was sent, and nothing will be under this id.
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    /// It may have been sent: nobody saw it taken.
    #[serde(default, skip_serializing_if = "off")]
    pub not_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Why>,
    /// With `limit`: when it resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<i64>,
    /// With `conversation`: the one it is in now, read from its start once the
    /// old one is read to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(flatten)]
    pub standing: Standing,
}

impl TurnStarted {
    /// Nothing was sent, and nothing will be under this id.
    pub fn refused(why: Why) -> Self {
        Self {
            rejected: true,
            reason: Some(why),
            ..Self::default()
        }
    }
}

/// Stops a turn: interrupted once it can be, never another prompt's; one not
/// seen yet will not start.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupTurnStop {
    /// Its conversation or process key, as its worker has it.
    pub agent: String,
    pub member: Member,
    pub turn: String,
}

request!(GroupTurnStop = "group_turn_stop" => TurnStopped);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TurnStopped {
    /// It is over, or never started. Else it ends once it can.
    #[serde(default)]
    pub over: bool,
}

/// Ends the membership `gone`; or, with `kept`, the keeper's whole list, each
/// one it has here that is not in it: sent whenever a link comes up.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupLeave {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<Kept>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Vec<Kept>>,
}

request!(GroupLeave = "group_leave" => Done);

/// A membership its keeper still has.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub group: String,
    pub no: u32,
}

/// The turn a listed agent runs, or ran last, for a group (`list_agents`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListedTurn {
    pub group: String,
    pub no: u32,
    pub turn: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_names_a_worker_as_its_reader_sees_it() {
        let sandbox = |worker: Option<&str>| Place::Sandbox {
            worker: worker.map(str::to_owned),
            name: "shop".into(),
            created_ms: 5,
        };
        // The keeper `a` to the member's worker `b`: its own, `b`'s, a third's.
        assert_eq!(sandbox(None).passed("a", "b"), sandbox(Some("a")));
        assert_eq!(sandbox(Some("b")).passed("a", "b"), sandbox(None));
        assert_eq!(sandbox(Some("c")).passed("a", "b"), sandbox(Some("c")));
        // There and back is the same place.
        for place in [
            sandbox(None),
            sandbox(Some("b")),
            sandbox(Some("c")),
            Place::Host {
                worker: Some("b".into()),
            },
            Place::Own {},
        ] {
            assert_eq!(place.clone().passed("a", "b").passed("b", "a"), place);
        }
    }

    #[test]
    fn answers_leave_out_what_does_not_hold() {
        assert_eq!(
            serde_json::to_value(TurnStarted::refused(Why::LimitUnknown)).unwrap(),
            serde_json::json!({"rejected": true, "reason": "limit_unknown", "shared_with": []})
        );
    }

    #[test]
    fn a_call_that_only_asks_names_the_turn_alone() {
        let asks = serde_json::json!({"agent": "c1", "turn": "7c1f09ab52e6d344",
            "member": {"group": "g", "no": 1, "place": {"kind": "own"}}});
        let call: GroupTurnStart = serde_json::from_value(asks.clone()).unwrap();
        assert_eq!((call.text.as_ref(), call.resume), (None, None));
        assert_eq!(serde_json::to_value(call).unwrap(), asks);
        let word = |resume| serde_json::from_value::<Resume>(serde_json::json!(resume)).unwrap();
        assert_eq!(
            (word("person"), word("owner")),
            (Resume::Person, Resume::Owner)
        );
    }
}
