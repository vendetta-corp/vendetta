//! `muxscope instance`: another person's full Muxscope under their own Linux
//! user on this machine, added, updated, and removed by the owner.
//!
//! Every command is a list of steps, each a check and its commands. The real
//! run observes, runs the first step not done, and observes again, so a rerun
//! after a failure finishes the job; `--dry-run` prints one observation's plan.

pub(crate) mod registry;
pub(crate) mod setup;
mod system;

use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use registry::{Instance, Registry, State, Store};
use setup::{INCOMING, STAMP, Stamp};
use std::collections::HashSet;
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use system::{
    Artifacts, BINARIES, Cmd, Group, Passwd, Range, SERVICES, Safety, Serve, System, Wait, as_user,
    user_systemctl,
};

const FIRST_PORT: u16 = 8744;
const SUBIDS: u64 = 65536;
const FORBIDDEN: &[&str] = &["wheel", "sudo", "docker", "kvm", "libvirt", "adm", "root"];

/// What a person takes from the admin, from now on: each of the admin's
/// capabilities through the admin (`proxy`, the default) or their own (`own`).
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub(crate) struct Shares {
    /// Whose Claude login: the admin's, through the Claude proxy, or their own
    /// account (then `instance login NAME` opens their Claude to /login).
    #[arg(long, value_enum)]
    claude_login: Option<registry::Claude>,
    /// Whose git login for the admin's git hosts.
    #[arg(long, value_enum)]
    git: Option<registry::Git>,
    /// Whose transcription and narration: the admin's, through the admin's worker.
    #[arg(long, value_enum)]
    voice: Option<registry::Voice>,
}

impl Shares {
    fn changes(&self) -> Vec<(registry::Capability, registry::Mode)> {
        [
            (registry::Capability::Claude, self.claude_login),
            (registry::Capability::Git, self.git),
            (registry::Capability::Voice, self.voice),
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
    /// Add a full, isolated Muxscope for another person under a new Linux user.
    Add {
        name: String,
        /// Their app port (default: the next free from 8744).
        #[arg(long)]
        port: Option<u16>,
        /// The tailnet host (default: your own public_url's).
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
    /// Give them their own Claude account: stop using the admin's through the
    /// Claude proxy, then open their Claude Code to /login. `--admin` goes back.
    Login {
        name: String,
        #[arg(long)]
        admin: bool,
    },
    /// Show a new pairing code for their app or browser.
    Pair { name: String },
    /// Each instance: port, worker, and Muxscope version.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Bring instances to your installed version and restart their workers.
    Update {
        name: Option<String>,
        /// Also copy your current Claude Code version.
        #[arg(long)]
        claude: bool,
        #[command(flatten)]
        shares: Shares,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove an instance: its user, home, serve port, and linger.
    Remove {
        name: String,
        /// Keep the home, as /home/NAME.removed-DATE owned by root.
        #[arg(long)]
        keep_home: bool,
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
    /// Change what people see an instance called.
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
    /// Run as the person: write their config, Mod, skills, and service.
    #[command(hide = true)]
    Setup {
        #[arg(long)]
        home: PathBuf,
        #[arg(long)]
        port: u16,
        #[arg(long)]
        public_url: String,
        /// The instance's own name, and the admin's uid and name, which its
        /// worker links to (docs/protocol.md, "Instance links").
        #[arg(long)]
        name: String,
        #[arg(long)]
        admin_uid: u32,
        #[arg(long)]
        admin_name: String,
        /// Whose Claude login: the admin's through the proxy, or its own.
        #[arg(long, value_enum, default_value = "proxy")]
        claude: registry::Claude,
        /// The admin's GitHub OAuth App client ID, for their own GitHub.
        #[arg(long)]
        github_client_id: Option<String>,
    },
    /// Run as the person: switch their Claude between the admin's login and their own.
    #[command(hide = true)]
    ClaudeLogin {
        #[arg(long)]
        home: PathBuf,
        #[arg(long, value_enum)]
        claude: registry::Claude,
    },
    /// Run as the person: set up what they take from the admin (Claude, git,
    /// voice), each through the admin or their own.
    #[command(hide = true)]
    Share {
        #[arg(long)]
        home: PathBuf,
        #[arg(long, value_enum)]
        claude: registry::Claude,
        #[arg(long, value_enum)]
        git: registry::Git,
        #[arg(long, value_enum)]
        voice: registry::Voice,
    },
    /// Run as the person: set their app endpoint's address.
    #[command(hide = true)]
    SetUrl {
        #[arg(long)]
        home: PathBuf,
        #[arg(long)]
        public_url: String,
    },
    /// Run as the person: move the copied files into place.
    #[command(hide = true)]
    Place {
        #[arg(long)]
        home: PathBuf,
        #[arg(long)]
        stamp: String,
    },
}

static GITHUB_CLIENT_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

fn github_client_id() -> Option<String> {
    GITHUB_CLIENT_ID.get().cloned().flatten()
}

pub(crate) fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Setup {
            home,
            port,
            public_url,
            name,
            admin_uid,
            admin_name,
            claude,
            github_client_id,
        } => {
            setup::setup(
                &home,
                port,
                &public_url,
                &setup::Admin {
                    name,
                    uid: admin_uid,
                    admin_name,
                    github_client_id,
                },
            )?;
            return setup::claude_login(&home, claude);
        }
        Command::Place { home, stamp } => return setup::place(&home, &stamp),
        Command::ClaudeLogin { home, claude } => return setup::claude_login(&home, claude),
        Command::Share {
            home,
            claude,
            git,
            voice,
        } => {
            return setup::share(&home, registry::Modes { claude, git, voice });
        }
        Command::SetUrl { home, public_url } => return setup::set_url(&home, &public_url),
        _ => {}
    }
    let system = System::from_environment()?;
    let directory = muxscope_protocol::state_directory();
    // The admin's GitHub OAuth App, which people's own GitHub uses.
    let _ = GITHUB_CLIENT_ID.set(
        crate::config::Config::load(config.clone())
            .ok()
            .and_then(|loaded| loaded.plugins.get("github").cloned())
            .and_then(|plugin| plugin.settings::<toml::Table>().ok())
            .and_then(|table| table.get("client_id")?.as_str().map(str::to_owned))
            .filter(|id| setup::valid_client_id(id)),
    );
    if let Command::List { json } = command {
        if let Ok(loaded) = crate::config::Config::load(config.clone()) {
            crate::capabilities::configure(&loaded);
        }
        return list(&system, &directory, json);
    }
    if matches!(
        command,
        Command::Shared { .. } | Command::Pick { .. } | Command::Reload { .. }
    ) {
        return shared_command(command);
    }
    let safety = system.safety()?;
    if let Command::Add { name, .. }
    | Command::Login { name, .. }
    | Command::Pair { name }
    | Command::Remove { name, .. }
    | Command::Rename { name, .. }
    | Command::Update {
        name: Some(name), ..
    } = &command
    {
        safety.check_name(name).map_err(anyhow::Error::msg)?;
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
                    muxscope_protocol::sharing::valid_display_name(display),
                    "A display name is 1 to 40 characters with no quote, newline, or control character"
                );
            }
            add(
                &system,
                &store,
                config,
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
        Command::Login { name, admin } => {
            let (_, user) = registered(&system, &store, &name)?;
            let claude = if admin {
                registry::Claude::Proxy
            } else {
                registry::Claude::Own
            };
            store.update(&name, |entry| {
                entry.claude = claude;
                true
            })?;
            let home = format!("/home/{}", user.name);
            system.run(&Cmd::Sudo {
                args: as_user(
                    &user.name,
                    Some(user.uid),
                    &[
                        format!("{home}/.local/bin/muxscope"),
                        "instance".into(),
                        "claude-login".into(),
                        "--home".into(),
                        home.clone(),
                        "--claude".into(),
                        if admin { "proxy" } else { "own" }.into(),
                    ],
                ),
                tolerate: false,
            })?;
            if admin {
                println!(
                    "{name} uses your Claude login through the Claude proxy again; restart their worker with muxscope instance update {name}"
                );
                return Ok(());
            }
            system.run(&Cmd::sudo([
                "machinectl".to_owned(),
                "shell".into(),
                format!("{}@", user.name),
                format!("/home/{}/.local/bin/claude", user.name),
            ]))
        }
        Command::Pair { name } => {
            let (_, user) = registered(&system, &store, &name)?;
            system.validate_sudo()?;
            system.run(&pair_command(&user.name, Some(user.uid)))
        }
        Command::Update {
            name,
            claude,
            shares,
            dry_run,
        } => update(&system, &store, name.as_deref(), claude, shares, dry_run),
        Command::Remove {
            name,
            keep_home,
            confirm,
            plan,
            expect,
            dry_run,
        } => remove(
            &system,
            &store,
            &name,
            keep_home,
            confirm,
            Removal { plan, expect },
            dry_run,
        ),
        Command::List { .. }
        | Command::Shared { .. }
        | Command::Pick { .. }
        | Command::Reload { .. }
        | Command::Setup { .. }
        | Command::Place { .. }
        | Command::ClaudeLogin { .. }
        | Command::Share { .. }
        | Command::SetUrl { .. } => unreachable!(),
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 31
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name != "root"
}

/// A registry instance whose Linux user still has the recorded uid.
fn registered(system: &System, store: &Store, name: &str) -> Result<(Instance, Passwd)> {
    let registry = store.load()?;
    let instance = registry
        .get(name)
        .with_context(|| format!("{name} is not an instance Muxscope added"))?
        .clone();
    let user = system
        .passwd()?
        .into_iter()
        .find(|user| user.name == name)
        .with_context(|| format!("The Linux user {name} does not exist"))?;
    ensure!(
        instance.uid == Some(user.uid),
        "{name} now has uid {}, not the instance's {:?}; refusing",
        user.uid,
        instance.uid
    );
    let safety = system.safety()?;
    safety.check_name(name).map_err(anyhow::Error::msg)?;
    safety.check_uid(user.uid).map_err(anyhow::Error::msg)?;
    Ok((instance, user))
}

#[derive(Debug, Clone, PartialEq)]
enum Status {
    Done,
    Todo,
    /// Depends on a step before it, or on a read the dry run does not make.
    Unknown,
    Blocked(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Internal {
    Record,
    RecordUid,
    Ready,
    Installed,
    SharesApplied,
    Removing,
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
    passwd: Vec<Passwd>,
    user: Option<Passwd>,
    groups: Vec<Group>,
    subuid: Vec<Range>,
    subgid: Vec<Range>,
    linger: bool,
    /// `None` when the dry run cannot read it.
    bus: Option<bool>,
    /// The home's owner and mode.
    home: Option<(u32, u32)>,
    /// `None` when the dry run cannot read it.
    stamp: Option<Stamp>,
    active: Option<bool>,
    endpoint: bool,
    serve: Serve,
    /// The Tailscale plugin's status, while it runs: it serves the ports,
    /// and `serve` is not read.
    tailnet: Option<serde_json::Value>,
    processes: usize,
    mounts: Vec<String>,
    temporary: Vec<String>,
    archive_exists: bool,
    /// The instance's Claude proxy folder's owner and mode.
    claude_dir: Option<(u32, u32)>,
}

/// The instance's Claude proxy folder, made by root: the owner's, in the
/// instance's group, setgid so the proxy's sockets take that group.
fn claude_dir(name: &str) -> String {
    format!("{}/{name}", crate::claude_proxy::INSTANCES_ROOT)
}

fn claude_socket_step(seen: &Seen, name: &str) -> Step {
    let Some(user) = &seen.user else {
        return Step::new("claude_socket", Status::Unknown, Vec::new());
    };
    let owner = muxscope_protocol::process::uid().to_string();
    Step::new(
        "claude_socket",
        done_if(seen.claude_dir.is_some_and(|(_, mode)| mode == 0o2750)),
        vec![
            Cmd::sudo([
                "install",
                "-d",
                "-o",
                "root",
                "-g",
                "root",
                "-m",
                "0755",
                crate::claude_proxy::INSTANCES_ROOT,
            ]),
            Cmd::sudo([
                "install".to_owned(),
                "-d".into(),
                "-o".into(),
                owner,
                "-g".into(),
                user.gid.to_string(),
                "-m".into(),
                "2750".into(),
                claude_dir(name),
            ]),
        ],
    )
}

fn observe(
    system: &System,
    store: &Store,
    name: &str,
    port: Option<u16>,
    dry: bool,
    archive: Option<&str>,
) -> Result<Seen> {
    let entry = store.load()?.get(name).cloned();
    let tailnet = crate::tailnet::read();
    let passwd = system.passwd()?;
    let user = passwd.iter().find(|user| user.name == name).cloned();
    let uid = user
        .as_ref()
        .map(|user| user.uid)
        .or(entry.as_ref().and_then(|e| e.uid));
    let home = format!("/home/{name}");
    let readable = !dry && user.is_some();
    let stamp = if readable {
        Some(
            system
                .sudo_read(&["cat".into(), format!("{home}/{STAMP}")])?
                .map(|raw| serde_json::from_str(&raw).unwrap_or_default())
                .unwrap_or_default(),
        )
    } else {
        user.is_none().then(Stamp::default)
    };
    // Read through sudo: the dry run leaves it unknown.
    let bus = match uid {
        Some(uid) if readable => Some(system.bus(uid)?),
        _ if user.is_some() => None,
        _ => Some(false),
    };
    let active = match bus {
        Some(true) => Some(
            system
                .sudo_read(&user_systemctl(name, &[&["is-active"], SERVICES].concat()))?
                .is_some_and(|out| out.lines().all(|line| line.trim() == "active")),
        ),
        Some(false) => Some(false),
        None => None,
    };
    Ok(Seen {
        groups: system.groups()?,
        subuid: system.subids("/etc/subuid")?,
        subgid: system.subids("/etc/subgid")?,
        linger: system.linger(name),
        bus,
        home: system.stat(&home),
        stamp,
        active,
        endpoint: port.is_some_and(system::endpoint_up),
        serve: match tailnet {
            Some(_) => Serve::default(),
            None => system.serve_status()?,
        },
        tailnet,
        processes: uid.map_or(0, |uid| system.processes(uid, None).len()),
        mounts: system.mounts_under(&home),
        temporary: uid.map_or(Vec::new(), |uid| system.temporary_files(uid)),
        archive_exists: archive.is_some_and(|path| system.exists(path)),
        claude_dir: system.stat(&claude_dir(name)),
        entry,
        user,
        passwd,
    })
}

/// What `add`, `update`, and `remove` need besides the observation.
struct Plan<'a> {
    name: &'a str,
    port: u16,
    public_url: &'a str,
    artifacts: Option<&'a Artifacts>,
    source: PathBuf,
    no_pair: bool,
    claude: bool,
    keep_home: Option<String>,
    safety: &'a Safety,
}

impl Plan<'_> {
    fn home(&self) -> String {
        format!("/home/{}", self.name)
    }

    fn user(&self, seen: &Seen, argv: &[String]) -> Cmd {
        Cmd::Sudo {
            args: as_user(self.name, seen.user.as_ref().map(|u| u.uid), argv),
            tolerate: false,
        }
    }

    fn copy(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        let artifacts = self.artifacts.expect("artifacts");
        let current = |stamp: &Stamp| {
            artifacts
                .hashes
                .iter()
                .all(|(key, hash)| stamp.installed.get(key) == Some(hash))
                && stamp.installed.contains_key("claude")
        };
        let status = match &seen.stamp {
            _ if seen.user.is_none() => Status::Unknown,
            _ if self.claude && !ran.contains("copy") => Status::Todo,
            None => Status::Unknown,
            Some(stamp) if current(stamp) => Status::Done,
            Some(_) => Status::Todo,
        };
        let home = self.home();
        let incoming = format!("{home}/{INCOMING}");
        let mut files: Vec<String> = BINARIES.iter().map(|b| format!("bin/{b}")).collect();
        files.push("share/muxscope/web".into());
        let with_claude = self.claude
            || !seen
                .stamp
                .as_ref()
                .is_some_and(|s| s.installed.contains_key("claude"));
        if with_claude {
            files.push(format!("share/claude/versions/{}", artifacts.claude));
        }
        let mut tar = vec![
            "-c".to_owned(),
            "-C".into(),
            self.source.display().to_string(),
            "-f".into(),
            "-".into(),
        ];
        tar.extend(files);
        let stamp = serde_json::to_string(&artifacts.hashes).unwrap();
        let cmds = vec![
            self.user(seen, &["rm".into(), "-rf".into(), incoming.clone()]),
            self.user(seen, &["mkdir".into(), "-p".into(), incoming.clone()]),
            Cmd::Pipe {
                tar,
                sudo: as_user(
                    self.name,
                    seen.user.as_ref().map(|u| u.uid),
                    &[
                        "tar".into(),
                        "-x".into(),
                        "-C".into(),
                        incoming.clone(),
                        "-f".into(),
                        "-".into(),
                    ],
                ),
            },
            self.user(
                seen,
                &[
                    format!("{incoming}/bin/muxscope"),
                    "instance".into(),
                    "place".into(),
                    "--home".into(),
                    home,
                    "--stamp".into(),
                    stamp,
                ],
            ),
        ];
        Step::new("copy", status, cmds)
    }

    fn setup(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        let home = self.home();
        Step::new(
            "setup",
            ran_once(ran, "setup"),
            vec![
                self.user(
                    seen,
                    &[
                        format!("{home}/.local/bin/muxscope"),
                        "instance".into(),
                        "setup".into(),
                        "--home".into(),
                        home,
                        "--port".into(),
                        self.port.to_string(),
                        "--public-url".into(),
                        self.public_url.into(),
                        "--name".into(),
                        self.name.into(),
                        "--admin-uid".into(),
                        crate::peers::identity::current_uid().to_string(),
                        "--admin-name".into(),
                        crate::peers::identity::own_name(),
                        "--claude".into(),
                        match seen.entry.as_ref().map(|entry| entry.claude) {
                            Some(registry::Claude::Own) => "own",
                            _ => "proxy",
                        }
                        .into(),
                    ]
                    .into_iter()
                    .chain(
                        github_client_id()
                            .map(|id| ["--github-client-id".to_owned(), id])
                            .into_iter()
                            .flatten(),
                    )
                    .collect::<Vec<String>>(),
                ),
            ],
        )
    }

    /// What they take from the admin, set up on their side as the registry
    /// says (their Claude's variables, their git's include, their voice
    /// marker); done once those choices are the ones last set up.
    fn shares(&self, seen: &Seen) -> Step {
        let home = self.home();
        let modes = seen.entry.as_ref().map(Instance::modes).unwrap_or_default();
        let status = match &seen.entry {
            _ if seen.user.is_none() => Status::Unknown,
            None => Status::Unknown,
            Some(entry) => done_if(entry.applied == Some(entry.modes())),
        };
        Step::new(
            "share",
            status,
            vec![self.user(
                seen,
                &[
                    format!("{home}/.local/bin/muxscope"),
                    "instance".into(),
                    "share".into(),
                    "--home".into(),
                    home,
                    "--claude".into(),
                    modes.claude.name().into(),
                    "--git".into(),
                    modes.git.name().into(),
                    "--voice".into(),
                    modes.voice.name().into(),
                ],
            )],
        )
        .internal(Internal::SharesApplied)
    }

    /// Every step but the user's creation stops on a uid no step may name.
    fn add(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let mut steps = self.add_steps(seen, ran);
        if let Some(user) = &seen.user
            && let Err(reason) = self.safety.check_uid(user.uid)
        {
            block(&mut steps, &reason);
        }
        steps
    }

    fn update(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let mut steps = self.update_steps(seen, ran);
        let reason = match &seen.user {
            None => Some(format!("The Linux user {} does not exist", self.name)),
            Some(user) => self.safety.check_uid(user.uid).err(),
        };
        if let Some(reason) = reason {
            block(&mut steps, &reason);
        }
        steps
    }

    /// With the user gone, its recorded uid is acted on only while no one
    /// else has it: a reused uid's processes and files are another person's.
    fn remove(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let mut steps = self.remove_steps(seen, ran);
        let uid = seen
            .user
            .as_ref()
            .map(|user| user.uid)
            .or(seen.entry.as_ref().and_then(|e| e.uid));
        let reused = || {
            seen.user.is_none().then(|| {
                let uid = uid?;
                let other = seen.passwd.iter().find(|user| user.uid == uid)?;
                Some(format!(
                    "{}'s uid {uid} now belongs to {}; refusing to act on it",
                    self.name, other.name
                ))
            })?
        };
        let reason = uid
            .and_then(|uid| self.safety.check_uid(uid).err())
            .or_else(reused);
        if let Some(reason) = reason {
            block(&mut steps, &reason);
        }
        steps
    }

    fn add_steps(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let name = self.name;
        let home = self.home();
        let user = seen.user.as_ref();
        let uid = user.map(|user| user.uid);
        let mut steps = vec![
            Step::new("record", done_if(seen.entry.is_some()), Vec::new())
                .internal(Internal::Record),
            Step::new(
                "user",
                done_if(user.is_some()),
                vec![Cmd::sudo([
                    "useradd",
                    "--create-home",
                    "--user-group",
                    "--shell",
                    "/bin/bash",
                    name,
                ])],
            )
            .internal(Internal::RecordUid),
            Step::new("groups", groups_status(seen, name), Vec::new()),
        ];
        let home_status = match (user, seen.home) {
            (None, _) => Status::Unknown,
            (Some(user), _) if user.home != home => {
                Status::Blocked(format!("{name}'s home is {}, not {home}", user.home))
            }
            (Some(_), None) => Status::Blocked(format!("{home} does not exist")),
            (Some(user), Some((owner, _))) if owner != user.uid => {
                Status::Blocked(format!("{home} is not owned by {name}"))
            }
            (Some(_), Some((_, mode))) => done_if(mode & 0o777 == 0o700),
        };
        steps.push(Step::new(
            "home",
            home_status,
            vec![Cmd::sudo(["chmod", "0700", &home])],
        ));
        steps.push(subids_step(seen, name));
        steps.push(Step::new(
            "linger",
            if user.is_none() {
                Status::Unknown
            } else {
                match seen.bus {
                    None => Status::Unknown,
                    Some(bus) => done_if(seen.linger && bus),
                }
            },
            vec![
                Cmd::sudo(["loginctl", "enable-linger", name]),
                Cmd::Wait(Wait::Bus { uid }),
            ],
        ));
        steps.push(claude_socket_step(seen, name));
        steps.push(self.copy(seen, ran));
        // Set up once: a rerun after a later step failed leaves it be, unless
        // this run copied new files.
        let mut setup = self.setup(seen, ran);
        if !ran.contains("copy")
            && seen
                .stamp
                .as_ref()
                .is_some_and(|stamp| !stamp.sections.is_empty())
        {
            setup.status = Status::Done;
        }
        steps.push(setup);
        steps.push(self.shares(seen));
        let worker = match seen.active {
            None => Status::Unknown,
            Some(active) => done_if(active && seen.endpoint),
        };
        steps.push(Step::new(
            "worker",
            worker,
            vec![
                Cmd::sudo(user_systemctl(name, &["daemon-reload"])),
                Cmd::sudo(user_systemctl(
                    name,
                    &[&["enable", "--now"], SERVICES].concat(),
                )),
                Cmd::Wait(Wait::Endpoint(self.port)),
            ],
        ));
        steps.push(serve_step(seen, name, self.port));
        steps.push(
            Step::new(
                "ready",
                done_if(seen.entry.as_ref().is_some_and(|e| {
                    e.state == State::Ready
                        && self.artifacts.is_some_and(|a| {
                            a.hashes.iter().all(|(k, v)| e.installed.get(k) == Some(v))
                        })
                })),
                Vec::new(),
            )
            .internal(Internal::Ready),
        );
        steps.push(Step::new(
            "pair",
            if self.no_pair {
                Status::Done
            } else {
                ran_once(ran, "pair")
            },
            vec![pair_command(name, uid)],
        ));
        steps
    }

    fn update_steps(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        vec![
            claude_socket_step(seen, self.name),
            self.copy(seen, ran),
            self.setup(seen, ran),
            self.shares(seen),
            Step::new(
                "restart",
                ran_once(ran, "restart"),
                vec![
                    Cmd::sudo(user_systemctl(self.name, &["daemon-reload"])),
                    Cmd::sudo(user_systemctl(
                        self.name,
                        &[&["restart"], SERVICES].concat(),
                    )),
                    Cmd::Wait(Wait::Endpoint(self.port)),
                ],
            ),
            self.machines(seen, ran),
            Step::new("installed", ran_once(ran, "installed"), Vec::new())
                .internal(Internal::Installed),
        ]
    }

    /// Their machine image built again by the new install, and their stopped
    /// machines moved onto it; a running one is named, never stopped. Their
    /// worker runs first: a machine's Claude asks it for its socket.
    fn machines(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        let home = self.home();
        Step::new(
            "machines",
            ran_once(ran, "machines"),
            vec![self.user(
                seen,
                &[
                    format!("{home}/.local/bin/muxscope"),
                    "machine".into(),
                    "image".into(),
                    "refresh".into(),
                ],
            )],
        )
    }

    fn remove_steps(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let name = self.name;
        let home = self.home();
        let uid = seen
            .user
            .as_ref()
            .map(|user| user.uid)
            .or(seen.entry.as_ref().and_then(|e| e.uid));
        let target = format!("http://127.0.0.1:{}", self.port);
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
            match &seen.tailnet {
                Some(status) => {
                    let id = format!("instance:{name}");
                    Step::new(
                        "serve",
                        done_if(crate::tailnet::target(status, &id).is_none()),
                        vec![Cmd::Wait(Wait::Tailnet { id, served: false })],
                    )
                }
                None => Step::new(
                    "serve",
                    done_if(seen.serve.proxies.get(&self.port) != Some(&target)),
                    vec![Cmd::Tailscale(vec![
                        "serve".into(),
                        format!("--https={}", self.port),
                        "off".into(),
                    ])],
                ),
            },
            Step::new(
                "linger",
                done_if(!seen.linger),
                vec![Cmd::sudo(["loginctl", "disable-linger", name])],
            ),
        ];
        if let Some(uid) = uid {
            steps.push(Step::new(
                "processes",
                done_if(seen.processes == 0),
                vec![
                    Cmd::sudo([
                        "systemctl".to_owned(),
                        "stop".into(),
                        format!("user@{uid}.service"),
                    ])
                    .tolerant(),
                    Cmd::sudo(["loginctl", "terminate-user", name]).tolerant(),
                    Cmd::Wait(Wait::Exit { uid }),
                ],
            ));
        }
        steps.push(Step::new(
            "mounts",
            if seen.mounts.is_empty() {
                Status::Done
            } else {
                Status::Blocked(format!("still mounted: {}", seen.mounts.join(", ")))
            },
            Vec::new(),
        ));
        steps.push(Step::new(
            "claude_socket",
            done_if(seen.claude_dir.is_none()),
            vec![Cmd::sudo([
                "rm",
                "-rf",
                "--one-file-system",
                &claude_dir(name),
            ])],
        ));
        steps.push(Step::new(
            "files",
            done_if(seen.temporary.is_empty()),
            seen.temporary
                .iter()
                .map(|path| Cmd::sudo(["rm", "-rf", "--one-file-system", path]))
                .collect(),
        ));
        let own = |ranges: &[Range]| -> Vec<String> {
            ranges
                .iter()
                .filter(|range| range.owner == name)
                .map(Range::span)
                .collect()
        };
        let (subuid, subgid) = (own(&seen.subuid), own(&seen.subgid));
        let mut usermod = vec!["usermod".to_owned()];
        for span in &subuid {
            usermod.extend(["--del-subuids".to_owned(), span.clone()]);
        }
        for span in &subgid {
            usermod.extend(["--del-subgids".to_owned(), span.clone()]);
        }
        usermod.push(name.into());
        steps.push(Step::new(
            "subids",
            match () {
                _ if subuid.is_empty() && subgid.is_empty() => Status::Done,
                _ if seen.user.is_none() => Status::Blocked(format!(
                    "/etc/subuid or /etc/subgid still lists {name}; remove those lines by hand"
                )),
                _ => Status::Todo,
            },
            vec![Cmd::sudo(usermod)],
        ));
        let exists = seen.home.is_some();
        if let Some(archive) = &self.keep_home {
            steps.push(Step::new(
                "archive",
                match () {
                    _ if !exists => Status::Done,
                    _ if seen.archive_exists => {
                        Status::Blocked(format!("{archive} already exists"))
                    }
                    _ => Status::Todo,
                },
                vec![
                    Cmd::sudo(["mv", "--no-target-directory", &home, archive]),
                    Cmd::sudo(["chown", "-R", "root:root", archive]),
                    Cmd::sudo(["chmod", "0700", archive]),
                ],
            ));
            steps.push(Step::new(
                "user",
                done_if(seen.user.is_none()),
                vec![Cmd::sudo(["userdel", name])],
            ));
        } else {
            steps.push(Step::new(
                "user",
                done_if(seen.user.is_none()),
                vec![Cmd::sudo(["userdel", "--remove", name])],
            ));
            steps.push(Step::new(
                "home",
                done_if(!exists),
                vec![Cmd::sudo(["rm", "-rf", "--one-file-system", &home])],
            ));
        }
        steps.push(
            Step::new("forget", ran_once(ran, "forget"), Vec::new()).internal(Internal::Forget),
        );
        steps
    }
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

fn pair_command(name: &str, uid: Option<u32>) -> Cmd {
    Cmd::Sudo {
        args: as_user(
            name,
            uid,
            &[
                format!("/home/{name}/.local/bin/muxscope-messaging"),
                "app".into(),
                "pair".into(),
            ],
        ),
        tolerate: false,
    }
}

fn groups_status(seen: &Seen, name: &str) -> Status {
    let Some(user) = &seen.user else {
        return Status::Unknown;
    };
    let primary = seen.groups.iter().find(|group| group.gid == user.gid);
    let mut extra: Vec<&str> = seen
        .groups
        .iter()
        .filter(|group| group.members.iter().any(|member| member == name))
        .filter(|group| group.gid != user.gid)
        .map(|group| group.name.as_str())
        .collect();
    if primary.is_none_or(|group| group.name != name) {
        extra.push(primary.map_or("(missing primary group)", |group| group.name.as_str()));
    }
    if extra.is_empty() {
        return Status::Done;
    }
    let forbidden = extra.iter().any(|group| FORBIDDEN.contains(group));
    Status::Blocked(format!(
        "{name} is in {}{}; an instance's user is in its own group only. Remove {name} from them \
         (sudo gpasswd -d {name} GROUP) and rerun",
        extra.join(", "),
        if forbidden { " (root-equivalent)" } else { "" }
    ))
}

fn subids_step(seen: &Seen, name: &str) -> Step {
    if seen.user.is_none() {
        return Step::new("subids", Status::Unknown, Vec::new());
    }
    let check = |ranges: &[Range], what: &str| -> Result<bool, String> {
        let own: Vec<&Range> = ranges.iter().filter(|r| r.owner == name).collect();
        match own.as_slice() {
            [] => Ok(false),
            [range] if range.count < SUBIDS => Err(format!(
                "{name}'s {what} range has {} ids, fewer than {SUBIDS}",
                range.count
            )),
            [range] => match ranges.iter().find(|r| r.owner != name && r.overlaps(range)) {
                Some(other) => Err(format!(
                    "{name}'s {what} range overlaps {}'s; fix /etc/{what} by hand",
                    other.owner
                )),
                None => Ok(true),
            },
            _ => Err(format!(
                "{name} has several {what} ranges; fix /etc/{what} by hand"
            )),
        }
    };
    let (uids, gids) = match (check(&seen.subuid, "subuid"), check(&seen.subgid, "subgid")) {
        (Err(error), _) | (_, Err(error)) => {
            return Step::new("subids", Status::Blocked(error), Vec::new());
        }
        (Ok(uids), Ok(gids)) => (uids, gids),
    };
    let start = seen
        .subuid
        .iter()
        .chain(&seen.subgid)
        .map(Range::end)
        .max()
        .unwrap_or(0)
        .max(100_000);
    let span = Range {
        owner: name.into(),
        start,
        count: SUBIDS,
    }
    .span();
    let mut usermod = vec!["usermod".to_owned()];
    if !uids {
        usermod.extend(["--add-subuids".to_owned(), span.clone()]);
    }
    if !gids {
        usermod.extend(["--add-subgids".to_owned(), span]);
    }
    usermod.push(name.into());
    Step::new("subids", done_if(uids && gids), vec![Cmd::sudo(usermod)])
}

fn serve_step(seen: &Seen, name: &str, port: u16) -> Step {
    if let Some(status) = &seen.tailnet {
        // The Tailscale plugin serves it, at its port and its own name.
        let id = format!("instance:{name}");
        let status = match crate::tailnet::target(status, &id) {
            Some(target) if target["port_state"] == "served" => Status::Done,
            Some(target) if target["port_state"] == "taken" => Status::Blocked(format!(
                "https:{port} is already served elsewhere: {}",
                target["port_error"]
                    .as_str()
                    .unwrap_or("not this instance's")
            )),
            _ => Status::Todo,
        };
        return Step::new(
            "serve",
            status,
            vec![Cmd::Wait(Wait::Tailnet { id, served: true })],
        );
    }
    let serve = &seen.serve;
    let target = format!("http://127.0.0.1:{port}");
    let status = match serve.proxies.get(&port) {
        Some(proxy) if *proxy == target => Status::Done,
        Some(proxy) => Status::Blocked(format!("https:{port} is already served to {proxy}")),
        None if serve.ports.contains(&port) => {
            Status::Blocked(format!("tailscale already serves port {port}"))
        }
        None => Status::Todo,
    };
    Step::new(
        "serve",
        status,
        vec![Cmd::Tailscale(vec![
            "serve".into(),
            "--bg".into(),
            format!("--https={port}"),
            target,
        ])],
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

/// The owner's own `[plugins.messaging.app]`: its public_url and listen port.
fn owner_app(config: Option<PathBuf>) -> Result<(Option<String>, Option<u16>)> {
    let Some(path) = crate::config::path(config)? else {
        return Ok((None, None));
    };
    let raw = std::fs::read_to_string(&path)?;
    let table: toml::Table = toml::from_str(&raw).context("Your config.toml must parse")?;
    let app = table
        .get("plugins")
        .and_then(|v| v.get("messaging"))
        .and_then(|v| v.get("app"));
    let field = |key: &str| app.and_then(|v| v.get(key)).and_then(toml::Value::as_str);
    let port = field("listen")
        .and_then(|listen| listen.rsplit(':').next())
        .and_then(|port| port.parse().ok());
    Ok((field("public_url").map(str::to_owned), port))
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
            Status::Unknown => "would check, then run if needed".to_owned(),
            Status::Blocked(reason) => format!("blocked: {reason}"),
        };
        println!("  {:<10} {state}", step.name);
        if matches!(step.status, Status::Todo | Status::Unknown) {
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
        Internal::Record => "record the instance in instances.json",
        Internal::RecordUid => "record the new uid",
        Internal::Ready => "mark the instance ready",
        Internal::Installed => "record the installed version",
        Internal::SharesApplied => "record what they take from the admin, as set up",
        Internal::Removing => "mark the instance as being removed",
        Internal::Forget => "drop the instance from instances.json",
    }
}

#[allow(clippy::too_many_arguments)]
fn add(
    system: &System,
    store: &Store,
    config: Option<PathBuf>,
    name: &str,
    port: Option<u16>,
    tailnet_host: Option<&str>,
    display_name: Option<String>,
    shares: Shares,
    no_pair: bool,
    dry: bool,
) -> Result<()> {
    ensure!(
        valid_name(name),
        "An instance name is a lowercase Linux user name: a letter, then letters, digits, - or _"
    );
    let safety = system.safety()?;
    safety.check_name(name).map_err(anyhow::Error::msg)?;
    let registry = store.load()?;
    let entry = registry.get(name).cloned();
    let existing = system.passwd()?.into_iter().find(|user| user.name == name);
    if let Some(user) = &existing {
        match &entry {
            None => bail!("The Linux user {name} exists and is not an instance Muxscope added"),
            Some(entry) if entry.uid.is_some_and(|uid| uid != user.uid) => {
                bail!(
                    "{name} now has uid {}, not the instance's; refusing",
                    user.uid
                )
            }
            Some(entry) if entry.state == State::Removing => {
                bail!("{name} is being removed; finish with `muxscope instance remove {name}`")
            }
            _ => {}
        }
    }
    let artifacts = Artifacts::find(&system.source)?;
    let (owner_url, owner_port) = owner_app(config)?;
    let mut taken = system.listening_ports();
    match crate::tailnet::read() {
        Some(status) => taken.extend(
            status["node"]["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|port| u16::try_from(port.as_u64()?).ok()),
        ),
        None => taken.extend(&system.serve_status()?.ports),
    }
    taken.extend(registry.instances.iter().map(|i| i.port));
    taken.extend(owner_port);
    let port = choose_port(port, entry.as_ref().map(|e| e.port), &taken)?;
    let public_url = match &entry {
        Some(entry) => entry.public_url.clone(),
        None => system::public_url(owner_url.as_deref(), tailnet_host, port)?,
    };
    let plan = Plan {
        name,
        port,
        public_url: &public_url,
        artifacts: Some(&artifacts),
        source: system.source.clone(),
        no_pair,
        claude: false,
        keep_home: None,
        safety: &safety,
    };
    if dry {
        let seen = observe(system, store, name, Some(port), true, None)?;
        print_plan(name, &plan.add(&seen, &HashSet::new()));
        return Ok(());
    }
    system.validate_sudo()?;
    if entry.is_some() && !shares.changes().is_empty() {
        store.update(name, |entry| {
            shares.apply(entry);
            true
        })?;
    }
    let result = drive(
        system,
        store,
        name,
        || observe(system, store, name, Some(port), false, None),
        |seen, ran| plan.add(seen, ran),
        |action, seen| match action {
            Internal::Record => {
                let mut registry = store.load()?;
                registry.instances.push(Instance {
                    name: name.into(),
                    uid: None,
                    port,
                    public_url: public_url.clone(),
                    state: State::Adding,
                    failed_step: None,
                    created: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    installed: Default::default(),
                    display_name: display_name.clone(),
                    claude: Default::default(),
                    git: Default::default(),
                    voice: Default::default(),
                    applied: None,
                });
                shares.apply(registry.instances.last_mut().expect("just pushed"));
                store.save(&registry)
            }
            Internal::SharesApplied => store.update(name, |entry| {
                entry.applied = Some(entry.modes());
                true
            }),
            Internal::RecordUid => {
                let uid = system
                    .passwd()?
                    .into_iter()
                    .find(|user| user.name == name)
                    .map(|user| user.uid);
                store.update(name, |entry| {
                    entry.uid = uid;
                    true
                })
            }
            Internal::Ready => store.update(name, |entry| {
                entry.state = State::Ready;
                entry.failed_step = None;
                entry.uid = seen.user.as_ref().map(|user| user.uid).or(entry.uid);
                entry.installed = artifacts.hashes.clone();
                true
            }),
            _ => Ok(()),
        },
    );
    if let Err(error) = result {
        eprintln!("Rerun `muxscope instance add {name}` to finish; done steps are skipped.");
        return Err(error);
    }
    println!(
        "\n{name} is ready: {}\n\
         Their Claude login: muxscope instance login {name}\n\
         Their phone needs tailnet access to this machine (invite them or share the machine).\n\
         Note: local users can read /proc/*/cmdline unless /proc is mounted hidepid=2.",
        system::web_url(&public_url)
    );
    Ok(())
}

fn update(
    system: &System,
    store: &Store,
    only: Option<&str>,
    claude: bool,
    shares: Shares,
    dry: bool,
) -> Result<()> {
    let artifacts = Artifacts::find(&system.source)?;
    let safety = system.safety()?;
    let registry: Registry = store.load()?;
    let chosen: Vec<Instance> = match only {
        Some(name) => vec![
            registry
                .get(name)
                .with_context(|| format!("{name} is not an instance Muxscope added"))?
                .clone(),
        ],
        None => registry
            .instances
            .iter()
            .filter(|i| i.state == State::Ready)
            .cloned()
            .collect(),
    };
    if !dry && !chosen.is_empty() {
        system.validate_sudo()?;
    }
    let mut failed = Vec::new();
    for instance in chosen {
        let name = instance.name.as_str();
        let run = || -> Result<()> {
            ensure!(
                instance.state == State::Ready,
                "{name} is not ready; finish it with `muxscope instance add {name}`"
            );
            registered(system, store, name)?;
            if !shares.changes().is_empty() && !dry {
                store.update(name, |entry| {
                    shares.apply(entry);
                    true
                })?;
            }
            let plan = Plan {
                name,
                port: instance.port,
                public_url: &instance.public_url,
                artifacts: Some(&artifacts),
                source: system.source.clone(),
                no_pair: true,
                claude,
                keep_home: None,
                safety: &safety,
            };
            let seen = observe(system, store, name, Some(instance.port), dry, None)?;
            if dry {
                print_plan(name, &plan.update(&seen, &HashSet::new()));
                return Ok(());
            }
            let current = plan.copy(&seen, &HashSet::new()).status == Status::Done
                && plan.shares(&seen).status == Status::Done;
            if current && seen.active == Some(true) && seen.endpoint {
                println!("{name} is current ({})", artifacts.build());
                return Ok(());
            }
            drive(
                system,
                store,
                name,
                || observe(system, store, name, Some(instance.port), false, None),
                |seen, ran| plan.update(seen, ran),
                |action, _| match action {
                    Internal::Installed => store.update(name, |entry| {
                        entry.installed = artifacts.hashes.clone();
                        entry.failed_step = None;
                        true
                    }),
                    Internal::SharesApplied => store.update(name, |entry| {
                        entry.applied = Some(entry.modes());
                        true
                    }),
                    _ => Ok(()),
                },
            )?;
            println!(
                "{name} updated to {} ({})",
                artifacts.version,
                artifacts.build()
            );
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

/// `remove --plan` and `--expect`: the plan names what goes, and removal
/// goes ahead only while it names the same.
struct Removal {
    plan: bool,
    expect: Option<String>,
}

/// What removing an instance takes, as lines, and a digest of them without
/// the home's size, which changes while nothing else does.
fn removal_lines(
    name: &str,
    entry: &Instance,
    uid: Option<u32>,
    seen: &Seen,
    archive: Option<&str>,
    size: &str,
) -> (Vec<String>, String) {
    let home = format!("/home/{name}");
    let display = entry.display_name.as_deref().unwrap_or(name);
    let own = |ranges: &[Range]| {
        ranges
            .iter()
            .filter(|r| r.owner == name)
            .map(Range::span)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = Vec::new();
    let mut stable = Vec::new();
    let mut both = |line: String, kept: String| {
        lines.push(line);
        stable.push(kept);
    };
    match archive {
        Some(archive) => both(
            format!("{display}'s home {home} ({size}) is kept as {archive}, owned by root"),
            format!("home kept {archive}"),
        ),
        None => both(
            format!(
                "{display}'s home goes: their conversations, chats, paired devices, Claude login, \
                 and their container projects with their clones ({home}, {size})"
            ),
            format!("home {home}"),
        ),
    }
    let user = match uid {
        Some(uid) => {
            format!("The Linux user {name} (uid {uid}), its processes, linger, and user services")
        }
        None => format!("The Linux user {name} (not created)"),
    };
    both(user.clone(), user);
    let subids = format!(
        "subuid {}, subgid {}",
        none_if_empty(own(&seen.subuid)),
        none_if_empty(own(&seen.subgid))
    );
    both(subids.clone(), subids);
    let target = format!("http://127.0.0.1:{}", entry.port);
    let plugin = seen
        .tailnet
        .as_ref()
        .and_then(|status| crate::tailnet::target(status, &format!("instance:{name}")));
    if let Some(served) = plugin {
        let mut line = format!("tailscale serve https:{} → {target}", entry.port);
        if let Some(service) = served["service"].as_str() {
            line.push_str(&format!(", and {service}"));
        }
        both(line.clone(), line);
    } else if seen.serve.proxies.get(&entry.port) == Some(&target) {
        let line = format!("tailscale serve https:{} → {target}", entry.port);
        both(line.clone(), line);
    }
    for path in &seen.temporary {
        both(path.clone(), path.clone());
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

fn remove(
    system: &System,
    store: &Store,
    name: &str,
    keep_home: bool,
    confirm: Option<String>,
    removal: Removal,
    dry: bool,
) -> Result<()> {
    let entry = store
        .load()?
        .get(name)
        .with_context(|| format!("{name} is not an instance Muxscope added"))?
        .clone();
    let user = system.passwd()?.into_iter().find(|user| user.name == name);
    if let (Some(user), Some(uid)) = (&user, entry.uid) {
        ensure!(
            user.uid == uid,
            "{name} now has uid {}, not the instance's {uid}; refusing",
            user.uid
        );
    }
    let safety = system.safety()?;
    safety.check_name(name).map_err(anyhow::Error::msg)?;
    let archive = keep_home.then(|| {
        format!(
            "/home/{name}.removed-{}",
            chrono::Local::now().format("%Y%m%d")
        )
    });
    let plan = Plan {
        name,
        port: entry.port,
        public_url: &entry.public_url,
        artifacts: None,
        source: system.source.clone(),
        no_pair: true,
        claude: false,
        keep_home: archive.clone(),
        safety: &safety,
    };
    let seen = observe(system, store, name, None, true, archive.as_deref())?;
    if dry {
        print_plan(name, &plan.remove(&seen, &HashSet::new()));
        return Ok(());
    }
    if confirm.is_none() && !removal.plan {
        ensure!(
            std::io::stdin().is_terminal(),
            "Removing an instance needs a terminal to confirm, or --confirm {name}"
        );
    }
    system.validate_sudo()?;
    let uid = user.as_ref().map(|u| u.uid).or(entry.uid);
    let home = format!("/home/{name}");
    let size = if seen.home.is_some() {
        system
            .sudo_read(&["du".into(), "-sh".into(), home.clone()])?
            .and_then(|out| out.split_whitespace().next().map(str::to_owned))
            .unwrap_or_else(|| "size unknown".into())
    } else {
        "already gone".into()
    };
    let (lines, digest) = removal_lines(name, &entry, uid, &seen, archive.as_deref(), &size);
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
    println!("Removing instance {name}:");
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
    let result = drive(
        system,
        store,
        name,
        || observe(system, store, name, None, false, archive.as_deref()),
        |seen, ran| plan.remove(seen, ran),
        |action, _| match action {
            Internal::Removing => store.update(name, |entry| {
                entry.state = State::Removing;
                true
            }),
            Internal::Forget => store.update(name, |_| false),
            _ => Ok(()),
        },
    );
    if let Err(error) = result {
        eprintln!("Rerun `muxscope instance remove {name}` to finish; done steps are skipped.");
        return Err(error);
    }
    match archive {
        Some(archive) => println!("Removed {name}; the home is kept at {archive}."),
        None => println!("Removed {name}."),
    }
    Ok(())
}

/// The Tailscale plugin's report moved `name`'s address (its name answers,
/// or stopped answering): their config's `public_url`, which their `app pair`
/// reads, then the registry. `switch` gives the new address for the current.
pub(crate) fn follow_address(
    name: &str,
    switch: impl FnOnce(&str) -> Option<String>,
) -> Result<()> {
    let directory = muxscope_protocol::state_directory();
    let Some(entry) = Store::peek(&directory)?.get(name).cloned() else {
        return Ok(());
    };
    if entry.state != State::Ready {
        return Ok(());
    }
    let Some(url) = switch(&entry.public_url) else {
        return Ok(());
    };
    let system = System::from_environment()?;
    if !system.sudo_without_password()? {
        bail!("sudo asks for a password; run `muxscope instance update {name}`");
    }
    let store = Store::open(&directory)?;
    let (_, user) = registered(&system, &store, name)?;
    let home = format!("/home/{name}");
    system.run(&Cmd::Sudo {
        args: as_user(
            name,
            Some(user.uid),
            &[
                format!("{home}/.local/bin/muxscope"),
                "instance".into(),
                "set-url".into(),
                "--home".into(),
                home.clone(),
                "--public-url".into(),
                url.clone(),
            ],
        ),
        tolerate: false,
    })?;
    store.update(name, |entry| {
        entry.public_url = url.clone();
        true
    })?;
    eprintln!("{name}'s address is now {url}");
    Ok(())
}

fn rename(store: &Store, name: &str, display_name: &str) -> Result<()> {
    ensure!(
        muxscope_protocol::sharing::valid_display_name(display_name),
        "A display name is 1 to 40 characters with no quote, newline, or control character"
    );
    ensure!(
        store.load()?.get(name).is_some(),
        "{name} is not an instance Muxscope added"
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
        muxscope_protocol::Client::connect(&muxscope_protocol::socket_path()?, "instance-shared")?;
    let person = |name: Option<String>, machines: bool| -> Result<String> {
        match (name, machines) {
            (_, true) => Ok(crate::shared_tools::MACHINES.to_owned()),
            (Some(name), false) => Ok(name),
            (None, false) => anyhow::bail!("Name a person, or --machines"),
        }
    };
    match command {
        Command::Shared { name, json } => {
            let listing = client.call("share_items", serde_json::json!({}))?;
            let picker = match &name {
                Some(name) => client.call("instances", serde_json::json!({}))?["instances"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|row| row["name"] == name.as_str())
                    .and_then(|row| {
                        row["providers"]
                            .as_array()?
                            .iter()
                            .find(|provider| provider["id"] == crate::shared_tools::PROVIDER)
                            .cloned()
                    }),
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

fn list(system: &System, directory: &std::path::Path, json: bool) -> Result<()> {
    let mut rows = rows(system, directory)?;
    // Their own providers come from the worker, which links to them.
    if let Ok(linked) = muxscope_protocol::socket_path()
        .and_then(|socket| muxscope_protocol::Client::connect(&socket, "instance-list"))
        .and_then(|client| client.call("instances", serde_json::json!({})))
    {
        for row in &mut rows {
            let linked_row = linked["instances"]
                .as_array()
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
            let theirs = linked_row
                .and_then(|other| other["providers"].as_array())
                .map(|providers| {
                    providers
                        .iter()
                        .filter(|provider| provider["origin"] == "own")
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Some(providers) = row["providers"].as_array_mut() {
                providers.extend(theirs);
            }
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    let tailnet = crate::tailnet::read();
    if let Some(admin) = tailnet
        .as_ref()
        .and_then(|status| crate::tailnet::target(status, "admin"))
        && let Some(note) = admin["note"].as_str()
    {
        print!("{}", wrapped("You: ", "     ", note));
    }
    if rows.is_empty() {
        println!("No instances. Add one with `muxscope instance add NAME`.");
    }
    for row in rows {
        println!(
            "{}  uid {}  port {}  {}  {}  worker {}, endpoint {}  {}",
            row["name"].as_str().unwrap_or_default(),
            row["uid"],
            row["port"],
            row["web"].as_str().unwrap_or_default(),
            row["state"].as_str().unwrap_or_default(),
            row["worker"].as_str().unwrap_or_default(),
            row["endpoint"].as_str().unwrap_or_default(),
            row["version"].as_str().unwrap_or_default(),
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
            if shared.is_empty() {
                "nothing".into()
            } else {
                shared.join(", ")
            },
            if own.is_empty() {
                "nothing".into()
            } else {
                own.join(", ")
            },
        );
        let connected: Vec<String> = row["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|provider| provider["origin"] == "own")
            .map(|provider| {
                let name = provider["name"].as_str().unwrap_or_default();
                match provider["state"]["account"].as_str() {
                    Some(account) if provider["state"]["status"] == "connected" => {
                        format!("{name}: {account}")
                    }
                    _ => format!(
                        "{name}: {}",
                        provider["state"]["status"]
                            .as_str()
                            .unwrap_or_default()
                            .replace('_', " ")
                    ),
                }
            })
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
                         are done (muxscope machine recreate NAME --stop --instance {}).",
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
        // Each name is defined once by an admin before its host can be approved.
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

/// The registry's instances, as `instance list --json` shows them.
pub(crate) fn list_rows() -> Result<Vec<serde_json::Value>> {
    rows(
        &System::from_environment()?,
        &muxscope_protocol::state_directory(),
    )
}

/// Whether `sudo` runs without asking, as the worker needs it to.
pub(crate) fn sudo_without_password() -> Result<bool> {
    System::from_environment()?.sudo_without_password()
}

fn rows(system: &System, directory: &std::path::Path) -> Result<Vec<serde_json::Value>> {
    let registry = Store::peek(directory)?;
    // In the worker its own status; in a terminal, the worker's.
    let tailnet = match crate::tailnet::status() {
        status if status["plugin"] == "running" => Some(status),
        _ => crate::tailnet::read(),
    };
    let artifacts = Artifacts::find(&system.source).ok();
    let passwd = system.passwd()?;
    let mut rows = Vec::new();
    for instance in &registry.instances {
        let user = passwd.iter().find(|user| user.name == instance.name);
        let state = match (instance.state, user) {
            (_, Some(user)) if instance.uid.is_some_and(|uid| uid != user.uid) => {
                "uid changed".to_owned()
            }
            (State::Ready, Some(_)) => "ready".into(),
            (State::Ready, None) => "user missing".into(),
            (State::Adding, _) => format!(
                "incomplete: {}",
                instance.failed_step.as_deref().unwrap_or("add")
            ),
            (State::Removing, _) => format!(
                "removing: {}",
                instance.failed_step.as_deref().unwrap_or("remove")
            ),
        };
        let worker = user.is_some_and(|user| {
            !system
                .processes(user.uid, Some(&["schedule", "run"]))
                .is_empty()
        });
        let endpoint = system::endpoint_up(instance.port);
        let installed = instance.installed.get("muxscope").map(|h| system::short(h));
        let version = match (&artifacts, &installed) {
            (Some(artifacts), Some(build)) if instance.installed == artifacts.hashes => {
                format!("{} ({build}, current)", artifacts.version)
            }
            (Some(_), Some(build)) => format!("{build}, behind"),
            (None, Some(build)) => build.clone(),
            (_, None) => "not installed".into(),
        };
        let current = artifacts
            .as_ref()
            .is_some_and(|artifacts| instance.installed == artifacts.hashes);
        // The Tailscale plugin's word on their address: its state, and what
        // the owner should know, such as the one step an approval needs.
        let address = tailnet.as_ref().and_then(|status| {
            let target = crate::tailnet::target(status, &format!("instance:{}", instance.name))?;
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
            "uid": instance.uid,
            "port": instance.port,
            "web": system::web_url(&instance.public_url),
            "state": state,
            "worker": if worker { "running" } else { "stopped" },
            "endpoint": if endpoint { "up" } else { "down" },
            "version": version,
            "current": current,
            "address": address,
            "providers": providers(instance),
            // What they take from the admin that is not set up on their side yet.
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
                if !crate::capabilities::available(capability) {
                    state["detail"] = "Not set up on your side".into();
                } else if !applied {
                    state["detail"] = "Pending update".into();
                }
                serde_json::json!({
                    "id": capability.provider(),
                    "name": name,
                    "description": description,
                    "icon": {"symbol": symbol},
                    "origin": "admin",
                    "state": state,
                    "actions": [if on { "unshare" } else { "share" }],
                    "offers": [],
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn artifacts() -> Artifacts {
        Artifacts {
            hashes: BTreeMap::from([
                ("muxscope".into(), "sha256:a".into()),
                ("web".into(), "sha256:w".into()),
            ]),
            claude: "2.1.318".into(),
            version: "muxscope 0.1.0".into(),
        }
    }

    fn plan(artifacts: &Artifacts) -> Plan<'_> {
        Plan {
            name: "ana",
            port: 8744,
            public_url: "wss://h.ts.net:8744/v1",
            artifacts: Some(artifacts),
            source: PathBuf::from("/home/owner/.local"),
            no_pair: false,
            claude: false,
            keep_home: None,
            safety: &SAFETY,
        }
    }

    static SAFETY: Safety = Safety {
        owner_uid: 1000,
        owner_name: None,
        uid_min: 1000,
    };

    fn blocked(steps: &[Step]) -> Vec<&'static str> {
        steps
            .iter()
            .filter(|step| matches!(step.status, Status::Blocked(_)))
            .map(|step| step.name)
            .collect()
    }

    #[test]
    fn root_the_owner_and_system_uids_block_every_step() {
        let artifacts = artifacts();
        for uid in [0, 1000, 999] {
            let mut seen = made(&artifacts);
            seen.user.as_mut().unwrap().uid = uid;
            seen.entry.as_mut().unwrap().uid = Some(uid);
            seen.linger = false;
            seen.processes = 1;
            let plan = plan(&artifacts);
            let add = plan.add(&seen, &HashSet::new());
            assert!(blocked(&add).contains(&"linger"), "add, uid {uid}");
            let update = plan.update(&seen, &HashSet::new());
            assert!(
                update
                    .iter()
                    .all(|step| matches!(step.status, Status::Done | Status::Blocked(_))),
                "update, uid {uid}"
            );
            assert!(blocked(&update).contains(&"restart"), "update, uid {uid}");
            let remove = plan.remove(&seen, &HashSet::new());
            for name in ["processes", "subids", "user", "home"] {
                assert!(blocked(&remove).contains(&name), "remove {name}, uid {uid}");
            }
        }
        let mut seen = made(&artifacts);
        seen.linger = false;
        assert!(blocked(&plan(&artifacts).add(&seen, &HashSet::new())).is_empty());
    }

    #[test]
    fn a_gone_users_uid_is_acted_on_only_while_no_one_has_it() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.user = None;
        seen.processes = 2;
        seen.temporary = vec!["/tmp/tmux-1001".into()];
        seen.passwd = vec![Passwd {
            name: "eve".into(),
            ..user()
        }];
        let steps = plan(&artifacts).remove(&seen, &HashSet::new());
        for name in ["processes", "files"] {
            let step = steps.iter().find(|step| step.name == name).unwrap();
            assert!(
                matches!(&step.status, Status::Blocked(reason) if reason.contains("belongs to eve")),
                "{name}: {:?}",
                step.status
            );
        }
        seen.passwd.clear();
        seen.subuid.clear();
        seen.subgid.clear();
        let steps = plan(&artifacts).remove(&seen, &HashSet::new());
        assert!(blocked(&steps).is_empty(), "{:?}", blocked(&steps));
        assert_eq!(steps[3].name, "processes");
        assert_eq!(steps[3].status, Status::Todo);
    }

    #[test]
    fn safety_refuses_root_the_owner_system_uids_and_the_owners_name() {
        let safety = Safety {
            owner_uid: 1000,
            owner_name: Some("owner".into()),
            uid_min: 1000,
        };
        assert!(safety.check_uid(0).is_err());
        assert!(safety.check_uid(1000).is_err());
        assert!(safety.check_uid(999).is_err());
        assert!(safety.check_uid(1001).is_ok());
        assert!(safety.check_name("owner").is_err());
        assert!(safety.check_name("ana").is_ok());
        // Root stays refused even where login.defs sets no floor.
        let floorless = Safety {
            uid_min: 0,
            ..safety
        };
        assert!(floorless.check_uid(0).is_err());
        assert!(floorless.check_uid(5).is_ok());
    }

    fn user() -> Passwd {
        Passwd {
            name: "ana".into(),
            uid: 1001,
            gid: 1001,
            home: "/home/ana".into(),
        }
    }

    fn entry() -> Instance {
        Instance {
            name: "ana".into(),
            uid: Some(1001),
            port: 8744,
            public_url: "wss://h.ts.net:8744/v1".into(),
            state: State::Adding,
            failed_step: None,
            created: String::new(),
            installed: BTreeMap::new(),
            display_name: None,
            claude: Default::default(),
            git: Default::default(),
            voice: Default::default(),
            applied: None,
        }
    }

    fn made(artifacts: &Artifacts) -> Seen {
        Seen {
            entry: Some(entry()),
            user: Some(user()),
            groups: vec![Group {
                name: "ana".into(),
                gid: 1001,
                members: vec![],
            }],
            subuid: vec![Range {
                owner: "ana".into(),
                start: 165536,
                count: 65536,
            }],
            subgid: vec![Range {
                owner: "ana".into(),
                start: 165536,
                count: 65536,
            }],
            linger: true,
            bus: Some(true),
            home: Some((1001, 0o700)),
            claude_dir: Some((1000, 0o2750)),
            stamp: Some(Stamp {
                installed: artifacts
                    .hashes
                    .clone()
                    .into_iter()
                    .chain([("claude".into(), "2.1.318".into())])
                    .collect(),
                sections: vec![],
                ..Default::default()
            }),
            active: Some(true),
            endpoint: true,
            serve: Serve::parse(
                r#"{"Web":{"h.ts.net:8744":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8744"}}}}}"#,
            )
            .unwrap(),
            ..Seen::default()
        }
    }

    #[test]
    fn notes_wrap_between_words_and_keep_each_address_whole() {
        let note = "muxscope.example.ts.net is waiting for approval. First define \
                    svc:muxscope at https://login.tailscale.com/admin/services (Advertise, then \
                    Define a Service: name muxscope, endpoint tcp:443). Then approve arch as its \
                    host there, or, once for every name, add the policy snippet to the tailnet \
                    policy. Until then: https://arch.example.ts.net:8743/";
        let text = wrapped("You: ", "     ", note);
        assert!(
            text.lines().all(|line| line.chars().count() <= 96),
            "{text}"
        );
        assert!(
            text.lines()
                .any(|line| line.ends_with("https://arch.example.ts.net:8743/"))
        );
        assert!(text.lines().skip(1).all(|line| line.starts_with("     ")));
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            format!(
                "You: {}",
                note.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        );
    }

    #[test]
    fn names_are_plain_user_names() {
        assert!(valid_name("ana") && valid_name("a-b_2"));
        for bad in ["", "Ana", "1a", "root", "a b", "a/b", &"a".repeat(32)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn ports_skip_what_is_taken_and_keep_a_recorded_one() {
        let taken = HashSet::from([8743, 8744, 8746]);
        assert_eq!(choose_port(None, None, &taken).unwrap(), 8745);
        assert_eq!(choose_port(Some(9000), None, &taken).unwrap(), 9000);
        assert!(choose_port(Some(8746), None, &taken).is_err());
        assert_eq!(choose_port(None, Some(8744), &taken).unwrap(), 8744);
        assert!(choose_port(Some(8750), Some(8744), &taken).is_err());
    }

    #[test]
    fn a_fresh_add_plans_every_step_in_order() {
        let artifacts = artifacts();
        let steps = plan(&artifacts).add(
            &Seen {
                stamp: Some(Stamp::default()),
                active: Some(false),
                ..Seen::default()
            },
            &HashSet::new(),
        );
        let names: Vec<_> = steps.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "record",
                "user",
                "groups",
                "home",
                "subids",
                "linger",
                "claude_socket",
                "copy",
                "setup",
                "share",
                "worker",
                "serve",
                "ready",
                "pair"
            ]
        );
        assert_eq!(steps[0].status, Status::Todo);
        assert_eq!(
            steps[1].cmds[0].to_string(),
            "sudo useradd --create-home --user-group --shell /bin/bash ana"
        );
        assert_eq!(steps[6].status, Status::Unknown, "the user is not made yet");
        let mut seen = made(&artifacts);
        seen.claude_dir = None;
        let step = claude_socket_step(&seen, "ana");
        assert_eq!(step.status, Status::Todo);
        assert_eq!(
            step.cmds[1].to_string(),
            format!(
                "sudo install -d -o {} -g 1001 -m 2750 /var/lib/muxscope-claude/ana",
                muxscope_protocol::process::uid()
            )
        );
        assert_eq!(steps[10].status, Status::Todo);
        assert_eq!(
            steps[11].cmds[0].to_string(),
            "sudo tailscale serve --bg --https=8744 http://127.0.0.1:8744"
        );
    }

    #[test]
    fn a_finished_add_runs_only_the_pairing_again() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.entry.as_mut().unwrap().state = State::Ready;
        seen.entry.as_mut().unwrap().installed = artifacts.hashes.clone();
        seen.entry.as_mut().unwrap().applied = Some(registry::Modes::default());
        let steps = plan(&artifacts).add(&seen, &HashSet::from(["setup"]));
        let todo: Vec<_> = steps
            .iter()
            .filter(|s| s.status != Status::Done)
            .map(|s| s.name)
            .collect();
        assert_eq!(todo, ["pair"]);
    }

    #[test]
    fn a_half_made_user_resumes_where_it_stopped() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.linger = false;
        seen.bus = Some(false);
        seen.home = Some((1001, 0o755));
        seen.stamp = Some(Stamp::default());
        seen.active = Some(false);
        seen.endpoint = false;
        seen.serve = Serve::default();
        let steps = plan(&artifacts).add(&seen, &HashSet::new());
        let first = steps.iter().find(|s| s.status != Status::Done).unwrap();
        assert_eq!(first.name, "home");
        assert_eq!(first.cmds[0].to_string(), "sudo chmod 0700 /home/ana");
        let copy = steps.iter().find(|s| s.name == "copy").unwrap();
        assert!(
            copy.cmds[2]
                .to_string()
                .contains("share/claude/versions/2.1.318")
        );
    }

    #[test]
    fn extra_groups_and_bad_ranges_block() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.groups.push(Group {
            name: "docker".into(),
            gid: 958,
            members: vec!["owner".into(), "ana".into()],
        });
        let groups = plan(&artifacts).add(&seen, &HashSet::new())[2]
            .status
            .clone();
        assert!(
            matches!(groups, Status::Blocked(reason) if reason.contains("docker") && reason.contains("root-equivalent"))
        );
        let mut seen = made(&artifacts);
        seen.subuid.push(Range {
            owner: "owner".into(),
            start: 100000,
            count: 70000,
        });
        let subids = plan(&artifacts).add(&seen, &HashSet::new())[4]
            .status
            .clone();
        assert!(matches!(subids, Status::Blocked(reason) if reason.contains("overlaps owner")));
    }

    #[test]
    fn missing_ranges_go_after_the_highest() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.subuid = vec![Range {
            owner: "owner".into(),
            start: 100000,
            count: 65536,
        }];
        seen.subgid = seen.subuid.clone();
        let step = subids_step(&seen, "ana");
        assert_eq!(step.status, Status::Todo);
        assert_eq!(
            step.cmds[0].to_string(),
            "sudo usermod --add-subuids 165536-231071 --add-subgids 165536-231071 ana"
        );
    }

    #[test]
    fn a_port_served_elsewhere_blocks() {
        let serve =
            Serve::parse(r#"{"Web":{"h:8744":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:9"}}}}}"#)
                .unwrap();
        let seen = Seen {
            serve,
            ..Seen::default()
        };
        assert!(matches!(
            serve_step(&seen, "ana", 8744).status,
            Status::Blocked(_)
        ));
    }

    #[test]
    fn with_the_tailscale_plugin_its_report_decides_the_serve_steps() {
        let status = |port_state: &str| {
            serde_json::json!({"plugin": "running", "node": {}, "targets": [
                {"id": "instance:ana", "port": 8744, "port_state": port_state}]})
        };
        let seen = |status: serde_json::Value| Seen {
            tailnet: Some(status),
            ..Seen::default()
        };
        let step = serve_step(&seen(status("served")), "ana", 8744);
        assert_eq!(step.status, Status::Done);
        let step = serve_step(&seen(status("missing")), "ana", 8744);
        assert_eq!(step.status, Status::Todo);
        assert!(matches!(
            step.cmds[..],
            [Cmd::Wait(Wait::Tailnet { served: true, .. })]
        ));
        assert!(matches!(
            serve_step(&seen(status("taken")), "ana", 8744).status,
            Status::Blocked(_)
        ));
        let empty = serde_json::json!({"plugin": "running", "node": {}, "targets": []});
        assert_eq!(serve_step(&seen(empty), "ana", 8744).status, Status::Todo);
    }

    #[test]
    fn copy_is_current_only_with_every_hash_and_claude() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        let plan = plan(&artifacts);
        assert_eq!(plan.copy(&seen, &HashSet::new()).status, Status::Done);
        seen.stamp.as_mut().unwrap().installed.remove("claude");
        assert_eq!(plan.copy(&seen, &HashSet::new()).status, Status::Todo);
        let mut seen = made(&artifacts);
        seen.stamp
            .as_mut()
            .unwrap()
            .installed
            .insert("web".into(), "sha256:old".into());
        let copy = plan.copy(&seen, &HashSet::new());
        assert_eq!(copy.status, Status::Todo);
        // Claude is current, so only Muxscope's files go.
        assert!(!copy.cmds[2].to_string().contains("claude"));
        seen.stamp = None;
        assert_eq!(plan.copy(&seen, &HashSet::new()).status, Status::Unknown);
    }

    #[test]
    fn the_share_step_runs_until_the_registrys_choices_are_the_ones_set_up() {
        let artifacts = artifacts();
        let plan = plan(&artifacts);
        let mut seen = made(&artifacts);
        let step = plan.shares(&seen);
        assert_eq!(step.status, Status::Todo);
        assert_eq!(step.internal, Some(Internal::SharesApplied));
        let command = step.cmds[0].to_string();
        assert!(
            command.ends_with(
                "/home/ana/.local/bin/muxscope instance share --home /home/ana --claude proxy --git proxy --voice proxy"
            ),
            "{command}"
        );
        seen.entry.as_mut().unwrap().applied = Some(registry::Modes::default());
        assert_eq!(plan.shares(&seen).status, Status::Done);
        // Their own voice from now on: set up again, that one the other way.
        let entry = seen.entry.as_mut().unwrap();
        Shares {
            voice: Some(registry::Mode::Own),
            ..Shares::default()
        }
        .apply(entry);
        assert_eq!(
            (entry.claude, entry.git, entry.voice),
            (
                registry::Mode::Proxy,
                registry::Mode::Proxy,
                registry::Mode::Own
            )
        );
        let step = plan.shares(&seen);
        assert_eq!(step.status, Status::Todo);
        assert!(
            step.cmds[0]
                .to_string()
                .ends_with("--git proxy --voice own")
        );
        seen.user = None;
        assert_eq!(plan.shares(&seen).status, Status::Unknown);
    }

    #[test]
    fn update_restarts_without_touching_agents_and_records() {
        let artifacts = artifacts();
        let steps = plan(&artifacts).update(&made(&artifacts), &HashSet::new());
        let names: Vec<_> = steps.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "claude_socket",
                "copy",
                "setup",
                "share",
                "restart",
                "machines",
                "installed"
            ]
        );
        assert_eq!(steps[0].status, Status::Done);
        assert_eq!(
            steps[4].cmds[1].to_string(),
            "sudo systemctl --user -M ana@ restart muxscope-schedule.service muxscope-notify.service"
        );
        assert!(
            steps[5].cmds[0]
                .to_string()
                .ends_with("/home/ana/.local/bin/muxscope machine image refresh")
        );
    }

    #[test]
    fn remove_takes_everything_in_order_and_keeps_a_home_as_root() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.processes = 3;
        seen.temporary = vec!["/tmp/tmux-1001".into()];
        let mut removal = plan(&artifacts);
        let names = |steps: &[Step]| steps.iter().map(|s| s.name).collect::<Vec<_>>();
        let steps = removal.remove(&seen, &HashSet::new());
        assert_eq!(
            names(&steps),
            [
                "removing",
                "serve",
                "linger",
                "processes",
                "mounts",
                "claude_socket",
                "files",
                "subids",
                "user",
                "home",
                "forget"
            ]
        );
        assert_eq!(
            steps[1].cmds[0].to_string(),
            "sudo tailscale serve --https=8744 off"
        );
        assert_eq!(
            steps[5].cmds[0].to_string(),
            "sudo rm -rf --one-file-system /var/lib/muxscope-claude/ana"
        );
        assert_eq!(
            steps[7].cmds[0].to_string(),
            "sudo usermod --del-subuids 165536-231071 --del-subgids 165536-231071 ana"
        );
        assert_eq!(steps[8].cmds[0].to_string(), "sudo userdel --remove ana");
        removal.keep_home = Some("/home/ana.removed-20261105".into());
        let steps = removal.remove(&seen, &HashSet::new());
        let archive = steps.iter().find(|s| s.name == "archive").unwrap();
        assert_eq!(
            archive.cmds[1].to_string(),
            "sudo chown -R root:root /home/ana.removed-20261105"
        );
        let user = steps.iter().find(|s| s.name == "user").unwrap();
        assert_eq!(user.cmds[0].to_string(), "sudo userdel ana");
        // A serve entry that is not this instance's stays.
        seen.serve =
            Serve::parse(r#"{"Web":{"h:8744":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:9"}}}}}"#)
                .unwrap();
        assert_eq!(
            removal.remove(&seen, &HashSet::new())[1].status,
            Status::Done
        );
    }

    #[test]
    fn remove_while_mounted_blocks() {
        let artifacts = artifacts();
        let mut seen = made(&artifacts);
        seen.mounts = vec!["/home/ana/x".into()];
        let steps = plan(&artifacts).remove(&seen, &HashSet::new());
        assert!(matches!(steps[4].status, Status::Blocked(_)));
    }
}
