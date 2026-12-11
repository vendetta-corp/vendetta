//! What the admin has to share now, item by item: Claude and Git from the
//! proxies' reports, Voice from the services people may call, skills and
//! servers from the Claude proxy's report, vaults and items from the
//! password providers. Titles, details, and states for the overview and
//! the pickers; never a value or a definition.

use super::store::{To, What};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// An item's state for a target, as the apps show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    /// The target has its own of that name, which wins.
    Own,
    /// The admin's side has none now.
    Unavailable,
    /// The admin no longer has it.
    Gone,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Own => "own",
            Self::Unavailable => "unavailable",
            Self::Gone => "gone",
        }
    }
}

/// One item as shown: its title, detail, and state for a target.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub title: String,
    pub detail: String,
    pub state: State,
}

/// Which rows a Sharing list shows at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Available {
    pub claude: bool,
    pub git: bool,
    pub voice: bool,
    pub skills: bool,
    pub passwords: bool,
}

pub fn available() -> Available {
    Available {
        claude: crate::claude_proxy::running(),
        git: crate::git_proxy::status()["plugin"] == "running",
        voice: crate::people::shared_services::gives(&vendetta_plugins::services::shared()),
        skills: crate::people::sharing::reported::reported("skills").is_some(),
        passwords: !crate::secrets::providers::served().is_empty(),
    }
}

/// The clashes key of a target's own skills and servers: a person, or one
/// of their sandboxes (`PERSON/SANDBOX`), or the admin's (`_sandboxes/NAME`).
fn own_key(to: &To) -> Option<String> {
    match to {
        To::Everyone | To::Host => None,
        To::Person(name) => Some(name.clone()),
        To::Project { owner, name } => Some(crate::people::sharing::reported::sandbox_key(
            owner
                .as_deref()
                .unwrap_or(crate::people::sharing::reported::SANDBOXES),
            name,
        )),
    }
}

/// `what` as `to` shows it now.
pub fn shown(what: &What, to: &To) -> Shown {
    match what {
        What::Claude(source) => {
            let login = source.unwrap_or_else(crate::claude_proxy::default_login);
            Shown {
                title: "Claude".into(),
                detail: match login {
                    vendetta_base::logins::Login::Own => "Your login, from this worker",
                    vendetta_base::logins::Login::Coordinator => "Your login, from the coordinator",
                }
                .into(),
                state: if crate::claude_proxy::available(login) {
                    State::Ok
                } else {
                    State::Unavailable
                },
            }
        }
        What::Codex | What::Agy => {
            // From the target's Claude source (#341).
            let login = super::resolve::resolve(to)
                .ok()
                .and_then(|items| super::resolve::claude_source(&items))
                .unwrap_or_else(crate::claude_proxy::default_login);
            Shown {
                title: if *what == What::Codex {
                    "Codex"
                } else {
                    "Antigravity"
                }
                .into(),
                detail: match (what, login) {
                    (What::Codex, vendetta_base::logins::Login::Own) => {
                        "Your ChatGPT login, from this worker"
                    }
                    (What::Codex, _) => "Your ChatGPT login, from the coordinator",
                    (_, vendetta_base::logins::Login::Own) => "Your Google login, from this worker",
                    _ => "Your Google login, from the coordinator",
                }
                .into(),
                state: if crate::claude_proxy::available(login) {
                    State::Ok
                } else {
                    State::Unavailable
                },
            }
        }
        What::Git => {
            let status = crate::git_proxy::status();
            let hosts: Vec<&str> = status["source"]["hosts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            Shown {
                title: "Git".into(),
                detail: hosts.join(", "),
                state: if crate::git_proxy::serving(&status) {
                    State::Ok
                } else {
                    State::Unavailable
                },
            }
        }
        What::Voice => Shown {
            title: "Voice".into(),
            detail: "Transcription and reading aloud".into(),
            state: if crate::people::shared_services::gives(&vendetta_plugins::services::shared()) {
                State::Ok
            } else {
                State::Unavailable
            },
        },
        What::Skill(name) | What::Mcp(name) => tool(what, name, to),
        What::Tool { server, tool: name } => one_tool(server, name, to),
        What::Vault { scheme, vault } => {
            let Some(vaults) = vaults(scheme) else {
                return Shown {
                    title: vault.clone(),
                    detail: String::new(),
                    state: State::Unavailable,
                };
            };
            match vaults.iter().find(|found| &found.id == vault) {
                Some(found) => Shown {
                    title: found.name.clone(),
                    detail: String::new(),
                    state: State::Ok,
                },
                None => Shown {
                    title: vault.clone(),
                    detail: String::new(),
                    state: State::Gone,
                },
            }
        }
        What::Item {
            scheme,
            vault,
            item,
        } => {
            let vault_name = vaults(scheme).and_then(|vaults| {
                vaults
                    .into_iter()
                    .find(|found| &found.id == vault)
                    .map(|found| found.name)
            });
            let Some(vault_name) = vault_name else {
                return Shown {
                    title: item.clone(),
                    detail: String::new(),
                    state: State::Unavailable,
                };
            };
            match item_title(scheme, vault, item) {
                Some(title) => Shown {
                    title,
                    detail: vault_name,
                    state: State::Ok,
                },
                None => Shown {
                    title: item.clone(),
                    detail: vault_name,
                    state: State::Gone,
                },
            }
        }
    }
}

fn tool(what: &What, name: &str, to: &To) -> Shown {
    // Another gateway's: its own side says what it has.
    if let Some((item, provider)) = crate::people::sharing::reported::remote(name) {
        return Shown {
            title: item.to_owned(),
            detail: format!("From {provider}"),
            state: State::Ok,
        };
    }
    let (key, kind) = match what {
        What::Skill(_) => ("skills", "skill"),
        _ => ("mcp", "mcp"),
    };
    let Some(items) = crate::people::sharing::reported::reported(key) else {
        return Shown {
            title: name.to_owned(),
            detail: String::new(),
            state: State::Unavailable,
        };
    };
    let Some(item) = items.iter().find(|item| item["name"] == name) else {
        return Shown {
            title: name.to_owned(),
            detail: String::new(),
            state: State::Gone,
        };
    };
    let detail = if kind == "skill" {
        item["description"].as_str().unwrap_or_default().to_owned()
    } else {
        "Acts as you".to_owned()
    };
    let state = match item["state"].as_str() {
        Some("ok") => State::Ok,
        _ => State::Unavailable,
    };
    let state = match own_key(to) {
        Some(key)
            if state == State::Ok
                && crate::people::sharing::reported::has_own(&key, kind, name) =>
        {
            State::Own
        }
        _ => state,
    };
    let detail = if state == State::Own {
        "Their own of this name wins".to_owned()
    } else if state == State::Unavailable
        && let Some(reason) = item["reason"].as_str()
    {
        // Why the admin's side has none now, such as a sign-in it needs.
        reason.to_owned()
    } else {
        detail
    };
    Shown {
        title: name.to_owned(),
        detail,
        state,
    }
}

/// One tool of a server: the server's state, and gone once the server's
/// listing no longer has it.
fn one_tool(server: &str, name: &str, to: &To) -> Shown {
    if let Some((_, provider)) = crate::people::sharing::reported::remote(server) {
        return Shown {
            title: name.to_owned(),
            detail: format!("From {server} on {provider}"),
            state: State::Ok,
        };
    }
    let of_server = tool(&What::Mcp(server.to_owned()), server, to);
    let listed = crate::people::sharing::reported::reported("mcp")
        .and_then(|items| items.into_iter().find(|item| item["name"] == server))
        .and_then(|item| item["tools"].as_array().cloned());
    let state = match (&of_server.state, &listed) {
        (State::Ok, Some(tools)) if !tools.iter().any(|tool| tool == name) => State::Gone,
        (state, _) => *state,
    };
    Shown {
        title: name.to_owned(),
        detail: if state == State::Ok {
            format!("From {server}")
        } else {
            of_server.detail
        },
        state,
    }
}

/// How long a provider's vault list is kept: an overview reads every item.
const FRESH: Duration = Duration::from_secs(10);

type Vaults = Vec<vendetta_protocol::secrets::Vault>;

/// What was read, and when, by key.
type Cache<T> = Mutex<BTreeMap<String, (Instant, Option<T>)>>;

fn vault_cache() -> &'static Cache<Vaults> {
    vendetta_instance::instance_local! {
        static CACHE: OnceLock<Cache<Vaults>> = OnceLock::new();
    }
    CACHE.get_or_init(Mutex::default)
}

/// The vaults `scheme`'s provider lists now; none while it is not served,
/// locked, or signed out.
pub fn vaults(scheme: &str) -> Option<Vaults> {
    if let Some((at, vaults)) = vault_cache().lock().unwrap().get(scheme)
        && at.elapsed() < FRESH
    {
        return vaults.clone();
    }
    let served = crate::secrets::providers::served()
        .iter()
        .any(|(served, _)| served == scheme);
    let vaults = served
        .then(|| {
            crate::secrets::providers::status(
                scheme,
                true,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .ok()
        })
        .flatten()
        .filter(|status| status.state == vendetta_protocol::secrets::ProviderState::Ready)
        .map(|status| status.vaults);
    vault_cache()
        .lock()
        .unwrap()
        .insert(scheme.to_owned(), (Instant::now(), vaults.clone()));
    vaults
}

fn item_cache() -> &'static Cache<(String, String)> {
    vendetta_instance::instance_local! {
        static CACHE: OnceLock<Cache<(String, String)>> = OnceLock::new();
    }
    CACHE.get_or_init(Mutex::default)
}

/// An item's id and title as its provider describes it, named by id (or a
/// title the provider matches) within a vault id; none when the provider
/// has no such item in that vault.
fn described(scheme: &str, vault: &str, item: &str) -> Option<(String, String)> {
    let key = format!("{scheme}://{vault}/{item}");
    if let Some((at, found)) = item_cache().lock().unwrap().get(&key)
        && at.elapsed() < FRESH * 6
    {
        return found.clone();
    }
    let reference = vendetta_protocol::secrets::SecretRef::new(scheme, vault, item, None).ok()?;
    let found = crate::secrets::providers::describe(
        &reference,
        Duration::ZERO,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .ok()
    .filter(|described| described.item.vault.id == vault)
    .map(|described| (described.item.id, described.item.title));
    item_cache()
        .lock()
        .unwrap()
        .insert(key, (Instant::now(), found.clone()));
    found
}

/// An item's title, by its ids.
fn item_title(scheme: &str, vault: &str, item: &str) -> Option<String> {
    described(scheme, vault, item)
        .filter(|(id, _)| id == item)
        .map(|(_, title)| title)
}

/// A vault by name or id: `vault:SCHEME://NAME` as the store keeps it, by
/// id. `secrets_ambiguous` for a name two vaults have.
pub(crate) fn vault_by_name(scheme: &str, reference: &str) -> anyhow::Result<String> {
    let vaults = vaults(scheme).ok_or_else(|| {
        anyhow::anyhow!("sharing_unknown: {scheme} is not unlocked here, so its vaults are unknown")
    })?;
    if let Some(found) = vaults.iter().find(|vault| vault.id == reference) {
        return Ok(found.id.clone());
    }
    let named: Vec<_> = vaults
        .iter()
        .filter(|vault| vault.name == reference)
        .collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => anyhow::bail!("sharing_unknown: no vault {reference} in {scheme}"),
        _ => anyhow::bail!("secrets_ambiguous: two vaults are called {reference}; name it by id"),
    }
}

/// An item by name or id within a vault (already an id), its id.
pub(crate) fn item_by_name(scheme: &str, vault: &str, reference: &str) -> anyhow::Result<String> {
    // By id, or a title the provider matches: kept by its id either way.
    if let Some((id, _)) = described(scheme, vault, reference) {
        return Ok(id);
    }
    let found = crate::secrets::providers::search(
        scheme,
        &vendetta_protocol::secrets::SearchArgs {
            query: reference.to_owned(),
            vaults: Some(vec![vault.to_owned()]),
            limit: vendetta_protocol::secrets::MAX_SEARCH,
        },
        true,
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    let named: Vec<_> = found
        .items
        .iter()
        .filter(|item| item.title == reference && item.vault.id == vault)
        .collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => anyhow::bail!("sharing_unknown: no item {reference} in that vault"),
        _ => anyhow::bail!("secrets_ambiguous: two items are called {reference}; name it by id"),
    }
}
