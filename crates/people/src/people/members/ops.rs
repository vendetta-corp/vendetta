//! Add, update, and remove operations for `vendetta people`.

use super::plan::{
    Internal, Plan, Seen, choose_port, drive, observe, print_plan, volumes, volumes_folder,
    write_units,
};
use super::registry::{Instance, Registry, State, Store};
use super::system::{self, System};
use super::{Admin, Settings, has_master, podman, registered, root_of, write_folder};
use crate::people::sandboxes::cli::{LOSING_WITHIN, Losing, installed_exe, losing_unread};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{BufRead, IsTerminal};
use std::path::Path;
use vendetta_library::store::remove_tree;

/// Parameters for adding a person.
pub(super) struct AddOptions<'a> {
    pub(super) name: &'a str,
    pub(super) port: Option<u16>,
    pub(super) tailnet_host: Option<&'a str>,
    pub(super) display_name: Option<String>,
    pub(super) no_pair: bool,
    pub(super) dry: bool,
}

/// `remove --plan` and `--expect`: the plan names what goes, and removal
/// goes ahead only while it names the same.
pub(super) struct Removal {
    pub(super) plan: bool,
    pub(super) expect: Option<String>,
}

/// Parameters for removing a person.
pub(super) struct RemoveOptions<'a> {
    pub(super) name: &'a str,
    pub(super) keep_state: bool,
    pub(super) confirm: Option<String>,
    pub(super) removal: Removal,
    pub(super) dry: bool,
}

pub(super) fn add(
    system: &System,
    store: &Store,
    admin: &Admin,
    opts: AddOptions<'_>,
) -> Result<()> {
    let AddOptions {
        name,
        port,
        tailnet_host,
        display_name,
        no_pair,
        dry,
    } = opts;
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
                crate::people::sharing::store::defaults(
                    &vendetta_protocol_rt::state_directory(),
                    name,
                )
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

pub(super) fn update(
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

/// What of `name`'s work goes with them, as their own Vendetta counts it. An
/// error says nothing of why: it may hold a name of theirs.
fn losing(name: &str) -> Losing {
    let exe = installed_exe().unwrap_or_else(|_| "vendetta".into());
    let argv = [exe.as_os_str()]
        .into_iter()
        .chain(["person", name, "sandbox", "losing"].map(OsStr::new))
        .map(OsStr::to_owned)
        .collect::<Vec<_>>();
    crate::people::admin::jobs::run_now(&argv, LOSING_WITHIN)
        .and_then(|said| Ok(serde_json::from_str(&said)?))
        .unwrap_or_else(|_| losing_unread(&format!("{name}'s projects")))
}

/// What removing a person takes, as lines, and a digest of them without the
/// folder's size, which changes while nothing else does.
pub(super) fn removal_lines(
    name: &str,
    entry: &Instance,
    seen: &Seen,
    archive: Option<&Path>,
    size: &str,
    losing: &Losing,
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
    // Last, what of their work is nowhere else.
    let kept = archive.map_or(&losing.kept[..], |_| &[]);
    for loss in kept.iter().chain(&losing.gone) {
        stable.extend(loss.agreed.clone());
    }
    lines.extend(kept.iter().map(|loss| loss.said.clone()));
    if !kept.is_empty() {
        lines.push("--keep-state keeps all of this".into());
    }
    lines.extend(losing.gone.iter().map(|loss| loss.said.clone()));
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

pub(super) fn remove(
    system: &System,
    store: &Store,
    admin: &Admin,
    opts: RemoveOptions<'_>,
) -> Result<()> {
    let RemoveOptions {
        name,
        keep_state,
        confirm,
        removal,
        dry,
    } = opts;
    let entry = registered(store, name)?;
    let archive = keep_state.then(|| {
        crate::people::person::people_root(&vendetta_protocol_rt::state_directory())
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
    if !removal.plan {
        println!("Reading what {name}'s projects hold");
    }
    let losing = if seen.root {
        losing(name)
    } else {
        Losing::default()
    };
    let (lines, digest) = removal_lines(name, &entry, &seen, archive.as_deref(), &size, &losing);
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
                let runtime = crate::people::person::admin_runtime()?;
                remove_folders(name, &root, archive.as_deref(), &runtime)
            }
            Internal::Forget => {
                crate::people::sharing::store::change(
                    &vendetta_protocol_rt::state_directory(),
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

/// Deletes a person's folder, or moves it to `archive`, then their runtime folders.
pub(super) fn remove_folders(
    name: &str,
    root: &Path,
    archive: Option<&Path>,
    runtime: &Path,
) -> Result<()> {
    match archive {
        Some(archive) => {
            std::fs::create_dir_all(archive.parent().context("No parent")?)?;
            std::fs::rename(root, archive).with_context(|| format!("Move {}", root.display()))?;
        }
        None => remove_tree(root)?,
    }
    remove_tree(&crate::people::person::runtime(runtime, name))?;
    remove_tree(&crate::people::person::links_root(runtime).join(name))
}
