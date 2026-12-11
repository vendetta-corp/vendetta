//! Placement rules where agents start (docs/configuration.md, "Placement"):
//! a place's name read as the facts rules match (`vendetta_base::placement`),
//! a harness's starts there, and what `launch_options` says is denied.
//! Rules are the fleet's, so another worker's place is judged here too,
//! with this worker's logins; the worker that starts an agent checks again.

use std::collections::BTreeMap;
use vendetta_agents::agents::logins::{self, Taken};
use vendetta_base::logins::Login;
use vendetta_base::placement::{self as rules, Choices, Place, Refusal, Start, Verdict};
use vendetta_base::settings::placement::{Kind, Os};
use vendetta_protocol::rpc::launch::LoginPick;
use vendetta_protocol::rpc::projects::HOST;
use vendetta_protocol::rpc::ui::{AgentLogin, DeniedLogin, PlacementVerdict};

/// This worker's name, as `on.worker` names it: its name at the
/// coordinator, else its host name.
fn own_worker() -> String {
    let me = crate::projects::registry::me();
    if !me.is_empty() {
        return me;
    }
    vendetta_agents::agents::titles::host_name().to_owned()
}

fn os(name: &str) -> Os {
    Os::parse(name).unwrap_or(Os::Linux)
}

/// The facts of place `name` (`host` or empty, a sandbox of this worker's,
/// `WORKER`, `WORKER/SANDBOX`); none for one this worker cannot tell.
pub fn place(name: &str) -> Option<Place> {
    let name = if name.is_empty() { HOST } else { name };
    let me = own_worker();
    if name == HOST {
        return Some(Place {
            name: me.clone(),
            worker: me,
            os: os(std::env::consts::OS),
            tags: vendetta_base::config::load_current()
                .map(|config| config.worker.tags)
                .unwrap_or_default(),
            kind: Kind::Host,
        });
    }
    let fleet = crate::projects::registry::fleet_places();
    let (head, rest) = crate::places::split(name);
    let theirs = head != me
        && fleet
            .iter()
            .any(|place| place.worker == head || place.place == head);
    if !theirs {
        // `NAME` or this worker's own `ME/NAME`: one of its sandboxes.
        let sandbox = if head == me { rest } else { name };
        if sandbox == HOST {
            return place(HOST);
        }
        let found = vendetta_people::people::sandboxes::project_file::places()
            .into_iter()
            .find(|place| place.name == sandbox);
        return Some(Place {
            name: crate::places::join(&me, sandbox),
            worker: me,
            os: found.as_ref().map_or(Os::Linux, |found| os(&found.os)),
            tags: found.map(|found| found.tags).unwrap_or_default(),
            kind: Kind::Sandbox,
        });
    }
    let known = fleet.iter().find(|place| place.place == name);
    Some(Place {
        name: name.to_owned(),
        worker: head.to_owned(),
        os: known.map_or(Os::Linux, |known| os(&known.os)),
        tags: known.map(|known| known.tags.clone()).unwrap_or_default(),
        kind: if rest == HOST {
            Kind::Host
        } else {
            Kind::Sandbox
        },
    })
}

/// What `provider` can start with here: its defaults and every login a
/// start may pick.
pub fn choices(provider: &str) -> Choices {
    let defaults = logins::default_taken(provider);
    let offered = logins::uses(provider)
        .into_iter()
        .flat_map(|login| {
            logins::sources(provider, login)
                .into_iter()
                .map(move |source| (login, source))
        })
        .collect();
    Choices {
        defaults: Start {
            logins: defaults.logins,
            pick: defaults.login,
        },
        offered,
    }
}

/// What rules say of `provider` on place `name`; none without rules.
pub fn verdict(name: &str, provider: &str) -> Option<Verdict> {
    let active = rules::active();
    if active.rules.is_empty() {
        return None;
    }
    let place = place(name)?;
    Some(rules::verdict(
        active.rules(),
        &place,
        provider,
        &choices(provider),
    ))
}

/// Whether rules deny every start of `provider` on place `name`, saying why.
pub fn harness_denied(name: &str, provider: &str) -> Option<String> {
    verdict(name, provider)?.denied
}

fn taken(start: Start) -> Taken {
    Taken {
        logins: start.logins,
        login: start.pick,
    }
}

/// The logins a create of `provider` on place `name` takes: the login it
/// names, checked and never swapped; else its default, or where rules deny
/// that, the first allowed. Refused `harness_denied`/`login_denied`.
pub fn resolve(name: &str, provider: &str, requested: Option<LoginPick>) -> anyhow::Result<Taken> {
    let resolved = logins::resolve(provider, requested)?;
    let active = rules::active();
    if active.rules.is_empty() {
        return Ok(resolved);
    }
    let Some(place) = place(name) else {
        return Ok(resolved);
    };
    let choices = choices(provider);
    if requested.is_some() {
        let start = Start {
            logins: resolved.logins.clone(),
            pick: resolved.login,
        };
        rules::check(active.rules(), &place, provider, &choices, &start).map_err(refusal)?;
        return Ok(resolved);
    }
    rules::default_start(active.rules(), &place, provider, &choices)
        .map(taken)
        .map_err(refusal)
}

/// A start of `provider` on place `name` with the logins it took before, as
/// a resume or Retry starts it again: refused where rules deny it now.
pub fn check(name: &str, provider: &str, taken: &Taken) -> anyhow::Result<()> {
    let active = rules::active();
    if active.rules.is_empty() {
        return Ok(());
    }
    let Some(place) = place(name) else {
        return Ok(());
    };
    let start = Start {
        logins: taken.logins.clone(),
        pick: taken.login,
    };
    rules::check(active.rules(), &place, provider, &choices(provider), &start).map_err(refusal)
}

fn refusal(refusal: Refusal) -> anyhow::Error {
    anyhow::anyhow!("{refusal}")
}

fn wire_login(provider: vendetta_protocol::LoginProvider, source: Login) -> AgentLogin {
    AgentLogin {
        provider,
        source: source.into(),
    }
}

/// `launch_options`' `placement`: for each place of `places` and each
/// harness of `providers`, what rules deny there; only those with something.
pub fn options<'a>(
    places: impl IntoIterator<Item = &'a str>,
    providers: impl IntoIterator<Item = &'a str> + Clone,
) -> BTreeMap<String, BTreeMap<String, PlacementVerdict>> {
    let active = rules::active();
    let mut out = BTreeMap::new();
    if active.rules.is_empty() {
        return out;
    }
    for name in places {
        let Some(place) = place(name) else {
            continue;
        };
        let mut there = BTreeMap::new();
        for provider in providers.clone() {
            let choices = choices(provider);
            let found = rules::verdict(active.rules(), &place, provider, &choices);
            if !found.restricts() {
                continue;
            }
            let default_login = found
                .start
                .as_ref()
                .filter(|start| **start != choices.defaults)
                .and_then(Start::picked)
                .map(|(provider, source)| wire_login(provider, source));
            there.insert(
                provider.to_owned(),
                PlacementVerdict {
                    reason: found.denied.clone(),
                    logins: found
                        .logins
                        .iter()
                        .map(|(provider, source, reason)| DeniedLogin {
                            provider: *provider,
                            source: (*source).into(),
                            reason: reason.clone(),
                        })
                        .collect(),
                    default_login,
                },
            );
        }
        if !there.is_empty() {
            out.insert(name.to_owned(), there);
        }
    }
    out
}
