//! The group chats that agents of this worker are members of, `group-members.json`: which member of
//! which group an agent is, who keeps that group, and the conversation it is in now. Only its
//! keeper adds to a group: the coordinator, or this worker itself. A membership follows its agent's
//! process over `/clear`, and its conversation into the process that resumes it.

use super::{kept::Store, message_log::inbox};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use vendetta_protocol::rpc::groups::Place;

/// The most memberships there are here.
const LIMIT: usize = 1024;

/// An agent as a member of one group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub group: String,
    pub no: u32,
    /// The coordinator that keeps the group, by the id it knows this worker by, as no other
    /// coordinator does; none for this worker itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeper: Option<String>,
    /// The group's place, as this worker sees it.
    pub place: Place,
    /// The conversation it is in, by its key; the process key until its harness names one.
    pub conversation: String,
    /// The process that runs it, or ran it last, by its key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub process: String,
    /// The turn that its keeper stopped last: it does not go on once a usage limit ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

impl Membership {
    fn is(&self, group: &str, no: u32) -> bool {
        self.group == group && self.no == no
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Groups {
    #[serde(default)]
    pub members: Vec<Membership>,
}

vendetta_instance::instance_local! {
    static GROUPS: Store<Groups> =
        Store::new("group-members.json", "group-members.lock", "group memberships");
}

vendetta_instance::instance_local! {
    static OFF: AtomicBool = const { AtomicBool::new(false) };
}

/// Says at the worker's start whether groups are switched on here (`[features] groups`).
pub fn switch(on: bool) {
    OFF.store(!on, Ordering::Release);
}

/// Whether nothing of a group is given here: its memberships and what waits for them stay.
pub fn are_off() -> bool {
    OFF.load(Ordering::Acquire)
}

/// The memberships; an error when they can't be read, so that nobody is taken for no member.
pub fn checked() -> Result<Arc<Groups>> {
    GROUPS.checked().map_err(anyhow::Error::msg)
}

pub fn update<R>(change: impl FnOnce(&mut Groups) -> Result<R>) -> Result<R> {
    GROUPS.update(change)
}

/// Whether `conversation` is where member `no` of `group` is now. Not where that can't be read.
pub fn is_in(group: &str, no: u32, conversation: &str) -> bool {
    checked().is_ok_and(|groups| {
        (groups.get(group, no)).is_some_and(|member| member.conversation == conversation)
    })
}

/// Ends the membership of member `no` of `group`, when `keeper` keeps that, and takes back what
/// waits for it; done also where there is none.
pub fn leave(keeper: Option<&str>, group: &str, no: u32) -> Result<()> {
    let groups = checked()?;
    if (groups.get(group, no)).is_some_and(|known| known.keeper.as_deref() != keeper) {
        return Ok(());
    }
    take_back(|of| of.group == group && of.no == no)?;
    forget(|member| member.is(group, no))
}

/// Ends the memberships that `which` picks, and takes back what waits for them.
pub fn end(which: impl Fn(&Membership) -> bool) -> Result<()> {
    let groups = checked()?;
    let ends: Vec<&Membership> = groups.members.iter().filter(|known| which(known)).collect();
    if ends.is_empty() {
        return Ok(());
    }
    take_back(|of| ends.iter().any(|known| known.is(&of.group, of.no)))?;
    // One that joined meanwhile stays, whatever `which` would say of it.
    forget(|known| {
        let mut ends = ends.iter();
        ends.any(|one| known.is(&one.group, one.no) && known.keeper == one.keeper)
    })
}

/// Ends the memberships that `which` picks, and leaves what waits for them.
pub fn forget(which: impl Fn(&Membership) -> bool) -> Result<()> {
    if !checked()?.members.iter().any(&which) {
        return Ok(());
    }
    update(|groups| {
        groups.members.retain(|known| !which(known));
        Ok(())
    })
}

/// Has the memberships of `group` be kept by `to`: a coordinator by the id it knows this worker by,
/// or this worker itself. Done again it changes nothing.
pub fn change_keeper(group: &str, to: Option<&str>) -> Result<()> {
    let changes = |known: &Membership| known.group == group && known.keeper.as_deref() != to;
    if !checked()?.members.iter().any(changes) {
        return Ok(());
    }
    update(|groups| {
        for known in groups.members.iter_mut().filter(|known| changes(known)) {
            known.keeper = to.map(str::to_owned);
        }
        Ok(())
    })
}

/// Takes back the turns that wait here for the members `whose` picks.
fn take_back(whose: impl Fn(&inbox::GroupTurn) -> bool) -> Result<()> {
    if !inbox::is_kept() || inbox::never_opens() {
        return Ok(());
    }
    // One that is given or handed back meanwhile is looked at again.
    for _ in 0..5 {
        let mut waits = inbox::unsettled()?;
        waits.retain(|message| {
            message.state == inbox::State::Waiting
                && message.kept.group.as_ref().is_some_and(&whose)
        });
        if waits.is_empty() {
            return Ok(());
        }
        for message in waits {
            message.settle(inbox::State::Cancelled, None)?;
        }
    }
    bail!("A turn of this member is just being given")
}

/// A listed agent, by its keys.
struct Listed<'a> {
    process: &'a str,
    conversation: &'a str,
}

/// Has the memberships go on with their agents, by a listing of `agents`.
pub fn follow(agents: &[serde_json::Value]) {
    if checked().is_ok_and(|groups| groups.members.is_empty()) {
        return;
    }
    let listed = agents.iter().filter_map(|agent| {
        Some(Listed {
            process: agent["process_key"].as_str()?,
            conversation: agent["conversation_key"].as_str()?,
        })
    });
    let listed = &listed.collect::<Vec<_>>();
    let last = |process: &str| super::history::last_conversation(process);
    if checked().is_ok_and(|groups| groups.followed(listed, last).is_some()) {
        let saved = update(|groups| {
            if let Some(now) = groups.followed(listed, last) {
                *groups = now;
            }
            Ok(())
        });
        match saved {
            Ok(()) => super::message_log::inbox::look(),
            Err(error) => eprintln!("Group chats: a member was not followed: {error:#}"),
        }
    }
}

impl Groups {
    pub fn get(&self, group: &str, no: u32) -> Option<&Membership> {
        self.members.iter().find(|member| member.is(group, no))
    }

    /// Member `no` of `group`, when `keeper` keeps that.
    pub fn of(&self, keeper: Option<&str>, group: &str, no: u32) -> Option<&Membership> {
        self.get(group, no)
            .filter(|known| known.keeper.as_deref() == keeper)
    }

    /// Notes that `turn` of member `no` of `group` was stopped.
    pub fn stopped(&mut self, group: &str, no: u32, turn: &str) {
        for known in self.members.iter_mut().filter(|known| known.is(group, no)) {
            known.stopped = Some(turn.to_owned());
        }
    }

    /// Adds `joins`, or takes it as that member's now when its keeper asks again: its chat may have
    /// gone on elsewhere and come back as another conversation. One agent is one member of a group:
    /// one that is in it under another number stays that. Answers the number it has.
    pub fn join(&mut self, joins: Membership) -> Result<u32> {
        ensure!(
            self.members
                .iter()
                .filter(|known| known.group == joins.group)
                .all(|known| known.keeper == joins.keeper && known.place == joins.place),
            "This group is kept elsewhere, or is of another place"
        );
        let already = self.members.iter().find(|known| {
            known.group == joins.group
                && known.no != joins.no
                && known.conversation == joins.conversation
        });
        if let Some(known) = already {
            return Ok(known.no);
        }
        let no = joins.no;
        match (self.members.iter_mut()).find(|known| known.is(&joins.group, joins.no)) {
            Some(known) => {
                *known = Membership {
                    stopped: known.stopped.take(),
                    ..joins
                };
            }
            None => {
                ensure!(
                    self.members.len() < LIMIT,
                    "Too many group memberships on this computer"
                );
                self.members.push(joins);
            }
        }
        Ok(no)
    }

    /// These memberships once each went on with its agent; none when nothing changed. `last` is the
    /// conversation a process is in by its own record, against a listing older than that.
    fn followed(&self, listed: &[Listed], last: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let mut now: Option<Self> = None;
        for (at, member) in self.members.iter().enumerate() {
            let runs = |agent: &&Listed| agent.conversation == member.conversation;
            let went = match listed.iter().find(runs) {
                Some(agent) if agent.process == member.process => continue,
                // A resume.
                Some(agent) => agent,
                None => {
                    let its = |agent: &&Listed| {
                        !member.process.is_empty()
                            && agent.process == member.process
                            && agent.conversation != agent.process
                    };
                    let Some(agent) = listed.iter().find(its) else {
                        continue;
                    };
                    agent
                }
            };
            if last(went.process).is_some_and(|last| last != went.conversation) {
                continue;
            }
            let members = &now.as_ref().unwrap_or(self).members;
            let taken = members.iter().enumerate().any(|(other_at, other)| {
                other_at != at
                    && other.group == member.group
                    && other.conversation == went.conversation
            });
            if taken {
                continue;
            }
            let now = &mut now.get_or_insert_with(|| self.clone()).members[at];
            now.conversation = went.conversation.to_owned();
            now.process = went.process.to_owned();
        }
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(group: &str, no: u32, conversation: &str, process: &str) -> Membership {
        Membership {
            group: group.into(),
            no,
            keeper: None,
            place: Place::Own {},
            conversation: conversation.into(),
            process: process.into(),
            stopped: None,
        }
    }

    fn listed<'a>(process: &'a str, conversation: &'a str) -> Listed<'a> {
        Listed {
            process,
            conversation,
        }
    }

    fn is(groups: &Groups, no: u32) -> (&str, &str) {
        let member = groups.get("g", no).unwrap();
        (&member.conversation, &member.process)
    }

    #[test]
    fn a_member_follows_its_process_through_a_clear_and_its_conversation_through_a_resume() {
        let mut groups = Groups::default();
        groups.join(member("g", 1, "p1", "p1")).unwrap();
        let none = |_: &str| None;
        assert!(groups.followed(&[listed("p1", "p1")], none).is_none());
        // Its harness names it, it is cleared, and resumed.
        for (process, conversation) in [("p1", "c1"), ("p1", "c2"), ("p2", "c2")] {
            let now = groups.followed(&[listed(process, conversation)], none);
            groups = now.unwrap();
            assert_eq!(is(&groups, 1), (conversation, process));
        }
        // It exited, and its old process's listing came late.
        assert!(groups.followed(&[], none).is_none());
        assert!(groups.followed(&[listed("p1", "c1")], none).is_none());
        let last = |_: &str| Some("c2".to_owned());
        assert!(groups.followed(&[listed("p2", "c1")], last).is_none());
        // Nor is it resumed where a process went on to another by now.
        let last = |_: &str| Some("c3".to_owned());
        assert!(groups.followed(&[listed("p3", "c2")], last).is_none());
    }

    #[test]
    fn one_agent_is_one_member_of_a_group_and_a_number_one_agents() {
        let mut groups = Groups::default();
        groups.join(member("g", 1, "c1", "p1")).unwrap();
        groups.join(member("g", 2, "c2", "p2")).unwrap();
        groups.join(member("h", 1, "c1", "p1")).unwrap();
        // Asked again, it is the same.
        groups.join(member("g", 1, "c1", "p1")).unwrap();
        assert_eq!(groups.members.len(), 3);
        assert_eq!(groups.join(member("g", 3, "c1", "p1")).unwrap(), 1);
        assert_eq!(groups.members.len(), 3);
        // One whose chat went on elsewhere came back as another conversation.
        groups.stopped("g", 1, "t");
        assert_eq!(groups.join(member("g", 1, "c9", "p9")).unwrap(), 1);
        assert_eq!(is(&groups, 1), ("c9", "p9"));
        assert_eq!(groups.get("g", 1).unwrap().stopped.as_deref(), Some("t"));
        groups.join(member("g", 1, "c1", "p1")).unwrap();
        // The first resumes the second's conversation in its own process.
        let now = groups.followed(&[listed("p1", "c2")], |_| None).unwrap();
        assert_eq!(is(&now, 1), ("c1", "p1"));
        assert_eq!(is(&now, 2), ("c2", "p1"));
    }

    #[test]
    fn a_group_that_is_joined_while_others_end_stays() {
        let state = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("group-members");
        instance.set_var("XDG_STATE_HOME", state.path());
        let _entered = instance.enter();
        update(|groups| groups.join(member("g", 1, "c1", "p1"))).unwrap();
        let joins = std::cell::Cell::new(true);
        end(|_| {
            if joins.take() {
                update(|groups| groups.join(member("h", 1, "c1", "p1"))).unwrap();
            }
            true
        })
        .unwrap();
        let left = &checked().unwrap().members;
        assert_eq!(left, &[member("h", 1, "c1", "p1")]);
    }

    #[test]
    fn a_membership_is_its_keepers_and_its_places_alone() {
        let mut groups = Groups::default();
        let kept = |no, by: Option<&str>| Membership {
            keeper: by.map(str::to_owned),
            ..member("g", no, &format!("c{no}"), "p")
        };
        groups.join(kept(1, Some("a"))).unwrap();
        assert_eq!(groups.of(Some("a"), "g", 1), Some(&kept(1, Some("a"))));
        assert_eq!(groups.of(Some("b"), "g", 1), None);
        assert_eq!(groups.of(None, "g", 1), None);
        assert_eq!(groups.of(Some("a"), "g", 2), None);
        // Nor does another keeper, or one of another place, add to that group.
        groups.join(kept(2, Some("b"))).unwrap_err();
        groups.join(kept(2, None)).unwrap_err();
        let place = Place::Sandbox {
            name: "s".into(),
            created_ms: 1,
        };
        let elsewhere = Membership {
            place,
            ..kept(2, Some("a"))
        };
        groups.join(elsewhere).unwrap_err();
    }
}
