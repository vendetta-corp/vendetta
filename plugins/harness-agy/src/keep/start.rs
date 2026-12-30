//! Starting an agy without a terminal: which of its arguments its server takes, which are asked of
//! it once it runs, and what is said when it can't run.

use crate::{SWITCHES, VALUE_OPTIONS, index, split_choice, valid_id};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use vendetta_child::OwnedChild;
use vendetta_keeper::keep;
use vendetta_protocol_rt::process;

/// The oldest agy tried without a terminal.
const OLDEST: [u32; 3] = [1, 6, 3];

/// What `agy acp` itself takes.
const TAKES: &[&str] = &[
    "--add-dir",
    "--agent",
    "--sandbox",
    "--dangerously-skip-permissions",
];

pub(super) const SIGNED_OUT: &str =
    "Antigravity is not signed in. Run `agy login` on this computer, then try again";

/// How long agy has to say its version and whether it is signed in: the worker waits for both.
const CHECK: Duration = Duration::from_secs(10);
const SILENT: &str = "Antigravity did not answer in time. Try again";

#[derive(Debug, PartialEq)]
pub struct Launch {
    program: String,
    /// Those `agy acp` takes.
    arguments: Vec<String>,
    /// The conversation it goes on with; empty for a new one.
    pub(super) session: String,
    /// Asked for once it runs.
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) mode: Option<String>,
}

impl keep::Launch for Launch {
    fn read(program: &str, own: &[String]) -> Result<Self> {
        let mut launch = Self {
            program: program.to_owned(),
            arguments: Vec::new(),
            session: String::new(),
            model: None,
            effort: None,
            mode: None,
        };
        let mut own = own.iter();
        while let Some(argument) = own.next() {
            let (name, joined) = match argument.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value)),
                _ => (argument.as_str(), None),
            };
            let value = match (joined, VALUE_OPTIONS.contains(&name)) {
                (None, true) => {
                    let next = own.next().map(String::as_str);
                    Some(next.with_context(|| format!("`{name}` has no value"))?)
                }
                (joined, _) => joined,
            };
            let told = || value.map(str::to_owned);
            match name {
                "--model" => launch.model = told(),
                "--effort" => launch.effort = told(),
                "--mode" => launch.mode = told(),
                "--conversation" | "--resume" | "-r" => {
                    launch.session = told().unwrap_or_default();
                    ensure!(valid_id(&launch.session), "Invalid conversation");
                }
                _ if TAKES.contains(&name) => {
                    launch.arguments.push(name.to_owned());
                    launch.arguments.extend(told());
                }
                _ if VALUE_OPTIONS.contains(&name)
                    || SWITCHES.contains(&name)
                    || name.starts_with('-') =>
                {
                    bail!(
                        "Antigravity takes no `{name}` without a terminal. Take it out of [harnesses.agy] args, or start this agent in a terminal"
                    )
                }
                _ => bail!(
                    "Antigravity takes no text as an argument without a terminal. Send it as a message"
                ),
            }
        }
        // A model that names its effort is one choice, as agy's own list has it.
        if let Some(model) = launch.model.take() {
            let (model, effort) = split_choice(&model);
            launch.effort = effort.map(str::to_owned).or(launch.effort);
            launch.model = Some(model.to_owned());
        }
        Ok(launch)
    }

    fn check(&self) -> Result<()> {
        self.checked(vendetta_protocol::deadline("AGY_CHECK", CHECK))
    }

    fn session(&self) -> &str {
        &self.session
    }

    fn resumed(&self) -> bool {
        !self.session.is_empty()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.arg("acp").args(&self.arguments);
        command
    }
}

impl Launch {
    /// Whether agy says within `limit` that it can run.
    fn checked(&self, limit: Duration) -> Result<()> {
        let until = Instant::now() + limit;
        let run = |arguments: &[&str], said: Stdio| {
            let mut command = Command::new(&self.program);
            command.args(arguments).stdin(Stdio::null());
            command.stdout(said).stderr(Stdio::null());
            let mut child = OwnedChild::spawn(&mut command)
                .with_context(|| format!("Start {}", self.program))?;
            let status = child.wait_until(until)?.context(SILENT)?;
            anyhow::Ok((child, status))
        };
        let (mut child, _) = run(&["--version"], Stdio::piped())?;
        let mut said = [0; 64];
        let mut read = 0;
        if let Some(mut pipe) = child.stdout.take() {
            // What it left running may hold the pipe open.
            vendetta_child::nonblocking(&pipe, "Antigravity's version can't be read")?;
            read = pipe.read(&mut said).unwrap_or(0);
        }
        let said = String::from_utf8_lossy(&said[..read]);
        let version = said.split_whitespace().next().unwrap_or("?");
        new_enough(version).map_err(anyhow::Error::msg)?;
        // Its exit code alone is read: what it prints names the account.
        let (_, status) = run(&["login", "--status"], Stdio::null())?;
        ensure!(status.success(), SIGNED_OUT);
        Ok(())
    }
}

/// Whether the agy that answered the first request with `answer` can be kept, else why not.
pub(super) fn fits(answer: &Value) -> Result<(), String> {
    new_enough(answer["agentInfo"]["version"].as_str().unwrap_or("?"))
}

/// A version's three numbers, 0 for each it lacks.
pub(crate) fn numbers(version: &str) -> [u32; 3] {
    let mut parts = version.split('.').map_while(|part| part.parse().ok());
    std::array::from_fn(|_| parts.next().unwrap_or(0))
}

fn new_enough(version: &str) -> Result<(), String> {
    if numbers(version) < OLDEST {
        let [a, b, c] = OLDEST;
        return Err(format!(
            "Antigravity {version} is too old to run without a terminal: it takes {a}.{b}.{c} or newer. Run `agy update`"
        ));
    }
    Ok(())
}

/// agy itself, or its server alone with `server`.
pub(super) fn is_agy(name: &str, arguments: &[u8], server: bool) -> bool {
    let mut arguments = arguments.split(|byte| *byte == 0);
    matches!(name, "agy" | crate::BINARY)
        && (!server || arguments.any(|argument| argument == b"acp"))
}

/// The agy that has the conversation `session` open: it holds a lock file of that name as long as it
/// does, and the file stays behind.
pub(crate) fn holder(session: &str) -> Option<u32> {
    if session.is_empty() {
        return None;
    }
    let lock = index::data_dir(None)?.join(format!("presence/{session}.lock"));
    let lock = lock.canonicalize().ok()?;
    process::pids().into_iter().find(|pid| holds(*pid, &lock))
}

/// Refuses while an agy has the conversation `session` open.
pub(crate) fn alone(session: &str) -> Result<()> {
    match holder(session) {
        Some(pid) => bail!(
            "Another Antigravity (process {pid}) has this conversation open. Close it there, then try again"
        ),
        None => Ok(()),
    }
}

fn holds(pid: u32, lock: &Path) -> bool {
    process::owner(pid) == Some(process::uid())
        && process::info(pid).is_some_and(|(_, name)| is_agy(&name, &[], false))
        && !process::zombie(pid)
        && process::open_files(pid).iter().any(|open| open == lock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keep::Launch as _;

    fn read(arguments: &[&str]) -> Result<Launch> {
        let own: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        Launch::read("agy", &own)
    }

    #[test]
    fn the_usual_command_becomes_the_servers() {
        let id = "b4cd545d-0000-4000-8000-000000000001";
        let launch = read(&[
            "--model=gemini-4-neon-medium",
            "--dangerously-skip-permissions",
            "--add-dir",
            "/a",
            "--add-dir=/b",
            "--conversation",
            id,
        ])
        .unwrap();
        assert_eq!(launch.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(launch.effort.as_deref(), Some("medium"));
        assert_eq!(launch.session(), id);
        assert!(launch.resumed());
        let command = launch.command();
        let given: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            given,
            [
                "acp",
                "--dangerously-skip-permissions",
                "--add-dir",
                "/a",
                "--add-dir",
                "/b"
            ]
        );
    }

    #[test]
    fn an_effort_of_its_own_goes_with_a_model_that_names_none() {
        let launch = read(&["--model=gemini-pro-orchestrator", "--effort=high"]).unwrap();
        assert_eq!(launch.model.as_deref(), Some("gemini-pro-orchestrator"));
        assert_eq!(launch.effort.as_deref(), Some("high"));
        assert!(!launch.resumed());
    }

    #[test]
    fn what_the_server_cannot_take_is_refused_by_name() {
        for (arguments, named) in [
            (&["--print-timeout=5m"][..], "`--print-timeout`"),
            (&["-p"], "`-p`"),
            (&["--unknown=secret"], "`--unknown`"),
            (&["--model"], "`--model`"),
        ] {
            let why = read(arguments).unwrap_err().to_string();
            assert!(why.contains(named) && !why.contains("secret"), "{why}");
        }
        let why = read(&["Private words"]).unwrap_err().to_string();
        assert!(!why.contains("Private"), "{why}");
        assert!(read(&["--conversation=nonsense"]).is_err());
    }

    #[test]
    fn an_agy_that_hangs_is_no_start() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nsleep 60\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let launch = Launch::read(program.to_str().unwrap(), &[]).unwrap();
        let why = launch.checked(Duration::from_millis(100)).unwrap_err();
        assert_eq!(why.to_string(), SILENT);
    }

    #[test]
    fn an_older_agy_is_refused_and_told_what_it_takes() {
        assert!(new_enough("1.6.3").is_ok() && new_enough("1.10.0").is_ok());
        assert!(new_enough("1.6.2").unwrap_err().contains("1.6.3 or newer"));
        assert!(new_enough("?").is_err());
    }
}
