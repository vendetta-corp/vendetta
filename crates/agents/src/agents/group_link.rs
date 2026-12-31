//! The group chats of a worker that is joined to a coordinator: that one keeps them, and answers
//! this worker's owner and their app over the link. It checks who may ask for itself.

use anyhow::{Error, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_group_host::{Groups, Home};
use vendetta_protocol::rpc::{
    Request,
    chat_log::{COORDINATOR, LogComputer},
    coordinator::{GROUP_LOG, GROUPS_PROTOCOL, JOINING_PROTOCOL, PEOPLE_PROTOCOL},
    group_chats::{GroupChats, GroupList},
    group_people::{
        ForPerson, GROUP_FOR_PERSON, GROUP_PEOPLE, PersonGroupRead, PersonGroups, WorkersPeople,
        WorkersPerson,
    },
};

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
        Err(error) if error.to_string().starts_with("group_off:") => GroupChats::default(),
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
    let mut answer = ask(GROUP_FOR_PERSON, asked, within, PEOPLE_PROTOCOL)?;
    if method == PersonGroups::METHOD && !own.is_empty() {
        answer["partial"] = true.into();
    }
    Ok(answer)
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
    let away = LogComputer {
        worker: COORDINATOR.into(),
        failed: true,
        ..LogComputer::default()
    };
    match read("chat_log", json!({})) {
        Ok(log) => Some(serde_json::from_value(log).unwrap_or(away)),
        Err(error) => error.to_string().starts_with("group_away:").then_some(away),
    }
}

fn away() -> Error {
    anyhow!("group_away: The coordinator keeps the group chats, and is out of reach")
}

fn ask(method: &str, params: Value, within: Duration, speaks: u32) -> Result<Value> {
    let link = vendetta_base::link::link().ok_or_else(away)?;
    ensure!(
        link.protocol() >= speaks,
        "group_off: The coordinator needs an update to keep group chats"
    );
    // Not an answer of the coordinator's: whether it did it is not known, and it may be asked again.
    match (link.lease().map_err(|_| away())?).call(method, params, within) {
        Err(error) if vendetta_protocol_rt::uncertain(&error) => bail!(away()),
        answer => answer,
    }
}
