//! `vendetta sandbox …`: building the image and creating, starting, stopping,
//! and removing project sandboxes, and moving branches in and out of their
//! clones. The host never runs git inside a clone: it only fetches from one
//! (upload-pack, which git keeps safe for untrusted repositories) and hands
//! one a bundle the sandbox fetches itself.

use super::{
    Sandbox, Settings,
    container::run as checked,
    provisioner::{Runtime, Status},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Command as Process,
    time::Duration,
};

const DOCKERFILE: &str = include_str!("../../../../../integrations/sandbox/Dockerfile");
const ENTRYPOINT: &str = include_str!("../../../../../integrations/sandbox/entrypoint.sh");

#[derive(clap::Subcommand)]
pub enum Command {
    /// The sandbox image.
    Image {
        #[command(subcommand)]
        command: ImageCommand,
    },
    /// Clone the project, create its volumes, and start its container.
    Create { name: String },
    /// Start a stopped sandbox.
    Start {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Stop a sandbox; its agents end and resume later.
    Stop {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Move a stopped sandbox onto the current image, keeping its volumes and clone;
    /// with --stop, the conversations running in it resume after.
    Recreate {
        name: String,
        /// Stop it first if it runs.
        #[arg(long)]
        stop: bool,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Remove a sandbox's container.
    Remove {
        name: String,
        /// Also delete its volumes (login, transcripts, history) and its clone.
        #[arg(long)]
        purge: bool,
        /// With --purge, even when branches were not fetched.
        #[arg(long, requires = "purge")]
        force: bool,
    },
    /// What a new sandbox project can run on here, as JSON: the container
    /// runtime and the VMs, each available or why not.
    Runtimes,
    /// State, image, memory, and unfetched branches.
    Status {
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Run claude inside, to /login with your subscription.
    Login { name: String },
    /// Bring the sandbox's branches into your repo as refs/remotes/sandbox/*.
    Fetch {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Send a branch of your repo into the sandbox as refs/remotes/owner/*.
    Update {
        name: String,
        /// The branch; your current one by default.
        reference: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// A shell in the sandbox's clone.
    Shell { name: String },
    /// The host's attach pane: the attach command, run again whenever the
    /// sandbox runs again, a placeholder meanwhile.
    #[command(hide = true)]
    AttachPane {
        name: String,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Move every sandbox onto this install's image: stopped ones at once,
    /// running ones one at a time once their agents are idle, then resumed;
    /// old images removed. Runs as a job in the worker.
    UpdateAll {
        /// Wait for the job to end.
        #[arg(long)]
        wait: bool,
        /// Do it in this process: what the worker's job runs.
        #[arg(long, hide = true)]
        run: bool,
    },
    /// Sandbox projects: which of your projects run in a sandbox.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Attach to a sandbox of a host that runs its own Vendetta
    /// (`vendetta = true`): its agents show here; the host makes, updates,
    /// and removes it.
    Attach {
        /// The host, in [hosts].
        #[arg(value_name = "HOST")]
        on_host: String,
        /// The host's sandbox project.
        name: String,
    },
    /// Forget an attached sandbox here; nothing changes on its host.
    Detach {
        /// The attached sandbox.
        name: String,
    },
    /// What a host attached to this one's sandboxes asks of it over SSH.
    #[command(hide = true)]
    Attached {
        #[command(subcommand)]
        command: AttachedCommand,
    },
}

/// The host's side of an attached sandbox (`vendetta-provision-ssh`'s
/// attached mode): only this Vendetta's own sandboxes, never one it is
/// attached to itself.
#[derive(clap::Subcommand)]
pub enum AttachedCommand {
    /// `{NAME: {status, image, labels}}` of those that exist, as JSON.
    Containers { names: Vec<String> },
    /// What its sandboxes run, `{os, arch}`, as JSON.
    Describe,
    /// `{NAME: {cpu, memory, memory_limit, disk}}` of the running ones named, and each
    /// --sized one's writable layer, as JSON.
    Stats {
        #[arg(long)]
        sized: Vec<String>,
        #[arg(last = true)]
        running: Vec<String>,
    },
    /// A command in the sandbox: a binary-safe pipe, or with --terminal on one.
    Exec {
        #[arg(long)]
        terminal: bool,
        /// NAME=VALUE, on the terminal.
        #[arg(long, value_name = "NAME=VALUE", requires = "terminal")]
        env: Vec<String>,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        workdir: Option<PathBuf>,
        name: String,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

#[derive(clap::Subcommand)]
pub enum ProjectCommand {
    /// Run a project in a sandbox: an existing one, a new empty one, or a clone.
    #[command(group(clap::ArgGroup::new("source").required(true).args(["existing", "new", "clone"])))]
    Add {
        /// The project's name: required with --new; with --clone, its URL's by default.
        /// Typed as you like: it becomes lowercase, with '-' for spaces and other characters.
        name: Option<String>,
        /// A folder of yours: its git repository. Its sandbox takes the folder's name, folded the same way.
        #[arg(long, value_name = "DIR")]
        existing: Option<PathBuf>,
        /// An empty repository in ~/projects/NAME.
        #[arg(long)]
        new: bool,
        /// Clone URL into ~/projects/NAME.
        #[arg(long, value_name = "URL")]
        clone: Option<String>,
        /// With --existing, make a folder that is not a git repository one first:
        /// git init and one commit of what is there.
        #[arg(long)]
        make_git: bool,
        /// This sandbox's memory limit, as 512m or 2g.
        #[arg(long)]
        memory: Option<String>,
        /// The admin acts in this Vendetta: an existing folder must be in this home.
        #[arg(long, hide = true)]
        remote: bool,
        /// Run it on this SSH host of [hosts], not this host.
        #[arg(long = "host", value_name = "HOST")]
        on_host: Option<String>,
        /// Its runtime, kept for good: docker, podman, vm (a full VM), or
        /// microvm; [sandboxes] runtime by default.
        #[arg(long, value_name = "RUNTIME")]
        runtime: Option<String>,
        /// A VM's vCPUs ([vms] cpus by default).
        #[arg(long)]
        cpus: Option<u32>,
        /// A VM's OS disk, thin, as 40G ([vms] disk by default).
        #[arg(long)]
        disk: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Remove a sandbox project: its container, volumes, and clone, and its
    /// folder when Vendetta made it (new or cloned). The plan says first what
    /// would be lost.
    Remove {
        name: String,
        /// For a folder you brought (--existing), delete it too.
        #[arg(long)]
        delete_folder: bool,
        /// Print the plan as JSON and remove nothing.
        #[arg(long)]
        plan: bool,
        /// Remove only while the plan is this one (as --plan printed it).
        #[arg(long, value_name = "PLAN")]
        expect: Option<String>,
        /// Confirm without a terminal, as typing NAME would.
        #[arg(long, value_name = "NAME")]
        confirm: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Change a sandbox project: the tags agents select its sandbox by, and
    /// its size, applied when its sandbox is next recreated.
    Set {
        name: String,
        /// Its tags, comma-separated, replacing what it had; "" for none.
        #[arg(long, value_name = "TAGS")]
        tags: Option<String>,
        /// Its memory limit (a VM's RAM), as 2g; "" for `[sandboxes]`' (a VM's `[vms]`').
        #[arg(long, value_name = "SIZE")]
        memory: Option<String>,
        /// A VM sandbox's vCPUs; 0 for `[vms]`'.
        #[arg(long, value_name = "N")]
        cpus: Option<u32>,
        /// A VM sandbox's OS disk, as 20G; "" for `[vms]`'.
        #[arg(long, value_name = "SIZE")]
        disk: Option<String>,
    },
    /// The sandbox projects, as JSON.
    List {
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
}

/// Changes a project's size: "" (or 0 vCPUs) goes back to the default;
/// vCPUs and a disk only for a VM runtime.
fn set_size(
    settings: &super::Settings,
    entry: &mut super::projects::Entry,
    memory: Option<&str>,
    cpus: Option<u32>,
    disk: Option<&str>,
) -> Result<()> {
    let runtime = if entry.on_host.is_some() {
        None
    } else {
        Some(entry.runtime.as_deref().unwrap_or(&settings.runtime))
    };
    let vm = runtime.is_some_and(super::is_vm);
    let memory = memory.map(|value| (!value.trim().is_empty()).then(|| value.trim().to_owned()));
    let cpus = cpus.map(|value| (value != 0).then_some(value));
    let disk = disk.map(|value| (!value.trim().is_empty()).then(|| value.trim().to_owned()));
    if !vm && (cpus.flatten().is_some() || disk.clone().flatten().is_some()) {
        bail!("--cpus and --disk size a VM sandbox only");
    }
    super::validate_size(
        "sandbox project set",
        cpus.flatten(),
        memory.clone().flatten().as_deref(),
        disk.clone().flatten().as_deref(),
    )?;
    if let Some(memory) = memory {
        entry.memory = memory;
    }
    if let Some(cpus) = cpus {
        entry.cpus = cpus;
    }
    if let Some(disk) = disk {
        entry.disk = disk;
    }
    Ok(())
}

#[derive(clap::Subcommand)]
pub enum ImageCommand {
    /// Pull CI's image of this install's commit, or with --local build it here
    /// with this install's vendetta and the programs the image runs beside it.
    Build {
        /// Build here instead of pulling: for an install of an unpushed commit
        /// or uncommitted changes, or a change to the image itself.
        #[arg(long)]
        local: bool,
        /// The Claude Code version to pin (a local build).
        #[arg(long, requires = "local")]
        claude: Option<String>,
    },
    /// Get the image again when this install's differs from the last one,
    /// and move stopped sandboxes onto it; running ones are named, never stopped.
    Refresh,
    /// Prints this build's image sources hash, if it has one: a worker whose
    /// binary an install replaced asks the installed one.
    #[command(hide = true)]
    Sources,
}

/// What `image build` made or pulled last: the tag new and recreated sandboxes run.
#[derive(Clone, Serialize, Deserialize)]
pub struct Built {
    pub tag: String,
    pub id: String,
    /// A pulled image's commit and sources hash; none for a local build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<String>,
    /// Built here from binaries compiled from the install's checkout, as CI
    /// builds them: current, as a pulled one is, while its sources are the install's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compiled: bool,
}

/// The commit this install was built from and the hash of its image's sources
/// (`integrations/sandbox/sources.sh`): `install.sh` sets them from a clean
/// checkout. None for any other build.
pub const REVISION: Option<&str> = option_env!("VENDETTA_REVISION");
pub(crate) const SOURCES: Option<&str> = option_env!("VENDETTA_IMAGE_SOURCES");

/// Where this worker's sandboxes' image is recorded: the admin's own in
/// `sandboxes/image.json`; a person's, the admin's `people/image.json`.
pub(crate) fn built_file(state: &Path) -> PathBuf {
    match vendetta_base::settings::person::current() {
        Some(person) => person
            .root
            .parent()
            .map_or_else(|| state.join("people"), Path::to_path_buf)
            .join("image.json"),
        None => state.join("sandboxes/image.json"),
    }
}

/// Where the image of `runtime`'s sandboxes is recorded: a VM runtime's,
/// the `guest` target, in `sandboxes/image-guest.json`; a container
/// runtime's as [`built_file`].
pub(crate) fn built_file_for(state: &Path, runtime: &str) -> PathBuf {
    if super::is_vm(runtime) && !vendetta_base::settings::person::is_person() {
        return state.join("sandboxes").join(GUEST_BUILT);
    }
    built_file(state)
}

/// A VM runtime's image record, beside the container one.
pub(super) const GUEST_BUILT: &str = "image-guest.json";

/// What a host VM's image adds to `[sandboxes] image` and `registry`: the
/// `host` target, `vendetta-sandbox-host`.
pub(crate) const HOST_SUFFIX: &str = "-host";

/// The image hosts of `kind` boot, got as the sandbox image is: built by
/// that kind's provisioner through the host contract, pulled and kept
/// through its sandbox calls, recorded in `hosts/image.json`: its tag.
pub(crate) fn host_image(config: &vendetta_base::config::Config, kind: &str) -> Result<String> {
    ensure!(
        !vendetta_base::settings::person::is_person(),
        "image_unavailable: only the admin makes hosts"
    );
    let state = vendetta_protocol::state_directory();
    let mut settings = config.sandboxes.clone();
    settings.image = format!("{}{HOST_SUFFIX}", settings.image);
    if !settings.registry.is_empty() {
        settings.registry = format!("{}{HOST_SUFFIX}", settings.registry);
    }
    settings.projects.clear();
    let context = Sandboxes {
        runtime: Runtime {
            host_image: true,
            ..Runtime::named(&settings, kind)?
        },
        instance: super::instance(&state),
        built: crate::hosts::made::directory(&state)?.join("image.json"),
        settings,
        state,
    };
    if !image_current(&context)? {
        obtain(&context, None)?;
    }
    Ok(context.image()?.tag)
}

/// What a VM image's name and registry add to `[sandboxes] image` and
/// `registry`: CI publishes the `guest` target as `vendetta-sandbox-guest`.
pub(crate) const GUEST_SUFFIX: &str = "-guest";

/// The container runtime of this host's own sandboxes' images: `[sandboxes]
/// runtime` unless that is a VM's, then `[vms] images`.
pub(crate) fn container_runtime(settings: &Settings) -> String {
    if super::is_vm(&settings.runtime) || settings.runtime == super::NO_RUNTIME {
        settings.vms.images.clone()
    } else {
        settings.runtime.clone()
    }
}

#[derive(Clone)]
pub struct Sandboxes {
    pub settings: Settings,
    pub runtime: Runtime,
    pub state: PathBuf,
    pub instance: String,
    /// Where `image build` records what it made: people's sandboxes run the
    /// image the admin builds for them, in Podman, whatever the admin's own run.
    pub built: PathBuf,
}

impl Sandboxes {
    pub fn load(config: Option<PathBuf>) -> Result<Self> {
        let settings = super::settings(config)?;
        let state = vendetta_protocol::state_directory();
        Ok(Self {
            runtime: Runtime::new(&settings)?,
            instance: super::instance(&state),
            built: built_file_for(&state, &settings.runtime),
            settings,
            state,
        })
    }

    /// The image's name: `[sandboxes] image`, with [`GUEST_SUFFIX`] for a
    /// VM runtime's.
    pub(crate) fn image_name(&self) -> String {
        format!("{}{}", self.settings.image, self.suffix())
    }

    /// Where CI publishes this runtime's image; empty to build it here.
    pub fn registry(&self) -> String {
        if self.settings.registry.is_empty() {
            return String::new();
        }
        format!("{}{}", self.settings.registry, self.suffix())
    }

    fn suffix(&self) -> &'static str {
        if super::is_vm(&self.runtime.driver.name) {
            GUEST_SUFFIX
        } else {
            ""
        }
    }

    /// The context of `sandbox`'s image: a VM's is the `guest` target,
    /// through its runtime, with its own record; an SSH host's is this
    /// host's container image, copied there.
    pub(crate) fn images_for(&self, sandbox: &Sandbox) -> Result<Self> {
        self.for_runtime(&image_runtime(&self.settings, sandbox))
    }

    /// This context on provisioner `runtime`, with its image and record.
    pub(crate) fn for_runtime(&self, runtime: &str) -> Result<Self> {
        if runtime == self.runtime.driver.name {
            return Ok(self.clone());
        }
        Ok(Self {
            runtime: Runtime::named(&self.settings, runtime)?,
            built: built_file_for(&self.state, runtime),
            ..self.clone()
        })
    }

    /// The admin's context for people's image: rootless Podman, recorded in
    /// `people/image.json`, never the admin's own sandboxes' image.
    pub(crate) fn for_people(config: Option<PathBuf>) -> Result<Self> {
        let mut settings = super::settings(config)?;
        let people = super::provisioner::people();
        if settings.runtime != people {
            settings.runtime = people;
            settings.runtime_path = None;
        }
        settings.projects.clear();
        let state = vendetta_protocol::state_directory();
        Ok(Self {
            runtime: Runtime::new(&settings)?,
            instance: super::instance(&state),
            built: crate::people::person::people_root(&state).join("image.json"),
            settings,
            state,
        })
    }

    pub fn sandbox(&self, name: &str) -> Result<Sandbox> {
        Sandbox::new(&self.settings, name, &self.state)
    }

    fn built_path(&self) -> PathBuf {
        self.built.clone()
    }

    pub fn built(&self) -> Result<Option<Built>> {
        match std::fs::read(self.built_path()) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The container, refused unless this instance made it for this sandbox;
    /// an attached sandbox's, as its host's Vendetta tells of its own.
    pub fn owned(&self, sandbox: &Sandbox) -> Result<Option<super::provisioner::Container>> {
        let Some(container) = self.on(sandbox)?.inspect(&sandbox.container)? else {
            return Ok(None);
        };
        if sandbox.attached {
            return Ok(Some(container));
        }
        ensure!(
            container.instance == self.instance && container.sandbox == sandbox.name,
            "{} was not made by this Vendetta for sandbox {}; leaving it alone",
            sandbox.container,
            sandbox.name
        );
        Ok(Some(container))
    }

    /// The runtime `sandbox` runs on: its host's, or its project's here.
    pub fn on(&self, sandbox: &Sandbox) -> Result<Runtime> {
        if sandbox.remote() || sandbox.runtime != self.runtime.driver.name {
            Runtime::for_sandbox(&self.settings, sandbox)
        } else {
            Ok(self.runtime.clone())
        }
    }

    /// Whether `container` runs the image last built: on a host, as the host
    /// names its copy.
    pub(crate) fn runs_built(
        &self,
        sandbox: &Sandbox,
        container: &super::provisioner::Container,
        built: &Built,
    ) -> bool {
        if !sandbox.remote() {
            // The runtime's socket and its CLI may word one id with or
            // without its digest's name.
            let id = |id: &str| id.trim_start_matches("sha256:").to_owned();
            return id(&container.image) == id(&built.id);
        }
        self.on(sandbox)
            .and_then(|runtime| runtime.image_id(&built.tag))
            .ok()
            .flatten()
            .is_some_and(|id| super::ssh_hosts::same_image(&id, &container.image))
    }

    /// The image new containers run, once it is known to exist.
    fn image(&self) -> Result<Built> {
        let built = self
            .built()?
            .context("No sandbox image yet: run vendetta sandbox image refresh")?;
        ensure!(
            self.runtime.image_id(&built.tag)?.is_some(),
            "The image {} is gone: run vendetta sandbox image refresh",
            built.tag
        );
        Ok(built)
    }

    /// Makes and starts its container. Returns whether its Claude is its
    /// own login: as the admin's resolver says when it is made.
    fn run(&self, sandbox: &Sandbox) -> Result<bool> {
        let images = self.images_for(sandbox)?;
        let built = images.image()?;
        let mut sandbox = sandbox.clone();
        sandbox.own_claude = proxies_ready(&sandbox)?;
        sandbox.write_instructions(&self.settings.instructions)?;
        let runtime = self.on(&sandbox)?;
        if sandbox.remote() {
            super::ssh_hosts::ensure_image(&images.runtime, &runtime, &sandbox, &built.tag)?;
            super::ssh_hosts::own_volumes(&runtime, &sandbox, &built.tag)?;
        }
        // A VM's OS disk is its project's size.
        runtime
            .with_disk(sandbox.disk.as_deref())
            .create(super::provisioner::spec(
                &sandbox,
                &built.tag,
                &self.instance,
            ))?;
        if !sandbox.mounts() {
            finish_box(self, &sandbox)?;
        }
        Ok(sandbox.own_claude)
    }
}

pub fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    if let Some(done) = super::remote::command(&command) {
        return done;
    }
    if let Command::Project { command } = command {
        return project(config, command);
    }
    if let Command::Attached { command } = command {
        return super::attached::serve(config, command);
    }
    if let Command::Attach { on_host, name } = command {
        return super::attached::attach(config, &on_host, &name);
    }
    if let Command::Detach { name } = command {
        return super::attached::detach(&name);
    }
    if let Command::Runtimes = command {
        let settings = super::settings(config)?;
        let listed = super::runtimes::listed(&settings, |name| {
            super::provisioner::Runtime::named(&settings, name)
                .and_then(|runtime| runtime.describe())
        });
        println!("{}", serde_json::to_string_pretty(&listed)?);
        return Ok(());
    }
    if let Command::UpdateAll { wait, run } = command {
        if run {
            let client = super::updates::worker().ok();
            return super::updates::run(config, client.as_ref());
        }
        return super::updates::command(config, wait);
    }
    // Needs no configuration: a pane must not end for want of one.
    if let Command::AttachPane { name, argv } = &command {
        return super::attach::run(name, argv);
    }
    if let Command::Image {
        command: ImageCommand::Sources,
    } = &command
    {
        println!("{}", SOURCES.unwrap_or_default());
        return Ok(());
    }
    let context = Sandboxes::load(config)?;
    match command {
        Command::Image {
            command: ImageCommand::Build { local, claude },
        } => {
            if local {
                build(&context, claude.as_deref())
            } else {
                obtain(&context, None)
            }
        }
        Command::Image {
            command: ImageCommand::Refresh,
        } => refresh(&context),
        Command::Image {
            command: ImageCommand::Sources,
        } => unreachable!(),
        Command::Create { name } => {
            let sandbox = context.sandbox(&name)?;
            refuse_attached(&sandbox, "made")?;
            create(&context, &sandbox)?;
            linked(&context, &sandbox);
            Ok(())
        }
        Command::Start { name, .. } => {
            let sandbox = context.sandbox(&name)?;
            start(&context, &sandbox)?;
            linked(&context, &sandbox);
            println!("Started {name}");
            Ok(())
        }
        Command::Stop { name, .. } => {
            let sandbox = context.sandbox(&name)?;
            // An attached sandbox's host says whether there is one.
            if !sandbox.attached {
                context.owned(&sandbox)?.context("No such sandbox")?;
            }
            context.on(&sandbox)?.stop(&sandbox.container)?;
            println!("Stopped {name}");
            Ok(())
        }
        Command::Recreate { name, stop, .. } => {
            let sandbox = context.sandbox(&name)?;
            refuse_attached(&sandbox, "updated")?;
            let running = context
                .owned(&sandbox)?
                .is_some_and(|container| container.status == Status::Running);
            // Its open conversations, resumed on the same conversations after.
            let restore = if running && stop {
                super::updates::running_conversations(&name)
            } else {
                super::updates::Restore::default()
            };
            recreate(&context, &sandbox, stop)?;
            linked(&context, &sandbox);
            super::updates::resume(&context, &sandbox, &restore);
            Ok(())
        }
        Command::Remove { name, purge, force } => {
            let sandbox = context.sandbox(&name)?;
            refuse_attached(&sandbox, "removed")?;
            remove(&context, &sandbox, purge, force)
        }
        Command::Status { name, json } => status(&context, name.as_deref(), json),
        Command::Login { name } => {
            refuse_attached(&context.sandbox(&name)?, "logged in to Claude")?;
            let sandbox = running(&context, &name)?;
            interactive(&context, &sandbox, &[super::provisioner::CLAUDE])
        }
        Command::Shell { name } => {
            let sandbox = running(&context, &name)?;
            interactive(&context, &sandbox, &[super::provisioner::BASH])
        }
        Command::Fetch { name, .. } => {
            let sandbox = context.sandbox(&name)?;
            refuse_attached(&sandbox, "fetched from")?;
            let fetched = fetch(&context, &sandbox)?;
            println!("Fetched {fetched} branches into refs/remotes/sandbox/");
            Ok(())
        }
        Command::Update {
            name, reference, ..
        } => {
            refuse_attached(&context.sandbox(&name)?, "sent branches")?;
            let sandbox = running(&context, &name)?;
            let branch = update(&context, &sandbox, reference.as_deref())?;
            println!("Sent {branch} to {name} as refs/remotes/owner/{branch}");
            Ok(())
        }
        Command::AttachPane { .. } => unreachable!(),
        Command::UpdateAll { .. }
        | Command::Runtimes
        | Command::Project { .. }
        | Command::Attach { .. }
        | Command::Detach { .. }
        | Command::Attached { .. } => unreachable!(),
    }
}

fn project(config: Option<PathBuf>, command: ProjectCommand) -> Result<()> {
    use super::container::{self, Source};
    match command {
        ProjectCommand::Add {
            name,
            existing,
            new,
            clone,
            make_git,
            memory,
            remote,
            on_host,
            runtime,
            cpus,
            disk,
            ..
        } => {
            let source = match (existing, new, clone) {
                (Some(folder), _, _) => Source::Existing(folder),
                (_, true, _) => {
                    Source::New(name.clone().context("--new needs the project's name")?)
                }
                (_, _, Some(url)) => Source::Clone {
                    url,
                    name: name.clone(),
                },
                _ => bail!("Say where the project comes from: --existing, --new, or --clone"),
            };
            let placement = container::Placement {
                memory,
                on_host,
                runtime,
                cpus,
                disk,
            };
            let plan = container::resolve(config.clone(), source, make_git, remote, placement)?;
            if let Some(name) = &name {
                ensure!(
                    vendetta_protocol::sandbox_name(name).as_deref() == Some(plan.name.as_str()),
                    "{} is named {}: a sandbox project takes its folder's name",
                    plan.repo.display(),
                    plan.name
                );
            }
            container::create(config, &plan)
        }
        ProjectCommand::Remove {
            name,
            delete_folder,
            plan,
            expect,
            confirm,
            ..
        } => {
            let removal = container::removal(config.clone(), &name, delete_folder)?;
            if plan {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"plan": removal.plan, "lines": removal.lines,
                        "warnings": removal.warnings, "folder": removal.folder,
                        "folder_optional": removal.folder_optional,
                        "delete_folder": removal.delete_folder})
                    )?
                );
                return Ok(());
            }
            println!("Removing sandbox project {name}:");
            for line in removal
                .lines
                .iter()
                .filter(|line| !removal.warnings.contains(line))
            {
                println!("  {line}");
            }
            for warning in &removal.warnings {
                println!("Warning: {warning}");
            }
            match confirm {
                Some(typed) => ensure!(typed == name, "--confirm must be {name}"),
                None => {
                    use std::io::{BufRead, IsTerminal, Write};
                    ensure!(
                        std::io::stdin().is_terminal(),
                        "Removing a sandbox project needs a terminal to confirm, or --confirm {name}"
                    );
                    print!("Type {name} to remove: ");
                    std::io::stdout().flush()?;
                    let mut line = String::new();
                    std::io::stdin().lock().read_line(&mut line)?;
                    ensure!(line.trim() == name, "Not removed");
                }
            }
            container::remove(config, expect.as_deref().unwrap_or(&removal.plan))
        }
        ProjectCommand::Set {
            name,
            tags,
            memory,
            cpus,
            disk,
        } => {
            if tags.is_none() && memory.is_none() && cpus.is_none() && disk.is_none() {
                bail!("Say what to change: --tags, --memory, --cpus, --disk");
            }
            let tags: Option<Vec<String>> = tags.map(|tags| {
                tags.split(',')
                    .map(|tag| tag.trim().to_owned())
                    .filter(|tag| !tag.is_empty())
                    .collect()
            });
            if let Some(tags) = &tags {
                super::validate_tags("--tags", tags)?;
            }
            let state = vendetta_protocol::state_directory();
            let loaded = vendetta_base::config::Config::load(config.clone())?;
            let settings = &loaded.sandboxes;
            super::projects::update(&state, |projects| {
                let entry = projects
                    .get_mut(&name)
                    .with_context(|| format!("{name} is not a sandbox project"))?;
                set_size(settings, entry, memory.as_deref(), cpus, disk.as_deref())?;
                if let Some(tags) = &tags {
                    entry.tags = tags.clone();
                }
                Ok(())
            })?;
            match &tags {
                Some(tags) if tags.is_empty() => println!("{name} has no tags"),
                Some(tags) => println!("{name} is tagged {}", tags.join(", ")),
                None => {}
            }
            if memory.is_some() || cpus.is_some() || disk.is_some() {
                println!("{name}'s size applies when its sandbox is next recreated");
            }
            Ok(())
        }
        ProjectCommand::List { .. } => {
            let context = Sandboxes::load(config)?;
            use vendetta_protocol::rpc::people as wire;
            let sandboxes = wire::SandboxList {
                sandboxes: status_entries(&context, None)?
                    .into_iter()
                    .map(|entry| wire::SandboxEntry {
                        name: entry["name"].as_str().unwrap_or_default().to_owned(),
                        state: serde_json::from_value(entry["state"].clone())
                            .unwrap_or(wire::SandboxProjectState::Unreachable),
                        image_current: entry["image_current"] == true,
                        memory: entry["memory"].as_str().unwrap_or_default().to_owned(),
                        error: entry["error"].as_str().map(str::to_owned),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&container::listing(&sandboxes)?)?
            );
            Ok(())
        }
    }
}

/// Refuses what only the host's own Vendetta does to an attached sandbox.
pub(super) fn refuse_attached(sandbox: &Sandbox, what: &str) -> Result<()> {
    if let (true, Some((on, settings))) = (sandbox.attached, &sandbox.on_host) {
        bail!(
            "sandbox_attached: {} is the host {on}'s own Vendetta's sandbox and is {what} there \
             (ssh {} vendetta sandbox …); here it is only attached",
            sandbox.name,
            settings.ssh
        );
    }
    Ok(())
}

fn running(context: &Sandboxes, name: &str) -> Result<Sandbox> {
    let sandbox = context.sandbox(name)?;
    let container = context.owned(&sandbox)?.context("No such sandbox")?;
    ensure!(
        container.status == Status::Running,
        "{name} is not running: vendetta sandbox start {name}"
    );
    Ok(sandbox)
}

fn interactive(context: &Sandboxes, sandbox: &Sandbox, command: &[&str]) -> Result<()> {
    let status = context
        .on(sandbox)?
        .interactive_command(&sandbox.container, &sandbox.clone, command)?
        .status()?;
    std::process::exit(status.code().unwrap_or(1));
}

/// Which of the Dockerfile's targets a build makes: a host VM's `host`, a
/// VM sandbox's `guest`, else the container sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Sandbox,
    Guest,
    Host,
}

impl Target {
    /// The binaries its context holds beside `vendetta`, from the install's bin folder.
    fn binaries(self) -> &'static [&'static str] {
        const SANDBOX: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
        ];
        const GUEST: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
            "vendetta-guest",
        ];
        const HOST: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
            "vendetta-guest",
            "vendetta-provision-podman",
        ];
        match self {
            Self::Sandbox => SANDBOX,
            Self::Guest => GUEST,
            Self::Host => HOST,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

impl Sandboxes {
    /// The target this context's image is.
    pub(super) fn target(&self) -> Target {
        if self.runtime.host_image {
            Target::Host
        } else if super::is_vm(&self.runtime.driver.name) {
            Target::Guest
        } else {
            Target::Sandbox
        }
    }
}

/// The build context's files for `target`: a VM's adds the guest agent, a
/// host's also its Podman provisioner.
fn context_files(target: Target) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let executable = installed_exe()?;
    context_files_of(&executable, target)
}

/// [`context_files`] of the install whose `vendetta` is `executable`.
fn context_files_of(executable: &Path, target: Target) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let bin = executable.parent().context("No install directory")?;
    let mut files = vec![
        ("Dockerfile", DOCKERFILE.as_bytes().to_vec()),
        (
            "integrations/sandbox/entrypoint.sh",
            ENTRYPOINT.as_bytes().to_vec(),
        ),
        ("vendetta", std::fs::read(executable)?),
    ];
    for name in target.binaries() {
        files.push((
            name,
            std::fs::read(bin.join(name)).with_context(|| {
                format!(
                    "{name} is not installed beside vendetta: install Vendetta again (install.sh)"
                )
            })?,
        ));
    }
    Ok(files)
}

fn context_hash(files: &[(&str, Vec<u8>)]) -> String {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    for (name, bytes) in files {
        hash.update(name.as_bytes());
        hash.update(bytes);
    }
    let digest = hash.finalize();
    digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The tag this install's image has, without a pinned Claude.
fn tag_prefix(context: &Sandboxes, hash: &str) -> String {
    format!(
        "{}:{}-{hash}",
        context.image_name(),
        env!("CARGO_PKG_VERSION")
    )
}

/// This install's `vendetta`: once an install replaced the running binary, the
/// one at its path, whose link names the old inode with " (deleted)".
pub(crate) fn installed_exe() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    Ok(
        match executable
            .to_str()
            .and_then(|path| path.strip_suffix(" (deleted)"))
        {
            Some(path) => PathBuf::from(path),
            None => executable,
        },
    )
}

#[cfg(feature = "test-hooks")]
vendetta_instance::instance_local! {
    /// A test's install, which has no build context: its images' hash.
    static INSTALL_HASH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
}

/// Judges this instance's images by `hash`, as its install's build context's:
/// for a test, whose binary is no install.
#[cfg(feature = "test-hooks")]
pub fn install_as(hash: &str) {
    *INSTALL_HASH.lock().unwrap() = Some(hash.to_owned());
}

/// The hash of this install's build context for `target`, read again only
/// when its binaries change: a worker asks on every listing.
fn install_hash(target: Target) -> Result<String> {
    #[cfg(feature = "test-hooks")]
    if let Some(hash) = INSTALL_HASH.lock().unwrap().clone() {
        return Ok(hash);
    }
    /// Each binary's size and modification time, and the hash they made.
    type Cached = Option<(Vec<(u64, i64, i64)>, String)>;
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<[Cached; 3]> = std::sync::Mutex::new([None, None, None]);
    }
    let executable = installed_exe()?;
    let bin = executable.parent().context("No install directory")?;
    let key = std::iter::once(executable.clone())
        .chain(target.binaries().iter().map(|name| bin.join(name)))
        .map(|path| binary_key(&path))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, hash)) = cache[target.index()].as_ref()
        && *cached == key
    {
        return Ok(hash.clone());
    }
    let hash = context_hash(&context_files(target)?);
    cache[target.index()] = Some((key, hash.clone()));
    Ok(hash)
}

/// Whether the image last built is this install's, as `image build` would
/// make it now, whether or not the runtime still has it.
pub(crate) fn built_is_current(context: &Sandboxes, built: &Built) -> Result<bool> {
    let sources = installed_sources()?;
    built_matches(
        context,
        built,
        &install_hash(context.target())?,
        sources.as_deref(),
    )
}

/// The image sources hash of this install's `vendetta`: this build's own
/// until an install replaces it, then the installed one's, asked once per
/// install. A worker outlives installs; what it judges current is the
/// install, as `image refresh` and `people update` get it.
fn installed_sources() -> Result<Option<String>> {
    sources_of(&std::env::current_exe()?, &installed_exe()?)
}

/// [`installed_sources`] for a process running `running` whose install's
/// `vendetta` is `installed`.
fn sources_of(running: &Path, installed: &Path) -> Result<Option<String>> {
    if running == installed {
        return Ok(SOURCES.map(str::to_owned));
    }
    let key = binary_key(installed)?;
    type Cached = Option<(PathBuf, (u64, i64, i64), Option<String>)>;
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    }
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((path, cached, sources)) = cache.as_ref()
        && path == installed
        && *cached == key
    {
        return Ok(sources.clone());
    }
    let mut asked = vendetta_instance::command(installed);
    asked.args(["sandbox", "image", "sources"]);
    let ran = vendetta_provision::bounded(asked, std::time::Duration::from_secs(5))?;
    // An install that cannot say has none: no pulled image is its.
    let sources = ran
        .success()
        .then(|| ran.stdout.trim().to_owned())
        .filter(|sources| !sources.is_empty());
    *cache = Some((installed.to_owned(), key, sources.clone()));
    Ok(sources)
}

/// A binary's size and modification time: it changes with each install.
pub(crate) fn binary_key(path: &Path) -> std::io::Result<(u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| (m.len(), m.mtime(), m.mtime_nsec()))
}

/// A pulled image is current when its sources are this install's and this
/// install still pulls; a local one when its context's hash is this install's.
fn built_matches(
    context: &Sandboxes,
    built: &Built,
    hash: &str,
    sources: Option<&str>,
) -> Result<bool> {
    if let Some(pulled) = &built.sources {
        let ours = Some(pulled.as_str()) == sources;
        if built.compiled {
            // Built for the proxy's mode then: the tag's last part says which.
            let token = context.settings.claude_proxy == super::ProxyMode::Token;
            return Ok(ours && built.tag.ends_with("-token") == token);
        }
        return Ok(ours && pulls(context, None));
    }
    let expected = tag_prefix(context, hash);
    // The proxy's mode is the tag's last part: an image of the other mode is stale.
    let token = context.settings.claude_proxy == super::ProxyMode::Token;
    let rest = built.tag.strip_prefix(&expected);
    let ours = rest.is_some_and(|rest| {
        let rest = rest
            .strip_suffix("-token")
            .filter(|_| token)
            .or((!token).then_some(rest));
        rest.is_some_and(|rest| {
            !rest.ends_with("-token") && (rest.is_empty() || rest.starts_with("-claude"))
        })
    });
    Ok(ours)
}

/// Whether the image last built is this install's and still there. A
/// person's sandboxes run whatever the admin built last, while it is there:
/// only the admin builds, and `people update` builds again.
pub fn image_current(context: &Sandboxes) -> Result<bool> {
    let Some(built) = context.built()? else {
        return Ok(false);
    };
    let ours = vendetta_base::settings::person::is_person() || built_is_current(context, &built)?;
    Ok(ours && context.runtime.image_id(&built.tag)?.is_some())
}

/// The Claude version a tag pins (`…-claudeVERSION[-token]`), if any.
pub(super) fn pinned_claude(tag: &str) -> Option<&str> {
    let (_, rest) = tag.rsplit_once(':')?;
    let (_, pinned) = rest.split_once("-claude")?;
    let pinned = pinned.strip_suffix("-token").unwrap_or(pinned);
    (!pinned.is_empty()).then_some(pinned)
}

/// After an install: the image built again when it is not this install's
/// (keeping a pinned Claude), then every stopped sandbox on another image
/// recreated onto it. A running one is named and left alone: its agents may
/// be working, and only its owner recreates it.
fn refresh(context: &Sandboxes) -> Result<()> {
    if context.settings.projects.is_empty() {
        println!("No sandboxes");
        return Ok(());
    }
    let images = current_images(context)?;
    let mut failed = Vec::new();
    for name in context.settings.projects.keys() {
        let sandbox = context.sandbox(name)?;
        let Some((_, built)) = images.get(&image_runtime(&context.settings, &sandbox)) else {
            continue;
        };
        let container = match context.owned(&sandbox) {
            Ok(Some(container)) => container,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("{name}: {error:#}");
                failed.push(name.clone());
                continue;
            }
        };
        if context.runs_built(&sandbox, &container, built) {
            continue;
        }
        match container.status {
            Status::Stopped => {
                if let Err(error) = recreate(context, &sandbox, false) {
                    eprintln!("{name}: {error:#}");
                    failed.push(name.clone());
                }
            }
            _ => println!(
                "{name} runs on an old image: recreate it once its agents are done \
                 (vendetta sandbox recreate {name} --stop)"
            ),
        }
    }
    super::updates::prune(context);
    ensure!(failed.is_empty(), "Not recreated: {}", failed.join(", "));
    Ok(())
}

/// The runtime whose image `sandbox` runs: its own here, or this host's
/// container runtime for an SSH host's, which gets a copy.
pub(crate) fn image_runtime(settings: &Settings, sandbox: &Sandbox) -> String {
    if sandbox.remote() {
        container_runtime(settings)
    } else {
        sandbox.runtime.clone()
    }
}

/// Each image the sandbox projects run, by the runtime that holds it, got
/// again when it is not this install's (keeping a pinned Claude): a VM
/// runtime's `guest` image beside the container one. A person's sandboxes
/// run the admin's image, which only the admin gets.
pub(crate) fn current_images(
    context: &Sandboxes,
) -> Result<std::collections::BTreeMap<String, (Sandboxes, Built)>> {
    let mut images = std::collections::BTreeMap::new();
    for name in context.settings.projects.keys() {
        let sandbox = context.sandbox(name)?;
        if sandbox.attached {
            continue;
        }
        let runtime = image_runtime(&context.settings, &sandbox);
        if images.contains_key(&runtime) {
            continue;
        }
        let family = context.for_runtime(&runtime)?;
        if !vendetta_base::settings::person::is_person() && !image_current(&family)? {
            let pinned = family
                .built()?
                .and_then(|built| pinned_claude(&built.tag).map(str::to_owned));
            obtain(&family, pinned.as_deref())?;
        }
        let built = family.image()?;
        images.insert(runtime, (family, built));
    }
    Ok(images)
}

/// Whether this install's image comes from CI's registry: CI builds it for
/// socket mode, the image's user 1000, and the default Claude.
fn pulls(context: &Sandboxes, claude: Option<&str>) -> bool {
    !context.registry().is_empty()
        && claude.is_none()
        && context.settings.claude_proxy == super::ProxyMode::Socket
        && context
            .runtime
            .image_user()
            .is_ok_and(|user| user == (1000, 1000))
}

/// This install's image: pulled from CI's registry when it is this install's
/// commit, else built here (token mode, a pinned Claude, a Docker user other
/// than 1000, or no registry).
pub(crate) fn obtain(context: &Sandboxes, claude: Option<&str>) -> Result<()> {
    if pulls(context, claude) {
        pull(context)
    } else {
        build(context, claude)
    }
}

/// People's image: CI's when it is this install's, else built here. An install
/// CI never published, such as one built from a private tree, has none to pull,
/// and `people update` would otherwise stop there.
pub(crate) fn obtain_for_people(context: &Sandboxes) -> Result<()> {
    if image_current(context)? {
        println!("People's sandbox image is this install's");
        return Ok(());
    }
    if !pulls(context, None) {
        return build(context, None);
    }
    pull(context).or_else(|error| {
        println!("{error:#}\nBuilding it here instead.");
        build(context, None)
    })
}

/// Pulls CI's `:latest` and uses it only when it was built from this
/// install's image sources: the same commit, or one that changed none of them.
fn pull(context: &Sandboxes) -> Result<()> {
    if vendetta_base::settings::person::is_person() {
        bail!("image_unavailable: the admin gets people's sandbox image: vendetta people update");
    }
    let local = "vendetta sandbox image build --local";
    let (Some(revision), Some(sources)) = (REVISION, SOURCES) else {
        bail!(
            "This install was not built from a commit (uncommitted changes, or not by install.sh), \
             so CI has no image of it: build it here with {local}"
        );
    };
    let latest = format!("{}:latest", context.registry());
    let status = context.runtime.pull_command(&latest)?.status()?;
    ensure!(
        status.success(),
        "Pulling {latest} failed: build it here with {local}"
    );
    let short = |commit: &str| commit.chars().take(12).collect::<String>();
    let found = context
        .runtime
        .image_label(&latest, "org.opencontainers.image.revision")?;
    let found_sources = context
        .runtime
        .image_label(&latest, "dev.vendetta.sources")?;
    ensure!(
        found_sources == sources,
        "{latest} is commit {}, built from other sources than this install's commit {}: \
         CI builds after each push to main that changes them, so this commit is unpushed or \
         {}. Run vendetta sandbox image refresh once CI is done, or \
         build it here with {local}",
        super::updates::NOT_PUBLISHED,
        if found.is_empty() {
            "(none)".into()
        } else {
            short(&found)
        },
        short(revision)
    );
    let tag = format!("{}:{}", context.image_name(), short(sources));
    context.runtime.image_tag(&latest, &tag)?;
    verify(context, &tag, None)?;
    record(
        context,
        &tag,
        Some((found.clone(), sources.to_owned())),
        false,
    )?;
    println!("Pulled {latest} (commit {}) as {tag}", short(&found));
    Ok(())
}

/// Writes the build context's files for `target`, and returns a tag naming
/// them: the install's for that target.
fn build_context(directory: &Path, target: Target, compiled: Option<&Path>) -> Result<String> {
    let files = match compiled {
        Some(vendetta) => context_files_of(vendetta, target)?,
        None => context_files(target)?,
    };
    private_directory(directory)?;
    for (name, bytes) in &files {
        let path = directory.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        if *name != "Dockerfile" {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(context_hash(&files))
}

pub fn build(context: &Sandboxes, claude: Option<&str>) -> Result<()> {
    if vendetta_base::settings::person::is_person() {
        bail!("image_unavailable: the admin builds people's sandbox image: vendetta people update");
    }
    let error = match build_with(context, claude, None) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    // A host with a newer glibc than the image's Fedora builds binaries the image cannot run.
    if !format!("{error:#}").contains(DOES_NOT_RUN) {
        return Err(error);
    }
    let Some(source) = install_source()? else {
        return Err(error.context(
            "No clean checkout of this install's commit to compile them from (install.sh's install.toml)",
        ));
    };
    println!(
        "{error:#}\nCompiling them from {} in the image's Rust base instead.",
        source.display()
    );
    let compiled = compile(context, &source)?;
    build_with(context, claude, Some(&compiled))
}

const DOES_NOT_RUN: &str = "vendetta does not run in the image";

/// The cargo home and target a compile keeps between builds, so the next is incremental.
const CARGO_VOLUME: &str = "vendetta-sandbox-cargo";

/// The install's own checkout at this build's commit, unchanged, as install.sh
/// recorded it: what the image's binaries can be compiled from.
fn install_source() -> Result<Option<PathBuf>> {
    let Some(revision) = REVISION else {
        return Ok(None);
    };
    let record = vendetta_base::install::record::read_record(
        &vendetta_base::install::record::record_path(),
    )?;
    let Some(source) = record
        .source
        .filter(|_| record.revision.as_deref() == Some(revision))
    else {
        return Ok(None);
    };
    let git = |args: &[&str]| {
        vendetta_instance::command("git")
            .arg("-C")
            .arg(&source)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let ours = git(&["rev-parse", "HEAD"]).as_deref() == Some(revision)
        && git(&["status", "--porcelain"]).is_some_and(|status| status.is_empty());
    Ok(ours.then_some(source))
}

/// The Dockerfile's `build` stage: the Rust image it compiles in and the packages it builds.
fn build_stage(dockerfile: &str) -> Result<(String, Vec<String>)> {
    let stage = dockerfile
        .split("\nFROM ")
        .skip(1)
        .find(|stage| {
            stage
                .lines()
                .next()
                .is_some_and(|line| line.ends_with(" AS build"))
        })
        .context("The Dockerfile has no build stage")?;
    let words: Vec<&str> = stage.split_whitespace().collect();
    let image = words
        .first()
        .context("The build stage names no image")?
        .to_string();
    let packages: Vec<String> = words
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1].to_owned())
        .collect();
    ensure!(
        packages.iter().any(|package| package == "vendetta"),
        "The build stage builds no vendetta"
    );
    Ok((image, packages))
}

/// Compiles the image's binaries from `source` in the Dockerfile's Rust image
/// with the container runtime, its cargo cache in a volume, and returns the
/// folder's `vendetta`. `CARGO_BUILD_JOBS` caps the compile's jobs and CPUs.
fn compile(context: &Sandboxes, source: &Path) -> Result<PathBuf> {
    let name = context.runtime.driver.name.as_str();
    ensure!(
        matches!(name, "podman" | "docker"),
        "Compiling the image's binaries needs Podman or Docker, not {name}"
    );
    let program = context
        .runtime
        .driver
        .program
        .clone()
        .unwrap_or_else(|| PathBuf::from(name));
    let (image, packages) = build_stage(DOCKERFILE)?;
    let out = context.state.join("sandboxes/.compiled");
    let _ = std::fs::remove_dir_all(&out);
    private_directory(&out)?;
    let mut script = String::from("cargo build --release --locked");
    for package in &packages {
        script.push_str(&format!(" -p {package}"));
    }
    script.push_str(" && cp");
    for binary in std::iter::once("vendetta").chain(context.target().binaries().iter().copied()) {
        script.push_str(&format!(" /cache/target/release/{binary}"));
    }
    script.push_str(" /out/");
    if name == "docker" {
        let (uid, gid) = (vendetta_protocol::process::uid(), unsafe { libc::getgid() });
        script.push_str(&format!(" && chown -R {uid}:{gid} /out"));
    }
    let mut command = vendetta_instance::command(program);
    command.args(["run", "--rm", "--workdir", "/src"]);
    for (flag, value) in [
        ("--volume", format!("{CARGO_VOLUME}:/cache")),
        ("--volume", format!("{}:/src:ro", source.display())),
        ("--volume", format!("{}:/out", out.display())),
        ("--env", "CARGO_HOME=/cache/home".into()),
        ("--env", "CARGO_TARGET_DIR=/cache/target".into()),
        (
            "--env",
            format!("VENDETTA_REVISION={}", REVISION.unwrap_or_default()),
        ),
        (
            "--env",
            format!("VENDETTA_IMAGE_SOURCES={}", SOURCES.unwrap_or_default()),
        ),
    ] {
        command.arg(flag).arg(value);
    }
    if let Ok(jobs) = vendetta_instance::var("CARGO_BUILD_JOBS")
        && jobs.parse::<u32>().is_ok_and(|jobs| jobs > 0)
    {
        command.arg("--env").arg(format!("CARGO_BUILD_JOBS={jobs}"));
        command.arg("--cpus").arg(&jobs);
    }
    command.arg(&image).args(["sh", "-c", &script]);
    let status = command.status()?;
    ensure!(status.success(), "Compiling the image's binaries failed");
    Ok(out.join("vendetta"))
}

/// Builds the image from the installed binaries, or `compiled` (a folder's
/// `vendetta` and the binaries beside it), and records it.
fn build_with(context: &Sandboxes, claude: Option<&str>, compiled: Option<&Path>) -> Result<()> {
    let directory = context
        .state
        .join(format!("sandboxes/.build-{}", std::process::id()));
    let result = (|| {
        let hash = build_context(&directory, context.target(), compiled)?;
        let mode = context.settings.claude_proxy;
        let tag = format!(
            "{}{}{}",
            tag_prefix(context, &hash),
            claude
                .map(|version| format!("-claude{version}"))
                .unwrap_or_default(),
            if mode == super::ProxyMode::Token {
                "-token"
            } else {
                ""
            }
        );
        let status = context
            .runtime
            .build_command(
                &tag,
                &directory,
                super::provisioner::build_args(claude, mode),
            )?
            .status()?;
        ensure!(status.success(), "The image build failed");
        verify(context, &tag, claude)?;
        let labels = compiled
            .and(REVISION.zip(SOURCES))
            .map(|(revision, sources)| (revision.to_owned(), sources.to_owned()));
        record(context, &tag, labels, compiled.is_some())?;
        println!("Built {tag}");
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

/// Removes an image that failed a check.
fn reject(context: &Sandboxes, tag: &str) {
    let _ = context.runtime.image_remove(tag, Duration::from_secs(60));
}

/// Checks that vendetta runs in the image and that its Claude reaches the
/// proxy; an image that fails is removed. A container refused its own files
/// (`OCI permission denied`), as rootless Podman sometimes does on a fresh
/// image's first runs, is checked again before the image is given up.
fn verify(context: &Sandboxes, tag: &str, claude: Option<&str>) -> Result<()> {
    const TRIES: u32 = 3;
    let mut attempt = 1;
    loop {
        match checks(context, tag, claude) {
            Err(error) if attempt < TRIES && refused_own_files(&error) => {
                println!("{error:#}\nThe runtime refused the image's own files: checking again");
                std::thread::sleep(Duration::from_secs(2 * u64::from(attempt)));
                attempt += 1;
            }
            Err(error) => {
                reject(context, tag);
                return Err(error);
            }
            Ok(()) => return Ok(()),
        }
    }
}

/// Whether a check failed because the runtime could not reach a file in the
/// image, not because of what the image holds.
fn refused_own_files(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("OCI permission denied")
}

/// [`verify`]'s checks, once.
fn checks(context: &Sandboxes, tag: &str, claude: Option<&str>) -> Result<()> {
    let mode = context.settings.claude_proxy;
    // A host glibc newer than the image's shows here, not in a sandbox.
    let check = context.runtime.run_once(
        tag,
        super::provisioner::VENDETTA,
        &["--version"],
        Vec::new(),
        Vec::new(),
        true,
        Duration::from_secs(60),
    )?;
    if !check.success() {
        bail!(
            "vendetta does not run in the image: {}",
            check.stderr.trim()
        );
    }
    // A test that is not about these checks leaves them to those that are
    // (tests/sandboxes.py, sandbox_omp.py, sandbox_codex_agy.py): each runs
    // Claude, omp, and Codex in the image, some 10 s a build.
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("VENDETTA_TEST_SKIP_IMAGE_CHECKS").is_some() {
        return Ok(());
    }
    // Or the one its test is about (`claude`, `omp`, or `codex`), each some
    // 3 s a build.
    #[cfg(feature = "test-hooks")]
    let only = std::env::var("VENDETTA_TEST_IMAGE_CHECK").ok();
    #[cfg(not(feature = "test-hooks"))]
    let only: Option<String> = None;
    let wanted = |name: &str| only.as_deref().is_none_or(|only| only == name);
    // Claude's socket mode (or token mode) must still reach the proxy.
    let scratch = super::proxy_check::scratch();
    let stand = super::proxy_check::Stand::start(&scratch);
    let checked = stand.map(|stand| {
        let socket_mode = if wanted("claude") {
            stand.check(&context.runtime, tag, mode, &scratch)
        } else {
            Ok(())
        };
        let omp = (socket_mode.is_ok() && wanted("omp"))
            .then(|| stand.check_omp(&context.runtime, tag, &scratch));
        let codex = (socket_mode.is_ok() && wanted("codex"))
            .then(|| stand.check_codex(&context.runtime, tag, &scratch));
        (socket_mode, omp, codex)
    });
    let _ = std::fs::remove_dir_all(&scratch);
    let (checked, omp, codex) = match checked {
        Ok(checked) => checked,
        Err(error) => return Err(error.context("The Claude proxy check could not run")),
    };
    if let Err(error) = checked {
        bail!(
            "Claude {} no longer works with Vendetta's Claude proxy in {} mode ({error:#}): \
             build with vendetta sandbox image build --local --claude <the last version that worked>, \
             or set [sandboxes] claude_proxy = \"{}\"",
            claude.unwrap_or("(the image's default)"),
            mode.name(),
            if mode == super::ProxyMode::Socket {
                "token"
            } else {
                "socket"
            }
        );
    }
    if wanted("claude") {
        println!("Checked the Claude proxy's {} mode", mode.name());
    }
    // omp, through the same socket, on the shared login.
    match omp {
        Some(Err(error)) => {
            bail!("omp in the image does not reach Vendetta's Claude proxy: {error:#}")
        }
        Some(Ok(())) => println!("Checked omp on the Claude proxy"),
        None => {}
    }
    // Codex, on the base URLs a sandbox's login bridge gives it (#342).
    match codex {
        Some(Err(error)) => {
            reject(context, tag);
            bail!("Codex in the image does not take Vendetta's login bridge: {error:#}");
        }
        Some(Ok(())) => println!("Checked Codex on the login bridge"),
        None => {}
    }
    Ok(())
}

/// Records the image new and recreated sandboxes run.
fn record(
    context: &Sandboxes,
    tag: &str,
    pulled: Option<(String, String)>,
    compiled: bool,
) -> Result<()> {
    let id = context
        .runtime
        .image_id(tag)?
        .context("The image is missing")?;
    let (revision, sources) = pulled.unzip();
    let built = Built {
        tag: tag.to_owned(),
        id,
        revision,
        sources,
        compiled,
    };
    write_private(&context.built_path(), &serde_json::to_vec_pretty(&built)?)?;
    Ok(())
}

/// A folder of sandboxes' files, private to this user, as the state is: one
/// made open before is closed.
fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.uid() == vendetta_protocol::process::uid(),
        "{} is not this user's own folder",
        path.display()
    );
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    private_directory(path.parent().context("No parent")?)?;
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// Git in the owner's repository: trusted, never inside a clone.
fn git(repo: &Path) -> Process {
    let mut command = Process::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS");
    command
}

/// The sandbox's clone of the owner's repository, its origin set.
fn clone(sandbox: &Sandbox) -> Result<()> {
    // --no-hardlinks: the container is the owner's uid and must not share
    // object files with the owner's repository.
    let mut clone = Process::new("git");
    clone
        .args(["clone", "--quiet", "--no-hardlinks", "--no-tags", "--"])
        .arg(&sandbox.repo)
        .arg(&sandbox.clone)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    checked(clone, "Cloning the project")?;
    set_origin(sandbox)
}

fn create_volume(context: &Sandboxes, sandbox: &Sandbox, volume: &str) -> Result<()> {
    context
        .on(sandbox)?
        .volume_create(volume, &sandbox.name, &context.instance)
}

/// What a host's sandbox needs once it runs: its clone, made inside the
/// first time, and the folders a local one mounts, copied in.
/// Whether the sandbox's clone was made: a create cut off after the
/// container leaves none, and the same `project add` again finishes it.
pub fn finished(context: &Sandboxes, sandbox: &Sandbox) -> bool {
    if sandbox.mounts() {
        return sandbox.clone.join(".git").exists();
    }
    let git = format!("{}/.git", sandbox.clone.display());
    context
        .on(sandbox)
        .and_then(|runtime| runtime.exec(&sandbox.container, None, &["test", "-e", &git]))
        .is_ok_and(|output| output.success())
}

fn finish_box(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    let runtime = context.on(sandbox)?;
    super::ssh_hosts::make_clone(&runtime, sandbox, origin_url(sandbox).as_deref())?;
    super::ssh_hosts::sync(&runtime, sandbox)
}

fn create(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    ensure!(
        context.owned(sandbox)?.is_none()
            && context.on(sandbox)?.inspect(&sandbox.container)?.is_none(),
        "{} already exists",
        sandbox.container
    );
    let runtime = context.on(sandbox)?;
    for volume in sandbox.volumes() {
        ensure!(
            !runtime.volume_exists(volume)?,
            "The volume {volume} already exists"
        );
    }
    ensure!(
        !sandbox.mounts() || !sandbox.clone.exists(),
        "{} already exists",
        sandbox.clone.display()
    );
    ensure!(
        context.images_for(sandbox)?.built()?.is_some(),
        "No sandbox image yet: run vendetta sandbox image build"
    );
    super::projects::directory(&context.state)?;
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.inbox)?;
    // Its target first: the clone's origin comes from the target's gitconfig.
    proxies_ready(sandbox)?;
    if sandbox.mounts() {
        clone(sandbox)?;
    }
    for volume in sandbox.volumes() {
        create_volume(context, sandbox, volume)?;
    }
    let own_claude = context.run(sandbox)?;
    if sandbox.claude_dir.is_some() && !own_claude {
        println!(
            "Created {}: its Claude uses your login through the Claude proxy",
            sandbox.name
        );
    } else {
        println!(
            "Created {}: vendetta sandbox login {} to sign Claude in",
            sandbox.name, sandbox.name
        );
    }
    Ok(())
}

/// The remote prefixes a target's `gitconfig` sends through the admin's git
/// proxy: its `insteadOf` values.
fn proxied_prefixes(gitconfig: &str) -> Vec<&str> {
    gitconfig
        .lines()
        .filter_map(|line| line.trim().strip_prefix("insteadOf = "))
        .collect()
}

/// A fresh clone's `origin`: the owner's repo's own remote when the admin's
/// git proxy serves its host in this sandbox, so agents inside fetch and push
/// there; otherwise the repo's path stays, which the sandbox cannot reach.
/// Run only on a clone just made, before the sandbox ever ran in it.
fn set_origin(sandbox: &Sandbox) -> Result<()> {
    let Some(url) = origin_url(sandbox) else {
        return Ok(());
    };
    let mut set = git(&sandbox.clone);
    set.args(["remote", "set-url", "origin", &url]);
    checked(set, "Setting the clone's origin")?;
    Ok(())
}

/// The owner's repo's own remote, when the sandbox's git reaches its host
/// through a proxy.
fn origin_url(sandbox: &Sandbox) -> Option<String> {
    // The admin's git proxy's, and each of the person's own providers'.
    let mut config = sandbox
        .git_dir
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("gitconfig")).ok())
        .unwrap_or_default();
    for entry in std::fs::read_dir(sandbox.directory.join("providers"))
        .into_iter()
        .flatten()
        .flatten()
    {
        config
            .push_str(&std::fs::read_to_string(entry.path().join("gitconfig")).unwrap_or_default());
    }
    let mut get = git(&sandbox.repo);
    get.args(["config", "--get", "remote.origin.url"]);
    let output = get.output().ok()?;
    let url = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if url.is_empty() {
        return None;
    }
    if proxied_prefixes(&config)
        .iter()
        .any(|prefix| url.starts_with(prefix))
    {
        return Some(url);
    }
    // The target's gitconfig may not be written yet: the hosts the admin's
    // git proxy serves say the same.
    let host = vendetta_base::project_identity::normalize(&url)?
        .split_once('/')
        .map(|(host, _)| host.to_owned())?;
    let served = vendetta_protocol::socket_path()
        .and_then(|socket| {
            vendetta_protocol::Client::connect(&socket, "sandboxes")?
                .call("git_login", serde_json::json!({}))
        })
        .ok()?;
    served["source"]["hosts"]
        .as_array()?
        .iter()
        .any(|served| {
            served
                .as_str()
                .is_some_and(|served| served.eq_ignore_ascii_case(&host))
        })
        .then_some(url)
}

/// After a sandbox starts: waits briefly for the worker's link to it, which
/// serves its proxy sockets inside, so git and Claude there work once this
/// returns. Without a worker, or for a sandbox left stopped, at once.
fn linked(context: &Sandboxes, sandbox: &Sandbox) {
    let running = context
        .owned(sandbox)
        .is_ok_and(|container| container.is_some_and(|c| c.status == Status::Running));
    if !running {
        return;
    }
    let name = sandbox.name.as_str();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let state = || -> Option<String> {
        let socket = vendetta_protocol::socket_path().ok()?;
        let listed = vendetta_protocol::Client::connect(&socket, "sandboxes")
            .ok()?
            .call("list_sandboxes", serde_json::json!({}))
            .ok()?;
        // Not listed yet: the worker reads the projects again within seconds.
        Some(
            listed["sandboxes"]
                .as_array()?
                .iter()
                .find(|sandbox| sandbox["name"] == name)
                .and_then(|sandbox| sandbox["state"].as_str())
                .unwrap_or("absent")
                .to_owned(),
        )
    };
    loop {
        match state().as_deref() {
            None | Some("running") => return,
            Some(_) if std::time::Instant::now() > deadline => {
                eprintln!(
                    "{name}'s link to your worker is not up yet; its Claude and git wait for it. \
                     See vendetta sandbox status {name}."
                );
                return;
            }
            Some(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// The sandbox's providers folder exists before it runs (Docker would make a
/// missing bind source as root), with the worker's includes in it.
fn providers_ready(sandbox: &Sandbox) -> Result<()> {
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.directory.join("providers"))?;
    // Best effort: without a worker, git there simply has no providers.
    let _ = vendetta_protocol::socket_path().and_then(|socket| {
        vendetta_protocol::Client::connect(&socket, "sandboxes")?
            .call("proxy_sync", serde_json::json!({}))
    });
    Ok(())
}

/// Before a sandbox runs: its proxies' folders, each made before the
/// container mounts it (Docker would make a missing bind source as root),
/// and their sockets waited for briefly. Each proxy on its own: a socket
/// that has not come is said, not fatal (Claude retries; git reads its
/// gitconfig at each run). Returns whether its Claude is its own login: a
/// person's sandbox takes the admin's only while the admin's resolver gives
/// it Claude, asked each time.
pub(crate) fn proxies_ready(sandbox: &Sandbox) -> Result<bool> {
    providers_ready(sandbox)?;
    if sandbox.claude_dir.is_none() && sandbox.git_dir.is_none() {
        return Ok(sandbox.own_claude);
    }
    let mut own_claude = sandbox.own_claude;
    // Its parent, the sandbox's own folder, is private before anything is made in it.
    private_directory(&sandbox.directory)?;
    let admin = !vendetta_base::settings::person::is_person();
    let wait = std::time::Duration::from_secs(if admin { 5 } else { 10 });
    let missing = |dir: &Option<PathBuf>| dir.as_ref().is_some_and(|dir| !dir.is_dir());
    let mut git_wanted;
    let mut claude_coming = true;
    if admin {
        let status = |method: &str| {
            vendetta_protocol::socket_path().and_then(|socket| {
                vendetta_protocol::Client::connect(&socket, "sandboxes")?
                    .call(method, serde_json::json!({}))
            })
        };
        // The git proxy's socket is waited for only while it serves a host,
        // the Claude proxy's only while it runs: no socket comes otherwise.
        git_wanted = status("git_login").is_ok_and(|status| crate::git_proxy::serving(&status));
        claude_coming = status("claude_login").is_ok_and(|status| status["plugin"] == "running");
    } else {
        // The admin's proxies make a person's sandbox folders: ask them,
        // through their worker and its link to the admin, each time, for
        // whether the admin's git proxy serves. While the folders are still
        // to come, their link to the admin may be coming up, as right after
        // they were added: asked again for a while.
        let needed = missing(&sandbox.claude_dir) || missing(&sandbox.git_dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let asked = loop {
            let asked = vendetta_protocol::socket_path().and_then(|socket| {
                vendetta_protocol::Client::connect(&socket, "sandboxes")?.call(
                    "proxy_target",
                    serde_json::json!({ "sandbox": sandbox.name }),
                )
            });
            match asked {
                Err(error)
                    if needed
                        && format!("{error:#}").contains("peer_unreachable")
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                asked => break asked,
            }
        };
        // No git folder or socket comes while the admin's git proxy serves none.
        // Folders made before, with the admin out of reach now: waited for as
        // though it served.
        let git_coming = match asked {
            Ok(asked) => {
                own_claude = asked["claude_login"] != true;
                asked["git_served"] == true
            }
            Err(error) if needed => anyhow::bail!(
                "proxy_unavailable: the admin's proxies cannot serve {}: {error:#}",
                sandbox.name
            ),
            Err(_) => true,
        };
        git_wanted = git_coming;
        let deadline = std::time::Instant::now() + wait;
        while (missing(&sandbox.claude_dir) || (git_coming && missing(&sandbox.git_dir)))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Their git folder without the admin's git proxy running, or their
        // Claude folder with their own Claude and nothing shared: made empty,
        // so the sandbox runs, and served once the admin's proxy has it.
        if let Some(dir) = sandbox.git_dir.as_ref().filter(|dir| !dir.is_dir()) {
            git_wanted = false;
            private_directory(dir)?;
        }
        if let Some(dir) = sandbox.claude_dir.as_ref().filter(|dir| !dir.is_dir())
            && own_claude
        {
            private_directory(dir)?;
        }
    }
    let mut wanted = Vec::new();
    if let Some(dir) = &sandbox.claude_dir {
        crate::claude_proxy::prepare_sandbox(dir, admin)?;
        if !own_claude {
            wanted.push((dir.join(crate::claude_proxy::SOCKET), "claude"));
        }
    }
    if let Some(dir) = &sandbox.git_dir {
        if admin {
            private_directory(dir)?;
        }
        // Its gitconfig comes after its socket: the clone's origin reads it.
        if git_wanted {
            wanted.push((dir.join(crate::git_proxy::CONFIG), "git"));
        }
    }
    let deadline = std::time::Instant::now() + wait;
    while wanted
        .iter()
        .any(|(socket, proxy)| !socket.exists() && (*proxy != "claude" || claude_coming))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for (socket, proxy) in wanted {
        if socket.exists() {
            continue;
        }
        if proxy == "claude" {
            eprintln!(
                "The Claude proxy has no socket for {} yet; its Claude waits for it. \
                 Is [plugins.claude-proxy] on? See vendetta claude-proxy status.",
                sandbox.name
            );
        } else {
            eprintln!(
                "The git proxy has no socket for {} yet; git to the admin's hosts waits for it. \
                 Is [plugins.git-proxy] on? See vendetta git-proxy status.",
                sandbox.name
            );
        }
    }
    Ok(own_claude)
}

/// `create`, finishing what an earlier run left: the clone, volumes, and
/// container each made only when missing, the container started.
pub(crate) fn ensure_created(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    if sandbox.attached {
        return start(context, sandbox);
    }
    let runtime = context.on(sandbox)?;
    if let Some(container) = context.owned(sandbox)? {
        if container.status != Status::Running {
            proxies_ready(sandbox)?;
            runtime.start(&sandbox.container)?;
        }
        if !sandbox.mounts() {
            finish_box(context, sandbox)?;
        }
        return Ok(());
    }
    ensure!(
        runtime.inspect(&sandbox.container)?.is_none(),
        "{} already exists and is not this Vendetta's",
        sandbox.container
    );
    context.images_for(sandbox)?.image()?;
    super::projects::directory(&context.state)?;
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.inbox)?;
    if sandbox.mounts() && !sandbox.clone.join(".git").exists() {
        ensure!(
            !sandbox.clone.exists(),
            "{} exists and is not a clone",
            sandbox.clone.display()
        );
        proxies_ready(sandbox)?;
        clone(sandbox)?;
    }
    for volume in sandbox.volumes() {
        match runtime.volume_owner(volume)? {
            Some((instance, owner)) => ensure!(
                instance == context.instance && owner == sandbox.name,
                "The volume {volume} was not made by this Vendetta for sandbox {}",
                sandbox.name
            ),
            None => {
                ensure!(
                    !runtime.volume_exists(volume)?,
                    "The volume {volume} already exists"
                );
                create_volume(context, sandbox, volume)?;
            }
        }
    }
    proxies_ready(sandbox)?;
    make_mount_points(context, sandbox)?;
    context.run(sandbox).map(|_| ())
}

/// The binds whose mount point lies in one of the container's volumes: a
/// clone or inbox bound at its path here, under the image's home when this
/// host's is the same (`/home/agent`, a host VM's).
fn mount_points_in_volumes(spec: &vendetta_provision::Spec) -> Vec<String> {
    spec.binds
        .iter()
        .filter(|bind| {
            spec.volumes
                .iter()
                .any(|volume| bind.path.starts_with(&volume.path))
        })
        .map(|bind| bind.path.display().to_string())
        .collect()
}

/// Those mount points made in their volumes as the image's user before the
/// container is: the runtime would make the missing folders as root, and the
/// image's user could then not write in its own `~/.local/state/vendetta`.
fn make_mount_points(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    let spec = super::provisioner::spec(sandbox, "", "");
    let points = mount_points_in_volumes(&spec);
    if points.is_empty() {
        return Ok(());
    }
    let image = context.images_for(sandbox)?.image()?.tag;
    let mut arguments = vec!["-c", "umask 077 && mkdir -p \"$@\"", "sh"];
    arguments.extend(points.iter().map(String::as_str));
    context
        .on(sandbox)?
        .run_once(
            &image,
            "/bin/sh",
            &arguments,
            Vec::new(),
            spec.volumes,
            false,
            Duration::from_secs(300),
        )?
        .checked("Making the sandbox's mount points in its volumes")
        .map(|_| ())
}

pub fn start(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    // Its host's Vendetta starts it, as it would its own.
    if sandbox.attached {
        if context
            .owned(sandbox)?
            .is_none_or(|container| container.status != Status::Running)
        {
            context.on(sandbox)?.start(&sandbox.container)?;
        }
        return Ok(());
    }
    let container = context.owned(sandbox)?.with_context(|| {
        format!(
            "No sandbox {}: vendetta sandbox create {}",
            sandbox.name, sandbox.name
        )
    })?;
    if container.status != Status::Running {
        proxies_ready(sandbox)?;
        context.on(sandbox)?.start(&sandbox.container)?;
        if !sandbox.mounts() {
            finish_box(context, sandbox)?;
        }
    }
    Ok(())
}

/// The file naming the process that makes a sandbox's container again: while
/// that process lives, the sandbox reads `updating` everywhere.
fn updating_file(sandbox: &Sandbox) -> PathBuf {
    sandbox.directory.join(".updating")
}

/// Whether a process is making `sandbox`'s container again now.
pub fn updating(sandbox: &Sandbox) -> bool {
    let Ok(text) = std::fs::read_to_string(updating_file(sandbox)) else {
        return false;
    };
    let Some((pid, start)) = text.trim().split_once(' ') else {
        return false;
    };
    pid.parse::<u32>().is_ok_and(|pid| {
        let now = vendetta_protocol::process::process_start(pid);
        !now.is_empty() && now == start
    })
}

/// Holds a sandbox's `updating` mark until dropped.
struct Updating(PathBuf);

impl Updating {
    fn begin(sandbox: &Sandbox) -> Result<Self> {
        let pid = std::process::id();
        let start = vendetta_protocol::process::process_start(pid);
        write_private(
            &updating_file(sandbox),
            format!("{pid} {start}\n").as_bytes(),
        )?;
        Ok(Self(updating_file(sandbox)))
    }
}

impl Drop for Updating {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn recreate(context: &Sandboxes, sandbox: &Sandbox, stop: bool) -> Result<()> {
    let container = context.owned(sandbox)?.context("No such sandbox")?;
    // Before anything goes: a missing image would leave no container at all.
    context.images_for(sandbox)?.image()?;
    let _updating = Updating::begin(sandbox)?;
    if container.status == Status::Running {
        ensure!(stop, "{} runs: stop it first, or pass --stop", sandbox.name);
        context.on(sandbox)?.stop(&sandbox.container)?;
    }
    context.on(sandbox)?.remove(&sandbox.container, false)?;
    context.run(sandbox)?;
    println!("Recreated {}", sandbox.name);
    Ok(())
}

/// Branches in the clone whose commits the owner's repo does not have:
/// work that removing the clone would lose.
/// On a host nothing is read here: see `unfetched_in`.
pub fn unfetched(sandbox: &Sandbox) -> Result<Vec<String>> {
    if !sandbox.mounts() || !sandbox.clone.exists() {
        return Ok(Vec::new());
    }
    let clone = format!("file://{}", sandbox.clone.display());
    let mut remote = git(&sandbox.repo);
    remote.args([
        "-c",
        "protocol.file.allow=always",
        "ls-remote",
        "--heads",
        &clone,
    ]);
    let heads = checked(remote, "Listing the sandbox's branches")?;
    unknown_heads(sandbox, &heads)
}

/// `unfetched`, on a host too: its clone's branches read in a throwaway run of
/// its container's image, with no network.
pub(crate) fn unfetched_in(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&super::provisioner::Container>,
) -> Result<Vec<String>> {
    if sandbox.mounts() {
        return unfetched(sandbox);
    }
    let Some(container) = container.filter(|_| !sandbox.attached) else {
        return Ok(Vec::new());
    };
    // Read in a throwaway run on the clone's volume, so a stopped sandbox
    // answers too: on an SSH host, or in a VM of its own.
    let heads = super::ssh_hosts::heads(&context.on(sandbox)?, sandbox, &container.image)?;
    unknown_heads(sandbox, &heads)
}

/// The branches of `heads` (`SHA\trefs/heads/NAME` lines) whose commits the
/// owner's repo lacks.
fn unknown_heads(sandbox: &Sandbox, heads: &str) -> Result<Vec<String>> {
    let mut left = Vec::new();
    for line in heads.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/heads/") else {
            continue;
        };
        if !sha.len().eq(&40) && !sha.len().eq(&64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let mut known = git(&sandbox.repo);
        known.args(["cat-file", "-e", &format!("{sha}^{{commit}}")]);
        if !known.output().is_ok_and(|output| output.status.success()) {
            left.push(name.to_owned());
        }
    }
    Ok(left)
}

/// Fetches every branch of the clone. Upload-pack runs in the clone, which
/// git treats as safe: it ignores the clone's hooks and fsmonitor.
/// On a host the running sandbox bundles its branches and the owner's repo
/// fetches from the bundle, which git reads as safely.
pub fn fetch(context: &Sandboxes, sandbox: &Sandbox) -> Result<usize> {
    let bundle = sandbox.directory.join(".fetch.bundle");
    let clone = if !sandbox.mounts() {
        running(context, &sandbox.name)?;
        private_directory(&sandbox.directory)?;
        let any = super::ssh_hosts::bundle_out(&context.on(sandbox)?, sandbox, &bundle);
        match any {
            Ok(true) => bundle.display().to_string(),
            Ok(false) => {
                let _ = std::fs::remove_file(&bundle);
                return Ok(0);
            }
            Err(error) => {
                let _ = std::fs::remove_file(&bundle);
                return Err(error);
            }
        }
    } else {
        ensure!(sandbox.clone.exists(), "{} has no clone", sandbox.name);
        format!("file://{}", sandbox.clone.display())
    };
    let fetched = fetch_from(sandbox, &clone);
    let _ = std::fs::remove_file(&bundle);
    fetched
}

fn fetch_from(sandbox: &Sandbox, clone: &str) -> Result<usize> {
    let mut command = git(&sandbox.repo);
    command.args([
        "-c",
        "protocol.file.allow=always",
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--prune",
        clone,
        "+refs/heads/*:refs/remotes/sandbox/*",
    ]);
    checked(command, "Fetching")?;
    let mut count = git(&sandbox.repo);
    count.args(["for-each-ref", "--format=x", "refs/remotes/sandbox/"]);
    Ok(checked(count, "Counting")?.lines().count())
}

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '.', '/'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.contains("//")
        && branch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_.-".contains(&byte))
}

/// Bundles the owner's branch into the inbox, where the sandbox fetches it
/// itself; the host never pushes into the clone, whose hooks would run.
fn update(context: &Sandboxes, sandbox: &Sandbox, reference: Option<&str>) -> Result<String> {
    let branch = match reference {
        Some(branch) => branch.to_owned(),
        None => {
            let mut head = git(&sandbox.repo);
            head.args(["symbolic-ref", "--short", "HEAD"]);
            checked(head, "Reading your current branch")?
                .trim()
                .to_owned()
        }
    };
    ensure!(valid_branch(&branch), "Not a plain branch name: {branch}");
    let bundle = sandbox
        .inbox
        .join(format!("{}.bundle", branch.replace('/', "--")));
    let mut create = git(&sandbox.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .arg(format!("refs/heads/{branch}"));
    checked(create, "Bundling your branch")?;
    let bundle_path = bundle.display().to_string();
    let clone = sandbox.clone.display().to_string();
    let refspec = format!("+refs/heads/{branch}:refs/remotes/owner/{branch}");
    if !sandbox.mounts() {
        let result = super::ssh_hosts::bundle_in(&context.on(sandbox)?, sandbox, &bundle, &refspec);
        let _ = std::fs::remove_file(&bundle);
        result?;
        return Ok(branch);
    }
    let result = context
        .runtime
        .exec(
            &sandbox.container,
            Some(&sandbox.clone),
            &[
                super::provisioner::GIT,
                "-C",
                &clone,
                "fetch",
                "--quiet",
                "--no-tags",
                &bundle_path,
                &refspec,
            ],
        )
        .and_then(|output| output.checked("The sandbox's fetch"));
    let _ = std::fs::remove_file(&bundle);
    result?;
    Ok(branch)
}

pub fn remove(context: &Sandboxes, sandbox: &Sandbox, purge: bool, force: bool) -> Result<()> {
    let container = context.owned(sandbox)?;
    if purge {
        // Stopped first, so nothing commits after the check.
        if container
            .as_ref()
            .is_some_and(|container| container.status != Status::Stopped)
        {
            context.on(sandbox)?.stop(&sandbox.container)?;
        }
        match unfetched_in(context, sandbox, container.as_ref()) {
            Ok(left) => ensure!(
                left.is_empty() || force,
                "Not fetched yet: {}. Run vendetta sandbox fetch {}, or pass --force",
                left.join(", "),
                sandbox.name
            ),
            Err(error) => ensure!(
                force,
                "Cannot tell which branches were fetched ({error:#}); pass --force to purge anyway"
            ),
        }
        for volume in sandbox.volumes() {
            if let Some((instance, owner)) = context.on(sandbox)?.volume_owner(volume)? {
                ensure!(
                    instance == context.instance && owner == sandbox.name,
                    "The volume {volume} was not made by this Vendetta for sandbox {}; leaving everything alone",
                    sandbox.name
                );
            }
        }
    }
    if container.is_some() {
        context.on(sandbox)?.remove(&sandbox.container, true)?;
    }
    if purge {
        for volume in sandbox.volumes() {
            if context.on(sandbox)?.volume_owner(volume)?.is_some() {
                context.on(sandbox)?.volume_remove(volume)?;
            }
        }
        if sandbox.directory.exists() {
            std::fs::remove_dir_all(&sandbox.directory)?;
        }
    }
    println!(
        "Removed {}{}",
        sandbox.name,
        if purge {
            " with its volumes and clone"
        } else {
            ""
        }
    );
    Ok(())
}

fn status(context: &Sandboxes, name: Option<&str>, json_output: bool) -> Result<()> {
    let entries = status_entries(context, name)?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"sandboxes": entries}))?
        );
        return Ok(());
    }
    status_print(&entries);
    Ok(())
}

fn status_entries(context: &Sandboxes, name: Option<&str>) -> Result<Vec<serde_json::Value>> {
    // An image built by an earlier install is not current, whatever runs it.
    let current_built = |sandbox: &Sandbox| {
        context.images_for(sandbox).ok().and_then(|images| {
            images
                .built()
                .ok()
                .flatten()
                .filter(|built| built_is_current(&images, built).unwrap_or(false))
        })
    };
    let names: Vec<String> = match name {
        Some(name) => vec![name.to_owned()],
        None => context.settings.projects.keys().cloned().collect(),
    };
    let listed = worker_sandboxes();
    let mut entries = Vec::new();
    for name in names {
        let sandbox = context.sandbox(&name)?;
        let (state, current, error) = match context.owned(&sandbox) {
            Ok(None) => ("absent", false, None),
            Ok(Some(container)) => (
                match container.status {
                    Status::Running => "running",
                    Status::Stopped => "stopped",
                    Status::Busy => "busy",
                },
                current_built(&sandbox)
                    .is_some_and(|built| context.runs_built(&sandbox, &container, &built)),
                None,
            ),
            Err(error) => ("unavailable", false, Some(format!("{error:#}"))),
        };
        // The worker's state, while it runs, as the apps show it: a container
        // the runtime reads running may have no link (crash-looping), and the
        // worker says why. A runtime that cannot be reached (its host down)
        // says why itself, more exactly.
        let worker = listed
            .as_ref()
            .and_then(|listed| listed.get(&name))
            .filter(|_| state != "unavailable");
        let (state, current, error) = match worker {
            Some(entry) => (
                entry["state"].as_str().unwrap_or(state).to_owned(),
                entry["image_current"] == true,
                entry["error"].as_str().map(str::to_owned),
            ),
            None => (state.to_owned(), current, error),
        };
        let container = context.owned(&sandbox).ok().flatten();
        let unfetched = unfetched_in(context, &sandbox, container.as_ref()).unwrap_or_default();
        entries.push(json!({
            "name": name, "state": state, "image_current": current,
            "memory": sandbox.memory, "runtime": sandbox.runtime, "repo": sandbox.repo, "clone": sandbox.clone,
            "unfetched": unfetched, "error": error,
        }));
    }
    Ok(entries)
}

/// This worker's own sandboxes as it lists them, by name; `None` without a worker.
fn worker_sandboxes() -> Option<std::collections::HashMap<String, serde_json::Value>> {
    let socket = vendetta_protocol::socket_path().ok()?;
    let listed = vendetta_protocol::Client::connect(&socket, "sandboxes")
        .ok()?
        .call("list_sandboxes", json!({}))
        .ok()?;
    Some(
        listed["sandboxes"]
            .as_array()?
            .iter()
            // Another worker's, through the coordinator, are its own to tell.
            .filter(|entry| entry.get("worker").is_none())
            .filter_map(|entry| Some((entry["name"].as_str()?.to_owned(), entry.clone())))
            .collect(),
    )
}

fn status_print(entries: &[serde_json::Value]) {
    for entry in entries {
        println!(
            "{}\t{}\t{}\tmemory {}{}",
            entry["name"].as_str().unwrap_or_default(),
            entry["state"].as_str().unwrap_or_default(),
            // Only a container there has an image to tell.
            match (entry["state"].as_str(), entry["image_current"] == true) {
                (Some("absent" | "unavailable"), _) => "image unknown",
                (_, true) => "image current",
                (_, false) => "image stale",
            },
            entry["memory"].as_str().unwrap_or_default(),
            entry["unfetched"]
                .as_array()
                .filter(|left| !left.is_empty())
                .map(|left| format!(
                    "\tunfetched: {}",
                    left.iter()
                        .filter_map(|b| b.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .unwrap_or_default(),
        );
        if let Some(error) = entry["error"].as_str() {
            println!("\t{error}");
        }
    }
    if !entries.is_empty() {
        println!("Never cd into a clone on the host: its git config belongs to the sandbox.");
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_a_runtime_refusing_the_images_files_is_checked_again() {
        let refused = anyhow::anyhow!(
            "omp exited with code 126 in the check: Error: runc: exec: \"/bin/sh\": \
             stat /bin/sh: permission denied: OCI permission denied"
        )
        .context("omp in the image does not reach Vendetta's Claude proxy");
        assert!(super::refused_own_files(&refused));
        let broken = anyhow::anyhow!("omp exited with code 1 in the check: 401 Unauthorized");
        assert!(!super::refused_own_files(&broken));
    }

    #[test]
    fn a_replaced_worker_judges_images_by_the_installed_sources() {
        use std::os::unix::fs::PermissionsExt;
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("vendetta");
        let write = |body: &str| {
            std::fs::write(&installed, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let running = std::path::Path::new("/old/vendetta (deleted)");
        write(r#"[ "$*" = "sandbox image sources" ] && echo aaaa"#);
        assert_eq!(
            super::sources_of(running, &installed).unwrap().as_deref(),
            Some("aaaa")
        );
        // The next install's answer, not the first one kept.
        write(r#"[ "$*" = "sandbox image sources" ] && echo bbbbbbbb"#);
        assert_eq!(
            super::sources_of(running, &installed).unwrap().as_deref(),
            Some("bbbbbbbb")
        );
        // One built from no commit has none.
        write("echo; exit 0");
        assert_eq!(super::sources_of(running, &installed).unwrap(), None);
        // Not replaced: this build's own.
        assert_eq!(
            super::sources_of(&installed, &installed)
                .unwrap()
                .as_deref(),
            super::SOURCES
        );
    }

    #[test]
    fn only_a_bind_mounted_inside_a_volume_has_its_mount_point_made() {
        use vendetta_provision::{Bind, Spec, Volume};
        let bind = |source: &str, path: &str| Bind {
            source: source.into(),
            path: path.into(),
            read_only: false,
        };
        let volume = |path: &str| Volume {
            volume: format!("v{path}"),
            path: path.into(),
        };
        let spec = Spec {
            volumes: vec![
                volume("/home/agent/.claude"),
                volume("/home/agent/.local/state"),
            ],
            binds: vec![
                // A host VM's: its user is the image's, so its clone is under the volume.
                bind(
                    "/home/agent/.local/state/vendetta/sandboxes/shop/shop",
                    "/home/agent/.local/state/vendetta/sandboxes/shop/shop",
                ),
                // A desktop's: another home.
                bind(
                    "/home/o/.local/state/x/inbox",
                    "/home/o/.local/state/x/inbox",
                ),
                bind("/srv/claude", "/run/vendetta-claude"),
                // A sibling's name is no prefix of it.
                bind("/x", "/home/agent/.local/stateful"),
            ],
            ..Spec::default()
        };
        assert_eq!(
            super::mount_points_in_volumes(&spec),
            ["/home/agent/.local/state/vendetta/sandboxes/shop/shop"]
        );
    }

    #[test]
    fn a_vm_images_context_adds_the_guest_agent_and_a_hosts_its_podman() {
        use super::*;
        let install = tempfile::tempdir().unwrap();
        let executable = install.path().join("vendetta");
        let sandbox_binaries = [
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
        ];
        for name in std::iter::once("vendetta").chain(sandbox_binaries) {
            std::fs::write(install.path().join(name), name).unwrap();
        }
        let names = |target| -> Vec<&str> {
            context_files_of(&executable, target)
                .unwrap()
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        // The sandbox's context as it always was, so its tags stay.
        let sandbox = names(Target::Sandbox);
        assert_eq!(
            sandbox,
            [
                "Dockerfile",
                "integrations/sandbox/entrypoint.sh",
                "vendetta",
                "vendetta-terminal-tmux",
                "vendetta-diff",
                "vendetta-apps",
                "vendetta-harness-claude",
                "vendetta-harness-omp",
                "vendetta-harness-codex",
                "vendetta-harness-agy",
            ]
        );
        // A VM image without the agent installed says what to do.
        let error = context_files_of(&executable, Target::Guest)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("vendetta-guest is not installed beside vendetta"),
            "{error}"
        );
        std::fs::write(install.path().join("vendetta-guest"), "guest").unwrap();
        assert_eq!(
            names(Target::Guest),
            [&sandbox[..], &["vendetta-guest"]].concat()
        );
        assert!(context_files_of(&executable, Target::Host).is_err());
        std::fs::write(install.path().join("vendetta-provision-podman"), "podman").unwrap();
        assert_eq!(
            names(Target::Host),
            [
                &sandbox[..],
                &["vendetta-guest", "vendetta-provision-podman"]
            ]
            .concat()
        );
        let hash = |target| context_hash(&context_files_of(&executable, target).unwrap());
        assert_ne!(hash(Target::Sandbox), hash(Target::Guest));
        assert_ne!(hash(Target::Guest), hash(Target::Host));
    }

    #[test]
    fn a_projects_size_changes_and_goes_back_to_the_default() {
        use super::*;
        let settings = super::super::Settings::default();
        let mut entry: super::super::projects::Entry = serde_json::from_value(
            serde_json::json!({"repo": "/r", "origin": "existing", "created_ms": 0, "runtime": "vm"}),
        )
        .unwrap();
        set_size(&settings, &mut entry, Some("4g"), Some(4), Some("30G")).unwrap();
        assert_eq!(
            (entry.memory.as_deref(), entry.cpus, entry.disk.as_deref()),
            (Some("4g"), Some(4), Some("30G"))
        );
        set_size(&settings, &mut entry, Some(""), Some(0), None).unwrap();
        assert_eq!(
            (entry.memory.as_deref(), entry.cpus, entry.disk.as_deref()),
            (None, None, Some("30G"))
        );
        assert!(set_size(&settings, &mut entry, None, None, Some("1G")).is_err());
        entry.runtime = Some("podman".into());
        let refused = set_size(&settings, &mut entry, None, Some(2), None).unwrap_err();
        assert!(refused.to_string().contains("VM sandbox only"), "{refused}");
        set_size(&settings, &mut entry, Some("1g"), None, None).unwrap();
    }

    #[test]
    fn a_vm_sandbox_keeps_this_hosts_image_of_its_own_target() {
        use super::*;
        let state = Path::new("/state");
        assert_eq!(
            built_file_for(state, "vm"),
            state.join("sandboxes/image-guest.json")
        );
        assert_eq!(
            built_file_for(state, "podman"),
            state.join("sandboxes/image.json")
        );
        let context = Sandboxes {
            settings: Settings::default(),
            runtime: Runtime::stand_in("microvm", (1000, 1000)),
            state: state.into(),
            instance: String::new(),
            built: built_file_for(state, "microvm"),
        };
        assert_eq!(context.image_name(), "vendetta-sandbox-guest");
        assert_eq!(
            context.registry(),
            "ghcr.io/vendetta-corp/vendetta-sandbox-guest"
        );
        assert!(tag_prefix(&context, "abc").starts_with("vendetta-sandbox-guest:"));
        let container = Sandboxes {
            runtime: Runtime::stand_in("podman", (1000, 1000)),
            ..context.clone()
        };
        assert_eq!(container.image_name(), "vendetta-sandbox");
        // A VM's runtime holds its image; an SSH host's is this host's container one.
        let mut settings = Settings {
            runtime: "vm".into(),
            ..Settings::default()
        };
        settings.projects.insert(
            "g".into(),
            super::super::Project {
                repo: "/r".into(),
                runtime: Some("microvm".into()),
                ..Default::default()
            },
        );
        let sandbox = Sandbox::new(&settings, "g", state).unwrap();
        assert_eq!(image_runtime(&settings, &sandbox), "microvm");
        assert_eq!(container_runtime(&settings), "podman");
    }

    #[test]
    fn proxied_prefixes_are_the_gitconfigs_rewritten_remotes() {
        let config = "# Vendetta\n[url \"http://vendetta-git/git.example.dev/\"]\n\tinsteadOf = https://git.example.dev/\n\tinsteadOf = git@git.example.dev:\n[http \"http://vendetta-git/\"]\n\tproxy = \"socks5h://localhost/run/vendetta-claude/git.sock\"\n";
        assert_eq!(
            proxied_prefixes(config),
            ["https://git.example.dev/", "git@git.example.dev:"]
        );
    }

    use super::*;

    #[test]
    fn only_this_installs_tag_is_current_and_a_pin_carries_over() {
        let context = Sandboxes {
            settings: Settings::default(),
            runtime: Runtime::stand_in("docker", (1001, 1001)),
            state: PathBuf::from("/nonexistent"),
            instance: String::new(),
            built: PathBuf::from("/nonexistent/image.json"),
        };
        let prefix = tag_prefix(&context, "abc123");
        let built = |tag: String| Built {
            tag,
            id: "sha256:1".into(),
            revision: None,
            sources: None,
            compiled: false,
        };
        assert!(built_matches(&context, &built(prefix.clone()), "abc123", None).unwrap());
        assert!(
            built_matches(
                &context,
                &built(format!("{prefix}-claude2.1.300")),
                "abc123",
                None
            )
            .unwrap()
        );
        // An image an earlier install built, its context's hash another.
        assert!(!built_matches(&context, &built(prefix.clone()), "def456", None).unwrap());
        assert!(
            !built_matches(&context, &built(format!("{prefix}-token")), "abc123", None).unwrap()
        );
        assert_eq!(
            pinned_claude(&format!("{prefix}-claude2.1.300")),
            Some("2.1.300")
        );
        assert_eq!(
            pinned_claude(&format!("{prefix}-claude2.1.300-token")),
            Some("2.1.300")
        );
        assert_eq!(pinned_claude(&prefix), None);
    }

    #[test]
    fn a_pulled_image_is_current_only_for_its_own_sources() {
        let mut context = Sandboxes {
            settings: Settings::default(),
            runtime: Runtime::stand_in("podman", (1000, 1000)),
            state: PathBuf::from("/nonexistent"),
            instance: String::new(),
            built: PathBuf::from("/nonexistent/image.json"),
        };
        let pulled = Built {
            tag: "vendetta-sandbox:aaaa".into(),
            id: "sha256:1".into(),
            revision: Some("c1".into()),
            sources: Some("aaaa".into()),
            compiled: false,
        };
        let current = |context: &Sandboxes, own| built_matches(context, &pulled, "x", own).unwrap();
        assert!(current(&context, Some("aaaa")));
        assert!(!current(&context, Some("bbbb")));
        // An install not built from a clean commit never takes a pulled image.
        assert!(!current(&context, None));
        // Nor one that no longer pulls: token mode builds its own.
        context.settings.claude_proxy = super::super::ProxyMode::Token;
        assert!(!current(&context, Some("aaaa")));
        context.settings.claude_proxy = super::super::ProxyMode::Socket;
        context.settings.registry.clear();
        assert!(!current(&context, Some("aaaa")));
        // One compiled here from the install's checkout is current without pulling,
        // for its own sources and the proxy mode it was built for.
        let compiled = Built {
            compiled: true,
            ..pulled.clone()
        };
        let current =
            |context: &Sandboxes, own| built_matches(context, &compiled, "x", own).unwrap();
        assert!(current(&context, Some("aaaa")));
        assert!(!current(&context, Some("bbbb")));
        context.settings.claude_proxy = super::super::ProxyMode::Token;
        assert!(!current(&context, Some("aaaa")));
    }

    #[test]
    fn a_local_compile_builds_what_the_dockerfiles_build_stage_does() {
        let (image, packages) = build_stage(DOCKERFILE).unwrap();
        assert!(image.starts_with("docker.io/library/rust:"), "{image}");
        for package in [
            "vendetta",
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
        ] {
            assert!(
                packages.iter().any(|p| p == package),
                "{package} in {packages:?}"
            );
        }
    }

    #[test]
    fn ci_builds_the_image_when_its_sources_change() {
        let script = include_str!("../../../../../integrations/sandbox/sources.sh");
        let workflow = include_str!("../../../../../.github/workflows/sandbox-image.yml");
        let list = script
            .split("for path in ")
            .nth(1)
            .and_then(|rest| rest.split("; do").next())
            .unwrap();
        let paths: Vec<&str> = list
            .split_whitespace()
            .filter(|word| *word != "\\")
            .collect();
        assert!(
            paths.contains(&"src") && paths.contains(&"Cargo.lock"),
            "{paths:?}"
        );
        for path in paths {
            assert!(
                workflow.contains(&format!("      - {path}\n"))
                    || workflow.contains(&format!("      - {path}/**\n")),
                "the workflow's paths miss {path}"
            );
        }
    }

    #[test]
    fn branches_sent_in_are_plain_names() {
        for good in ["main", "agent/feature-1", "v1.2"] {
            assert!(valid_branch(good), "{good}");
        }
        for bad in [
            "", "-x", "a..b", "a b", "a/", ".a", "a//b", "a:b", "a~1", "HEAD^",
        ] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn the_shipped_image_has_no_sudo_and_names_its_sandbox() {
        assert!(
            !DOCKERFILE
                .lines()
                .filter(|line| !line.trim_start().starts_with('#'))
                .any(|line| line.contains("sudo"))
        );
        assert!(DOCKERFILE.contains("chmod ug-s"));
        // Vendetta's and Claude's programs are root's, and nothing the agent
        // owns is on PATH.
        assert!(DOCKERFILE.contains(
            "--chown=root:root --chmod=0755 /vendetta /vendetta-terminal-tmux /vendetta-diff /vendetta-apps /vendetta-harness-claude /vendetta-harness-omp /vendetta-harness-codex /vendetta-harness-agy /usr/local/bin/"
        ));
        assert!(
            DOCKERFILE
                .contains("install -o root -g root -m 0755 /tmp/claude /usr/local/bin/claude")
        );
        assert!(DOCKERFILE.contains("ENV PATH=/usr/local/bin:/usr/bin:/bin"));
        assert!(
            !ENTRYPOINT
                .lines()
                .any(|line| line.trim_start().starts_with("vendetta "))
        );
        assert!(ENTRYPOINT.contains("VENDETTA_SANDBOX"));
    }
}
