//! `vendetta-provision-vm exec NAME --dir DIR --connect URI [--user U]
//! [--workdir W] [--env K=V]… [--tty] -- ARGV`: a command in VM `NAME`
//! through its guest agent over kernel vsock, joined to this process's stdio.
//! The argv every `exec_command` gives, and what `exec` and `run_once` run.

use crate::{record::Record, virsh::Virsh};
use anyhow::{Context, Result, bail, ensure};
use std::{path::PathBuf, time::Duration};
use vendetta_vm::{
    guest::{self, Dial, Hello, Tty},
    layout::Layout,
};

/// What `exec` exits with when the command never ran (as `ssh` does).
pub const UNREACHABLE: i32 = 255;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub name: String,
    pub dir: PathBuf,
    pub connect: String,
    pub user: Option<String>,
    pub workdir: Option<String>,
    pub env: Vec<(String, String)>,
    pub tty: bool,
    pub command: Vec<String>,
}

impl Args {
    pub fn parse(arguments: &[String]) -> Result<Self> {
        let (name, mut rest) = arguments.split_first().context("No VM named")?;
        ensure!(!name.starts_with('-'), "No VM named");
        let mut args = Self {
            name: name.clone(),
            ..Self::default()
        };
        loop {
            let Some((flag, after)) = rest.split_first() else {
                bail!("No command after --");
            };
            if flag == "--" {
                args.command = after.to_vec();
                break;
            }
            if flag == "--tty" {
                args.tty = true;
                rest = after;
                continue;
            }
            let (value, after) = after
                .split_first()
                .with_context(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--dir" => args.dir = PathBuf::from(value),
                "--connect" => args.connect = value.clone(),
                "--user" => args.user = Some(value.clone()),
                "--workdir" => args.workdir = Some(value.clone()),
                "--env" => {
                    let (key, value) = value
                        .split_once('=')
                        .with_context(|| format!("--env {value}: not NAME=VALUE"))?;
                    args.env.push((key.into(), value.into()));
                }
                other => bail!("Unknown option {other}"),
            }
            rest = after;
        }
        ensure!(!args.command.is_empty(), "No command after --");
        ensure!(!args.dir.as_os_str().is_empty(), "No --dir");
        ensure!(!args.connect.is_empty(), "No --connect");
        Ok(args)
    }

    /// This argv, after the program's own path.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec![
            "exec".to_owned(),
            self.name.clone(),
            "--dir".into(),
            self.dir.display().to_string(),
            "--connect".into(),
            self.connect.clone(),
        ];
        for (flag, value) in [("--user", &self.user), ("--workdir", &self.workdir)] {
            if let Some(value) = value {
                argv.extend([flag.to_owned(), value.clone()]);
            }
        }
        if self.tty {
            argv.push("--tty".into());
        }
        for (key, value) in &self.env {
            argv.extend(["--env".to_owned(), format!("{key}={value}")]);
        }
        argv.push("--".into());
        argv.extend(self.command.iter().cloned());
        argv
    }

    pub fn hello(&self, token: &str) -> Hello {
        let tty = self.tty.then(|| {
            let (rows, cols) = size();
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
}

/// The CID libvirt gave running VM `name`.
pub fn cid(virsh: &Virsh, name: &str) -> Result<u32> {
    let xml = virsh.dumpxml(name, Duration::from_secs(10))?;
    crate::domain::cid(&xml).with_context(|| format!("{name} is not running"))
}

/// Runs `exec`'s arguments; its exit code.
pub fn main(arguments: &[String]) -> i32 {
    match run(arguments) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("vendetta-provision-vm exec: {error:#}");
            UNREACHABLE
        }
    }
}

fn run(arguments: &[String]) -> Result<i32> {
    let args = Args::parse(arguments)?;
    let layout = Layout::new(&args.dir);
    let record =
        Record::read(&layout, &args.name)?.with_context(|| format!("No VM {} here", args.name))?;
    let virsh = Virsh::new(&args.connect)?;
    let cid = cid(&virsh, &args.name)?;
    guest::exec(&Dial::Kernel { cid }, &args.hello(record.token()))
}

/// This terminal's rows and columns, 24 × 80 without one.
fn size() -> (u16, u16) {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ writes one winsize into `size`, which outlives the call.
    let read = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut size) } == 0;
    if read && size.ws_row > 0 && size.ws_col > 0 {
        (size.ws_row, size.ws_col)
    } else {
        (24, 80)
    }
}
