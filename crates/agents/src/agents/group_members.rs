//! `group-members.json`: which agents here are members of group chats, and
//! the turns those groups gave them (docs/protocol.md, "Group members"). Ids
//! and states only, never text. A membership is set by the group's keeper
//! before the keeper saves its member; a turn is recorded, synced, before it
//! is submitted, and one with a record is never submitted again.
use crate::agents::kept::Store;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use vendetta_protocol::rpc::groups::{GroupTurnStart, Member, Place, TurnStarted};

/// How long a turn's record is kept: replies are tied to it by its ID.
const TURN_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// How long the record of a turn nothing was sent for is: long enough that no
/// call for it is still on its way.
const REJECTED_MS: i64 = 2 * 24 * 60 * 60 * 1000;
const MAX_MEMBERS: usize = 4096;
const MAX_TURNS: usize = 16 * 1024;
/// Conversations a member was in and its keeper has not read to the end.
const MAX_BEFORE: usize = 32;

/// An agent's part in one group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub group: String,
    pub no: u32,
    /// The keeper's worker; none for this one, and in a sandbox for its host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeper: Option<String>,
    pub place: Place,
    /// The sandbox it runs in, whose own worker keeps its turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// Its conversation key, the process key until its harness names one.
    pub conversation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub process: String,
    /// The conversations it was in before, oldest first, from the one its
    /// keeper reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<String>,
}

impl Membership {
    pub fn is(&self, member: &Member) -> bool {
        self.group == member.group && self.no == member.no
    }

    /// Whether this is the agent with these keys.
    pub fn runs(&self, conversation: &str, process: &str) -> bool {
        (!conversation.is_empty() && self.conversation == conversation)
            || (!process.is_empty() && self.process == process)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Recorded, and perhaps submitted: only the transcript says. On the host
    /// of a sandbox: passed on, and its own worker says.
    Sending,
    /// The agent took it.
    Taken,
    /// Nothing was sent, and nothing will be.
    Rejected,
    /// Nobody saw it taken.
    NotConfirmed,
}

/// One turn a group gave a member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    pub group: String,
    pub no: u32,
    pub conversation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub process: String,
    pub at_ms: i64,
    pub state: State,
    /// Where the transcript ended just before the submit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The group stopped it: no prompt of it goes again.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stopped: bool,
    /// Its stop is still to be carried out.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stopping: bool,
    /// It is the agent's current or latest turn, quiet in its own chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<Latest>,
    /// What its call was answered, for the next one under its ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<TurnStarted>,
}

impl Turn {
    /// The record of `member`'s turn `id`, before anything is known of it.
    pub fn new(id: &str, member: &Member, state: State) -> Self {
        Self {
            id: id.to_owned(),
            group: member.group.clone(),
            no: member.no,
            conversation: String::new(),
            process: String::new(),
            at_ms: vendetta_protocol::now_ms_i64(),
            state,
            cursor: None,
            stopped: false,
            stopping: false,
            latest: None,
            answer: None,
        }
    }

    /// What a call for it is answered, once it has a record: its member's
    /// alone.
    pub fn answered(&self, member: &Member) -> Result<TurnStarted> {
        ensure!(
            self.group == member.group && self.no == member.no,
            "This turn is another member's"
        );
        Ok(self.answer.clone().unwrap_or(TurnStarted {
            not_confirmed: true,
            ..TurnStarted::default()
        }))
    }
}

/// Records that the turn `args` asks for did not start, and never will under
/// its ID, answered with `answer`; or answers as the record it has says.
pub fn refuse(args: &GroupTurnStart, answer: TurnStarted) -> Result<TurnStarted> {
    let claimed = update(|groups| {
        groups.claim(Turn {
            answer: Some(answer.clone()),
            ..Turn::new(&args.turn, &args.member, State::Rejected)
        })
    })?;
    match claimed {
        Claimed::New => Ok(answer),
        Claimed::Known(turn) => turn.answered(&args.member),
    }
}

/// How an agent's latest turn stands, for the worker after this one
/// ([`crate::agents::relay`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Latest {
    /// When the harness says its turn started, once a listing showed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// What its harness calls it, where it names its turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness_turn: Option<String>,
    /// When it ended, once a listing showed it over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// Another prompt joined it while it ran: it alerts as any turn does.
    #[serde(skip_serializing_if = "is_false")]
    pub joined: bool,
    /// Its worker restarted, and nothing said yet whether what runs is it or a
    /// later turn: that alerts as any does, and no Stop ends it.
    #[serde(skip_serializing_if = "is_false")]
    pub unsure: bool,
}

impl Latest {
    /// What runs answers another prompt too, or may.
    pub const fn shared(&self) -> bool {
        self.joined || self.unsure
    }
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde's own shape")]
const fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Groups {
    pub members: Vec<Membership>,
    pub turns: Vec<Turn>,
}

vendetta_instance::instance_local! {
    static GROUPS: Store<Groups> = Store::new(
        "group-members.json",
        "group-members.lock",
        "group memberships",
    )
    .max_bytes(16 * 1024 * 1024);
}

/// The saved memberships and turns; none while they cannot be read.
pub fn current() -> Arc<Groups> {
    GROUPS.current()
}

/// The same, or why they cannot be read; auto-delete deletes nothing then.
pub fn checked() -> Result<Arc<Groups>, String> {
    GROUPS.checked()
}

/// Changes them, saved whole and synced before this returns.
pub fn update<T>(change: impl FnOnce(&mut Groups) -> Result<T>) -> Result<T> {
    GROUPS.update(change)
}

/// Whether a turn's record was new.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claimed {
    /// Recorded now: this call alone may submit it.
    New,
    /// It has a record: this one, as it stands.
    Known(Box<Turn>),
}

impl Groups {
    pub fn member(&self, member: &Member) -> Option<&Membership> {
        self.members.iter().find(|known| known.is(member))
    }

    /// The memberships of the agent with these keys.
    pub fn of<'a>(
        &'a self,
        conversation: &'a str,
        process: &'a str,
    ) -> impl Iterator<Item = &'a Membership> {
        self.members
            .iter()
            .filter(move |member| member.runs(conversation, process))
    }

    /// Sets a membership, in place of the one that number had.
    pub fn join(&mut self, membership: Membership) -> Result<()> {
        ensure!(
            !membership.group.is_empty() && !membership.conversation.is_empty(),
            "A membership needs a group and an agent"
        );
        match self
            .members
            .iter_mut()
            .find(|known| known.group == membership.group && known.no == membership.no)
        {
            // The same join again: what it was in before is still to be read.
            Some(known) if known.conversation == membership.conversation => {
                let before = std::mem::take(&mut known.before);
                *known = Membership {
                    before,
                    ..membership
                };
            }
            Some(known) => *known = membership,
            None => self.members.push(membership),
        }
        ensure!(self.members.len() <= MAX_MEMBERS, "Too many group members");
        Ok(())
    }

    /// Ends memberships: their turns are their own chats' from now. Returns
    /// whether any did.
    pub fn leave(&mut self, gone: impl Fn(&Membership) -> bool) -> bool {
        let before = self.members.len();
        self.members.retain(|member| !gone(member));
        let ended = self.members.len() != before;
        if ended {
            let members = &self.members;
            for turn in &mut self.turns {
                let member =
                    |member: &Membership| member.group == turn.group && member.no == turn.no;
                if !members.iter().any(member) {
                    turn.latest = None;
                }
            }
        }
        ended
    }

    /// Conversations were deleted, by their keys: the members in one leave.
    /// One whose process went on to another conversation stays in that.
    pub fn forget(&mut self, deleted: impl Fn(&str) -> bool) -> bool {
        self.leave(|member| deleted(&member.conversation))
    }

    pub fn turn(&self, id: &str) -> Option<&Turn> {
        self.turns.iter().find(|turn| turn.id == id)
    }

    pub fn turn_mut(&mut self, id: &str) -> Option<&mut Turn> {
        self.turns.iter_mut().find(|turn| turn.id == id)
    }

    /// Records `turn` before anything is sent, or gives the record its ID has.
    pub fn claim(&mut self, turn: Turn) -> Result<Claimed> {
        if let Some(known) = self.turn(&turn.id) {
            if known.group != turn.group || known.no != turn.no {
                bail!("This turn is another member's");
            }
            return Ok(Claimed::Known(Box::new(known.clone())));
        }
        self.prune(turn.at_ms);
        ensure!(self.turns.len() < MAX_TURNS, "Too many group turns");
        self.turns.push(turn);
        Ok(Claimed::New)
    }

    /// Drops records past their time.
    fn prune(&mut self, now_ms: i64) {
        self.turns.retain(|turn| {
            let kept = if turn.state == State::Rejected && !turn.stopped {
                REJECTED_MS
            } else {
                TURN_MS
            };
            now_ms.saturating_sub(turn.at_ms) < kept
        });
    }

    /// Whether the latest turn of `conversation` is a group's that was
    /// stopped, and answers nobody else: Vendetta does not go on with it.
    pub fn stopped(&self, conversation: &str) -> bool {
        self.turns.iter().any(|turn| {
            turn.stopped
                && turn.latest.as_ref().is_some_and(|latest| !latest.shared())
                && turn.conversation == conversation
        })
    }

    /// Turn `id` is its conversation's latest from now, and no other.
    pub fn latest(&mut self, id: &str) {
        let Some(conversation) = self.turn(id).map(|turn| turn.conversation.clone()) else {
            return;
        };
        for turn in &mut self.turns {
            if turn.id == id {
                turn.latest = Some(Latest::default());
            } else if turn.conversation == conversation {
                turn.latest = None;
            }
        }
    }

    /// Follows each member to the conversation its process runs now (a
    /// `/clear`), and to the process its conversation runs in now (a resume).
    /// `ran` gives the conversations a process ran, oldest first. Returns
    /// whether anything changed.
    pub fn follow(&mut self, listed: &[Listed], ran: impl Fn(&str) -> Vec<String>) -> bool {
        let moves = self.moves(listed, ran);
        let changed = !moves.is_empty();
        for (at, member) in moves {
            self.members[at] = member;
        }
        changed
    }

    /// The memberships [`Groups::follow`] would change, by their place in the
    /// list, as they would be then.
    pub fn moves(
        &self,
        listed: &[Listed],
        ran: impl Fn(&str) -> Vec<String>,
    ) -> Vec<(usize, Membership)> {
        let mut moves: Vec<(usize, Membership)> = Vec::new();
        for (at, member) in self.members.iter().enumerate() {
            // A sandbox's own worker follows its agents.
            if member.sandbox.is_some() {
                continue;
            }
            if let Some(now) = listed
                .iter()
                .find(|agent| agent.conversation == member.conversation)
            {
                if member.process != now.process {
                    let process = now.process.clone();
                    moves.push((
                        at,
                        Membership {
                            process,
                            ..member.clone()
                        },
                    ));
                }
                continue;
            }
            // One its harness has not named yet is followed once it has.
            let Some(now) = listed.iter().find(|agent| {
                !member.process.is_empty()
                    && agent.process == member.process
                    && agent.conversation != agent.process
            }) else {
                continue;
            };
            // Another member of this group already: one agent is one member.
            if self
                .members
                .iter()
                .chain(moves.iter().map(|(_, moved)| moved))
                .any(|other| other.group == member.group && other.conversation == now.conversation)
            {
                continue;
            }
            let ran = ran(&member.process);
            let place = |key: &str| ran.iter().position(|conversation| conversation == key);
            let (was, is) = (place(&member.conversation), place(&now.conversation));
            // An older listing than one it was followed by already.
            if was.zip(is).is_some_and(|(was, is)| is < was) {
                continue;
            }
            let between = was.map_or(&[][..], |was| &ran[was + 1..is.unwrap_or(ran.len())]);
            let mut member = member.clone();
            let left = std::mem::replace(&mut member.conversation, now.conversation.clone());
            for conversation in std::iter::once(&left).chain(between) {
                if *conversation != member.process {
                    member.before.retain(|before| before != conversation);
                    member.before.push(conversation.clone());
                }
            }
            let over = member.before.len().saturating_sub(MAX_BEFORE);
            member.before.drain(..over);
            moves.push((at, member));
        }
        moves
    }

    /// Whether [`Groups::rename`] would change anything.
    pub fn renames(&self, named: &[(String, String)]) -> bool {
        let members = self
            .members
            .iter()
            .flat_map(|member| std::iter::once(&member.conversation).chain(&member.before));
        let mut keys = members.chain(self.turns.iter().map(|turn| &turn.conversation));
        !named.is_empty() && keys.any(|key| named.iter().any(|(process, _)| process == key))
    }

    /// Moves process keys to the conversations their harnesses named.
    pub fn rename(&mut self, named: &[(String, String)]) -> bool {
        let mut changed = false;
        let mut to = |key: &mut String| {
            if let Some((_, conversation)) = named.iter().find(|(process, _)| process == key) {
                key.clone_from(conversation);
                changed = true;
            }
        };
        for member in &mut self.members {
            to(&mut member.conversation);
            member.before.iter_mut().for_each(&mut to);
        }
        for turn in &mut self.turns {
            to(&mut turn.conversation);
        }
        changed
    }
}

/// A listed agent, by its keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    pub conversation: String,
    pub process: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn membership(group: &str, no: u32, conversation: &str, process: &str) -> Membership {
        Membership {
            group: group.into(),
            no,
            keeper: None,
            place: Place::Own {},
            sandbox: None,
            conversation: conversation.into(),
            process: process.into(),
            before: Vec::new(),
        }
    }

    fn turn(id: &str, at_ms: i64, state: State) -> Turn {
        Turn {
            id: id.into(),
            group: "g".into(),
            no: 1,
            conversation: "c1".into(),
            process: "p1".into(),
            at_ms,
            state,
            cursor: None,
            stopped: false,
            stopping: false,
            latest: None,
            answer: None,
        }
    }

    fn listed(conversation: &str, process: &str) -> Listed {
        Listed {
            conversation: conversation.into(),
            process: process.into(),
        }
    }

    fn none(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn a_file_with_what_a_later_build_added_still_loads() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        let latest = Some(Latest::default());
        let first = Turn {
            latest,
            ..turn("a", 1, State::Taken)
        };
        groups.claim(first).unwrap();
        let mut saved = serde_json::to_value(&groups).unwrap();
        for place in ["", "/members/0", "/turns/0", "/turns/0/latest"] {
            saved.pointer_mut(place).unwrap()["added_later"] = serde_json::json!(1);
        }
        assert_eq!(serde_json::from_value::<Groups>(saved).unwrap(), groups);
    }

    #[test]
    fn a_turn_with_a_record_is_claimed_once() {
        let mut groups = Groups::default();
        let first = turn("a", 1, State::Sending);
        assert_eq!(groups.claim(first.clone()).unwrap(), Claimed::New);
        groups.turn_mut("a").unwrap().state = State::Taken;
        // Also much later, whatever the request ledger still knows.
        let again = groups
            .claim(turn("a", 25 * 60 * 60 * 1000, State::Sending))
            .unwrap();
        assert!(matches!(again, Claimed::Known(known) if known.state == State::Taken));
        // Another member's call cannot take its answer.
        let other = Turn { no: 2, ..first };
        assert!(groups.claim(other).is_err());
    }

    #[test]
    fn records_go_when_no_call_or_reply_can_need_them() {
        let mut groups = Groups::default();
        groups.claim(turn("taken", 0, State::Taken)).unwrap();
        groups.claim(turn("rejected", 0, State::Rejected)).unwrap();
        let stopped = Turn {
            stopped: true,
            ..turn("stopped", 0, State::Rejected)
        };
        groups.claim(stopped).unwrap();
        let ids = |groups: &Groups| -> Vec<String> {
            groups.turns.iter().map(|turn| turn.id.clone()).collect()
        };
        groups.claim(turn("x", REJECTED_MS, State::Taken)).unwrap();
        assert_eq!(ids(&groups), ["taken", "stopped", "x"]);
        groups.claim(turn("y", TURN_MS, State::Taken)).unwrap();
        assert_eq!(ids(&groups), ["x", "y"]);
    }

    #[test]
    fn a_member_follows_its_process_through_clears_and_its_conversation_through_a_resume() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        assert!(!groups.follow(&[listed("c1", "p1")], none));
        // Cleared twice between two listings: the one between is kept, in order.
        let ran = |process: &str| {
            assert_eq!(process, "p1");
            ["c0", "c1", "c2", "c3"].map(str::to_owned).to_vec()
        };
        assert!(groups.follow(&[listed("c3", "p1")], ran));
        assert_eq!(groups.members[0].conversation, "c3");
        assert_eq!(groups.members[0].before, ["c1", "c2"]);
        // A listing made before that one, answered after it.
        assert!(!groups.follow(&[listed("c1", "p1")], ran));
        assert_eq!(groups.members[0].conversation, "c3");
        // Resumed in a new process, while the old one runs something else.
        assert!(groups.follow(&[listed("c9", "p1"), listed("c3", "p2")], none));
        assert_eq!(groups.members[0].process, "p2");
        assert_eq!(groups.members[0].conversation, "c3");
        // Exited: it stays where it was.
        assert!(!groups.follow(&[], none));
    }

    #[test]
    fn one_agent_is_one_member_of_a_group() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        groups.join(membership("g", 2, "c2", "p2")).unwrap();
        // The first resumes the second's conversation in its own process.
        assert!(groups.follow(&[listed("c2", "p1")], none));
        assert_eq!(groups.members[0].conversation, "c1");
        assert_eq!(groups.members[1].process, "p1");
    }

    #[test]
    fn a_process_key_becomes_the_conversation_its_harness_names() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "p1", "p1")).unwrap();
        let first = Turn {
            conversation: "p1".into(),
            ..turn("a", 1, State::Taken)
        };
        groups.claim(first).unwrap();
        let named = [("p1".to_owned(), "c1".to_owned())];
        assert!(groups.renames(&named));
        assert!(groups.rename(&named));
        assert!(!groups.renames(&named) && !groups.rename(&named));
        assert_eq!(groups.members[0].conversation, "c1");
        assert_eq!(groups.members[0].process, "p1");
        assert_eq!(groups.turns[0].conversation, "c1");
    }

    #[test]
    fn a_conversation_has_one_latest_turn_and_none_once_its_member_left() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        for id in ["a", "b"] {
            groups.claim(turn(id, 1, State::Taken)).unwrap();
            groups.latest(id);
        }
        let latest = |groups: &Groups| -> Vec<bool> {
            let turns = groups.turns.iter();
            turns.map(|turn| turn.latest.is_some()).collect()
        };
        assert_eq!(latest(&groups), [false, true]);
        // Stopped, it is not gone on with; an older one says nothing.
        groups.turn_mut("a").unwrap().stopped = true;
        assert!(!groups.stopped("c1"));
        groups.turn_mut("b").unwrap().stopped = true;
        assert!(groups.stopped("c1") && !groups.stopped("c2"));
        groups.turn_mut("b").unwrap().latest = Some(Latest {
            joined: true,
            ..Latest::default()
        });
        assert!(!groups.stopped("c1"));
        groups.turn_mut("b").unwrap().latest = Some(Latest {
            unsure: true,
            ..Latest::default()
        });
        assert!(!groups.stopped("c1"));
        // Removed: its later replies are no longer quiet.
        assert!(groups.leave(|member| member.no == 1));
        assert_eq!(latest(&groups), [false, false]);
        assert_eq!(groups.turns.len(), 2);
    }

    #[test]
    fn a_member_leaves_with_the_conversation_it_is_in_not_with_an_older_one() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        groups.join(membership("g", 2, "p2", "p2")).unwrap();
        // Cleared, and exited since: its old conversation's process is its own.
        assert!(groups.follow(&[listed("c2", "p1")], none));
        assert!(!groups.forget(|key| ["c1", "p1"].contains(&key)));
        assert!(groups.forget(|key| ["c2", "p1"].contains(&key)));
        assert_eq!(groups.members.len(), 1);
        // One its harness has not named goes by its process.
        assert!(groups.forget(|key| key == "p2"));
    }

    #[test]
    fn joining_again_keeps_what_is_still_to_be_read() {
        let mut groups = Groups::default();
        groups.join(membership("g", 1, "c1", "p1")).unwrap();
        groups.follow(&[listed("c2", "p1")], none);
        // The keeper asks again: its answer was lost.
        groups.join(membership("g", 1, "c2", "p1")).unwrap();
        assert_eq!(groups.members[0].before, ["c1"]);
        assert_eq!(groups.members.len(), 1);
    }
}
