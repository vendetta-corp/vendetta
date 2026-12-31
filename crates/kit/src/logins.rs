//! A new agent's Login row (docs/app-protocol.md, "Options"): every app
//! builds the row, its grayed entries, its preselection, and the models it
//! shows from `agents options` here.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::{
    AgentLogin, LaunchOptions, LaunchProvider, LoginProvider, LoginSource, PlacementVerdict,
};

/// One entry of the Login row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitLoginEntry {
    /// `claude`, `codex`, `google`, or `native`.
    pub provider: String,
    /// `own` or `coordinator`.
    pub source: String,
    /// "Claude on desk", "omp's own login", "Codex on desk · signed out".
    pub label: String,
    /// Whether it may be picked on the place; a denied one shows grayed.
    pub allowed: bool,
    /// Why it is denied, shown under it.
    pub reason: Option<String>,
    /// The one to preselect: the place's default, else the harness's, else
    /// the first allowed.
    pub selected: bool,
}

impl KitLoginEntry {
    /// Whether this is `login`.
    pub(crate) fn is(&self, login: &AgentLogin) -> bool {
        self.provider == login.provider.name() && self.source == wire_name(login.source)
    }

    /// It as `create` names one.
    pub(crate) fn login(&self) -> Option<AgentLogin> {
        Some(AgentLogin {
            provider: LoginProvider::parse(&self.provider)?,
            source: serde_json::from_value(self.source.as_str().into()).ok()?,
        })
    }
}

/// The place an app passes for "no place chosen": this worker's host.
const HOST: &str = "host";

pub(crate) fn verdict_of<'a>(
    options: &'a LaunchOptions,
    place: &str,
    provider: &str,
) -> Option<&'a PlacementVerdict> {
    let place = if place.is_empty() { HOST } else { place };
    options.placement.get(place)?.get(provider)
}

fn listed<'a>(options: &'a LaunchOptions, provider: &str) -> Option<&'a LaunchProvider> {
    options
        .providers
        .iter()
        .find(|listed| listed.provider == provider)
}

fn wire_name<T: Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The Login row of `provider` on `place` (empty: the host): each login it
/// can start on, denied ones with their reason, one selected. Empty for a
/// harness that runs on no login, or one the options do not list. `host` is
/// the place's computer by name, when known.
pub fn row(
    options: &LaunchOptions,
    place: &str,
    provider: &str,
    host: Option<&str>,
) -> Vec<KitLoginEntry> {
    let Some(listed) = listed(options, provider) else {
        return Vec::new();
    };
    let verdict = verdict_of(options, place, provider);
    let denial = |login: &vendetta_app_wire::LaunchLogin| {
        verdict.and_then(|verdict| {
            verdict
                .logins
                .iter()
                .find(|denied| denied.provider == login.provider && denied.source == login.source)
                .map(|denied| denied.reason.clone())
        })
    };
    // The options tell of their own worker's logins alone.
    let here = place.is_empty() || place == HOST;
    let harness_denied = verdict.and_then(|verdict| verdict.reason.clone());
    let mut entries: Vec<KitLoginEntry> = listed
        .logins
        .iter()
        .map(|login| {
            let reason = harness_denied.clone().or_else(|| denial(login));
            let provider = login.provider.name().to_owned();
            let source = wire_name(login.source);
            // The server names the harness whose own login it is.
            let mut label = if login.provider == LoginProvider::Native {
                login.label.clone()
            } else {
                crate::words::login(&provider, &source, host.map(str::to_owned))
            };
            if login.signed_out && here {
                label.push_str(" · signed out");
            }
            KitLoginEntry {
                label,
                provider,
                source,
                allowed: reason.is_none(),
                reason,
                selected: false,
            }
        })
        .collect();
    let preferred = verdict
        .and_then(|verdict| verdict.default_login)
        .or(listed.default_login);
    let chosen = preferred
        .and_then(|login| {
            entries
                .iter()
                .position(|entry| entry.allowed && entry.is(&login))
        })
        .or_else(|| {
            // Keep the preferred provider where another source of it is allowed.
            preferred.and_then(|login| {
                entries
                    .iter()
                    .position(|entry| entry.allowed && entry.provider == login.provider.name())
            })
        })
        .or_else(|| entries.iter().position(|entry| entry.allowed));
    if let Some(index) = chosen {
        entries[index].selected = true;
    }
    entries
}

/// A running agent, as its Login choice reads it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Running {
    /// Its harness.
    pub provider: String,
    /// The computer it runs on, by name; none for the one the options are of.
    pub worker: Option<String>,
    /// The computer the options are of.
    pub own: Option<String>,
    /// The login it runs on, and every one it uses, as `agents info` gives them.
    pub login: Option<AgentLogin>,
    pub logins: Vec<AgentLogin>,
    /// Its computer's name as shown.
    pub host: Option<String>,
}

/// The logins a running agent can go on with ([`row`]), the one it runs on
/// selected. Empty when that is not known, or there is no other.
pub fn running(options: &LaunchOptions, agent: &Running) -> Vec<KitLoginEntry> {
    let Some(login) = agent.login.or(match agent.logins[..] {
        [only] => Some(only),
        _ => None,
    }) else {
        return Vec::new();
    };
    let place = agent
        .worker
        .as_deref()
        .filter(|worker| agent.own.as_deref() != Some(worker))
        .unwrap_or(HOST);
    let mut entries = row(options, place, &agent.provider, agent.host.as_deref());
    for entry in &mut entries {
        entry.selected = entry.is(&login);
    }
    if entries.len() < 2 || !entries.iter().any(|entry| entry.selected) {
        return Vec::new();
    }
    entries
}

/// What the Login choice of a running agent says under it.
pub const RESTARTS: &str = "Another login restarts the agent. The conversation goes on.";

/// The indexes of `provider`'s models offered on the picked login: those
/// on its provider (or on every login), and of its source where a model
/// names one. `login` and `source` as the wire names them; an unknown one
/// keeps every model.
pub fn models(options: &LaunchOptions, provider: &str, login: &str, source: &str) -> Vec<u32> {
    let Some(listed) = listed(options, provider) else {
        return Vec::new();
    };
    let login = LoginProvider::parse(login);
    let source: Option<LoginSource> = serde_json::from_value(serde_json::Value::from(source)).ok();
    listed
        .models
        .iter()
        .enumerate()
        .filter(|(_, model)| {
            let on_login = match (login, model.login) {
                (Some(picked), Some(runs)) => picked == runs,
                _ => true,
            };
            let from_source = match (source, model.source) {
                (Some(picked), Some(only)) => picked == only,
                _ => true,
            };
            on_login && from_source
        })
        .map(|(index, _)| index as u32)
        .collect()
}

/// Options as the apps hold them, from JSON; none when they do not read.
pub fn parse(options: &str) -> Option<LaunchOptions> {
    serde_json::from_str(options).ok()
}
