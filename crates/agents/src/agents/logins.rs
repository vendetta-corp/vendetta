//! Where an agent takes each provider's login it runs on (#370): its
//! harness's own, or the coordinator's through its proxy. A harness declares
//! the providers it uses; `[harnesses.ID] logins` sets its agents' default,
//! one left out following the host's source, from which a login the
//! coordinator says it has none of falls back to this worker's own (#736);
//! a create may name
//! another, kept with its launch so a resume takes the same. A sandbox's
//! agents take what its Sharing grants.
use anyhow::{Result, ensure};
use std::cell::RefCell;
use vendetta_base::logins::{Login, Logins};
use vendetta_base::logins::{source_named, used};
use vendetta_protocol::LoginProvider;
use vendetta_protocol::rpc::ui::{AgentLogin, LaunchLogin, LoginSource};

/// The variable an agent's launch carries its logins in, which its details
/// read back from the running process.
pub const MARKER: &str = "VENDETTA_LOGINS";

/// The providers harness `provider` runs on.
pub fn uses(provider: &str) -> Vec<LoginProvider> {
    vendetta_base::harnesses::get(provider)
        .map(|harness| harness.declaration.logins.clone())
        .unwrap_or_default()
}

/// Where a sandbox's agents take each login: Claude's as its proxy says,
/// Codex's and Google's the admin's while its project is granted them.
fn in_sandbox(provider: LoginProvider) -> Login {
    let granted = match provider {
        LoginProvider::Claude => {
            vendetta_instance::var("VENDETTA_CLAUDE_PROXY").unwrap_or_default() != "own"
        }
        _ => vendetta_base::proxies::sandbox_granted(provider),
    };
    if granted {
        Login::Coordinator
    } else {
        Login::Own
    }
}

/// Where `provider`'s agents take their logins unless a create names others.
pub fn defaults(provider: &str) -> Logins {
    let inside = vendetta_base::settings::sandboxes::inside();
    let configured = crate::agents::harnesses::configured_logins(provider);
    uses(provider)
        .into_iter()
        .map(|login| {
            let source = match configured.get(&login) {
                // The harness's own login is never routed.
                _ if login == LoginProvider::Native => Login::Own,
                _ if inside => in_sandbox(login),
                Some(source) => *source,
                None => crate::agents::above::above().host_login(login),
            };
            (login, source)
        })
        .collect()
}

/// Whether the coordinator has `login` for this worker, as it last said,
/// its link up or down: it runs its proxy for it, and named no such lack.
fn coordinator_has(login: LoginProvider) -> bool {
    vendetta_base::proxies::claude()
        && crate::agents::above::above().coordinator_has(login) != Some(false)
}

/// Whether a create on the host may take `login` from the coordinator:
/// while its proxy serves, unless it said it has none.
fn coordinator_gives(login: LoginProvider) -> bool {
    crate::agents::above::above().coordinator_serves() && coordinator_has(login)
}

/// The logins one start takes: each provider its harness uses, by source,
/// and `login`, the one it starts on (its pick); the rest are routed as
/// configured, so a harness that switches providers live keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    pub logins: Logins,
    pub login: Option<LoginProvider>,
}

impl Taken {
    /// The pick with its source.
    pub fn pick(&self) -> Option<AgentLogin> {
        let provider = self.login?;
        Some(AgentLogin {
            provider,
            source: (*self.logins.get(&provider)?).into(),
        })
    }
}

/// The login `provider`'s agents start on when a create names none:
/// `[harnesses.ID] login`, else the first its harness runs on.
fn default_provider(provider: &str) -> Option<LoginProvider> {
    let uses = uses(provider);
    crate::agents::harnesses::configured_login(provider)
        .filter(|login| uses.contains(login))
        .or_else(|| uses.first().copied())
}

/// What a start of `provider` naming no login takes, placement aside.
pub fn default_taken(provider: &str) -> Taken {
    Taken {
        logins: defaults(provider),
        login: default_provider(provider),
    }
}

/// The sources a start of `provider` may take for `login` here: native's
/// and a sandbox's only their default; else its own, and the
/// coordinator's while it serves one, or where it is named and the
/// coordinator has none: never swapped, it is said [`missing`].
pub fn sources(provider: &str, login: LoginProvider) -> Vec<Login> {
    sources_while(provider, login, coordinator_gives)
}

/// [`sources`], the coordinator's link up or down: what holds from one link
/// to the next, as the worker says of its Master.
pub fn lasting_sources(provider: &str, login: LoginProvider) -> Vec<Login> {
    sources_while(provider, login, coordinator_has)
}

fn sources_while(
    provider: &str,
    login: LoginProvider,
    coordinator: impl Fn(LoginProvider) -> bool,
) -> Vec<Login> {
    let default = defaults(provider)
        .get(&login)
        .copied()
        .unwrap_or(Login::Own);
    if login == LoginProvider::Native || vendetta_base::settings::sandboxes::inside() {
        return vec![default];
    }
    let mut sources = vec![Login::Own];
    let named = default == Login::Coordinator && !coordinator_has(login);
    if coordinator(login) || named {
        sources.push(Login::Coordinator);
    }
    sources
}

/// How the Login row names a login: "Claude · This worker", "omp's own login".
pub fn label(provider: &str, login: LoginProvider, source: Login) -> String {
    if login == LoginProvider::Native {
        let name = vendetta_base::harnesses::get(provider)
            .map(|harness| harness.declaration.name.clone())
            .unwrap_or_else(|| provider.to_owned());
        return format!("{name}'s own login");
    }
    let from = match source {
        Login::Own if vendetta_base::settings::sandboxes::inside() => "This sandbox",
        Login::Own => "This worker",
        Login::Coordinator => "Coordinator",
    };
    format!("{} · {from}", login.label())
}

/// Whether a start of `provider` on `login` from `source` has none to run on:
/// the coordinator's where it said so; this worker's own where the
/// coordinator said it has none either, and nothing while the harness
/// cannot tell.
fn missing(provider: &str, login: LoginProvider, source: Login) -> bool {
    if login == LoginProvider::Native || vendetta_base::settings::sandboxes::inside() {
        return false;
    }
    crate::agents::above::above().coordinator_has(login) == Some(false)
        && (source == Login::Coordinator || crate::agents::harnesses::signed_out(provider, login))
}

/// Whether `source` is a coordinator that serves this worker no login: it
/// runs no proxy for it, or there is none.
fn unserved(source: Login) -> bool {
    source == Login::Coordinator
        && !vendetta_base::settings::sandboxes::inside()
        && !vendetta_base::proxies::claude()
}

/// `provider`'s logins in `launch_options`: every one a start may pick here,
/// and the one a start naming none takes.
pub fn offered(provider: &str) -> (Vec<LaunchLogin>, Option<AgentLogin>) {
    let logins = uses(provider)
        .into_iter()
        .flat_map(|login| {
            sources(provider, login)
                .into_iter()
                .map(move |source| LaunchLogin {
                    provider: login,
                    source: source.into(),
                    label: label(provider, login, source),
                    missing: missing(provider, login, source),
                    unserved: unserved(source),
                })
        })
        .collect();
    (logins, default_taken(provider).pick())
}

/// The logins a create of `provider` naming `requested` takes, over its
/// defaults: the pick's own provider from the source it names.
pub fn resolve(
    provider: &str,
    requested: Option<vendetta_protocol::rpc::launch::LoginPick>,
) -> Result<Taken> {
    let mut taken = default_taken(provider);
    let Some(asked) = requested else {
        return Ok(taken);
    };
    let uses = uses(provider);
    ensure!(
        uses.contains(&asked.provider),
        "{provider} runs on no {} login{}",
        asked.provider.name(),
        used(&uses)
    );
    taken.login = Some(asked.provider);
    let Some(source) = asked.source.map(from_wire) else {
        return Ok(taken);
    };
    if taken.logins.get(&asked.provider) == Some(&source) {
        return Ok(taken);
    }
    ensure!(
        asked.provider != LoginProvider::Native,
        "{provider}'s own login is always its own"
    );
    ensure!(
        !vendetta_base::settings::sandboxes::inside(),
        "{}: a sandbox's agents take the logins its Sharing grants",
        vendetta_protocol::rpc::projects::refusals::LOGIN_SANDBOX
    );
    ensure!(
        source == Login::Own || coordinator_gives(asked.provider),
        "{}: the coordinator {}",
        vendetta_protocol::rpc::projects::refusals::LOGIN_UNAVAILABLE,
        match crate::agents::above::above().coordinator_has(asked.provider) {
            Some(false) => format!("has no {} login", asked.provider.label()),
            _ => format!("does not serve its {} login now", asked.provider.label()),
        }
    );
    taken.logins.insert(asked.provider, source);
    Ok(taken)
}

/// `provider`'s defaults with what a launch kept, as a resume takes them
/// again: unchecked, so a coordinator that cannot serve one now refuses
/// its requests saying why.
pub fn overlay(provider: &str, saved: &[AgentLogin], login: Option<AgentLogin>) -> Taken {
    let mut taken = default_taken(provider);
    if vendetta_base::settings::sandboxes::inside() {
        return taken;
    }
    for kept in saved.iter().chain(login.as_ref()) {
        if let Some(source) = taken.logins.get_mut(&kept.provider) {
            *source = from_wire(kept.source);
        }
    }
    if let Some(login) = login.filter(|login| taken.logins.contains_key(&login.provider)) {
        taken.login = Some(login.provider);
    }
    taken
}

pub fn from_wire(source: LoginSource) -> Login {
    match source {
        LoginSource::Own => Login::Own,
        LoginSource::Coordinator => Login::Coordinator,
    }
}

pub fn wire(logins: &Logins) -> Vec<AgentLogin> {
    logins
        .iter()
        .map(|(provider, source)| AgentLogin {
            provider: *provider,
            source: (*source).into(),
        })
        .collect()
}

thread_local! {
    static CHOSEN: RefCell<Option<Taken>> = const { RefCell::new(None) };
}

/// Runs `launch` with `taken` as the logins the agent it starts takes.
pub fn with<T>(taken: Taken, launch: impl FnOnce() -> T) -> T {
    struct Reset(Option<Taken>);
    impl Drop for Reset {
        fn drop(&mut self) {
            CHOSEN.with(|chosen| *chosen.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(CHOSEN.with(|chosen| chosen.borrow_mut().replace(taken)));
    launch()
}

/// What a launch of `provider` takes: what [`with`] names, else its defaults.
pub fn current(provider: &str) -> Taken {
    CHOSEN
        .with(|chosen| chosen.borrow().clone())
        .unwrap_or_else(|| default_taken(provider))
}

/// The variable a launch carries its pick in, beside [`MARKER`].
pub const PICK: &str = "VENDETTA_LOGIN";

/// The [`PICK`] assignment for `taken`: `VENDETTA_LOGIN=claude=coordinator`.
pub fn pick_marker(taken: &Taken) -> Option<String> {
    let pick = taken.pick()?;
    Some(format!(
        "{PICK}={}={}",
        pick.provider.name(),
        source_name(from_wire(pick.source))
    ))
}

/// The [`MARKER`] assignment for `logins`, its own ones too, so a launch
/// never keeps a marker its terminal or worker already carries; none for a
/// harness that uses no login (see [`of_process`]).
pub fn marker(logins: &Logins) -> Option<String> {
    (!logins.is_empty()).then(|| {
        let parts: Vec<_> = logins
            .iter()
            .map(|(provider, source)| format!("{}={}", provider.name(), source_name(*source)))
            .collect();
        format!("{MARKER}={}", parts.join(","))
    })
}

/// The marker assignments for a start that reaches no proxy, as the Master
/// starts: each login `harness` uses from its own source, its default the
/// pick; both empty where it names none, so a marker the terminal or worker
/// carries is never read as its.
pub fn own_markers(harness: Option<&str>) -> Vec<String> {
    let mut taken = harness.map(default_taken).unwrap_or_default();
    // In a sandbox the image's proxy serves what sharing grants, its defaults.
    if !vendetta_base::settings::sandboxes::inside() {
        for source in taken.logins.values_mut() {
            *source = Login::Own;
        }
    }
    own_or_cleared(&taken)
}

fn own_or_cleared(taken: &Taken) -> Vec<String> {
    match (marker(&taken.logins), pick_marker(taken)) {
        (Some(logins), Some(pick)) => vec![logins, pick],
        (Some(logins), None) => vec![logins, format!("{PICK}=")],
        _ => vec![format!("{MARKER}="), format!("{PICK}=")],
    }
}

fn source_name(source: Login) -> &'static str {
    match source {
        Login::Own => "own",
        Login::Coordinator => "coordinator",
    }
}

/// The logins [`marker`] wrote, read back.
pub fn read_marker(value: &str) -> Logins {
    value
        .split(',')
        .filter_map(|part| {
            let (provider, source) = part.split_once('=')?;
            Some((LoginProvider::parse(provider)?, source_named(source).ok()?))
        })
        .collect()
}

/// The logins process `pid` of harness `provider` was started with, from its
/// environment: with no marker, its own; with no pick, the first it uses.
pub fn of_process(provider: &str, pid: u32) -> Taken {
    started_with(&uses(provider), pid)
}

/// [`of_process`] for a harness that uses `uses`.
fn started_with(uses: &[LoginProvider], pid: u32) -> Taken {
    vendetta_protocol_rt::process::environment(pid)
        .map(|environ| of_environ(uses, &environ))
        .unwrap_or_default()
}

/// [`of_process`] over a NUL-separated environment, for a harness that uses
/// `uses`: each its own unless the marker names it, none it does not use.
fn of_environ(uses: &[LoginProvider], environ: &[u8]) -> Taken {
    let variable = |name: &str| {
        let prefix = format!("{name}=");
        environ.split(|byte| *byte == 0).find_map(|entry| {
            std::str::from_utf8(entry)
                .ok()?
                .strip_prefix(&prefix)
                .map(str::to_owned)
        })
    };
    let marked = variable(MARKER)
        .map(|value| read_marker(&value))
        .unwrap_or_default();
    let logins: Logins = uses
        .iter()
        .map(|login| (*login, marked.get(login).copied().unwrap_or(Login::Own)))
        .collect();
    let login = variable(PICK)
        .and_then(|value| read_marker(&value).into_keys().next())
        .or_else(|| uses.first().copied())
        .filter(|login| logins.contains_key(login));
    Taken { logins, login }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vendetta_base::logins::{check_uses, parse};

    #[test]
    fn a_running_processs_logins_are_read_from_its_environment() {
        // Its own is one macOS shows: it hides that of the system's programs.
        let taken = started_with(&[LoginProvider::Claude], std::process::id());
        let names: Vec<_> = taken.logins.keys().collect();
        assert_eq!(names, [&LoginProvider::Claude]);
        assert_eq!(
            started_with(&[LoginProvider::Claude], u32::MAX),
            Taken::default()
        );
    }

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
        assert_eq!(marker(&own).as_deref(), Some("VENDETTA_LOGINS=codex=own"));
    }

    /// `env -- NAME=value… program` over `inherited`: what the program sees.
    fn launched(inherited: &[&str], environment: &[String]) -> Vec<u8> {
        let mut variables: BTreeMap<String, String> = inherited
            .iter()
            .copied()
            .chain(environment.iter().map(String::as_str))
            .filter_map(|entry| entry.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        variables.insert("HOME".into(), "/home/x".into());
        variables
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("\0")
            .into_bytes()
    }

    #[test]
    fn the_masters_start_replaces_an_inherited_marker() {
        let inherited = [
            "VENDETTA_LOGINS=claude=coordinator",
            "VENDETTA_LOGIN=claude=coordinator",
        ];
        let uses = [LoginProvider::Claude, LoginProvider::Codex];
        let own = Taken {
            logins: Logins::from([
                (LoginProvider::Claude, Login::Own),
                (LoginProvider::Codex, Login::Own),
            ]),
            login: Some(LoginProvider::Claude),
        };
        let markers = own_or_cleared(&own);
        assert_eq!(
            markers,
            [
                "VENDETTA_LOGINS=claude=own,codex=own",
                "VENDETTA_LOGIN=claude=own"
            ]
        );
        assert_eq!(of_environ(&uses, &launched(&inherited, &markers)), own);
        // The owner's command, no harness: both cleared, so its own.
        let cleared = own_markers(None);
        assert_eq!(cleared, ["VENDETTA_LOGINS=", "VENDETTA_LOGIN="]);
        let claude = [LoginProvider::Claude];
        assert_eq!(
            of_environ(&claude, &launched(&inherited, &cleared)),
            Taken {
                logins: Logins::from([(LoginProvider::Claude, Login::Own)]),
                login: Some(LoginProvider::Claude),
            }
        );
    }

    #[test]
    fn a_sandboxed_masters_start_names_the_logins_its_proxy_serves() {
        struct Signed;
        impl vendetta_harness::Plugin for Signed {
            fn id(&self) -> &'static str {
                "signed"
            }
            fn declaration(&self) -> vendetta_protocol::Declaration {
                serde_json::from_value(serde_json::json!({
                    "id": "signed", "name": "Signed", "logins": ["claude"],
                    "icon": {"glyph": "S", "fallback": "Signed", "color": "#123456"},
                    "capabilities": [], "detect": {"names": ["signed-agent"]},
                }))
                .unwrap()
            }
        }
        vendetta_base::harnesses::serve_in_process(vec![&Signed]);
        crate::agents::above::stand_in();
        let start = |variables: &[(&str, &str)]| {
            let instance = vendetta_instance::Instance::new("master-logins");
            for (name, value) in variables {
                instance.set_var(name, value);
            }
            let _entered = instance.enter();
            own_markers(Some("signed"))
        };
        let own = ["VENDETTA_LOGINS=claude=own", "VENDETTA_LOGIN=claude=own"];
        let inside = (vendetta_protocol::SANDBOX_ENV, "chats");
        assert_eq!(start(&[]), own);
        assert_eq!(
            start(&[inside]),
            [
                "VENDETTA_LOGINS=claude=coordinator",
                "VENDETTA_LOGIN=claude=coordinator"
            ]
        );
        assert_eq!(start(&[inside, ("VENDETTA_CLAUDE_PROXY", "own")]), own);
    }

    #[test]
    fn a_launch_on_its_own_logins_replaces_an_inherited_marker() {
        // The terminal or worker runs inside an agent on the coordinator's login.
        let inherited = [
            "VENDETTA_LOGINS=claude=coordinator,codex=coordinator",
            "VENDETTA_LOGIN=claude=coordinator",
        ];
        let uses = [LoginProvider::Claude, LoginProvider::Codex];
        let own = Taken {
            logins: Logins::from([
                (LoginProvider::Claude, Login::Own),
                (LoginProvider::Codex, Login::Own),
            ]),
            login: Some(LoginProvider::Codex),
        };
        let environment: Vec<String> = marker(&own.logins)
            .into_iter()
            .chain(pick_marker(&own))
            .collect();
        assert_eq!(of_environ(&uses, &launched(&inherited, &environment)), own);
        // A harness that uses no login takes none of an inherited marker's.
        assert_eq!(
            of_environ(&[], &launched(&inherited, &[])),
            Taken::default()
        );
        // Nor one it does not use.
        let claude = [LoginProvider::Claude];
        assert_eq!(
            of_environ(
                &claude,
                &launched(&["VENDETTA_LOGINS=codex=coordinator"], &[])
            ),
            Taken {
                logins: Logins::from([(LoginProvider::Claude, Login::Own)]),
                login: Some(LoginProvider::Claude),
            }
        );
    }

    #[test]
    fn a_launch_takes_the_logins_it_runs_with() {
        crate::agents::above::stand_in();
        let chosen = Taken {
            logins: Logins::from([(LoginProvider::Codex, Login::Coordinator)]),
            login: Some(LoginProvider::Codex),
        };
        let inside = with(chosen.clone(), || current("no-such-harness"));
        assert_eq!(inside, chosen);
        assert_eq!(current("no-such-harness"), Taken::default());
        assert_eq!(
            pick_marker(&chosen).as_deref(),
            Some("VENDETTA_LOGIN=codex=coordinator")
        );
    }
}
