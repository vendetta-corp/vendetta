//! What new agents can run with, as the worker's `launch_options` says: the
//! provider preselected, each provider's suggested models, what a manager's
//! agents run with, and whether agents start in a terminal window of their own.
//! Efforts are the harness's (`crate::harnesses`); each harness's logins and what
//! placement denies on each place, too. The chooser keeps the last it read.
use std::sync::RwLock;
use vendetta_app_wire::{LaunchModel, LaunchOptions, LoginProvider};
use vendetta_protocol::rpc::launch::Choice;

#[derive(Clone)]
struct Options {
    default_provider: String,
    providers: Vec<(String, Vec<LaunchModel>, Choice)>,
    /// The options as read, for the kit's Login row and placement.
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

/// Whether agents start in a terminal window of their own outside tmux
/// (`[launch] window`).
pub(crate) fn window() -> bool {
    with(|options| options.window)
}

/// One login a new agent can run on: a login provider and where it comes
/// from. `create` takes the pick as `login`.
pub(crate) type Pick = vendetta_app_wire::AgentLogin;

/// A login on the Login row: how it reads, and why it may not start on the
/// place, when placement denies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoginChoice {
    pub pick: Pick,
    pub label: String,
    pub denied: Option<String>,
}

/// The Login row of a harness on a place: every login it can run on, and the
/// one a start there takes unless another is picked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginRow {
    pub logins: Vec<LoginChoice>,
    pub default: Option<Pick>,
}

/// Why `provider` may not start on `place`, when placement denies it there.
pub(crate) fn denied(place: &str, provider: &str) -> Option<String> {
    with(|options| {
        let launch = options.launch.as_ref()?;
        vendetta_kit::placement::verdict(launch, place, provider).reason
    })
}

/// The Login row of `provider` on `place`, as the kit builds it: each login,
/// denied ones with their reason, and the one preselected.
pub(crate) fn login_row(place: &str, provider: &str) -> LoginRow {
    with(|options| {
        let Some(launch) = options.launch.as_ref() else {
            return LoginRow::default();
        };
        let mut row = LoginRow::default();
        for entry in vendetta_kit::logins::row(launch, place, provider) {
            let (Some(login), Ok(source)) = (
                LoginProvider::parse(&entry.provider),
                serde_json::from_value(serde_json::Value::from(entry.source.as_str())),
            ) else {
                continue;
            };
            let pick = Pick {
                provider: login,
                source,
            };
            if entry.selected {
                row.default = Some(pick);
            }
            row.logins.push(LoginChoice {
                pick,
                label: entry.label,
                denied: (!entry.allowed)
                    .then(|| entry.reason.unwrap_or_else(|| "denied here".into())),
            });
        }
        row
    })
}

/// The models suggested for `provider`'s new agents on `login`, as the kit
/// picks them.
pub(crate) fn models_on(provider: &str, login: Option<Pick>) -> Vec<LaunchModel> {
    let models = models(provider);
    let Some(login) = login else {
        return models;
    };
    with(|options| {
        let Some(launch) = options.launch.as_ref() else {
            return models.clone();
        };
        let source = serde_json::to_value(login.source)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        vendetta_kit::logins::models(launch, provider, login.provider.name(), &source)
            .into_iter()
            .filter_map(|index| models.get(index as usize).cloned())
            .collect()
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
        options["placement"] = wire["placement"].clone();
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
}
