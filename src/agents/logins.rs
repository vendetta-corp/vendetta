//! Where an agent takes each provider's login it runs on (#370): its
//! harness's own, or the coordinator's through its proxy. A harness declares
//! the providers it uses; `[harnesses.ID] logins` sets its agents' default,
//! one left out following the host's Claude login; a create may name
//! another, kept with its launch so a resume takes the same. A sandbox's
//! agents take what its Sharing grants.
use crate::claude_proxy::Login;
use anyhow::{Result, bail, ensure};
use std::cell::RefCell;
use std::collections::BTreeMap;
use vendetta_protocol::LoginProvider;
use vendetta_protocol::rpc::ui::{AgentLogin, LaunchLogin, LoginSource};

pub(crate) type Logins = BTreeMap<LoginProvider, Login>;

/// The variable an agent's launch carries its logins in, which its details
/// read back from the running process.
pub(crate) const MARKER: &str = "VENDETTA_LOGINS";

/// `[harnesses.ID] logins` as written: each a provider, then `own` or
/// `coordinator`.
pub(crate) fn parse(written: &BTreeMap<String, String>) -> Result<Logins> {
    written
        .iter()
        .map(|(provider, source)| {
            let Some(provider) = LoginProvider::parse(provider) else {
                bail!("{provider:?} is no login: claude, codex, or google");
            };
            Ok((provider, source_named(source)?))
        })
        .collect()
}

fn source_named(text: &str) -> Result<Login> {
    match text {
        "own" => Ok(Login::Own),
        "coordinator" => Ok(Login::Coordinator),
        _ => bail!("a login is own or coordinator, not {text:?}"),
    }
}

/// A harness `harness`, using `uses`, names only logins it runs on.
pub(crate) fn check_uses(harness: &str, uses: &[LoginProvider], logins: &Logins) -> Result<()> {
    for provider in logins.keys() {
        ensure!(
            uses.contains(provider),
            "{harness} runs on no {} login{}",
            provider.name(),
            used(uses)
        );
    }
    Ok(())
}

fn used(uses: &[LoginProvider]) -> String {
    if uses.is_empty() {
        return String::new();
    }
    let names: Vec<_> = uses.iter().map(|provider| provider.name()).collect();
    format!("; it uses {}", names.join(", "))
}

/// The providers harness `provider` runs on.
pub(crate) fn uses(provider: &str) -> Vec<LoginProvider> {
    crate::agents::harness::registry::get(provider)
        .map(|harness| harness.declaration.logins.clone())
        .unwrap_or_default()
}

/// Where a sandbox's agents take each login: Claude's as its proxy says,
/// the rest their own.
fn in_sandbox(provider: LoginProvider) -> Login {
    match provider {
        LoginProvider::Claude
            if std::env::var("VENDETTA_CLAUDE_PROXY").unwrap_or_default() != "own" =>
        {
            Login::Coordinator
        }
        _ => Login::Own,
    }
}

/// Where `provider`'s agents take their logins unless a create names others.
pub(crate) fn defaults(provider: &str) -> Logins {
    let inside = crate::people::sandboxes::inside::inside();
    let configured = crate::agents::harnesses::configured_logins(provider);
    let host = (!inside).then(crate::worker::proxies::host_login);
    uses(provider)
        .into_iter()
        .map(|login| {
            let source = match host {
                None => in_sandbox(login),
                Some(host) => configured.get(&login).copied().unwrap_or(host),
            };
            (login, source)
        })
        .collect()
}

/// Whether a create may name where a login comes from: on the host, while
/// the coordinator serves its proxy.
fn choosable() -> bool {
    !crate::people::sandboxes::inside::inside()
        && crate::claude_proxy::available(Login::Coordinator)
}

/// `provider`'s agents' logins in `launch_choices`.
pub(crate) fn offered(provider: &str) -> Vec<LaunchLogin> {
    let choose = choosable();
    defaults(provider)
        .into_iter()
        .map(|(provider, source)| LaunchLogin {
            provider,
            default: source.into(),
            choose,
        })
        .collect()
}

/// The logins a create of `provider` names, over its defaults.
pub(crate) fn resolve(provider: &str, requested: &[AgentLogin]) -> Result<Logins> {
    let mut logins = defaults(provider);
    let uses = uses(provider);
    for asked in requested {
        let source = from_wire(asked.source);
        ensure!(
            uses.contains(&asked.provider),
            "{provider} runs on no {} login{}",
            asked.provider.name(),
            used(&uses)
        );
        if logins.get(&asked.provider) == Some(&source) {
            continue;
        }
        ensure!(
            !crate::people::sandboxes::inside::inside(),
            "login_sandbox: a sandbox's agents take the logins its Sharing grants"
        );
        ensure!(
            source == Login::Own || crate::claude_proxy::available(Login::Coordinator),
            "login_unavailable: the coordinator does not serve its {} login now",
            asked.provider.name()
        );
        logins.insert(asked.provider, source);
    }
    Ok(logins)
}

/// `provider`'s defaults with what a launch kept, as a resume takes them
/// again: unchecked, so a coordinator that cannot serve one now refuses
/// its requests saying why.
pub(crate) fn overlay(provider: &str, saved: &[AgentLogin]) -> Logins {
    let mut logins = defaults(provider);
    if crate::people::sandboxes::inside::inside() {
        return logins;
    }
    for kept in saved {
        if let Some(source) = logins.get_mut(&kept.provider) {
            *source = from_wire(kept.source);
        }
    }
    logins
}

pub(crate) fn from_wire(source: LoginSource) -> Login {
    match source {
        LoginSource::Own => Login::Own,
        LoginSource::Coordinator => Login::Coordinator,
    }
}

pub(crate) fn wire(logins: &Logins) -> Vec<AgentLogin> {
    logins
        .iter()
        .map(|(provider, source)| AgentLogin {
            provider: *provider,
            source: (*source).into(),
        })
        .collect()
}

thread_local! {
    static CHOSEN: RefCell<Option<Logins>> = const { RefCell::new(None) };
}

/// Runs `launch` with `logins` as the logins the agent it starts takes.
pub(crate) fn with<T>(logins: Logins, launch: impl FnOnce() -> T) -> T {
    struct Reset(Option<Logins>);
    impl Drop for Reset {
        fn drop(&mut self) {
            CHOSEN.with(|chosen| *chosen.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(CHOSEN.with(|chosen| chosen.borrow_mut().replace(logins)));
    launch()
}

/// What a launch of `provider` takes: what [`with`] names, else its defaults.
pub(crate) fn current(provider: &str) -> Logins {
    CHOSEN
        .with(|chosen| chosen.borrow().clone())
        .unwrap_or_else(|| defaults(provider))
}

/// The [`MARKER`] assignment for `logins`; none where all are its own, as a
/// launch without Vendetta's logins runs (see [`of_process`]).
pub(crate) fn marker(logins: &Logins) -> Option<String> {
    logins
        .values()
        .any(|source| *source == Login::Coordinator)
        .then(|| {
            let parts: Vec<_> = logins
                .iter()
                .map(|(provider, source)| format!("{}={}", provider.name(), source_name(*source)))
                .collect();
            format!("{MARKER}={}", parts.join(","))
        })
}

fn source_name(source: Login) -> &'static str {
    match source {
        Login::Own => "own",
        Login::Coordinator => "coordinator",
    }
}

/// The logins [`marker`] wrote, read back.
pub(crate) fn read_marker(value: &str) -> Logins {
    value
        .split(',')
        .filter_map(|part| {
            let (provider, source) = part.split_once('=')?;
            Some((LoginProvider::parse(provider)?, source_named(source).ok()?))
        })
        .collect()
}

/// The logins process `pid` of harness `provider` was started with, from its
/// environment: with no marker, its own.
pub(crate) fn of_process(provider: &str, pid: u32) -> Logins {
    let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
        return Logins::new();
    };
    let prefix = format!("{MARKER}=");
    environ
        .split(|byte| *byte == 0)
        .find_map(|entry| std::str::from_utf8(entry).ok()?.strip_prefix(&prefix))
        .map(read_marker)
        .unwrap_or_else(|| {
            uses(provider)
                .into_iter()
                .map(|login| (login, Login::Own))
                .collect()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_names_known_logins_and_sources() {
        let written = BTreeMap::from([
            ("claude".to_owned(), "coordinator".to_owned()),
            ("codex".to_owned(), "own".to_owned()),
        ]);
        let logins = parse(&written).unwrap();
        assert_eq!(logins[&LoginProvider::Claude], Login::Coordinator);
        assert_eq!(logins[&LoginProvider::Codex], Login::Own);
        let bad = BTreeMap::from([("openai".to_owned(), "own".to_owned())]);
        assert!(parse(&bad).is_err());
        let bad = BTreeMap::from([("codex".to_owned(), "theirs".to_owned())]);
        assert!(parse(&bad).is_err());
        let uses = [LoginProvider::Claude];
        assert!(check_uses("claude", &uses, &logins).is_err());
        let only = Logins::from([(LoginProvider::Claude, Login::Own)]);
        assert!(check_uses("claude", &uses, &only).is_ok());
    }

    #[test]
    fn the_marker_reads_back() {
        let logins = Logins::from([
            (LoginProvider::Claude, Login::Coordinator),
            (LoginProvider::Codex, Login::Own),
        ]);
        let written = marker(&logins).unwrap();
        assert_eq!(written, "VENDETTA_LOGINS=claude=coordinator,codex=own");
        assert_eq!(
            read_marker(written.strip_prefix("VENDETTA_LOGINS=").unwrap()),
            logins
        );
        assert_eq!(marker(&Logins::new()), None);
        let own = Logins::from([(LoginProvider::Codex, Login::Own)]);
        assert_eq!(marker(&own), None);
    }

    #[test]
    fn a_launch_takes_the_logins_it_runs_with() {
        let chosen = Logins::from([(LoginProvider::Codex, Login::Coordinator)]);
        let inside = with(chosen.clone(), || current("no-such-harness"));
        assert_eq!(inside, chosen);
        assert_eq!(current("no-such-harness"), Logins::new());
    }
}
