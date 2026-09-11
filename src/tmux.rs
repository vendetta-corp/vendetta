use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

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

    pub fn restore(&self, entry: &crate::history::Entry) -> Result<String> {
        let resume = resume_arguments(entry)?;
        let executable = provider_executable(&entry.provider, Path::new(&entry.cwd))?;
        let server = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        ensure!(
            crate::history::server_identity(server.trim()) == entry.server,
            "This history belongs to a different tmux server lifetime"
        );
        ensure!(
            exact_id(&entry.tmux_session, '$'),
            "This history has no valid original tmux session"
        );
        let sessions = self.call(&["list-sessions", "-F", "#{session_id}"])?;
        let original_exists = sessions
            .lines()
            .any(|session| session == entry.tmux_session);
        let original = format!("{}:", entry.tmux_session);
        // tmux expands formats in -c; escape literal # characters in the path.
        let cwd = entry.cwd.replace('#', "##");
        let executable = executable.to_string_lossy();
        let mut args = vec![
            if original_exists {
                "new-window"
            } else {
                "new-session"
            },
            "-d",
            "-P",
            "-F",
            "#{session_id}:#{window_id}.#{pane_id}",
            "-c",
            &cwd,
        ];
        if original_exists {
            args.extend(["-t", &original]);
        }
        // Multiple command arguments force direct exec, never a shell string.
        args.extend(["--", &executable]);
        args.extend(resume);
        let target = self.call(&args)?.trim().to_owned();
        ensure!(
            target.split_once(':').is_some_and(|(session, rest)| {
                exact_id(session, '$')
                    && rest
                        .split_once('.')
                        .is_some_and(|(window, pane)| exact_id(window, '@') && exact_id(pane, '%'))
            }),
            "tmux returned an invalid restored target"
        );
        Ok(target)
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

fn exact_id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

fn resume_arguments(entry: &crate::history::Entry) -> Result<Vec<&str>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(entry.process_exited(), "This agent is still running");
    ensure!(
        matches!(
            entry.provider.as_str(),
            "codex" | "omp" | "claude" | "opencode"
        ),
        "Cannot restore unknown provider: {}",
        entry.provider
    );
    let id = &entry.session_id;
    ensure!(
        id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte)),
        "This history has no safe session ID to resume"
    );
    ensure!(
        !entry.cwd.is_empty()
            && Path::new(&entry.cwd).is_absolute()
            && !entry.cwd.chars().any(char::is_control)
            && Path::new(&entry.cwd).is_dir(),
        "The saved working directory is missing or unavailable: {}",
        entry.cwd
    );
    let args = match entry.provider.as_str() {
        "codex" => vec!["resume", id],
        "omp" if !entry.session_file.is_empty() => {
            ensure!(
                Path::new(&entry.session_file).is_absolute()
                    && !entry.session_file.chars().any(char::is_control)
                    && Path::new(&entry.session_file).is_file(),
                "The saved omp session file is missing or unavailable"
            );
            vec!["--resume", &entry.session_file]
        }
        "omp" | "claude" => vec!["--resume", id],
        "opencode" => vec!["--session", id],
        _ => unreachable!(),
    };
    Ok(args)
}

fn provider_executable(provider: &str, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = cwd.join(directory).join(provider);
            if candidate.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }) {
                return Ok(candidate);
            }
        }
    }
    bail!("The {provider} executable is not available in PATH")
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

    fn exited_entry(cwd: &Path) -> crate::history::Entry {
        crate::history::Entry {
            server: "fixture".into(),
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: u32::MAX,
            process_start: "1".into(),
            session_id: "thread-123".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            session_file: String::new(),
            exited: true,
            state: crate::codex::State::Idle,
            detail: String::new(),
            updated_ms: 0,
            title: String::new(),
            project: String::new(),
            tab: String::new(),
        }
    }

    #[test]
    fn unsafe_resume_values_are_rejected_before_contacting_tmux() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("absent.sock"),
        };
        let mut entry = exited_entry(dir.path());
        for id in [
            "",
            "--last",
            ";",
            "thread;new-session",
            "thread\nother",
            "/tmp/thread",
        ] {
            entry.session_id = id.into();
            let error = tmux.restore(&entry).unwrap_err().to_string();
            assert!(error.contains("session ID"), "{id:?}: {error}");
        }
        entry.session_id = "thread-123".into();
        entry.cwd = dir.path().join("missing").to_string_lossy().into_owned();
        assert!(
            tmux.restore(&entry)
                .unwrap_err()
                .to_string()
                .contains("working directory")
        );
        entry.cwd = dir.path().to_string_lossy().into_owned();
        entry.provider = "unknown".into();
        assert!(
            tmux.restore(&entry)
                .unwrap_err()
                .to_string()
                .contains("unknown provider")
        );
        assert!(!tmux.socket.exists());
    }

    #[test]
    fn stale_exited_flag_cannot_resume_a_live_process() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.pid = std::process::id();
        entry.process_start = crate::codex::process_start(entry.pid);
        assert!(
            resume_arguments(&entry)
                .unwrap_err()
                .to_string()
                .contains("still running")
        );
        // An old lifetime of this PID remains eligible, not the current process.
        entry.process_start = "0".into();
        assert_eq!(resume_arguments(&entry).unwrap(), ["resume", "thread-123"]);
        entry.exited = false;
        assert!(
            resume_arguments(&entry)
                .unwrap_err()
                .to_string()
                .contains("Only exited")
        );
    }

    #[test]
    fn omp_uses_the_exact_saved_file_and_never_falls_back_from_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("literal ; 'session'.jsonl");
        std::fs::write(&session, b"").unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "omp".into();
        entry.session_file = session.to_string_lossy().into_owned();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        std::fs::remove_file(&session).unwrap();
        assert!(
            resume_arguments(&entry)
                .unwrap_err()
                .to_string()
                .contains("session file")
        );
        entry.session_file.clear();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", "thread-123"]
        );
    }
}
