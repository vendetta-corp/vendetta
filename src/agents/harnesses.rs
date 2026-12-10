//! Process-local overrides for managed native launches, never running agents,
//! and what a launch asks its harness for: the flags of a model, an effort,
//! a profile, or a name, a sandbox's unattended start, live model commands,
//! and the models its picker offers.
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use vendetta_harness::wire::LaunchRequest;

use crate::agents::harness::registry;
use crate::agents::harness_link;
use vendetta_harness::valid_model;

#[derive(Clone, Debug)]
pub(super) struct Harness {
    /// The program its agents run, then its leading arguments; unset, the
    /// harness's id on `PATH`.
    command: Option<Vec<String>>,
    args: Vec<String>,
    // Precompute assignments at configuration time, not on every launch.
    environment: Vec<String>,
    /// Models offered when creating an agent, when configured; else what the
    /// provider's own picker offers. Any other may be typed.
    models: Option<Vec<String>>,
    /// Start without approval prompts: a sandbox's agents, unless its
    /// config names the arguments or environment itself.
    unattended: bool,
    /// Where its agents take each provider's login, when not where the
    /// host's agents take Claude's (`crate::agents::logins`).
    logins: crate::agents::logins::Logins,
}

pub(crate) use vendetta_protocol::rpc::launch::Choice;

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Overrides {
    /// The argv that starts the harness, in place of its own.
    command: Option<Vec<String>>,
    /// Launch arguments, after the harness's own (docs/agents.md, "Launch arguments").
    args: Option<Vec<String>>,
    /// Environment for the launched process only.
    env: Option<BTreeMap<String, String>>,
    /// Models the pickers offer; any other may be typed.
    models: Option<Vec<String>>,
    /// Where its agents take each provider's login: `own` or `coordinator`,
    /// by provider (`claude`, `codex`, `google`); one left out follows the
    /// host's Claude login.
    logins: Option<BTreeMap<String, String>>,
    /// Gone: team defaults are a workflow's `[team]`; refused, naming that.
    #[schemars(skip)]
    team: Option<toml::Value>,
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub(crate) struct Configuration {
    /// The harness preselected for new agents; the first that launches without.
    default: Option<String>,
    /// Prompt an agent whose turn ended on its usage limit to continue a minute after
    /// the limit resets, once, if it still waits there.
    resume_after_limit: bool,
    /// Restart an agent idle for 10 minutes on an older build of its harness on the
    /// one installed now, resuming its conversation.
    restart_stale_when_idle: bool,
    /// `[harnesses.PROVIDER]`, one per launchable provider.
    #[serde(flatten)]
    providers: BTreeMap<String, Overrides>,
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    /// `[harnesses] default`: the provider preselected for new launches when
    /// none is chosen; unset, the first launchable one.
    default: Option<vendetta_protocol::ProviderId>,
    /// Each configured `[harnesses.ID]`; any other harness launches as its
    /// default does.
    harnesses: BTreeMap<vendetta_protocol::ProviderId, Harness>,
    /// A sandbox's worker: harnesses start without approval prompts.
    sandbox: bool,
    /// `[harnesses] resume_after_limit`: an agent whose turn ended on its
    /// usage limit is prompted to continue once the limit resets.
    resume_after_limit: bool,
    /// `[harnesses] restart_stale_when_idle`: an agent long idle on an older
    /// build of its harness is restarted onto the one a launch starts now.
    restart_stale_when_idle: bool,
}

impl Default for Settings {
    /// A sandbox's worker keeps YOLO; the host's asks for approval.
    fn default() -> Self {
        Self::defaults(crate::people::sandboxes::inside::inside())
    }
}

impl Settings {
    /// The host's agents use each harness's own approvals and sandbox.
    /// A sandbox's run without prompts: the container is their boundary.
    fn defaults(sandbox: bool) -> Self {
        Self {
            default: None,
            harnesses: BTreeMap::new(),
            sandbox,
            resume_after_limit: false,
            restart_stale_when_idle: false,
        }
    }

    /// The configured default, else the first launchable harness, waited for
    /// while the harness plugins declare theirs (`harness_link::first_launchable`).
    pub(crate) fn default_provider(&self) -> Result<vendetta_protocol::ProviderId> {
        match &self.default {
            Some(default) => Ok(default.clone()),
            None => crate::agents::harness_link::first_launchable(),
        }
    }

    /// Each harness `[harnesses]` names: in `default`, or a table of its own.
    fn named(&self) -> impl Iterator<Item = &vendetta_protocol::ProviderId> + '_ {
        self.default.iter().chain(self.harnesses.keys())
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let configuration = Configuration::deserialize(deserializer)?;
        let mut settings = Self::default();
        let provider = |name: &str| {
            // A harness a plugin serves is configured before it declares
            // itself; `validate` checks each once the worker knows them.
            vendetta_protocol::ProviderId::new(name)
                .map_err(|_| D::Error::custom(format!("unknown harness {name:?} in [harnesses]")))
        };
        if let Some(default) = configuration.default {
            settings.default = Some(provider(&default)?);
        }
        settings.resume_after_limit = configuration.resume_after_limit;
        settings.restart_stale_when_idle = configuration.restart_stale_when_idle;
        for (name, overrides) in configuration.providers {
            let provider = provider(&name)?;
            let mut harness = settings.default_harness();
            if let Some(command) = overrides.command {
                let program = command.first().map(String::as_str).unwrap_or_default();
                if program.is_empty() || command.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.command must be argv: a program, then its arguments, without NUL"
                    )));
                }
                if program.contains('/') && !program.starts_with('/') {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.command: its program is a name on PATH or an absolute path, not {program:?}"
                    )));
                }
                harness.command = Some(command);
            }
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
            if let Some(logins) = overrides.logins {
                harness.logins = crate::agents::logins::parse(&logins).map_err(|error| {
                    D::Error::custom(format!("harnesses.{provider}.logins: {error}"))
                })?;
            }
            if overrides.team.is_some() {
                return Err(D::Error::custom(format!(
                    "harnesses.{provider}.team moved: set it as [workflows.default.team] \
                     {provider} = {{ model = \"…\", effort = \"…\" }}"
                )));
            }
            settings.harnesses.insert(provider, harness);
        }
        Ok(settings)
    }
}

/// `settings`' harnesses checked against what the worker knows: each it
/// names launches, or is the id of an enabled harness plugin `plugins`
/// (each named `harness-ID`) whose declaration has not arrived yet. A
/// manager's team choice is checked once its harness is known.
pub(crate) fn validate(settings: &Settings, plugins: &[String]) -> Result<()> {
    for provider in settings.named() {
        match registry::get(provider.as_str()) {
            Some(harness) => anyhow::ensure!(
                harness.capabilities.launchable,
                "harnesses: {provider} is not launched by Vendetta; harnesses take default and one of {}",
                launchable_ids()
            ),
            None => anyhow::ensure!(
                plugins
                    .iter()
                    .any(|plugin| plugin.strip_prefix("harness-") == Some(provider.as_str())),
                "unknown harness {provider}: harnesses take default and one of {}",
                launchable_ids()
            ),
        }
    }
    // A login of a provider the harness does not use, once it is known.
    for (provider, harness) in &settings.harnesses {
        if let Some(known) = registry::get(provider.as_str()) {
            crate::agents::logins::check_uses(
                provider.as_str(),
                &known.declaration.logins,
                &harness.logins,
            )
            .map_err(|error| anyhow::anyhow!("harnesses.{provider}.logins: {error}"))?;
        }
    }
    Ok(())
}

/// How long the models a harness's picker offers are kept.
const MODELS_KEPT: Duration = Duration::from_secs(60);

impl Harness {
    /// The models offered when creating an agent: the configured ones, shown
    /// by their ids, else what the provider's own picker offers, by name,
    /// asked at most once a minute. A harness that cannot answer now offers none.
    fn offered(&self, provider: &str) -> Vec<vendetta_harness::wire::OfferedModel> {
        type Kept =
            BTreeMap<(String, Vec<String>), (Instant, Vec<vendetta_harness::wire::OfferedModel>)>;
        static OFFERED: Mutex<Kept> = Mutex::new(BTreeMap::new());
        if let Some(models) = &self.models {
            return models
                .iter()
                .cloned()
                .map(vendetta_harness::wire::OfferedModel::named_by_id)
                .collect();
        }
        let key = (provider.to_owned(), self.environment.clone());
        if let Some((asked, models)) = OFFERED.lock().unwrap().get(&key)
            && asked.elapsed() < MODELS_KEPT
        {
            return models.clone();
        }
        let Ok(models) =
            harness_link::link(provider).and_then(|link| link.get().models(&self.environment))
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
/// launch, with a sandbox's unattended start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy {
    pub(crate) arguments: Vec<String>,
    pub(crate) environment: Vec<String>,
}

impl Settings {
    /// What a harness launches with before its `[harnesses.ID]`.
    fn default_harness(&self) -> Harness {
        Harness {
            command: None,
            args: Vec::new(),
            environment: Vec::new(),
            models: None,
            unattended: self.sandbox,
            logins: crate::agents::logins::Logins::new(),
        }
    }

    /// Launchable `provider`'s configuration, its own or the default.
    fn harness(&self, provider: &str) -> Result<std::borrow::Cow<'_, Harness>> {
        anyhow::ensure!(
            registry::get(provider).is_some_and(|harness| harness.capabilities.launchable),
            "Unsupported launch provider: {provider}"
        );
        Ok(match self.harnesses.get(provider) {
            Some(harness) => std::borrow::Cow::Borrowed(harness),
            None => std::borrow::Cow::Owned(self.default_harness()),
        })
    }

    /// The argv that starts `provider`'s agents in `cwd`: its configured
    /// command, else its id, the program found on `PATH` unless absolute.
    pub(crate) fn program(&self, provider: &str, cwd: &Path) -> Result<Vec<String>> {
        let harness = self.harness(provider)?;
        let Some(command) = &harness.command else {
            let found = vendetta_harness::find_executable(provider, cwd)?;
            return Ok(vec![
                found.to_str().context("Non-UTF8 provider path")?.to_owned(),
            ]);
        };
        let found =
            resolve(&command[0], cwd).with_context(|| format!("harnesses.{provider}.command"))?;
        let mut argv = vec![found.to_str().context("Non-UTF8 provider path")?.to_owned()];
        argv.extend(command[1..].iter().cloned());
        Ok(argv)
    }

    /// The program `provider`'s configured command runs, when it has one.
    pub(crate) fn configured_program(&self, provider: &str) -> Option<&str> {
        let harness = self.harnesses.get(provider)?;
        harness.command.as_ref()?.first().map(String::as_str)
    }

    /// The command each configured harness runs through, by id.
    pub(crate) fn commands(&self) -> BTreeMap<String, Vec<String>> {
        self.harnesses
            .iter()
            .filter_map(|(id, harness)| Some((id.to_string(), harness.command.clone()?)))
            .collect()
    }

    pub(crate) fn policy(&self, provider: &str) -> Result<LaunchPolicy> {
        let harness = self.harness(provider)?;
        let mut policy = LaunchPolicy {
            arguments: harness.args.clone(),
            environment: harness.environment.clone(),
        };
        if harness.unattended {
            let unattended = harness_link::held(provider)?.get().launch(&LaunchRequest {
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
    /// `program` is the resolved program and its configured leading arguments.
    pub(super) fn append_command<'command>(
        &'command self,
        command: &mut Vec<&'command str>,
        program: &'command [String],
        profile_environment: Option<&'command str>,
    ) {
        if !self.environment.is_empty() || profile_environment.is_some() {
            command.extend(["env", "--"]);
            command.extend(self.environment.iter().map(String::as_str));
            command.extend(profile_environment);
        }
        command.extend(program.iter().map(String::as_str));
        command.extend(self.arguments.iter().map(String::as_str));
    }
}

static CONFIGURATION: crate::config::Live<Settings> = crate::config::Live::new();
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Configure from the selected config before starting workers or controls,
/// and again when the worker reloads it. The commands harnesses run through
/// identify their agents: in discovery, and for their hooks and helpers,
/// which read them from the state folder.
pub(crate) fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
    let commands = settings.commands();
    if let Err(error) =
        vendetta_harness::detect::write_programs(&vendetta_protocol::state_directory(), &commands)
    {
        eprintln!("Could not keep the harnesses' commands for their hooks: {error:#}");
    }
    registry::commands(commands);
    // Which harnesses launch may have changed with them.
    crate::agents::harness_plugins::changed();
}

/// `[harnesses] resume_after_limit`, as the worker last read it.
pub(crate) fn resume_after_limit() -> bool {
    settings().resume_after_limit
}

/// `[harnesses] restart_stale_when_idle`, as the worker last read it.
pub(crate) fn restart_stale_when_idle() -> bool {
    settings().restart_stale_when_idle
}

pub(crate) fn default_provider() -> Result<vendetta_protocol::ProviderId> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).default_provider()
}

pub(super) fn policy(provider: &str) -> Result<LaunchPolicy> {
    settings().policy(provider)
}

/// The argv that starts `provider`'s agents in `cwd`, its program resolved.
pub(crate) fn program(provider: &str, cwd: &Path) -> Result<Vec<String>> {
    settings().program(provider, cwd)
}

/// Whether `[harnesses.ID] command` names `provider`'s program.
pub(crate) fn configured(provider: &str) -> bool {
    settings().configured_program(provider).is_some()
}

/// The arguments `provider`'s configured command gives its program.
pub(crate) fn leading_arguments(provider: &str) -> Vec<String> {
    settings()
        .harnesses
        .get(provider)
        .and_then(|harness| Some(harness.command.as_ref()?[1..].to_vec()))
        .unwrap_or_default()
}

/// Whether `provider`'s program resolves, as a launch from the worker's
/// folder would find it.
pub(crate) fn resolves(provider: &str) -> bool {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    settings().program(provider, &cwd).is_ok()
}

/// `program` as a launch in `cwd` runs it: an absolute path as it is, a
/// name found on `PATH`.
fn resolve(program: &str, cwd: &Path) -> Result<PathBuf> {
    if Path::new(program).is_absolute() {
        anyhow::ensure!(
            executable_file(Path::new(program)),
            "{program} is not an executable file"
        );
        return Ok(PathBuf::from(program));
    }
    vendetta_harness::find_executable(program, cwd)
}

/// Whether a launch in `cwd` finds `program`.
pub(crate) fn program_resolves(program: &str, cwd: &Path) -> bool {
    resolve(program, cwd).is_ok()
}

fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// `[harnesses.PROVIDER] logins` as configured.
pub(crate) fn configured_logins(provider: &str) -> crate::agents::logins::Logins {
    settings()
        .harnesses
        .get(provider)
        .map(|harness| harness.logins.clone())
        .unwrap_or_default()
}

/// `choice` checked against `provider`'s declaration: a launchable harness,
/// a model that is one word, an effort it declares. Asks the harness nothing.
pub(crate) fn check(provider: &str, choice: &Choice) -> Result<()> {
    let harness = registry::get(provider)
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
pub(crate) fn arguments(provider: &str, choice: &Choice) -> Result<Vec<String>> {
    check(provider, choice)?;
    if choice.model.is_none() && choice.effort.is_none() {
        return Ok(Vec::new());
    }
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            choice: wire(choice),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The provider's own commands that move a running agent to `choice`'s
/// model, then its effort, as typed; checked as a launch's are.
pub(crate) fn live_commands(provider: &str, choice: &Choice) -> Result<Vec<String>> {
    anyhow::ensure!(
        crate::agents::harness::capabilities(provider).changes_model_live,
        "{provider} cannot change a running agent's model or effort"
    );
    anyhow::ensure!(
        choice.model.is_some() || choice.effort.is_some(),
        "Give a model, an effort, or both"
    );
    // The launch's checks, so a live change takes what a launch takes.
    check(provider, choice)?;
    harness_link::held(provider)?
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
    provider: &str,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<()> {
    harness_link::held(provider)?
        .get()
        .verify_resume(&target(session_id, session_file, cwd))
}

/// The arguments that resume `provider`'s exact conversation, verified first.
pub(crate) fn resume(
    provider: &str,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<Vec<String>> {
    harness_link::held(provider)?
        .get()
        .resume(&target(session_id, session_file, cwd))
}

/// Readies `cwd` for a launch of `provider` there. A harness that cannot be
/// reached fails the launch; one that cannot ready it leaves the launch to
/// ask what it would have answered.
pub(crate) fn prepare(provider: &str, cwd: &str) -> Result<()> {
    let link = harness_link::held(provider)?;
    if let Err(error) = link.get().prepare(std::path::Path::new(cwd)) {
        eprintln!("{provider} could not ready {cwd} for its launch: {error:#}");
    }
    Ok(())
}

/// The arguments that start `provider` under session profile `profile`, from
/// the harness, `profile` checked first.
pub(crate) fn profile_arguments(
    provider: &str,
    profile: &vendetta_protocol::Profile,
) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            profile: Some(profile.clone()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The arguments that give `provider`'s new conversation display name `name`.
pub(crate) fn name_arguments(provider: &str, name: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            name: Some(name.into()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The arguments that give `provider`'s new process the owner's workflows `text`.
pub(crate) fn instructions_arguments(provider: &str, text: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            instructions: Some(text.into()),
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

/// What an agent its manager creates in `project` runs with, each part on
/// its own: what the create names, else the manager's team's for the
/// provider, else the workflows' that apply there (every project's alone
/// with no project).
pub(crate) fn team_choice(
    provider: &str,
    chosen: Choice,
    manager: Option<&Choice>,
    project: Option<&str>,
) -> Choice {
    let manager = manager.cloned().unwrap_or_default();
    let settings = crate::workflows::resolve::team_settings(project.unwrap_or_default());
    Choice {
        model: chosen
            .model
            .or(manager.model)
            .or_else(|| settings.models.get(provider).map(|o| o.value.clone())),
        effort: chosen
            .effort
            .or(manager.effort)
            .or_else(|| settings.efforts.get(provider).map(|o| o.value.clone())),
    }
}

/// The launchable provider `name` names, or the configured default.
pub(crate) fn launchable(name: Option<&str>) -> Result<vendetta_protocol::ProviderId> {
    let Some(name) = name else {
        return settings().default_provider();
    };
    registry::get(name)
        .filter(|harness| harness.capabilities.launchable)
        .map(|harness| harness.id().clone())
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
pub(crate) fn options() -> Result<vendetta_protocol::rpc::agents::LaunchChoices> {
    use vendetta_protocol::rpc::agents::{LaunchChoices, LaunchProvider, TeamChoice};
    let settings = settings();
    let choice =
        |settings: &vendetta_protocol::rpc::workflows::Settings, provider: &str| TeamChoice {
            model: settings.models.get(provider).map(|o| o.value.clone()),
            effort: settings.efforts.get(provider).map(|o| o.value.clone()),
        };
    // What every project's workflows set; `project_teams` where one's differ.
    let team = crate::workflows::resolve::team_settings("");
    let providers: Vec<_> = registry::launchable()
        .filter_map(|registered| {
            let provider = registered.plugin.id();
            let harness = settings.harness(provider).ok()?;
            if !resolves(provider) {
                return None;
            }
            Some(LaunchProvider {
                provider: provider.to_string(),
                models: harness.offered(provider),
                team: choice(&team, provider),
                logins: crate::agents::logins::offered(provider),
            })
        })
        .collect();
    let project_teams = crate::workflows::resolve::scoped_projects()
        .into_iter()
        .filter_map(|project| {
            let there = crate::workflows::resolve::team_settings(&project);
            let differ: BTreeMap<String, TeamChoice> = providers
                .iter()
                .filter_map(|listed| {
                    let choice = choice(&there, &listed.provider);
                    (choice != listed.team).then(|| (listed.provider.clone(), choice))
                })
                .collect();
            (!differ.is_empty()).then_some((project, differ))
        })
        .collect();
    Ok(LaunchChoices {
        project_teams,
        default_provider: settings.default_provider()?.as_str().to_owned(),
        ephemeral_after_ms: crate::agents::auto_delete::ephemeral_after_ms(),
        providers,
        ..LaunchChoices::default()
    })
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
            arguments("fixture", &choice(None, Some("max"))).unwrap(),
            ["--thinking=max"]
        );
        assert!(arguments("fixture", &Choice::default()).unwrap().is_empty());
        for (provider, bad) in [
            ("fixture", choice(None, Some("sideways"))),
            ("fixture", choice(Some("--dangerous"), None)),
            ("fixture", choice(Some("two words"), None)),
            ("fixture", choice(Some(""), None)),
            // An effort another harness declares is refused by one that does not.
            ("strict", choice(None, Some("minimal"))),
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
            live_commands(
                "fixture",
                &choice(Some("anthropic/claude-opus-5-5"), Some("off"))
            )
            .unwrap(),
            ["/switch anthropic/claude-opus-5-5", "/effort off"]
        );
        for (provider, wrong) in [
            ("fixture", choice(None, None)),
            ("fixture", choice(Some("two words"), None)),
            ("fixture", choice(Some("-x"), None)),
            ("opencode", choice(Some("x"), None)),
        ] {
            assert!(
                live_commands(provider, &wrong).is_err(),
                "{provider} {wrong:?}"
            );
        }
    }

    #[test]
    fn resuming_after_a_usage_limit_is_off_unless_configured() {
        assert!(!Settings::default().resume_after_limit);
        let settings: Settings =
            toml::from_str("resume_after_limit = true\ndefault = \"fixture\"\n[fixture]\n")
                .unwrap();
        assert!(settings.resume_after_limit);
        assert!(!settings.restart_stale_when_idle);
        assert_eq!(settings.named().count(), 2, "no harness is named after it");
        let stale: Settings = toml::from_str("restart_stale_when_idle = true").unwrap();
        assert!(stale.restart_stale_when_idle && stale.named().count() == 0);
        assert!(toml::from_str::<Settings>("resume_after_limit = \"yes\"").is_err());
    }

    #[test]
    fn logins_are_configured_per_harness_and_checked_against_what_it_uses() {
        use crate::claude_proxy::Login;
        use vendetta_protocol::LoginProvider;
        let settings: Settings =
            toml::from_str("[fixture]\nlogins = { codex = \"coordinator\" }").unwrap();
        let logins = &settings.harnesses.values().next().unwrap().logins;
        assert_eq!(logins.get(&LoginProvider::Codex), Some(&Login::Coordinator));
        for wrong in [
            "logins = { openai = \"own\" }",
            "logins = { codex = \"theirs\" }",
        ] {
            assert!(
                toml::from_str::<Settings>(&format!("[fixture]\n{wrong}")).is_err(),
                "{wrong}"
            );
        }
        // The fixture harness uses no login: naming one is refused once it is known.
        let error = validate(&settings, &[]).unwrap_err().to_string();
        assert!(error.contains("harnesses.fixture.logins"), "{error}");
    }

    #[test]
    fn models_are_configured_per_provider_and_team_defaults_are_workflows() {
        let settings: Settings =
            toml::from_str("[fixture]\nmodels = [\"anthropic/opus\"]").unwrap();
        assert_eq!(
            settings.harness("fixture").unwrap().models.as_deref(),
            Some(&["anthropic/opus".to_owned()][..])
        );
        assert_eq!(Settings::default().harness("fixture").unwrap().models, None);
        assert!(toml::from_str::<Settings>("[fixture]\nmodels = [\"-x\"]").is_err());
        let moved = toml::from_str::<Settings>("[fixture]\nteam = { effort = \"low\" }")
            .err()
            .unwrap()
            .to_string();
        assert!(
            moved.contains("[workflows.default.team] fixture"),
            "{moved}"
        );
    }

    #[test]
    fn a_team_choice_takes_the_workflows_of_its_project_under_the_managers() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("vendetta-workflow.toml"),
            "vendetta_workflow = 1\nname = \"shop\"\n[team]\nfixture = { model = \"m1\", effort = \"high\" }\n",
        )
        .unwrap();
        let workflows: std::collections::BTreeMap<String, crate::workflows::Configured> =
            toml::from_str(&format!(
                "[shop]\npath = \"{}\"\nprojects = [\"shop\"]\n",
                folder.path().display()
            ))
            .unwrap();
        crate::workflows::configure(&workflows);
        let none = Choice::default();
        let manager = Choice {
            model: None,
            effort: Some("low".into()),
        };
        // In its project, the workflow's, under the manager's own.
        let chosen = team_choice("fixture", none.clone(), Some(&manager), Some("shop"));
        assert_eq!(chosen.model.as_deref(), Some("m1"));
        assert_eq!(chosen.effort.as_deref(), Some("low"));
        // Elsewhere, none of it; the create's own wins over all.
        assert_eq!(
            team_choice("fixture", none.clone(), None, Some("other")),
            none
        );
        let named = Choice {
            model: Some("m2".into()),
            effort: None,
        };
        assert_eq!(
            team_choice("fixture", named, None, Some("shop"))
                .model
                .as_deref(),
            Some("m2")
        );
        crate::workflows::configure(&Default::default());
    }

    fn cwd() -> &'static Path {
        Path::new("/")
    }

    #[test]
    fn host_defaults_ask_for_approval_and_a_sandbox_keeps_yolo() {
        let host = Settings::defaults(false);
        let sandbox = Settings::defaults(true);
        let policy = host.policy("fixture").unwrap();
        assert!(policy.arguments.is_empty());
        assert!(policy.environment.is_empty());
        let policy = sandbox.policy("fixture").unwrap();
        assert_eq!(policy.arguments, ["--approval-mode=yolo"]);
        assert!(policy.environment.is_empty());
        // Tests run on the host.
        assert!(!crate::people::sandboxes::inside::inside());
        assert!(
            Settings::default()
                .policy("fixture")
                .unwrap()
                .arguments
                .is_empty()
        );
    }

    #[test]
    fn unsupported_provider_fails_instead_of_getting_an_empty_policy() {
        assert!(Settings::default().policy("agy").is_err());
    }

    #[test]
    fn a_configured_command_runs_its_program_with_its_leading_arguments() {
        let settings: Settings = toml::from_str(
            "[fixture]\ncommand = [\"/bin/sh\", \"-c\", \"exec agent\"]\nargs = [\"--yolo\"]",
        )
        .unwrap();
        let policy = settings.policy("fixture").unwrap();
        let program = settings.program("fixture", cwd()).unwrap();
        assert_eq!(program, ["/bin/sh", "-c", "exec agent"]);
        let mut command = Vec::new();
        policy.append_command(&mut command, &program, Some("MARK=1"));
        assert_eq!(
            command,
            [
                "env",
                "--",
                "MARK=1",
                "/bin/sh",
                "-c",
                "exec agent",
                "--yolo"
            ]
        );
        assert_eq!(
            settings.commands(),
            BTreeMap::from([(
                "fixture".to_owned(),
                vec![
                    "/bin/sh".to_owned(),
                    "-c".to_owned(),
                    "exec agent".to_owned()
                ]
            )])
        );
        assert_eq!(settings.configured_program("fixture"), Some("/bin/sh"));
        // A name is found on PATH as the harness's own id is; `sh` is on every PATH.
        let named: Settings = toml::from_str("[fixture]\ncommand = [\"sh\"]").unwrap();
        let program = &named.program("fixture", cwd()).unwrap()[0];
        assert!(
            Path::new(program).is_absolute() && program.ends_with("/sh"),
            "{program}"
        );
        // One that is not found leaves the harness unlaunchable, saying why.
        let missing: Settings =
            toml::from_str("[fixture]\ncommand = [\"vendetta-no-such-program\"]").unwrap();
        let error = missing.program("fixture", cwd()).unwrap_err();
        assert!(
            format!("{error:#}").contains("harnesses.fixture.command"),
            "{error:#}"
        );
        assert!(!program_resolves("/nonexistent/agent", cwd()));
        assert!(Settings::default().commands().is_empty());
        for bad in [
            "[fixture]\ncommand = []",
            "[fixture]\ncommand = [\"\"]",
            "[fixture]\ncommand = [\"bin/agent\"]",
            "[fixture]\ncommand = [\"agent\", \"a\\u0000b\"]",
            "[fixture]\ncommand = \"agent\"",
        ] {
            assert!(toml::from_str::<Settings>(bad).is_err(), "{bad}");
        }
    }
}
