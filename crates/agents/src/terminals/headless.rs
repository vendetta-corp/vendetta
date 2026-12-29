//! Launches with no terminal: a harness's own program keeps the agent (`vendetta-harness-ID keep`)
//! in a session of its own, and on Linux a scope of its own, so that it outlives the worker. What
//! reads a screen or types has nothing here to do it with.
use super::terminal::{
    Input, LaunchDestination, LaunchReceipt, Pane, PaneProcess, Screen, Session, Terminal,
    TerminalRef, Terminals,
};
use crate::agents::master_start::Receipt;
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, Read},
    path::Path,
    process::Stdio,
    time::Duration,
};

/// The kind its server identities start with.
pub const KIND: &str = "headless";
/// The longest a launch waits for the keeper, which itself answers sooner.
const START: Duration = Duration::from_secs(20);

/// The server agents without a terminal are listed and saved under, for this boot.
pub fn server() -> String {
    format!(
        "{KIND}:keeper,1,1,{}",
        vendetta_protocol_rt::process::boot_id()
    )
}

/// These terminals' launches, placed in none of them.
pub struct Headless<'a>(pub &'a Terminals);

fn no_screen<T>() -> Result<T> {
    bail!("This agent runs without a terminal")
}

impl Terminal for Headless<'_> {
    fn socket(&self) -> &Path {
        self.0.socket()
    }
    fn server_key(&self) -> Result<String> {
        Ok(server())
    }
    fn headless(&self) -> bool {
        true
    }
    fn panes(&self) -> Result<Vec<Pane>> {
        Terminal::panes(self.0)
    }
    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        Terminal::sessions(self.0)
    }
    fn capture(&self, _: &Pane, _: u32) -> Result<String> {
        no_screen()
    }
    fn screen(&self, _: &Pane) -> Result<Screen> {
        no_screen()
    }
    fn input_activity(&self, _: &str, _: &str, _: &Pane) -> Result<String> {
        no_screen()
    }
    fn input_revisions(&self) -> String {
        String::new()
    }
    fn pin(&self, _: &Pane) -> Result<Box<dyn Input>> {
        no_screen()
    }
    fn master_receipt(&self, _: &TerminalRef) -> Result<Receipt> {
        no_screen()
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        match destination {
            LaunchDestination::New { name } => Ok((*name).to_owned()),
            LaunchDestination::Existing { .. } => {
                bail!("An agent without a terminal starts in no session")
            }
        }
    }

    fn place(
        &self,
        cwd: &str,
        _: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        vendetta_base::settings::person::refuse_host("a launch")?;
        vendetta_base::settings::sandboxes::refuse_clone(cwd)?;
        let id = crate::agents::launch::launches(command).context("Unknown harness")?;
        ensure!(
            crate::agents::harness::capabilities(&id).headless,
            "{id} agents can't run without a terminal"
        );
        let program = crate::agents::native::helper_program(&id)?;
        let mut keep = vendetta_instance::command(program);
        keep.args(["keep", "--"]).args(command).current_dir(cwd);
        let process = started(vendetta_instance::own_scope(keep, "keeper"))?;
        Ok(LaunchReceipt {
            target: String::new(),
            server_key: server(),
            launch_token: None,
            process: Some(process),
        })
    }
}

/// Runs the keeper and reads its one line: the agent it started, or why none runs.
fn started(mut keep: std::process::Command) -> Result<PaneProcess> {
    let mut keeper = keep
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Start the agent's keeper")?;
    let stdout = keeper.stdout.take().context("The keeper's output")?;
    let stderr = keeper.stderr.take().context("The keeper's errors")?;
    let (told, hears) = std::sync::mpsc::channel();
    vendetta_instance::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
        if line.trim().is_empty() {
            let _ = stderr.take(4096).read_to_string(&mut line);
        }
        let _ = told.send(line);
        // Reaped when it ends, while this worker runs.
        let _ = keeper.wait();
    });
    let line = hears
        .recv_timeout(vendetta_protocol::deadline("KEEPER_START", START))
        .context("The agent's keeper did not say whether it started; look for the agent before trying again")?;
    let said: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
    match (said["pid"].as_u64(), said["start"].as_str()) {
        (Some(pid), Some(start)) => Ok(PaneProcess {
            pid: pid.try_into()?,
            start: start.to_owned(),
        }),
        _ => bail!(
            "{}. Nothing was started.",
            said["error"]
                .as_str()
                .unwrap_or(line.trim())
                .trim_end_matches('.')
        ),
    }
}
