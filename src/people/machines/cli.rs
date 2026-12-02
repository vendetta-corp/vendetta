//! `vendetta machine …`: building the image and creating, starting, stopping,
//! and removing project machines, and moving branches in and out of their
//! clones. The host never runs git inside a clone: it only fetches from one
//! (upload-pack, which git keeps safe for untrusted repositories) and hands
//! one a bundle the machine fetches itself.

use super::{
    Machine, Settings,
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

const DOCKERFILE: &str = include_str!("../../../integrations/machine/Dockerfile");
const ENTRYPOINT: &str = include_str!("../../../integrations/machine/entrypoint.sh");

#[derive(clap::Subcommand)]
pub enum Command {
    /// The machine image.
    Image {
        #[command(subcommand)]
        command: ImageCommand,
    },
    /// Clone the project, create its volumes, and start its container.
    Create { name: String },
    /// Start a stopped machine.
    Start {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Stop a machine; its agents end and resume later.
    Stop {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Move a stopped machine onto the current image, keeping its volumes and clone.
    Recreate {
        name: String,
        /// Stop it first if it runs.
        #[arg(long)]
        stop: bool,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Remove a machine's container.
    Remove {
        name: String,
        /// Also delete its volumes (login, transcripts, history) and its clone.
        #[arg(long)]
        purge: bool,
        /// With --purge, even when branches were not fetched.
        #[arg(long, requires = "purge")]
        force: bool,
    },
    /// State, image, memory, and unfetched branches.
    Status {
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Run claude inside, to /login with your subscription.
    Login { name: String },
    /// Bring the machine's branches into your repo as refs/remotes/machine/*.
    Fetch {
        name: String,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Send a branch of your repo into the machine as refs/remotes/owner/*.
    Update {
        name: String,
        /// The branch; your current one by default.
        reference: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// A shell in the machine's clone.
    Shell { name: String },
    /// The host's attach pane: the attach command, run again whenever the
    /// machine runs again, a placeholder meanwhile.
    #[command(hide = true)]
    AttachPane {
        name: String,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Move every machine onto this install's image: stopped ones at once,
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
    /// Container projects: which of your projects run in a machine.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Attach to a machine of a box that runs its own Vendetta
    /// (`vendetta = true`): its agents show here; the box makes, updates,
    /// and removes it.
    Attach {
        /// The box, in [machines.boxes].
        #[arg(value_name = "BOX")]
        on_box: String,
        /// The box's container project.
        name: String,
    },
    /// Forget an attached machine here; nothing changes on its box.
    Detach {
        /// The attached machine.
        name: String,
    },
    /// What a computer attached to this one's machines asks of it over SSH.
    #[command(hide = true)]
    Attached {
        #[command(subcommand)]
        command: AttachedCommand,
    },
}

/// The box's side of an attached machine (`vendetta-provision-ssh`'s
/// attached mode): only this Vendetta's own machines, never one it is
/// attached to itself.
#[derive(clap::Subcommand)]
pub enum AttachedCommand {
    /// `{NAME: {status, image, labels}}` of those that exist, as JSON.
    Containers { names: Vec<String> },
    /// What its machines run, `{os, arch}`, as JSON.
    Describe,
    /// `{NAME: {cpu, memory, memory_limit, disk}}` of the running ones named, and each
    /// --sized one's writable layer, as JSON.
    Stats {
        #[arg(long)]
        sized: Vec<String>,
        #[arg(last = true)]
        running: Vec<String>,
    },
    /// A command in the machine: a binary-safe pipe, or with --terminal on one.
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
    /// Run a project in a container: an existing one, a new empty one, or a clone.
    #[command(group(clap::ArgGroup::new("source").required(true).args(["existing", "new", "clone"])))]
    Add {
        /// The project's name: required with --new; with --clone, its URL's by default.
        /// Typed as you like: it becomes lowercase, with '-' for spaces and other characters.
        name: Option<String>,
        /// A folder of yours: its git repository. Its machine takes the folder's name, folded the same way.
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
        /// This machine's memory limit, as 512m or 2g.
        #[arg(long)]
        memory: Option<String>,
        /// The admin acts in this Vendetta: an existing folder must be in this home.
        #[arg(long, hide = true)]
        remote: bool,
        /// Run it on this box of [machines.boxes], over SSH, not this computer.
        #[arg(long = "box", value_name = "BOX")]
        on_box: Option<String>,
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
    /// Remove a container project: its container, volumes, and clone, and its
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
    /// Change a container project: the tags agents select its machine by.
    Set {
        name: String,
        /// Its tags, comma-separated, replacing what it had; "" for none.
        #[arg(long, value_name = "TAGS")]
        tags: Option<String>,
    },
    /// The container projects, as JSON.
    List {
        /// In this person's Vendetta (the admin only), done there by their worker.
        #[arg(long, value_name = "PERSON")]
        person: Option<String>,
    },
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
    /// and move stopped machines onto it; running ones are named, never stopped.
    Refresh,
}

/// What `image build` made or pulled last: the tag new and recreated machines run.
#[derive(Serialize, Deserialize)]
pub struct Built {
    pub tag: String,
    pub id: String,
    /// A pulled image's commit and sources hash; none for a local build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<String>,
}

/// The commit this install was built from and the hash of its image's sources
/// (`integrations/machine/sources.sh`): `install.sh` sets them from a clean
/// checkout. None for any other build.
pub const REVISION: Option<&str> = option_env!("VENDETTA_REVISION");
pub const SOURCES: Option<&str> = option_env!("VENDETTA_IMAGE_SOURCES");

/// Where this worker's machines' image is recorded: the admin's own in
/// `machines/image.json`; a person's, the admin's `people/image.json`.
pub fn built_file(state: &Path) -> PathBuf {
    match crate::people::person::current() {
        Some(person) => person
            .root
            .parent()
            .map_or_else(|| state.join("people"), Path::to_path_buf)
            .join("image.json"),
        None => state.join("machines/image.json"),
    }
}

pub struct Machines {
    pub settings: Settings,
    pub runtime: Runtime,
    pub state: PathBuf,
    pub instance: String,
    /// Where `image build` records what it made: people's machines run the
    /// image the admin builds for them, in Podman, whatever the admin's own run.
    pub built: PathBuf,
}

impl Machines {
    pub fn load(config: Option<PathBuf>) -> Result<Self> {
        let settings = super::settings(config)?;
        let state = vendetta_protocol::state_directory();
        Ok(Self {
            runtime: Runtime::new(&settings)?,
            instance: super::instance(&state),
            built: built_file(&state),
            settings,
            state,
        })
    }

    /// The admin's context for people's image: rootless Podman, recorded in
    /// `people/image.json`, never the admin's own machines' image.
    pub fn for_people(config: Option<PathBuf>) -> Result<Self> {
        let mut settings = super::settings(config)?;
        if settings.runtime != super::provisioner::PEOPLE {
            settings.runtime = super::provisioner::PEOPLE.into();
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

    pub fn machine(&self, name: &str) -> Result<Machine> {
        Machine::new(&self.settings, name, &self.state)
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

    /// The container, refused unless this instance made it for this machine;
    /// an attached machine's, as its box's Vendetta tells of its own.
    pub fn owned(&self, machine: &Machine) -> Result<Option<super::provisioner::Container>> {
        let Some(container) = self.on(machine)?.inspect(&machine.container)? else {
            return Ok(None);
        };
        if machine.attached {
            return Ok(Some(container));
        }
        ensure!(
            container.instance == self.instance && container.machine == machine.name,
            "{} was not made by this Vendetta for machine {}; leaving it alone",
            machine.container,
            machine.name
        );
        Ok(Some(container))
    }

    /// The runtime `machine` runs on: its box's, or this computer's.
    pub fn on(&self, machine: &Machine) -> Result<Runtime> {
        if machine.remote() {
            Runtime::for_machine(&self.settings, machine)
        } else {
            Ok(self.runtime.clone())
        }
    }

    /// Whether `container` runs the image last built: on a box, as the box
    /// names its copy.
    pub fn runs_built(
        &self,
        machine: &Machine,
        container: &super::provisioner::Container,
        built: &Built,
    ) -> bool {
        if !machine.remote() {
            // The runtime's socket and its CLI may word one id with or
            // without its digest's name.
            let id = |id: &str| id.trim_start_matches("sha256:").to_owned();
            return id(&container.image) == id(&built.id);
        }
        self.on(machine)
            .and_then(|runtime| runtime.image_id(&built.tag))
            .ok()
            .flatten()
            .is_some_and(|id| super::boxes::same_image(&id, &container.image))
    }

    /// The image new containers run, once it is known to exist.
    fn image(&self) -> Result<Built> {
        let built = self
            .built()?
            .context("No machine image yet: run vendetta machine image refresh")?;
        ensure!(
            self.runtime.image_id(&built.tag)?.is_some(),
            "The image {} is gone: run vendetta machine image refresh",
            built.tag
        );
        Ok(built)
    }

    /// Makes and starts its container. Returns whether its Claude is its
    /// own login: as the admin's resolver says when it is made.
    fn run(&self, machine: &Machine) -> Result<bool> {
        let built = self.image()?;
        let mut machine = machine.clone();
        machine.own_claude = proxies_ready(&machine)?;
        machine.write_instructions(&self.settings.instructions)?;
        let runtime = self.on(&machine)?;
        if machine.remote() {
            super::boxes::ensure_image(&self.runtime, &runtime, &machine, &built.tag)?;
            super::boxes::own_volumes(&runtime, &machine, &built.tag)?;
        }
        runtime.create(super::provisioner::spec(
            &machine,
            &built.tag,
            &self.instance,
        ))?;
        if machine.remote() {
            finish_box(self, &machine)?;
        }
        Ok(machine.own_claude)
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
    if let Command::Attach { on_box, name } = command {
        return super::attached::attach(config, &on_box, &name);
    }
    if let Command::Detach { name } = command {
        return super::attached::detach(&name);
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
    let context = Machines::load(config)?;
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
        Command::Create { name } => {
            let machine = context.machine(&name)?;
            refuse_attached(&machine, "made")?;
            create(&context, &machine)?;
            linked(&context, &machine);
            Ok(())
        }
        Command::Start { name, .. } => {
            let machine = context.machine(&name)?;
            start(&context, &machine)?;
            linked(&context, &machine);
            println!("Started {name}");
            Ok(())
        }
        Command::Stop { name, .. } => {
            let machine = context.machine(&name)?;
            // An attached machine's box says whether there is one.
            if !machine.attached {
                context.owned(&machine)?.context("No such machine")?;
            }
            context.on(&machine)?.stop(&machine.container)?;
            println!("Stopped {name}");
            Ok(())
        }
        Command::Recreate { name, stop, .. } => {
            let machine = context.machine(&name)?;
            refuse_attached(&machine, "updated")?;
            recreate(&context, &machine, stop)?;
            linked(&context, &machine);
            Ok(())
        }
        Command::Remove { name, purge, force } => {
            let machine = context.machine(&name)?;
            refuse_attached(&machine, "removed")?;
            remove(&context, &machine, purge, force)
        }
        Command::Status { name, json } => status(&context, name.as_deref(), json),
        Command::Login { name } => {
            refuse_attached(&context.machine(&name)?, "logged in to Claude")?;
            let machine = running(&context, &name)?;
            interactive(&context, &machine, &[super::provisioner::CLAUDE])
        }
        Command::Shell { name } => {
            let machine = running(&context, &name)?;
            interactive(&context, &machine, &[super::provisioner::BASH])
        }
        Command::Fetch { name, .. } => {
            let machine = context.machine(&name)?;
            refuse_attached(&machine, "fetched from")?;
            let fetched = fetch(&context, &machine)?;
            println!("Fetched {fetched} branches into refs/remotes/machine/");
            Ok(())
        }
        Command::Update {
            name, reference, ..
        } => {
            refuse_attached(&context.machine(&name)?, "sent branches")?;
            let machine = running(&context, &name)?;
            let branch = update(&context, &machine, reference.as_deref())?;
            println!("Sent {branch} to {name} as refs/remotes/owner/{branch}");
            Ok(())
        }
        Command::AttachPane { .. } => unreachable!(),
        Command::UpdateAll { .. }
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
            on_box,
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
            let plan =
                container::resolve(config.clone(), source, make_git, memory, remote, on_box)?;
            if let Some(name) = &name {
                ensure!(
                    vendetta_protocol::machine_name(name).as_deref() == Some(plan.name.as_str()),
                    "{} is named {}: a container project takes its folder's name",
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
            println!("Removing container project {name}:");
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
                        "Removing a container project needs a terminal to confirm, or --confirm {name}"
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
        ProjectCommand::Set { name, tags } => {
            let Some(tags) = tags else {
                bail!("Say what to change: --tags");
            };
            let tags: Vec<String> = tags
                .split(',')
                .map(|tag| tag.trim().to_owned())
                .filter(|tag| !tag.is_empty())
                .collect();
            super::validate_tags("--tags", &tags)?;
            let state = vendetta_protocol::state_directory();
            super::projects::update(&state, |projects| {
                let entry = projects
                    .get_mut(&name)
                    .with_context(|| format!("{name} is not a container project"))?;
                entry.tags = tags.clone();
                Ok(())
            })?;
            if tags.is_empty() {
                println!("{name} has no tags");
            } else {
                println!("{name} is tagged {}", tags.join(", "));
            }
            Ok(())
        }
        ProjectCommand::List { .. } => {
            let context = Machines::load(config)?;
            use vendetta_protocol::rpc::people as wire;
            let machines = wire::MachineList {
                machines: status_entries(&context, None)?
                    .into_iter()
                    .map(|entry| wire::MachineEntry {
                        name: entry["name"].as_str().unwrap_or_default().to_owned(),
                        // A container being changed (`busy`) is out of reach.
                        state: serde_json::from_value(entry["state"].clone())
                            .unwrap_or(wire::ContainerState::Unreachable),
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
                serde_json::to_string_pretty(&container::listing(&machines)?)?
            );
            Ok(())
        }
    }
}

/// Refuses what only the box's own Vendetta does to an attached machine.
pub(super) fn refuse_attached(machine: &Machine, what: &str) -> Result<()> {
    if let (true, Some((on, settings))) = (machine.attached, &machine.on_box) {
        bail!(
            "machine_attached: {} is the box {on}'s own Vendetta's machine and is {what} there \
             (ssh {} vendetta machine …); here it is only attached",
            machine.name,
            settings.ssh
        );
    }
    Ok(())
}

fn running(context: &Machines, name: &str) -> Result<Machine> {
    let machine = context.machine(name)?;
    let container = context.owned(&machine)?.context("No such machine")?;
    ensure!(
        container.status == Status::Running,
        "{name} is not running: vendetta machine start {name}"
    );
    Ok(machine)
}

fn interactive(context: &Machines, machine: &Machine, command: &[&str]) -> Result<()> {
    let status = context
        .on(machine)?
        .interactive_command(&machine.container, &machine.clone, command)?
        .status()?;
    std::process::exit(status.code().unwrap_or(1));
}

/// The build context's files.
fn context_files() -> Result<[(&'static str, Vec<u8>); 7]> {
    let executable = installed_exe()?;
    let bin = executable.parent().context("No install directory")?;
    Ok([
        ("Dockerfile", DOCKERFILE.as_bytes().to_vec()),
        (
            "integrations/machine/entrypoint.sh",
            ENTRYPOINT.as_bytes().to_vec(),
        ),
        ("vendetta", std::fs::read(&executable)?),
        (
            "vendetta-host-tmux",
            std::fs::read(bin.join("vendetta-host-tmux"))
                .context("vendetta-host-tmux is not installed beside vendetta")?,
        ),
        (
            "vendetta-diff",
            std::fs::read(bin.join("vendetta-diff"))
                .context("vendetta-diff is not installed beside vendetta")?,
        ),
        (
            "vendetta-apps",
            std::fs::read(bin.join("vendetta-apps"))
                .context("vendetta-apps is not installed beside vendetta")?,
        ),
        (
            "vendetta-harness-claude",
            std::fs::read(bin.join("vendetta-harness-claude"))
                .context("vendetta-harness-claude is not installed beside vendetta")?,
        ),
    ])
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
fn tag_prefix(context: &Machines, hash: &str) -> String {
    format!(
        "{}:{}-{hash}",
        context.settings.image,
        env!("CARGO_PKG_VERSION")
    )
}

/// This install's `vendetta`: once an install replaced the running binary, the
/// one at its path, whose link names the old inode with " (deleted)".
fn installed_exe() -> Result<PathBuf> {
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

/// The hash of this install's build context, read again only when its
/// binaries change: a worker asks on every listing.
fn install_hash() -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    /// Each binary's size and modification time, and the hash they made.
    type Cached = Option<(Vec<(u64, i64, i64)>, String)>;
    static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    let executable = installed_exe()?;
    let bin = executable.parent().context("No install directory")?;
    let key = [
        executable.clone(),
        bin.join("vendetta-host-tmux"),
        bin.join("vendetta-diff"),
        bin.join("vendetta-apps"),
        bin.join("vendetta-harness-claude"),
    ]
    .iter()
    .map(|path| std::fs::metadata(path).map(|m| (m.len(), m.mtime(), m.mtime_nsec())))
    .collect::<std::io::Result<Vec<_>>>()?;
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, hash)) = cache.as_ref()
        && *cached == key
    {
        return Ok(hash.clone());
    }
    let hash = context_hash(&context_files()?);
    *cache = Some((key, hash.clone()));
    Ok(hash)
}

/// Whether the image last built is this install's, as `image build` would
/// make it now, whether or not the runtime still has it.
pub fn built_is_current(context: &Machines, built: &Built) -> Result<bool> {
    built_matches(context, built, &install_hash()?, SOURCES)
}

/// A pulled image is current when its sources are this install's and this
/// install still pulls; a local one when its context's hash is this install's.
fn built_matches(
    context: &Machines,
    built: &Built,
    hash: &str,
    sources: Option<&str>,
) -> Result<bool> {
    if let Some(pulled) = &built.sources {
        return Ok(Some(pulled.as_str()) == sources && pulls(context, None));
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
/// person's machines run whatever the admin built last, while it is there:
/// only the admin builds, and `people update` builds again.
pub fn image_current(context: &Machines) -> Result<bool> {
    let Some(built) = context.built()? else {
        return Ok(false);
    };
    let ours = crate::people::person::is_person() || built_is_current(context, &built)?;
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
/// (keeping a pinned Claude), then every stopped machine on another image
/// recreated onto it. A running one is named and left alone: its agents may
/// be working, and only its owner recreates it.
fn refresh(context: &Machines) -> Result<()> {
    if context.settings.projects.is_empty() {
        println!("No machines");
        return Ok(());
    }
    // A person's machines move onto the admin's image; only the admin gets it.
    if !crate::people::person::is_person() && !image_current(context)? {
        let pinned = context
            .built()?
            .and_then(|built| pinned_claude(&built.tag).map(str::to_owned));
        obtain(context, pinned.as_deref())?;
    }
    let built = context.image()?;
    let mut failed = Vec::new();
    for name in context.settings.projects.keys() {
        let machine = context.machine(name)?;
        let container = match context.owned(&machine) {
            Ok(Some(container)) => container,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("{name}: {error:#}");
                failed.push(name.clone());
                continue;
            }
        };
        if context.runs_built(&machine, &container, &built) {
            continue;
        }
        match container.status {
            Status::Stopped => {
                if let Err(error) = recreate(context, &machine, false) {
                    eprintln!("{name}: {error:#}");
                    failed.push(name.clone());
                }
            }
            _ => println!(
                "{name} runs on an old image: recreate it once its agents are done \
                 (vendetta machine recreate {name} --stop)"
            ),
        }
    }
    super::updates::prune(context);
    ensure!(failed.is_empty(), "Not recreated: {}", failed.join(", "));
    Ok(())
}

/// Whether this install's image comes from CI's registry: CI builds it for
/// socket mode, the image's user 1000, and the default Claude.
fn pulls(context: &Machines, claude: Option<&str>) -> bool {
    !context.settings.registry.is_empty()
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
pub fn obtain(context: &Machines, claude: Option<&str>) -> Result<()> {
    if pulls(context, claude) {
        pull(context)
    } else {
        build(context, claude)
    }
}

/// Pulls CI's `:latest` and uses it only when it was built from this
/// install's image sources: the same commit, or one that changed none of them.
fn pull(context: &Machines) -> Result<()> {
    if crate::people::person::is_person() {
        bail!("image_unavailable: the admin gets people's machine image: vendetta people update");
    }
    let local = "vendetta machine image build --local";
    let (Some(revision), Some(sources)) = (REVISION, SOURCES) else {
        bail!(
            "This install was not built from a commit (uncommitted changes, or not by install.sh), \
             so CI has no image of it: build it here with {local}"
        );
    };
    let latest = format!("{}:latest", context.settings.registry);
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
         CI is still building it. Run vendetta machine image refresh once CI is done, or \
         build it here with {local}",
        if found.is_empty() {
            "(none)".into()
        } else {
            short(&found)
        },
        short(revision)
    );
    let tag = format!("{}:{}", context.settings.image, short(sources));
    context.runtime.image_tag(&latest, &tag)?;
    verify(context, &tag, None)?;
    record(context, &tag, Some((found.clone(), sources.to_owned())))?;
    println!("Pulled {latest} (commit {}) as {tag}", short(&found));
    Ok(())
}

/// Writes the build context's files, and returns a tag naming them.
fn build_context(directory: &Path) -> Result<String> {
    let files = context_files()?;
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

pub fn build(context: &Machines, claude: Option<&str>) -> Result<()> {
    if crate::people::person::is_person() {
        bail!("image_unavailable: the admin builds people's machine image: vendetta people update");
    }
    let directory = context
        .state
        .join(format!("machines/.build-{}", std::process::id()));
    let result = (|| {
        let hash = build_context(&directory)?;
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
        record(context, &tag, None)?;
        println!("Built {tag}");
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

/// Removes an image that failed a check.
fn reject(context: &Machines, tag: &str) {
    let _ = context.runtime.image_remove(tag, Duration::from_secs(60));
}

/// Checks that vendetta runs in the image and that its Claude reaches the
/// proxy; an image that fails is removed.
fn verify(context: &Machines, tag: &str, claude: Option<&str>) -> Result<()> {
    let mode = context.settings.claude_proxy;
    // A host glibc newer than the image's shows here, not in a machine.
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
        reject(context, tag);
        bail!(
            "vendetta does not run in the image: {}",
            check.stderr.trim()
        );
    }
    // Claude's socket mode (or token mode) must still reach the proxy.
    let scratch = super::proxy_check::scratch();
    let stand = super::proxy_check::Stand::start(&scratch);
    let checked = stand.map(|stand| stand.check(&context.runtime, tag, mode, &scratch));
    let _ = std::fs::remove_dir_all(&scratch);
    let checked = match checked {
        Ok(checked) => checked,
        Err(error) => {
            reject(context, tag);
            return Err(error.context("The Claude proxy check could not run"));
        }
    };
    if let Err(error) = checked {
        reject(context, tag);
        bail!(
            "Claude {} no longer works with Vendetta's Claude proxy in {} mode ({error:#}): \
             build with vendetta machine image build --local --claude <the last version that worked>, \
             or set [machines] claude_proxy = \"{}\"",
            claude.unwrap_or("(the image's default)"),
            mode.name(),
            if mode == super::ProxyMode::Socket {
                "token"
            } else {
                "socket"
            }
        );
    }
    println!("Checked the Claude proxy's {} mode", mode.name());
    Ok(())
}

/// Records the image new and recreated machines run.
fn record(context: &Machines, tag: &str, pulled: Option<(String, String)>) -> Result<()> {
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
    };
    write_private(&context.built_path(), &serde_json::to_vec_pretty(&built)?)?;
    Ok(())
}

/// A folder of machines' files, private to this user, as the state is: one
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

/// The machine's clone of the owner's repository, its origin set.
fn clone(machine: &Machine) -> Result<()> {
    // --no-hardlinks: the container is the owner's uid and must not share
    // object files with the owner's repository.
    let mut clone = Process::new("git");
    clone
        .args(["clone", "--quiet", "--no-hardlinks", "--no-tags", "--"])
        .arg(&machine.repo)
        .arg(&machine.clone)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    checked(clone, "Cloning the project")?;
    set_origin(machine)
}

fn create_volume(context: &Machines, machine: &Machine, volume: &str) -> Result<()> {
    context
        .on(machine)?
        .volume_create(volume, &machine.name, &context.instance)
}

/// What a box's machine needs once it runs: its clone, made inside the
/// first time, and the folders a local one mounts, copied in.
/// Whether the machine's clone was made: a create cut off after the
/// container leaves none, and the same `project add` again finishes it.
pub fn finished(context: &Machines, machine: &Machine) -> bool {
    if !machine.remote() {
        return machine.clone.join(".git").exists();
    }
    let git = format!("{}/.git", machine.clone.display());
    context
        .on(machine)
        .and_then(|runtime| runtime.exec(&machine.container, None, &["test", "-e", &git]))
        .is_ok_and(|output| output.success())
}

fn finish_box(context: &Machines, machine: &Machine) -> Result<()> {
    let runtime = context.on(machine)?;
    super::boxes::make_clone(&runtime, machine, origin_url(machine).as_deref())?;
    super::boxes::sync(&runtime, machine)
}

fn create(context: &Machines, machine: &Machine) -> Result<()> {
    ensure!(
        context.owned(machine)?.is_none()
            && context.on(machine)?.inspect(&machine.container)?.is_none(),
        "{} already exists",
        machine.container
    );
    let runtime = context.on(machine)?;
    for volume in machine.volumes() {
        ensure!(
            !runtime.volume_exists(volume)?,
            "The volume {volume} already exists"
        );
    }
    ensure!(
        machine.remote() || !machine.clone.exists(),
        "{} already exists",
        machine.clone.display()
    );
    ensure!(
        context.built()?.is_some(),
        "No machine image yet: run vendetta machine image build"
    );
    super::projects::directory(&context.state)?;
    private_directory(&machine.directory)?;
    private_directory(&machine.inbox)?;
    // Its target first: the clone's origin comes from the target's gitconfig.
    proxies_ready(machine)?;
    if !machine.remote() {
        clone(machine)?;
    }
    for volume in machine.volumes() {
        create_volume(context, machine, volume)?;
    }
    let own_claude = context.run(machine)?;
    if machine.claude_dir.is_some() && !own_claude {
        println!(
            "Created {}: its Claude uses your login through the Claude proxy",
            machine.name
        );
    } else {
        println!(
            "Created {}: vendetta machine login {} to sign Claude in",
            machine.name, machine.name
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
/// git proxy serves its host in this machine, so agents inside fetch and push
/// there; otherwise the repo's path stays, which the machine cannot reach.
/// Run only on a clone just made, before the machine ever ran in it.
fn set_origin(machine: &Machine) -> Result<()> {
    let Some(url) = origin_url(machine) else {
        return Ok(());
    };
    let mut set = git(&machine.clone);
    set.args(["remote", "set-url", "origin", &url]);
    checked(set, "Setting the clone's origin")?;
    Ok(())
}

/// The owner's repo's own remote, when the machine's git reaches its host
/// through a proxy.
fn origin_url(machine: &Machine) -> Option<String> {
    // The admin's git proxy's, and each of the person's own providers'.
    let mut config = machine
        .git_dir
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("gitconfig")).ok())
        .unwrap_or_default();
    for entry in std::fs::read_dir(machine.directory.join("providers"))
        .into_iter()
        .flatten()
        .flatten()
    {
        config
            .push_str(&std::fs::read_to_string(entry.path().join("gitconfig")).unwrap_or_default());
    }
    let mut get = git(&machine.repo);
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
    let host = crate::projects::identity::normalize(&url)?
        .split_once('/')
        .map(|(host, _)| host.to_owned())?;
    let served = vendetta_protocol::socket_path()
        .and_then(|socket| {
            vendetta_protocol::Client::connect(&socket, "machines")?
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

/// After a machine starts: waits briefly for the worker's link to it, which
/// serves its proxy sockets inside, so git and Claude there work once this
/// returns. Without a worker, or for a machine left stopped, at once.
fn linked(context: &Machines, machine: &Machine) {
    let running = context
        .owned(machine)
        .is_ok_and(|container| container.is_some_and(|c| c.status == Status::Running));
    if !running {
        return;
    }
    let name = machine.name.as_str();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let state = || -> Option<String> {
        let socket = vendetta_protocol::socket_path().ok()?;
        let listed = vendetta_protocol::Client::connect(&socket, "machines")
            .ok()?
            .call("list_machines", serde_json::json!({}))
            .ok()?;
        // Not listed yet: the worker reads the projects again within seconds.
        Some(
            listed["machines"]
                .as_array()?
                .iter()
                .find(|machine| machine["name"] == name)
                .and_then(|machine| machine["state"].as_str())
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
                     See vendetta machine status {name}."
                );
                return;
            }
            Some(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// The machine's providers folder exists before it runs (Docker would make a
/// missing bind source as root), with the worker's includes in it.
fn providers_ready(machine: &Machine) -> Result<()> {
    private_directory(&machine.directory)?;
    private_directory(&machine.directory.join("providers"))?;
    // Best effort: without a worker, git there simply has no providers.
    let _ = vendetta_protocol::socket_path().and_then(|socket| {
        vendetta_protocol::Client::connect(&socket, "machines")?
            .call("proxy_sync", serde_json::json!({}))
    });
    Ok(())
}

/// Before a machine runs: its proxies' folders, each made before the
/// container mounts it (Docker would make a missing bind source as root),
/// and their sockets waited for briefly. Each proxy on its own: a socket
/// that has not come is said, not fatal (Claude retries; git reads its
/// gitconfig at each run). Returns whether its Claude is its own login: a
/// person's machine takes the admin's only while the admin's resolver gives
/// it Claude, asked each time.
pub fn proxies_ready(machine: &Machine) -> Result<bool> {
    providers_ready(machine)?;
    if machine.claude_dir.is_none() && machine.git_dir.is_none() {
        return Ok(machine.own_claude);
    }
    let mut own_claude = machine.own_claude;
    // Its parent, the machine's own folder, is private before anything is made in it.
    private_directory(&machine.directory)?;
    let admin = !crate::people::person::is_person();
    let wait = std::time::Duration::from_secs(if admin { 5 } else { 10 });
    let missing = |dir: &Option<PathBuf>| dir.as_ref().is_some_and(|dir| !dir.is_dir());
    let mut git_wanted;
    let mut claude_coming = true;
    if admin {
        let status = |method: &str| {
            vendetta_protocol::socket_path().and_then(|socket| {
                vendetta_protocol::Client::connect(&socket, "machines")?
                    .call(method, serde_json::json!({}))
            })
        };
        // The git proxy's socket is waited for only while it serves a host,
        // the Claude proxy's only while it runs: no socket comes otherwise.
        git_wanted = status("git_login").is_ok_and(|status| crate::git_proxy::serving(&status));
        claude_coming = status("claude_login").is_ok_and(|status| status["plugin"] == "running");
    } else {
        // The admin's proxies make a person's machine folders: ask them,
        // through their worker and its link to the admin, each time, for
        // whether the admin's git proxy serves. While the folders are still
        // to come, their link to the admin may be coming up, as right after
        // they were added: asked again for a while.
        let needed = missing(&machine.claude_dir) || missing(&machine.git_dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let asked = loop {
            let asked = vendetta_protocol::socket_path().and_then(|socket| {
                vendetta_protocol::Client::connect(&socket, "machines")?.call(
                    "proxy_target",
                    serde_json::json!({ "machine": machine.name }),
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
                machine.name
            ),
            Err(_) => true,
        };
        git_wanted = git_coming;
        let deadline = std::time::Instant::now() + wait;
        while (missing(&machine.claude_dir) || (git_coming && missing(&machine.git_dir)))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Their git folder without the admin's git proxy running, or their
        // Claude folder with their own Claude and nothing shared: made empty,
        // so the machine runs, and served once the admin's proxy has it.
        if let Some(dir) = machine.git_dir.as_ref().filter(|dir| !dir.is_dir()) {
            git_wanted = false;
            private_directory(dir)?;
        }
        if let Some(dir) = machine.claude_dir.as_ref().filter(|dir| !dir.is_dir())
            && own_claude
        {
            private_directory(dir)?;
        }
    }
    let mut wanted = Vec::new();
    if let Some(dir) = &machine.claude_dir {
        crate::claude_proxy::prepare_machine(dir, admin)?;
        if !own_claude {
            wanted.push((dir.join(crate::claude_proxy::SOCKET), "claude"));
        }
    }
    if let Some(dir) = &machine.git_dir {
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
                machine.name
            );
        } else {
            eprintln!(
                "The git proxy has no socket for {} yet; git to the admin's hosts waits for it. \
                 Is [plugins.git-proxy] on? See vendetta git-proxy status.",
                machine.name
            );
        }
    }
    Ok(own_claude)
}

/// `create`, finishing what an earlier run left: the clone, volumes, and
/// container each made only when missing, the container started.
pub fn ensure_created(context: &Machines, machine: &Machine) -> Result<()> {
    if machine.attached {
        return start(context, machine);
    }
    let runtime = context.on(machine)?;
    if let Some(container) = context.owned(machine)? {
        if container.status != Status::Running {
            proxies_ready(machine)?;
            runtime.start(&machine.container)?;
        }
        if machine.remote() {
            finish_box(context, machine)?;
        }
        return Ok(());
    }
    ensure!(
        runtime.inspect(&machine.container)?.is_none(),
        "{} already exists and is not this Vendetta's",
        machine.container
    );
    context.image()?;
    super::projects::directory(&context.state)?;
    private_directory(&machine.directory)?;
    private_directory(&machine.inbox)?;
    if !machine.remote() && !machine.clone.join(".git").exists() {
        ensure!(
            !machine.clone.exists(),
            "{} exists and is not a clone",
            machine.clone.display()
        );
        proxies_ready(machine)?;
        clone(machine)?;
    }
    for volume in machine.volumes() {
        match runtime.volume_owner(volume)? {
            Some((instance, owner)) => ensure!(
                instance == context.instance && owner == machine.name,
                "The volume {volume} was not made by this Vendetta for machine {}",
                machine.name
            ),
            None => {
                ensure!(
                    !runtime.volume_exists(volume)?,
                    "The volume {volume} already exists"
                );
                create_volume(context, machine, volume)?;
            }
        }
    }
    proxies_ready(machine)?;
    context.run(machine).map(|_| ())
}

pub fn start(context: &Machines, machine: &Machine) -> Result<()> {
    // Its box's Vendetta starts it, as it would its own.
    if machine.attached {
        if context
            .owned(machine)?
            .is_none_or(|container| container.status != Status::Running)
        {
            context.on(machine)?.start(&machine.container)?;
        }
        return Ok(());
    }
    let container = context.owned(machine)?.with_context(|| {
        format!(
            "No machine {}: vendetta machine create {}",
            machine.name, machine.name
        )
    })?;
    if container.status != Status::Running {
        proxies_ready(machine)?;
        context.on(machine)?.start(&machine.container)?;
        if machine.remote() {
            finish_box(context, machine)?;
        }
    }
    Ok(())
}

/// The file naming the process that makes a machine's container again: while
/// that process lives, the machine reads `updating` everywhere.
fn updating_file(machine: &Machine) -> PathBuf {
    machine.directory.join(".updating")
}

/// Whether a process is making `machine`'s container again now.
pub fn updating(machine: &Machine) -> bool {
    let Ok(text) = std::fs::read_to_string(updating_file(machine)) else {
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

/// Holds a machine's `updating` mark until dropped.
struct Updating(PathBuf);

impl Updating {
    fn begin(machine: &Machine) -> Result<Self> {
        let pid = std::process::id();
        let start = vendetta_protocol::process::process_start(pid);
        write_private(
            &updating_file(machine),
            format!("{pid} {start}\n").as_bytes(),
        )?;
        Ok(Self(updating_file(machine)))
    }
}

impl Drop for Updating {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn recreate(context: &Machines, machine: &Machine, stop: bool) -> Result<()> {
    let container = context.owned(machine)?.context("No such machine")?;
    // Before anything goes: a missing image would leave no container at all.
    context.image()?;
    let _updating = Updating::begin(machine)?;
    if container.status == Status::Running {
        ensure!(stop, "{} runs: stop it first, or pass --stop", machine.name);
        context.on(machine)?.stop(&machine.container)?;
    }
    context.on(machine)?.remove(&machine.container, false)?;
    context.run(machine)?;
    println!("Recreated {}", machine.name);
    Ok(())
}

/// Branches in the clone whose commits the owner's repo does not have:
/// work that removing the clone would lose.
/// On a box nothing is read here: see `unfetched_in`.
pub fn unfetched(machine: &Machine) -> Result<Vec<String>> {
    if machine.remote() || !machine.clone.exists() {
        return Ok(Vec::new());
    }
    let clone = format!("file://{}", machine.clone.display());
    let mut remote = git(&machine.repo);
    remote.args([
        "-c",
        "protocol.file.allow=always",
        "ls-remote",
        "--heads",
        &clone,
    ]);
    let heads = checked(remote, "Listing the machine's branches")?;
    unknown_heads(machine, &heads)
}

/// `unfetched`, on a box too: its clone's branches read in a throwaway run of
/// its container's image, with no network.
pub fn unfetched_in(
    context: &Machines,
    machine: &Machine,
    container: Option<&super::provisioner::Container>,
) -> Result<Vec<String>> {
    if !machine.remote() {
        return unfetched(machine);
    }
    let Some(container) = container.filter(|_| !machine.attached) else {
        return Ok(Vec::new());
    };
    let heads = super::boxes::heads(&context.on(machine)?, machine, &container.image)?;
    unknown_heads(machine, &heads)
}

/// The branches of `heads` (`SHA\trefs/heads/NAME` lines) whose commits the
/// owner's repo lacks.
fn unknown_heads(machine: &Machine, heads: &str) -> Result<Vec<String>> {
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
        let mut known = git(&machine.repo);
        known.args(["cat-file", "-e", &format!("{sha}^{{commit}}")]);
        if !known.output().is_ok_and(|output| output.status.success()) {
            left.push(name.to_owned());
        }
    }
    Ok(left)
}

/// Fetches every branch of the clone. Upload-pack runs in the clone, which
/// git treats as safe: it ignores the clone's hooks and fsmonitor.
/// On a box the running machine bundles its branches and the owner's repo
/// fetches from the bundle, which git reads as safely.
pub fn fetch(context: &Machines, machine: &Machine) -> Result<usize> {
    let bundle = machine.directory.join(".fetch.bundle");
    let clone = if machine.remote() {
        running(context, &machine.name)?;
        private_directory(&machine.directory)?;
        let any = super::boxes::bundle_out(&context.on(machine)?, machine, &bundle);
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
        ensure!(machine.clone.exists(), "{} has no clone", machine.name);
        format!("file://{}", machine.clone.display())
    };
    let fetched = fetch_from(machine, &clone);
    let _ = std::fs::remove_file(&bundle);
    fetched
}

fn fetch_from(machine: &Machine, clone: &str) -> Result<usize> {
    let mut command = git(&machine.repo);
    command.args([
        "-c",
        "protocol.file.allow=always",
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--prune",
        clone,
        "+refs/heads/*:refs/remotes/machine/*",
    ]);
    checked(command, "Fetching")?;
    let mut count = git(&machine.repo);
    count.args(["for-each-ref", "--format=x", "refs/remotes/machine/"]);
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

/// Bundles the owner's branch into the inbox, where the machine fetches it
/// itself; the host never pushes into the clone, whose hooks would run.
fn update(context: &Machines, machine: &Machine, reference: Option<&str>) -> Result<String> {
    let branch = match reference {
        Some(branch) => branch.to_owned(),
        None => {
            let mut head = git(&machine.repo);
            head.args(["symbolic-ref", "--short", "HEAD"]);
            checked(head, "Reading your current branch")?
                .trim()
                .to_owned()
        }
    };
    ensure!(valid_branch(&branch), "Not a plain branch name: {branch}");
    let bundle = machine
        .inbox
        .join(format!("{}.bundle", branch.replace('/', "--")));
    let mut create = git(&machine.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .arg(format!("refs/heads/{branch}"));
    checked(create, "Bundling your branch")?;
    let bundle_path = bundle.display().to_string();
    let clone = machine.clone.display().to_string();
    let refspec = format!("+refs/heads/{branch}:refs/remotes/owner/{branch}");
    if machine.remote() {
        let result = super::boxes::bundle_in(&context.on(machine)?, machine, &bundle, &refspec);
        let _ = std::fs::remove_file(&bundle);
        result?;
        return Ok(branch);
    }
    let result = context
        .runtime
        .exec(
            &machine.container,
            Some(&machine.clone),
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
        .and_then(|output| output.checked("The machine's fetch"));
    let _ = std::fs::remove_file(&bundle);
    result?;
    Ok(branch)
}

pub fn remove(context: &Machines, machine: &Machine, purge: bool, force: bool) -> Result<()> {
    let container = context.owned(machine)?;
    if purge {
        // Stopped first, so nothing commits after the check.
        if container
            .as_ref()
            .is_some_and(|container| container.status != Status::Stopped)
        {
            context.on(machine)?.stop(&machine.container)?;
        }
        match unfetched_in(context, machine, container.as_ref()) {
            Ok(left) => ensure!(
                left.is_empty() || force,
                "Not fetched yet: {}. Run vendetta machine fetch {}, or pass --force",
                left.join(", "),
                machine.name
            ),
            Err(error) => ensure!(
                force,
                "Cannot tell which branches were fetched ({error:#}); pass --force to purge anyway"
            ),
        }
        for volume in machine.volumes() {
            if let Some((instance, owner)) = context.on(machine)?.volume_owner(volume)? {
                ensure!(
                    instance == context.instance && owner == machine.name,
                    "The volume {volume} was not made by this Vendetta for machine {}; leaving everything alone",
                    machine.name
                );
            }
        }
    }
    if container.is_some() {
        context.on(machine)?.remove(&machine.container, true)?;
    }
    if purge {
        for volume in machine.volumes() {
            if context.on(machine)?.volume_owner(volume)?.is_some() {
                context.on(machine)?.volume_remove(volume)?;
            }
        }
        if machine.directory.exists() {
            std::fs::remove_dir_all(&machine.directory)?;
        }
    }
    println!(
        "Removed {}{}",
        machine.name,
        if purge {
            " with its volumes and clone"
        } else {
            ""
        }
    );
    Ok(())
}

fn status(context: &Machines, name: Option<&str>, json_output: bool) -> Result<()> {
    let entries = status_entries(context, name)?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"machines": entries}))?
        );
        return Ok(());
    }
    status_print(&entries);
    Ok(())
}

fn status_entries(context: &Machines, name: Option<&str>) -> Result<Vec<serde_json::Value>> {
    // An image built by an earlier install is not current, whatever runs it.
    let built = context
        .built()?
        .filter(|built| built_is_current(context, built).unwrap_or(false));
    let names: Vec<String> = match name {
        Some(name) => vec![name.to_owned()],
        None => context.settings.projects.keys().cloned().collect(),
    };
    let listed = worker_machines();
    let mut entries = Vec::new();
    for name in names {
        let machine = context.machine(&name)?;
        let (state, current, error) = match context.owned(&machine) {
            Ok(None) => ("absent", false, None),
            Ok(Some(container)) => (
                match container.status {
                    Status::Running => "running",
                    Status::Stopped => "stopped",
                    Status::Busy => "busy",
                },
                built
                    .as_ref()
                    .is_some_and(|built| context.runs_built(&machine, &container, built)),
                None,
            ),
            Err(error) => ("unavailable", false, Some(format!("{error:#}"))),
        };
        // The worker's state, while it runs, as the apps show it: a container
        // the runtime reads running may have no link (crash-looping), and the
        // worker says why. A runtime that cannot be reached (its box down)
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
        let container = context.owned(&machine).ok().flatten();
        let unfetched = unfetched_in(context, &machine, container.as_ref()).unwrap_or_default();
        entries.push(json!({
            "name": name, "state": state, "image_current": current,
            "memory": machine.memory, "repo": machine.repo, "clone": machine.clone,
            "unfetched": unfetched, "error": error,
        }));
    }
    Ok(entries)
}

/// This worker's own machines as it lists them, by name; `None` without a worker.
fn worker_machines() -> Option<std::collections::HashMap<String, serde_json::Value>> {
    let socket = vendetta_protocol::socket_path().ok()?;
    let listed = vendetta_protocol::Client::connect(&socket, "machines")
        .ok()?
        .call("list_machines", json!({}))
        .ok()?;
    Some(
        listed["machines"]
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
        println!("Never cd into a clone on the host: its git config belongs to the machine.");
    }
}

#[cfg(test)]
mod tests {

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
        let context = Machines {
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
        let mut context = Machines {
            settings: Settings::default(),
            runtime: Runtime::stand_in("podman", (1000, 1000)),
            state: PathBuf::from("/nonexistent"),
            instance: String::new(),
            built: PathBuf::from("/nonexistent/image.json"),
        };
        let pulled = Built {
            tag: "vendetta-machine:aaaa".into(),
            id: "sha256:1".into(),
            revision: Some("c1".into()),
            sources: Some("aaaa".into()),
        };
        let current = |context: &Machines, own| built_matches(context, &pulled, "x", own).unwrap();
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
    }

    #[test]
    fn ci_builds_the_image_when_its_sources_change() {
        let script = include_str!("../../../integrations/machine/sources.sh");
        let workflow = include_str!("../../../.forgejo/workflows/machine-image.yml");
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
    fn the_shipped_image_has_no_sudo_and_names_its_machine() {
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
            "--chown=root:root --chmod=0755 /vendetta /vendetta-host-tmux /vendetta-diff /vendetta-apps /vendetta-harness-claude /usr/local/bin/"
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
        assert!(ENTRYPOINT.contains("VENDETTA_MACHINE"));
    }
}
