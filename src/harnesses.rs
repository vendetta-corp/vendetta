//! Process-local overrides for managed native launches, never running agents.
use anyhow::{Result, bail};
use muxscope_protocol::Provider;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::collections::BTreeMap;
use std::sync::{LazyLock, OnceLock};

use crate::providers::LAUNCHABLE;

#[derive(Clone, Debug)]
pub(crate) struct Harness {
    args: Vec<String>,
    // Precompute assignments at configuration time, not on every launch.
    environment: Vec<String>,
    /// Models offered when creating an agent; any other may be typed.
    models: Vec<String>,
    /// What agents a manager creates run with, unless its create names one.
    team: Choice,
}

/// A launch's model and effort; `None` leaves the provider's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }
}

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
    pub default: Provider,
    pub codex: Harness,
    pub omp: Harness,
    pub claude: Harness,
    pub opencode: Harness,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default: Provider::Claude,
            codex: Harness {
                args: vec!["--dangerously-bypass-approvals-and-sandbox".into()],
                environment: vec![],
                models: vec![],
                team: Choice::default(),
            },
            omp: Harness {
                args: vec!["--approval-mode=yolo".into()],
                environment: vec![],
                models: vec![],
                team: Choice::default(),
            },
            claude: Harness {
                args: vec!["--dangerously-skip-permissions".into()],
                environment: vec![],
                models: ["opus", "sonnet", "haiku"].map(String::from).to_vec(),
                team: Choice::default(),
            },
            opencode: Harness {
                args: vec![],
                // OPENCODE_PERMISSION is JSON, including the string's quotes.
                environment: vec!["OPENCODE_PERMISSION=\"allow\"".into()],
                models: vec![],
                team: Choice::default(),
            },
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
                harness.models = models;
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

/// Borrow configuration-owned literal argv and precomputed environment assignments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy<'a> {
    pub arguments: &'a [String],
    pub environment: &'a [String],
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
    pub(crate) fn append_command<'command>(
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

static CONFIGURATION: OnceLock<Settings> = OnceLock::new();
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Configure once from the selected config before starting workers or controls.
pub(crate) fn configure(settings: &Settings) -> Result<()> {
    CONFIGURATION
        .set(settings.clone())
        .map_err(|_| anyhow::anyhow!("Harness configuration was already initialized"))
}

pub(crate) fn default_provider() -> Provider {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).default
}

pub(crate) fn policy(provider: Provider) -> Result<LaunchPolicy<'static>> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).policy(provider)
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// The efforts a provider's launch takes, lowest first; none for OpenCode.
pub(crate) fn efforts(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
        Provider::Codex => &["minimal", "low", "medium", "high", "xhigh"],
        Provider::Omp => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
        _ => &[],
    }
}

/// The models offered for a provider's new agents.
pub(crate) fn models(provider: Provider) -> &'static [String] {
    settings()
        .harness(provider)
        .map_or(&[], |harness| harness.models.as_slice())
}

/// What a manager's agents of `provider` run with when its team chose
/// nothing: `[harnesses.PROVIDER] team`.
pub(crate) fn team(provider: Provider) -> &'static Choice {
    static NONE: Choice = Choice {
        model: None,
        effort: None,
    };
    settings()
        .harness(provider)
        .map_or(&NONE, |harness| &harness.team)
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
                "models": harness.models,
                "efforts": efforts(provider),
                "team": {"model": harness.team.model, "effort": harness.team.effort},
            }))
        })
        .collect();
    serde_json::json!({"default_provider": settings.default.as_str(), "providers": providers})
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
    fn team_choices_and_models_are_configured_per_provider() {
        let settings: Settings = toml::from_str(
            "[claude]\nmodels = [\"opus\"]\nteam = { effort = \"high\" }\n\
             [codex]\nteam = { model = \"gpt-5.5\", effort = \"low\" }",
        )
        .unwrap();
        assert_eq!(settings.claude.models, ["opus"]);
        assert_eq!(settings.claude.team.effort.as_deref(), Some("high"));
        assert_eq!(settings.codex.team.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(
            Settings::default().claude.models,
            ["opus", "sonnet", "haiku"]
        );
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
    fn unsupported_provider_fails_instead_of_getting_an_empty_policy() {
        for provider in [Provider::Gemini, Provider::Aider] {
            assert!(Settings::default().policy(provider).is_err(), "{provider}");
        }
    }
}
