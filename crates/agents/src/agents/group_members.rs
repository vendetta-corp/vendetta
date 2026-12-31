//! The group chats that agents of this worker are members of, `group-members.json`: which member of
//! which group an agent is, who keeps that group, and the conversation it is in now. Only the
//! keeper of a group adds to it. A membership follows its agent's process over `/clear`, and its
//! conversation into the process that resumes it.

use super::kept::Store;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use vendetta_protocol::rpc::groups::{Member, Place};

/// The most memberships there are here.
const LIMIT: usize = 1024;

/// An agent as a member of one group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub group: String,
    pub no: u32,
    /// The worker that keeps the group; none for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeper: Option<String>,
    /// The group's place, as this worker sees it.
    pub place: Place,
    /// The conversation it is in, by its key; the process key until its harness names one.
    pub conversation: String,
    /// The process that runs it, or ran it last, by its key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub process: String,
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

    /// The membership `member` names, when the worker `keeper` made it, in that place.
    pub fn of(&self, keeper: Option<&str>, member: &Member) -> Option<&Membership> {
        self.get(&member.group, member.no)
            .filter(|known| known.keeper.as_deref() == keeper && known.place == member.place)
    }

    /// Adds `joins`, or takes it as that member's now when its keeper asks again. A number is one
    /// agent's for good, and one agent is one member of a group.
    pub fn join(&mut self, joins: Membership) -> Result<()> {
        ensure!(
            self.members
                .iter()
                .filter(|known| known.group == joins.group)
                .all(|known| known.keeper == joins.keeper && known.place == joins.place),
            "This group is kept by another worker, or is of another place"
        );
        let another = self.members.iter().any(|known| {
            known.group == joins.group
                && known.no != joins.no
                && known.conversation == joins.conversation
        });
        ensure!(!another, "This agent is another member of the group");
        match (self.members.iter_mut()).find(|known| known.is(&joins.group, joins.no)) {
            Some(known) => {
                ensure!(
                    known.conversation == joins.conversation,
                    "This number is another agent's"
                );
                *known = joins;
            }
            None => {
                ensure!(
                    self.members.len() < LIMIT,
                    "Too many group memberships on this computer"
                );
                self.members.push(joins);
            }
        }
        Ok(())
    }

    /// These memberships once each went on with its agent; none when nothing changed. `last` is the
    /// conversation a process is in by its own record, against a listing older than that.
    fn followed(&self, listed: &[Listed], last: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let mut now: Option<Self> = None;
        for (at, member) in self.members.iter().enumerate() {
            let runs = |agent: &&Listed| agent.conversation == member.conversation;
            let went = match listed.iter().find(runs) {
                // A resume.
                Some(agent) if agent.process != member.process => agent,
                Some(_) => continue,
                None => {
                    let its = |agent: &&Listed| {
                        !member.process.is_empty()
                            && agent.process == member.process
                            && agent.conversation != agent.process
                    };
                    let Some(agent) = listed.iter().find(its) else {
                        continue;
                    };
                    if last(agent.process).is_some_and(|last| last != agent.conversation) {
                        continue;
                    }
                    agent
                }
            };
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
        groups.join(member("g", 3, "c1", "p1")).unwrap_err();
        groups.join(member("g", 1, "c9", "p9")).unwrap_err();
        // The first resumes the second's conversation in its own process.
        let now = groups.followed(&[listed("p1", "c2")], |_| None).unwrap();
        assert_eq!(is(&now, 1), ("c1", "p1"));
        assert_eq!(is(&now, 2), ("c2", "p1"));
    }

    #[test]
    fn a_membership_is_its_keepers_and_its_places_alone() {
        let mut groups = Groups::default();
        let kept = Membership {
            keeper: Some("a".into()),
            ..member("g", 1, "c1", "p1")
        };
        groups.join(kept.clone()).unwrap();
        let named = |no, place| Member {
            group: "g".into(),
            no,
            place,
        };
        let own = named(1, Place::Own {});
        assert_eq!(groups.of(Some("a"), &own), Some(&kept));
        assert_eq!(groups.of(Some("b"), &own), None);
        assert_eq!(groups.of(None, &own), None);
        assert_eq!(groups.of(Some("a"), &named(2, Place::Own {})), None);
        let host = Place::Host { worker: None };
        assert_eq!(groups.of(Some("a"), &named(1, host.clone())), None);
        // Nor does another keeper or place add to that group.
        let another = Membership {
            keeper: Some("b".into()),
            ..member("g", 2, "c2", "p2")
        };
        groups.join(another).unwrap_err();
        let elsewhere = Membership {
            place: host,
            no: 2,
            conversation: "c2".into(),
            ..kept
        };
        groups.join(elsewhere).unwrap_err();
    }
}
