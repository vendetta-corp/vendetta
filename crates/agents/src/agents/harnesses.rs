//! Process-local overrides for managed native launches, never running agents,
//! and what a launch asks its harness for: the flags of a model, an effort,
//! a profile, or a name, a sandbox's unattended start, live model commands,
//! and the models its picker offers.
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use vendetta_harness::wire::{LaunchRequest, ModelsRequest, OfferedModel};

use crate::agents::harness_link;
use vendetta_base::harnesses as registry;
use vendetta_base::settings::harnesses::launchable_ids;
use vendetta_base::settings::harnesses::{Harness, Settings};
use vendetta_harness::valid_model;

pub use vendetta_protocol::rpc::launch::Choice;

/// How long the models a harness's picker offers are kept.
const MODELS_KEPT: Duration = Duration::from_secs(60);

/// What a harness offered last, asked as `request` says.
#[derive(Default)]
struct Offered {
    request: ModelsRequest,
    models: Vec<OfferedModel>,
    read: Option<Instant>,
    /// The renewed list is being taken for the next ask.
    taking: bool,
}

/// Each provider's [`Offered`].
#[derive(Default)]
struct Lists(Mutex<BTreeMap<String, Offered>>);

/// Asks a harness for its models: one that must run now, or for the renewed
/// list, once it does.
type Ask = fn(&str, &ModelsRequest) -> Result<Vec<OfferedModel>>;

/// The models offered when creating an agent: the configured ones, shown
/// by their ids, else what the provider's own picker offers an agent on the
/// login it starts on, by name, asked at most once a minute.
fn offered(harness: &Harness, provider: &str) -> Vec<OfferedModel> {
    vendetta_instance::instance_local! {
        static LISTS: Arc<Lists> = Arc::default();
    }
    if let Some(models) = &harness.models {
        return models.iter().map(OfferedModel::named_by_id).collect();
    }
    let request = models_request(harness, provider);
    // A plugin that runs only while asked for is asked for, not waited on.
    let waiting = !crate::agents::harness_plugins::running(provider)
        && crate::agents::harness_plugins::wake(provider);
    LISTS.offered(provider, request, waiting, |provider, request| {
        let link = if request.renewed {
            harness_link::held(provider)
        } else {
            harness_link::link(provider)
        };
        link?.get().models(request)
    })
}

impl Lists {
    /// What `provider` offers as far as it is known, at once: what `ask`
    /// answers now, or while its plugin is `waiting` to run what it offered
    /// last. Behind the answer the list is taken again once the plugin runs
    /// and has renewed it, so the next ask gets that one.
    fn offered(
        self: &Arc<Self>,
        provider: &str,
        request: ModelsRequest,
        waiting: bool,
        ask: Ask,
    ) -> Vec<OfferedModel> {
        let known = {
            let mut lists = self.0.lock().unwrap();
            let list = lists.entry(provider.to_owned()).or_default();
            // Another login's, or another configuration's, are not shown.
            if list.request != request {
                *list = Offered {
                    request: request.clone(),
                    ..Offered::default()
                };
            }
            let kept = vendetta_protocol::timer("MODELS_KEPT", MODELS_KEPT);
            if list.read.is_some_and(|read| read.elapsed() < kept) {
                return list.models.clone();
            }
            list.models.clone()
        };
        let models = if waiting {
            known
        } else {
            match ask(provider, &request) {
                Ok(models) => models,
                Err(_) => return known,
            }
        };
        let mut lists = self.0.lock().unwrap();
        if let Some(list) = lists.get_mut(provider)
            && list.request == request
        {
            list.models = models.clone();
            list.read = (!waiting).then(Instant::now);
            if !list.taking {
                list.taking = self.clone().take_renewed(provider.to_owned(), request, ask);
            }
        }
        models
    }

    /// Whether a thread now takes `provider`'s list once it is renewed.
    fn take_renewed(self: Arc<Self>, provider: String, request: ModelsRequest, ask: Ask) -> bool {
        vendetta_instance::Builder::new()
            .name("models-renewed".into())
            .spawn(move || {
                let renewed = ModelsRequest {
                    renewed: true,
                    ..request.clone()
                };
                let models = ask(&provider, &renewed);
                let mut lists = self.0.lock().unwrap();
                if let Some(list) = lists.get_mut(&provider)
                    && list.request == request
                {
                    list.taking = false;
                    if let Ok(models) = models {
                        list.models = models;
                        list.read = Some(Instant::now());
                    }
                }
            })
            .is_ok()
    }
}

/// How an agent of `provider` that names no login starts now, which says whose
/// models its picker lists: its login's environment, then its configured one,
/// which wins as in a launch.
fn models_request(harness: &Harness, provider: &str) -> ModelsRequest {
    request_with(
        harness,
        provider,
        &crate::agents::logins::defaults(provider),
    )
}

/// [`models_request`], of an agent that starts on `logins`.
pub(super) fn request_with(
    harness: &Harness,
    provider: &str,
    logins: &vendetta_base::logins::Logins,
) -> ModelsRequest {
    let above = crate::agents::above::above();
    let mut environment = above.models_environment(provider, logins);
    environment.extend(harness.environment.iter().cloned());
    ModelsRequest {
        environment,
        arguments: above.launch_arguments(provider, logins),
        program: settings()
            .program(provider, Path::new("/"))
            .unwrap_or_default(),
        renewed: false,
    }
}

/// Whether an agent of `provider` on `logins` has a login of this host's own;
/// none when its harness can't tell or does not answer. The harness is asked
/// again only once a file it read this from changed.
pub fn signed_in(provider: &str, logins: &vendetta_base::logins::Logins) -> Option<bool> {
    type Stamps = Vec<Option<(std::time::SystemTime, u64)>>;
    vendetta_instance::instance_local! {
        static KNOWN: Mutex<HashMap<String, (ModelsRequest, vendetta_harness::wire::SignIn, Stamps)>> =
            Mutex::default();
    }
    let stamps = |files: &[PathBuf]| -> Stamps {
        let stamp = |file: &PathBuf| {
            let read = std::fs::metadata(file).ok()?;
            Some((read.modified().ok()?, read.len()))
        };
        files.iter().map(stamp).collect()
    };
    let harness = settings().harness(provider).ok()?.into_owned();
    let request = request_with(&harness, provider, logins);
    let known = KNOWN.lock().unwrap().get(provider).cloned();
    if let Some((of, answer, then)) = known
        && of == request
        && then == stamps(&answer.files)
    {
        return answer.signed_in;
    }
    let ask = || harness_link::held(provider)?.get().sign_in(&request);
    let files = ask().ok()?.files;
    // Read again behind the stamps, so that a change meanwhile shows in them.
    let read = stamps(&files);
    let answer = ask().ok()?;
    let signed_in = answer.signed_in;
    let known = (request, answer, read);
    KNOWN.lock().unwrap().insert(provider.to_owned(), known);
    signed_in
}

/// The configuration's literal argv and environment assignments for a
/// launch, with a sandbox's unattended start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPolicy {
    pub arguments: Vec<String>,
    pub environment: Vec<String>,
}

/// What a launch reads of `[harnesses]`, beside what it configures: which
/// harnesses launch, and what their own plugins add.
pub trait Launch {
    /// The configured default, else the first launchable harness, waited for
    /// while the harness plugins declare theirs (`harness_link::first_launchable`).
    fn default_provider(&self) -> Result<vendetta_protocol::ProviderId>;
    /// Launchable `provider`'s configuration, its own or the default.
    fn harness(&self, provider: &str) -> Result<std::borrow::Cow<'_, Harness>>;
    /// The argv that starts `provider`'s agents in `cwd`: its configured
    /// command, else its id, the program found on `PATH` unless absolute.
    fn program(&self, provider: &str, cwd: &Path) -> Result<Vec<String>>;
    fn policy(&self, provider: &str) -> Result<LaunchPolicy>;
}

impl Launch for Settings {
    fn default_provider(&self) -> Result<vendetta_protocol::ProviderId> {
        match &self.default {
            Some(default) => Ok(default.clone()),
            None => {
                let first = crate::agents::harness_link::first_launchable()?;
                Ok(ready_default(
                    first,
                    vendetta_base::harnesses::launchable().map(|harness| harness.id().clone()),
                    |id| {
                        crate::agents::above::installed()
                            .is_none_or(|above| above.default_ready(id))
                    },
                ))
            }
        }
    }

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

    fn program(&self, provider: &str, cwd: &Path) -> Result<Vec<String>> {
        let harness = self.harness(provider)?;
        let Some(command) = &harness.command else {
            let found = vendetta_harness::find_executable(provider, cwd)
                .map_err(|_| anyhow::anyhow!(not_found(provider, provider)))?;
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

    fn policy(&self, provider: &str) -> Result<LaunchPolicy> {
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
    /// This policy for a launch of `provider` whose own arguments are `own`:
    /// a model or an effort picked for it stands in for the configured one.
    pub(super) fn beside(mut self, provider: &str, own: &[String]) -> Result<Self> {
        if !own.is_empty() && !self.arguments.is_empty() {
            let flags = crate::agents::launch::flags::ChoiceFlags::of(provider)?;
            let configured = flags.clone().fitting(provider, self.arguments, own)?;
            self.arguments = flags.beside(&configured, own);
        }
        Ok(self)
    }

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

vendetta_instance::instance_local! {
    static CONFIGURATION: vendetta_base::config::Live<Settings> = vendetta_base::config::Live::new();
}
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Configure from the selected config before starting workers or controls,
/// and again when the worker reloads it. The commands harnesses run through
/// identify their agents: in discovery, and for their hooks and helpers,
/// which read them from the state folder.
pub fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
    let commands = settings.commands();
    if let Err(error) = vendetta_harness::detect::write_programs(
        &vendetta_protocol_rt::state_directory(),
        &commands,
    ) {
        eprintln!("Could not keep the harnesses' commands for their hooks: {error:#}");
    }
    registry::commands(commands);
    // Which harnesses launch may have changed with them.
    crate::agents::harness_plugins::changed();
}

/// Configures anew when the config now says otherwise: a process that lives
/// long beside the worker, as the scheduler, before it launches an agent. A
/// config that doesn't read changes nothing.
pub fn reread() {
    match vendetta_base::config::load_current() {
        Ok(config) if config.harnesses != *settings() => configure(&config.harnesses),
        Ok(_) => {}
        Err(error) => {
            eprintln!("The config doesn't read, its harnesses stay as they were: {error:#}")
        }
    }
}

/// `[harnesses] resume_after_limit`, as the worker last read it.
pub fn resume_after_limit() -> bool {
    settings().resume_after_limit
}

/// `[harnesses] restart_stale_when_idle`, as the worker last read it.
pub fn restart_stale_when_idle() -> bool {
    settings().restart_stale_when_idle
}

/// With no `[harnesses] default`: the first launchable harness, unless it
/// would not start (a sandbox, or a person's sandboxes, without its login),
/// then Claude if it would, else the first that would; none would, the first.
fn ready_default(
    first: vendetta_protocol::ProviderId,
    launchable: impl Iterator<Item = vendetta_protocol::ProviderId>,
    ready: impl Fn(&str) -> bool,
) -> vendetta_protocol::ProviderId {
    if ready(first.as_str()) {
        return first;
    }
    let ready: Vec<_> = launchable.filter(|id| ready(id.as_str())).collect();
    ready
        .iter()
        .find(|id| id.as_str() == "claude")
        .or(ready.first())
        .cloned()
        .unwrap_or(first)
}

pub fn default_provider() -> Result<vendetta_protocol::ProviderId> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).default_provider()
}

/// What a launch of `provider` adds: its arguments and environment.
pub fn policy(provider: &str) -> Result<LaunchPolicy> {
    settings().policy(provider)
}

/// The argv that starts `provider`'s agents in `cwd`, its program resolved.
pub fn program(provider: &str, cwd: &Path) -> Result<Vec<String>> {
    settings().program(provider, cwd)
}

/// Whether `[harnesses.ID] command` names `provider`'s program.
pub fn configured(provider: &str) -> bool {
    settings().configured_program(provider).is_some()
}

/// Whether `provider`'s program resolves, as a launch from the worker's
/// folder would find it.
pub fn resolves(provider: &str) -> bool {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    settings().program(provider, &cwd).is_ok()
}

/// The program harness `id` runs through, when a launch from the worker's folder
/// would not find it. The harness need not have declared itself.
pub fn unfound(id: &str) -> Option<String> {
    let program = settings().configured_program(id).unwrap_or(id);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    (!program_resolves(program, &cwd)).then(|| program.to_owned())
}

/// That the worker does not find `program`, which harness `id` runs through, and
/// what to set.
fn not_found(id: &str, program: &str) -> String {
    format!(
        "{}: set [harnesses.{id}] command to its full path",
        lacks(id, program)
    )
}

/// That the worker does not find `program`, which harness `id` runs through.
pub fn lacks(id: &str, program: &str) -> String {
    let how = if Path::new(program).is_absolute() {
        "is not an executable file"
    } else {
        "is not on the worker's PATH"
    };
    format!("{id}'s program {program} {how}")
}

/// Why no agent of `provider`, which names no launchable harness, starts.
pub fn unsupported(provider: &str) -> anyhow::Error {
    let unknown = || anyhow::anyhow!("Unsupported provider");
    if vendetta_protocol::ProviderId::new(provider).is_err() || registry::get(provider).is_some() {
        return unknown();
    }
    let Ok(config) = vendetta_base::config::load_current() else {
        return unknown();
    };
    let plugin = format!("harness-{provider}");
    if vendetta_plugins::harness_plugins_off(&config.plugins).contains(&plugin) {
        return anyhow::anyhow!(
            "{provider}'s plugin is off: turn it on with `vendetta plugin enable {plugin}`"
        );
    }
    if !vendetta_plugins::harness_plugin_names(&config.plugins).contains(&plugin) {
        return unknown();
    }
    match unfound(provider) {
        Some(program) => anyhow::anyhow!(not_found(provider, &program)),
        None => anyhow::anyhow!(
            "{provider}'s plugin {plugin} has not declared it yet: try again, or see `vendetta status`"
        ),
    }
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
pub fn program_resolves(program: &str, cwd: &Path) -> bool {
    resolve(program, cwd).is_ok()
}

fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub(super) fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// `[harnesses.PROVIDER] logins` as configured.
pub(crate) fn configured_logins(provider: &str) -> vendetta_base::logins::Logins {
    settings()
        .harnesses
        .get(provider)
        .map(|harness| harness.logins.clone())
        .unwrap_or_default()
}

/// `[harnesses.PROVIDER] login` as configured.
pub(crate) fn configured_login(provider: &str) -> Option<vendetta_protocol::LoginProvider> {
    settings().harnesses.get(provider)?.login
}

/// `choice` checked against `provider`'s declaration: a launchable harness,
/// a model that is one word, an effort it declares. Asks the harness nothing.
pub fn check(provider: &str, choice: &Choice) -> Result<()> {
    let harness = registry::get(provider)
        .filter(|harness| harness.capabilities.launchable)
        .ok_or_else(|| anyhow::anyhow!("Unsupported launch provider: {provider}"))?;
    if let Some(model) = &choice.model {
        if let Some(refusal) = &harness.declaration.refusals.model {
            anyhow::bail!("{refusal}");
        }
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
pub fn arguments(provider: &str, choice: &Choice) -> Result<Vec<String>> {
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

/// Whether `provider` starts `model` at `effort`: false only where it takes
/// each and refuses the two together.
pub(super) fn takes(provider: &str, model: &str, effort: &str) -> bool {
    let taken = |model: Option<&str>, effort: Option<&str>| {
        let choice = Choice {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        };
        arguments(provider, &choice).is_ok()
    };
    taken(Some(model), Some(effort)) || !(taken(Some(model), None) && taken(None, Some(effort)))
}

/// Whether `model`, as `provider` lists it or else starts it, takes `effort`.
fn fits(provider: &str, model: &str, effort: &str) -> bool {
    let listed = settings()
        .harness(provider)
        .map(|harness| offered(&harness, provider))
        .unwrap_or_default();
    let own = listed.into_iter().find(|listed| listed.id == model);
    match own.and_then(|listed| listed.efforts) {
        Some(efforts) => efforts.iter().any(|own| own == effort),
        None => takes(provider, model, effort),
    }
}

/// `choice` as it can start here: without a model whose login is not here, and
/// without an effort its model does not take.
pub fn fitting(provider: &str, mut choice: Choice) -> Choice {
    let Some(model) = &choice.model else {
        return choice;
    };
    let several = crate::agents::logins::uses(provider).len() > 1;
    if several && let Ok(harness) = settings().harness(provider) {
        let listed = offered(&harness, provider);
        if lacks_login(model, listed.iter().map(|listed| listed.id.as_str())) {
            return Choice::default();
        }
    }
    if let Some(effort) = &choice.effort
        && !fits(provider, model, effort)
    {
        choice.effort = None;
    }
    choice
}

/// Whether none of the models `listed` here is of the provider that the
/// `PROVIDER/ID` `model` names.
fn lacks_login<'a>(model: &str, listed: impl IntoIterator<Item = &'a str>) -> bool {
    let of = |id: &'a str| id.split_once('/').map(|(provider, _)| provider);
    let mut listed = listed.into_iter().filter_map(of).peekable();
    model
        .split_once('/')
        .is_some_and(|(named, _)| listed.peek().is_some() && listed.all(|of| of != named))
}

/// The first model and the first effort that `layers` name, what the create
/// names first. An effort from above the model holds over one the model's id
/// names. An inherited one the model doesn't take is left out; the create's
/// own stays, for the harness to refuse.
pub fn joined(provider: &str, layers: &[Choice]) -> Choice {
    let first = |part: fn(&Choice) -> &Option<String>| {
        let mut named = layers.iter().enumerate();
        named.find_map(|(at, layer)| Some((at, part(layer).clone()?)))
    };
    let model = first(|layer| &layer.model);
    let effort = first(|layer| &layer.effort);
    let (Some((of, model)), Some((from, effort))) = (&model, &effort) else {
        return Choice {
            model: model.map(|(_, model)| model),
            effort: effort.map(|(_, effort)| effort),
        };
    };
    let choice = |model: &str, effort: Option<&String>| Choice {
        model: Some(model.to_owned()),
        effort: effort.cloned(),
    };
    if (*of, *from) == (0, 0) || fits(provider, model, effort) {
        return choice(model, Some(effort));
    }
    let apart = (from < of)
        .then(|| crate::agents::launch::flags::model_apart(provider, model).ok()?)
        .flatten()
        .filter(|apart| apart != model && fits(provider, apart, effort));
    match apart {
        Some(apart) => choice(&apart, Some(effort)),
        None => choice(model, (*from == 0).then_some(effort)),
    }
}

/// The provider's own commands that move a running agent to `choice`'s
/// model, then its effort, as typed; checked as a launch's are.
pub fn live_commands(provider: &str, choice: &Choice) -> Result<Vec<String>> {
    anyhow::ensure!(
        crate::agents::harness::capabilities(provider).changes_model_live
            || crate::agents::harness::capabilities(provider).headless,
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

/// That `cwd` is the folder the conversation lives in, for a harness that resumes it only there.
fn lives_in(provider: &str, session_id: &str, session_file: &str, cwd: &str) -> Result<()> {
    if !crate::agents::harness::capabilities(provider).transcript_cwd {
        return Ok(());
    }
    let file = std::path::Path::new(session_file);
    let found = crate::agents::harness::sessions::locate(provider, session_id, Some(file))?;
    anyhow::ensure!(
        found.is_some_and(|found| found.cwd == cwd),
        "The saved working directory is not the one this conversation lives in"
    );
    Ok(())
}

/// Whether `provider`'s saved conversation still holds `session_id`, in its
/// saved working directory, to resume.
pub fn verify_resume(
    provider: &str,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<()> {
    super::homes::ensure_here(&vendetta_protocol::logged_key(provider, session_id))?;
    harness_link::held(provider)?
        .get()
        .verify_resume(&target(session_id, session_file, cwd))?;
    lives_in(provider, session_id, session_file, cwd)
}

/// The arguments that resume `provider`'s exact conversation, verified first.
pub fn resume(
    provider: &str,
    session_id: &str,
    session_file: &str,
    cwd: &str,
) -> Result<Vec<String>> {
    super::homes::ensure_here(&vendetta_protocol::logged_key(provider, session_id))?;
    let arguments =
        harness_link::held(provider)?
            .get()
            .resume(&target(session_id, session_file, cwd))?;
    lives_in(provider, session_id, session_file, cwd)?;
    Ok(arguments)
}

/// Readies `cwd` for a launch of `provider` there. A harness that cannot be
/// reached fails the launch; one that cannot ready it leaves the launch to
/// ask what it would have answered.
pub fn prepare(provider: &str, cwd: &str) -> Result<()> {
    let link = harness_link::held(provider)?;
    if let Err(error) = link.get().prepare(std::path::Path::new(cwd)) {
        eprintln!("{provider} could not ready {cwd} for its launch: {error:#}");
    }
    Ok(())
}

/// The arguments that start `provider` under session profile `profile`, from
/// the harness, `profile` checked first.
pub fn profile_arguments(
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
pub fn name_arguments(provider: &str, name: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            name: Some(name.into()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The arguments that give `provider`'s new conversation the id `session`.
pub fn session_arguments(provider: &str, session: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            session: Some(session.into()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// The arguments that give `provider`'s new process the owner's workflows `text`.
pub fn instructions_arguments(provider: &str, text: &str) -> Result<Vec<String>> {
    Ok(harness_link::held(provider)?
        .get()
        .launch(&LaunchRequest {
            instructions: Some(text.into()),
            ..LaunchRequest::default()
        })?
        .arguments)
}

/// `choice` as a harness takes it.
pub fn wire(choice: &Choice) -> vendetta_harness::wire::Choice {
    vendetta_harness::wire::Choice {
        model: choice.model.clone(),
        effort: choice.effort.clone(),
    }
}

/// The model a start of `provider` on login `pick` runs: `chosen`, else, for
/// a harness that runs on several logins, the first its picker offers on
/// that login and source, which is its default there (omp's
/// `anthropic/…`, `openai-codex/…`, `google-…/…`). None leaves the harness's
/// own default: a pick of its own login (`native`), a harness on one login,
/// or a picker that offers none on it.
pub fn login_model(
    provider: &str,
    pick: Option<vendetta_protocol::rpc::ui::AgentLogin>,
    chosen: Option<&str>,
) -> Option<String> {
    if let Some(chosen) = chosen {
        return Some(chosen.to_owned());
    }
    let pick = pick.filter(|pick| pick.provider != vendetta_protocol::LoginProvider::Native)?;
    if crate::agents::logins::uses(provider).len() < 2 {
        return None;
    }
    let harness = settings().harness(provider).ok()?;
    first_on(&offered(&harness, provider), pick)
}

/// The login `model` runs on, for a harness that runs on several.
pub fn model_login(provider: &str, model: &str) -> Option<vendetta_protocol::LoginProvider> {
    if crate::agents::logins::uses(provider).len() < 2 {
        return None;
    }
    let harness = settings().harness(provider).ok()?;
    let listed = offered(&harness, provider);
    listed.into_iter().find(|listed| listed.id == model)?.login
}

/// The first of `models` on `pick`'s login that its source has.
fn first_on(
    models: &[vendetta_harness::wire::OfferedModel],
    pick: vendetta_protocol::rpc::ui::AgentLogin,
) -> Option<String> {
    models
        .iter()
        .find(|model| {
            model.login == Some(pick.provider)
                && model.source.is_none_or(|source| source == pick.source)
        })
        .map(|model| model.id.clone())
}

/// What an agent its manager creates in `project` runs with, [`joined`]:
/// what the create and its role name, `chosen`, else the manager's team's for
/// the provider, else the workflows' that apply there (every project's alone
/// with no project).
pub fn team_choice(
    provider: &str,
    chosen: &[Choice],
    manager: Option<&Choice>,
    project: Option<&str>,
) -> Choice {
    let settings = crate::agents::above::above().team_settings(project.unwrap_or_default());
    let workflows = Choice {
        model: settings.models.get(provider).map(|o| o.value.clone()),
        effort: settings.efforts.get(provider).map(|o| o.value.clone()),
    };
    let manager = manager.cloned().unwrap_or_default();
    joined(provider, &[chosen, &[manager, workflows]].concat())
}

/// Whether `[harnesses.PROVIDER]` defaults new launches of `provider` to headless
/// (without a terminal).
pub fn default_headless(provider: &str) -> bool {
    settings()
        .harnesses
        .get(provider)
        .is_some_and(|harness| harness.headless)
}

/// The launchable provider `name` names, or the configured default.
pub fn launchable(name: Option<&str>) -> Result<vendetta_protocol::ProviderId> {
    let Some(name) = name else {
        return settings().default_provider();
    };
    registry::get(name)
        .filter(|harness| harness.capabilities.launchable)
        .map(|harness| harness.id().clone())
        .ok_or_else(|| anyhow::anyhow!("provider must be one of {}", launchable_ids()))
}

/// `models` with the login each runs on: what the harness said, else, for a
/// harness running on one login, that one.
fn tagged(
    mut models: Vec<vendetta_protocol::relayed::OfferedModel>,
    provider: &str,
) -> Vec<vendetta_protocol::relayed::OfferedModel> {
    if let [only] = crate::agents::logins::uses(provider).as_slice() {
        for model in models.iter_mut().filter(|model| model.login.is_none()) {
            model.login = Some(*only);
        }
    }
    models
}

/// What a creating client offers: the default provider, and each launchable
/// provider's suggested models and what its manager's agents use.
pub fn options() -> Result<vendetta_protocol::rpc::agents::LaunchChoices> {
    use vendetta_protocol::rpc::agents::{LaunchChoices, LaunchProvider, TeamChoice};
    let settings = settings();
    let choice =
        |settings: &vendetta_protocol::rpc::workflows::Settings, provider: &str| TeamChoice {
            model: settings.models.get(provider).map(|o| o.value.clone()),
            effort: settings.efforts.get(provider).map(|o| o.value.clone()),
        };
    // What every project's workflows set; `project_teams` where one's differ.
    let team = crate::agents::above::above().team_settings("");
    let providers: Vec<_> = registry::launchable()
        .filter_map(|registered| {
            let provider = registered.plugin.id();
            let harness = settings.harness(provider).ok()?;
            if !resolves(provider) {
                return None;
            }
            let (logins, default_login) = crate::agents::logins::offered(provider);
            Some(LaunchProvider {
                provider: provider.to_string(),
                models: tagged(offered(&harness, provider), provider),
                team: choice(&team, provider),
                logins,
                default_login,
            })
        })
        .collect();
    let defaults: BTreeMap<_, _> = providers
        .iter()
        .filter_map(|listed| {
            let known = crate::agents::start_defaults::known(&listed.provider, &listed.logins)?;
            Some((listed.provider.clone(), known))
        })
        .collect();
    let project_teams = crate::agents::above::above()
        .scoped_projects()
        .into_iter()
        .filter_map(|project| {
            let there = crate::agents::above::above().team_settings(&project);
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
    let host_headless: BTreeMap<String, bool> = registry::launchable()
        .filter_map(|registered| {
            let provider = registered.plugin.id();
            if !registered.capabilities.headless || !resolves(provider) {
                return None;
            }
            let harness = settings.harness(provider).ok()?;
            Some((provider.to_string(), harness.headless))
        })
        .collect();
    let mut headless = BTreeMap::new();
    if !host_headless.is_empty() {
        headless.insert(
            vendetta_protocol::rpc::projects::HOST.to_owned(),
            host_headless,
        );
    }
    Ok(LaunchChoices {
        project_teams,
        default_provider: settings.default_provider()?.as_str().to_owned(),
        ephemeral_after_ms: crate::agents::auto_delete::ephemeral_after_ms(),
        providers,
        headless,
        defaults: BTreeMap::from([(vendetta_protocol::rpc::projects::HOST.to_owned(), defaults)]),
        ..LaunchChoices::default()
    })
}

#[cfg(test)]
mod tests {
    /// A start on Auto names the model most computers start with: one whose
    /// login is not here is left to this computer.
    #[test]
    fn a_model_of_a_login_this_computer_lacks_is_told_from_one_it_does_not_list() {
        let here = ["openai-codex/gpt", "zai/glm"];
        assert!(lacks_login("anthropic/opus", here));
        // Another of the login's may be typed.
        assert!(!lacks_login("zai/glm-next", here));
        // No provider named, or no list to tell by.
        assert!(!lacks_login("opus", here));
        assert!(!lacks_login("anthropic/opus", []));
    }

    /// A person's Master and chats name no harness: in a sandbox without a
    /// ChatGPT login the default is never Codex, which it would refuse (#528).
    #[test]
    fn the_default_skips_a_harness_whose_launch_is_refused() {
        let id = |name: &str| vendetta_protocol::ProviderId::new(name).unwrap();
        let all = || [id("codex"), id("omp"), id("claude")].into_iter();
        assert_eq!(ready_default(id("codex"), all(), |p| p == "omp"), id("omp"));
        assert_eq!(
            ready_default(id("codex"), all(), |p| p != "codex"),
            id("claude")
        );
        assert_eq!(ready_default(id("codex"), all(), |_| true), id("codex"));
        assert_eq!(ready_default(id("codex"), all(), |_| false), id("codex"));
    }
    use super::*;
    use vendetta_base::config::Config;

    /// A sleeping plugin's old list is answered at once, a running one's as it
    /// is, and the next ask gets the renewed one, whichever it was.
    #[test]
    fn the_ask_after_a_renewal_gets_the_renewed_list() {
        static RENEWS: Mutex<Option<std::sync::mpsc::Receiver<&'static str>>> = Mutex::new(None);
        fn ask(provider: &str, request: &ModelsRequest) -> Result<Vec<OfferedModel>> {
            assert_eq!(provider, "codex");
            let id = if request.renewed {
                RENEWS.lock().unwrap().as_ref().unwrap().recv()?
            } else {
                "old"
            };
            anyhow::ensure!(id != "offline");
            Ok(vec![OfferedModel::named_by_id(id)])
        }
        let (renew, renews) = std::sync::mpsc::channel();
        *RENEWS.lock().unwrap() = Some(renews);
        let lists = Arc::new(Lists::default());
        let request = |login: &str| ModelsRequest {
            environment: vec![login.to_owned()],
            ..ModelsRequest::default()
        };
        let offered = |login: &str, waiting| -> Vec<String> {
            let models = lists.offered("codex", request(login), waiting, ask);
            models.into_iter().map(|model| model.id).collect()
        };
        let taken = || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while lists.0.lock().unwrap()["codex"].taking {
                assert!(Instant::now() < deadline, "never taken");
                std::thread::yield_now();
            }
        };
        let quiet = || {
            let long_ago = Instant::now().checked_sub(MODELS_KEPT * 2).unwrap();
            lists.0.lock().unwrap().get_mut("codex").unwrap().read = Some(long_ago);
        };
        // Its plugin runs: the list it has, then the renewed one.
        assert_eq!(offered("a", false), ["old"]);
        renew.send("new").unwrap();
        taken();
        assert_eq!(offered("a", false), ["new"]);
        // Hours later its plugin sleeps: what is known, then the renewed one.
        quiet();
        assert_eq!(offered("a", true), ["new"]);
        assert_eq!(offered("a", true), ["new"], "it waits for no renewal");
        renew.send("newer").unwrap();
        taken();
        assert_eq!(offered("a", true), ["newer"]);
        // One that failed keeps it.
        quiet();
        assert_eq!(offered("a", true), ["newer"]);
        renew.send("offline").unwrap();
        taken();
        assert_eq!(offered("a", true), ["newer"]);
        renew.send("newest").unwrap();
        taken();
        // Another login never sees it, nor a list still being taken for it.
        quiet();
        assert_eq!(offered("a", true), ["newest"]);
        assert_eq!(offered("b", true), [""; 0]);
        renew.send("one's").unwrap();
        renew.send("one's").unwrap();
        taken();
        assert_eq!(offered("b", true), ["one's"]);
    }

    #[test]
    fn a_pick_runs_its_logins_first_model_from_its_source() {
        use vendetta_protocol::LoginProvider::{Claude, Codex, Google};
        use vendetta_protocol::rpc::ui::{AgentLogin, LoginSource};
        let model = |id: &str, login, source| vendetta_harness::wire::OfferedModel {
            id: id.into(),
            name: id.into(),
            login: Some(login),
            source,
            efforts: None,
        };
        let models = [
            model("anthropic/opus", Claude, Some(LoginSource::Own)),
            model("anthropic/sonnet", Claude, None),
            model("openai-codex/gpt", Codex, None),
        ];
        let pick = |provider, source| AgentLogin { provider, source };
        assert_eq!(
            first_on(&models, pick(Claude, LoginSource::Own)).as_deref(),
            Some("anthropic/opus")
        );
        assert_eq!(
            first_on(&models, pick(Claude, LoginSource::Coordinator)).as_deref(),
            Some("anthropic/sonnet")
        );
        assert_eq!(
            first_on(&models, pick(Codex, LoginSource::Own)).as_deref(),
            Some("openai-codex/gpt")
        );
        assert_eq!(first_on(&models, pick(Google, LoginSource::Own)), None);
        assert_eq!(
            login_model(
                "no-such-harness",
                Some(pick(Claude, LoginSource::Own)),
                Some("x/y")
            )
            .as_deref(),
            Some("x/y")
        );
        assert_eq!(
            login_model(
                "no-such-harness",
                Some(pick(Claude, LoginSource::Own)),
                None
            ),
            None
        );
    }

    fn parse(source: &str) -> Result<Config> {
        Config::parse(source, std::path::Path::new("config.toml"))
    }

    #[test]
    fn harness_defaults_ask_and_yolo_is_opt_in_per_provider() {
        vendetta_layers_testing::serve();
        let providers = [("fixture", "args = [\"--approval-mode=yolo\"]")];
        for source in ["", "[harnesses]", "[harnesses.fixture]"] {
            let config: Config = toml::from_str(source).unwrap();
            for (provider, _) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                assert!(policy.arguments.is_empty(), "{provider}");
                assert!(policy.environment.is_empty(), "{provider}");
            }
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        for (chosen, yolo) in providers {
            std::fs::write(file.path(), format!("[harnesses.{chosen}]\n{yolo}")).unwrap();
            let config = Config::load(Some(file.path().into())).unwrap();
            for (provider, _) in providers {
                let policy = config.harnesses.policy(provider).unwrap();
                assert_eq!(
                    !policy.arguments.is_empty() || !policy.environment.is_empty(),
                    provider == chosen,
                    "{chosen}: {provider}"
                );
            }
        }
    }

    #[test]
    fn harness_default_is_the_first_launchable_and_configurable() {
        vendetta_layers_testing::serve();
        let config: Config = toml::from_str("").unwrap();
        let mut launchable = vendetta_base::harnesses::launchable();
        assert_eq!(
            config.harnesses.default_provider().unwrap(),
            launchable.next().unwrap().id().as_str()
        );
        for harness in vendetta_base::harnesses::launchable() {
            let id = harness.id();
            let config = parse(&format!("[harnesses]\ndefault = \"{id}\"")).unwrap();
            assert_eq!(config.harnesses.default_provider().unwrap(), id.as_str());
        }
    }

    #[test]
    fn harness_unknown_fields_and_invalid_types_are_rejected() {
        vendetta_layers_testing::serve();
        for source in [
            "[harnesses]\ndefault = \"Claude\"",
            "[harnesses.unknown]\nargs = []",
            "[harnesses]\nargs = []",
            "[harnesses.fixture]\nargs = '--verbose'",
            "[harnesses.fixture]\nargs = [1]",
            "[harnesses.codex]\nenv = []",
            "[harnesses.codex]\nenv = { KEY = false }",
            "[harnesses.fixture]\nteam = { effort = 'sideways' }",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
        // Unknown keys on a harness table are ignored rather than failing load.
        for source in [
            "[harnesses.fixture]\nyolo = true",
            "[harnesses.codex]\nyolo = false",
            "[harnesses.codex]\npermission = 'allow'",
        ] {
            assert!(parse(source).is_ok(), "{source}");
        }
    }

    #[test]
    fn a_harness_a_plugin_serves_is_configured_before_it_declares_itself() {
        // Antigravity's plugin is on without a table; what its harness can do
        // only its declaration says.
        parse("[harnesses.agy]\nargs = []").unwrap();
        parse("[harnesses]\ndefault = \"agy\"").unwrap();
        // Turned off, its table stays and it is no default.
        let off = "[plugins.harness-agy]\nenabled = false\n";
        parse(&format!("{off}[harnesses.agy]\nargs = []")).unwrap();
        assert!(parse(&format!("{off}[harnesses]\ndefault = \"agy\"")).is_err());
    }

    #[test]
    fn harness_fields_override_independently_and_preserve_literal_values() {
        vendetta_layers_testing::serve();
        let config: Config = toml::from_str(
            r#"
            [harnesses.fixture]
            env = { TOKEN = 'a=b $HOME "quoted"', EMPTY = '', '-odd' = 'literal' }
            "#,
        )
        .unwrap();
        let fixture = config.harnesses.policy("fixture").unwrap();
        assert!(fixture.arguments.is_empty());
        assert_eq!(
            fixture.environment,
            ["-odd=literal", "EMPTY=", "TOKEN=a=b $HOME \"quoted\""]
        );
        let config: Config = toml::from_str(
            r#"
            [harnesses.fixture]
            args = ['', '--model', 'a model', '$HOME', '$(touch never)', '--model']
            "#,
        )
        .unwrap();
        let fixture = config.harnesses.policy("fixture").unwrap();
        assert_eq!(
            fixture.arguments,
            [
                "",
                "--model",
                "a model",
                "$HOME",
                "$(touch never)",
                "--model"
            ]
        );
        assert!(fixture.environment.is_empty());

        let cleared: Config =
            toml::from_str("[harnesses.fixture]\nargs = []\nenv = { KEY = 'value' }\n").unwrap();
        let fixture = cleared.harnesses.policy("fixture").unwrap();
        assert!(fixture.arguments.is_empty());
        assert_eq!(fixture.environment, ["KEY=value"]);
        let empty: Config = toml::from_str("[harnesses.fixture]\nenv = {}").unwrap();
        assert!(
            empty
                .harnesses
                .policy("fixture")
                .unwrap()
                .environment
                .is_empty()
        );
    }

    #[test]
    fn malformed_launch_environment_and_nul_arguments_fail_at_configuration() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for field in [
            r#"env = { "" = "value" }"#,
            r#"env = { "A=B" = "value" }"#,
            r#"env = { "A\u0000B" = "value" }"#,
            r#"env = { KEY = "a\u0000b" }"#,
            r#"args = ["a\u0000b"]"#,
        ] {
            let source = format!("[harnesses.fixture]\n{field}");
            assert!(toml::from_str::<Config>(&source).is_err(), "{source}");
            std::fs::write(file.path(), source).unwrap();
            assert!(Config::load(Some(file.path().into())).is_err(), "{field}");
        }
    }

    #[test]
    fn choices_become_each_providers_flags() {
        vendetta_layers_testing::serve();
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
        vendetta_layers_testing::serve();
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
        vendetta_layers_testing::serve();
        use vendetta_base::logins::Login;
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
        let error = vendetta_base::settings::harnesses::validate(&settings, &[], &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains("harnesses.fixture.logins"), "{error}");
    }

    #[test]
    fn a_refused_create_says_what_its_harness_lacks() {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "[plugins.harness-omp]\nenabled = false\n[plugins.harness-agy]\n\
             [harnesses.codex]\ncommand = ['no-such-codex']\n\
             [harnesses.opencode]\ncommand = ['/no/opencode']\n\
             [harnesses.agy]\ncommand = ['/bin/sh']\n",
        )
        .unwrap();
        vendetta_base::config::set_running(Some(path));
        configure(&vendetta_base::config::load_current().unwrap().harnesses);
        let says = |id: &str| unsupported(id).to_string();
        assert_eq!(
            says("codex"),
            "codex's program no-such-codex is not on the worker's PATH: \
             set [harnesses.codex] command to its full path"
        );
        assert!(says("opencode").contains("/no/opencode is not an executable file"));
        assert!(says("omp").contains("vendetta plugin enable harness-omp"));
        assert!(says("agy").contains("has not declared it yet"));
        assert_eq!(says("nobody"), "Unsupported provider");
    }

    #[test]
    fn models_are_configured_per_provider_and_team_defaults_are_workflows() {
        vendetta_layers_testing::serve();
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

    fn cwd() -> &'static Path {
        Path::new("/")
    }

    #[test]
    fn host_defaults_ask_for_approval_and_a_sandbox_keeps_yolo() {
        vendetta_layers_testing::serve();
        let host = Settings::defaults(false);
        let sandbox = Settings::defaults(true);
        let policy = host.policy("fixture").unwrap();
        assert!(policy.arguments.is_empty());
        assert!(policy.environment.is_empty());
        let policy = sandbox.policy("fixture").unwrap();
        assert_eq!(policy.arguments, ["--approval-mode=yolo"]);
        assert!(policy.environment.is_empty());
        // Tests run on the host.
        assert!(!vendetta_base::settings::sandboxes::inside());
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
        vendetta_layers_testing::serve();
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
