//! A host's runtime, reached over SSH with the owner's agent, keys, and
//! known hosts: nothing is written to `~/.ssh`, an unknown or changed host
//! key is refused, and one master connection per host is kept under the
//! runtime folder, so each call costs a round trip, not a handshake.

use crate::{Call, Request};
use anyhow::{Context, Error, Result, anyhow, ensure};
use serde::Deserialize;
use std::{
    fs::File,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

/// A host's `[hosts.NAME]`, as the core passes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The SSH destination: `user@host`, or a host from `ssh_config`.
    pub ssh: String,
    /// `docker` or `podman` on the host.
    #[serde(default = "podman")]
    pub runtime: String,
    /// The runtime's program on the host, else found on its `PATH`.
    #[serde(default)]
    pub runtime_path: Option<String>,
    /// An SSH config file of the owner's, read in place of `~/.ssh/config`.
    #[serde(default)]
    pub ssh_config: Option<PathBuf>,
    /// The host runs its own Vendetta, whose sandboxes are attached to.
    #[serde(default)]
    pub vendetta: bool,
    /// Its `vendetta` there, else found on its `PATH`.
    #[serde(default)]
    pub vendetta_path: Option<String>,
}

fn podman() -> String {
    "podman".into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ssh {
    pub destination: String,
    pub config: Option<PathBuf>,
    /// The folder of master connections' sockets, when there is one.
    pub control: Option<PathBuf>,
}

impl Ssh {
    pub fn new(settings: &Settings) -> Result<Self> {
        ensure!(
            !settings.ssh.is_empty() && !settings.ssh.starts_with('-'),
            "A host's ssh must be a destination such as user@host"
        );
        Ok(Self {
            destination: settings.ssh.clone(),
            config: settings.ssh_config.clone(),
            control: control_folder(),
        })
    }

    /// The host of `settings`, its master connection open if `call` asks the host
    /// anything.
    pub fn open(settings: &Settings, call: &Call) -> Result<Self> {
        let ssh = Self::new(settings)?;
        let here = matches!(
            call.request,
            Request::Setup { .. }
                | Request::ImageUser
                | Request::Endpoint
                | Request::BuildCommand { .. }
        );
        if !here {
            ssh.connect(call.deadline())?;
        }
        Ok(ssh)
    }

    /// Opens the master connection unless it is open. It is no client's, as with
    /// `ControlMaster=auto` it is the first one's: ending that one, by its limit
    /// or with its pane, would end the process it reaches the host through (a
    /// `ProxyCommand`, a jump host), and so every other client. It has a session
    /// of its own, and lasts, as nothing here is its owner. Without it a client
    /// still reaches the host, by a connection of its own.
    fn connect(&self, deadline: Duration) -> Result<()> {
        let Some(control) = &self.control else {
            return Ok(());
        };
        // Held while another call opens one, for as long as its host may not answer.
        let Ok(lock) = File::open(control) else {
            return Ok(());
        };
        if lock.try_lock().is_err() {
            return Ok(());
        }
        let ends = Instant::now() + deadline;
        let check = crate::bounded(self.ssh(&["-O", "check"]), deadline).context("ssh")?;
        if check.success() {
            return Ok(());
        }
        // A file, not a pipe: a `ProxyCommand` may hold it open for as long as it runs.
        let said = control.join("opening");
        let _ = std::fs::remove_file(&said);
        let mut open = self.ssh(&["-N", "-o", "ControlMaster=auto", "-o", "ControlPersist=120"]);
        // It holds the lock too, until it goes to the background: should this process be
        // killed meanwhile, no other opens a second one beside it.
        open.stdin(lock.try_clone().context("The SSH connection's folder")?)
            .stdout(Stdio::null())
            .stderr(File::create_new(&said).context("The SSH connection's folder")?);
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            open.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        // It ends, a copy of it in the background, once it is connected.
        let mut open = LastingChild::spawn(&mut open).context("Run ssh")?;
        let Some(status) = open.wait_until(ends)? else {
            return Err(self.unreached("no answer in time"));
        };
        let said = std::fs::read_to_string(&said).unwrap_or_default();
        let said = said.trim().lines().last().unwrap_or("ssh did not say why");
        // Its socket's path is too long here: clients go without.
        if status.success() || said.starts_with("unix_listener:") {
            return Ok(());
        }
        Err(self.unreached(said))
    }

    fn unreached(&self, said: &str) -> Error {
        anyhow!(
            "The host {} cannot be reached over SSH: {}",
            self.destination,
            said.trim_start_matches("ssh: ")
        )
    }

    /// `ssh` itself with `arguments`, which go before the options they override,
    /// and no command for the host.
    fn ssh(&self, arguments: &[&str]) -> Command {
        let mut command = vendetta_instance::command("ssh");
        command.args(arguments).args(self.options());
        command.args(["--", &self.destination]);
        command
    }

    fn options(&self) -> Vec<String> {
        let mut options = Vec::new();
        if let Some(config) = &self.config {
            options.extend(["-F".to_owned(), config.display().to_string()]);
        }
        for option in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=4",
            "ConnectTimeout=10",
            "ControlMaster=no",
        ] {
            options.extend(["-o".to_owned(), option.to_owned()]);
        }
        if let Some(control) = &self.control {
            options.extend([
                "-o".to_owned(),
                format!("ControlPath={}/%C", control.display()),
            ]);
        }
        options
    }

    /// The whole argv that runs `program arguments` on the host, with a
    /// terminal or as a binary-safe pipe.
    pub fn argv(&self, program: &Path, arguments: &[String], terminal: bool) -> Vec<String> {
        let mut argv = vec!["ssh".to_owned()];
        argv.extend(self.options());
        argv.push(if terminal { "-t" } else { "-T" }.to_owned());
        argv.extend(["--".to_owned(), self.destination.clone()]);
        argv.push(quote(&program.display().to_string()));
        argv.extend(arguments.iter().map(|argument| quote(argument)));
        argv
    }

    pub fn command(&self, program: &Path, arguments: &[String]) -> Command {
        let argv = self.argv(program, arguments, false);
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        command
    }
}

/// `vendetta/ssh` in the runtime folder (`$XDG_RUNTIME_DIR`; on macOS the
/// state root), made private: never `~/.ssh`.
fn control_folder() -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let folder = vendetta_protocol_rt::runtime_directory()?.join("vendetta/ssh");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .ok()?;
    Some(folder)
}

/// Fails, naming the host, when SSH itself could not reach it: ssh exits 255
/// then, and says why on its last line.
pub fn reached(ssh: &Ssh, ran: &crate::Ran) -> Result<()> {
    let said = ran.stderr.trim().lines().last().unwrap_or_default();
    let unreached = said.starts_with("ssh:")
        || said.contains("Permission denied (")
        || said.contains("Host key verification failed");
    if ran.code == 255 && unreached {
        return Err(ssh.unreached(said));
    }
    Ok(())
}

/// One word for the host's shell: as it is when nothing in it is special, so
/// a pane's argv still names its container and tag plainly.
pub fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_only_when_the_shell_would_read_them() {
        assert_eq!(quote("vendetta-groceries"), "vendetta-groceries");
        assert_eq!(
            quote("--env=VENDETTA_ATTACH=12-34"),
            "--env=VENDETTA_ATTACH=12-34"
        );
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("$(rm -rf /)"), "'$(rm -rf /)'");
    }

    #[test]
    fn a_host_is_reached_with_known_hosts_only_and_nothing_written() {
        let ssh = Ssh {
            destination: "me@lab".into(),
            config: Some("/c/ssh_config".into()),
            control: None,
        };
        let argv = ssh.argv(Path::new("podman"), &["ps".into()], true);
        assert_eq!(&argv[..3], ["ssh", "-F", "/c/ssh_config"]);
        for option in [
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "BatchMode=yes",
            "ControlMaster=no",
        ] {
            assert!(argv.contains(&option.to_owned()), "{option}");
        }
        assert_eq!(
            argv[argv.len() - 5..],
            ["-t", "--", "me@lab", "podman", "ps"]
        );
        assert!(
            Ssh::new(&Settings {
                ssh: "-oProxyCommand=x".into(),
                runtime: "podman".into(),
                runtime_path: None,
                ssh_config: None,
                vendetta: false,
                vendetta_path: None,
            })
            .is_err()
        );
    }

    /// A stand-in `ssh` in `folder`, which notes each run and stays in the background
    /// once it "connected", as a `ProxyCommand` does. To the host `slow` it connects
    /// once there is a file `go`.
    fn stand_in(folder: &Path) {
        let r = folder.display();
        let script = format!(
            r#"#!/bin/sh
echo "$*" >>{r}/runs
case " $* " in
*" -O check "*) [ -e {r}/open ]; exit ;;
*" down "*) echo "Connection closed by UNKNOWN port 65535" >&2; exit 255 ;;
*" long "*) echo "unix_listener: path too long for Unix domain socket" >&2; exit 255 ;;
*" slow "*) while [ -e {r}/runs ] && [ ! -e {r}/go ]; do sleep 0.05; done; exit ;;
esac
ps -o pgid= -p $$ >{r}/group
echo $$ >{r}/pid
: >{r}/open
while [ -e {r}/open ]; do sleep 0.05; done &
"#
        );
        // Written by another process: one started here meanwhile would hold it open, and it busy.
        let written = vendetta_instance::command("/bin/sh")
            .args(["-c", "printf %s \"$1\" >\"$2\" && chmod 755 \"$2\"", "sh"])
            .arg(&script)
            .arg(folder.join("ssh"))
            .status();
        assert!(written.unwrap().success());
        std::fs::create_dir(folder.join("control")).unwrap();
    }

    fn standing_in(folder: &Path, destination: &str) -> Ssh {
        Ssh {
            destination: destination.into(),
            config: None,
            control: Some(folder.join("control")),
        }
    }

    const LIMIT: Duration = Duration::from_secs(20);

    fn path_with(folder: &Path) -> String {
        format!("{}:/usr/bin:/bin", folder.display())
    }

    /// The runs of the stand-in that opened a connection.
    fn openings(folder: &Path) -> Vec<String> {
        let runs = std::fs::read_to_string(folder.join("runs")).unwrap_or_default();
        let opening = runs.lines().filter(|run| run.starts_with("-N "));
        opening.map(str::to_owned).collect()
    }

    #[test]
    fn the_master_connection_is_nobodys_and_opened_once() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        stand_in(folder);
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        let instance = vendetta_instance::Instance::new("ssh");
        instance.set_var("PATH", path_with(folder));
        instance.run(|| {
            let down = standing_in(folder, "down").connect(LIMIT).unwrap_err();
            assert_eq!(
                down.to_string(),
                "The host down cannot be reached over SSH: Connection closed by UNKNOWN port 65535"
            );
            // A client alone may still reach it.
            standing_in(folder, "long").connect(LIMIT).unwrap();

            // It comes back though what stays holds its stderr.
            standing_in(folder, "lab").connect(LIMIT).unwrap();
            assert_eq!(read("group").trim(), read("pid").trim());
            standing_in(folder, "lab").connect(LIMIT).unwrap();
        });
        let openings = openings(folder);
        assert_eq!(openings.len(), 3, "{openings:?}");
        // ssh takes an option's first value.
        let first = |run: &String| run.starts_with("-N -o ControlMaster=auto ");
        assert!(openings.iter().all(first), "{openings:?}");
    }

    /// A provisioner that opens a connection: a copy of this test binary, which runs only this.
    #[test]
    #[ignore = "run by a_killed_opener_leaves_no_room_for_a_second"]
    fn an_opener_to_kill() {
        if let Some(folder) = vendetta_instance::var_os("VENDETTA_TEST_SSH") {
            let _ = standing_in(Path::new(&folder), "slow").connect(LIMIT);
        }
    }

    #[test]
    fn a_killed_opener_leaves_no_room_for_a_second() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        stand_in(folder);
        let mut opener = vendetta_instance::command(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "ssh::tests::an_opener_to_kill"])
            .env("VENDETTA_TEST_SSH", folder)
            .env("PATH", path_with(folder))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + LIMIT;
        while openings(folder).is_empty() {
            assert!(Instant::now() < until, "it never opened one");
            std::thread::sleep(Duration::from_millis(5));
        }
        opener.kill().unwrap();
        opener.wait().unwrap();

        // The next one goes without, at once, while that one still connects.
        let instance = vendetta_instance::Instance::new("ssh");
        instance.set_var("PATH", path_with(folder));
        instance.run(|| standing_in(folder, "slow").connect(LIMIT).unwrap());
        assert_eq!(openings(folder).len(), 1);

        std::fs::write(folder.join("go"), "").unwrap();
        let control = File::open(folder.join("control")).unwrap();
        while control.try_lock().is_err() {
            assert!(Instant::now() < until, "the lock is held for ever");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn ran(code: i32, stderr: &str) -> crate::Ran {
        crate::Ran {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn an_unreached_host_is_named() {
        let ssh = Ssh {
            destination: "lab".into(),
            config: None,
            control: None,
        };
        let error = reached(
            &ssh,
            &ran(
                255,
                "ssh: connect to host 10.0.0.2 port 22: Connection refused\n",
            ),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(
            error,
            "The host lab cannot be reached over SSH: connect to host 10.0.0.2 port 22: Connection refused"
        );
        assert!(reached(&ssh, &ran(255, "Host key verification failed.\n")).is_err());
        // The runtime's own failures, and a command's 255 inside, pass through.
        assert!(reached(&ssh, &ran(125, "Error: no such container\n")).is_ok());
        assert!(reached(&ssh, &ran(255, "exited\n")).is_ok());
    }
}
