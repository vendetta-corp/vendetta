//! A host that runs its own Vendetta (`vendetta = true`): its sandboxes are
//! attached to, never made. Each call asks the host's Vendetta over SSH
//! (`vendetta sandbox attached …`, `start`, `stop`), which acts on its own
//! sandboxes through its own provisioner; the host decides what a name is.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_provision::{
    Argv, Container, Description, Endpoint, Ran, Request, bounded,
    ended::Ended,
    ssh::{self, Ssh},
    strings,
};

pub struct Attached {
    pub ssh: Ssh,
    pub vendetta: String,
}

impl Attached {
    pub fn new(settings: &ssh::Settings) -> Result<Self> {
        Ok(Self {
            ssh: Ssh::new(settings)?,
            vendetta: settings
                .vendetta_path
                .clone()
                .unwrap_or_else(|| "vendetta".into()),
        })
    }

    fn argv(&self, arguments: &[String], terminal: bool) -> Vec<String> {
        self.ssh
            .argv(Path::new(&self.vendetta), arguments, terminal)
    }

    fn run(&self, arguments: &[String], deadline: Duration) -> Result<Ran> {
        let argv = self.argv(arguments, false);
        let mut command = std::process::Command::new(&argv[0]);
        command.args(&argv[1..]);
        let ran = bounded(command, deadline).context("ssh")?;
        ssh::reached(&self.ssh, &ran)?;
        Ok(ran)
    }

    fn checked(&self, arguments: &[String], what: &str, deadline: Duration) -> Result<String> {
        let ran = self.run(arguments, deadline)?;
        let said = ran.stderr.trim().lines().last().unwrap_or_default();
        ensure!(
            ran.success(),
            "{what} on the host {}: {}",
            self.ssh.destination,
            said.trim_start_matches("Error: ")
        );
        Ok(ran.stdout)
    }

    pub fn call(&self, request: Request, deadline: Duration) -> Result<Value> {
        Ok(match request {
            // The host's Vendetta has made what its sandboxes need.
            Request::Setup { .. } => Value::Null,
            Request::Describe => {
                let out = self.checked(
                    &strings(&["sandbox", "attached", "describe"]),
                    "Asking what its sandboxes run",
                    deadline,
                )?;
                json!(serde_json::from_str::<Description>(&out).context("The host's describe")?)
            }
            Request::Containers { names } => {
                let mut arguments = strings(&["sandbox", "attached", "containers", "--"]);
                arguments.extend(names);
                let out = self.checked(&arguments, "Asking for its sandboxes", deadline)?;
                json!(
                    serde_json::from_str::<BTreeMap<String, Container>>(&out)
                        .context("The host's sandboxes")?
                )
            }
            Request::Start { name } => {
                self.checked(
                    &strings(&["sandbox", "start", "--", &name]),
                    "Starting",
                    deadline,
                )?;
                Value::Null
            }
            Request::Stop { name } => {
                self.checked(
                    &strings(&["sandbox", "stop", "--", &name]),
                    "Stopping",
                    deadline,
                )?;
                Value::Null
            }
            Request::Exec {
                name,
                user,
                workdir,
                command,
            } => {
                let ended = Ended::new();
                let arguments = exec_arguments(
                    &name,
                    user.as_deref(),
                    workdir.as_deref(),
                    None,
                    false,
                    &ended.wrap(&command),
                );
                json!(ended.read(self.run(&arguments, deadline)?)?)
            }
            Request::ExecCommand {
                name,
                user,
                workdir,
                command,
                terminal,
                long_lived,
            } => {
                let env = terminal.as_ref().map(|terminal| terminal.env.as_slice());
                let arguments = exec_arguments(
                    &name,
                    user.as_deref(),
                    workdir.as_deref(),
                    env,
                    long_lived,
                    &command,
                );
                json!(Argv {
                    argv: self.argv(&arguments, terminal.is_some())
                })
            }
            Request::Endpoint => json!(Endpoint { socket: None }),
            Request::Stats { running, sized } => {
                let mut arguments = strings(&["sandbox", "attached", "stats"]);
                for name in sized {
                    arguments.extend(["--sized".to_owned(), name]);
                }
                arguments.push("--".into());
                arguments.extend(running);
                let out =
                    self.checked(&arguments, "Asking for its sandboxes' figures", deadline)?;
                json!(
                    serde_json::from_str::<BTreeMap<String, vendetta_provision::Stats>>(&out)
                        .context("The host's figures")?
                )
            }
            other => bail!(
                "{}: the host's own Vendetta makes and changes its sandboxes; this host only attaches to them",
                other.method()
            ),
        })
    }
}

/// `vendetta sandbox attached exec`'s arguments on the host: the sandbox's
/// name one argument, and each terminal variable one ending `NAME=VALUE`, as
/// the core finds an attach pane's.
pub fn exec_arguments(
    name: &str,
    user: Option<&str>,
    workdir: Option<&Path>,
    terminal: Option<&[(String, String)]>,
    long_lived: bool,
    command: &[String],
) -> Vec<String> {
    let mut arguments = strings(&["sandbox", "attached", "exec"]);
    if let Some(env) = terminal {
        arguments.push("--terminal".into());
        arguments.extend(
            env.iter()
                .map(|(name, value)| format!("--env={name}={value}")),
        );
    }
    if long_lived {
        arguments.push("--long-lived".into());
    }
    if let Some(user) = user {
        arguments.push(format!("--user={user}"));
    }
    if let Some(workdir) = workdir.map(PathBuf::from) {
        arguments.push(format!("--workdir={}", workdir.display()));
    }
    // A sandbox's name never starts with '-'; the command follows `--`.
    arguments.extend([name.into(), "--".into()]);
    arguments.extend(command.iter().cloned());
    arguments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab() -> Attached {
        Attached {
            ssh: Ssh {
                destination: "me@lab".into(),
                config: None,
                control: None,
            },
            vendetta: "/opt/v/vendetta".into(),
        }
    }

    #[test]
    fn a_pane_on_an_attached_sandbox_names_it_and_its_tag() {
        let request = Request::ExecCommand {
            name: "groceries".into(),
            user: None,
            workdir: None,
            command: strings(&["/usr/bin/tmux", "attach-session"]),
            terminal: Some(vendetta_provision::Terminal {
                env: vec![("VENDETTA_ATTACH".into(), "12-34".into())],
            }),
            long_lived: false,
        };
        let argv: Argv =
            serde_json::from_value(lab().call(request, Duration::from_secs(1)).unwrap()).unwrap();
        let at = argv.argv.iter().position(|word| word == "me@lab").unwrap();
        assert_eq!(argv.argv[at - 2], "-t");
        assert_eq!(
            argv.argv[at + 1..],
            [
                "/opt/v/vendetta",
                "sandbox",
                "attached",
                "exec",
                "--terminal",
                "--env=VENDETTA_ATTACH=12-34",
                "groceries",
                "--",
                "/usr/bin/tmux",
                "attach-session"
            ]
        );
    }

    #[test]
    fn nothing_is_made_or_removed_on_an_attached_host() {
        for request in [
            Request::Remove {
                name: "groceries".into(),
                force: true,
            },
            Request::VolumeRemove {
                name: "groceries-state".into(),
            },
            Request::Images,
            Request::LoadCommand,
        ] {
            let error = lab()
                .call(request, Duration::from_secs(1))
                .unwrap_err()
                .to_string();
            assert!(error.contains("only attaches"), "{error}");
        }
    }
}
