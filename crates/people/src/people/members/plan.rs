//! Observation, step planning, systemd unit templates, and step runner for `vendetta people`.

use super::registry::{Instance, State, Store};
use super::system::{self, Cmd, System, Wait};
use super::{Admin, has_master, master_listed, master_live, root_of};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const FIRST_PORT: u16 = 8744;
/// Podman's unit that starts `unless-stopped` containers after a reboot.
const RESTART_UNIT: &str = "podman-restart.service";

/// Podman's boot unit, which starts people's sandboxes again after a
/// reboot, made to give each conmon a scope of its own.
pub(super) const RESTART_DROP_IN: &str = "podman-restart.service.d/vendetta-scopes.conf";

/// Run from a service (`INVOCATION_ID` set), Podman leaves each container's
/// conmon in it: when this oneshot fails, as when one container does not
/// start, or stops, systemd kills every sandbox's conmon with it and their
/// containers are left "running" with no process.
const RESTART_SCOPES: &str = "\
# Written by Vendetta: each container's conmon in a scope of its own, never this unit.
[Service]
ExecStart=
ExecStart=/usr/bin/env -u INVOCATION_ID podman $LOGGING start --all --filter should-start-on-boot=true
";

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Status {
    Done,
    Todo,
    Blocked(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Internal {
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
pub(super) struct Step {
    pub(super) name: &'static str,
    pub(super) status: Status,
    pub(super) cmds: Vec<Cmd>,
    pub(super) internal: Option<Internal>,
}

impl Step {
    pub(super) fn new(name: &'static str, status: Status, cmds: Vec<Cmd>) -> Step {
        Step {
            name,
            status,
            cmds,
            internal: None,
        }
    }

    pub(super) fn internal(mut self, internal: Internal) -> Step {
        self.internal = Some(internal);
        self
    }
}

/// Everything a plan is made from, observed at once.
#[derive(Debug, Default)]
pub(super) struct Seen {
    pub(super) entry: Option<Instance>,
    /// Their template units are this install's, and the manager knows them.
    pub(super) units: bool,
    /// Their folder and config are what the admin decides now.
    pub(super) folder: bool,
    pub(super) active: bool,
    pub(super) enabled: bool,
    pub(super) endpoint: bool,
    /// The Tailscale plugin's status, while it runs: it serves the ports.
    /// Without it, nothing here serves them beyond this host.
    pub(super) tailnet: Option<serde_json::Value>,
    /// Their sandbox projects.
    pub(super) sandboxes: Vec<String>,
    /// Their Chats sandbox project exists.
    pub(super) chats: bool,
    /// Their worker lists the Master's conversation.
    pub(super) master_agent: bool,
    /// Their worker lists the Master running.
    pub(super) master_live: bool,
    /// People's sandbox image is this install's, in Podman.
    pub(super) image: bool,
    pub(super) targets: bool,
    pub(super) root: bool,
    pub(super) archive_exists: bool,
}

/// The template units of people's workers: what the admin's user manager
/// runs for each person.
pub(super) fn unit_texts() -> Result<Vec<(String, String)>> {
    let exe = crate::people::sandboxes::cli::installed_exe()?;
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
        (RESTART_DROP_IN.into(), RESTART_SCOPES.into()),
    ])
}

/// The admin's user units folder.
fn units_folder() -> PathBuf {
    vendetta_protocol_rt::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").unwrap_or_default())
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

pub(super) fn write_units() -> Result<()> {
    for (name, text) in unit_texts()? {
        vendetta_base::files::write_replacing(&units_folder().join(name), &text, 0o644)?;
    }
    Ok(())
}

pub(super) fn observe(
    system: &System,
    store: &Store,
    admin: &Admin,
    name: &str,
    port: Option<u16>,
    archive: Option<&Path>,
) -> Result<Seen> {
    let entry = store.load()?.get(name).cloned();
    let tailnet = crate::people::tailnet::read();
    let layout = super::Layout::of(name)?;
    let units = system::units(name);
    let folder = entry.as_ref().is_some_and(|entry| {
        super::setup::person_current(&layout.person(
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
pub(super) struct Plan<'a> {
    pub(super) name: &'a str,
    pub(super) port: u16,
    pub(super) no_pair: bool,
    pub(super) master: bool,
    /// Their Master was off and is on now: an update makes one again.
    pub(super) master_back: bool,
    pub(super) keep_state: Option<PathBuf>,
    pub(super) podman: PathBuf,
}

impl Plan<'_> {
    fn units(&self, seen: &Seen) -> Step {
        Step::new(
            "units",
            done_if(seen.units),
            vec![
                Cmd::Note(format!(
                    "write {}/vendetta-person-{{schedule,notify}}@.service and {RESTART_DROP_IN}",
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
    /// whatever runtime the admin's own sandboxes use. Getting it checks it:
    /// a look at it that fails later, on a busy runtime, does not undo that.
    fn image(&self, seen: &Seen, ran: &HashSet<&str>) -> Step {
        // Only for someone who has or gets a sandbox: their Master's, or one of theirs.
        let needed = self.master || !seen.sandboxes.is_empty();
        Step::new(
            "image",
            done_if(seen.image || !needed || ran.contains("image")),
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

    pub(super) fn add(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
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
            self.image(seen, ran),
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

    pub(super) fn update(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
        let mut restart = vec!["restart".to_owned()];
        restart.extend(system::units(self.name));
        let mut steps = vec![
            self.image(seen, ran),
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

    pub(super) fn remove(&self, seen: &Seen, ran: &HashSet<&str>) -> Vec<Step> {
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

/// Where a kept folder's sandbox volumes are exported: beside it.
pub(super) fn volumes_folder(archive: &Path) -> PathBuf {
    let mut name = archive.file_name().unwrap_or_default().to_owned();
    name.push(".volumes");
    archive.with_file_name(name)
}

/// A person's sandbox's volumes, as their worker names them.
pub(super) fn volumes(name: &str, sandbox: &str) -> Vec<String> {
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
pub(super) fn choose_port(
    requested: Option<u16>,
    recorded: Option<u16>,
    taken: &HashSet<u16>,
) -> Result<u16> {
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
pub(super) fn drive(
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

pub(super) fn print_plan(name: &str, steps: &[Step]) {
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
