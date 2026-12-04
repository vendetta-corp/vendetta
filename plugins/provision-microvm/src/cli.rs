//! The plugin's own commands beside `call` and `host`: `exec`, the argv of
//! every `exec_command` (the link, attach panes, shells, copies), and `boot`,
//! what a VM's unit runs.

use crate::machine::{self, Machine};
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};
use vendetta_vm::{
    guest::{self, Dial, Hello, Tty},
    layout::Layout,
};

/// How long passt has to bind its socket.
const PASST_READY: Duration = Duration::from_secs(10);

/// `exec --dir DIR NAME [--user U] [--workdir W] [--env K=V]… [--tty] -- ARGV`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exec {
    pub dir: PathBuf,
    pub name: String,
    pub user: Option<String>,
    pub workdir: Option<String>,
    pub env: Vec<(String, String)>,
    /// On a terminal, `env` its variables.
    pub tty: bool,
    pub command: Vec<String>,
}

impl Exec {
    pub fn parse(arguments: &[String]) -> Result<Self> {
        let mut exec = Exec {
            dir: PathBuf::new(),
            name: String::new(),
            user: None,
            workdir: None,
            env: Vec::new(),
            tty: false,
            command: Vec::new(),
        };
        let mut rest = arguments.iter();
        let value = |rest: &mut std::slice::Iter<String>, flag: &str| {
            rest.next()
                .cloned()
                .with_context(|| format!("{flag} needs a value"))
        };
        while let Some(argument) = rest.next() {
            match argument.as_str() {
                "--dir" => exec.dir = PathBuf::from(value(&mut rest, "--dir")?),
                "--user" => exec.user = Some(value(&mut rest, "--user")?),
                "--workdir" => exec.workdir = Some(value(&mut rest, "--workdir")?),
                "--env" => {
                    let pair = value(&mut rest, "--env")?;
                    let (key, value) = pair.split_once('=').context("--env takes NAME=VALUE")?;
                    exec.env.push((key.to_owned(), value.to_owned()));
                }
                "--tty" => exec.tty = true,
                "--" => {
                    exec.command = rest.cloned().collect();
                    break;
                }
                flag if flag.starts_with('-') => bail!("Unknown option {flag}"),
                name => {
                    ensure!(exec.name.is_empty(), "One VM name, not {name:?} too");
                    exec.name = name.to_owned();
                }
            }
        }
        ensure!(!exec.dir.as_os_str().is_empty(), "--dir is missing");
        ensure!(!exec.name.is_empty(), "The VM's name is missing");
        ensure!(!exec.command.is_empty(), "The command is missing");
        Ok(exec)
    }

    pub fn argv(&self, this: &Path) -> Vec<String> {
        let mut argv = vec![
            this.display().to_string(),
            "exec".into(),
            "--dir".into(),
            self.dir.display().to_string(),
            self.name.clone(),
        ];
        if let Some(user) = &self.user {
            argv.extend(["--user".into(), user.clone()]);
        }
        if let Some(workdir) = &self.workdir {
            argv.extend(["--workdir".into(), workdir.clone()]);
        }
        if self.tty {
            argv.push("--tty".into());
        }
        for (key, value) in &self.env {
            // One argument per pair: the core finds a sandbox's panes by it.
            argv.extend(["--env".into(), format!("{key}={value}")]);
        }
        argv.push("--".into());
        argv.extend(self.command.iter().cloned());
        argv
    }

    /// The guest agent's hello for this command.
    pub fn hello(&self, token: &str) -> Hello {
        let tty = self.tty.then(|| {
            let (rows, cols) = terminal_size();
            Tty {
                env: self.env.clone(),
                rows,
                cols,
            }
        });
        Hello {
            token: token.to_owned(),
            user: self.user.clone(),
            workdir: self.workdir.clone(),
            env: if self.tty {
                Vec::new()
            } else {
                self.env.clone()
            },
            command: self.command.clone(),
            tty,
        }
    }

    fn run(&self) -> Result<i32> {
        let layout = Layout::new(&self.dir);
        let machine = Machine::read(&layout, machine::valid_name(&self.name)?)?;
        guest::exec(
            &Dial::Hybrid {
                socket: machine.vsock(),
            },
            &self.hello(&machine.seed.token),
        )
    }
}

/// This process's terminal's rows and columns, 24 by 80 without one.
fn terminal_size() -> (u16, u16) {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        // SAFETY: TIOCGWINSZ writes one winsize into `size`, which outlives the call.
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) } == 0 && size.ws_row > 0 {
            return (size.ws_row, size.ws_col);
        }
    }
    (24, 80)
}

/// `exec …`: the command's exit code, 125 when it could not run.
pub fn exec(arguments: &[String]) -> i32 {
    match Exec::parse(arguments).and_then(|exec| exec.run()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("vendetta-provision-microvm exec: {error:#}");
            125
        }
    }
}

/// `boot --dir DIR NAME`: what `vendetta-microvm@NAME.service` runs. passt
/// first, then the VMM once passt's socket is there; it exits with the VMM,
/// taking passt with it, so the unit restarts both on a crash and neither
/// when the guest powers off.
pub fn boot(arguments: &[String]) -> i32 {
    match boot_args(arguments).and_then(|(dir, name)| run_boot(&dir, &name)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("vendetta-provision-microvm boot: {error:#}");
            1
        }
    }
}

fn boot_args(arguments: &[String]) -> Result<(PathBuf, String)> {
    match arguments {
        [flag, dir, name] if flag == "--dir" => Ok((PathBuf::from(dir), name.clone())),
        _ => bail!("Usage: vendetta-provision-microvm boot --dir DIR NAME"),
    }
}

fn run_boot(dir: &Path, name: &str) -> Result<i32> {
    let layout = Layout::new(dir);
    let machine = Machine::read(&layout, machine::valid_name(name)?)?;
    let (hypervisor, passt) = programs(&machine);
    machine::prepare_runtime(&machine)?;
    let mut passt = if machine.network {
        Some(
            Command::new(&passt)
                .args(["--vhost-user", "--foreground", "--quiet", "--socket"])
                .arg(machine.passt_socket())
                .spawn()
                .context("Start passt")?,
        )
    } else {
        None
    };
    if let Some(passt) = passt.as_mut() {
        let ready = Instant::now() + PASST_READY;
        while !machine.passt_socket().exists() {
            if let Some(status) = passt.try_wait()? {
                bail!("passt exited before it was ready ({status})");
            }
            if Instant::now() > ready {
                stop(passt);
                bail!("passt was not ready within {PASST_READY:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let hypervisor = Command::new(&hypervisor)
        .args(machine.hypervisor_args())
        .status();
    if let Some(passt) = passt.as_mut() {
        stop(passt);
    }
    let status = hypervisor.context("Run cloud-hypervisor")?;
    Ok(status.code().unwrap_or_else(|| {
        use std::os::unix::process::ExitStatusExt;
        128 + status.signal().unwrap_or(0)
    }))
}

/// The VMM and passt `boot` runs: the record's, else `PATH`'s.
pub fn programs(machine: &Machine) -> (PathBuf, PathBuf) {
    let found = || crate::Tools::find(&Default::default());
    (
        machine
            .hypervisor
            .clone()
            .unwrap_or_else(|| found().hypervisor),
        machine.passt.clone().unwrap_or_else(|| found().passt),
    )
}

fn stop(child: &mut Child) {
    // SAFETY: kill reads no memory; the pid is our own child's.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let _ = child.wait();
}
