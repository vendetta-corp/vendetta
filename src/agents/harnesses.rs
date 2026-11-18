//! Process-local overrides for managed native launches, never running agents.
use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use vendetta_protocol::Provider;

use crate::agents::providers::LAUNCHABLE;

#[derive(Clone, Debug)]
pub(super) struct Harness {
    args: Vec<String>,
    // Precompute assignments at configuration time, not on every launch.
    environment: Vec<String>,
    /// Models offered when creating an agent, when configured; else what the
    /// provider's own picker offers. Any other may be typed.
    models: Option<Vec<String>>,
    /// What agents a manager creates run with, unless its create names one.
    team: Choice,
}

pub(crate) use vendetta_protocol::rpc::launch::Choice;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Overrides {
    args: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
    models: Option<Vec<String>>,
    team: Option<Choice>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Configuration {
    default: Option<String>,
    codex: Overrides,
    omp: Overrides,
    claude: Overrides,
    opencode: Overrides,
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    /// Provider preselected for new launches when none is explicitly chosen.
    pub(crate) default: Provider,
    pub(super) codex: Harness,
    pub(super) omp: Harness,
    pub(super) claude: Harness,
    pub(super) opencode: Harness,
}

impl Default for Settings {
    /// A machine's worker keeps YOLO; the host's asks for approval.
    fn default() -> Self {
        Self::defaults(crate::people::machines::inside::inside())
    }
}

impl Settings {
    /// The host's agents use each provider's own approvals, Codex its sandbox.
    /// A machine's run without prompts: the container is their boundary.
    fn defaults(machine: bool) -> Self {
        let harness = |args: &[&str], environment: &[&str]| Harness {
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            environment: environment
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            models: None,
            team: Choice::default(),
        };
        let yolo = |args: &[&str]| harness(if machine { args } else { &[] }, &[]);
        Self {
            default: Provider::Claude,
            codex: yolo(&["--dangerously-bypass-approvals-and-sandbox"]),
            omp: yolo(&["--approval-mode=yolo"]),
            claude: yolo(&["--dangerously-skip-permissions"]),
            // OPENCODE_PERMISSION is JSON, including the string's quotes.
            opencode: harness(
                &[],
                if machine {
                    &["OPENCODE_PERMISSION=\"allow\""]
                } else {
                    &[]
                },
            ),
        }
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let configuration = Configuration::deserialize(deserializer)?;
        let mut settings = Self::default();
        if let Some(default) = configuration.default {
            settings.default = LAUNCHABLE
                .into_iter()
                .find(|provider| *provider == default.as_str())
                .ok_or_else(|| {
                    D::Error::custom(format!(
                        "harnesses.default must be one of {}",
                        LAUNCHABLE.map(Provider::as_str).join(", ")
                    ))
                })?;
        }
        for (provider, harness, overrides) in [
            (Provider::Codex, &mut settings.codex, configuration.codex),
            (Provider::Omp, &mut settings.omp, configuration.omp),
            (Provider::Claude, &mut settings.claude, configuration.claude),
            (
                Provider::OpenCode,
                &mut settings.opencode,
                configuration.opencode,
            ),
        ] {
            if let Some(args) = overrides.args {
                if args.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.args must not contain NUL"
                    )));
                }
                harness.args = args;
            }
            if let Some(env) = overrides.env {
                let mut assignments = Vec::with_capacity(env.len());
                for (name, value) in env {
                    if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                        return Err(D::Error::custom(format!(
                            "harnesses.{provider}.env requires nonempty keys without '=' or NUL, and values without NUL"
                        )));
                    }
                    assignments.push(format!("{name}={value}"));
                }
                harness.environment = assignments;
            }
            if let Some(models) = overrides.models {
                if let Some(model) = models.iter().find(|model| !valid_model(model)) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.models: invalid model {model:?}"
                    )));
                }
                harness.models = Some(models);
            }
            if let Some(team) = overrides.team {
                arguments(provider, &team).map_err(|error| {
                    D::Error::custom(format!("harnesses.{provider}.team: {error}"))
                })?;
                harness.team = team;
            }
        }
        Ok(settings)
    }
}

impl Harness {
    /// The models offered when creating an agent: the configured ones, else
    /// what the provider's own picker offers, read now.
    fn offered(&self, provider: Provider) -> Vec<String> {
        use crate::agents::providers::models;
        if let Some(models) = &self.models {
            return models.clone();
        }
        let folder = |variable, default| models::folder(&self.environment, variable, default);
        match provider {
            Provider::Claude => folder("CLAUDE_CONFIG_DIR", ".claude")
                .map(|config| models::claude(&config))
                .unwrap_or_default(),
            Provider::Codex => folder("CODEX_HOME", ".codex")
                .map(|home| models::codex(&home))
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }
}

/// Borrow configuration-owned literal argv and precomputed environment assignments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy<'a> {
    pub(crate) arguments: &'a [String],
    pub(crate) environment: &'a [String],
}

impl Settings {
    fn harness(&self, provider: Provider) -> Result<&Harness> {
        Ok(match provider {
            Provider::Codex => &self.codex,
            Provider::Omp => &self.omp,
            Provider::Claude => &self.claude,
            Provider::OpenCode => &self.opencode,
            _ => bail!("Unsupported launch provider: {provider}"),
        })
    }

    pub(crate) fn policy(&self, provider: Provider) -> Result<LaunchPolicy<'_>> {
        let harness = self.harness(provider)?;
        Ok(LaunchPolicy {
            arguments: &harness.args,
            environment: &harness.environment,
        })
    }
}

impl<'a> LaunchPolicy<'a> {
    /// Native flags precede managed profile/resume arguments, without interpretation.
    /// The generated profile marker goes last so configuration cannot override it.
    pub(super) fn append_command<'command>(
        self,
        command: &mut Vec<&'command str>,
        executable: &'command str,
        profile_environment: Option<&'command str>,
    ) where
        'a: 'command,
    {
        if !self.environment.is_empty() || profile_environment.is_some() {
            command.extend(["env", "--"]);
            command.extend(self.environment.iter().map(String::as_str));
            command.extend(profile_environment);
        }
        command.push(executable);
        command.extend(self.arguments.iter().map(String::as_str));
    }
}

static CONFIGURATION: crate::config::Live<Settings> = crate::config::Live::new();
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Configure from the selected config before starting workers or controls,
/// and again when the worker reloads it.
pub(crate) fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
}

pub(crate) fn default_provider() -> Provider {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).default
}

pub(super) fn policy(provider: Provider) -> Result<LaunchPolicy<'static>> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).policy(provider)
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// The efforts a provider's launch takes, lowest first; none for OpenCode.
pub(super) fn efforts(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
        Provider::Codex => &["minimal", "low", "medium", "high", "xhigh"],
        Provider::Omp => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
        _ => &[],
    }
}

fn valid_model(model: &str) -> bool {
    !model.trim().is_empty()
        && model.len() <= 256
        && !model.starts_with('-')
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The provider flags that start a launch on `choice`'s model and effort.
/// They are part of the launch a restore repeats.
pub(crate) fn arguments(provider: Provider, choice: &Choice) -> Result<Vec<String>> {
    anyhow::ensure!(
        LAUNCHABLE.contains(&provider),
        "Unsupported launch provider: {provider}"
    );
    let mut arguments = Vec::new();
    if let Some(model) = &choice.model {
        anyhow::ensure!(
            valid_model(model),
            "model must be one word of at most 256 bytes, not starting with -"
        );
        arguments.push(format!("--model={model}"));
    }
    if let Some(effort) = &choice.effort {
        let efforts = efforts(provider);
        anyhow::ensure!(!efforts.is_empty(), "{provider} takes no effort at launch");
        anyhow::ensure!(
            efforts.contains(&effort.as_str()),
            "{provider}'s effort is one of {}",
            efforts.join(", ")
        );
        match provider {
            Provider::Claude => arguments.push(format!("--effort={effort}")),
            Provider::Codex => {
                arguments.push(format!("--config=model_reasoning_effort=\"{effort}\""))
            }
            Provider::Omp => arguments.push(format!("--thinking={effort}")),
            _ => unreachable!("only providers with efforts"),
        }
    }
    Ok(arguments)
}

/// The provider's own commands that move a running agent to `choice`'s
/// model, then its effort, as typed; checked as a launch's are.
pub(crate) fn live_commands(provider: Provider, choice: &Choice) -> Result<Vec<String>> {
    anyhow::ensure!(
        provider.changes_model_live(),
        "{provider} cannot change a running agent's model or effort"
    );
    anyhow::ensure!(
        choice.model.is_some() || choice.effort.is_some(),
        "Give a model, an effort, or both"
    );
    // The launch's checks, so a live change takes what a launch takes.
    arguments(provider, choice)?;
    let mut commands = Vec::new();
    if let Some(model) = &choice.model {
        commands.push(match provider {
            Provider::Omp => format!("/switch {model}"),
            _ => format!("/model {model}"),
        });
    }
    if let Some(effort) = &choice.effort {
        commands.push(format!("/effort {effort}"));
    }
    Ok(commands)
}

/// What an agent its manager creates runs with, each part on its own: what
/// the create names, else the manager's team's for the provider, else
/// `[harnesses.PROVIDER] team`'s.
pub(crate) fn team_choice(provider: Provider, chosen: Choice, manager: Option<&Choice>) -> Choice {
    let team = settings()
        .harness(provider)
        .map(|harness| harness.team.clone())
        .unwrap_or_default();
    let manager = manager.cloned().unwrap_or_default();
    Choice {
        model: chosen.model.or(manager.model).or(team.model),
        effort: chosen.effort.or(manager.effort).or(team.effort),
    }
}

/// The launchable provider `name` names, or the configured default.
pub(crate) fn launchable(name: Option<&str>) -> Result<Provider> {
    let Some(name) = name else {
        return Ok(settings().default);
    };
    LAUNCHABLE
        .into_iter()
        .find(|provider| provider.as_str() == name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "provider must be one of {}",
                LAUNCHABLE.map(Provider::as_str).join(", ")
            )
        })
}

/// What a creating client offers: the default provider, and each launchable
/// provider's suggested models, efforts, and what its manager's agents use.
pub(crate) fn options() -> serde_json::Value {
    let settings = settings();
    let providers: Vec<_> = LAUNCHABLE
        .into_iter()
        .filter_map(|provider| {
            let harness = settings.harness(provider).ok()?;
            Some(serde_json::json!({
                "provider": provider.as_str(),
                "models": harness.offered(provider),
                "efforts": efforts(provider),
                "live": provider.changes_model_live(),
                "team": {"model": harness.team.model, "effort": harness.team.effort},
            }))
        })
        .collect();
    serde_json::json!({"default_provider": settings.default.as_str(),
        "ephemeral_after_ms": crate::agents::auto_delete::ephemeral_after_ms(), "providers": providers})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_become_each_providers_flags() {
        let choice = |model: Option<&str>, effort: Option<&str>| Choice {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        };
        assert_eq!(
            arguments(Provider::Claude, &choice(Some("opus"), Some("high"))).unwrap(),
            ["--model=opus", "--effort=high"]
        );
        assert_eq!(
            arguments(Provider::Codex, &choice(Some("gpt-5.5"), Some("xhigh"))).unwrap(),
            [
                "--model=gpt-5.5",
                "--config=model_reasoning_effort=\"xhigh\""
            ]
        );
        assert_eq!(
            arguments(Provider::Omp, &choice(None, Some("max"))).unwrap(),
            ["--thinking=max"]
        );
        assert_eq!(
            arguments(Provider::OpenCode, &choice(Some("anthropic/claude"), None)).unwrap(),
            ["--model=anthropic/claude"]
        );
        assert!(
            arguments(Provider::Claude, &Choice::default())
                .unwrap()
                .is_empty()
        );
        for (provider, bad) in [
            (Provider::Claude, choice(None, Some("minimal"))),
            (Provider::OpenCode, choice(None, Some("high"))),
            (Provider::Claude, choice(Some("--dangerous"), None)),
            (Provider::Claude, choice(Some("two words"), None)),
            (Provider::Claude, choice(Some(""), None)),
        ] {
            assert!(arguments(provider, &bad).is_err(), "{provider} {bad:?}");
        }
    }

    #[test]
    fn live_changes_use_each_providers_own_commands() {
        let choice = |model: Option<&str>, effort: Option<&str>| Choice {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        };
        assert_eq!(
            live_commands(Provider::Claude, &choice(Some("opus[1m]"), Some("max"))).unwrap(),
            ["/model opus[1m]", "/effort max"]
        );
        assert_eq!(
            live_commands(
                Provider::Omp,
                &choice(Some("anthropic/claude-opus-5-5"), Some("off"))
            )
            .unwrap(),
            ["/switch anthropic/claude-opus-5-5", "/effort off"]
        );
        assert_eq!(
            live_commands(Provider::Claude, &choice(None, Some("low"))).unwrap(),
            ["/effort low"]
        );
        for (provider, wrong) in [
            (Provider::Claude, choice(None, None)),
            (Provider::Claude, choice(None, Some("off"))),
            (Provider::Claude, choice(Some("two words"), None)),
            (Provider::Claude, choice(Some("-x"), None)),
            (Provider::Codex, choice(Some("gpt-5.5"), None)),
            (Provider::OpenCode, choice(Some("x"), None)),
        ] {
            assert!(
                live_commands(provider, &wrong).is_err(),
                "{provider} {wrong:?}"
            );
        }
    }

    #[test]
    fn team_choices_and_models_are_configured_per_provider() {
        let settings: Settings = toml::from_str(
            "[claude]\nmodels = [\"opus\"]\nteam = { effort = \"high\" }\n\
             [codex]\nteam = { model = \"gpt-5.5\", effort = \"low\" }",
        )
        .unwrap();
        assert_eq!(
            settings.claude.models.as_deref(),
            Some(&["opus".to_owned()][..])
        );
        assert_eq!(settings.claude.team.effort.as_deref(), Some("high"));
        assert_eq!(settings.codex.team.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(Settings::default().claude.models, None);
        for bad in [
            "[claude]\nteam = { effort = \"minimal\" }",
            "[opencode]\nteam = { effort = \"high\" }",
            "[claude]\nmodels = [\"-x\"]",
            "[claude]\nteam = { size = 3 }",
        ] {
            assert!(toml::from_str::<Settings>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn host_defaults_ask_for_approval_and_a_machine_keeps_yolo() {
        let host = Settings::defaults(false);
        let machine = Settings::defaults(true);
        for (provider, flag) in [
            (
                Provider::Codex,
                "--dangerously-bypass-approvals-and-sandbox",
            ),
            (Provider::Omp, "--approval-mode=yolo"),
            (Provider::Claude, "--dangerously-skip-permissions"),
        ] {
            let policy = host.policy(provider).unwrap();
            assert!(policy.arguments.is_empty(), "{provider}");
            assert!(policy.environment.is_empty(), "{provider}");
            let policy = machine.policy(provider).unwrap();
            assert_eq!(policy.arguments, [flag], "{provider}");
            assert!(policy.environment.is_empty(), "{provider}");
        }
        assert_eq!(
            host.policy(Provider::OpenCode).unwrap().environment.len(),
            0
        );
        let opencode = machine.policy(Provider::OpenCode).unwrap();
        assert!(opencode.arguments.is_empty());
        assert_eq!(opencode.environment, ["OPENCODE_PERMISSION=\"allow\""]);
        // Tests run on the host.
        assert!(!crate::people::machines::inside::inside());
        assert!(
            Settings::default()
                .policy(Provider::Claude)
                .unwrap()
                .arguments
                .is_empty()
        );
    }

    #[test]
    fn unsupported_provider_fails_instead_of_getting_an_empty_policy() {
        for provider in [Provider::Gemini, Provider::Aider] {
            assert!(Settings::default().policy(provider).is_err(), "{provider}");
        }
    }
}
