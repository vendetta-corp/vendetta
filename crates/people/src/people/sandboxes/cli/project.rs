//! `vendetta sandbox project` subcommands (`add`, `remove`, `set`, `list`)
//! and VM/container size configuration.

use super::{
    Sandboxes,
    lifecycle::{Held, own_volume, status_entries},
};
use crate::people::sandboxes::Sandbox;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::path::PathBuf;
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
        /// A VM's OS disk, thin, as 40G ([vms] disk by default); with --host, the size
        /// of its volumes, on a host that gives them one.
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
        /// The sandbox project's name.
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
    /// its size, applied when its sandbox is next recreated. On a host its
    /// disk grows at once, and never shrinks.
    Set {
        /// The sandbox project's name.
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
        /// A VM sandbox's OS disk, as 20G; "" for `[vms]`'. On a host, its volumes' size.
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
pub(super) fn set_size(
    settings: &super::super::Settings,
    entry: &mut super::super::projects::Entry,
    memory: Option<&str>,
    cpus: Option<u32>,
    disk: Option<&str>,
) -> Result<()> {
    let runtime = if entry.on_host.is_some() {
        None
    } else {
        Some(entry.runtime.as_deref().unwrap_or(&settings.runtime))
    };
    let vm = runtime.is_some_and(super::super::is_vm);
    let sized = vm || entry.on_host.is_some();
    let memory = memory.map(|value| (!value.trim().is_empty()).then(|| value.trim().to_owned()));
    let cpus = cpus.map(|value| (value != 0).then_some(value));
    let disk = disk.map(|value| (!value.trim().is_empty()).then(|| value.trim().to_owned()));
    if !vm && cpus.flatten().is_some() || !sized && disk.clone().flatten().is_some() {
        bail!("--cpus and --disk size a VM sandbox only, and --disk one on a host");
    }
    super::super::validate_size(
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

/// Makes the volumes of `name`, a project on a host, as large as `disk` says,
/// those that are there; nothing for one that is not on a host.
fn grow(config: Option<PathBuf>, name: &str, disk: &str) -> Result<bool> {
    let context = Sandboxes::load(config)?;
    let mut settings = context.settings.clone();
    let Some(project) = settings
        .projects
        .get_mut(name)
        .filter(|project| project.on_host.is_some() && project.attached.is_none())
    else {
        return Ok(false);
    };
    project.disk = Some(disk.trim().to_owned());
    super::super::validate(&settings)?;
    let sandbox = Sandbox::new(&settings, name, &context.state)?;
    let runtime = super::super::container::takes_sizes(&settings, &sandbox)?;
    let size = sandbox.volume_size()?.context("No size")?;
    let _held = Held::take(&context.state, name)?;
    for volume in sandbox.volumes() {
        if own_volume(&context, &sandbox, volume)?.is_some() {
            runtime.volume_grow(volume, size)?;
        }
    }
    Ok(true)
}

pub(super) fn project(config: Option<PathBuf>, command: ProjectCommand) -> Result<()> {
    use super::super::container::{self, Source};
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
                super::super::validate_tags("--tags", tags)?;
            }
            let state = vendetta_protocol_rt::state_directory();
            let loaded = vendetta_base::config::Config::load(config.clone())?;
            let settings = &loaded.sandboxes;
            // Before it is kept: one its host refuses is not its size.
            let grown = match disk.as_deref().filter(|disk| !disk.trim().is_empty()) {
                Some(disk) => grow(config.clone(), &name, disk)?,
                None => false,
            };
            super::super::projects::update(&state, |projects| {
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
            if grown {
                println!("{name}'s disk is larger now, at the latest once it starts again");
            }
            if memory.is_some() || cpus.is_some() || (disk.is_some() && !grown) {
                println!("{name}'s size applies when its sandbox is next recreated");
            }
            Ok(())
        }
        ProjectCommand::List { .. } => {
            let context = Sandboxes::load(config)?;
            use vendetta_protocol::rpc::people as wire;
            let sandboxes = wire::SandboxList {
                sandboxes: status_entries(&context, None, false)?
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
