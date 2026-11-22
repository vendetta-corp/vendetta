//! `people_overview` and the address a person connects a device at.

use crate::control::methods::Control;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Value> {
    let _ = args;
    match name {
        "people_overview" => overview(control),
        _ => bail!("sharing_unknown: {name} is not ready yet"),
    }
}

/// The admin's view: People, Everyone, and each project's list.
fn overview(control: &mut Control) -> Result<Value> {
    let peers = crate::people::peers::peers();
    let directory = match &peers {
        Some(peers) => peers.directory(),
        None => {
            crate::people::peers::identity::directory(&vendetta_protocol::state_directory(), None)?
        }
    };
    let me = &directory.me;
    let people: Vec<Value> = directory
        .people
        .iter()
        .filter(|person| !person.admin)
        .map(|person| {
            let linked = peers
                .as_ref()
                .and_then(|peers| peers.links.get(&person.name))
                .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked);
            json!({"name": person.name, "display_name": person.display_name,
                   "status": if linked { "online" } else { "offline" },
                   "projects": []})
        })
        .collect();
    let jobs = control.call_local("jobs", json!({}))?["jobs"].take();
    Ok(json!({
        "me": {"name": me.name, "display_name": me.display_name, "admin": me.admin,
               "line": "", "projects": []},
        "everyone": {"sharing": [], "line": ""},
        "people": people,
        "projects": {},
        "available": {"claude": false, "git": false, "voice": false, "skills": false,
                      "passwords": false},
        "jobs": jobs,
    }))
}

/// `people_connect`: a new pairing code made by their Vendetta, and the one
/// address it works at.
pub(crate) fn connect(name: &str) -> Result<Value> {
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = peers
        .links
        .get(name)
        .with_context(|| format!("peer_unreachable: nobody called {name}"))?;
    let paired = link.call(&peers, "pair", json!({}), Duration::from_secs(120))?;
    Ok(connect_answer(&paired))
}

/// Their worker's pairing code as the apps hand it over.
pub(crate) fn connect_answer(paired: &Value) -> Value {
    let url = paired["web_url"].as_str().unwrap_or_default();
    let code = paired["code"].as_str().unwrap_or_default();
    json!({"url": url, "code": code, "qr": paired["qr"], "expires_ms": paired["expires_ms"],
           "invite": format!("Open {url} and enter {code}.")})
}
