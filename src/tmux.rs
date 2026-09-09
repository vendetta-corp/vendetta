use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{path::PathBuf, process::Command};

use crate::codex::Agent;

#[derive(Clone, Debug, Serialize)]
pub struct Pane {
    pub session: String,
    pub session_name: String,
    pub attached: bool,
    pub activity: u64,
    pub window: String,
    pub window_index: u32,
    pub window_name: String,
    pub window_active: bool,
    pub id: String,
    pub index: u32,
    pub active: bool,
    pub pid: u32,
    pub command: String,
    pub title: String,
    pub cwd: String,
    pub dead: bool,
    pub agents: Vec<Agent>,
}

#[derive(Clone)]
pub struct Tmux {
    pub socket: PathBuf,
}

impl Tmux {
    pub fn new(socket: Option<PathBuf>) -> Result<Self> {
        let socket = match socket {
            Some(p) => p,
            None => {
                let output = Command::new("tmux")
                    .args(["display-message", "-p", "#{socket_path}"])
                    .output()
                    .context("tmux is required")?;
                if !output.status.success() {
                    bail!(
                        "No tmux server: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
            }
        };
        Ok(Self { socket })
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new("tmux");
        cmd.arg("-S").arg(&self.socket);
        cmd
    }

    pub fn call(&self, args: &[&str]) -> Result<String> {
        let output = self.command().args(args).output()?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub fn panes(&self) -> Result<Vec<Pane>> {
        // A literal separator, not a shell-escaped or tmux-escaped tab.
        let format = [
            "session_id",
            "session_name",
            "session_attached",
            "session_activity",
            "window_id",
            "window_index",
            "window_name",
            "window_active",
            "pane_id",
            "pane_index",
            "pane_active",
            "pane_pid",
            "pane_current_command",
            "pane_current_path",
            "pane_dead",
            "pane_title",
        ]
        .map(|s| format!("#{{{s}}}"))
        .join("\x1f");
        let raw = self.call(&["list-panes", "-a", "-F", &format])?;
        raw.lines().map(parse_pane).collect()
    }

    pub fn preview(&self, pane: &str) -> Result<crate::preview::Preview> {
        // One tmux command queue keeps metadata and screen capture together and
        // avoids a second process launch on every preview frame.
        let capture = self.call(&["display-message", "-p", "-t", pane,
            "#{pane_width}\x1f#{pane_height}\x1f#{cursor_x}\x1f#{cursor_y}\x1f#{cursor_flag}\x1f#{pane_tty}",
            ";", "capture-pane", "-e", "-N", "-p", "-t", pane])?;
        let (metadata, text) = capture
            .split_once('\n')
            .context("Missing tmux preview metadata")?;
        let fields: Vec<_> = metadata.split('\x1f').collect();
        anyhow::ensure!(fields.len() == 6, "Invalid tmux preview metadata");
        if std::fs::read_link("/proc/self/fd/0")
            .is_ok_and(|path| path.to_string_lossy() == fields[5])
        {
            bail!(
                "This pane is running Muxscope.\nSelect another session, tab, or pane to preview it."
            );
        }
        Ok(crate::preview::Preview::new(
            text,
            fields[0].parse()?,
            fields[1].parse()?,
            fields[2].parse()?,
            fields[3].parse()?,
            fields[4] == "1",
        ))
    }

    pub fn jump(&self, client: Option<&str>, target: &str) -> Result<()> {
        let mut args = vec!["switch-client"];
        if let Some(client) = client {
            args.extend(["-c", client]);
        }
        args.extend(["-t", target]);
        self.call(&args)?;
        Ok(())
    }

    pub fn popup(
        &self,
        client: &str,
        config: Option<&std::path::Path>,
        focus: Option<crate::config::Focus>,
    ) -> Result<()> {
        let executable = std::env::current_exe()?;
        let executable = executable.to_string_lossy();
        let socket = self.socket.to_string_lossy();
        let config = config.map(|path| path.to_string_lossy());
        // Multiple command arguments tell tmux to exec directly, avoiding the
        // user's default-shell startup scripts and shell argument interpolation.
        let mut args = vec![
            "display-popup",
            "-c",
            client,
            "-E",
            "-w",
            "95%",
            "-h",
            "95%",
            "-T",
            " Muxscope ",
            "--",
            &executable,
            "--socket",
            &socket,
            "--client",
            client,
        ];
        if let Some(path) = &config {
            args.extend(["--config", path]);
        }
        if let Some(focus) = focus {
            args.extend(["--focus", focus.argument()]);
        }
        self.call(&args)?;
        Ok(())
    }
}

fn parse_pane(line: &str) -> Result<Pane> {
    let p: Vec<_> = line.split('\x1f').collect();
    if p.len() != 16 {
        bail!("Invalid tmux pane record");
    }
    Ok(Pane {
        session: p[0].into(),
        session_name: p[1].into(),
        attached: p[2] != "0",
        activity: p[3].parse()?,
        window: p[4].into(),
        window_index: p[5].parse()?,
        window_name: p[6].into(),
        window_active: p[7] == "1",
        id: p[8].into(),
        index: p[9].parse()?,
        active: p[10] == "1",
        pid: p[11].parse()?,
        command: p[12].into(),
        cwd: p[13].into(),
        dead: p[14] == "1",
        title: p[15].into(),
        agents: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_paths_are_not_shell_parsed() {
        let line = [
            "$1",
            "[work with spaces]",
            "1",
            "42",
            "@2",
            "3",
            "a: 'tab'",
            "1",
            "%4",
            "0",
            "1",
            "123",
            "node",
            "/tmp/a b/it's",
            "0",
            "Agent title",
        ]
        .join("\x1f");
        let p = parse_pane(&line).unwrap();
        assert_eq!(p.window_name, "a: 'tab'");
        assert_eq!(p.cwd, "/tmp/a b/it's");
    }
}
