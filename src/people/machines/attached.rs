//! Machines of a box that runs its own Vendetta (`[machines.boxes.NAME]
//! vendetta = true`): `vendetta machine attach BOX NAME` records one here,
//! linked only; the box's Vendetta makes, updates, removes, and gives it its
//! Claude and git. This side's calls reach the box through
//! `vendetta-provision-ssh`'s attached mode, which runs `vendetta machine
//! attached …` there: the box's side, answering for its own machines only.

use super::{
    LABEL_MACHINE, Machine, Project, RESERVED,
    cli::{AttachedCommand, Machines},
    projects::{self, Entry, Origin},
    provisioner::{DEADLINE, Runtime, Status},
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, path::PathBuf};
use vendetta_provision::{Request, Terminal};

/// The label the box's answer names its machine's clone by, as it is
/// inside: where its agents' folders are.
pub(crate) const LABEL_CLONE: &str = "dev.vendetta.clone";
/// What an attached computer's attach pane carries inside, in place of
/// `ATTACH_ENV`: the box's reaper leaves its clients alone, as they are
/// not its panes'.
const ATTACHED_ENV: &str = "VENDETTA_ATTACHED";

/// This Vendetta's own machine `name`: never one it is attached to itself.
fn own(context: &Machines, name: &str) -> Result<Machine> {
    let machine = context.machine(name)?;
    ensure!(
        !machine.attached,
        "{name} is attached here, not this Vendetta's own machine"
    );
    Ok(machine)
}

/// The box's side of an attached machine's calls.
pub fn serve(config: Option<PathBuf>, command: AttachedCommand) -> Result<()> {
    ensure!(
        std::env::var_os(super::INSIDE_ENV).is_none(),
        "machine_unsupported: a machine has no machines of its own"
    );
    let context = Machines::load(config)?;
    match command {
        AttachedCommand::Containers { names } => {
            let mut found = BTreeMap::new();
            for name in names {
                // Only what is this Vendetta's own: anything else is no machine here.
                let Ok(machine) = own(&context, &name) else {
                    continue;
                };
                let Some(container) = context.owned(&machine)? else {
                    continue;
                };
                let status = if super::cli::updating(&machine) {
                    Status::Busy
                } else {
                    container.status
                };
                let labels = BTreeMap::from([
                    (LABEL_MACHINE.to_owned(), name.clone()),
                    (LABEL_CLONE.to_owned(), machine.clone.display().to_string()),
                ]);
                found.insert(
                    name,
                    vendetta_provision::Container {
                        status,
                        image: container.image,
                        labels,
                    },
                );
            }
            println!("{}", serde_json::to_string(&found)?);
            Ok(())
        }
        AttachedCommand::Stats { running, sized } => {
            // Each name is this Vendetta's own machine's, by its container here.
            let container = |name: &String| {
                own(&context, name)
                    .ok()
                    .map(|machine| (machine.container.clone(), name.clone()))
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
            let machine = own(&context, &name)?;
            let container = context
                .owned(&machine)?
                .with_context(|| format!("No machine {name}"))?;
            ensure!(
                container.status == Status::Running,
                "machine_stopped: {name} is not running"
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
            let argv = context.on(&machine)?.driver.argv(
                Request::ExecCommand {
                    name: machine.container.clone(),
                    user,
                    workdir,
                    command,
                    terminal: terminal.then_some(Terminal { env }),
                },
                DEADLINE,
            )?;
            let (program, arguments) = argv.split_first().context("An empty command")?;
            use std::os::unix::process::CommandExt;
            let error = std::process::Command::new(program).args(arguments).exec();
            bail!("Running {program}: {error}")
        }
    }
}

/// `vendetta machine attach BOX NAME`: records the box's machine `name`,
/// once its box says it has one.
pub fn attach(config: Option<PathBuf>, on_box: &str, name: &str) -> Result<()> {
    ensure!(
        !crate::people::person::is_person(),
        "A person's machines run on this computer"
    );
    let mut settings = super::settings(config)?;
    let box_settings = settings
        .boxes
        .get(on_box)
        .with_context(|| format!("No box {on_box} in [machines.boxes]"))?;
    ensure!(
        box_settings.vendetta,
        "The box {on_box} runs no Vendetta to attach to: set vendetta = true in \
         [machines.boxes.{on_box}] if it does, or put a project there with \
         vendetta machine project add --box {on_box}"
    );
    ensure!(
        vendetta_protocol::valid_machine_name(name) && !RESERVED.contains(&name),
        "{name} is no machine's name: 1 to 63 of a-z, 0-9, '_', '.', '-'"
    );
    ensure!(
        !settings.projects.contains_key(name),
        "{name} is already a container project here"
    );
    settings.projects.insert(
        name.to_owned(),
        Project {
            repo: PathBuf::new(),
            memory: None,
            on_box: Some(on_box.to_owned()),
            attached: Some(PathBuf::new()),
            tags: Vec::new(),
        },
    );
    let state = vendetta_protocol::state_directory();
    let machine = Machine::new(&settings, name, &state)?;
    let runtime = Runtime::for_machine(&settings, &machine)?;
    let mut found: BTreeMap<String, vendetta_provision::Container> = runtime.driver.call(
        Request::Containers {
            names: vec![name.to_owned()],
        },
        DEADLINE,
    )?;
    let container = found.remove(name).with_context(|| {
        format!(
            "The box {on_box}'s Vendetta has no machine {name}: see its vendetta machine status"
        )
    })?;
    let clone = container
        .labels
        .get(LABEL_CLONE)
        .map(PathBuf::from)
        .filter(|clone| clone.is_absolute())
        .with_context(|| format!("The box {on_box} did not say where {name}'s clone is"))?;
    projects::update(&state, |projects| {
        ensure!(
            !projects.contains_key(name),
            "{name} is already a container project here"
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
                on_box: Some(on_box.to_owned()),
                tags: Vec::new(),
                clone: Some(clone),
            },
        );
        Ok(())
    })?;
    println!("Attached {name} on the box {on_box}: its agents show here once your worker links it");
    Ok(())
}

/// `vendetta machine detach NAME`: forgets an attached machine here.
pub fn detach(name: &str) -> Result<()> {
    let state = vendetta_protocol::state_directory();
    projects::update(&state, |projects| {
        match projects.get(name) {
            Some(entry) if entry.origin == Origin::Attached => {}
            Some(_) => bail!(
                "{name} is this Vendetta's own container project: vendetta machine project remove {name}"
            ),
            None => bail!("{name} is not an attached machine"),
        }
        projects.remove(name);
        Ok(())
    })?;
    // Only this side's files of it: nothing on its box.
    let directory = state.join("machines").join(name);
    if directory.is_dir() {
        std::fs::remove_dir_all(&directory)
            .with_context(|| format!("Removing {}", directory.display()))?;
    }
    println!("Detached {name}; it runs on as its box's");
    Ok(())
}
