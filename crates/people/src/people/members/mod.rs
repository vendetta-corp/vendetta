//! `vendetta people`: people on this host. A person is a Vendetta
//! worker, its state, and an app port, all under the admin's account; their
//! agents run only in their sandbox projects, under the admin's Podman.
//! Nothing here needs root.
//!
//! Every command is a list of steps, each a check and its commands. The real
//! run observes, runs the first step not done, and observes again, so a rerun
//! after a failure finishes the job; `--dry-run` prints one observation's plan.

mod ops;
mod plan;
pub mod registry;
pub mod setup;
pub mod system;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use ops::{AddOptions, Removal, RemoveOptions, add, remove, update};
use registry::{Instance, State, Store};
use std::path::PathBuf;
use system::{Cmd, System};

/// A person's own Master, from now on: on (the default) or off. Off stops
/// theirs and keeps its sandbox, stopped; on again starts it, or makes one.
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct Settings {
    /// Whether they have a Master of their own.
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
        /// A short name for their folder and address, such as ana.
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
    Connect {
        /// The person's name.
        name: String,
    },
    /// Each person: status, address, what they get, and their projects.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Bring people's configuration and sandboxes to your install, and restart their workers.
    Update {
        /// Only this person (default: everyone).
        name: Option<String>,
        #[command(flatten)]
        settings: Settings,
        /// Print every step and run nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a person: their workers, sandboxes, volumes, serve port, and folder.
    Remove {
        /// The person's name.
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
    Rename {
        /// The person's name.
        name: String,
        /// What people see them called.
        display_name: String,
    },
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
    /// Its `web_address`, as the admin's own endpoint takes it.
    web_address: Option<String>,
}

impl Admin {
    fn load(config: Option<PathBuf>) -> Result<Admin> {
        let loaded = vendetta_base::config::Config::load(config.clone())?;
        ensure!(
            loaded.person.is_none(),
            "A person's Vendetta has no people of its own"
        );
        let inherited = inherited_settings();
        let (apps, web_address) = web_app(&loaded);
        Ok(Admin {
            apps,
            web_address,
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
    let directory = vendetta_protocol_rt::state_directory();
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
                AddOptions {
                    name: &name,
                    port,
                    tailnet_host: tailnet_host.as_deref(),
                    display_name,
                    no_pair,
                    dry: dry_run,
                },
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
            RemoveOptions {
                name: &name,
                keep_state,
                confirm,
                removal: Removal { plan, expect },
                dry: dry_run,
            },
        ),
        Command::List { .. } | Command::Connect { .. } | Command::Rename { .. } => unreachable!(),
    }
}

/// A person's name on this host, as `vendetta people add` takes it: lowercase
/// letters, digits, `-` and `_`, starting with a letter, at most 31, never `root`.
pub fn valid_name(name: &str) -> bool {
    name.len() <= 31
        && name != "root"
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn registered(store: &Store, name: &str) -> Result<Instance> {
    store
        .load()?
        .get(name)
        .cloned()
        .with_context(|| format!("{name} is not a person Vendetta added"))
}

fn root_of(name: &str) -> PathBuf {
    crate::people::person::root(&vendetta_protocol_rt::state_directory(), name)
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
            web_address: admin.web_address.as_deref(),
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
    let answer = vendetta_protocol_rt::socket_path()
        .and_then(|socket| vendetta_protocol_rt::Client::connect(&socket, "instances"))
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
    let Ok(client) = vendetta_protocol_rt::Client::connect(&socket, "instance") else {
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

/// The plugin serving the apps in the admin's `config`, and its `web_address`.
fn web_app(config: &vendetta_base::config::Config) -> (String, Option<String>) {
    let apps = vendetta_plugins::apps_plugin(&config.plugins).to_owned();
    let web_address = config
        .plugins
        .get(&apps)
        .and_then(|plugin| plugin.settings::<toml::Table>().ok())
        .and_then(|table| Some(table.get("web_address")?.as_str()?.to_owned()));
    (apps, web_address)
}

/// `name`'s config takes the admin's `web_address` as their worker starts: an install starts it
/// anew well before `people update` reaches them, and their old links lead there at once. That
/// it is gone is left to the update, as an admin's config elsewhere is not known here.
pub(super) fn follow_web_address(name: &str) -> Result<()> {
    let (apps, web_address) = web_app(&vendetta_base::config::Config::load(None)?);
    let Some(web_address) = web_address else {
        return Ok(());
    };
    let path = crate::people::person::config_file(&root_of(name));
    setup::write_web_address(&path, &apps, &web_address)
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
    let directory = vendetta_protocol_rt::state_directory();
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
        &Store::open(&vendetta_protocol_rt::state_directory())?,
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
