//! What new agents can run with, as the worker's `launch_options` and
//! `harnesses` say: the provider preselected, each provider's suggested models
//! and efforts, what a manager's agents run with, and whether agents start in a
//! terminal window of their own. The chooser keeps the last it read.
use std::sync::RwLock;
use vendetta_app_wire::LaunchOptions;
use vendetta_protocol::{Harnesses, Provider, rpc::launch::Choice};

#[derive(Clone)]
struct Options {
    default_provider: Provider,
    providers: Vec<(Provider, Vec<String>, &'static [&'static str], Choice)>,
    terminal: bool,
    host: String,
}

static OPTIONS: RwLock<Option<Options>> = RwLock::new(None);

/// Reads the worker's options.
pub(crate) fn read(server: &crate::server::Server) -> anyhow::Result<()> {
    let value = server.call("launch_options", serde_json::json!({}))?;
    let terminal = value["terminal"] == true;
    let host = value["host"]
        .as_str()
        .unwrap_or(vendetta_host::TMUX)
        .to_owned();
    let launch: LaunchOptions = serde_json::from_value(value)?;
    let harnesses = server
        .request(&vendetta_protocol::rpc::harnesses::ListHarnesses {})?
        .harnesses;
    set(&launch, &harnesses, terminal, host);
    Ok(())
}

fn set(launch: &LaunchOptions, harnesses: &Harnesses, terminal: bool, host: String) {
    let mut options = OPTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let known = options.take();
    let providers = launch
        .providers
        .iter()
        .filter_map(|listed| {
            let provider = Provider::parse(&listed.provider)?;
            let declared = harnesses
                .get(&listed.provider)
                .map_or(&[][..], |harness| &harness.efforts[..]);
            // Efforts are the worker's fixed lists: keep the ones already
            // held while they are the same, so nothing is leaked again.
            let efforts = known
                .as_ref()
                .and_then(|known| {
                    known
                        .providers
                        .iter()
                        .find(|(held, ..)| *held == provider)
                        .map(|(_, _, efforts, _)| *efforts)
                })
                .filter(|held| held.iter().copied().eq(declared.iter().map(String::as_str)))
                .unwrap_or_else(|| {
                    Box::leak(
                        declared
                            .iter()
                            .map(|effort| &*Box::leak(effort.clone().into_boxed_str()))
                            .collect::<Vec<&'static str>>()
                            .into_boxed_slice(),
                    )
                });
            let team = Choice {
                model: listed.team.model.clone(),
                effort: listed.team.effort.clone(),
            };
            Some((provider, listed.models.clone(), efforts, team))
        })
        .collect();
    *options = Some(Options {
        default_provider: Provider::parse(&launch.default_provider).unwrap_or(Provider::Claude),
        providers,
        terminal,
        host,
    });
}

fn with<R>(read: impl FnOnce(&Options) -> R) -> R {
    #[cfg(test)]
    if OPTIONS.read().is_ok_and(|options| options.is_none()) {
        tests::defaults();
    }
    let options = OPTIONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match options.as_ref() {
        Some(options) => read(options),
        None => read(&Options {
            default_provider: Provider::Claude,
            providers: Vec::new(),
            terminal: false,
            host: vendetta_host::TMUX.to_owned(),
        }),
    }
}

/// The provider a new agent starts with: `[harnesses] default`.
pub(crate) fn default_provider() -> Provider {
    with(|options| options.default_provider)
}

/// The efforts a provider's launch takes, lowest first; none for OpenCode.
pub(crate) fn efforts(provider: Provider) -> &'static [&'static str] {
    with(|options| {
        options
            .providers
            .iter()
            .find(|(listed, ..)| *listed == provider)
            .map_or(&[][..], |(_, _, efforts, _)| *efforts)
    })
}

/// The models suggested for a provider's new agents.
pub(crate) fn models(provider: Provider) -> Vec<String> {
    with(|options| {
        options
            .providers
            .iter()
            .find(|(listed, ..)| *listed == provider)
            .map(|(_, models, ..)| models.clone())
            .unwrap_or_default()
    })
}

/// What a manager's agents of `provider` run with when its team chose nothing.
pub(crate) fn team(provider: Provider) -> Choice {
    with(|options| {
        options
            .providers
            .iter()
            .find(|(listed, ..)| *listed == provider)
            .map(|(.., team)| team.clone())
            .unwrap_or_default()
    })
}

/// The kind of host a launch with no place to follow goes to (`[launch] host`).
pub(crate) fn host() -> String {
    with(|options| options.host.clone())
}

/// Whether agents start in a terminal window of their own outside tmux
/// (`[launch] terminal`).
pub(crate) fn terminal() -> bool {
    with(|options| options.terminal)
}

#[cfg(test)]
pub(crate) mod tests {
    use vendetta_app_wire::{LaunchChoice, LaunchOptions, LaunchProvider};
    use vendetta_protocol::{Capability, HarnessInfo, Harnesses, IconRef, ProviderId};

    /// The worker's options under its default config, for unit tests.
    pub(crate) fn defaults() {
        let listed = [
            (
                "codex",
                &["minimal", "low", "medium", "high", "xhigh"][..],
                &[][..],
            ),
            (
                "omp",
                &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
                &[],
            ),
            (
                "claude",
                &["low", "medium", "high", "xhigh", "max"],
                &["opus", "sonnet", "haiku"],
            ),
            ("opencode", &[], &[]),
        ];
        let owned = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        let providers = listed
            .iter()
            .map(|(name, _, models)| LaunchProvider {
                provider: (*name).into(),
                models: owned(models),
                team: LaunchChoice {
                    model: None,
                    effort: None,
                },
            })
            .collect();
        let harnesses = Harnesses::new(
            listed
                .iter()
                .map(|(name, efforts, _)| HarnessInfo {
                    id: ProviderId::new(name).unwrap(),
                    name: (*name).into(),
                    icon: IconRef::default(),
                    capabilities: vec![Capability::Launch],
                    efforts: owned(efforts),
                    launchable: true,
                    running: true,
                    reset_refusal: None,
                })
                .collect(),
        );
        super::set(
            &LaunchOptions {
                default_provider: "claude".into(),
                ephemeral_after_ms: 0,
                providers,
            },
            &harnesses,
            false,
            vendetta_host::TMUX.to_owned(),
        );
    }
}
