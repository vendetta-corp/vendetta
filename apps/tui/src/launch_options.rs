//! What new agents can run with, as the worker's `launch_options` says: the
//! provider preselected, each provider's suggested models, what a manager's
//! agents run with, and whether agents start in a terminal window of their own.
//! Efforts are the harness's (`crate::harnesses`); each harness's logins and what
//! placement denies on each place, too. The chooser keeps the last it read.
use std::sync::RwLock;
use vendetta_app_wire::{LaunchModel, LaunchOptions, LoginProvider};
use vendetta_kit::logins::KitLoginEntry;
use vendetta_kit::new_agent::{KitNewAgent, NewAgentAsk};
use vendetta_protocol::HarnessInfo;
use vendetta_protocol::rpc::launch::Choice;

#[derive(Clone)]
struct Options {
    default_provider: String,
    providers: Vec<(String, Vec<LaunchModel>, Choice)>,
    /// The options as read, for the kit's form.
    launch: Option<LaunchOptions>,
    /// Per project, by provider, the team model and effort its workflows set
    /// where they differ from each provider's.
    project_teams: std::collections::HashMap<String, std::collections::HashMap<String, Choice>>,
    window: bool,
    terminal: String,
}

static OPTIONS: RwLock<Option<Options>> = RwLock::new(None);
/// Counts the reads that changed the options, so a dialog can tell they changed.
static READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Which read of the options is current.
pub(crate) fn generation() -> u64 {
    READS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Reads the worker's options.
pub(crate) fn read(server: &crate::server::Server) -> anyhow::Result<()> {
    let value = server.call("launch_options", serde_json::json!({}))?;
    let window = value["window"] == true;
    let terminal = value["terminal"]
        .as_str()
        .unwrap_or(vendetta_terminal::TMUX)
        .to_owned();
    let launch: LaunchOptions = serde_json::from_value(value)?;
    set(&launch, window, terminal);
    Ok(())
}

fn set(launch: &LaunchOptions, window: bool, terminal: String) {
    let mut stored = OPTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stored.as_ref().is_some_and(|options| {
        options.launch.as_ref() == Some(launch)
            && options.window == window
            && options.terminal == terminal
    }) {
        return;
    }
    let providers = launch
        .providers
        .iter()
        .map(|listed| {
            let team = Choice {
                model: listed.team.model.clone(),
                effort: listed.team.effort.clone(),
            };
            (listed.provider.clone(), listed.models.clone(), team)
        })
        .collect();
    *stored = Some(Options {
        default_provider: launch.default_provider.clone(),
        providers,
        launch: Some(launch.clone()),
        project_teams: launch
            .project_teams
            .iter()
            .map(|(project, providers)| {
                let providers = providers
                    .iter()
                    .map(|(provider, choice)| {
                        let choice = Choice {
                            model: choice.model.clone(),
                            effort: choice.effort.clone(),
                        };
                        (provider.clone(), choice)
                    })
                    .collect();
                (project.clone(), providers)
            })
            .collect(),
        window,
        terminal,
    });
    READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
            default_provider: String::new(),
            providers: Vec::new(),
            launch: None,
            project_teams: Default::default(),
            window: false,
            terminal: vendetta_terminal::TMUX.to_owned(),
        }),
    }
}

/// The provider a new agent starts with: `[harnesses] default`, else the
/// first the worker can launch; empty while the worker has said neither.
pub(crate) fn default_provider() -> String {
    let configured = with(|options| options.default_provider.clone());
    let launchable = crate::harnesses::launchable();
    if launchable.contains(&configured) {
        configured
    } else {
        launchable.into_iter().next().unwrap_or(configured)
    }
}

/// The models suggested for a provider's new agents, by id and name.
pub(crate) fn models(provider: &str) -> Vec<LaunchModel> {
    with(|options| {
        options
            .providers
            .iter()
            .find(|(listed, ..)| listed == provider)
            .map(|(_, models, _)| models.clone())
            .unwrap_or_default()
    })
}

/// How `provider`'s picker names model `id`, when it suggests that one.
pub(crate) fn model_name(provider: &str, id: &str) -> Option<String> {
    models(provider)
        .into_iter()
        .find(|model| model.id == id)
        .map(|model| model.name)
}

/// What a manager's agents of `provider` in `project` run with when its
/// team chose nothing: that project's workflows' team settings.
pub(crate) fn team(provider: &str, project: &str) -> Choice {
    with(|options| {
        if let Some(choice) = options
            .project_teams
            .get(project)
            .and_then(|providers| providers.get(provider))
        {
            return choice.clone();
        }
        options
            .providers
            .iter()
            .find(|(listed, ..)| listed == provider)
            .map(|(.., team)| team.clone())
            .unwrap_or_default()
    })
}

/// The terminal a launch with no place to follow goes to (`[launch] terminal`).
pub(crate) fn terminal() -> String {
    with(|options| options.terminal.clone())
}

/// Whether `provider` can run headless on `worker` (or `"host"` when `None`),
/// per the worker's `launch_options.headless`.
pub(crate) fn can_headless(worker: Option<&str>, own: Option<&str>, provider: &str) -> bool {
    with(|options| {
        options
            .launch
            .as_ref()
            .is_some_and(|launch| can_headless_in(launch, worker, own, provider))
    })
}

fn can_headless_in(
    launch: &LaunchOptions,
    worker: Option<&str>,
    own: Option<&str>,
    provider: &str,
) -> bool {
    if provider.is_empty() {
        return false;
    }
    let place = worker
        .filter(|w| !w.is_empty())
        .unwrap_or(vendetta_protocol::rpc::projects::HOST);
    let map = launch.headless.get(place).or_else(|| {
        if own == Some(place) {
            launch.headless.get(vendetta_protocol::rpc::projects::HOST)
        } else if place == vendetta_protocol::rpc::projects::HOST {
            own.and_then(|own| launch.headless.get(own))
        } else {
            None
        }
    });
    map.is_some_and(|providers| providers.contains_key(provider))
}

/// Whether agents start in a terminal window of their own outside tmux
/// (`[launch] window`).
pub(crate) fn window() -> bool {
    with(|options| options.window)
}

/// One login a new agent can run on: a login provider and where it comes
/// from. `create` takes the pick as `login`.
pub(crate) type Pick = vendetta_app_wire::AgentLogin;

/// The new agent's form for `ask`, as the kit decides it for every client.
pub(crate) fn form(ask: &NewAgentAsk) -> KitNewAgent {
    let harnesses: Vec<_> =
        crate::harnesses::with(|listed| listed.iter().map(HarnessInfo::wire).collect());
    with(|options| vendetta_kit::new_agent::new_agent(ask, options.launch.as_ref(), &harnesses))
}

/// The logins a running agent can go on with, as the kit decides them.
pub(crate) fn running_logins(agent: &vendetta_kit::logins::Running) -> Vec<KitLoginEntry> {
    with(|options| {
        options
            .launch
            .as_ref()
            .map(|launch| vendetta_kit::logins::running(launch, agent))
            .unwrap_or_default()
    })
}

/// The login an entry of the Login row picks.
pub(crate) fn pick(entry: &KitLoginEntry) -> Option<Pick> {
    Some(Pick {
        provider: LoginProvider::parse(&entry.provider)?,
        source: serde_json::from_value(entry.source.as_str().into()).ok()?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use vendetta_app_wire::LaunchOptions;

    /// The worker's options under its default config, as JSON.
    fn default_wire() -> serde_json::Value {
        let model = |id: &str, name: &str| serde_json::json!({"id": id, "name": name});
        let provider = |name: &str, models: Vec<serde_json::Value>| serde_json::json!({"provider": name, "models": models, "team": {}});
        serde_json::json!({
            "default_provider": "claude",
            "ephemeral_after_ms": 0,
            "providers": [
                provider("codex", vec![]),
                provider("omp", vec![]),
                provider("claude", vec![
                    model("opus", "Opus (latest)"),
                    model("sonnet", "Sonnet (latest)"),
                    model("haiku", "Haiku (latest)"),
                ]),
                provider("opencode", vec![]),
            ],
        })
    }

    fn set(wire: serde_json::Value) {
        let launch: LaunchOptions = serde_json::from_value(wire).unwrap();
        super::set(&launch, false, vendetta_terminal::TMUX.to_owned());
    }

    /// The worker's options under its default config, for unit tests.
    pub(crate) fn defaults() {
        set(default_wire());
    }

    /// The default options with `wire`'s providers' fields (logins,
    /// `default_login`, models) and `placement`, as `launch_options` gives them.
    pub(crate) fn placed(wire: serde_json::Value) {
        let mut options = default_wire();
        for listed in wire["providers"].as_array().into_iter().flatten() {
            let provider = options["providers"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|known| known["provider"] == listed["provider"])
                .unwrap();
            for (key, value) in listed.as_object().unwrap() {
                provider[key] = value.clone();
            }
        }
        if let Some(placement) = wire.get("placement") {
            options["placement"] = placement.clone();
        }
        if let Some(headless) = wire.get("headless") {
            options["headless"] = headless.clone();
        }
        set(options);
    }

    /// Reading the same options again is no change, so a dialog keeps a
    /// denied pick the user stepped onto; different options are one.
    #[test]
    fn only_a_changed_read_is_a_new_generation() {
        defaults();
        let first = super::generation();
        defaults();
        assert_eq!(super::generation(), first);
        let mut wire = default_wire();
        wire["default_provider"] = "codex".into();
        set(wire);
        assert_eq!(super::generation(), first + 1);
    }

    #[test]
    fn can_headless_gates_by_computer_and_harness() {
        let mut wire = default_wire();
        wire["headless"] = serde_json::json!({
            "host": {"claude": false},
            "mac": {"claude": true}
        });
        let launch: LaunchOptions = serde_json::from_value(wire).unwrap();
        assert!(super::can_headless_in(&launch, None, None, "claude"));
        assert!(!super::can_headless_in(&launch, None, None, "codex"));
        assert!(super::can_headless_in(&launch, Some("mac"), None, "claude"));
        assert!(!super::can_headless_in(&launch, Some("mac"), None, "codex"));
        // An older computer omitted from `headless` is refused.
        assert!(!super::can_headless_in(
            &launch,
            Some("old-box"),
            None,
            "claude"
        ));
        // Own worker alias resolves to `"host"`.
        assert!(super::can_headless_in(
            &launch,
            Some("desk"),
            Some("desk"),
            "claude"
        ));
    }
}
