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
    locate(name).map(|(place, _)| place)
}

/// [`place`], and the sandbox's name when it is one of this worker's.
fn locate(name: &str) -> Option<(Place, Option<String>)> {
    let name = if name.is_empty() { HOST } else { name };
    let me = own_worker();
    if name == HOST {
        let place = Place {
            name: me.clone(),
            worker: me,
            os: os(std::env::consts::OS),
            tags: vendetta_base::config::load_current()
                .map(|config| config.worker.tags)
                .unwrap_or_default(),
            kind: Kind::Host,
        };
        return Some((place, None));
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
            return locate(HOST);
        }
        let found = vendetta_people::people::sandboxes::project_file::places()
            .into_iter()
            .find(|place| place.name == sandbox);
        let place = Place {
            name: crate::places::join(&me, sandbox),
            worker: me,
            os: found.as_ref().map_or(Os::Linux, |found| os(&found.os)),
            tags: found.map(|found| found.tags).unwrap_or_default(),
            kind: Kind::Sandbox,
        };
        return Some((place, Some(sandbox.to_owned())));
    }
    let known = fleet.iter().find(|place| place.place == name);
    let place = Place {
        name: name.to_owned(),
        worker: head.to_owned(),
        os: known.map_or(Os::Linux, |known| os(&known.os)),
        tags: known.map(|known| known.tags.clone()).unwrap_or_default(),
        kind: if rest == HOST {
            Kind::Host
        } else {
            Kind::Sandbox
        },
    };
    Some((place, None))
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

/// What `provider` starts with in this worker's sandbox `sandbox`: each
/// login it uses from the source Sharing grants that sandbox (its Claude
/// login's source while it gets the admin's, Codex's and Google's the
/// coordinator's where granted), none of them choosable; it starts on the
/// first it uses. Refused while the config or Sharing can't be read: never guessed.
fn sandbox_choices(sandbox: &str, provider: &str) -> anyhow::Result<Choices> {
    use vendetta_protocol::LoginProvider;
    let target = vendetta_people::people::connections::read_sandboxes()
        .and_then(|_| vendetta_people::claude_proxy::current_targets())
        .map_err(|error| anyhow::anyhow!("What Sharing grants {sandbox} can't be read: {error:#}"))?
        .into_iter()
        .find(|target| target.instance.is_none() && target.sandbox.as_deref() == Some(sandbox));
    let granted = |yes: bool| if yes { Login::Coordinator } else { Login::Own };
    let source = |login: LoginProvider| match (&target, login) {
        (Some(target), LoginProvider::Claude) if target.claude => target.login,
        (Some(target), LoginProvider::Codex) => granted(target.codex),
        (Some(target), LoginProvider::Google) => granted(target.agy),
        _ => Login::Own,
    };
    let uses = logins::uses(provider);
    let chosen: vendetta_base::logins::Logins =
        uses.iter().map(|login| (*login, source(*login))).collect();
    Ok(Choices {
        offered: chosen
            .iter()
            .map(|(login, source)| (*login, *source))
            .collect(),
        defaults: Start {
            logins: chosen,
            pick: uses.first().copied(),
        },
    })
}

/// What `provider` can start with on `place`: a sandbox of this worker's
/// takes what its Sharing grants, every other place this worker's logins.
fn choices_at(place: &Place, sandbox: Option<&str>, provider: &str) -> anyhow::Result<Choices> {
    let Some(sandbox) = sandbox else {
        let mut choices = choices(provider);
        choices.defaults.logins = unfallen(place, provider, choices.defaults.logins, None);
        return Ok(choices);
    };
    sandbox_choices(sandbox, provider)
}

/// `logins` of a start of `provider` on `place`, those that fell back judged
/// by its rules ([`rules::unfallen`]); `named` is the one a create names.
fn unfallen(
    place: &Place,
    provider: &str,
    logins: vendetta_base::logins::Logins,
    named: Option<vendetta_protocol::LoginProvider>,
) -> vendetta_base::logins::Logins {
    let mut fallen = logins::fallen(provider);
    fallen.retain(|login| Some(*login) != named);
    rules::unfallen(rules::active().rules(), place, provider, logins, &fallen)
}

/// As [`unfallen`], on this worker's host.
pub(crate) fn unfallen_here(
    provider: &str,
    logins: vendetta_base::logins::Logins,
    fallen: &[vendetta_protocol::LoginProvider],
) -> vendetta_base::logins::Logins {
    let active = rules::active();
    match place(HOST) {
        Some(place) if !active.rules.is_empty() => {
            rules::unfallen(active.rules(), &place, provider, logins, fallen)
        }
        _ => logins,
    }
}

/// What rules say of `provider` on place `name`; none without rules.
fn verdict(name: &str, provider: &str) -> Option<anyhow::Result<Verdict>> {
    let active = rules::active();
    if active.rules.is_empty() {
        return None;
    }
    let (place, sandbox) = locate(name)?;
    Some(
        choices_at(&place, sandbox.as_deref(), provider)
            .map(|choices| rules::verdict(active.rules(), &place, provider, &choices)),
    )
}

/// Whether rules deny every start of `provider` on place `name`, saying why;
/// returns `Err` when placement rules can't be judged (e.g. an unreadable
/// config or sharing grants), so callers treat it as unknown rather than denied.
pub fn harness_denied(name: &str, provider: &str) -> anyhow::Result<Option<String>> {
    match verdict(name, provider) {
        None => Ok(None),
        Some(Ok(verdict)) => Ok(verdict.denied),
        Some(Err(error)) => Err(error),
    }
}

/// Why no harness starts on place `name`, when rules deny each one there.
pub fn none_starts(name: &str) -> anyhow::Result<Option<String>> {
    let mut why = None;
    for harness in vendetta_base::harnesses::launchable() {
        match harness_denied(name, harness.plugin.id())? {
            None => return Ok(None),
            denied => why = why.or(denied),
        }
    }
    Ok(why)
}

fn taken(start: Start) -> Taken {
    Taken {
        logins: start.logins,
        login: start.pick,
    }
}

/// The logins a create of `provider` on place `name` takes: the login it
/// names with its source, checked and never swapped; one named by its provider
/// alone from its configured source, or where rules deny that, the provider's
/// other; else its default, or the first allowed. Refused `harness_denied`/`login_denied`.
pub fn resolve(name: &str, provider: &str, requested: Option<LoginPick>) -> anyhow::Result<Taken> {
    let Some((place, sandbox)) = locate(name) else {
        return logins::resolve(provider, requested);
    };
    let choices = choices_at(&place, sandbox.as_deref(), provider)?;
    // On this worker: its logins, as a create takes them. In one of its
    // sandboxes: what Sharing grants it, the pick's provider named.
    let resolved = match &sandbox {
        None => {
            let mut taken = logins::resolve(provider, requested)?;
            let named = requested.filter(|asked| asked.source.is_some());
            let named = named.map(|asked| asked.provider);
            taken.logins = unfallen(&place, provider, taken.logins, named);
            taken
        }
        Some(_) => {
            let mut start = choices.defaults.clone();
            if let Some(asked) = requested {
                let uses = logins::uses(provider);
                anyhow::ensure!(
                    uses.contains(&asked.provider),
                    "{provider} runs on no {} login{}",
                    asked.provider.name(),
                    vendetta_base::logins::used(&uses)
                );
                start.pick = Some(asked.provider);
                if let Some(source) = asked.source.map(logins::from_wire) {
                    anyhow::ensure!(
                        start.logins.get(&asked.provider) == Some(&source),
                        "{}: a sandbox's agents take the logins its Sharing grants",
                        vendetta_protocol::rpc::projects::refusals::LOGIN_SANDBOX
                    );
                }
            }
            taken(start)
        }
    };
    let active = rules::active();
    if active.rules.is_empty() {
        return Ok(resolved);
    }
    if let Some(LoginPick {
        provider: login,
        source: None,
    }) = requested
    {
        return rules::provider_start(active.rules(), &place, provider, &choices, login)
            .map(taken)
            .map_err(refusal);
    }
    if requested.is_some() || sandbox.is_some() {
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
    let Some((place, sandbox)) = locate(name) else {
        return Ok(());
    };
    let choices = choices_at(&place, sandbox.as_deref(), provider)?;
    // A sandbox's resume takes what Sharing grants it now.
    let start = match sandbox {
        Some(_) => choices.defaults.clone(),
        None => Start {
            logins: taken.logins.clone(),
            pick: taken.login,
        },
    };
    rules::check(active.rules(), &place, provider, &choices, &start).map_err(refusal)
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
        let Some((place, sandbox)) = locate(name) else {
            continue;
        };
        let mut there = BTreeMap::new();
        for provider in providers.clone() {
            // Unjudged where Sharing can't be read: a create there is refused.
            let Ok(choices) = choices_at(&place, sandbox.as_deref(), provider) else {
                continue;
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_config_is_unknown_not_a_placement_denial() {
        vendetta_layers_testing::serve();
        let config = vendetta_base::config::default_path();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "not = [valid toml\n").unwrap();
        let mut cfg = vendetta_base::config::Config::default();
        cfg.placement
            .push(vendetta_base::settings::placement::Rule {
                deny: Some(vendetta_base::settings::placement::Harnesses::One(
                    "claude".into(),
                )),
                reason: Some("no".into()),
                ..Default::default()
            });
        vendetta_base::placement::configure(&cfg);
        let denied = harness_denied("my-sandbox", "claude");
        assert!(
            denied.is_err(),
            "expected unknown (Err) when config.toml fails to parse, got {denied:?}"
        );
    }
}
