//! What new agents can run with, as the worker's `launch_options` says: the
//! provider preselected, each provider's suggested models, what a manager's
//! agents run with, and whether agents start in a terminal window of their own.
//! Efforts are the harness's (`crate::harnesses`). The chooser keeps the last it read.
use std::sync::RwLock;
use vendetta_app_wire::{LaunchLogin, LaunchModel, LaunchOptions};
use vendetta_protocol::rpc::launch::Choice;

#[derive(Clone)]
struct Options {
    default_provider: String,
    providers: Vec<(String, Vec<LaunchModel>, Choice)>,
    /// Each provider's logins, as `logins` gives them.
    logins: std::collections::HashMap<String, Vec<LaunchLogin>>,
    /// Per project, by provider, the team model and effort its workflows set
    /// where they differ from each provider's.
    project_teams: std::collections::HashMap<String, std::collections::HashMap<String, Choice>>,
    window: bool,
    terminal: String,
}

static OPTIONS: RwLock<Option<Options>> = RwLock::new(None);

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
    *OPTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Options {
        default_provider: launch.default_provider.clone(),
        providers,
        logins: launch
            .providers
            .iter()
            .map(|listed| (listed.provider.clone(), listed.logins.clone()))
            .collect(),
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
            logins: Default::default(),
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

/// The logins a new agent of `provider` may take from elsewhere: each with
/// its default, while the worker offers a choice.
pub(crate) fn logins(provider: &str) -> Vec<LaunchLogin> {
    with(|options| {
        options
            .logins
            .get(provider)
            .map(|logins| {
                logins
                    .iter()
                    .copied()
                    .filter(|login| login.choose)
                    .collect()
            })
            .unwrap_or_default()
    })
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

#[cfg(test)]
pub(crate) mod tests {
    use vendetta_app_wire::{LaunchChoice, LaunchModel, LaunchOptions, LaunchProvider};

    /// The worker's options under its default config, for unit tests.
    pub(crate) fn defaults() {
        let listed: [(&str, &[(&str, &str)]); 4] = [
            ("codex", &[]),
            ("omp", &[]),
            (
                "claude",
                &[
                    ("opus", "Opus (latest)"),
                    ("sonnet", "Sonnet (latest)"),
                    ("haiku", "Haiku (latest)"),
                ],
            ),
            ("opencode", &[]),
        ];
        let providers = listed
            .iter()
            .map(|(name, models)| LaunchProvider {
                provider: (*name).into(),
                models: models
                    .iter()
                    .map(|(id, name)| LaunchModel {
                        id: (*id).into(),
                        name: (*name).into(),
                    })
                    .collect(),
                team: LaunchChoice {
                    model: None,
                    effort: None,
                },
                logins: Vec::new(),
            })
            .collect();
        super::set(
            &LaunchOptions {
                default_provider: "claude".into(),
                ephemeral_after_ms: 0,
                providers,
                project_teams: Default::default(),
            },
            false,
            vendetta_terminal::TMUX.to_owned(),
        );
    }
}
