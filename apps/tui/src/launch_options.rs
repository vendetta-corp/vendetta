//! What new agents can run with, as the worker's `launch_options` says: the
//! provider preselected, each provider's suggested models, what a manager's
//! agents run with, and whether agents start in a terminal window of their own.
//! Efforts are the harness's (`crate::harnesses`); each harness's logins and what
//! placement denies on each place, too. The chooser keeps the last it read.
use std::collections::HashMap;
use std::sync::RwLock;
use vendetta_app_wire::{LaunchModel, LaunchOptions, LoginSource};
use vendetta_protocol::rpc::launch::Choice;

#[derive(Clone)]
struct Options {
    default_provider: String,
    providers: Vec<(String, Vec<LaunchModel>, Choice)>,
    /// The logins and placement, as the wire gives them.
    logins: StandIn,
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
    let logins: StandIn = serde_json::from_value(value.clone()).unwrap_or_default();
    let mut value = value;
    if let Some(providers) = value["providers"].as_array_mut() {
        for provider in providers {
            if let Some(provider) = provider.as_object_mut() {
                provider.remove("logins");
            }
        }
    }
    let launch: LaunchOptions = serde_json::from_value(value)?;
    set(&launch, logins, window, terminal);
    Ok(())
}

fn set(launch: &LaunchOptions, logins: StandIn, window: bool, terminal: String) {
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
        logins,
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
            logins: StandIn::default(),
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

/// One login a new agent can run on: a login provider (`claude`, `codex`,
/// `google`, `native`) and where it comes from. `create` takes the pick as `login`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pick {
    pub provider: String,
    pub source: LoginSource,
}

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

// STAND-IN for the kit's `logins::row` and `placement::verdict` and the wire's
// new `launch_options` fields, until they land on placement-rules.
#[derive(Clone, Default, serde::Deserialize)]
struct StandIn {
    #[serde(default)]
    providers: Vec<StandInProvider>,
    #[serde(default)]
    placement: HashMap<String, HashMap<String, StandInVerdict>>,
}

#[derive(Clone, serde::Deserialize)]
struct StandInProvider {
    provider: String,
    #[serde(default)]
    logins: Vec<Pick>,
    #[serde(default)]
    default_login: Option<Pick>,
    #[serde(default)]
    models: Vec<StandInModel>,
}

#[derive(Clone, serde::Deserialize)]
struct StandInModel {
    id: String,
    #[serde(default)]
    login: Option<String>,
}

#[derive(Clone, Default, serde::Deserialize)]
struct StandInVerdict {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    logins: Vec<StandInDenied>,
    #[serde(default)]
    default_login: Option<Pick>,
}

#[derive(Clone, serde::Deserialize)]
struct StandInDenied {
    provider: String,
    source: LoginSource,
    reason: String,
}

fn verdict(options: &Options, place: &str, provider: &str) -> StandInVerdict {
    options
        .logins
        .placement
        .get(place)
        .and_then(|harnesses| harnesses.get(provider))
        .cloned()
        .unwrap_or_default()
}

fn login_label(harness: &str, pick: &Pick) -> String {
    let source = match pick.source {
        LoginSource::Own => "This worker",
        LoginSource::Coordinator => "Coordinator",
    };
    match pick.provider.as_str() {
        "native" => format!("{}'s own login", crate::harnesses::name(harness)),
        "claude" => format!("Claude · {source}"),
        "codex" => format!("ChatGPT · {source}"),
        "google" => format!("Google · {source}"),
        other => format!("{other} · {source}"),
    }
}
// END STAND-IN

/// Why `provider` may not start on `place`, when placement denies it there.
pub(crate) fn denied(place: &str, provider: &str) -> Option<String> {
    with(|options| verdict(options, place, provider).reason)
}

/// The Login row of `provider` on `place`: each login, denied ones with
/// their reason, and the default, placement's there when it names one, else
/// the first allowed.
pub(crate) fn login_row(place: &str, provider: &str) -> LoginRow {
    with(|options| {
        let Some(listed) = options
            .logins
            .providers
            .iter()
            .find(|listed| listed.provider == provider)
        else {
            return LoginRow::default();
        };
        let verdict = verdict(options, place, provider);
        let logins: Vec<LoginChoice> = listed
            .logins
            .iter()
            .map(|pick| LoginChoice {
                label: login_label(provider, pick),
                denied: verdict
                    .logins
                    .iter()
                    .find(|denied| denied.provider == pick.provider && denied.source == pick.source)
                    .map(|denied| denied.reason.clone()),
                pick: pick.clone(),
            })
            .collect();
        let allowed = |pick: &Pick| {
            logins
                .iter()
                .any(|login| login.pick == *pick && login.denied.is_none())
        };
        let default = verdict
            .default_login
            .clone()
            .or_else(|| listed.default_login.clone())
            .filter(allowed)
            .or_else(|| {
                logins
                    .iter()
                    .find(|login| login.denied.is_none())
                    .map(|login| login.pick.clone())
            });
        LoginRow { logins, default }
    })
}

/// The login provider model `id` of `provider` runs on, when the worker tags it.
fn model_login(options: &Options, provider: &str, id: &str) -> Option<String> {
    options
        .logins
        .providers
        .iter()
        .find(|listed| listed.provider == provider)?
        .models
        .iter()
        .find(|model| model.id == id)?
        .login
        .clone()
}

/// The models suggested for `provider`'s new agents on `login`: those tagged
/// with it or with none.
pub(crate) fn models_on(provider: &str, login: Option<&str>) -> Vec<LaunchModel> {
    let models = models(provider);
    let Some(login) = login else {
        return models;
    };
    with(|options| {
        models
            .into_iter()
            .filter(|model| {
                model_login(options, provider, &model.id).is_none_or(|tagged| tagged == login)
            })
            .collect()
    })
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
            super::StandIn::default(),
            false,
            vendetta_terminal::TMUX.to_owned(),
        );
    }

    /// The default options with `wire`'s logins, model tags, and placement,
    /// as `launch_options` gives them.
    pub(crate) fn placed(wire: serde_json::Value) {
        defaults();
        let wire: super::StandIn = serde_json::from_value(wire).unwrap();
        let mut options = super::OPTIONS.write().unwrap();
        let options = options.as_mut().unwrap();
        for listed in &wire.providers {
            if listed.models.is_empty() {
                continue;
            }
            if let Some((.., models, _)) = options
                .providers
                .iter_mut()
                .find(|(provider, ..)| *provider == listed.provider)
            {
                *models = listed
                    .models
                    .iter()
                    .map(|model| LaunchModel {
                        id: model.id.clone(),
                        name: model.id.clone(),
                    })
                    .collect();
            }
        }
        options.logins = wire;
    }
}
