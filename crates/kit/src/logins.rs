//! A new agent's Login row (docs/app-protocol.md, "Options"): every app
//! builds the row, its grayed entries, its preselection, and the models it
//! shows from `agents options` here.

use serde::Serialize;
use vendetta_app_wire::{
    AgentLogin, LaunchLogin, LaunchOptions, LaunchProvider, LoginProvider, LoginSource,
    PlacementVerdict,
};

/// One entry of the Login row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitLoginEntry {
    /// `claude`, `codex`, `google`, or `native`.
    pub provider: String,
    /// `own` or `coordinator`.
    pub source: String,
    /// "Claude on desk", "omp's own login".
    pub label: String,
    /// Whether it may be picked on the place; a denied one shows grayed.
    pub allowed: bool,
    /// Why it is denied, shown under it.
    pub reason: Option<String>,
    /// The one to preselect: the place's default, else the harness's, else
    /// the first allowed.
    pub selected: bool,
    /// That there is no such login to start on, and where to sign in if that
    /// helps: a note while it is the selected one, which still may be picked.
    pub missing: Option<String>,
}

impl KitLoginEntry {
    /// Whether this is `login`.
    pub(crate) fn is(&self, login: &AgentLogin) -> bool {
        self.provider == login.provider.name() && self.source == wire_name(login.source)
    }
}

/// The place an app passes for "no place chosen": this worker's host.
const HOST: &str = "host";

/// That there is no `login` to start on at `place`, on the computer `host`
/// names: known of this worker's host alone, as another's own logins are not.
fn missing(login: &LaunchLogin, place: &str, host: Option<&str>) -> Option<String> {
    let here = place.is_empty() || place == HOST;
    let name = login.provider.label();
    if here && login.unserved {
        return Some(format!(
            "No coordinator serves a {name} login: pick another login"
        ));
    }
    (here && login.missing).then(|| match login.source {
        LoginSource::Coordinator => {
            format!("No {name} login on the coordinator: sign in there")
        }
        LoginSource::Own => format!(
            "No {name} login on {} or the coordinator: sign in on either one",
            host.unwrap_or("this computer")
        ),
    })
}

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
    let denial = |login: &LaunchLogin| {
        verdict.and_then(|verdict| {
            verdict
                .logins
                .iter()
                .find(|denied| denied.provider == login.provider && denied.source == login.source)
                .map(|denied| denied.reason.clone())
        })
    };
    let harness_denied = verdict.and_then(|verdict| verdict.reason.clone());
    let mut entries: Vec<KitLoginEntry> = listed
        .logins
        .iter()
        .map(|login| {
            let reason = harness_denied.clone().or_else(|| denial(login));
            let provider = login.provider.name().to_owned();
            let source = wire_name(login.source);
            let missing = missing(login, place, host);
            KitLoginEntry {
                // The server names the harness whose own login it is.
                label: if login.provider == LoginProvider::Native {
                    login.label.clone()
                } else {
                    let label = crate::words::login(&provider, &source, host.map(str::to_owned));
                    if missing.is_some() && login.unserved {
                        format!("{label} (not served)")
                    } else if missing.is_some() {
                        format!("{label} (not signed in)")
                    } else {
                        label
                    }
                },
                provider,
                source,
                allowed: reason.is_none(),
                reason,
                selected: false,
                missing,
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
