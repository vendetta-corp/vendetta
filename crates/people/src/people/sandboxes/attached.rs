//! Sandboxes of a host that runs its own Vendetta (`[hosts.NAME]
//! vendetta = true`): `vendetta sandbox attach HOST NAME` records one here,
//! linked only; the host's Vendetta makes, updates, removes, and gives it its
//! Claude and git. This side's calls reach the host through
//! `vendetta-provision-ssh`'s attached mode, which runs `vendetta sandbox
//! attached …` there: the host's side, answering for its own sandboxes only.

use super::{
    LABEL_SANDBOX, Project, RESERVED, Sandbox,
    cli::{AttachedCommand, Sandboxes},
    projects::{self, Entry, Origin},
    provisioner::{DEADLINE, Runtime, Status},
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, path::PathBuf};
use vendetta_provision::{Request, Terminal};

/// The label the host's answer names its sandbox's clone by, as it is
/// inside: where its agents' folders are.
pub(crate) const LABEL_CLONE: &str = "dev.vendetta.clone";
/// What an attached host's attach pane carries inside, in place of
/// `ATTACH_ENV`: the host's reaper leaves its clients alone, as they are
/// not its panes'.
const ATTACHED_ENV: &str = "VENDETTA_ATTACHED";

/// This Vendetta's own sandbox `name`: never one it is attached to itself.
fn own(context: &Sandboxes, name: &str) -> Result<Sandbox> {
    let sandbox = context.sandbox(name)?;
    ensure!(
        !sandbox.attached,
        "{name} is attached here, not this Vendetta's own sandbox"
    );
    Ok(sandbox)
}

/// The host's side of an attached sandbox's calls.
pub fn serve(config: Option<PathBuf>, command: AttachedCommand) -> Result<()> {
    ensure!(
        vendetta_instance::var_os(super::INSIDE_ENV).is_none(),
        "sandbox_unsupported: a sandbox has no sandboxes of its own"
    );
    let context = Sandboxes::load(config)?;
    match command {
        AttachedCommand::Containers { names } => {
            let mut found = BTreeMap::new();
            for name in names {
                // Only what is this Vendetta's own: anything else is no sandbox here.
                let Ok(sandbox) = own(&context, &name) else {
                    continue;
                };
                let Some(container) = context.owned(&sandbox)? else {
                    continue;
                };
                let status = if super::cli::updating(&sandbox) {
                    Status::Busy
                } else {
                    container.status
                };
                let labels = BTreeMap::from([
                    (LABEL_SANDBOX.to_owned(), name.clone()),
                    (LABEL_CLONE.to_owned(), sandbox.clone.display().to_string()),
                ]);
                found.insert(
                    name,
                    vendetta_provision::Container {
                        status,
                        image: container.image,
                        labels,
                        lost: container.lost,
                    },
                );
            }
            println!("{}", serde_json::to_string(&found)?);
            Ok(())
        }
        AttachedCommand::Stats { running, sized } => {
            // Each name is this Vendetta's own sandbox's, by its container here.
            let container = |name: &String| {
                own(&context, name)
                    .ok()
                    .map(|sandbox| (sandbox.container.clone(), name.clone()))
            };
            let running: Vec<(String, String)> = running.iter().filter_map(container).collect();
            let sized: Vec<(String, String)> = sized.iter().filter_map(container).collect();
            let found = context.runtime.stats(
                &running.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>(),
                &sized.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>(),
            )?;
            let by_name: BTreeMap<&String, &vendetta_provision::Stats> = running
                .iter()
                .chain(&sized)
                .filter_map(|(container, name)| Some((name, found.get(container)?)))
                .collect();
            println!("{}", serde_json::to_string(&by_name)?);
            Ok(())
        }
        AttachedCommand::Describe => {
            println!("{}", serde_json::to_string(&context.runtime.describe()?)?);
            Ok(())
        }
        AttachedCommand::Exec {
            terminal,
            env,
            user,
            workdir,
            name,
            command,
        } => {
            let sandbox = own(&context, &name)?;
            let container = context
                .owned(&sandbox)?
                .with_context(|| format!("No sandbox {name}"))?;
            ensure!(
                container.status == Status::Running,
                "sandbox_stopped: {name} is not running"
            );
            let env = env
                .iter()
                .map(|pair| {
                    let (variable, value) = pair
                        .split_once('=')
                        .with_context(|| format!("--env takes NAME=VALUE, not {pair}"))?;
                    let variable = if variable == super::ATTACH_ENV {
                        ATTACHED_ENV
                    } else {
                        variable
                    };
                    Ok((variable.to_owned(), value.to_owned()))
                })
                .collect::<Result<Vec<_>>>()?;
            let argv = context.on(&sandbox)?.driver.argv(
                Request::ExecCommand {
                    name: sandbox.container.clone(),
                    user,
                    workdir,
                    command,
                    terminal: terminal.then_some(Terminal { env }),
                },
                DEADLINE,
            )?;
            let (program, arguments) = argv.split_first().context("An empty command")?;
            use std::os::unix::process::CommandExt;
            let error = vendetta_instance::command(program).args(arguments).exec();
            bail!("Running {program}: {error}")
        }
    }
}

/// `vendetta sandbox attach HOST NAME`: records the host's sandbox `name`,
/// once its host says it has one.
pub fn attach(config: Option<PathBuf>, on_host: &str, name: &str) -> Result<()> {
    ensure!(
        !vendetta_base::settings::person::is_person(),
        "A person's sandboxes run on this host"
    );
    let mut settings = super::settings(config)?;
    let box_settings = settings
        .hosts
        .get(on_host)
        .with_context(|| format!("No host {on_host} in [hosts]"))?;
    ensure!(
        box_settings.vendetta,
        "The host {on_host} runs no Vendetta to attach to: set vendetta = true in \
         [hosts.{on_host}] if it does, or put a project there with \
         vendetta sandbox project add --host {on_host}"
    );
    ensure!(
        vendetta_protocol::valid_sandbox_name(name) && !RESERVED.contains(&name),
        "{name} is no sandbox's name: 1 to 63 of a-z, 0-9, '_', '.', '-'"
    );
    ensure!(
        name != vendetta_protocol::rpc::projects::AUTO,
        "{name} stands for any computer: no sandbox is attached under it"
    );
    ensure!(
        !settings.projects.contains_key(name),
        "{name} is already a sandbox project here"
    );
    let state = vendetta_protocol_rt::state_directory();
    crate::people::page_names::check_new_sandbox(&state, name).with_context(|| {
        format!("{name} cannot be attached: it needs another name in the host {on_host}'s Vendetta")
    })?;
    settings.projects.insert(
        name.to_owned(),
        Project {
            repo: PathBuf::new(),
            memory: None,
            on_host: Some(on_host.to_owned()),
            attached: Some(PathBuf::new()),
            tags: Vec::new(),
            ..Project::default()
        },
    );
    let sandbox = Sandbox::new(&settings, name, &state)?;
    let runtime = Runtime::for_sandbox(&settings, &sandbox)?;
    let mut found: BTreeMap<String, vendetta_provision::Container> = runtime.driver.call(
        Request::Containers {
            names: vec![name.to_owned()],
        },
        DEADLINE,
    )?;
    let container = found.remove(name).with_context(|| {
        format!(
            "The host {on_host}'s Vendetta has no sandbox {name}: see its vendetta sandbox status"
        )
    })?;
    let clone = container
        .labels
        .get(LABEL_CLONE)
        .map(PathBuf::from)
        .filter(|clone| clone.is_absolute())
        .with_context(|| format!("The host {on_host} did not say where {name}'s clone is"))?;
    projects::update(&state, |projects| {
        ensure!(
            !projects.contains_key(name),
            "{name} is already a sandbox project here"
        );
        projects.insert(
            name.to_owned(),
            Entry {
                repo: PathBuf::new(),
                memory: None,
                origin: Origin::Attached,
                created_ms: chrono::Utc::now().timestamp_millis(),
                url: None,
                creating: false,
                on_host: Some(on_host.to_owned()),
                tags: Vec::new(),
                clone: Some(clone),
                runtime: None,
                cpus: None,
                disk: None,
            },
        );
        Ok(())
    })?;
    println!(
        "Attached {name} on the host {on_host}: its agents show here once your worker links it"
    );
    Ok(())
}

/// `vendetta sandbox detach NAME`: forgets an attached sandbox here.
pub fn detach(name: &str) -> Result<()> {
    let state = vendetta_protocol_rt::state_directory();
    projects::update(&state, |projects| {
        match projects.get(name) {
            Some(entry) if entry.origin == Origin::Attached => {}
            Some(_) => bail!(
                "{name} is this Vendetta's own sandbox project: vendetta sandbox project remove {name}"
            ),
            None => bail!("{name} is not an attached sandbox"),
        }
        projects.remove(name);
        Ok(())
    })?;
    // Only this side's files of it: nothing on its host.
    let directory = state.join("sandboxes").join(name);
    if directory.is_dir() {
        std::fs::remove_dir_all(&directory)
            .with_context(|| format!("Removing {}", directory.display()))?;
    }
    println!("Detached {name}; it runs on as its host's");
    Ok(())
}
