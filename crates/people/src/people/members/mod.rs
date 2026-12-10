//! `vendetta people`: people on this host. A person is a Vendetta
//! worker, its state, and an app port, all under the admin's account; their
//! agents run only in their sandbox projects, under the admin's Podman.
//! Nothing here needs root.
//!
//! Every command is a list of steps, each a check and its commands. The real
//! run observes, runs the first step not done, and observes again, so a rerun
//! after a failure finishes the job; `--dry-run` prints one observation's plan.

pub mod registry;
pub mod setup;
pub mod system;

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

/// A person's own Master, from now on: on (the default) or off. Off stops
/// theirs and keeps its sandbox, stopped; on again starts it, or makes one.
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct Settings {
    #[arg(long, value_enum)]
    master: Option<registry::Switch>,
}

impl Settings {
    fn changes(&self) -> bool {
        self.master.is_some()
    }

    fn apply(&self, entry: &mut Instance) {
        if let Some(master) = self.master {
            entry.master = master == registry::Switch::On;
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Add a person: a Vendetta of their own under your account, their agents in sandboxes.
    Add {
        name: String,
        /// Their app port (default: the next free from 8744).
        #[arg(long)]
        port: Option<u16>,
        /// The tailnet host (default: this host's, from the Tailscale plugin, else your app address's).
        #[arg(long)]
        tailnet_host: Option<String>,
        /// What people see them called (default: NAME).
        #[arg(long)]
        display_name: Option<String>,
        /// Do not show how to connect at the end.
        #[arg(long, hide = true)]
        no_pair: bool,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Their address, a new pairing code, and a QR code to hand over.
    Connect { name: String },
    /// Each person: status, address, what they get, and their projects.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Bring people's configuration and sandboxes to your install, and restart their workers.
    Update {
        name: Option<String>,
        #[command(flatten)]
        settings: Settings,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a person: their workers, sandboxes, volumes, serve port, and folder.
    Remove {
        name: String,
        /// Keep their folder, as people/.removed/NAME-DATE, with each sandbox's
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
}

/// What the admin's own configuration gives people.
struct Admin {
    config: Option<PathBuf>,
    sandboxes: vendetta_base::settings::sandboxes::Settings,
    people: vendetta_base::settings::person::Limits,
    /// What people's copies of the admin's plugins take, as they declare it.
    inherited: toml::Table,
    /// The plugin serving the apps, whose `app` table holds a person's endpoint.
    apps: String,
}

impl Admin {
    fn load(config: Option<PathBuf>) -> Result<Admin> {
        let loaded = vendetta_base::config::Config::load(config.clone())?;
        ensure!(
            loaded.person.is_none(),
            "A person's Vendetta has no people of its own"
        );
        let inherited = inherited_settings();
        Ok(Admin {
            apps: vendetta_plugins::apps_plugin(&loaded.plugins).to_owned(),
            config,
            sandboxes: loaded.sandboxes,
            people: loaded.people,
            inherited,
        })
    }
}

pub fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    match &command {
        Command::List { json } => return super::sharing::cli::people_list(*json),
        Command::Connect { name } => return super::sharing::cli::people_connect(name),
        Command::Rename { name, display_name } => {
            return super::sharing::cli::people_rename(name, display_name);
        }
        _ => {}
    }
    let system = System::from_environment()?;
    let directory = vendetta_protocol::state_directory();
    let admin = Admin::load(config)?;
    if let Command::Add { name, .. }
    | Command::Remove { name, .. }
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
                no_pair,
                dry_run,
            )
        }
        Command::Update {
            name,
            settings,
            dry_run,
        } => update(&system, &store, &admin, name.as_deref(), settings, dry_run),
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
        Command::List { .. } | Command::Connect { .. } | Command::Rename { .. } => unreachable!(),
    }
}

pub fn valid_name(name: &str) -> bool {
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
    active: bool,
    enabled: bool,
    endpoint: bool,
    /// The Tailscale plugin's status, while it runs: it serves the ports.
    /// Without it, nothing here serves them beyond this host.
    tailnet: Option<serde_json::Value>,
    /// Their sandbox projects.
    sandboxes: Vec<String>,
    /// Their Chats sandbox project exists.
    chats: bool,
    /// Their worker lists the Master's conversation.
    master_agent: bool,
    /// Their worker lists the Master running.
    master_live: bool,
    /// People's sandbox image is this install's, in Podman.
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
    let path =
        vendetta_instance::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    let common = |description: &str, start: &str, stop: &str| {
        format!(
            "[Unit]\nDescription={description} for %i\n\n[Service]\nType=exec\n\
             Environment=\"PATH={path}\"\n\
             ExecStart={exe} person %i {start}\n{stop}\
             Restart=always\nRestartSec=5\n\
             # Their sandboxes run in Podman's own scopes; nothing else is theirs here.\n\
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
    vendetta_protocol::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(vendetta_protocol::dirs::var_os("HOME").unwrap_or_default())
                .join(".config")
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
        vendetta_base::files::write_replacing(&units_folder().join(name), &text, 0o644)?;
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
            sandboxes: &admin.sandboxes,
            limits: &admin.people,
            inherited: &admin.inherited,
            apps: &admin.apps,
            master,
        }
    }
}

vendetta_instance::instance_local! {
    static ADMIN_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
}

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
    let tailnet = crate::people::tailnet::read();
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
    let projects: Vec<String> = crate::people::sandboxes::projects::read(&state)
        .map(|projects| projects.keys().cloned().collect())
        .unwrap_or_default();
    // A project is still a sandbox while its clone is there: removal takes it.
    let sandboxes: Vec<String> = projects
        .iter()
        .filter(|name| state.join("sandboxes").join(name).join(name).exists())
        .cloned()
        .collect();
    Ok(Seen {
        units: units_current() && system.enabled(RESTART_UNIT),
        folder,
        active: system.active(&units),
        enabled: units.iter().all(|unit| system.enabled(unit)),
        endpoint: port.is_some_and(system::endpoint_up),
        tailnet,
        chats: projects
            .iter()
            .any(|project| project == crate::people::sandboxes::CHATS_SANDBOX),
        master_agent: master_listed(name),
        master_live: master_live(name),
        image: crate::people::sandboxes::cli::Sandboxes::for_people(admin.config.clone())
            .and_then(|context| crate::people::sandboxes::cli::image_current(&context))
            .unwrap_or(false),
        sandboxes,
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
                // Podman starts people's sandboxes again after a reboot.
                Cmd::systemctl(["enable", RESTART_UNIT]),
            ],
        )
        .internal(Internal::Units)
    }

    fn folder(&self, seen: &Seen) -> Step {
        Step::new(
            "folder",
            done_if(seen.folder && seen.entry.is_some()),
            vec![Cmd::Note(format!(
                "write {}: their config",
                root_of(self.name).display()
            ))],
        )
        .internal(Internal::Folder)
    }

    /// People's sandbox image: built in rootless Podman by this install,
    /// whatever runtime the admin's own sandboxes use.
    fn image(&self, seen: &Seen) -> Step {
        // Only for someone who has or gets a sandbox: their Master's, or one of theirs.
        let needed = self.master || !seen.sandboxes.is_empty();
        Step::new(
            "image",
            done_if(seen.image || !needed),
            vec![Cmd::Note(
                "build people's sandbox image in rootless Podman (people/image.json)".into(),
            )],
        )
        .internal(Internal::Image)
    }

    /// Their Master: made, their Chats first, until their worker lists it.
    fn master(&self, seen: &Seen) -> Step {
        let name = self.name;
        let chats = crate::people::sandboxes::CHATS_SANDBOX;
        let folder = master_folder(name);
        let folder = folder.to_str().unwrap_or_default();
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
                (!seen.chats)
                    .then(|| Cmd::person(name, ["sandbox", "project", "add", chats, "--new"])),
                Some(Cmd::person(
                    name,
                    [
                        "agent",
                        "create",
                        "--project",
                        chats,
                        "--cwd",
                        folder,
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

    /// Without a Master, theirs stopped with their Chats sandbox, which stays theirs.
    fn master_stopped(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        let chats = crate::people::sandboxes::CHATS_SANDBOX;
        let kept = seen.sandboxes.iter().any(|sandbox| sandbox == chats);
        Step::new(
            "master",
            if kept {
                ran_once(ran, "master")
            } else {
                Status::Done
            },
            vec![Cmd::person(self.name, ["sandbox", "stop", chats])],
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
            // Their stopped sandboxes onto the image this install built; a
            // running one is named, never stopped.
            Step::new(
                "sandboxes",
                ran_once(ran, "sandboxes"),
                vec![Cmd::person(self.name, ["sandbox", "image", "refresh"])],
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
                    "{} is not ready; finish with `vendetta people add {}`",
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
                    .is_some_and(|status| crate::people::tailnet::target(status, &id).is_some());
                Step::new(
                    "serve",
                    done_if(!served),
                    vec![Cmd::Wait(Wait::Tailnet { id, served: false })],
                )
            },
        ];
        // Each sandbox: its volumes kept first when the state is, then the
        // container and volumes gone, by their own worker's checks.
        let mut sandbox_cmds = Vec::new();
        for sandbox in &seen.sandboxes {
            if let Some(archive) = &self.keep_state {
                for volume in volumes(name, sandbox) {
                    sandbox_cmds.push(Cmd::podman(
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
            sandbox_cmds.push(Cmd::person(
                name,
                ["sandbox", "remove", sandbox, "--purge", "--force"],
            ));
        }
        if let Some(archive) = &self.keep_state
            && !seen.sandboxes.is_empty()
        {
            sandbox_cmds.insert(
                0,
                Cmd::Note(format!("make {}", volumes_folder(archive).display())),
            );
        }
        steps.push(Step::new(
            "sandboxes",
            done_if(seen.sandboxes.is_empty()),
            sandbox_cmds,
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

/// The Master's folder in `name`'s Chats sandbox, as their worker sees it.
fn master_folder(name: &str) -> PathBuf {
    crate::people::sandboxes::master_folder(&crate::people::sandboxes::clone_of(
        &crate::people::person::state_directory(&root_of(name)),
        crate::people::sandboxes::CHATS_SANDBOX,
    ))
}

/// Whether `name`'s worker lists their Master's conversation, live or
/// exited. False while their worker cannot be asked.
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
        listing[field]
            .as_array()
            .is_some_and(|entries| entries.iter().any(|entry| entry["master"] == true))
    };
    client
        .call("list_agents", serde_json::json!({}))
        .is_ok_and(|listing| in_master(&listing, "agents"))
        || history
            && client
                .call("list_history", serde_json::json!({}))
                .is_ok_and(|listing| in_master(&listing, "entries"))
}

/// Where a kept folder's sandbox volumes are exported: beside it.
fn volumes_folder(archive: &Path) -> PathBuf {
    let mut name = archive.file_name().unwrap_or_default().to_owned();
    name.push(".volumes");
    archive.with_file_name(name)
}

/// A person's sandbox's volumes, as their worker names them.
fn volumes(name: &str, sandbox: &str) -> Vec<String> {
    let container = format!("vendetta.{name}.{sandbox}");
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
        Some(status) => match crate::people::tailnet::target(status, &id) {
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
        Internal::Image => "build people's sandbox image",
        Internal::Ready => "mark the person ready",
        Internal::Removing => "mark the person as being removed",
        Internal::Targets => "remove their Claude proxy targets",
        Internal::Folders => "remove or keep their folder, and their runtime folder",
        Internal::Forget => "drop the person from instances.json",
    }
}

/// The Podman people's sandboxes run in: the admin's.
fn podman(admin: &Admin) -> PathBuf {
    admin
        .sandboxes
        .runtime_path
        .clone()
        .unwrap_or_else(|| PathBuf::from("podman"))
}

/// Whether they have a Master: people get one (`[people] master`), and
/// theirs is on.
fn has_master(admin: &Admin, entry: &Instance) -> bool {
    admin.people.master && entry.master
}

/// Writes their folder: their config.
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
    Ok(())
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
    no_pair: bool,
    dry: bool,
) -> Result<()> {
    let registry = store.load()?;
    let entry = registry.get(name).cloned();
    if entry
        .as_ref()
        .is_some_and(|entry| entry.state == State::Removing)
    {
        bail!("{name} is being removed; finish with `vendetta people remove {name}`");
    }
    if entry.is_none() {
        ensure!(
            !root_of(name).exists(),
            "{} exists and is not a person Vendetta added",
            root_of(name).display()
        );
    }
    // The admin's own endpoint, as their worker knows it.
    let (owner_url, owner_port) = crate::people::tailnet::ask_app_address();
    let mut taken = system.listening_ports();
    let tailnet = crate::people::tailnet::read();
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
            // The host's own name: the owner's address may be a service's.
            let node = tailnet
                .as_ref()
                .and_then(|status| status["node"]["host"].as_str())
                .filter(|host| !host.is_empty());
            system::public_url(owner_url.as_deref(), tailnet_host.or(node), port)?
        }
    };
    let theirs = entry.as_ref().is_none_or(|entry| entry.master);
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
                    master: true,
                });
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
        eprintln!("Rerun `vendetta people add {name}` to finish; done steps are skipped.");
        return Err(error);
    }
    println!(
        "\n{name} is ready: {}\n\
         Their agents run in their sandbox projects only.\n\
         Their phone needs tailnet access to this host (invite them or share the machine).",
        system::web_url(&public_url)
    );
    if tailnet.is_none() {
        println!(
            "Nothing serves their endpoint (127.0.0.1:{port}) beyond this host: enable \
             the plugin that exposes (the `exposes` role), or serve it at {public_url} yourself."
        );
    }
    Ok(())
}

fn update(
    system: &System,
    store: &Store,
    admin: &Admin,
    only: Option<&str>,
    settings: Settings,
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
            if settings.changes() && !dry {
                store.update(name, |entry| {
                    settings.apply(entry);
                    true
                })?;
            }
            let mut chosen = instance.clone();
            settings.apply(&mut chosen);
            // What the registry said before this update.
            let had = instance.master;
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

/// Gets people's sandbox image in rootless Podman, as `image build` does,
/// recorded apart from the admin's own sandboxes' image.
fn build_image(admin: &Admin) -> Result<()> {
    let context = crate::people::sandboxes::cli::Sandboxes::for_people(admin.config.clone())?;
    crate::people::sandboxes::cli::obtain_for_people(&context)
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
                "{display}'s folder {} ({size}) is kept as {}, their sandboxes' volumes exported beside it",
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
    for sandbox in &seen.sandboxes {
        let line = format!(
            "Sandbox {sandbox}: container vendetta.{name}.{sandbox} and volumes {}",
            volumes(name, sandbox).join(", ")
        );
        both(line.clone(), line);
    }
    let target = format!("http://127.0.0.1:{}", entry.port);
    let plugin = seen
        .tailnet
        .as_ref()
        .and_then(|status| crate::people::tailnet::target(status, &format!("instance:{name}")));
    if let Some(served) = plugin {
        let mut line = format!("Exposed https:{} → {target}", entry.port);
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
    vendetta_instance::command("du")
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
        && !seen.sandboxes.is_empty()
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
        eprintln!("Rerun `vendetta people remove {name}` to finish; done steps are skipped.");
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
pub fn address_in_use(instance: &Instance) -> String {
    let state = crate::people::person::state_directory(&root_of(&instance.name));
    crate::people::tailnet::in_use(
        crate::people::tailnet::read_moved(&state).as_ref(),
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
    crate::people::tailnet::write_moved(
        &crate::people::person::state_directory(&root_of(name)),
        &crate::people::tailnet::Moved {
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

/// `people_rename` in the admin's worker: the registry's display name.
pub(crate) fn rename_here(name: &str, display_name: &str) -> Result<()> {
    rename(
        &Store::open(&vendetta_protocol::state_directory())?,
        name,
        display_name,
    )
}

fn rename(store: &Store, name: &str, display_name: &str) -> Result<()> {
    ensure!(
        vendetta_protocol::sharing::valid_display_name(display_name),
        "A display name is 1 to 40 characters with no quote, newline, or control character"
    );
    ensure!(
        store.load()?.get(name).is_some(),
        "sharing_unknown: {name} is not a person Vendetta added"
    );
    store.update(name, |entry| {
        entry.display_name = Some(display_name.to_owned());
        true
    })?;
    Ok(())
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
            master: true,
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
        assert!(shown.contains(&"vendetta person ana sandbox project add chats --new".to_owned()));
    }

    #[test]
    fn the_master_step_is_done_only_once_the_master_is_listed() {
        let master = |seen: &Seen| {
            let steps = plan().add(seen, &HashSet::new());
            let step = steps.into_iter().find(|s| s.name == "master").unwrap();
            let shown: Vec<String> = step.cmds.iter().map(ToString::to_string).collect();
            (step.status, shown)
        };
        // Their Chats made, its Master not: only the Master is made, then waited for.
        let (status, shown) = master(&Seen {
            chats: true,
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
                .any(|line| line.contains("agent create --project chats --cwd ")
                    && line.contains("/sandboxes/chats/chats/master "))
        );
        assert!(
            shown.last().unwrap().contains("to list their Master"),
            "{shown:?}"
        );
        let (status, _) = master(&Seen {
            chats: true,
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
    fn an_update_makes_their_master_or_stops_it_and_keeps_its_sandbox() {
        let seen = Seen {
            entry: Some(entry(State::Ready)),
            sandboxes: vec!["chats".into()],
            chats: true,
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
                .any(|line| line.contains("agent create --project chats --cwd ")
                    && line.contains("/sandboxes/chats/chats/master "))
        );
        // Off: stopped, never removed.
        let off = || Plan {
            master: false,
            ..plan()
        };
        let (status, shown) = master(off(), &seen);
        assert_eq!(status, Status::Todo);
        assert_eq!(shown, ["vendetta person ana sandbox stop chats"]);
        // Off with no Chats sandbox: nothing to stop.
        let none = Seen {
            sandboxes: Vec::new(),
            chats: false,
            ..seen
        };
        assert_eq!(master(off(), &none).0, Status::Done);
    }

    #[test]
    fn removing_takes_each_sandbox_then_the_workers_then_the_folder() {
        let seen = Seen {
            entry: Some(entry(State::Ready)),
            sandboxes: vec!["chats".into(), "pinebox".into()],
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
                "removing",
                "serve",
                "sandboxes",
                "worker",
                "targets",
                "folder",
                "forget"
            ]
        );
        let sandboxes: Vec<String> = steps[2].cmds.iter().map(ToString::to_string).collect();
        assert_eq!(
            sandboxes[1],
            "podman volume export --output /s/people/.removed/ana-20261111.volumes/vendetta.ana.chats-claude.tar vendetta.ana.chats-claude"
        );
        assert!(
            sandboxes
                .contains(&"vendetta person ana sandbox remove pinebox --purge --force".to_owned())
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
