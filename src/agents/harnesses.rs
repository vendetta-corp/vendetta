//! Process-local overrides for managed native launches, never running agents,
//! and what a launch asks its harness for: the flags of a model, an effort,
//! a profile, or a name, a machine's unattended start, live model commands,
//! and the models its picker offers.
use anyhow::Result;
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use vendetta_harness::wire::LaunchRequest;
use vendetta_protocol::Provider;

use crate::agents::harness_link;
use crate::agents::providers::registry;
use vendetta_provider::valid_model;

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
    /// Start without approval prompts: a machine's agents, unless its
    /// config names the arguments or environment itself.
    unattended: bool,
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
#[serde(default)]
struct Configuration {
    default: Option<String>,
    /// `[harnesses.PROVIDER]`, one per launchable provider.
    #[serde(flatten)]
    providers: BTreeMap<String, Overrides>,
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    /// Provider preselected for new launches when none is explicitly chosen:
    /// the first launchable one unless configured.
    pub(crate) default: Provider,
    /// Each launchable provider's harness.
    harnesses: BTreeMap<Provider, Harness>,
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
        let harnesses = registry::launchable()
            .map(|registered| {
                let harness = Harness {
                    args: Vec::new(),
                    environment: Vec::new(),
                    models: None,
                    team: Choice::default(),
                    unattended: machine,
                };
                (registered.plugin.id(), harness)
            })
            .collect();
        let default = registry::launchable()
            .next()
            .expect("a launchable harness")
            .plugin
            .id();
        Self { default, harnesses }
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let configuration = Configuration::deserialize(deserializer)?;
        let mut settings = Self::default();
        let launchable = |name: &str| {
            registry::get(name)
                .filter(|harness| harness.capabilities.launchable)
                .map(|harness| harness.plugin.id())
                .ok_or_else(launchable_ids)
        };
        if let Some(default) = configuration.default {
            settings.default = launchable(&default).map_err(|names| {
                D::Error::custom(format!("harnesses.default must be one of {names}"))
            })?;
        }
        for (name, overrides) in configuration.providers {
            let provider = launchable(&name).map_err(|names| {
                D::Error::custom(format!(
                    "unknown harness {name:?}: harnesses take default and one of {names}"
                ))
            })?;
            let harness = settings
                .harnesses
                .get_mut(&provider)
                .expect("every launchable provider has a harness");
            if let Some(args) = overrides.args {
                if args.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.args must not contain NUL"
                    )));
                }
                harness.args = args;
                harness.unattended = false;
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
                harness.unattended = false;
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
                check(provider, &team).map_err(|error| {
                    D::Error::custom(format!("harnesses.{provider}.team: {error}"))
                })?;
                harness.team = team;
            }
        }
        Ok(settings)
    }
}

/// How long the models a harness's picker offers are kept.
const MODELS_KEPT: Duration = Duration::from_secs(60);

impl Harness {
    /// The models offered when creating an agent: the configured ones, else
    /// what the provider's own picker offers, asked at most once a minute.
    /// A harness that cannot answer now offers none.
    fn offered(&self, provider: Provider) -> Vec<String> {
        type Kept = BTreeMap<(Provider, Vec<String>), (Instant, Vec<String>)>;
        static OFFERED: Mutex<Kept> = Mutex::new(BTreeMap::new());
        if let Some(models) = &self.models {
            return models.clone();
        }
        let key = (provider, self.environment.clone());
        if let Some((asked, models)) = OFFERED.lock().unwrap().get(&key)
            && asked.elapsed() < MODELS_KEPT
        {
            return models.clone();
        }
        let Ok(models) = harness_link::link(provider.as_str())
            .and_then(|link| link.get().models(&self.environment))
        else {
            return Vec::new();
        };
        OFFERED
            .lock()
            .unwrap()
            .insert(key, (Instant::now(), models.clone()));
        models
    }
}

/// The configuration's literal argv and environment assignments for a
/// launch, with a machine's unattended start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy {
    pub(crate) arguments: Vec<String>,
    pub(crate) environment: Vec<String>,
}

impl Settings {
    fn harness(&self, provider: Provider) -> Result<&Harness> {
        self.harnesses
            .get(&provider)
            .ok_or_else(|| anyhow::anyhow!("Unsupported launch provider: {provider}"))
    }

    pub(crate) fn policy(&self, provider: Provider) -> Result<LaunchPolicy> {
        let harness = self.harness(provider)?;
        let mut policy = LaunchPolicy {
            arguments: harness.args.clone(),
            environment: harness.environment.clone(),
        };
        if harness.unattended {
            let unattended =
                harness_link::held(provider.as_str())?
                    .get()
                    .launch(&LaunchRequest {
                        unattended: true,
                        ..LaunchRequest::default()
                    })?;
            policy.arguments.splice(0..0, unattended.arguments);
            policy.environment.splice(0..0, unattended.environment);
        }
        Ok(policy)
    }
}

impl LaunchPolicy {
    /// Native flags precede managed profile/resume arguments, without interpretation.
    /// The generated profile marker goes last so configuration cannot override it.
    pub(super) fn append_command<'command>(
        &'command self,
        command: &mut Vec<&'command str>,
        executable: &'command str,
        profile_environment: Option<&'command str>,
    ) {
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

pub(super) fn policy(provider: Provider) -> Result<LaunchPolicy> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).policy(provider)
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// `choice` checked against `provider`'s declaration: a launchable harness,
/// a model that is one word, an effort it declares. Asks the harness nothing.
pub(crate) fn check(provider: Provider, choice: &Choice) -> Result<()> {
    let harness = registry::get(provider.as_str())
        .filter(|harness| harness.capabilities.launchable)
        .ok_or_else(|| anyhow::anyhow!("Unsupported launch provider: {provider}"))?;
    if let Some(model) = &choice.model {
        anyhow::ensure!(
            valid_model(model),
            "model must be one word of at most 256 bytes, not starting with -"
        );
    }
    if let Some(effort) = &choice.effort {
        let efforts = &harness.declaration.efforts;
        anyhow::ensure!(!efforts.is_empty(), "{provider} takes no effort at launch");
        anyhow::ensure!(
            efforts.contains(effort),
            "{provider}'s effort is one of {}",
            efforts.join(", ")
        );
    }
    Ok(())
}

/// The provider flags that start a launch on `choice`'s model and effort,
/// checked, from the harness. They are part of the launch a restore repeats.
pub(crate) fn arguments(provider: Provider, choice: &Choice) -> Result<Vec<String>> {
    check(provider, choice)?;
    if choice.model.is_none() && choice.effort.is_none() {
        return Ok(Vec::new());
    }
    Ok(harness_link::held(provider.as_str())?
        .get()
        .launch(&LaunchRequest {
            choice: wire(choice),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The provider's own commands that move a running agent to `choice`'s
/// model, then its effort, as typed; checked as a launch's are.
pub(crate) fn live_commands(provider: Provider, choice: &Choice) -> Result<Vec<String>> {
    anyhow::ensure!(
        crate::agents::providers::capabilities(provider.as_str()).changes_model_live,
        "{provider} cannot change a running agent's model or effort"
    );
    anyhow::ensure!(
        choice.model.is_some() || choice.effort.is_some(),
        "Give a model, an effort, or both"
    );
    // The launch's checks, so a live change takes what a launch takes.
    check(provider, choice)?;
    harness_link::held(provider.as_str())?
        .get()
        .live_commands(&wire(choice))
}

fn target(session_id: &str, session_file: &str, cwd: &str) -> vendetta_harness::wire::ResumeTarget {
    vendetta_harness::wire::ResumeTarget {
        session_id: session_id.into(),
        session_file: session_file.into(),
        cwd: cwd.into(),
    }
}

/// Whether `provider`'s saved conversation still holds `session_id`, in its
/// saved working directory, to resume.
pub(crate) fn verify_resume(
    provider: Provider,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<()> {
    harness_link::held(provider.as_str())?
        .get()
        .verify_resume(&target(session_id, session_file, cwd))
}

/// The arguments that resume `provider`'s exact conversation, verified first.
pub(crate) fn resume(
    provider: Provider,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<Vec<String>> {
    harness_link::held(provider.as_str())?
        .get()
        .resume(&target(session_id, session_file, cwd))
}

/// Readies `cwd` for a launch of `provider` there; a harness that cannot
/// leaves the launch to ask what it would have answered.
pub(crate) fn prepare(provider: Provider, cwd: &str) {
    let prepared = harness_link::held(provider.as_str())
        .and_then(|link| link.get().prepare(std::path::Path::new(cwd)));
    if let Err(error) = prepared {
        eprintln!("{provider} could not ready {cwd} for its launch: {error:#}");
    }
}

/// The arguments that start `provider` under session profile `profile`, from
/// the harness, `profile` checked first.
pub(crate) fn profile_arguments(
    provider: Provider,
    profile: &vendetta_protocol::Profile,
) -> Result<Vec<String>> {
    Ok(harness_link::held(provider.as_str())?
        .get()
        .launch(&LaunchRequest {
            profile: Some(profile.clone()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The arguments that give `provider`'s new conversation display name `name`.
pub(crate) fn name_arguments(provider: Provider, name: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider.as_str())?
        .get()
        .launch(&LaunchRequest {
            name: Some(name.into()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// `choice` as a harness takes it.
pub(crate) fn wire(choice: &Choice) -> vendetta_harness::wire::Choice {
    vendetta_harness::wire::Choice {
        model: choice.model.clone(),
        effort: choice.effort.clone(),
    }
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
    registry::get(name)
        .filter(|harness| harness.capabilities.launchable)
        .map(|harness| harness.plugin.id())
        .ok_or_else(|| anyhow::anyhow!("provider must be one of {}", launchable_ids()))
}

/// The launchable harnesses' ids, as a list for the owner.
fn launchable_ids() -> String {
    registry::launchable()
        .map(|harness| harness.id().as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a creating client offers: the default provider, and each launchable
/// provider's suggested models and what its manager's agents use.
pub(crate) fn options() -> serde_json::Value {
    let settings = settings();
    let providers: Vec<_> = registry::launchable()
        .filter_map(|registered| {
            let provider = registered.plugin.id();
            let harness = settings.harness(provider).ok()?;
            Some(serde_json::json!({
                "provider": provider.as_str(),
                "models": harness.offered(provider),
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
            settings
                .harness(Provider::Claude)
                .unwrap()
                .models
                .as_deref(),
            Some(&["opus".to_owned()][..])
        );
        assert_eq!(
            settings
                .harness(Provider::Claude)
                .unwrap()
                .team
                .effort
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            settings
                .harness(Provider::Codex)
                .unwrap()
                .team
                .model
                .as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            Settings::default()
                .harness(Provider::Claude)
                .unwrap()
                .models,
            None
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
