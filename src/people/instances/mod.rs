//! `vendetta instance`: people on this computer. A person is a Vendetta
//! worker, its state, and an app port, all under the admin's account; their
//! agents run only in their container projects, under the admin's Podman.
//! Nothing here needs root.
//!
//! Every command is a list of steps, each a check and its commands. The real
//! run observes, runs the first step not done, and observes again, so a rerun
//! after a failure finishes the job; `--dry-run` prints one observation's plan.

pub(crate) mod registry;
pub(crate) mod setup;
pub(crate) mod system;

use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use registry::{Instance, Registry, State, Store};
use std::collections::HashSet;
use std::io::{BufRead, IsTerminal};
use std::path::{Path, PathBuf};
use system::{Cmd, System, Wait};

const FIRST_PORT: u16 = 8744;
/// Podman's unit that starts `unless-stopped` containers after a reboot.
const RESTART_UNIT: &str = "podman-restart.service";

/// What a person takes from the admin, from now on: each of the admin's
/// capabilities through the admin (`proxy`, the default) or their own (`own`).
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub(crate) struct Shares {
    /// Whose Claude login: the admin's, through the Claude proxy, or their own
    /// account, logged in inside each machine (`vendetta machine login`).
    #[arg(long, value_enum)]
    claude_login: Option<registry::Claude>,
    /// Whose git login for the admin's git hosts.
    #[arg(long, value_enum)]
    git: Option<registry::Git>,
    /// Whose shared services, such as transcription and narration: the
    /// admin's, through the admin's worker, or none.
    #[arg(long, value_enum)]
    services: Option<registry::Services>,
    /// A Master of their own (default on). Off stops theirs and leaves its
    /// machine, stopped; on again starts it, or makes one.
    #[arg(long, value_enum)]
    master: Option<registry::Switch>,
}

impl Shares {
    fn changes(&self) -> Vec<(registry::Capability, registry::Mode)> {
        [
            (registry::Capability::Claude, self.claude_login),
            (registry::Capability::Git, self.git),
            (registry::Capability::Services, self.services),
            (
                registry::Capability::Master,
                self.master.map(registry::Switch::mode),
            ),
        ]
        .into_iter()
        .filter_map(|(capability, mode)| Some((capability, mode?)))
        .collect()
    }

    fn apply(&self, entry: &mut Instance) {
        for (capability, mode) in self.changes() {
            entry.set(capability, mode);
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Add a person: a Vendetta of their own under your account, their agents in containers.
    Add {
        name: String,
        /// Their app port (default: the next free from 8744).
        #[arg(long)]
        port: Option<u16>,
        /// The tailnet host (default: this machine's, from the Tailscale plugin, else your app address's).
        #[arg(long)]
        tailnet_host: Option<String>,
        /// What people see them called (default: NAME).
        #[arg(long)]
        display_name: Option<String>,
        #[command(flatten)]
        shares: Shares,
        /// Do not show a pairing code at the end.
        #[arg(long)]
        no_pair: bool,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show a new pairing code for their app or browser.
    Pair { name: String },
    /// Each person: port, worker, and address.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Bring people's configuration and machines to your install, and restart their workers.
    Update {
        name: Option<String>,
        #[command(flatten)]
        shares: Shares,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a person: their workers, machines, volumes, serve port, and folder.
    Remove {
        name: String,
        /// Keep their folder, as people/.removed/NAME-DATE, with each machine's
        /// volumes exported beside it as tar files.
        #[arg(long)]
        keep_state: bool,
        /// Confirm without a terminal, as typing NAME would.
        #[arg(long, value_name = "NAME")]
        confirm: Option<String>,
        /// Print what goes as JSON, with the plan naming it, and remove nothing.
        #[arg(long)]
        plan: bool,
        /// Remove only while the plan is this one (as --plan printed it).
        #[arg(long, value_name = "PLAN")]
        expect: Option<String>,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Change what people see a person called.
    Rename { name: String, display_name: String },
    /// Your skills and MCP servers, and what each person has picked.
    Shared {
        /// One person's picks (default: what everyone has).
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Share one of your skills or MCP servers with a person, everyone, or
    /// your container projects; nothing is shared until you pick it.
    Pick {
        /// The person (none with --everyone or --machines).
        name: Option<String>,
        #[arg(long, conflicts_with = "mcp")]
        skill: Option<String>,
        #[arg(long)]
        mcp: Option<String>,
        /// Stop sharing it.
        #[arg(long)]
        off: bool,
        /// Everyone: current and future people.
        #[arg(long, conflicts_with = "machines")]
        everyone: bool,
        /// Your own container projects.
        #[arg(long)]
        machines: bool,
        /// Then reload their Claude sessions that predate it, each once idle.
        #[arg(long)]
        reload: bool,
    },
    /// Reload a person's Claude sessions (or your container projects') that
    /// predate the MCP servers you share now, each once idle.
    Reload {
        name: Option<String>,
        #[arg(long)]
        machines: bool,
    },
}

/// What the admin's own configuration gives people.
struct Admin {
    config: Option<PathBuf>,
    machines: crate::people::machines::Settings,
    people: crate::people::person::Limits,
    /// What people's copies of the admin's plugins take, as they declare it.
    inherited: toml::Table,
    /// The plugin serving the apps, whose `app` table holds a person's endpoint.
    apps: String,
}

impl Admin {
    fn load(config: Option<PathBuf>) -> Result<Admin> {
        let loaded = crate::config::Config::load(config.clone())?;
        ensure!(
            loaded.person.is_none(),
            "A person's Vendetta has no people of its own"
        );
        let inherited = inherited_settings();
        Ok(Admin {
            apps: crate::plugins::apps_plugin(&loaded).to_owned(),
            config,
            machines: loaded.machines,
            people: loaded.people,
            inherited,
        })
    }
}

pub(crate) fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    if matches!(
        command,
        Command::Shared { .. } | Command::Pick { .. } | Command::Reload { .. }
    ) {
        return shared_command(command);
    }
    let system = System::from_environment()?;
    let directory = vendetta_protocol::state_directory();
    let admin = Admin::load(config)?;
    if let Command::List { json } = command {
        return list(&system, &directory, json);
    }
    if let Command::Add { name, .. }
    | Command::Pair { name }
    | Command::Remove { name, .. }
    | Command::Rename { name, .. }
    | Command::Update {
        name: Some(name), ..
    } = &command
    {
        ensure!(
            valid_name(name),
            "A person's name is a letter, then lowercase letters, digits, - or _"
        );
        ensure!(
            *name != crate::people::peers::identity::own_name(),
            "{name} is you; a person is someone else"
        );
    }
    let store = Store::open(&directory)?;
    match command {
        Command::Add {
            name,
            port,
            tailnet_host,
            display_name,
            shares,
            no_pair,
            dry_run,
        } => {
            if let Some(display) = &display_name {
                ensure!(
                    vendetta_protocol::sharing::valid_display_name(display),
                    "A display name is 1 to 40 characters with no quote, newline, or control character"
                );
            }
            add(
                &system,
                &store,
                &admin,
                &name,
                port,
                tailnet_host.as_deref(),
                display_name,
                shares,
                no_pair,
                dry_run,
            )
        }
        Command::Rename { name, display_name } => rename(&store, &name, &display_name),
        Command::Pair { name } => {
            let entry = registered(&store, &name)?;
            ensure!(
                entry.state == State::Ready,
                "{name} is not ready; finish with `vendetta instance add {name}`"
            );
            system.run(&pair_command(&name))
        }
        Command::Update {
            name,
            shares,
            dry_run,
        } => update(&system, &store, &admin, name.as_deref(), shares, dry_run),
        Command::Remove {
            name,
            keep_state,
            confirm,
            plan,
            expect,
            dry_run,
        } => remove(
            &system,
            &store,
            &admin,
            &name,
            keep_state,
            confirm,
            Removal { plan, expect },
            dry_run,
        ),
        Command::List { .. }
        | Command::Shared { .. }
        | Command::Pick { .. }
        | Command::Reload { .. } => unreachable!(),
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    vendetta_kit::names::instance_name_problem(name).is_none()
}

fn registered(store: &Store, name: &str) -> Result<Instance> {
    store
        .load()?
        .get(name)
        .cloned()
        .with_context(|| format!("{name} is not a person Vendetta added"))
}

#[derive(Debug, Clone, PartialEq)]
enum Status {
    Done,
    Todo,
    Blocked(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Internal {
    Record,
    Units,
    Folder,
    Image,
    Ready,
    Removing,
    Targets,
    Folders,
    Forget,
}

#[derive(Debug)]
struct Step {
    name: &'static str,
    status: Status,
    cmds: Vec<Cmd>,
    internal: Option<Internal>,
}

impl Step {
    fn new(name: &'static str, status: Status, cmds: Vec<Cmd>) -> Step {
        Step {
            name,
            status,
            cmds,
            internal: None,
        }
    }

    fn internal(mut self, internal: Internal) -> Step {
        self.internal = Some(internal);
        self
    }
}

/// Everything a plan is made from, observed at once.
#[derive(Debug, Default)]
struct Seen {
    entry: Option<Instance>,
    /// Their template units are this install's, and the manager knows them.
    units: bool,
    /// Their folder and config are what the admin decides now.
    folder: bool,
    /// The modes their worker reads.
    shared: Option<registry::Modes>,
    active: bool,
    enabled: bool,
    endpoint: bool,
    /// The Tailscale plugin's status, while it runs: it serves the ports.
    /// Without it, nothing here serves them beyond this computer.
    tailnet: Option<serde_json::Value>,
    /// Their container projects.
    machines: Vec<String>,
    /// Their Master's container project exists.
    master: bool,
    /// Their worker lists a conversation in that project: the Master.
    master_agent: bool,
    /// Their worker lists the Master running.
    master_live: bool,
    /// People's machine image is this install's, in Podman.
    image: bool,
    targets: bool,
    root: bool,
    archive_exists: bool,
}

/// The template units of people's workers: what the admin's user manager
/// runs for each person.
fn unit_texts() -> Result<Vec<(String, String)>> {
    let exe = std::env::current_exe()?;
    let exe = exe.display();
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    let common = |description: &str, start: &str, stop: &str| {
        format!(
            "[Unit]\nDescription={description} for %i\n\n[Service]\nType=exec\n\
             Environment=\"PATH={path}\"\n\
             ExecStart={exe} person %i {start}\n{stop}\
             Restart=always\nRestartSec=5\n\
             # Their machines run in Podman's own scopes; nothing else is theirs here.\n\
             KillMode=process\n\n[Install]\nWantedBy=default.target\n"
        )
    };
    Ok(vec![
        (
            "vendetta-person-schedule@.service".into(),
            common("Vendetta schedule worker", "schedule run", ""),
        ),
        (
            "vendetta-person-notify@.service".into(),
            common(
                "Vendetta worker",
                "notify run",
                &format!("ExecStop={exe} person %i notify stop\nTimeoutStopSec=35\n"),
            ),
        ),
    ])
}

/// The admin's user units folder.
fn units_folder() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("systemd/user")
}

fn units_current() -> bool {
    unit_texts().is_ok_and(|units| {
        units.iter().all(|(name, text)| {
            std::fs::read_to_string(units_folder().join(name)).is_ok_and(|have| have == *text)
        })
    })
}

fn write_units() -> Result<()> {
    for (name, text) in unit_texts()? {
        setup::write_replacing(&units_folder().join(name), &text, 0o644)?;
    }
    Ok(())
}

fn root_of(name: &str) -> PathBuf {
    crate::people::person::root(&vendetta_protocol::state_directory(), name)
}

/// What their config says, as the admin decides it now.
struct Layout {
    root: PathBuf,
    links: PathBuf,
    runtime: PathBuf,
}

impl Layout {
    fn of(name: &str) -> Result<Layout> {
        let runtime = crate::people::person::admin_runtime()?;
        Ok(Layout {
            root: root_of(name),
            links: crate::people::person::links_root(&runtime),
            runtime: crate::people::person::runtime(&runtime, name),
        })
    }

    fn person<'a>(
        &'a self,
        admin: &'a Admin,
        name: &'a str,
        port: u16,
        public_url: &'a str,
        master: bool,
    ) -> setup::Person<'a> {
        setup::Person {
            name,
            admin: ADMIN_NAME.get_or_init(crate::people::peers::identity::own_name),
            root: &self.root,
            links: &self.links,
            runtime: &self.runtime,
            port,
            public_url,
            machines: &admin.machines,
            limits: &admin.people,
            inherited: &admin.inherited,
            apps: &admin.apps,
            master,
        }
    }
}

static ADMIN_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The settings the admin's running plugins declare for people's copies of
/// them (`provider_inherits`); none without a worker, and then their config
/// keeps what it has.
fn inherited_settings() -> toml::Table {
    let answer = vendetta_protocol::socket_path()
        .and_then(|socket| vendetta_protocol::Client::connect(&socket, "instances"))
        .and_then(|client| {
            client.call_timeout(
                "provider_inherits",
                serde_json::json!({}),
                std::time::Duration::from_secs(5),
            )
        });
    // What a person's config already has of them is kept until one answers.
    answer
        .ok()
        .and_then(|answer| toml::Value::try_from(&answer["plugins"]).ok())
        .and_then(|value| value.as_table().cloned())
        .unwrap_or_default()
}

fn observe(
    system: &System,
    store: &Store,
    admin: &Admin,
    name: &str,
    port: Option<u16>,
    archive: Option<&Path>,
) -> Result<Seen> {
    let entry = store.load()?.get(name).cloned();
    let tailnet = crate::plugins::tailnet::read();
    let layout = Layout::of(name)?;
    let units = system::units(name);
    let folder = entry.as_ref().is_some_and(|entry| {
        setup::person_current(&layout.person(
            admin,
            name,
            entry.port,
            &entry.public_url,
            has_master(admin, entry),
        ))
    });
    let state = crate::people::person::state_directory(&layout.root);
    let projects: Vec<String> = crate::people::machines::projects::read(&state)
        .map(|projects| projects.keys().cloned().collect())
        .unwrap_or_default();
    // A project is still a machine while its clone is there: removal takes it.
    let machines: Vec<String> = projects
        .iter()
        .filter(|name| state.join("machines").join(name).join(name).exists())
        .cloned()
        .collect();
    Ok(Seen {
        units: units_current() && system.enabled(RESTART_UNIT),
        folder,
        shared: setup::shared(&state),
        active: system.active(&units),
        enabled: units.iter().all(|unit| system.enabled(unit)),
        endpoint: port.is_some_and(system::endpoint_up),
        tailnet,
        master: projects.iter().any(|project| project == setup::MASTER),
        master_agent: master_listed(name),
        master_live: master_live(name),
        image: crate::people::machines::cli::Machines::for_people(admin.config.clone())
            .and_then(|context| crate::people::machines::cli::image_current(&context))
            .unwrap_or(false),
        machines,
        targets: layout.root.join("targets").exists(),
        root: layout.root.exists(),
        archive_exists: archive.is_some_and(Path::exists),
        entry,
    })
}

/// What `add`, `update`, and `remove` need besides the observation.
struct Plan<'a> {
    name: &'a str,
    port: u16,
    no_pair: bool,
    master: bool,
    /// Their Master was off and is on now: an update makes one again.
    master_back: bool,
    keep_state: Option<PathBuf>,
    podman: PathBuf,
}

impl Plan<'_> {
    fn units(&self, seen: &Seen) -> Step {
        Step::new(
            "units",
            done_if(seen.units),
            vec![
                Cmd::Note(format!(
                    "write {}/vendetta-person-{{schedule,notify}}@.service",
                    units_folder().display()
                )),
                Cmd::systemctl(["daemon-reload"]),
                // Podman starts people's machines again after a reboot.
                Cmd::systemctl(["enable", RESTART_UNIT]),
            ],
        )
        .internal(Internal::Units)
    }

    fn folder(&self, seen: &Seen) -> Step {
        let modes = seen.entry.as_ref().map(Instance::modes);
        Step::new(
            "folder",
            done_if(seen.folder && modes.is_some() && seen.shared == modes),
            vec![Cmd::Note(format!(
                "write {}: their config and what they take from you",
                root_of(self.name).display()
            ))],
        )
        .internal(Internal::Folder)
    }

    /// People's machine image: built in rootless Podman by this install,
    /// whatever runtime the admin's own machines use.
    fn image(&self, seen: &Seen) -> Step {
        // Only for someone who has or gets a machine: their Master's, or one of theirs.
        let needed = self.master || !seen.machines.is_empty();
        Step::new(
            "image",
            done_if(seen.image || !needed),
            vec![Cmd::Note(
                "build people's machine image in rootless Podman (people/image.json)".into(),
            )],
        )
        .internal(Internal::Image)
    }

    /// Their Master: made, its project first, until their worker lists it.
    fn master(&self, seen: &Seen) -> Step {
        let name = self.name;
        Step::new(
            "master",
            // Done only once their worker lists the Master, not when its project exists;
            // back after off, only once it runs: its old conversation is history.
            done_if(
                !self.master
                    || if self.master_back {
                        seen.master_live
                    } else {
                        seen.master_agent
                    },
            ),
            [
                (!seen.master).then(|| {
                    Cmd::person(name, ["machine", "project", "add", setup::MASTER, "--new"])
                }),
                Some(Cmd::person(
                    name,
                    [
                        "agent",
                        "create",
                        "--project",
                        setup::MASTER,
                        "--provider",
                        "claude",
                        "--name",
                        "Master",
                    ],
                )),
                Some(Cmd::Wait(Wait::Master(name.to_owned()))),
            ]
            .into_iter()
            .flatten()
            .collect(),
        )
    }

    /// Without a Master, theirs stopped: its machine stays, as their state.
    fn master_stopped(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        let kept = seen.machines.iter().any(|machine| machine == setup::MASTER);
        Step::new(
            "master",
            if kept {
                ran_once(ran, "master")
            } else {
                Status::Done
            },
            vec![Cmd::person(self.name, ["machine", "stop", setup::MASTER])],
        )
    }

    fn add(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let name = self.name;
        let units = system::units(name);
        let mut start = vec!["enable".to_owned(), "--now".into()];
        start.extend(units.iter().cloned());
        let mut steps = vec![
            Step::new("record", done_if(seen.entry.is_some()), Vec::new())
                .internal(Internal::Record),
            self.units(seen),
            self.folder(seen),
            Step::new(
                "worker",
                done_if(seen.active && seen.enabled && seen.endpoint),
                vec![Cmd::systemctl(start), Cmd::Wait(Wait::Endpoint(self.port))],
            ),
            serve_step(seen, name, self.port),
            Step::new(
                "ready",
                done_if(seen.entry.as_ref().is_some_and(|e| e.state == State::Ready)),
                Vec::new(),
            )
            .internal(Internal::Ready),
            self.image(seen),
        ];
        steps.push(self.master(seen));
        steps.push(Step::new(
            "pair",
            if self.no_pair {
                Status::Done
            } else {
                ran_once(ran, "pair")
            },
            vec![pair_command(name)],
        ));
        steps
    }

    fn update(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let mut restart = vec!["restart".to_owned()];
        restart.extend(system::units(self.name));
        let mut steps = vec![
            self.image(seen),
            self.units(seen),
            self.folder(seen),
            Step::new(
                "restart",
                ran_once(ran, "restart"),
                vec![
                    Cmd::systemctl(restart),
                    Cmd::Wait(Wait::Endpoint(self.port)),
                ],
            ),
            // Their stopped machines onto the image this install built; a
            // running one is named, never stopped.
            Step::new(
                "machines",
                ran_once(ran, "machines"),
                vec![Cmd::person(self.name, ["machine", "image", "refresh"])],
            ),
            if !self.master {
                self.master_stopped(seen, ran)
            } else if self.master_back {
                self.master(seen)
            } else {
                // Theirs is as it was: an update never makes a second one.
                Step::new("master", Status::Done, Vec::new())
            },
        ];
        if seen.entry.as_ref().is_none_or(|e| e.state != State::Ready) {
            block(
                &mut steps,
                &format!(
                    "{} is not ready; finish with `vendetta instance add {}`",
                    self.name, self.name
                ),
            );
        }
        steps
    }

    fn remove(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let name = self.name;
        let mut steps = vec![
            Step::new(
                "removing",
                done_if(
                    seen.entry
                        .as_ref()
                        .is_none_or(|e| e.state == State::Removing),
                ),
                Vec::new(),
            )
            .internal(Internal::Removing),
            {
                let id = format!("instance:{name}");
                let served = seen
                    .tailnet
                    .as_ref()
                    .is_some_and(|status| crate::plugins::tailnet::target(status, &id).is_some());
                Step::new(
                    "serve",
                    done_if(!served),
                    vec![Cmd::Wait(Wait::Tailnet { id, served: false })],
                )
            },
        ];
        // Each machine: its volumes kept first when the state is, then the
        // container and volumes gone, by their own worker's checks.
        let mut machine_cmds = Vec::new();
        for machine in &seen.machines {
            if let Some(archive) = &self.keep_state {
                for volume in volumes(name, machine) {
                    machine_cmds.push(Cmd::podman(
                        &self.podman,
                        [
                            "volume".to_owned(),
                            "export".into(),
                            "--output".into(),
                            volumes_folder(archive)
                                .join(format!("{volume}.tar"))
                                .display()
                                .to_string(),
                            volume,
                        ],
                    ));
                }
            }
            machine_cmds.push(Cmd::person(
                name,
                ["machine", "remove", machine, "--purge", "--force"],
            ));
        }
        if let Some(archive) = &self.keep_state
            && !seen.machines.is_empty()
        {
            machine_cmds.insert(
                0,
                Cmd::Note(format!("make {}", volumes_folder(archive).display())),
            );
        }
        steps.push(Step::new(
            "machines",
            done_if(seen.machines.is_empty()),
            machine_cmds,
        ));
        let mut stop = vec!["disable".to_owned(), "--now".into()];
        stop.extend(system::units(name));
        steps.push(Step::new(
            "worker",
            done_if(!seen.active && !seen.enabled),
            vec![Cmd::systemctl(stop).tolerant()],
        ));
        steps.push(
            Step::new(
                "targets",
                done_if(!seen.targets),
                vec![Cmd::Note(format!(
                    "remove {}",
                    root_of(name).join("targets").display()
                ))],
            )
            .internal(Internal::Targets),
        );
        let folder_note = match &self.keep_state {
            Some(archive) => format!("move {} to {}", root_of(name).display(), archive.display()),
            None => format!("remove {}", root_of(name).display()),
        };
        steps.push(
            Step::new(
                "folder",
                match () {
                    _ if !seen.root => Status::Done,
                    _ if self.keep_state.is_some() && seen.archive_exists => {
                        Status::Blocked(format!(
                            "{} already exists",
                            self.keep_state.as_ref().unwrap().display()
                        ))
                    }
                    _ => Status::Todo,
                },
                vec![Cmd::Note(folder_note)],
            )
            .internal(Internal::Folders),
        );
        steps.push(
            Step::new("forget", ran_once(ran, "forget"), Vec::new()).internal(Internal::Forget),
        );
        steps
    }
}

/// Whether `name`'s worker lists a conversation in their Master's project,
/// live or exited: their Master. False while their worker cannot be asked.
pub(super) fn master_listed(name: &str) -> bool {
    master_in(name, true)
}

/// Whether `name`'s worker lists their Master running.
pub(super) fn master_live(name: &str) -> bool {
    master_in(name, false)
}

fn master_in(name: &str, history: bool) -> bool {
    let Ok(runtime) = crate::people::person::admin_runtime() else {
        return false;
    };
    let socket = vendetta_protocol::socket_path_in(
        &crate::people::person::runtime(&runtime, name),
        &crate::people::person::state_directory(&root_of(name)),
    );
    let Ok(client) = vendetta_protocol::Client::connect(&socket, "instance") else {
        return false;
    };
    let in_master = |listing: &serde_json::Value, field: &str| {
        listing[field].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry["project"] == setup::MASTER)
        })
    };
    client
        .call("list_agents", serde_json::json!({}))
        .is_ok_and(|listing| in_master(&listing, "agents"))
        || history
            && client
                .call("list_history", serde_json::json!({}))
                .is_ok_and(|listing| in_master(&listing, "entries"))
}

/// Where a kept folder's machine volumes are exported: beside it.
fn volumes_folder(archive: &Path) -> PathBuf {
    let mut name = archive.file_name().unwrap_or_default().to_owned();
    name.push(".volumes");
    archive.with_file_name(name)
}

/// A person's machine's volumes, as their worker names them.
fn volumes(name: &str, machine: &str) -> Vec<String> {
    let container = format!("vendetta.{name}.{machine}");
    ["claude", "state", "tools"]
        .iter()
        .map(|kind| format!("{container}-{kind}"))
        .collect()
}

/// Stop every step not yet done.
fn block(steps: &mut [Step], reason: &str) {
    for step in steps {
        if step.status != Status::Done {
            step.status = Status::Blocked(reason.to_owned());
        }
    }
}

fn done_if(done: bool) -> Status {
    if done { Status::Done } else { Status::Todo }
}

fn ran_once(ran: &HashSet<&str>, name: &str) -> Status {
    done_if(ran.contains(name))
}

fn pair_command(name: &str) -> Cmd {
    Cmd::person(name, ["pair"])
}

/// The Tailscale plugin serving their endpoint, at its port and its own name.
/// Without the plugin nothing does, and there is nothing to wait for.
fn serve_step(seen: &Seen, name: &str, port: u16) -> Step {
    let id = format!("instance:{name}");
    let status = match &seen.tailnet {
        None => Status::Done,
        Some(status) => match crate::plugins::tailnet::target(status, &id) {
            Some(target) if target["port_state"] == "served" => Status::Done,
            Some(target) if target["port_state"] == "taken" => Status::Blocked(format!(
                "https:{port} is already served elsewhere: {}",
                target["port_error"].as_str().unwrap_or("not this person's")
            )),
            _ => Status::Todo,
        },
    };
    Step::new(
        "serve",
        status,
        vec![Cmd::Wait(Wait::Tailnet { id, served: true })],
    )
}

/// The first port from 8744 that nothing uses, or `requested` if it is free.
fn choose_port(requested: Option<u16>, recorded: Option<u16>, taken: &HashSet<u16>) -> Result<u16> {
    if let Some(recorded) = recorded {
        ensure!(
            requested.is_none_or(|port| port == recorded),
            "This instance already has port {recorded}"
        );
        return Ok(recorded);
    }
    if let Some(port) = requested {
        ensure!(!taken.contains(&port), "Port {port} is in use");
        return Ok(port);
    }
    (FIRST_PORT..=u16::MAX)
        .find(|port| !taken.contains(port))
        .context("No free port")
}

/// Run `plan` to the end: observe, run the first step not done, again. A step
/// still not done after it ran stops the run.
fn drive(
    system: &System,
    store: &Store,
    name: &str,
    mut observe: impl FnMut() -> Result<Seen>,
    plan: impl Fn(&Seen, &HashSet<&str>) -> Vec<Step>,
    mut internal: impl FnMut(Internal, &Seen) -> Result<()>,
) -> Result<()> {
    let mut ran: HashSet<&str> = HashSet::new();
    loop {
        let seen = observe()?;
        let steps = plan(&seen, &ran);
        let Some(step) = steps.into_iter().find(|step| step.status != Status::Done) else {
            return Ok(());
        };
        let result = (|| {
            if let Status::Blocked(reason) = &step.status {
                bail!("{reason}");
            }
            ensure!(!ran.contains(step.name), "it did not take effect");
            println!("== {name}: {}", step.name);
            for cmd in &step.cmds {
                system.run(cmd)?;
            }
            if let Some(action) = step.internal {
                internal(action, &seen)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            let failed = step.name.to_owned();
            store.update(name, |entry| {
                entry.failed_step = Some(failed);
                true
            })?;
            return Err(error.context(format!("Step {} of {name} failed", step.name)));
        }
        ran.insert(step.name);
    }
}

fn print_plan(name: &str, steps: &[Step]) {
    println!("Plan for {name} (dry run: nothing runs):");
    for step in steps {
        let state = match &step.status {
            Status::Done => "done".to_owned(),
            Status::Todo => "would run".to_owned(),
            Status::Blocked(reason) => format!("blocked: {reason}"),
        };
        println!("  {:<10} {state}", step.name);
        if step.status == Status::Todo {
            for cmd in &step.cmds {
                println!("      $ {cmd}");
            }
            if let Some(internal) = step.internal {
                println!("      ({})", describe(internal));
            }
        }
    }
}

fn describe(internal: Internal) -> &'static str {
    match internal {
        Internal::Record => "record the person in instances.json",
        Internal::Units => "write the template units",
        Internal::Folder => "write their folder, config, and what they take from you",
        Internal::Image => "build people's machine image",
        Internal::Ready => "mark the person ready",
        Internal::Removing => "mark the person as being removed",
        Internal::Targets => "remove their Claude proxy targets",
        Internal::Folders => "remove or keep their folder, and their runtime folder",
        Internal::Forget => "drop the person from instances.json",
    }
}

/// The Podman people's machines run in: the admin's.
fn podman(admin: &Admin) -> PathBuf {
    admin
        .machines
        .runtime_path
        .clone()
        .unwrap_or_else(|| PathBuf::from("podman"))
}

/// Whether they have a Master: people get one (`[people] master`), and
/// theirs is on.
fn has_master(admin: &Admin, entry: &Instance) -> bool {
    admin.people.master && entry.master
}

/// Writes their folder: config, and what they take from the admin.
fn write_folder(admin: &Admin, store: &Store, name: &str) -> Result<()> {
    let entry = registered(store, name)?;
    let layout = Layout::of(name)?;
    setup::write_person(&layout.person(
        admin,
        name,
        entry.port,
        &entry.public_url,
        has_master(admin, &entry),
    ))?;
    setup::share(&layout.root, entry.modes())?;
    store.update(name, |entry| {
        entry.applied = Some(entry.modes());
        true
    })
}

#[allow(clippy::too_many_arguments)]
fn add(
    system: &System,
    store: &Store,
    admin: &Admin,
    name: &str,
    port: Option<u16>,
    tailnet_host: Option<&str>,
    display_name: Option<String>,
    shares: Shares,
    no_pair: bool,
    dry: bool,
) -> Result<()> {
    let registry = store.load()?;
    let entry = registry.get(name).cloned();
    if entry
        .as_ref()
        .is_some_and(|entry| entry.state == State::Removing)
    {
        bail!("{name} is being removed; finish with `vendetta instance remove {name}`");
    }
    if entry.is_none() {
        ensure!(
            !root_of(name).exists(),
            "{} exists and is not a person Vendetta added",
            root_of(name).display()
        );
    }
    // The admin's own endpoint, as their worker knows it.
    let (owner_url, owner_port) = crate::plugins::tailnet::ask_app_address();
    let mut taken = system.listening_ports();
    let tailnet = crate::plugins::tailnet::read();
    if let Some(status) = &tailnet {
        taken.extend(
            status["node"]["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|port| u16::try_from(port.as_u64()?).ok()),
        );
    }
    taken.extend(registry.instances.iter().map(|i| i.port));
    taken.extend(owner_port);
    let port = choose_port(port, entry.as_ref().map(|e| e.port), &taken)?;
    let public_url = match &entry {
        Some(entry) => entry.public_url.clone(),
        None => {
            // The machine's own name: the owner's address may be a service's.
            let node = tailnet
                .as_ref()
                .and_then(|status| status["node"]["host"].as_str())
                .filter(|host| !host.is_empty());
            system::public_url(owner_url.as_deref(), tailnet_host.or(node), port)?
        }
    };
    let theirs = shares
        .master
        .map_or(entry.as_ref().is_none_or(|entry| entry.master), |switch| {
            switch == registry::Switch::On
        });
    let plan = Plan {
        name,
        port,
        no_pair,
        master: admin.people.master && theirs,
        master_back: false,
        keep_state: None,
        podman: podman(admin),
    };
    if dry {
        let seen = observe(system, store, admin, name, Some(port), None)?;
        print_plan(name, &plan.add(&seen, &HashSet::new()));
        return Ok(());
    }
    if entry.is_some() && !shares.changes().is_empty() {
        store.update(name, |entry| {
            shares.apply(entry);
            true
        })?;
    }
    if !system.lingering() {
        eprintln!(
            "Note: your user manager stops when you log out, and their Vendetta with it. \
             Run `loginctl enable-linger` once to keep it running."
        );
    }
    let result = drive(
        system,
        store,
        name,
        || observe(system, store, admin, name, Some(port), None),
        |seen, ran| plan.add(seen, ran),
        |action, _| match action {
            Internal::Record => {
                let mut registry = store.load()?;
                registry.instances.push(Instance {
                    name: name.into(),
                    port,
                    public_url: public_url.clone(),
                    state: State::Adding,
                    failed_step: None,
                    created: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    display_name: display_name.clone(),
                    claude: Default::default(),
                    git: Default::default(),
                    services: Default::default(),
                    master: true,
                    applied: None,
                });
                shares.apply(registry.instances.last_mut().expect("just pushed"));
                store.save(&registry)?;
                // What a new person gets before their worker or Master starts:
                // Claude, Git, and Voice; skills, servers, and passwords off.
                crate::people::sharing::store::defaults(&vendetta_protocol::state_directory(), name)
            }
            Internal::Units => write_units(),
            Internal::Folder => write_folder(admin, store, name),
            Internal::Image => build_image(admin),
            Internal::Ready => store.update(name, |entry| {
                entry.state = State::Ready;
                entry.failed_step = None;
                true
            }),
            _ => Ok(()),
        },
    );
    if let Err(error) = result {
        eprintln!("Rerun `vendetta instance add {name}` to finish; done steps are skipped.");
        return Err(error);
    }
    println!(
        "\n{name} is ready: {}\n\
         Their agents run in their container projects only.\n\
         Their phone needs tailnet access to this machine (invite them or share the machine).",
        system::web_url(&public_url)
    );
    if tailnet.is_none() {
        println!(
            "Nothing serves their endpoint (127.0.0.1:{port}) beyond this computer: enable \
             [plugins.tailscale], or serve it at {public_url} yourself."
        );
    }
    Ok(())
}

fn update(
    system: &System,
    store: &Store,
    admin: &Admin,
    only: Option<&str>,
    shares: Shares,
    dry: bool,
) -> Result<()> {
    let registry: Registry = store.load()?;
    let chosen: Vec<Instance> = match only {
        Some(name) => vec![
            registry
                .get(name)
                .with_context(|| format!("{name} is not a person Vendetta added"))?
                .clone(),
        ],
        None => registry
            .instances
            .iter()
            .filter(|i| i.state == State::Ready)
            .cloned()
            .collect(),
    };
    let mut failed = Vec::new();
    for instance in chosen {
        let name = instance.name.as_str();
        let run = || -> Result<()> {
            if !shares.changes().is_empty() && !dry {
                store.update(name, |entry| {
                    shares.apply(entry);
                    true
                })?;
            }
            let mut chosen = instance.clone();
            shares.apply(&mut chosen);
            // What their folder last said, before this update writes it.
            let had = instance
                .applied
                .map_or(instance.master, |applied| applied.master);
            let plan = Plan {
                name,
                port: instance.port,
                no_pair: true,
                master: has_master(admin, &chosen),
                master_back: admin.people.master && !had,
                keep_state: None,
                podman: podman(admin),
            };
            let seen = observe(system, store, admin, name, Some(instance.port), None)?;
            if dry {
                print_plan(name, &plan.update(&seen, &HashSet::new()));
                return Ok(());
            }
            drive(
                system,
                store,
                name,
                || observe(system, store, admin, name, Some(instance.port), None),
                |seen, ran| plan.update(seen, ran),
                |action, _| match action {
                    Internal::Units => write_units(),
                    Internal::Folder => write_folder(admin, store, name),
                    Internal::Image => build_image(admin),
                    _ => Ok(()),
                },
            )?;
            store.update(name, |entry| {
                entry.failed_step = None;
                true
            })?;
            println!("{name} updated");
            Ok(())
        };
        if let Err(error) = run() {
            eprintln!("{name}: {error:#}");
            failed.push(instance.name.clone());
        }
    }
    ensure!(failed.is_empty(), "Not updated: {}", failed.join(", "));
    Ok(())
}

/// Gets people's machine image in rootless Podman, as `image build` does,
/// recorded apart from the admin's own machines' image.
fn build_image(admin: &Admin) -> Result<()> {
    let context = crate::people::machines::cli::Machines::for_people(admin.config.clone())?;
    crate::people::machines::cli::obtain(&context, None)
}

/// `remove --plan` and `--expect`: the plan names what goes, and removal
/// goes ahead only while it names the same.
struct Removal {
    plan: bool,
    expect: Option<String>,
}

/// What removing a person takes, as lines, and a digest of them without the
/// folder's size, which changes while nothing else does.
fn removal_lines(
    name: &str,
    entry: &Instance,
    seen: &Seen,
    archive: Option<&Path>,
    size: &str,
) -> (Vec<String>, String) {
    let root = root_of(name);
    let display = entry.display_name.as_deref().unwrap_or(name);
    let mut lines = Vec::new();
    let mut stable = Vec::new();
    let mut both = |line: String, kept: String| {
        lines.push(line);
        stable.push(kept);
    };
    match archive {
        Some(archive) => both(
            format!(
                "{display}'s folder {} ({size}) is kept as {}, their machines' volumes exported beside it",
                root.display(),
                archive.display()
            ),
            format!("folder kept {}", archive.display()),
        ),
        None => both(
            format!(
                "{display}'s folder goes: their conversations, chats, paired devices, and \
                 their projects' clones ({}, {size})",
                root.display()
            ),
            format!("folder {}", root.display()),
        ),
    }
    let workers = format!("Their workers: {}", system::units(name).join(", "));
    both(workers.clone(), workers);
    for machine in &seen.machines {
        let line = format!(
            "Machine {machine}: container vendetta.{name}.{machine} and volumes {}",
            volumes(name, machine).join(", ")
        );
        both(line.clone(), line);
    }
    let target = format!("http://127.0.0.1:{}", entry.port);
    let plugin = seen
        .tailnet
        .as_ref()
        .and_then(|status| crate::plugins::tailnet::target(status, &format!("instance:{name}")));
    if let Some(served) = plugin {
        let mut line = format!("tailscale serve https:{} → {target}", entry.port);
        if let Some(service) = served["service"].as_str() {
            line.push_str(&format!(", and {service}"));
        }
        both(line.clone(), line);
    }
    let digest = {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(format!("{name}\n{}", stable.join("\n")).as_bytes());
        digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    (lines, format!("{name}:{digest}"))
}

/// A folder's size, as `du -sh` says it.
fn size_of(path: &Path) -> String {
    std::process::Command::new("du")
        .arg("-sh")
        .arg(path)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .next()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "size unknown".into())
}

#[allow(clippy::too_many_arguments)]
fn remove(
    system: &System,
    store: &Store,
    admin: &Admin,
    name: &str,
    keep_state: bool,
    confirm: Option<String>,
    removal: Removal,
    dry: bool,
) -> Result<()> {
    let entry = registered(store, name)?;
    let archive = keep_state.then(|| {
        crate::people::person::people_root(&vendetta_protocol::state_directory())
            .join(".removed")
            .join(format!("{name}-{}", chrono::Local::now().format("%Y%m%d")))
    });
    let plan = Plan {
        name,
        port: entry.port,
        no_pair: true,
        master: false,
        master_back: false,
        keep_state: archive.clone(),
        podman: podman(admin),
    };
    let seen = observe(system, store, admin, name, None, archive.as_deref())?;
    if dry {
        print_plan(name, &plan.remove(&seen, &HashSet::new()));
        return Ok(());
    }
    if confirm.is_none() && !removal.plan {
        ensure!(
            std::io::stdin().is_terminal(),
            "Removing a person needs a terminal to confirm, or --confirm {name}"
        );
    }
    let root = root_of(name);
    let size = if seen.root {
        size_of(&root)
    } else {
        "already gone".into()
    };
    let (lines, digest) = removal_lines(name, &entry, &seen, archive.as_deref(), &size);
    if removal.plan {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({"plan": digest, "lines": lines}))?
        );
        return Ok(());
    }
    if let Some(expected) = &removal.expect {
        ensure!(
            *expected == digest,
            "What removing {name} takes changed: look at the plan again"
        );
    }
    println!("Removing {name}:");
    for line in &lines {
        println!("  {line}");
    }
    match confirm {
        Some(typed) => ensure!(typed == name, "--confirm must be {name}"),
        None => {
            print!("Type {name} to remove: ");
            use std::io::Write;
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            ensure!(line.trim() == name, "Not removed");
        }
    }
    if let Some(archive) = &archive
        && !seen.machines.is_empty()
    {
        std::fs::create_dir_all(volumes_folder(archive))?;
    }
    let result = drive(
        system,
        store,
        name,
        || observe(system, store, admin, name, None, archive.as_deref()),
        |seen, ran| plan.remove(seen, ran),
        |action, _| match action {
            Internal::Removing => store.update(name, |entry| {
                entry.state = State::Removing;
                true
            }),
            Internal::Targets => remove_tree(&root.join("targets")),
            Internal::Folders => {
                match &archive {
                    Some(archive) => {
                        std::fs::create_dir_all(archive.parent().context("No parent")?)?;
                        std::fs::rename(&root, archive)
                            .with_context(|| format!("Move {}", root.display()))?;
                    }
                    None => remove_tree(&root)?,
                }
                let runtime = crate::people::person::admin_runtime()?;
                remove_tree(&crate::people::person::runtime(&runtime, name))?;
                remove_tree(&crate::people::person::links_root(&runtime).join(name))
            }
            Internal::Forget => {
                crate::people::sharing::store::change(
                    &vendetta_protocol::state_directory(),
                    |sharing| Ok(sharing.forget_person(name)),
                )?;
                store.update(name, |_| false)
            }
            _ => Ok(()),
        },
    );
    if let Err(error) = result {
        eprintln!("Rerun `vendetta instance remove {name}` to finish; done steps are skipped.");
        return Err(error);
    }
    match archive {
        Some(archive) => println!(
            "Removed {name}; their folder is kept at {}.",
            archive.display()
        ),
        None => println!("Removed {name}."),
    }
    Ok(())
}

/// Removes a folder of Vendetta's, never following a link out of it.
fn remove_tree(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            std::fs::remove_dir_all(path).with_context(|| format!("Remove {}", path.display()))
        }
        Ok(_) => std::fs::remove_file(path).with_context(|| format!("Remove {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Where `instance`'s app endpoint is reached now: where the Tailscale
/// plugin's report moved it, else the address it was given.
pub(crate) fn address_in_use(instance: &Instance) -> String {
    let state = crate::people::person::state_directory(&root_of(&instance.name));
    crate::plugins::tailnet::in_use(
        crate::plugins::tailnet::read_moved(&state).as_ref(),
        &instance.public_url,
    )
}

/// The Tailscale plugin's report moved `name`'s address (its name answers,
/// or stopped answering): kept in their state, where their worker answers
/// `app_address` from, then their worker restarted so the plugin serving
/// their apps takes it. `switch` gives the new address for the current.
pub(crate) fn follow_address(
    name: &str,
    switch: impl FnOnce(&str) -> Option<String>,
) -> Result<()> {
    let directory = vendetta_protocol::state_directory();
    let Some(entry) = Store::peek(&directory)?.get(name).cloned() else {
        return Ok(());
    };
    if entry.state != State::Ready {
        return Ok(());
    }
    let Some(url) = switch(&address_in_use(&entry)) else {
        return Ok(());
    };
    crate::plugins::tailnet::write_moved(
        &crate::people::person::state_directory(&root_of(name)),
        &crate::plugins::tailnet::Moved {
            from: entry.public_url.clone(),
            url: url.clone(),
        },
    )?;
    let system = System::from_environment()?;
    system.run(
        &Cmd::systemctl([
            "restart".to_owned(),
            format!("{}{name}.service", system::UNITS[1]),
        ])
        .tolerant(),
    )?;
    eprintln!("{name}'s address is now {url}");
    Ok(())
}

fn rename(store: &Store, name: &str, display_name: &str) -> Result<()> {
    ensure!(
        vendetta_protocol::sharing::valid_display_name(display_name),
        "A display name is 1 to 40 characters with no quote, newline, or control character"
    );
    ensure!(
        store.load()?.get(name).is_some(),
        "{name} is not an instance Vendetta added"
    );
    store.update(name, |entry| {
        entry.display_name = Some(display_name.to_owned());
        true
    })?;
    println!("{name} is now shown as {display_name}");
    Ok(())
}

/// `shared`, `pick`, and `reload`, through the worker, which keeps the picks
/// and reaches people.
fn shared_command(command: Command) -> Result<()> {
    let client =
        vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "instance-shared")?;
    let person = |name: Option<String>, machines: bool| -> Result<String> {
        match (name, machines) {
            (_, true) => Ok(crate::claude_proxy::shared_tools::MACHINES.to_owned()),
            (Some(name), false) => Ok(name),
            (None, false) => anyhow::bail!("Name a person, or --machines"),
        }
    };
    match command {
        Command::Shared { name, json } => {
            let listing = client.call("share_items", serde_json::json!({}))?;
            let picker = match &name {
                Some(name) => Some(client.call("share_picker", serde_json::json!({"name": name}))?),
                None => None,
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&picker.unwrap_or(listing))?
                );
                return Ok(());
            }
            if listing["plugin"] != "running" {
                println!("The claude-proxy plugin is not running: nothing can be shared.");
            }
            match picker {
                Some(picker) => {
                    println!("{}", picker["state"]["detail"].as_str().unwrap_or_default());
                    for item in picker["items"].as_array().into_iter().flatten() {
                        println!(
                            "  {:<11} {:<10} {}{}",
                            item["status"].as_str().unwrap_or_default(),
                            item["subtitle"].as_str().unwrap_or_default(),
                            item["title"].as_str().unwrap_or_default(),
                            if item["everyone"] == true {
                                " (everyone)"
                            } else {
                                ""
                            },
                        );
                    }
                }
                None => {
                    for (kind, key) in [("MCP server", "mcp"), ("Skill", "skills")] {
                        for item in listing[key].as_array().into_iter().flatten() {
                            let name = item["name"].as_str().unwrap_or_default();
                            let everyone = listing["everyone"][key]
                                .as_array()
                                .is_some_and(|names| names.iter().any(|n| n == name));
                            let note = match item["reason"].as_str() {
                                Some(reason) => format!(": {reason}"),
                                None if everyone => " (everyone)".into(),
                                None => String::new(),
                            };
                            println!("  {kind:<10} {name}{note}");
                        }
                    }
                }
            }
            Ok(())
        }
        Command::Pick {
            name,
            skill,
            mcp,
            off,
            everyone,
            machines,
            reload,
        } => {
            let item = match (skill, mcp) {
                (Some(skill), None) => format!("skill:{skill}"),
                (None, Some(mcp)) => format!("mcp:{mcp}"),
                _ => anyhow::bail!("Name one: --skill NAME or --mcp NAME"),
            };
            let mut args = serde_json::json!({"item": item, "on": !off, "reload": reload});
            if everyone {
                args["everyone"] = true.into();
            } else {
                args["name"] = person(name, machines)?.into();
            }
            let said = client.call("instance_share_item", args)?;
            println!(
                "{} {}",
                if off { "No longer shared:" } else { "Shared:" },
                item
            );
            if let Some(reloads) = said["reloads"].as_array() {
                for reload in reloads {
                    describe_reload(reload);
                }
            }
            Ok(())
        }
        Command::Reload { name, machines } => {
            let said = client.call(
                "instance_reload",
                serde_json::json!({"name": person(name, machines)?}),
            )?;
            describe_reload(&said);
            Ok(())
        }
        _ => unreachable!(),
    }
}

fn describe_reload(said: &serde_json::Value) {
    let name = said["name"].as_str().unwrap_or_default();
    if let Some(error) = said["error"].as_str() {
        println!("{name}: {error}");
        return;
    }
    let sessions = said["sessions"].as_array().cloned().unwrap_or_default();
    if sessions.is_empty() {
        println!("{name}: no running conversation predates what you share");
    }
    let waiting = sessions.iter().filter(|s| s["state"] == "pending").count();
    if !sessions.is_empty() {
        println!(
            "{name}: {} conversation{} reload{}; {waiting} once idle",
            sessions.len(),
            if sessions.len() == 1 { "" } else { "s" },
            if sessions.len() == 1 { "s" } else { "" },
        );
    }
}

fn none_if_empty(text: String) -> String {
    if text.is_empty() { "none".into() } else { text }
}

fn list(system: &System, directory: &Path, json: bool) -> Result<()> {
    let mut rows = rows(system, directory)?;
    let registry = Store::peek(directory)?;
    // Their machines and own connections come from the worker, which links to them.
    let client = vendetta_protocol::socket_path()
        .and_then(|socket| vendetta_protocol::Client::connect(&socket, "instance-list"))
        .ok();
    let linked = client
        .as_ref()
        .and_then(|client| client.call("instances", serde_json::json!({})).ok());
    for row in &mut rows {
        let name = row["name"].as_str().unwrap_or_default().to_owned();
        if let Some(instance) = registry.instances.iter().find(|i| i.name == name) {
            row["providers"] = providers(instance);
        }
        let linked_row = linked
            .as_ref()
            .and_then(|linked| linked["instances"].as_array())
            .into_iter()
            .flatten()
            .find(|other| other["name"] == row["name"]);
        // Their machines on an image an earlier install built.
        row["old_images"] = serde_json::json!(
            linked_row
                .and_then(|other| other["projects"].as_array())
                .into_iter()
                .flatten()
                .filter(|project| project["old_image"] == true)
                .filter_map(|project| project["name"].as_str())
                .collect::<Vec<_>>()
        );
        // Their own connections, as the worker's People page words them.
        let page = client.as_ref().and_then(|client| {
            client
                .call(
                    "ui_page",
                    serde_json::json!({"plugin": crate::plugins::ui::WORKER,
                        "page": format!("{}{name}", crate::people::connections::PEOPLE_PAGE)}),
                )
                .ok()
        });
        row["connected"] = serde_json::json!(
            page.as_ref()
                .and_then(|page| page["nodes"].as_object())
                .into_iter()
                .flatten()
                .filter(|(key, _)| key.starts_with("own:"))
                .filter_map(|(_, node)| node["text"].as_str())
                .collect::<Vec<_>>()
        );
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    let tailnet = crate::plugins::tailnet::read();
    if let Some(admin) = tailnet
        .as_ref()
        .and_then(|status| crate::plugins::tailnet::target(status, "admin"))
        && let Some(note) = admin["note"].as_str()
    {
        print!("{}", wrapped("You: ", "     ", note));
    }
    if rows.is_empty() {
        println!("No people. Add one with `vendetta instance add NAME`.");
    }
    for row in rows {
        println!(
            "{}  port {}  {}  {}  worker {}, endpoint {}",
            row["name"].as_str().unwrap_or_default(),
            row["port"],
            row["web"].as_str().unwrap_or_default(),
            row["state"].as_str().unwrap_or_default(),
            row["worker"].as_str().unwrap_or_default(),
            row["endpoint"].as_str().unwrap_or_default(),
        );
        let listed = |on: bool| {
            row["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|provider| provider["origin"] == "admin")
                .filter(|provider| (provider["state"]["status"] == "shared") == on)
                .map(|provider| {
                    let name = provider["id"].as_str().unwrap_or_default();
                    let pending = row["pending"]
                        .as_array()
                        .is_some_and(|pending| pending.iter().any(|id| id == name));
                    if pending {
                        format!("{name} (at the next update)")
                    } else {
                        name.to_owned()
                    }
                })
                .collect::<Vec<_>>()
        };
        let (shared, own) = (listed(true), listed(false));
        println!(
            "    yours: {}; their own: {}",
            none_if_empty(shared.join(", ")).replace("none", "nothing"),
            none_if_empty(own.join(", ")).replace("none", "nothing"),
        );
        let connected: Vec<&str> = row["connected"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line.as_str())
            .collect();
        if !connected.is_empty() {
            println!("    connected: {}", connected.join(", "));
        }
        if let Some(old) = row["old_images"].as_array().filter(|old| !old.is_empty()) {
            let names: Vec<&str> = old.iter().filter_map(|name| name.as_str()).collect();
            print!(
                "{}",
                wrapped(
                    "    ",
                    "    ",
                    &format!(
                        "machines on an old image: {}. Recreate each once its agents \
                         are done (vendetta machine recreate NAME --stop --instance {}).",
                        names.join(", "),
                        row["name"].as_str().unwrap_or_default()
                    )
                )
            );
        }
        if let Some(note) = row["address"]["note"].as_str() {
            print!("{}", wrapped("    ", "    ", note));
        }
    }
    // The policy snippet once, while any name waits for approval.
    if let Some(status) = &tailnet
        && let Some(policy) = status["policy"].as_str()
        && status["targets"]
            .as_array()
            .is_some_and(|targets| targets.iter().any(|t| t["state"] == "waiting"))
    {
        let mut services: Vec<&str> = status["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| target["state"] == "waiting")
            .filter_map(|target| target["service"].as_str())
            .collect();
        services.sort_unstable();
        services.dedup();
        println!(
            "\nFirst define each waiting name in the admin console, Services, Advertise, Define a Service, \
             with endpoint tcp:443: {}.\nThen, once for every name: add this to the tailnet policy \
             (its autoApprovers and grants):\n{policy}",
            services.join(", ")
        );
    }
    Ok(())
}

/// The registry's people, as `instance list --json` shows them.
pub(super) fn list_rows() -> Result<Vec<serde_json::Value>> {
    rows(
        &System::from_environment()?,
        &vendetta_protocol::state_directory(),
    )
}

fn rows(system: &System, directory: &Path) -> Result<Vec<serde_json::Value>> {
    let registry = Store::peek(directory)?;
    // In the worker its own status; in a terminal, the worker's.
    let tailnet = match crate::plugins::tailnet::status() {
        status if status["plugin"] == "running" => Some(status),
        _ => crate::plugins::tailnet::read(),
    };
    let mut rows = Vec::new();
    for instance in &registry.instances {
        let state = match instance.state {
            State::Ready => "ready".to_owned(),
            State::Adding => format!(
                "incomplete: {}",
                instance.failed_step.as_deref().unwrap_or("add")
            ),
            State::Removing => format!(
                "removing: {}",
                instance.failed_step.as_deref().unwrap_or("remove")
            ),
        };
        let worker = system.active(&system::units(&instance.name));
        let endpoint = system::endpoint_up(instance.port);
        // The Tailscale plugin's word on their address: its state, and what
        // the owner should know, such as the one step an approval needs.
        let address = tailnet.as_ref().and_then(|status| {
            let target =
                crate::plugins::tailnet::target(status, &format!("instance:{}", instance.name))?;
            Some(serde_json::json!({
                "state": target["state"],
                "service": target["service"],
                "web_url": target["url"].as_str().map(system::web_url),
                "port_web_url": target["port_url"].as_str().map(system::web_url),
                "service_web_url": target["service_url"].as_str().map(system::web_url),
                "note": target["note"],
                "policy": target["policy"],
            }))
        });
        rows.push(serde_json::json!({
            "name": instance.name,
            "display_name": instance.display_name.as_deref().unwrap_or(&instance.name),
            "port": instance.port,
            "web": system::web_url(&address_in_use(instance)),
            "state": state,
            "worker": if worker { "running" } else { "stopped" },
            "endpoint": if endpoint { "up" } else { "down" },
            // They run this install: there is nothing to be behind.
            "current": true,
            "address": address,
            // What they take from the admin that is not written to their folder yet.
            "pending": registry::Capability::ALL
                .into_iter()
                .filter(|capability| {
                    instance
                        .applied
                        .is_none_or(|applied| applied.get(*capability) != instance.modes().get(*capability))
                })
                .map(|capability| capability.provider())
                .collect::<Vec<_>>(),
        }));
    }
    Ok(rows)
}

/// A note in lines of at most 96 columns, broken only between words, so an
/// address such as `https://host:8743/` is never split across lines.
fn wrapped(first: &str, rest: &str, text: &str) -> String {
    const WIDTH: usize = 96;
    let mut out = String::new();
    let mut line = first.to_owned();
    let mut empty = true;
    for word in text.split_whitespace() {
        if !empty && line.chars().count() + 1 + word.chars().count() > WIDTH {
            out.push_str(&line);
            out.push('\n');
            line = rest.to_owned();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    out.push_str(&line);
    out.push('\n');
    out
}

/// What the admin gives `name` now, each capability as `providers` words it,
/// and their display name; none for someone Vendetta did not add.
pub(super) fn given(name: &str) -> Result<Option<(String, serde_json::Value)>> {
    let registry = Store::peek(&vendetta_protocol::state_directory())?;
    Ok(registry
        .instances
        .iter()
        .find(|instance| instance.name == name)
        .map(|instance| {
            (
                instance
                    .display_name
                    .clone()
                    .unwrap_or_else(|| instance.name.clone()),
                providers(instance),
            )
        }))
}

/// Each of the admin's capabilities as a provider the admin gives this
/// person: `shared` or `off`, a quiet detail while it is not set up on their
/// side yet or the admin has none to give, and the switch (`share`, `unshare`).
fn providers(instance: &Instance) -> serde_json::Value {
    let modes = instance.modes();
    serde_json::Value::Array(
        registry::Capability::ALL
            .into_iter()
            .map(|capability| {
                let mode = modes.get(capability);
                let on = mode == registry::Mode::Proxy;
                let applied = instance
                    .applied
                    .is_some_and(|applied| applied.get(capability) == mode);
                let (name, description, symbol) = capability.shown();
                let mut state = serde_json::json!({"status": if on { "shared" } else { "off" }});
                if !crate::people::capabilities::available(capability) {
                    state["detail"] = "Not set up on your side".into();
                } else if !applied {
                    state["detail"] = "Pending update".into();
                }
                let mut provider = serde_json::json!({
                    "id": capability.provider(),
                    "name": name,
                    "description": description,
                    "icon": {"symbol": symbol},
                    "origin": "admin",
                    "state": state,
                    "actions": [if on { "unshare" } else { "share" }],
                });
                if let Some(confirm) = capability.confirm_off() {
                    provider["confirm_off"] = confirm.into();
                }
                provider
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan<'static> {
        Plan {
            name: "ana",
            port: 8744,
            no_pair: false,
            master: true,
            master_back: false,
            keep_state: None,
            podman: PathBuf::from("podman"),
        }
    }

    fn entry(state: State) -> Instance {
        Instance {
            name: "ana".into(),
            port: 8744,
            public_url: "wss://h.ts.net:8744/v1".into(),
            state,
            failed_step: None,
            created: "2026-11-11T00:00:00Z".into(),
            display_name: None,
            claude: Default::default(),
            git: Default::default(),
            services: Default::default(),
            master: true,
            applied: None,
        }
    }

    fn names(steps: &[Step]) -> Vec<&'static str> {
        steps.iter().map(|step| step.name).collect()
    }

    #[test]
    fn adding_starts_with_the_record_and_ends_with_the_master_and_pairing() {
        let steps = plan().add(&Seen::default(), &HashSet::new());
        assert_eq!(
            names(&steps),
            [
                "record", "units", "folder", "worker", "serve", "ready", "image", "master", "pair"
            ]
        );
        let shown: Vec<String> = steps
            .iter()
            .flat_map(|step| step.cmds.iter().map(ToString::to_string))
            .collect();
        assert!(
            shown.iter().all(|line| !line.contains("sudo")),
            "nothing runs as root: {shown:?}"
        );
        assert!(shown.contains(
            &"systemctl --user enable --now vendetta-person-schedule@ana.service vendetta-person-notify@ana.service".to_owned()
        ));
        // Vendetta never runs tailscale: without the plugin nothing serves it, and
        // there is nothing to wait for.
        assert!(
            shown.iter().all(|line| !line.starts_with("tailscale")),
            "{shown:?}"
        );
        assert_eq!(
            steps
                .iter()
                .find(|step| step.name == "serve")
                .map(|step| &step.status),
            Some(&Status::Done)
        );
        assert!(shown.contains(&"vendetta person ana machine project add master --new".to_owned()));
    }

    #[test]
    fn the_master_step_is_done_only_once_the_master_is_listed() {
        let master = |seen: &Seen| {
            let steps = plan().add(seen, &HashSet::new());
            let step = steps.into_iter().find(|s| s.name == "master").unwrap();
            let shown: Vec<String> = step.cmds.iter().map(ToString::to_string).collect();
            (step.status, shown)
        };
        // Its project made, its Master not: only the Master is made, then waited for.
        let (status, shown) = master(&Seen {
            master: true,
            ..Default::default()
        });
        assert_eq!(status, Status::Todo);
        assert!(
            !shown.iter().any(|line| line.contains("project add")),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|line| line.contains("agent create --project master"))
        );
        assert!(
            shown.last().unwrap().contains("to list their Master"),
            "{shown:?}"
        );
        let (status, _) = master(&Seen {
            master: true,
            master_agent: true,
            ..Default::default()
        });
        assert_eq!(status, Status::Done);
    }

    #[test]
    fn without_a_master_that_step_is_done() {
        let plan = Plan {
            master: false,
            ..plan()
        };
        let steps = plan.add(&Seen::default(), &HashSet::new());
        assert_eq!(
            steps.iter().find(|s| s.name == "master").unwrap().status,
            Status::Done
        );
    }

    #[test]
    fn an_update_makes_their_master_or_stops_it_and_keeps_its_machine() {
        let seen = Seen {
            entry: Some(entry(State::Ready)),
            machines: vec!["master".into()],
            master: true,
            ..Default::default()
        };
        let master = |plan: Plan, seen: &Seen| {
            let steps = plan.update(seen, &HashSet::new());
            let step = steps.into_iter().find(|s| s.name == "master").unwrap();
            let shown: Vec<String> = step.cmds.iter().map(ToString::to_string).collect();
            (step.status, shown)
        };
        // On as it was: an update never makes a second one, listed or not.
        assert_eq!(master(plan(), &seen).0, Status::Done);
        // Back on after off: made again, as on a fresh add.
        let back = Plan {
            master_back: true,
            ..plan()
        };
        let (status, shown) = master(back, &seen);
        assert_eq!(status, Status::Todo);
        assert!(
            shown
                .iter()
                .any(|line| line.contains("agent create --project master"))
        );
        // Off: stopped, never removed.
        let off = || Plan {
            master: false,
            ..plan()
        };
        let (status, shown) = master(off(), &seen);
        assert_eq!(status, Status::Todo);
        assert_eq!(shown, ["vendetta person ana machine stop master"]);
        // Off with no machine of the Master's: nothing to stop.
        let none = Seen {
            machines: Vec::new(),
            master: false,
            ..seen
        };
        assert_eq!(master(off(), &none).0, Status::Done);
    }

    #[test]
    fn the_master_switch_is_a_provider_the_admin_gives_that_asks_before_off() {
        let mut ana = entry(State::Ready);
        let switch = |ana: &Instance| {
            providers(ana)
                .as_array()
                .unwrap()
                .iter()
                .find(|provider| provider["id"] == "master")
                .cloned()
                .unwrap()
        };
        let on = switch(&ana);
        assert_eq!(on["state"]["status"], "shared");
        assert_eq!(on["actions"], serde_json::json!(["unshare"]));
        assert!(on["confirm_off"].as_str().unwrap().contains("not deleted"));
        ana.set(registry::Capability::Master, registry::Switch::Off.mode());
        assert!(!ana.master);
        assert_eq!(switch(&ana)["state"]["status"], "off");
        assert_eq!(registry::Capability::Master.value(false), "off");
    }

    #[test]
    fn removing_takes_each_machine_then_the_workers_then_the_folder() {
        let seen = Seen {
            entry: Some(entry(State::Ready)),
            machines: vec!["master".into(), "pinebox".into()],
            active: true,
            enabled: true,
            targets: true,
            root: true,
            ..Default::default()
        };
        let keep = Plan {
            keep_state: Some(PathBuf::from("/s/people/.removed/ana-20261111")),
            ..plan()
        };
        let steps = keep.remove(&seen, &HashSet::new());
        assert_eq!(
            names(&steps),
            [
                "removing", "serve", "machines", "worker", "targets", "folder", "forget"
            ]
        );
        let machines: Vec<String> = steps[2].cmds.iter().map(ToString::to_string).collect();
        assert_eq!(
            machines[1],
            "podman volume export --output /s/people/.removed/ana-20261111.volumes/vendetta.ana.master-claude.tar vendetta.ana.master-claude"
        );
        assert!(
            machines
                .contains(&"vendetta person ana machine remove pinebox --purge --force".to_owned())
        );
        let (lines, digest) = removal_lines("ana", &entry(State::Ready), &seen, None, "1G");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("vendetta.ana.pinebox"))
        );
        let (_, again) = removal_lines("ana", &entry(State::Ready), &seen, None, "2G");
        assert_eq!(digest, again, "the size is not part of the plan");
    }

    #[test]
    fn an_update_needs_a_ready_person() {
        let seen = Seen {
            entry: Some(entry(State::Adding)),
            ..Default::default()
        };
        let steps = plan().update(&seen, &HashSet::new());
        assert!(
            steps
                .iter()
                .all(|step| matches!(step.status, Status::Blocked(_) | Status::Done))
        );
    }

    #[test]
    fn ports_skip_what_is_taken() {
        let taken = HashSet::from([8744, 8745]);
        assert_eq!(choose_port(None, None, &taken).unwrap(), 8746);
        assert_eq!(choose_port(None, Some(8744), &taken).unwrap(), 8744);
        assert!(choose_port(Some(8744), None, &taken).is_err());
    }

    #[test]
    fn names_are_peoples() {
        assert!(valid_name("ana") && valid_name("bo-2"));
        assert!(!valid_name("root") && !valid_name("Ana") && !valid_name("a.b"));
    }
}
