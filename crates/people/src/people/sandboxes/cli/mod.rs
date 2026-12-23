//! `vendetta sandbox …`: building the image and creating, starting, stopping,
//! and removing project sandboxes, and moving branches in and out of their
//! clones. The host never runs git inside a clone: it only fetches from one
//! (upload-pack, which git keeps safe for untrusted repositories) and hands
//! one a bundle the sandbox fetches itself.

mod build;
mod image;
mod left;
mod lifecycle;
mod project;
#[cfg(test)]
mod tests;

pub use build::build;
#[cfg(test)]
use build::{DOCKERFILE, ENTRYPOINT, build_stage, refused_own_files};
pub(super) use image::GUEST_BUILT;
#[cfg(feature = "test-hooks")]
pub use image::install_as;
use image::refresh;
pub use image::{Built, ImageCommand, REVISION, image_current};
pub(crate) use image::{
    GUEST_SUFFIX, HOST_SUFFIX, SOURCES, binary_key, built_file, built_file_for, built_is_current,
    container_runtime, current_images, host_image, image_runtime, installed_exe, installed_sources,
    move_stopped, obtain, obtain_for_people, outdated, published,
};
#[cfg(test)]
use image::{
    Target, built_matches, context_files_of, context_hash, pinned_claude, refreshed, sources_of,
    tag_prefix, wait_moved,
};
pub(crate) use left::{Left, Loss, left, unfetched_here};
pub(super) use lifecycle::recreate;
#[cfg(test)]
use lifecycle::{
    Held, clone, mount_points_in_volumes, proxied_prefixes, remove_folder, take_down, valid_branch,
};
pub(crate) use lifecycle::{Purge, ensure_created, finished, proxies_ready, untouched};
use lifecycle::{
    create, finish_box, linked, make_mount_points, remove, status, update, volumes_ready,
};
pub use lifecycle::{fetch, start, updating};
pub use project::ProjectCommand;
use project::project;
#[cfg(test)]
use project::set_size;

use super::{
    Sandbox, Settings,
    images::{self, Named, Via},
    provisioner::{Image, Runtime, Status},
};
use anyhow::{Context, Result, bail, ensure};
use std::path::PathBuf;
#[derive(clap::Subcommand)]
pub enum Command {
    /// The sandbox image.
    Image {
        #[command(subcommand)]
        command: ImageCommand,
    },
    /// Clone the project, create its volumes, and start its container.
    Create {
        /// The sandbox project's name.
        name: String,
    },
    /// Start a stopped sandbox.
    Start {
        /// The sandbox project's name.
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Stop a sandbox; its agents end and resume later.
    Stop {
        /// The sandbox project's name.
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Move a stopped sandbox onto the current image, keeping its volumes and clone;
    /// with --stop, the conversations running in it resume after.
    Recreate {
        /// The sandbox project's name.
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
        /// The sandbox project's name.
        name: String,
        /// Also delete its volumes (login, transcripts, history) and its clone.
        #[arg(long)]
        purge: bool,
        /// With --purge, even when work would be lost: branches not fetched,
        /// what is not committed or on no branch, or what could not be read.
        #[arg(long, requires = "purge")]
        force: bool,
    },
    /// What a new sandbox project can run on here, as JSON: the container
    /// runtime and the VMs, each available or why not.
    Runtimes,
    /// State, image, memory, and unfetched branches.
    Status {
        /// Only this sandbox project.
        name: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run claude inside, to /login with your subscription.
    Login {
        /// The sandbox project's name.
        name: String,
    },
    /// Bring the sandbox's branches into your repo as refs/remotes/sandbox/*.
    Fetch {
        /// The sandbox project's name.
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Send a branch of your repo into the sandbox as refs/remotes/owner/*.
    Update {
        /// The sandbox project's name.
        name: String,
        /// The branch; your current one by default.
        reference: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// A shell in the sandbox's clone.
    Shell {
        /// The sandbox project's name.
        name: String,
    },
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
        /// The link's, which runs as long as the sandbox does.
        #[arg(long)]
        long_lived: bool,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        workdir: Option<PathBuf>,
        name: String,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

/// How a project becomes one a sandbox runs.
pub(super) const ADD_PROJECT: &str =
    "Add one with `vendetta sandbox project add --existing FOLDER` (or NAME --new, or --clone URL)";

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
        let state = vendetta_protocol_rt::state_directory();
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
        let state = vendetta_protocol_rt::state_directory();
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

    /// The user of the image made last: the runtime is asked only when none was.
    pub(crate) fn image_user(&self) -> Result<vendetta_provision::ImageUser> {
        match self.built()?.and_then(|built| built.user) {
            Some(user) => Ok(user),
            None => self.runtime.image_user(),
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

    /// What `sandbox`'s runtime calls `built`: a host is asked, and one that
    /// did not say is an error.
    pub(crate) fn named(&self, sandbox: &Sandbox, built: &Built) -> Result<Named> {
        if !sandbox.remote() {
            return Ok(images::named(built, Via::Here));
        }
        let runtime = self.on(sandbox)?;
        Ok(match runtime.pulls()? {
            Some(repository) => images::named(built, Via::Registry(&repository)),
            None => images::named(built, Via::Copy(runtime.image_id(&built.tag)?)),
        })
    }

    /// Whether `container` runs the image last built, as its runtime names
    /// it. A host that did not say is an error, never "another".
    pub(crate) fn runs_built(
        &self,
        sandbox: &Sandbox,
        container: &super::provisioner::Container,
        built: &Built,
    ) -> Result<bool> {
        Ok(self.named(sandbox, built)?.runs(&container.image))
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

    /// What `sandbox`'s host pulls this install's image as, pushed there by
    /// this process; [`images::NotPushed`] when it was not. Nothing for a
    /// runtime that has the image or gets a copy.
    pub(crate) fn pulled(&self, sandbox: &Sandbox) -> Result<Option<String>> {
        let runtime = self.on(sandbox)?;
        let Some(repository) = runtime.pulls()? else {
            return Ok(None);
        };
        ensure!(
            sandbox.remote(),
            "sandbox_unsupported: the runtime {} says it pulls its images, which only the runtime \
             of a host in [hosts] may: this computer's own has the image itself",
            runtime.driver.name
        );
        let images = self.images_for(sandbox)?;
        let built = images.image()?;
        let reference = images::named(&built, Via::Registry(&repository)).run;
        if images::pushed(&reference) {
            return Ok(Some(reference));
        }
        Err(images::NotPushed {
            locks: images::locks(&self.state),
            runtime: images.runtime,
            id: built.id,
            reference,
        }
        .into())
    }

    /// Whether `sandbox`'s host pulls its image, where a throwaway run is a
    /// container it has to find a place for.
    pub(crate) fn pulls(&self, sandbox: &Sandbox) -> Result<bool> {
        Ok(sandbox.remote() && self.on(sandbox)?.pulls()?.is_some())
    }

    /// `pass`, given this context, and after a push one read again
    /// ([`images::starting_over`]).
    pub(crate) fn starting_over<T>(
        &self,
        config: &Option<PathBuf>,
        mut pass: impl FnMut(&Self) -> Result<T>,
    ) -> Result<T> {
        images::starting_over(|pushes| match pushes {
            0 => pass(self),
            _ => pass(&Self::load(config.clone())?),
        })
    }

    /// What `sandbox`'s container is made of, in place and checked before
    /// anything of an earlier one goes: its image where it runs, with room
    /// there for a container, its proxies' folders and instructions, and its
    /// volumes.
    fn ready(&self, sandbox: &Sandbox) -> Result<Ready> {
        let images = self.images_for(sandbox)?;
        let (image, pulls) = match self.pulled(sandbox)? {
            Some(reference) => (reference, true),
            None => (images.image()?.tag, false),
        };
        if super::is_vm(&sandbox.runtime) {
            super::container::runs_here(&self.settings, &sandbox.runtime)?;
        }
        let mut sandbox = sandbox.clone();
        sandbox.own_claude = proxies_ready(&sandbox)?;
        sandbox.write_instructions(&self.settings.instructions)?;
        // A VM's OS disk is its project's size.
        let disk = sandbox.disk.as_deref().filter(|_| !sandbox.remote());
        let runtime = self.on(&sandbox)?.with_disk(disk);
        if sandbox.remote() && !pulls {
            super::ssh_hosts::ensure_image(&images.runtime, &runtime, &sandbox, &image)?;
        }
        runtime.prepare(&image, &sandbox.container)?;
        if let (true, Some((on, _))) = (pulls, &sandbox.on_host) {
            super::ssh_hosts::record_pulled(&self.state, on, &image)?;
        }
        let image = Image {
            reference: image,
            user: images.image_user()?,
        };
        volumes_ready(self, &sandbox, image.user)?;
        make_mount_points(self, &sandbox, &image)?;
        Ok(Ready {
            sandbox,
            runtime,
            image,
        })
    }

    /// Makes and starts its container. Returns whether its Claude is its
    /// own login: as the admin's resolver says when it is made.
    fn run(&self, ready: Ready) -> Result<bool> {
        let Ready {
            sandbox,
            runtime,
            image,
        } = ready;
        let spec = super::provisioner::spec(&sandbox, &image, &self.instance);
        if let Err(error) = runtime.create(spec) {
            // Half made, the next create would find it and start it as it is.
            let undone = self.owned(&sandbox).and_then(|half| match half {
                Some(_) => runtime.remove(&sandbox.container, true),
                None => Ok(()),
            });
            return Err(error.context(match undone {
                Ok(()) => format!(
                    "{0} has no container now, and what its volumes hold stays: \
                     vendetta sandbox create {0} makes it",
                    sandbox.name
                ),
                Err(unknown) => format!(
                    "Whether {0} has a container now is not known ({unknown:#}), and what its \
                     volumes hold stays: vendetta sandbox start {0} starts it if it has, and \
                     says what makes it if not",
                    sandbox.name
                ),
            }));
        }
        if !sandbox.mounts() {
            finish_box(self, &sandbox).with_context(|| {
                format!(
                    "{0} runs, but is not finished: vendetta sandbox start {0} finishes it",
                    sandbox.name
                )
            })?;
        }
        Ok(sandbox.own_claude)
    }
}

/// What [`Sandboxes::ready`] put in place for [`Sandboxes::run`].
struct Ready {
    sandbox: Sandbox,
    runtime: Runtime,
    image: Image,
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
    let context = Sandboxes::load(config.clone())?;
    if let Some(name) = named(&command)
        && !context.settings.projects.contains_key(name)
    {
        bail!("{}", unknown(name, context.settings.projects.keys()));
    }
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
        } => refresh(&config, &context),
        Command::Image {
            command: ImageCommand::Sources,
        } => unreachable!(),
        Command::Create { name } => context.starting_over(&config, |context| {
            let sandbox = context.sandbox(&name)?;
            refuse_attached(&sandbox, "made")?;
            create(context, &sandbox)?;
            linked(context, &sandbox);
            Ok(())
        }),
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
        Command::Recreate { name, stop, .. } => context.starting_over(&config, |context| {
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
            recreate(context, &sandbox, stop)?;
            linked(context, &sandbox);
            super::updates::resume(context, &sandbox, &restore);
            Ok(())
        }),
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
            println!("{}", fetch(&context, &sandbox)?.said());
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

/// The sandbox `command` names.
fn named(command: &Command) -> Option<&str> {
    match command {
        Command::Create { name }
        | Command::Start { name, .. }
        | Command::Stop { name, .. }
        | Command::Recreate { name, .. }
        | Command::Remove { name, .. }
        | Command::Login { name }
        | Command::Fetch { name, .. }
        | Command::Update { name, .. }
        | Command::Shell { name } => Some(name),
        Command::Status { name, .. } => name.as_deref(),
        _ => None,
    }
}

/// Why `name` names no sandbox here: the ones there are, and how to add one.
fn unknown<'a>(name: &str, projects: impl Iterator<Item = &'a String>) -> String {
    let mut there: Vec<&str> = projects.map(String::as_str).collect();
    there.sort_unstable();
    let there = if there.is_empty() {
        String::new()
    } else {
        format!(": yours are {}", there.join(", "))
    };
    format!("{name} is not a sandbox project{there}. {ADD_PROJECT}")
}

/// Refuses what only the host's own Vendetta does to an attached sandbox.
fn refuse_attached(sandbox: &Sandbox, what: &str) -> Result<()> {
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

pub(super) fn running(context: &Sandboxes, name: &str) -> Result<Sandbox> {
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
