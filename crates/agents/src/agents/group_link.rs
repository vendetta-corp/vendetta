//! The group chats of a worker that is joined to a coordinator: that one keeps them, and answers
//! this worker's owner and their app over the link. It checks who may ask for itself.

use anyhow::{Error, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_base::link::{Lease, Unsent};
use vendetta_group_host::{Groups, Home};
use vendetta_protocol::rpc::{
    Request,
    chat_log::{COORDINATOR, LogComputer},
    coordinator::{GROUP_LOG, GROUPS_PROTOCOL, JOINING_PROTOCOL, PEOPLE_PROTOCOL},
    group_chats::{GroupChats, GroupList},
    group_people::{
        ForPerson, GROUP_FOR_PERSON, GROUP_PEOPLE, PersonGroupList, PersonGroupRead, PersonGroups,
        WorkersPeople, WorkersPerson,
    },
    hosts::PROVISIONED_HOST,
};
use vendetta_protocol_rt::uncertain;

/// A call may wait there for every member's worker in turn.
const CALL: Duration = Duration::from_secs(60);
/// What is read waits on a phone, for the logs that can be read too.
const READ: Duration = Duration::from_secs(8);

/// Whether the owner's groups are the coordinator's: this worker is joined, and shows groups, or
/// will once it has started.
pub fn is_used() -> bool {
    use super::group_keeper::{is_starting, kept};
    (kept().is_some() || is_starting()) && vendetta_base::enrollment::enrolled()
}

/// One of the owner's calls, answered by the coordinator; for the groups that it lacks still, from
/// what is here of them. Those are looked at first: one that is here no more by then is there.
pub fn answer<H: Home>(groups: &Groups<H>, method: &str, params: Value) -> Result<Value> {
    let worker = vendetta_base::enrollment::enrolled_id().ok_or_else(away)?;
    let mut own = groups.on_their_way(&worker)?;
    if own.iter().any(|group| params["group"] == *group.id) {
        bail!("group_failed: The group is on its way to the coordinator. Try again later");
    }
    let there = ask(method, params, CALL, GROUPS_PROTOCOL);
    if method != GroupList::METHOD || own.is_empty() {
        return there;
    }
    let mut all: GroupChats = match there {
        // It may keep others all the same, which nobody may take for gone.
        Err(error) if error.to_string().starts_with("group_off:") => GroupChats {
            partial: true,
            ..GroupChats::default()
        },
        there => serde_json::from_value(there?)?,
    };
    own.retain(|own| all.groups.iter().all(|group| group.id != own.id));
    all.groups.append(&mut own);
    Ok(serde_json::to_value(all)?)
}

/// One of the calls of a person of this worker, whom that says `person` is.
pub(super) fn for_person<H: Home>(
    groups: &Groups<H>,
    person: WorkersPerson,
    method: &str,
    params: Value,
) -> Result<Value> {
    let worker = vendetta_base::enrollment::enrolled_id().ok_or_else(away)?;
    let own = groups.on_their_way(&worker)?;
    ensure!(
        own.iter().all(|group| params["group"] != *group.id),
        "group_failed: The group is on its way to the coordinator"
    );
    let within = match method {
        PersonGroups::METHOD | PersonGroupRead::METHOD => READ,
        _ => CALL,
    };
    let asked = serde_json::to_value(ForPerson {
        person,
        method: method.to_owned(),
        params,
    })?;
    let there = ask(GROUP_FOR_PERSON, asked, within, PEOPLE_PROTOCOL);
    match method {
        PersonGroups::METHOD if !own.is_empty() => with_own(there),
        _ => there,
    }
}

/// Which groups of theirs the coordinator has, while some are still here: it knows nothing of those,
/// also as it keeps none.
fn with_own(there: Result<Value>) -> Result<Value> {
    let mut all: PersonGroupList = match there {
        Err(error) if error.to_string().starts_with("group_off:") => PersonGroupList::default(),
        there => serde_json::from_value(there?)?,
    };
    all.partial = true;
    Ok(serde_json::to_value(all)?)
}

/// Tells it all people of this worker.
pub(super) fn people(people: &WorkersPeople) -> Result<()> {
    let people = serde_json::to_value(people)?;
    ask(GROUP_PEOPLE, people, READ, PEOPLE_PROTOCOL).map(drop)
}

/// What brings it a group that was kept here.
pub(super) fn bring(method: &str, params: Value) -> Result<Value> {
    ask(method, params, CALL, JOINING_PROTOCOL)
}

/// One of `chat_log_*` for the coordinator's own log.
pub fn read(method: &str, params: Value) -> Result<Value> {
    let params = json!({"method": method, "params": params});
    ask(GROUP_LOG, params, READ, GROUPS_PROTOCOL)
}

/// The coordinator's log among those that can be read here; none where it keeps no groups for
/// this worker.
pub fn log() -> Option<LogComputer> {
    listed(read("chat_log", json!({})))
}

/// Any other refusal passes: what is shown of its log stays.
fn listed(read: Result<Value>) -> Option<LogComputer> {
    let away = LogComputer {
        worker: COORDINATOR.into(),
        failed: true,
        ..LogComputer::default()
    };
    match read {
        Ok(log) => Some(serde_json::from_value(log).unwrap_or(away)),
        Err(error) => {
            let text = error.to_string();
            let lasts = matches!(text.split(':').next(), Some("group_off" | PROVISIONED_HOST));
            (!lasts).then_some(away)
        }
    }
}

fn ask(method: &str, params: Value, within: Duration, speaks: u32) -> Result<Value> {
    let link = vendetta_base::link::link().ok_or_else(away)?;
    ensure!(
        link.protocol() >= speaks,
        "group_off: The coordinator needs an update to keep group chats"
    );
    asked(link.lease().map_err(|_| away())?, method, params, within)
}

fn asked(mut lease: Lease, method: &str, params: Value, within: Duration) -> Result<Value> {
    // Not an answer of the coordinator's: whether it did it is not known, and it may be asked again.
    match lease.call(method, params, within) {
        Err(error) if uncertain(&error) || error.is::<Unsent>() => bail!(away()),
        answer => answer,
    }
}

fn away() -> Error {
    anyhow!("group_away: The coordinator keeps the group chats, and is out of reach")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::link::Link;
    use vendetta_link::{Line, Side, frame_line};

    /// The coordinator answers the hello, and the link ends before the call.
    #[test]
    fn a_link_that_closes_before_the_call_is_the_coordinator_out_of_reach() {
        let accept = Box::new(|| bail!("Nothing asks here"));
        let (link, lines) = Link::new(Side::Dialer, accept, Box::new(|_| ()));
        let end = link.clone();
        let peer = std::thread::spawn(move || {
            loop {
                let Some(line) = lines.try_recv() else {
                    std::thread::yield_now();
                    continue;
                };
                if let Line::Frame { c, frame } = Line::<Value>::parse(&line).unwrap() {
                    let asked: Value = serde_json::from_str(frame.get()).unwrap();
                    let hello = json!({"type": "response", "id": asked["id"], "result": {}});
                    let line = frame_line(c, hello.to_string().as_bytes());
                    end.received(Line::parse(&line).unwrap()).unwrap();
                    return;
                }
            }
        });
        let lease = link.lease().unwrap();
        peer.join().unwrap();
        link.close();
        let error = asked(lease, "group_list", json!({}), READ).unwrap_err();
        assert!(error.to_string().starts_with("group_away: "), "{error}");
    }

    /// An older coordinator keeps no group with people: theirs rests here, and is not over.
    #[test]
    fn a_coordinator_without_groups_is_no_word_on_those_still_here() {
        let off = with_own(Err(anyhow!("group_off: It needs an update"))).unwrap();
        assert_eq!(off, json!({"groups": [], "partial": true}));
        let some = json!({"groups": []});
        assert_eq!(with_own(Ok(some)).unwrap()["partial"], true);
        let away = with_own(Err(anyhow!("group_away: Out of reach"))).unwrap_err();
        assert!(away.to_string().starts_with("group_away:"));
    }

    #[test]
    fn a_log_that_cant_be_read_now_is_listed_and_one_without_groups_is_not() {
        for passes in [
            "group_away: Out of reach",
            "group_failed: The coordinator is still starting. Try again",
            "coordinator_unreachable: The link ended",
            "log_busy: Try again",
        ] {
            let log = listed(Err(anyhow!(passes))).expect(passes);
            assert_eq!((&*log.worker, log.failed), (COORDINATOR, true));
        }
        for lasts in [
            "group_off: Switched off",
            "provisioned_host: Another's host",
        ] {
            assert_eq!(listed(Err(anyhow!(lasts))), None);
        }
    }
}
