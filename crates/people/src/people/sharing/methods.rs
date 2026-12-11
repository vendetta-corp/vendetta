//! `sharing_set`, `sharing_sources`, and `sharing_search`: the admin's
//! switches and pickers (docs/dev/plans/sharing.md, "Writes", "Pickers'
//! sources"). Agents set skills only; the rest acts with the owner's
//! credentials, so only the owner changes it.

use super::catalog::{self, State};
use super::resolve::resolve_in;
use super::store::{self, Entry, To, What};
use crate::people::handle::Handle;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use vendetta_protocol::Event;
use vendetta_protocol::rpc::people as wire;

fn publish(events: &[Event]) {
    if let Some(peers) = crate::people::peers::peers() {
        for event in events {
            (peers.context.publish)(event);
        }
    }
}

/// The people Vendetta added, by name.
fn person_known(name: &str) -> Result<bool> {
    Ok(
        crate::people::members::registry::Store::peek(&super::admin_state())?
            .instances
            .iter()
            .any(|instance| instance.name == name),
    )
}

/// The admin's sandbox projects, by name.
pub fn admin_projects() -> Vec<String> {
    let settings = match crate::people::sandboxes::link::links() {
        Some(links) => links.settings(),
        None => crate::people::sandboxes::settings(None),
    };
    settings
        // An attached sandbox is its host's to share.
        .map(|settings| {
            settings
                .projects
                .iter()
                .filter(|(_, project)| project.attached.is_none())
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Checks that `to` names someone or something there, and that it takes
/// `what` at all.
pub(super) fn check(to: &To, what: &What) -> Result<()> {
    match to {
        To::Everyone => {}
        To::Host => ensure!(
            matches!(
                what,
                What::Skill(_) | What::Mcp(_) | What::Tool { .. } | What::Claude(Some(_))
            ),
            "sharing_not_here: your own agents take skills, MCP tools, and Claude's source only"
        ),
        To::Person(name) => ensure!(
            person_known(name)?,
            "sharing_unknown: no person called {name}"
        ),
        To::Project { owner: None, name } => {
            ensure!(
                admin_projects().contains(name),
                "not_sandbox: {name} is not one of your sandbox projects"
            );
            ensure!(
                !matches!(what, What::Git | What::Claude(None)),
                "sharing_not_here: your own projects always have your Claude and Git"
            );
        }
        To::Project {
            owner: Some(owner),
            name,
        } => {
            ensure!(
                person_known(owner)?,
                "sharing_unknown: no person called {owner}"
            );
            ensure!(
                name != crate::people::sandboxes::CHATS_SANDBOX,
                "sharing_chats: their Chats gets what {owner} has; share it with them"
            );
            let known = crate::proxies::reported_sandboxes()
                .get(owner)
                .is_some_and(|sandboxes| sandboxes.contains(name));
            ensure!(
                known,
                "sharing_unknown: {owner} has no sandbox project called {name}"
            );
        }
    }
    ensure!(
        !(matches!(to, To::Project { .. }) && *what == What::Voice),
        "sharing_not_here: Voice is for people's apps; a project has none"
    );
    Ok(())
}

/// A vault or item named by name, as the store keeps it: by ids.
fn by_ids(what: What) -> Result<What> {
    Ok(match what {
        What::Vault { scheme, vault } => What::Vault {
            vault: catalog::vault_by_name(&scheme, &vault)?,
            scheme,
        },
        What::Item {
            scheme,
            vault,
            item,
        } => {
            let vault = catalog::vault_by_name(&scheme, &vault)?;
            What::Item {
                item: catalog::item_by_name(&scheme, &vault, &item)?,
                vault,
                scheme,
            }
        }
        other => other,
    })
}

/// Agents set skills only (owner, 2026-11-22): everything else acts with
/// the owner's credentials.
fn allowed(control: &dyn Handle, what: &What) -> Result<()> {
    if !matches!(what, What::Skill(_)) {
        control
            .require_owner_or_worker("sharing_set")
            .map_err(|_| {
                anyhow::anyhow!(
                    "owner_only: only you change who gets your {}, not an agent",
                    match what {
                        What::Claude(_) => "Claude",
                        What::Codex => "Codex login",
                        What::Agy => "Antigravity login",
                        What::Git => "Git",
                        What::Voice => "Voice",
                        What::Mcp(_) | What::Tool { .. } => "MCP servers and tools",
                        _ => "passwords",
                    }
                )
            })?;
    }
    Ok(())
}

/// `sharing_set {to, what: "claude", login}`: where `to`'s Claude login
/// comes from, `own`, `coordinator`, or `default` (the worker's `[claude]
/// login`), named on `to`'s own entry. Claude stays as it was: a target
/// that gets it from a wider entry, or always has it, gets one of its own
/// naming the source; `default` there needs none.
fn set_login(control: &mut dyn Handle, to: To, login: String) -> Result<Value> {
    allowed(control, &What::Claude(None))?;
    let source = match login.as_str() {
        "default" => None,
        other => Some(vendetta_base::logins::Login::parse(other)?),
    };
    // Your own agents and projects take a source only: check one.
    check(
        &to,
        &What::Claude(Some(source.unwrap_or(vendetta_base::logins::Login::Own))),
    )?;
    let what = What::Claude(source);
    let changed = store::change(&super::admin_state(), |store| {
        let own = store.on(&to).any(|kept| matches!(kept, What::Claude(_)));
        let always = !super::resolve::takes(&to, &What::Claude(None));
        let entry = Entry {
            to: to.clone(),
            what: what.clone(),
        };
        if source.is_none() && always {
            return store.set(entry, false);
        }
        if source.is_none() && !own {
            return Ok(false);
        }
        store.set(entry, true)
    })?;
    if changed {
        publish(&[Event::Sharing, Event::ProxyTargets, Event::People]);
    }
    answer(wire::SharingSetAnswer::Login {
        entry: wire::SharingEntry {
            to: to.to_string(),
            what: what.to_string(),
        },
        login,
    })
}

fn answer(answer: impl serde::Serialize) -> Result<Value> {
    Ok(serde_json::to_value(answer)?)
}

/// Turns one entry on or off: at once, no job.
pub(super) fn set(control: &mut dyn Handle, args: &Value) -> Result<Value> {
    let args: wire::SharingSet = serde_json::from_value(args.clone())?;
    let to = To::parse(&args.to)?;
    let what = What::parse(&args.what)?;
    if let Some(login) = args.login {
        ensure!(
            what == What::Claude(None),
            "sharing_unknown: login is Claude's: what is \"claude\""
        );
        return set_login(control, to, login);
    }
    let on = args.on.context("on is true or false")?;
    allowed(control, &what)?;
    check(&to, &what)?;
    let what = if on {
        by_ids(what)?
    } else {
        // Off always works, even for what the admin no longer has: by ids
        // when the name still resolves, else as given.
        by_ids(what.clone()).unwrap_or(what)
    };
    if on {
        let shown = catalog::shown(&what, &to);
        ensure!(
            shown.state == State::Ok,
            "sharing_unknown: {} is not yours to share now ({})",
            shown.title,
            shown.state.name()
        );
    }
    let entry = Entry {
        to: to.clone(),
        what: what.clone(),
    };
    let changed = store::change(&super::admin_state(), |store| store.set(entry, on))?;
    if changed {
        publish(&[Event::Sharing, Event::ProxyTargets, Event::People]);
    }
    answer(wire::SharingSetAnswer::Switched {
        entry: wire::SharingEntry {
            to: to.to_string(),
            what: what.to_string(),
        },
        on,
    })
}

/// `sharing_sources {kind, to}`: every skill, server, or vault the admin
/// has, each with whether `to` gets it and from where.
pub(super) fn sources(args: &Value) -> Result<Value> {
    let args: wire::SharingSources = serde_json::from_value(args.clone())?;
    let to = To::parse(&args.to)?;
    let resolved = resolve_in(&store::read(&super::admin_state())?, &to);
    let sources_of = |what: &What| -> Vec<wire::SharingSource> {
        resolved
            .iter()
            .find(|item| &item.what == what)
            .map(|item| {
                item.sources
                    .iter()
                    .copied()
                    .map(super::overview::source)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut items = Vec::new();
    let running = |running: bool| {
        if running {
            wire::SourcesPlugin::Running
        } else {
            wire::SourcesPlugin::Unavailable
        }
    };
    let plugin;
    match args.kind {
        wire::SourcesKind::Skill | wire::SourcesKind::Mcp => {
            let skill = args.kind == wire::SourcesKind::Skill;
            let key = if skill { "skills" } else { "mcp" };
            let reported = crate::people::sharing::reported::reported(key);
            plugin = running(reported.is_some());
            for item in reported.into_iter().flatten() {
                let Some(name) = item["name"].as_str() else {
                    continue;
                };
                let what = if skill {
                    What::Skill(name.to_owned())
                } else {
                    What::Mcp(name.to_owned())
                };
                let shown = catalog::shown(&what, &to);
                let state = match (item["state"].as_str(), shown.state) {
                    (_, State::Own) => wire::SourceState::Own,
                    (Some("refused"), _) => wire::SourceState::Refused,
                    (Some("failed"), _) => wire::SourceState::Failed,
                    _ => wire::SourceState::Ok,
                };
                let sources = sources_of(&what);
                items.push(wire::SourceItem {
                    what: what.to_string(),
                    title: name.to_owned(),
                    detail: shown.detail,
                    state,
                    reason: item["reason"].as_str().map(str::to_owned),
                    on: !sources.is_empty(),
                    sources,
                });
            }
        }
        wire::SourcesKind::Vault => {
            let served = crate::secrets::providers::served();
            plugin = running(!served.is_empty());
            for (scheme, _) in served {
                let Some(vaults) = catalog::vaults(&scheme) else {
                    continue;
                };
                for vault in vaults {
                    let what = What::Vault {
                        scheme: scheme.clone(),
                        vault: vault.id.clone(),
                    };
                    let sources = sources_of(&what);
                    items.push(wire::SourceItem {
                        what: what.to_string(),
                        title: vault.name,
                        detail: String::new(),
                        state: wire::SourceState::Ok,
                        reason: None,
                        on: !sources.is_empty(),
                        sources,
                    });
                }
            }
        }
    }
    answer(wire::SourcesAnswer { plugin, items })
}

/// `sharing_search {query, to, limit?}`: the admin's items by title, for the
/// owner only. Metadata, never a value.
pub(super) fn search(control: &dyn Handle, args: &Value) -> Result<Value> {
    let args: wire::SharingSearch = serde_json::from_value(args.clone())?;
    control
        .require_owner_or_worker("sharing_search")
        .map_err(|_| anyhow::anyhow!("owner_only: only you search your passwords, not an agent"))?;
    let query = args.query.trim();
    let to = To::parse(&args.to)?;
    let limit = args.limit.unwrap_or(20).clamp(1, 50) as usize;
    if query.is_empty() {
        return answer(wire::SearchAnswer::default());
    }
    ensure!(query.len() <= 256, "Search for 1 to 256 bytes");
    let resolved = resolve_in(&store::read(&super::admin_state())?, &to);
    let mut items = Vec::new();
    for (scheme, _) in crate::secrets::providers::served() {
        if catalog::vaults(&scheme).is_none() {
            continue;
        }
        let found = crate::secrets::providers::search(
            &scheme,
            &vendetta_protocol::secrets::SearchArgs {
                query: query.to_owned(),
                vaults: None,
                limit,
            },
            true,
            &std::sync::atomic::AtomicBool::new(false),
        );
        for item in found.map(|found| found.items).unwrap_or_default() {
            let what = What::Item {
                scheme: scheme.clone(),
                vault: item.vault.id.clone(),
                item: item.id.clone(),
            };
            let on = resolved.iter().any(|resolved| resolved.what == what);
            items.push(wire::SearchItem {
                what: what.to_string(),
                title: item.title,
                detail: item.vault.name,
                on,
            });
        }
    }
    items.truncate(limit);
    answer(wire::SearchAnswer { items })
}
