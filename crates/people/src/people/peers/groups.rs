//! The group chats that this host's people are in (docs/dev/plans/groups-people.md): their own
//! worker asks the host's over their link, and that one says who they are, by the socket they come
//! over and by its registry. What a call says of its author counts for nothing.

use super::identity::{Directory, Person};
use crate::people::members::registry::{Instance, State, Store};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use vendetta_agents::agents::{group_calls, group_keeper};
use vendetta_protocol::rpc::{
    Request,
    group_people::{self as wire, GroupPersonIs, WorkersPerson},
};

/// A little more than the host's worker waits for a coordinator.
const CALL: Duration = Duration::from_secs(70);

/// How long [`is_news`] may ask, a coordinator's hello included: a link's `subscribe` waits for it,
/// and their worker takes one that is not answered in 10 s for a lost link.
fn news_limit() -> Duration {
    vendetta_protocol::deadline("PEER_GROUPS", Duration::from_secs(3))
}

fn created_ms(instance: &Instance) -> Result<i64> {
    let created = chrono::DateTime::parse_from_rfc3339(&instance.created);
    Ok(created
        .context("A person whose date can't be read")?
        .timestamp_millis())
}

fn registered() -> Result<Vec<Instance>> {
    Ok(Store::peek(&vendetta_protocol_rt::state_directory())?.instances)
}

/// Who `name` is, if they are one of this worker's people now.
pub fn known(name: &str) -> Result<Option<GroupPersonIs>> {
    let mut people = registered()?.into_iter();
    let known = people.find(|one| one.name == name && one.state == State::Ready);
    known
        .map(|one| {
            Ok(GroupPersonIs {
                created_ms: created_ms(&one)?,
                display_name: one.display_name.unwrap_or_else(|| one.name.clone()),
                name: one.name,
            })
        })
        .transpose()
}

/// All people of this worker but those who are being removed.
pub fn all() -> Result<Vec<WorkersPerson>> {
    let people = registered()?.into_iter();
    let people = people.filter(|one| one.state != State::Removing);
    people
        .map(|one| {
            Ok(WorkersPerson {
                created_ms: created_ms(&one)?,
                name: one.name,
            })
        })
        .collect()
}

/// Answers `person`, whose link this is. The registry is read anew each time: one who was removed
/// is nobody from then on.
pub(super) fn serve(
    directory: &Directory,
    person: &Person,
    method: &str,
    params: Value,
) -> Result<Value> {
    let said = |error: &str| anyhow!(wire::said(error));
    ensure!(directory.me.admin && !person.admin, said("group_none:"));
    let is = known(&person.name).map_err(|_| said("group_failed:"))?;
    let is = is.ok_or_else(|| said("group_none:"))?;
    let is = WorkersPerson {
        name: is.name,
        created_ms: is.created_ms,
    };
    group_calls::for_person(is, method, params)
}

/// Whether the groups of `person` stand otherwise than `stood`: news of any other group are none of
/// theirs, and nothing tells them that there were some. Groups that can't be reached in time stand
/// as away, so the next change that is reached is news.
pub(super) fn is_news(directory: &Directory, person: &Person, stood: &mut Option<u64>) -> bool {
    let is_off = group_keeper::kept().is_none() && !group_keeper::is_starting();
    if is_off || !directory.me.admin || person.admin {
        return false;
    }
    let asked = vendetta_protocol_rt::deadline::by(Instant::now() + news_limit(), || {
        serve(directory, person, wire::PersonGroups::METHOD, json!({}))
    });
    let now = match asked {
        Ok(groups) => groups,
        Err(error) => format!("{error:#}").into(),
    };
    let now = super::link::fingerprint(&now);
    stood.replace(now) != Some(now)
}

/// Asks the host's worker, as the person whose worker this is.
pub(super) fn ask(method: &str, args: &Value) -> Result<Value> {
    let said = |error: &str| anyhow!(wire::said(error));
    let peers = super::peers().ok_or_else(|| said("group_none:"))?;
    let directory = peers.directory();
    ensure!(!directory.me.admin, said("group_none:"));
    let host = directory.people.iter().find(|person| person.admin);
    let host = host.ok_or_else(|| said("group_away:"))?;
    let link = super::route::link_of(&peers, &host.name).map_err(|_| said("group_away:"))?;
    let answer = link.call(&peers, method, args.clone(), CALL);
    answer.map_err(|error| match format!("{error:#}") {
        text if text.starts_with("group_") => said(&text),
        // A host of before.
        text if text.starts_with("peer_unsupported:") => said("group_off:"),
        // Whether it was done is not known: sent again, a message is the same one.
        _ => said("group_away:"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_asked_while_groups_are_switched_off() {
        let person = |name: &str, admin| Person {
            name: name.into(),
            display_name: name.into(),
            admin,
            socket: Default::default(),
        };
        let ana = person("ana", false);
        let directory = Directory {
            me: person("admin", true),
            people: vec![ana.clone()],
            links: Default::default(),
        };
        let mut stood = None;
        assert!(!is_news(&directory, &ana, &mut stood));
        // An answer, a refusal too, would stand here.
        assert_eq!(stood, None);
    }
}
