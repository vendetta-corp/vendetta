//! After a change to what MCP servers a target gets, the sessions there
//! reload on their own once idle (docs/dev/plans/sharing.md, "Skills and
//! MCP servers, and reload"): each person whose targets changed over their
//! link, the admin's machines through `shared_reload::request`. A person
//! who cannot be reached is asked once when their link comes back.

use super::resolve::{Resolved, resolve_in};
use super::store::{self, To, What};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// The admin's machines, in the reload's words.
const MACHINES: &str = crate::claude_proxy::shared_tools::MACHINES;

/// People to ask once their link is back.
fn pending() -> &'static Mutex<BTreeSet<String>> {
    static PENDING: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    PENDING.get_or_init(Mutex::default)
}

fn servers(items: &[Resolved]) -> BTreeSet<String> {
    items
        .iter()
        .filter(|item| matches!(item.what, What::Mcp(_)))
        .map(|item| item.what.to_string())
        .collect()
}

/// Who a change on `to` reaches: people by name, and [`MACHINES`].
fn reached(to: &To) -> Vec<String> {
    match to {
        To::Everyone => {
            let mut people: Vec<String> =
                crate::people::instances::registry::Store::peek(&super::admin_state())
                    .map(|registry| {
                        registry
                            .instances
                            .into_iter()
                            .map(|instance| instance.name)
                            .collect()
                    })
                    .unwrap_or_default();
            people.push(MACHINES.to_owned());
            people
        }
        To::Person(name) => vec![name.clone()],
        To::Project { owner: None, .. } => vec![MACHINES.to_owned()],
        To::Project {
            owner: Some(owner), ..
        } => vec![owner.clone()],
    }
}

/// After `sharing_set` changed an `mcp:` entry of `to`, whose list was
/// `before`: each reached person's or machine's sessions reload once idle.
pub(super) fn after_change(to: &To, before: &[Resolved]) -> Vec<Value> {
    let after = store::read(&super::admin_state())
        .map(|store| resolve_in(&store, to))
        .unwrap_or_default();
    if servers(before) == servers(&after) {
        return Vec::new();
    }
    let asked: Vec<_> = reached(to)
        .into_iter()
        .map(|name| {
            std::thread::spawn(move || {
                let said = reload(&name);
                (name, said)
            })
        })
        .collect();
    asked
        .into_iter()
        .filter_map(|handle| handle.join().ok())
        .map(|(name, said)| match said {
            Some(said) => {
                let sessions = said["sessions"].as_array().map_or(0, Vec::len);
                json!({"name": name, "sessions": sessions})
            }
            None => json!({"name": name, "sessions": 0}),
        })
        .collect()
}

/// Asks one person's worker, or the admin's machines, to reload; a person
/// who cannot be reached now is asked once their link is back.
fn reload(name: &str) -> Option<Value> {
    // The plugin delivers at its next pass; a machine that finds nothing yet
    // takes a delivery that comes soon after as this request's.
    std::thread::sleep(Duration::from_millis(1500));
    let from = crate::people::peers::peers().map(|peers| peers.directory().me.display_name);
    if name == MACHINES {
        crate::people::machines::link::links()?;
        return crate::claude_proxy::shared_reload::request(from.as_deref())
            .map_err(|error| eprintln!("Reloading your projects' sessions: {error:#}"))
            .ok();
    }
    let said = crate::people::peers::peers().and_then(|peers| {
        let link = peers.links.get(name)?;
        (link.state() == crate::people::peers::link::State::Linked)
            .then(|| {
                link.call(
                    &peers,
                    "reload_sessions",
                    json!({"from": from}),
                    Duration::from_secs(30),
                )
                .ok()
            })
            .flatten()
    });
    if said.is_none() {
        pending().lock().unwrap().insert(name.to_owned());
    }
    said
}

/// A person's link came back: a reload they missed is asked now, once.
pub(crate) fn linked(person: &str) {
    if !pending().lock().unwrap().remove(person) {
        return;
    }
    let person = person.to_owned();
    let _ = std::thread::Builder::new()
        .name("sharing-reload".into())
        .spawn(move || {
            if let Some(peers) = crate::people::peers::peers()
                && let Some(link) = peers.links.get(&person)
            {
                let from = peers.directory().me.display_name.clone();
                if link
                    .call(
                        &peers,
                        "reload_sessions",
                        json!({ "from": from }),
                        Duration::from_secs(30),
                    )
                    .is_err()
                {
                    eprintln!("Reloading {person}'s sessions after their link came back failed");
                }
            }
        });
}
