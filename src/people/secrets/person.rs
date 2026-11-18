//! A person's side: for a scheme none of their own plugins serves, the
//! admin's provider over their link stands in as theirs, showing only the
//! vaults the admin shares with them. Their own worker keeps everything
//! else (policy, cards, grants, audit), so they approve their own agents;
//! the vaults it shares their agents see without a switch. Values come back
//! only in a call's answer.

use super::{Call, Context, seam};
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    DESCRIBE, ErrorCode, ProviderStatus, ProviderSummary, REVEAL, SAVE, SEARCH, STATUS,
};

/// The plugin a provider summary names for the admin's.
pub(crate) const ADMIN_PLUGIN: &str = "admin";
/// How long the admin's status is taken as known, and waited for.
const STATUS_FRESH: Duration = Duration::from_secs(5);
const STATUS_TIME: Duration = Duration::from_secs(5);
/// A search or describe, and a reveal or save, over the link.
const LOOKUP_TIME: Duration = Duration::from_secs(40);
const USE_TIME: Duration = Duration::from_secs(60);

type Known = Option<(Instant, Option<Vec<(String, ProviderStatus)>>)>;

fn known() -> &'static Mutex<Known> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

/// Each scheme the admin shares vaults of with this person, with the
/// provider's status as they see it; `None` on the admin's worker, while the
/// admin cannot be reached, or when it shares none.
fn admin_status() -> Option<Vec<(String, ProviderStatus)>> {
    if let Some((at, status)) = known().lock().unwrap().as_ref()
        && at.elapsed() < STATUS_FRESH
    {
        return status.clone();
    }
    let status = ask_status();
    *known().lock().unwrap() = Some((Instant::now(), status.clone()));
    status
}

fn ask_status() -> Option<Vec<(String, ProviderStatus)>> {
    let (peers, link) = crate::people::shared_services::admin_link()?;
    let answer = link
        .call(&peers, super::STATUS, json!({}), STATUS_TIME)
        .ok()?;
    let providers = answer["providers"]
        .as_array()?
        .iter()
        .filter_map(|provider| {
            let scheme = provider["scheme"].as_str()?;
            vendetta_protocol::secrets::valid_scheme(scheme).then_some(())?;
            let status = serde_json::from_value(provider["status"].clone()).ok()?;
            Some((scheme.to_owned(), status))
        })
        .collect::<Vec<_>>();
    (!providers.is_empty()).then_some(providers)
}

/// The admin's providers this worker uses: those of schemes none of its own
/// plugins serves.
fn admin_providers_now() -> Vec<(String, ProviderStatus)> {
    let Some(status) = admin_status() else {
        return Vec::new();
    };
    let own = seam::local_schemes();
    status
        .into_iter()
        .filter(|(scheme, _)| !own.contains(scheme))
        .collect()
}

/// Whether the admin's provider serves `scheme` here (core API C).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the core's provider routing calls it (core API C)"
    )
)]
pub(crate) fn admin_serves(scheme: &str) -> bool {
    admin_providers_now()
        .iter()
        .any(|(served, _)| served == scheme)
}

/// The admin's providers for `secret_status`: every vault they list is one
/// the admin shares with this person, and their agents see it.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the core's provider routing calls it (core API C)"
    )
)]
pub(crate) fn admin_providers() -> Vec<ProviderSummary> {
    admin_providers_now()
        .into_iter()
        .map(|(scheme, status)| ProviderSummary {
            agent_vaults: status.vaults.iter().map(|vault| vault.id.clone()).collect(),
            scheme,
            plugin: ADMIN_PLUGIN.into(),
            status,
        })
        .collect()
}

/// Whether a vault of the admin's provider is shared with this person, so
/// their agents see it (core API C).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the core's provider routing calls it (core API C)"
    )
)]
pub(crate) fn admin_vault(scheme: &str, vault: &str) -> bool {
    admin_providers_now().iter().any(|(served, status)| {
        served == scheme && status.vaults.iter().any(|shared| shared.id == vault)
    })
}

/// A provider method of `scheme` (`status`, `search`, `describe`, `reveal`,
/// `save`, as the provider contract has them) answered by the admin's
/// provider (core API C). `context` says who asked and how, for the admin's
/// audit of a reveal or save.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the core's provider routing calls it (core API C)"
    )
)]
pub(crate) fn admin_call(
    scheme: &str,
    method: &str,
    args: Value,
    context: Option<&Context>,
    stop: &AtomicBool,
) -> Result<Value> {
    let (link_method, time) = match method {
        STATUS => {
            *known().lock().unwrap() = None;
            let status = admin_providers_now()
                .into_iter()
                .find(|(served, _)| served == scheme)
                .map(|(_, status)| status)
                .with_context(|| unavailable(scheme))?;
            return Ok(serde_json::to_value(status)?);
        }
        SEARCH => (super::SEARCH, LOOKUP_TIME),
        DESCRIBE => (super::DESCRIBE, LOOKUP_TIME),
        REVEAL => (super::REVEAL, USE_TIME),
        SAVE => (super::SAVE, USE_TIME),
        other => bail!("secrets_failed: no provider method {other}"),
    };
    let context = matches!(method, REVEAL | SAVE).then_some(context).flatten();
    let params = Call::wire(scheme, context, args)?;
    over_link(scheme, link_method, params, time, stop)
}

fn unavailable(scheme: &str) -> String {
    format!(
        "{}: the admin shares no {scheme} vaults with you now",
        ErrorCode::Unavailable.as_str()
    )
}

/// One call on the admin's worker, on a link connection of its own that a
/// stop closes. An answer that is not a secrets error is reworded as one.
fn over_link(
    scheme: &str,
    method: &str,
    params: Value,
    time: Duration,
    stop: &AtomicBool,
) -> Result<Value> {
    let (peers, link) = crate::people::shared_services::admin_link().with_context(|| {
        format!(
            "{}: the admin's Vendetta cannot be reached",
            ErrorCode::Unavailable.as_str()
        )
    })?;
    let client = Arc::new(link.connect_fresh(&peers).map_err(|_| {
        anyhow!(
            "{}: the admin's Vendetta cannot be reached",
            ErrorCode::Unavailable.as_str()
        )
    })?);
    let (sender, reply) = mpsc::channel();
    {
        let (client, method) = (client.clone(), method.to_owned());
        thread::Builder::new()
            .name("admin secret call".into())
            .spawn(move || {
                let _ = sender.send(client.call_timeout(&method, params, time));
            })?;
    }
    let result = loop {
        match reply.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Acquire) => {
                break Err(anyhow!(
                    "{}: the caller went; nothing was resent",
                    ErrorCode::Failed.as_str()
                ));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                break Err(anyhow!(
                    "{}: the admin's answer never came",
                    ErrorCode::Failed.as_str()
                ));
            }
        }
    };
    client.close();
    result.map_err(|error| {
        let text = format!("{error:#}");
        match ErrorCode::of(&text) {
            Some(_) => anyhow!(text),
            None if text.starts_with("peer_unsupported") => anyhow!(unavailable(scheme)),
            None => anyhow!(
                "{}: the admin's {scheme} provider did not answer",
                ErrorCode::Failed.as_str()
            ),
        }
    })
}

/// What the admin shares of its vaults, as the person's Connections show
/// it: a provider node they see and cannot change; none when nothing is.
pub(crate) fn given_node(admin: &str) -> Option<(String, Value)> {
    let providers = admin_providers_now();
    if providers.is_empty() {
        return None;
    }
    let vaults: Vec<String> = providers
        .iter()
        .flat_map(|(_, status)| {
            status.vaults.iter().map(|vault| {
                if vault.writable {
                    format!("{} (saves too)", vault.name)
                } else {
                    vault.name.clone()
                }
            })
        })
        .collect();
    Some((
        "secrets".into(),
        json!({"kind": "provider", "name": "Vaults",
            "description": format!("Vaults {admin} shares with you: {}. Your agents ask; you approve.", vaults.join(", ")),
            "icon": {"symbol": "key"}, "origin": "admin",
            "state": {"status": "shared", "detail": format!("From {admin}")}, "actions": []}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_admin_linked_nothing_is_the_admins() {
        assert!(!admin_serves("pass"));
        assert!(admin_providers().is_empty());
        assert!(!admin_vault("pass", "v-team"));
        assert!(given_node("Admin").is_none());
        let stop = AtomicBool::new(false);
        let error = admin_call("pass", STATUS, json!({}), None, &stop)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("secrets_unavailable"), "{error}");
        let error = admin_call("pass", REVEAL, json!({}), None, &stop)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("secrets_unavailable"), "{error}");
        assert!(admin_call("pass", "erase", json!({}), None, &stop).is_err());
    }
}
