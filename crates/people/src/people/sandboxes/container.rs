//! Sandbox projects: making a project of this person's run in a sandbox, and
//! ending that (docs/sandboxes.md). Each step checks before it acts, so running
//! the same request again after a failure finishes it; `vendetta sandbox
//! project` prints each step as `== NAME: STEP`, which the worker's jobs read.

use super::{
    cli::{self, Sandboxes},
    projects::{self, Entry, Origin},
    provisioner::Status,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command as Process,
};
use vendetta_base::project_identity::{refused, split_login, without_login};

pub(crate) const CREATE_STEPS: [&str; 7] = [
    "config", "image", "clone", "claude", "create", "restart", "ready",
];
pub(crate) const REMOVE_STEPS: [&str; 4] = ["shares", "sandbox", "folder", "forget"];

/// Where a sandbox project's repository comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A folder of this person's: its git root.
    Existing(PathBuf),
    /// An empty repository in `~/projects/NAME`.
    New(String),
    /// `git clone URL ~/projects/NAME`.
    Clone { url: String, name: Option<String> },
}

/// Where a project's sandbox runs and its sizes; each left out takes the
/// configuration's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub memory: Option<String>,
    /// The SSH host it runs on, else this host.
    pub on_host: Option<String>,
    /// Its provisioner: `docker`, `podman`, `vm`, `microvm`.
    pub runtime: Option<String>,
    /// A VM's vCPUs and OS disk.
    pub cpus: Option<u32>,
    pub disk: Option<String>,
}

/// A request, checked and resolved: the name and repository it makes.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub name: String,
    pub repo: PathBuf,
    pub origin: Origin,
    pub source: Source,
    /// The folder is not a git repository yet, and the person said to make it one.
    pub make_git: bool,
    pub memory: Option<String>,
    /// The host it runs on, else this host.
    pub on_host: Option<String>,
    /// Its provisioner, as recorded: `[sandboxes] runtime` when none was given.
    pub runtime: Option<String>,
    pub cpus: Option<u32>,
    pub disk: Option<String>,
}

/// This person's home: a person's own folder under the admin's, else `HOME`.
fn home() -> Result<PathBuf> {
    if let Some(person) = vendetta_base::settings::person::current() {
        return Ok(person.root.join("home"));
    }
    Ok(PathBuf::from(
        vendetta_protocol_rt::dirs::var_os("HOME").context("HOME is not set")?,
    ))
}

/// A folder as people type it: `~` is this person's home.
fn in_home(home: &Path, folder: &Path) -> PathBuf {
    match folder.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => folder.to_path_buf(),
    }
}

/// Git as this person, in their own folders.
fn git() -> Process {
    let mut command = Process::new("git");
    command
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .stdin(std::process::Stdio::null());
    command
}

/// Runs git, its stdout on success, else its stderr as the error, a URL in
/// it without its login.
pub(super) fn run(mut command: Process, what: &str) -> Result<String> {
    let output = command
        .output()
        .with_context(|| format!("Run git for {what}"))?;
    ensure!(
        output.status.success(),
        "{what} failed: {}",
        without_login(String::from_utf8_lossy(&output.stderr).trim())
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The git root `folder` is in, if it is in one.
fn git_root(folder: &Path) -> Option<PathBuf> {
    let mut command = git();
    command
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--show-toplevel"]);
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
}

fn has_commit(repo: &Path) -> bool {
    let mut command = git();
    command
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    command.output().is_ok_and(|output| output.status.success())
}

/// A URL `git clone` may take: no option, no command-running transport.
pub(crate) fn valid_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    !url.is_empty()
        && url.len() <= 2048
        && !url.starts_with('-')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && !lower.starts_with("ext::")
        && !lower.starts_with("fd::")
        && !lower.contains("::")
}

/// The name a clone takes from its URL: the last path part, without `.git`.
fn name_from_url(url: &str) -> Option<String> {
    let (url, _) = split_login(url);
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()?
        .trim_end_matches(".git");
    (!last.is_empty()).then(|| last.to_owned())
}

/// The sandbox name a typed name folds to, refused only when nothing is left.
fn fold(typed: &str) -> Result<String> {
    vendetta_protocol::sandbox_name(typed).with_context(|| {
        format!(
            "“{}” has no letters or digits a project name can use",
            typed.trim()
        )
    })
}

/// Checks a request and names what it makes. `remote` is the admin acting in
/// this person's Vendetta, whose existing folder must be in this home.
pub fn resolve(
    config: Option<PathBuf>,
    source: Source,
    make_git: bool,
    remote: bool,
    placement: Placement,
) -> Result<Plan> {
    let Placement {
        mut memory,
        mut on_host,
        mut runtime,
        mut cpus,
        mut disk,
    } = placement;
    ensure!(
        vendetta_instance::var_os(super::INSIDE_ENV).is_none(),
        "sandbox_unsupported: a sandbox has no sandbox projects of its own"
    );
    let home = home()?;
    let config_loaded = vendetta_base::config::Config::load(config.clone())?;
    let projects = super::expand_home(&config_loaded.sandboxes.checkouts);
    let (typed, name, repo, origin, make_git) = match &source {
        Source::Existing(folder) => {
            // Said plainly, never as the system's error text.
            let folder =
                std::fs::canonicalize(in_home(&home, folder)).map_err(|error| {
                    match error.kind() {
                        std::io::ErrorKind::NotFound => {
                            anyhow::anyhow!("{} does not exist", folder.display())
                        }
                        std::io::ErrorKind::PermissionDenied => {
                            anyhow::anyhow!(
                                "{} cannot be opened: you have no access to it",
                                folder.display()
                            )
                        }
                        _ => anyhow::anyhow!("{} cannot be opened", folder.display()),
                    }
                })?;
            ensure!(folder.is_dir(), "{} is not a folder", folder.display());
            if remote {
                ensure!(
                    folder.starts_with(std::fs::canonicalize(&home)?),
                    "The folder must be in their home"
                );
            }
            let (repo, make) = match git_root(&folder) {
                Some(root) => (root, false),
                None if make_git => (folder.clone(), true),
                None => bail!(
                    "not_git: {} is not a git repository; make it one to run it in a container",
                    folder.display()
                ),
            };
            let real_home = std::fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
            ensure!(
                !real_home.starts_with(&repo),
                "{} is in the git repository {}, which holds your home: pick the project's own repository",
                folder.display(),
                repo.display()
            );
            // The folder keeps its own name; its sandbox takes the folded one.
            let typed = repo
                .file_name()
                .and_then(|name| name.to_str())
                .context("The folder has no name")?
                .to_owned();
            (typed.clone(), fold(&typed)?, repo, Origin::Existing, make)
        }
        // A new or cloned project's folder takes the folded name, as its sandbox does.
        Source::New(typed) => {
            let name = fold(typed)?;
            let repo = projects.join(&name);
            (typed.trim().to_owned(), name, repo, Origin::New, false)
        }
        Source::Clone { url, name } => {
            ensure!(
                valid_url(url),
                "Not a URL git clones from: {}",
                refused(url)
            );
            let typed = match name {
                Some(name) => name.clone(),
                None => name_from_url(url).context("Name the project: its URL has no name")?,
            };
            let name = fold(&typed)?;
            let repo = projects.join(&name);
            (typed.trim().to_owned(), name, repo, Origin::Clone, false)
        }
    };
    // Says what a typed name became when it differs.
    let became = if typed == name {
        name.clone()
    } else {
        format!("“{typed}” becomes {name}, which")
    };
    ensure!(
        !super::RESERVED.contains(&name.as_str()),
        "{became} is one of Vendetta's own names there: pick another"
    );
    ensure!(
        name != vendetta_protocol::rpc::projects::AUTO,
        "{became} stands for any computer: pick another name"
    );
    // A person's Chats is a sandbox project of their own; the admin's is on the host.
    ensure!(
        !name.eq_ignore_ascii_case(vendetta_protocol::CHATS) || config_loaded.person.is_some(),
        "{became} is Vendetta's own Chats project, which cannot be a sandbox project"
    );
    let state = vendetta_protocol_rt::state_directory();
    let mut projects = projects::read(&state)?;
    let recorded = projects.remove(&name);
    let taken = || {
        if typed == name {
            format!("{name} is already a sandbox project")
        } else {
            format!("{became} is already a sandbox project")
        }
    };
    // The same request again finishes one that was never finished; once it
    // has its sandbox and its clone, the name is taken.
    let again = match recorded {
        Some(entry) if entry.repo == repo && entry.origin == origin => {
            let context = Sandboxes::load(config)?;
            let sandbox = context.sandbox(&name)?;
            let finished = match context.owned(&sandbox)? {
                Some(container) => cli::finished(&context, &sandbox, &container)?,
                None => false,
            };
            ensure!(!finished || entry.creating, taken());
            Some((entry, context, sandbox))
        }
        Some(_) => bail!(taken()),
        None => {
            crate::people::page_names::check_new_sandbox(&state, &name).with_context(|| {
                match origin {
                    Origin::Existing => format!(
                        "{became} is no name for a new sandbox: rename the folder {}",
                        repo.display()
                    ),
                    _ => format!("{became} is no name for a new sandbox"),
                }
            })?;
            if origin != Origin::Existing {
                ensure!(
                    !repo.exists(),
                    "{} already exists: run it from there as an existing project",
                    repo.display()
                );
            }
            None
        }
    };
    if let Some(most) = config_loaded.sandboxes.max_projects {
        // Their Chats is Vendetta's own, not a slot of theirs.
        let have = projects
            .keys()
            .filter(|project| !super::is_chats(project))
            .count();
        ensure!(
            have < most,
            "limit: you have {have} sandbox projects, the most you may have"
        );
    }
    let mut settings = config_loaded.sandboxes.clone();
    // With no place said, one begun before goes on where it was.
    if let Some((entry, ..)) = &again
        && on_host.is_none()
        && runtime.is_none()
    {
        on_host = entry.on_host.clone();
        runtime = entry.runtime.clone();
    }
    // A new project keeps the runtime it was made on, whatever the default
    // becomes; a person's always run in the admin's Podman.
    if runtime.is_none() && config_loaded.person.is_none() && on_host.is_none() {
        runtime = Some(settings.runtime.clone());
    }
    if let Some((entry, context, sandbox)) = &again {
        if (&entry.on_host, &entry.runtime) == (&on_host, &runtime) {
            cpus = cpus.or(entry.cpus);
            disk = disk.or(entry.disk.clone());
        } else {
            let place = match (&entry.on_host, &entry.runtime) {
                (Some(host), _) => format!("on the host {host}"),
                (None, Some(runtime)) => format!("with the runtime {runtime}"),
                (None, None) => "here".to_owned(),
            };
            ensure!(
                cli::untouched(context, sandbox)?,
                "{name} was begun {place}, and part of it is there: finish it there (leave out \
                 --host and --runtime), or remove it first: vendetta sandbox project remove {name}"
            );
        }
        memory = memory.or(entry.memory.clone());
    }
    ensure!(
        runtime.as_deref() != Some(super::NO_RUNTIME),
        "sandbox_unsupported: this worker runs no sandboxes ([sandboxes] runtime = \"none\")"
    );
    let vm = runtime.as_deref().is_some_and(super::is_vm);
    ensure!(
        vm || (cpus.is_none() && disk.is_none()),
        "--cpus and --disk size a VM sandbox: add it with --runtime vm or microvm"
    );
    super::validate_size(
        &name,
        cpus,
        memory.as_deref().filter(|_| vm),
        disk.as_deref(),
    )?;
    settings.projects.insert(
        name.clone(),
        super::Project {
            repo: repo.clone(),
            memory: memory.clone(),
            on_host: on_host.clone(),
            tags: Vec::new(),
            attached: None,
            runtime: runtime.clone(),
            cpus,
            disk: disk.clone(),
        },
    );
    super::validate(&settings)?;
    if let Some(runtime) = runtime.as_deref().filter(|_| vm) {
        runs_here(&settings, runtime)?;
    }
    Ok(Plan {
        name,
        repo,
        origin,
        source,
        make_git,
        memory,
        on_host,
        runtime,
        cpus,
        disk,
    })
}

/// Refuses a VM runtime that cannot run VMs here, saying why.
pub(super) fn runs_here(settings: &super::Settings, runtime: &str) -> Result<()> {
    let description = super::provisioner::Runtime::named(settings, runtime)
        .and_then(|runtime| runtime.describe())
        .map_err(|error| anyhow::anyhow!("sandbox_unavailable: {error:#}"))?;
    if let Some(support) = description.vm.filter(|support| !support.available) {
        bail!(
            "sandbox_unavailable: {runtime} sandboxes cannot run here: {}",
            support
                .reason
                .unwrap_or_else(|| "its provisioner says no".into())
        );
    }
    Ok(())
}

fn step(name: &str, step: &str) {
    println!("== {name}: {step}");
}

/// Commits need a name and address: the person's own, else their user's.
fn identity(command: &mut Process, repo: &Path) {
    let mut email = git();
    email.arg("-C").arg(repo).args(["config", "user.email"]);
    let configured = email
        .output()
        .is_ok_and(|output| output.status.success() && !output.stdout.is_empty());
    if !configured {
        let user = crate::people::peers::identity::own_name();
        for (key, value) in [
            ("GIT_AUTHOR_NAME", user.clone()),
            ("GIT_COMMITTER_NAME", user.clone()),
            ("GIT_AUTHOR_EMAIL", format!("{user}@localhost")),
            ("GIT_COMMITTER_EMAIL", format!("{user}@localhost")),
        ] {
            command.env(key, value);
        }
    }
}

fn commit(repo: &Path, message: &str, all: bool) -> Result<()> {
    if all {
        let mut add = git();
        add.arg("-C").arg(repo).args(["add", "-A"]);
        run(add, "Adding the folder's files")?;
    }
    let mut command = git();
    command.arg("-C").arg(repo).args([
        "commit",
        "--quiet",
        "--allow-empty",
        "--no-verify",
        "-m",
        message,
    ]);
    identity(&mut command, repo);
    run(command, "The first commit")?;
    Ok(())
}

fn init(repo: &Path) -> Result<()> {
    let mut command = git();
    command.args(["init", "--quiet", "--"]).arg(repo);
    run(command, "git init")?;
    Ok(())
}

/// Prepares the repository: made, cloned, or made a git repository.
fn prepare(plan: &Plan) -> Result<()> {
    match &plan.source {
        Source::Existing(_) => {
            if git_root(&plan.repo).is_none() {
                ensure!(
                    plan.make_git,
                    "not_git: {} is not a git repository",
                    plan.repo.display()
                );
                init(&plan.repo)?;
            }
            if plan.make_git && !has_commit(&plan.repo) {
                commit(&plan.repo, "Start", true)?;
            }
        }
        Source::New(_) => {
            if !(plan.repo.exists() && has_commit(&plan.repo)) {
                ensure!(
                    !plan.repo.exists() || git_root(&plan.repo).as_deref() == Some(&plan.repo),
                    "{} exists and is not this project's repository",
                    plan.repo.display()
                );
                std::fs::create_dir_all(&plan.repo)?;
                init(&plan.repo)?;
                commit(&plan.repo, &format!("Start {}", plan.name), false)?;
            }
        }
        Source::Clone { url, .. } => {
            if git_root(&plan.repo).as_deref() != Some(&plan.repo) {
                ensure!(
                    !plan.repo.exists(),
                    "{} exists and is not a clone",
                    plan.repo.display()
                );
                if let Some(parent) = plan.repo.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut command = git();
                command
                    .args([
                        "-c",
                        "protocol.ext.allow=never",
                        "-c",
                        "protocol.fd.allow=never",
                        "clone",
                        "--quiet",
                        "--",
                        url,
                    ])
                    .arg(&plan.repo)
                    .env("GIT_TERMINAL_PROMPT", "0");
                run(command, "Cloning")?;
            }
        }
    }
    Ok(())
}

/// Makes the project a sandbox project, step by step.
pub fn create(config: Option<PathBuf>, plan: &Plan) -> Result<()> {
    let name = &plan.name;
    let state = vendetta_protocol_rt::state_directory();
    step(name, "config");
    let url = match &plan.source {
        Source::Clone { url, .. } => Some(url.clone()),
        _ => None,
    };
    projects::update(&state, |list| {
        match list.get_mut(name) {
            Some(entry) if entry.repo == plan.repo && entry.origin == plan.origin => {
                entry.creating = true;
                if url.is_some() {
                    entry.url = url;
                }
                entry.memory = plan.memory.clone();
                entry.on_host = plan.on_host.clone();
                entry.runtime = plan.runtime.clone();
                entry.cpus = plan.cpus;
                entry.disk = plan.disk.clone();
            }
            Some(_) => bail!("{name} is already a sandbox project"),
            None => {
                list.insert(
                    name.clone(),
                    Entry {
                        repo: plan.repo.clone(),
                        memory: plan.memory.clone(),
                        origin: plan.origin,
                        created_ms: chrono::Utc::now().timestamp_millis(),
                        url,
                        creating: true,
                        on_host: plan.on_host.clone(),
                        tags: Vec::new(),
                        clone: None,
                        runtime: plan.runtime.clone(),
                        cpus: plan.cpus,
                        disk: plan.disk.clone(),
                    },
                );
            }
        }
        Ok(())
    })?;
    // Ended, done or failed, it is no longer under way; cut off, it stays so.
    let result = create_steps(config, plan);
    projects::update(&state, |list| {
        if let Some(entry) = list.get_mut(name) {
            ended(entry);
        }
        Ok(())
    })?;
    result
}

/// Marks a create that ended, done or failed. Once cloned, its repository
/// keeps the URL as written, so only a create still to clone needs a login in
/// its record.
fn ended(entry: &mut Entry) {
    entry.creating = false;
    if git_root(&entry.repo).as_deref() == Some(&entry.repo) {
        entry.url = entry.url.as_deref().map(|url| split_login(url).0);
    }
}

/// What a recorded project's create would be made again from, to finish it.
pub(crate) fn recorded_source(name: &str) -> Result<(Source, Placement)> {
    let state = vendetta_protocol_rt::state_directory();
    let entry = projects::read(&state)?
        .get(name)
        .cloned()
        .with_context(|| format!("{name} is not a sandbox project"))?;
    let source = match entry.origin {
        Origin::Existing => Source::Existing(entry.repo),
        Origin::New => Source::New(name.to_owned()),
        Origin::Clone => Source::Clone {
            url: entry.url.with_context(|| {
                format!(
                    "{name} was cloned before Vendetta kept its URL: remove it and clone it again"
                )
            })?,
            name: Some(name.to_owned()),
        },
        Origin::Attached => {
            bail!("{name} is a host's own sandbox, attached here: its host makes it")
        }
    };
    Ok((
        source,
        Placement {
            memory: entry.memory,
            on_host: entry.on_host,
            runtime: entry.runtime,
            cpus: entry.cpus,
            disk: entry.disk,
        },
    ))
}

/// Recorded projects whose create was cut off, at any step.
pub(crate) fn cut_off() -> Vec<String> {
    let projects = projects::read(&vendetta_protocol_rt::state_directory()).unwrap_or_default();
    projects
        .into_iter()
        .filter(|(_, entry)| entry.creating)
        .map(|(name, _)| name)
        .collect()
}

/// Whether a recorded project has its sandbox; false for one never finished.
pub fn made(config: Option<PathBuf>, name: &str) -> Result<bool> {
    let context = Sandboxes::load(config)?;
    let sandbox = context.sandbox(name)?;
    Ok(context.owned(&sandbox)?.is_some())
}

fn create_steps(config: Option<PathBuf>, plan: &Plan) -> Result<()> {
    let name = &plan.name;
    let context = Sandboxes::load(config)?;
    step(name, "image");
    let sandbox = context.sandbox(name)?;
    // A VM's is the `guest` image, through its runtime.
    let images = context.images_for(&sandbox)?;
    if !cli::image_current(&images)? {
        cli::obtain(&images, None)?;
    }
    step(name, "clone");
    prepare(plan)?;
    // The Claude proxy's target for this sandbox: its folder, asked of the
    // admin over the link in an instance, and its socket waited for.
    step(name, "claude");
    cli::proxies_ready(&sandbox)?;
    step(name, "create");
    cli::ensure_created(&context, &sandbox)?;
    step(name, "restart");
    context.on(&sandbox)?.setup()?;
    step(name, "ready");
    if super::is_vm(&sandbox.runtime) {
        println!("{name} runs in a VM: start agents in it as usual");
    } else {
        println!("{name} runs in a container: start agents in it as usual");
    }
    Ok(())
}

/// Whether the project's sandbox runs now.
pub fn running(config: Option<PathBuf>, name: &str) -> Result<bool> {
    let context = Sandboxes::load(config)?;
    let sandbox = context.sandbox(name)?;
    Ok(context
        .owned(&sandbox)?
        .is_some_and(|container| container.status == Status::Running))
}

/// What removing a sandbox project does, and the plan naming it.
pub struct Removal {
    pub plan: String,
    pub lines: Vec<String>,
    /// What would be lost: work not pushed anywhere, said plainly; also among `lines`.
    pub warnings: Vec<String>,
    /// What of it the consent is to.
    agreed: Vec<String>,
    /// The project's own folder.
    pub folder: PathBuf,
    /// Whether the person chooses if the folder goes: only for a folder they
    /// brought (`existing`); one Vendetta made always goes.
    pub folder_optional: bool,
    /// Whether this plan deletes the folder.
    pub delete_folder: bool,
}

/// What removing a project would lose: the work in its sandbox, and in
/// `folder` when that goes too.
fn losing(folder: Option<&Path>, left: &cli::Left) -> Vec<cli::Loss> {
    let mut losing = folder.map_or_else(Vec::new, |folder| {
        cli::Left::of(folder).losses(&folder.display().to_string())
    });
    losing.extend(left.losses("the sandbox"));
    losing
}

/// What of it needs consent, one that several share once.
fn agreed(losing: &[cli::Loss]) -> Vec<String> {
    let agreed = losing.iter().filter_map(|loss| loss.agreed.clone());
    let mut agreed: Vec<String> = agreed.collect();
    agreed.dedup();
    agreed
}

/// What a removal leaves here of a sandbox's chats.
pub(super) const LOG_STAYS: &str =
    "What the history already has of its chats stays until you delete each chat";

/// The plan names its project, whether its folder goes, and a digest of the
/// lines, each conversation's by its process: removal goes ahead only while they
/// are the same. The container,
/// its volumes, and its clone always go; the folder too for a project
/// Vendetta made, and for one the person brought only when they ask.
pub fn removal(config: Option<PathBuf>, name: &str, delete_folder: bool) -> Result<Removal> {
    let state = vendetta_protocol_rt::state_directory();
    let entry = projects::read(&state)?
        .get(name)
        .cloned()
        .with_context(|| format!("{name} is not a sandbox project"))?;
    ensure!(
        entry.origin != Origin::Attached,
        "sandbox_attached: {name} is a host's own sandbox, attached here: vendetta sandbox detach {name} forgets it, and its host removes it"
    );
    let folder_optional = entry.origin == Origin::Existing;
    let delete_folder = delete_folder || !folder_optional;
    let context = Sandboxes::load(config)?;
    let sandbox = context.sandbox(name)?;
    let mut lines = Vec::new();
    let owned = context.owned(&sandbox)?;
    match &owned {
        Some(container) => lines.push(format!(
            "The container {} ({}): every agent in it ends",
            sandbox.container,
            match container.status {
                Status::Running => "running",
                Status::Stopped => "stopped",
                Status::Busy => "busy",
            }
        )),
        None => lines.push(format!("No container {} yet", sandbox.container)),
    }
    // Its conversations go with it, as a confirmed deletion: their history
    // entries, app chats, and topics; one still running stops first.
    let running = owned
        .as_ref()
        .is_some_and(|container| container.status == Status::Running);
    // A conversation is in the plan by its process and whether it runs: its
    // title and session id come with its first turn, the same consent.
    let mut keyed = Vec::new();
    for entry in conversations(&sandbox, running) {
        keyed.push((
            lines.len(),
            format!(
                "conversation {} {}",
                entry.process(),
                if entry.exited { "ended" } else { "runs" }
            ),
        ));
        let title = entry.title.clone();
        let title = if title.trim().is_empty() {
            entry.provider.clone()
        } else {
            title
        };
        lines.push(if entry.exited {
            format!("Its conversation {title}, with its chats and topics")
        } else {
            format!("Its conversation {title}, which runs: it stops, then goes with its chats and topics")
        });
    }
    lines.push(LOG_STAYS.to_owned());
    lines.push(format!(
        "Its volumes {}, {}, and {}: its Claude login, transcripts, history, installed tools, and ~/projects",
        sandbox.claude_volume, sandbox.state_volume, sandbox.tools_volume
    ));
    let clone = match &sandbox.on_host {
        Some((on, _)) => format!("the volume {} on the host {on}", sandbox.clone_volume),
        None if !sandbox.mounts() => format!("the volume {} in its VM", sandbox.clone_volume),
        None => sandbox.clone.display().to_string(),
    };
    lines.push(format!("Its clone, {clone}, ignored files too"));
    let directory = crate::people::peers::identity::directory(&state, None).ok();
    for share in crate::people::peers::shares::current()
        .shares
        .iter()
        .filter(|share| share.project == name)
    {
        let who = directory
            .as_ref()
            .and_then(|directory| directory.display_name(&share.person))
            .unwrap_or(&share.person)
            .to_owned();
        lines.push(format!("{who} no longer sees it: its share ends"));
    }
    lines.push(match (delete_folder, folder_optional) {
        (true, false) => format!("Its folder {}, which Vendetta made", entry.repo.display()),
        (true, true) => format!("Your folder {}, as you asked", entry.repo.display()),
        (false, _) => format!("Your folder {} stays", entry.repo.display()),
    });
    // What would be lost, said before anything is confirmed.
    let left = cli::left(&context, &sandbox, owned.as_ref());
    let losing = losing(delete_folder.then_some(entry.repo.as_path()), &left);
    let agreed = agreed(&losing);
    let mut consented = lines.clone();
    for (at, line) in keyed {
        consented[at] = line;
    }
    consented.extend(agreed.iter().cloned());
    lines.extend(losing.iter().map(|loss| loss.said.clone()));
    let warnings = losing.into_iter().filter(|loss| loss.agreed.is_some());
    let warnings = warnings.map(|loss| loss.said).collect();
    Ok(Removal {
        plan: format!("{name}:{}:{}", u8::from(delete_folder), digest(&consented)),
        lines,
        warnings,
        agreed,
        folder: entry.repo,
        folder_optional,
        delete_folder,
    })
}

pub(super) fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The project's conversations, as the host last copied its sandbox's
/// history: each as the host's deletion path takes a sandbox's entry, with
/// whether it still runs (none does while the sandbox is not running).
pub fn conversations(
    sandbox: &super::Sandbox,
    running: bool,
) -> Vec<vendetta_agents::agents::history::Entry> {
    let entries = std::fs::read(sandbox.history_cache())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["entries"].as_array().cloned())
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    entries
        .into_iter()
        .filter_map(|value| {
            let live = running && !value["exited"].as_bool().unwrap_or(true);
            let mut entry: vendetta_agents::agents::history::Entry =
                serde_json::from_value(value).ok()?;
            entry.server = format!("{}{}", super::route::ENTRY_SERVER, sandbox.name);
            entry.exited = !live;
            seen.insert(vendetta_agents::agents::lifecycle::conversation(&entry))
                .then_some(entry)
        })
        .collect()
}

pub fn digest(lines: &[String]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(lines.join("\n").as_bytes());
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A plan's project and whether its folder goes.
pub(crate) fn parse_plan(plan: &str) -> Result<(String, bool)> {
    let mut parts = plan.splitn(3, ':');
    let (Some(name), Some(folder), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        bail!("Not a removal plan");
    };
    ensure!(
        vendetta_protocol::valid_sandbox_name(name),
        "Not a removal plan"
    );
    Ok((name.to_owned(), folder == "1"))
}

/// Ends the sandbox project as `expected` planned: its shares, then its
/// container, volumes, and clone, its folder when the plan says so, then its entry.
pub fn remove(config: Option<PathBuf>, expected: &str) -> Result<()> {
    let (name, delete_folder) = parse_plan(expected)?;
    // The plan is the person's consent, what would be lost included: the same
    // plan, or nothing goes.
    let current = removal(config.clone(), &name, delete_folder)?;
    ensure!(
        current.plan == expected,
        "The plan changed: look at it again before removing {name}"
    );
    let context = Sandboxes::load(config)?;
    let sandbox = context.sandbox(&name)?;
    // An agent works on until it stops: what it adds after the plan was read
    // is nobody's to lose.
    let folder = current.delete_folder.then_some(current.folder.as_path());
    let purge = cli::Purge::begin(
        &context,
        &sandbox,
        Some(&|left| {
            ensure!(
                agreed(&losing(folder, left)) == current.agreed,
                "What removing {name} would lose changed: look at the plan again"
            );
            Ok(())
        }),
    )?;
    step(&name, "shares");
    let ended = crate::people::peers::shares::update(|shares| {
        Ok(shares.retain(|share| share.project != name))
    })?;
    if ended && let Some(peers) = crate::people::peers::peers() {
        for event in [
            vendetta_protocol::Event::Shares,
            vendetta_protocol::Event::Agents,
            vendetta_protocol::Event::History,
        ] {
            (peers.context.publish)(&event);
        }
    }
    step(&name, "sandbox");
    purge.finish()?;
    if current.delete_folder {
        step(&name, "folder");
        delete_folder_at(&current.folder)?;
    }
    step(&name, "forget");
    let state = vendetta_protocol_rt::state_directory();
    projects::update(&state, |list| {
        list.remove(&name);
        Ok(())
    })?;
    // The admin's own project's sharing goes with it; a person's goes when
    // the admin's link no longer lists it.
    if !vendetta_base::settings::person::is_person() {
        crate::people::sharing::store::change(&state, |sharing| {
            Ok(sharing.forget_project(None, &name))
        })?;
    }
    println!("{name} no longer runs in a container");
    Ok(())
}

/// Deletes a project's folder, never one that holds the home or is not a
/// folder of its own.
fn delete_folder_at(folder: &Path) -> Result<()> {
    let Ok(real) = std::fs::canonicalize(folder) else {
        return Ok(());
    };
    let home = std::fs::canonicalize(home()?)?;
    ensure!(
        real != Path::new("/") && !home.starts_with(&real),
        "{} holds your home: it was left alone",
        folder.display()
    );
    ensure!(
        real.is_dir(),
        "{} is not a folder: it was left alone",
        folder.display()
    );
    std::fs::remove_dir_all(&real).with_context(|| format!("Deleting {}", folder.display()))
}

/// The sandbox projects with what the apps show of each.
pub fn listing(
    sandboxes: &vendetta_protocol::rpc::people::SandboxList,
) -> Result<vendetta_protocol::rpc::people::SandboxProjectList> {
    use vendetta_protocol::rpc::people as wire;
    let state = vendetta_protocol_rt::state_directory();
    let shares = crate::people::peers::shares::current();
    let settings = super::settings(vendetta_base::config::running().map(ToOwned::to_owned))
        .unwrap_or_default();
    let projects: Vec<wire::SandboxProject> = projects::read(&state)?
        .into_iter()
        // An attached sandbox is its host's to manage; the apps list its agents.
        .filter(|(_, entry)| entry.origin != Origin::Attached)
        .map(|(name, entry)| {
            let sandbox = sandboxes
                .sandboxes
                .iter()
                .find(|sandbox| sandbox.name == name);
            let shares = shares
                .shares
                .iter()
                .filter(|share| share.project == name)
                .map(|share| wire::ProjectShare {
                    id: share.id.clone(),
                    person: share.person.clone(),
                })
                .collect();
            wire::SandboxProject {
                state: sandbox.map_or(wire::SandboxProjectState::Absent, |m| m.state),
                repo: entry.repo.to_string_lossy().into_owned(),
                origin: match entry.origin {
                    Origin::Existing => wire::SandboxOrigin::Existing,
                    Origin::New => wire::SandboxOrigin::New,
                    Origin::Clone => wire::SandboxOrigin::Clone,
                    Origin::Attached => wire::SandboxOrigin::Attached,
                },
                image_current: sandbox.is_some_and(|m| m.image_current),
                memory: sandbox.map_or(entry.memory.clone(), |m| Some(m.memory.clone())),
                agents: sandbox.map_or(0, |m| m.agents),
                error: sandbox.and_then(|m| m.error.clone()),
                on_host: entry.on_host.clone(),
                runtime: sandbox
                    .map(|m| m.runtime.clone())
                    .filter(|runtime| !runtime.is_empty())
                    .or_else(|| entry.runtime.clone())
                    .unwrap_or_else(|| settings.runtime.clone()),
                // Another host's or a VM's clone is not read for a list.
                unfetched: super::Sandbox::new(&settings, &name, &state)
                    .ok()
                    .filter(super::Sandbox::mounts)
                    .and_then(|sandbox| cli::unfetched_here(&sandbox).ok()),
                shares,
                chats: super::is_chats(&name),
                name,
            }
        })
        .collect();
    // The hosts a new project can run on, by name, with their tags.
    let hosts = settings
        .hosts
        .iter()
        .filter(|(_, on)| !on.vendetta)
        .map(|(name, on)| wire::SandboxHost {
            name: name.clone(),
            tags: on.tags.clone(),
        })
        .collect();
    Ok(wire::SandboxProjectList { projects, hosts })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_typed_with_a_tilde_is_in_the_person_s_home() {
        let home = Path::new("/home/ana");
        assert_eq!(
            in_home(home, Path::new("~/projects/x")),
            Path::new("/home/ana/projects/x")
        );
        assert_eq!(in_home(home, Path::new("~")), Path::new("/home/ana"));
        assert_eq!(in_home(home, Path::new("/srv/x")), Path::new("/srv/x"));
        // Another user's home is not this one's.
        assert_eq!(in_home(home, Path::new("~bob/x")), Path::new("~bob/x"));
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn a_projects_conversations_are_its_sandboxes_copied_history_once_each() {
        let state =
            std::env::temp_dir().join(format!("vendetta-conversations-{}", std::process::id()));
        let mut settings = super::super::Settings::default();
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/home/me/projects/groceries".into(),
                memory: None,
                on_host: None,
                tags: Vec::new(),
                attached: None,
                ..Default::default()
            },
        );
        let sandbox = super::super::Sandbox::new(&settings, "groceries", &state).unwrap();
        assert!(conversations(&sandbox, true).is_empty(), "no copy yet");
        let entry = |pid: u32, session: &str, title: &str, exited: bool| {
            json!({"boot": "b", "server": "", "pane": "%1", "tmux_session": "groceries", "provider": "claude",
                "pid": pid, "process_start": "9", "session_id": session, "state": "idle", "updated_ms": 1,
                "title": title, "project": "groceries", "tab": "", "exited": exited})
        };
        std::fs::create_dir_all(sandbox.history_cache().parent().unwrap()).unwrap();
        std::fs::write(
            sandbox.history_cache(),
            serde_json::to_vec(&json!({"entries": [
                entry(10, "s1", "Shopping list", false),
                entry(11, "s2", "Meal plan", true),
                entry(10, "s1", "Shopping list", false),
            ]}))
            .unwrap(),
        )
        .unwrap();
        let running = conversations(&sandbox, true);
        assert_eq!(
            running
                .iter()
                .map(|e| (e.title.as_str(), e.exited))
                .collect::<Vec<_>>(),
            [("Shopping list", false), ("Meal plan", true)]
        );
        // Each is the sandbox's, so its keys are wrapped and no host process is looked for.
        assert!(running.iter().all(|e| e.sandbox() == Some("groceries")));
        assert!(
            vendetta_agents::agents::lifecycle::conversation(&running[0]).contains("groceries")
        );
        // A sandbox that is not running runs none of them.
        assert!(conversations(&sandbox, false).iter().all(|e| e.exited));
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn clone_urls_run_no_commands() {
        for good in [
            "https://example.com/a/b.git",
            "git@example.com:a/b.git",
            "file:///srv/git/b",
            "ssh://git@example.com/a/b",
        ] {
            assert!(valid_url(good), "{good}");
        }
        for bad in [
            "",
            "--upload-pack=touch /tmp/x",
            "ext::sh -c touch% /tmp/x",
            "EXT::sh",
            "fd::3",
            "https://a b",
            "https://a\n",
        ] {
            assert!(!valid_url(bad), "{bad}");
        }
    }

    #[test]
    fn an_error_names_a_url_without_its_user_info() {
        let mut said = Process::new("sh");
        said.args([
            "-c",
            "echo \"no Password for 'https://invented-pw@h.dev'\" >&2; exit 1",
        ]);
        let error = run(said, "Cloning").unwrap_err().to_string();
        assert_eq!(error, "Cloning failed: no Password for 'https://h.dev'");
        for (url, named) in [
            ("https://me:invented-pw@h.dev/a b", "…@h.dev/a b"),
            ("https://me:invented-pw 2@h.dev/a", "…@h.dev/a"),
        ] {
            let source = Source::Clone {
                url: url.into(),
                name: None,
            };
            let error = resolve(None, source, false, false, Placement::default()).unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains(&format!("from: {named}")), "{error}");
            assert!(!error.contains("invented-pw"), "{error}");
        }
    }

    #[test]
    fn no_new_sandbox_is_called_auto() {
        let source = Source::New("Auto".into());
        let error = resolve(None, source, false, false, Placement::default()).unwrap_err();
        assert!(
            format!("{error:#}").contains("stands for any computer"),
            "{error:#}"
        );
    }

    #[test]
    fn a_new_sandbox_begins_no_others_pages_and_one_there_goes_on() {
        let directory = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("new sandbox names");
        instance.set_var("XDG_STATE_HOME", directory.path());
        instance.run(|| {
            let state = vendetta_protocol_rt::state_directory();
            std::fs::create_dir_all(&state).unwrap();
            let folder = directory.path().join("shop--new");
            init(&folder).unwrap();
            let refused = |source| {
                let made = resolve(None, source, false, false, Placement::default());
                format!("{:#}", made.map(|_| ()).unwrap_err())
            };
            let named = refused(Source::New("My--Shop".into()));
            assert!(
                named.contains("becomes") && named.contains("pick a name"),
                "{named}"
            );
            let existing = refused(Source::Existing(folder.clone()));
            assert!(existing.contains("rename the folder"), "{existing}");
            assert!(existing.ends_with("for example shop-new"), "{existing}");
            // One recorded before is past this.
            projects::update(&state, |projects| {
                *projects = serde_json::from_value(serde_json::json!({
                    "shop--new": {"repo": "/srv/x", "origin": "existing", "created_ms": 0}
                }))?;
                Ok(())
            })
            .unwrap();
            let there = refused(Source::Existing(folder));
            assert!(there.ends_with("already a sandbox project"), "{there}");
        });
    }

    #[test]
    fn a_record_keeps_a_urls_user_info_only_until_it_is_cloned() {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().canonicalize().unwrap().join("shop");
        let written = "https://me:pw@h.dev/o/shop.git";
        let mut entry = Entry {
            repo: repo.clone(),
            memory: None,
            origin: Origin::Clone,
            created_ms: 1,
            url: Some(written.into()),
            creating: true,
            on_host: None,
            tags: Vec::new(),
            clone: None,
            runtime: None,
            cpus: None,
            disk: None,
        };
        // Failed before its clone: made again from the same URL.
        ended(&mut entry);
        assert!(!entry.creating);
        assert_eq!(entry.url.as_deref(), Some(written));
        init(&repo).unwrap();
        ended(&mut entry);
        assert_eq!(entry.url.as_deref(), Some("https://h.dev/o/shop.git"));
    }

    #[test]
    fn a_clone_is_named_after_its_url() {
        assert_eq!(
            name_from_url("https://example.com/a/groceries.git").as_deref(),
            Some("groceries")
        );
        assert_eq!(
            name_from_url("git@example.com:groceries").as_deref(),
            Some("groceries")
        );
        assert_eq!(
            name_from_url("file:///srv/git/list/").as_deref(),
            Some("list")
        );
        // Never after its user info, the last part of a URL with no path.
        assert_eq!(
            name_from_url("https://me:pw@example.com").as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn what_could_not_be_read_is_agreed_to_whatever_the_reason() {
        let unread = |why: &str| cli::Left {
            unread: vec![("branches", why.to_owned())],
            ..Default::default()
        };
        let (one, other) = (losing(None, &unread("gone")), losing(None, &unread("cut")));
        assert_eq!(
            one[0].said,
            "In the sandbox, branches could not be read (gone): work there that is nowhere else \
             would be lost"
        );
        assert_ne!(one[0].said, other[0].said);
        assert_eq!(one[0].agreed, other[0].agreed);
        let read = cli::Left {
            branches: vec!["late".into()],
            ..Default::default()
        };
        let late = losing(None, &read);
        assert_eq!(
            late[0].said,
            "In the sandbox, 1 branch not fetched (late) would be lost"
        );
        assert_ne!(one[0].agreed, late[0].agreed);
        assert_eq!(agreed(&late), [late[0].said.clone()]);
        // How many files are in no repository is said, and changes no plan.
        let files = crate::people::sandboxes::clone::Loose {
            files: 2,
            ..Default::default()
        };
        let files = cli::Left {
            beside: [("chats".to_owned(), files)].into(),
            ..Default::default()
        };
        let files = losing(None, &files);
        assert_eq!(
            files[0].said,
            "In the sandbox's chats, 2 files in no repository go too"
        );
        assert!(agreed(&files).is_empty());
        // Whichever were not read in time, the plan is one, and says so.
        let late = |names: &[&str]| {
            let unread = crate::people::sandboxes::clone::Loose {
                unread: Some(crate::people::sandboxes::clone::LATE.to_owned()),
                ..Default::default()
            };
            let beside = names
                .iter()
                .map(|name| ((*name).to_owned(), unread.clone()));
            let left = cli::Left {
                beside: beside.collect(),
                ..Default::default()
            };
            agreed(&losing(None, &left))
        };
        let said = "In the sandbox, not all of the other folders could be read in time: \
                    everything in them goes";
        assert_eq!(late(&["~/projects/a", "~/projects/b"]), [said]);
        assert_eq!(late(&["~/projects/c"]), [said]);
    }

    #[test]
    fn a_folder_s_unpushed_work_is_counted() {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().join("shop");
        let git_in = |folder: &Path, args: &[&str]| {
            let status = Process::new("git")
                .arg("-C")
                .arg(folder)
                .args(["-c", "user.name=o", "-c", "user.email=o@x"])
                .args(args)
                .output()
                .unwrap();
            assert!(status.status.success(), "{args:?}: {status:?}");
        };
        let git = |args: &[&str]| git_in(&repo, args);
        // What `folder` would lose, without the words around it.
        let of = |folder: &Path| {
            let lost: Vec<String> = cli::Left::of(folder)
                .losses("it")
                .into_iter()
                .map(|loss| loss.said)
                .collect();
            let lost = lost.join(". ");
            let said = lost.strip_prefix("In it, ");
            said.and_then(|said| said.strip_suffix(" would be lost"))
                .map_or(lost.clone(), str::to_owned)
        };
        let said = || of(&repo);
        std::fs::create_dir(&repo).unwrap();
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        assert_eq!(said(), "1 change not committed and 2 commits not pushed");
        // Committed and pushed, nothing is lost.
        let bare = directory.path().join("remote.git");
        std::fs::create_dir(&bare).unwrap();
        git_in(&bare, &["init", "-q", "--bare"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "three"]);
        git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&["push", "-q", "origin", "HEAD:refs/heads/main"]);
        git(&["fetch", "-q", "origin"]);
        assert_eq!(said(), "");
        git(&["checkout", "-q", "--detach"]);
        git(&["commit", "-q", "--allow-empty", "-m", "loose"]);
        assert_eq!(said(), "1 commit not pushed");
        // What a sandbox's fetch brought is nowhere else; what git or a person
        // fetched from a remote under another name is there.
        for (name, lost) in [
            ("refs/remotes/sandbox/work", "1 commit not pushed"),
            ("refs/remotes/sandbox-kept/work-1", "1 commit not pushed"),
            ("refs/prefetch/remotes/origin/main", ""),
            ("refs/pull/7/head", ""),
        ] {
            git(&["update-ref", name, "HEAD"]);
            git(&["checkout", "-q", "-"]);
            assert_eq!(said(), lost, "{name}");
            git(&["checkout", "-q", "-"]);
            git(&["update-ref", "-d", name]);
        }
        git(&["checkout", "-q", "-"]);
        std::fs::write(repo.join("a.txt"), "b").unwrap();
        git(&["stash", "-q"]);
        std::fs::write(repo.join("a.txt"), "c").unwrap();
        git(&["stash", "-q"]);
        assert_eq!(said(), "2 stashes");
        // Its log expired, and the last one is still there.
        git(&["reflog", "expire", "--expire=now", "refs/stash"]);
        assert_eq!(said(), "1 stash");
        // A linked worktree as the folder: the repository it is of stays.
        let linked = directory.path().join("linked");
        let path = linked.display().to_string();
        git(&["worktree", "add", "-q", "-b", "linked", &path]);
        git_in(&linked, &["commit", "-q", "--allow-empty", "-m", "on it"]);
        std::fs::write(linked.join("a.txt"), "c").unwrap();
        assert_eq!(of(&linked), "1 change not committed");
        git_in(&linked, &["checkout", "-q", "--detach"]);
        git_in(&linked, &["commit", "-q", "--allow-empty", "-m", "loose"]);
        assert_eq!(
            of(&linked),
            "1 change not committed and 1 commit not pushed"
        );
        // Outside the folder that goes, its files stay, and its commits go.
        assert_eq!(said(), "1 stash and 2 commits not pushed");
        git(&["worktree", "remove", "--force", &path]);
        git(&["branch", "-q", "-D", "linked"]);
        git(&["update-ref", "-d", "refs/stash"]);
        git(&["worktree", "add", "-q", "--detach", "trees/one"]);
        assert_eq!(said(), "");
        std::fs::write(repo.join("trees/one/a.txt"), "c").unwrap();
        assert_eq!(said(), "1 change not committed");
        std::fs::write(repo.join(".git/info/exclude"), "trees\n").unwrap();
        assert_eq!(said(), "1 change not committed");
        std::fs::remove_dir_all(repo.join("trees/one")).unwrap();
        assert_eq!(said(), "");
        // One git cannot read says nothing about its work; one gone has none.
        std::fs::remove_file(repo.join(".git/HEAD")).unwrap();
        assert!(said().contains("could not be read"), "{}", said());
        assert_eq!(of(&directory.path().join("gone")), "");
    }

    #[test]
    fn plans_name_their_project_and_whether_its_folder_goes() {
        let lines = vec!["a".to_owned()];
        let plan = format!("groceries:1:{}", digest(&lines));
        assert_eq!(parse_plan(&plan).unwrap(), ("groceries".into(), true));
        assert!(parse_plan("groceries").is_err());
        assert!(parse_plan("../x:1:00").is_err());
        assert_ne!(digest(&lines), digest(&["b".to_owned()]));
    }
}
