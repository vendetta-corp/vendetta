//! Group members in sandboxes: the host says which sandbox a member works in
//! and who reads it, and keeps which members each has; the sandbox's own
//! worker keeps their turns. Nothing here is wrapped: a group's calls name
//! the sandbox's own keys.

use super::super::{
    link::{self, Link},
    projects::{self, Origin},
};
use super::timeout;
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use vendetta_agents::agents::group_members::{self, Membership};
use vendetta_protocol::rpc::groups::{GroupMember, Kept, MemberState, Place, Why};

/// Sandbox `name` as a group's place: its record here, so one made again
/// under its name is another. An attached one is its own host's to say.
pub fn place(name: &str) -> Result<Place, Why> {
    let projects =
        projects::read(&vendetta_protocol_rt::state_directory()).map_err(|_| Why::Gone)?;
    let entry = projects.get(name).ok_or(Why::Gone)?;
    if entry.origin == Origin::Attached {
        return Err(Why::Place);
    }
    Ok(Place::Sandbox {
        worker: None,
        name: name.to_owned(),
        created_ms: entry.created_ms,
    })
}

/// The people who read `agent`'s chat, a sandbox's agent by its key here.
pub fn shared_with(agent: &str) -> Vec<String> {
    crate::people::peers::shares::current()
        .given(&[agent])
        .into_iter()
        .map(|share| share.person.clone())
        .collect()
}

fn linked(name: &str) -> Result<Arc<Link>> {
    let links = link::links().context("sandbox_unavailable: no sandbox is linked")?;
    super::link(&links, name)
}

/// A group's call, on sandbox `name`'s own worker.
pub fn call(name: &str, method: &str, args: &impl Serialize) -> Result<Value> {
    let link = linked(name)?;
    on(&link, method, args)
}

fn on(link: &Link, method: &str, args: &impl Serialize) -> Result<Value> {
    let args = serde_json::to_value(args)?;
    let within = timeout(method, &args);
    link.call(method, args, within)
}

/// Sandbox `name`'s agent joins a group: `membership` is kept here first, so
/// one its worker took is never unknown to the host.
pub fn join(name: &str, membership: Membership, args: &GroupMember) -> Result<MemberState> {
    let link = linked(name)?;
    let _joining = link.joining_group();
    let (group, no) = (membership.group.clone(), membership.no);
    group_members::update(|groups| groups.join(membership))?;
    let state = on(&link, "group_member", args)
        .and_then(|state| Ok(serde_json::from_value::<MemberState>(state)?));
    // One that may have joined stays, until its keeper says otherwise.
    let refused = match &state {
        Ok(state) => !state.ok,
        Err(error) => !vendetta_protocol_rt::uncertain(error),
    };
    if refused {
        group_members::update(|groups| {
            Ok(groups.leave(|member| member.group == group && member.no == no))
        })?;
        link.mark_group_members();
    }
    state
}

/// The members sandbox `name` has, as the host holds them.
pub(in crate::people::sandboxes) fn kept(name: &str) -> Vec<Kept> {
    group_members::current()
        .members
        .iter()
        .filter(|member| member.sandbox.as_deref() == Some(name))
        .map(|member| Kept {
            group: member.group.clone(),
            no: member.no,
        })
        .collect()
}

/// Sandbox `name`'s worker is told which members it still has, once its link
/// is up.
pub fn changed(name: &str) {
    if let Ok(link) = linked(name) {
        link.mark_group_members();
    }
}
