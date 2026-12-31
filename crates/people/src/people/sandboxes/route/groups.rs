//! What a group's member in a sandbox is, by its host's word alone.

use super::super::projects::{self, Origin};
use anyhow::Result;
use vendetta_protocol::rpc::groups::{NoMember, Place};

/// Sandbox `name` as a group's place, or why it is none.
pub fn place(name: &str) -> Result<Result<Place, NoMember>> {
    let projects = projects::read(&vendetta_protocol_rt::state_directory())?;
    Ok(match projects.get(name) {
        None => Err(NoMember::Gone),
        // Another worker's: this host neither made it nor knows whether it is the same still.
        Some(entry) if entry.origin == Origin::Attached => Err(NoMember::Place),
        Some(entry) => Ok(Place::Sandbox {
            name: name.to_owned(),
            created_ms: entry.created_ms,
        }),
    })
}

/// The people the project of `agent` is shared with.
pub fn shared_with(agent: &str) -> Vec<String> {
    let shares = crate::people::peers::shares::current();
    let given = shares.given(&[agent]).into_iter();
    given.map(|share| share.person.clone()).collect()
}
