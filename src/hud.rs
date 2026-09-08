use crate::{
    codex::{Agent, Monitor, State},
    config::{Config, Hud},
    icons::{Icon, IconSet},
    tmux::{Pane, Tmux},
};
use anyhow::{Context, Result, ensure};
use ratatui::text::Span;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const ENABLED: &str = "@muxscope-hud-enabled";
const PREFIX: &str = "#{E:@muxscope-hud-line}";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start the optional background monitor; repeated starts are harmless.
    Start,
    /// Stop the monitor and restore the status bar.
    Stop,
    /// Enable or disable the panel.
    Toggle,
    /// Run the monitor in the foreground.
    #[command(hide = true)]
    Run,
}

pub fn command(tmux: Tmux, path: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Stop => {
            tmux.call(&["set-option", "-g", ENABLED, "0"])?;
            Ok(())
        }
        Command::Toggle if enabled(&tmux)? => self::command(tmux, path, Command::Stop),
        Command::Start | Command::Toggle => {
            let config = Config::load(path.clone())?;
            ensure!(
                config.hud.enabled,
                "The panel is disabled by hud.enabled in your config"
            );
            tmux.call(&["set-option", "-g", ENABLED, "1"])?;
            let mut child = std::process::Command::new(std::env::current_exe()?);
            child.arg("--socket").arg(&tmux.socket);
            if let Some(path) = path {
                child.arg("--config").arg(path);
            }
            child
                .args(["hud", "run"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(runtime_file(&tmux, "log")?)?,
                )
                .process_group(0)
                .spawn()
                .context("Start agent panel monitor")?;
            Ok(())
        }
        Command::Run => run(&tmux, path.as_deref()),
    }
}

fn enabled(tmux: &Tmux) -> Result<bool> {
    Ok(tmux.call(&["show-options", "-gqv", ENABLED])?.trim() == "1")
}

fn runtime_file(tmux: &Tmux, extension: &str) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
                })
        });
    let dir = base.join("muxscope/hud");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let server = crate::history::server_identity(
        tmux.call(&["display-message", "-p", "#{socket_path},#{pid}"])?
            .trim(),
    );
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    server.hash(&mut hash);
    Ok(dir.join(format!("{:016x}.{extension}", hash.finish())))
}

struct Item<'a> {
    pane: &'a Pane,
    agent: &'a Agent,
}

fn ranked(panes: &[Pane], count: usize) -> Vec<Item<'_>> {
    let mut items: Vec<_> = panes
        .iter()
        .filter(|pane| !pane.dead)
        .flat_map(|pane| pane.agents.iter().map(move |agent| Item { pane, agent }))
        .collect();
    items.sort_by(|a, b| {
        (a.agent.state != State::Running)
            .cmp(&(b.agent.state != State::Running))
            .then_with(|| b.agent.updated_ms.cmp(&a.agent.updated_ms))
            .then_with(|| a.agent.pid.cmp(&b.agent.pid))
            .then_with(|| a.pane.session.cmp(&b.pane.session))
    });
    // A linked pane can appear in several sessions; show its process once.
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.agent.provider.as_str(), item.agent.pid)));
    items.truncate(count);
    items
}

fn clipped(value: &str, width: usize) -> String {
    let mut text = String::new();
    let mut used = 0;
    for ch in value.chars().filter(|ch| !ch.is_control()) {
        let cells = Span::raw(ch.to_string()).width();
        if used + cells > width {
            break;
        }
        text.push(ch);
        used += cells;
    }
    text
}

fn render(items: &[Item<'_>], icons: &IconSet, width: u16) -> String {
    let mut entries = Vec::new();
    for item in items {
        let agent = item.agent;
        let (provider, provider_color) = if agent.provider == "codex" {
            (Icon::Codex, "#cba6f7")
        } else {
            (Icon::Pi, "#94e2d5")
        };
        let state_color = match agent.state {
            State::Running => "#a6e3a1",
            State::Input => "#f9e2af",
            State::Approval => "#f38ba8",
            State::Idle => "#89b4fa",
            State::Unknown => "#7f849c",
        };
        let prefix = format!("{} {} ", icons.get(provider), icons.state(agent.state));
        let remaining = usize::from(width).saturating_sub(Span::raw(&prefix).width());
        let title = if agent.title.is_empty() {
            &item.pane.window_name
        } else {
            &agent.title
        };
        // The status renderer understands #[styles]. Escape hashes in agent text;
        // titles are data and must not change styles or start format commands.
        let label = clipped(
            &format!(
                "{}:{} {title}",
                item.pane.session_name, item.pane.window_index
            ),
            remaining,
        )
        .replace('#', "##");
        entries.push(format!("#[push-default]#[fg={provider_color}]{} #[fg={state_color}]{} #[fg=#cdd6f4]{label}#[pop-default]",
            icons.get(provider), icons.state(agent.state)));
    }
    if entries.is_empty() {
        String::new()
    } else {
        format!("{}  ", entries.join("  "))
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Restore {
    position: String,
    length: String,
    applied_length: String,
}

fn option(tmux: &Tmux, key: &str) -> Result<String> {
    Ok(tmux
        .call(&["show-options", "-gqv", key])?
        .trim_end_matches('\n')
        .into())
}

fn set(tmux: &Tmux, key: &str, value: &str) -> Result<()> {
    tmux.call(&["set-option", "-g", key, value])?;
    Ok(())
}

struct Status<'a> {
    tmux: &'a Tmux,
    restore: Restore,
    record: PathBuf,
}

impl Status<'_> {
    fn install(&mut self, config: &Hud) -> Result<()> {
        let length = self
            .restore
            .length
            .parse::<usize>()
            .unwrap_or(40)
            .saturating_add(config.max_agents * (usize::from(config.entry_width) + 2));
        self.restore.applied_length = length.to_string();
        // Save before changing options, so a restarted monitor can restore them.
        let temporary = self.record.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(&self.restore)?)?;
        fs::rename(temporary, &self.record)?;
        let right = option(self.tmux, "status-right")?;
        if !right.contains(PREFIX) {
            set(self.tmux, "status-right", &format!("{right}{PREFIX}"))?;
        }
        set(self.tmux, "status-position", "top")?;
        set(
            self.tmux,
            "status-right-length",
            &self.restore.applied_length,
        )
    }
}

impl Drop for Status<'_> {
    fn drop(&mut self) {
        if let Ok(right) = option(self.tmux, "status-right") {
            let _ = set(self.tmux, "status-right", &right.replace(PREFIX, ""));
        }
        if option(self.tmux, "status-position").is_ok_and(|value| value == "top") {
            let _ = set(self.tmux, "status-position", &self.restore.position);
        }
        if option(self.tmux, "status-right-length")
            .is_ok_and(|value| value == self.restore.applied_length)
        {
            let _ = set(self.tmux, "status-right-length", &self.restore.length);
        }
        let _ = set(self.tmux, "@muxscope-hud-line", "");
        let _ = fs::remove_file(&self.record);
    }
}

fn run(tmux: &Tmux, path: Option<&Path>) -> Result<()> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime_file(tmux, "lock")?)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let record = runtime_file(tmux, "restore.json")?;
    let restore = if record.exists() {
        serde_json::from_slice(&fs::read(&record)?)?
    } else {
        Restore {
            position: option(tmux, "status-position")?,
            length: option(tmux, "status-right-length")?,
            applied_length: String::new(),
        }
    };
    let mut status = Status {
        tmux,
        restore,
        record,
    };
    let mut monitor = Monitor::default();
    let mut config = Config::load(path.map(Path::to_path_buf))?;
    let mut icons = IconSet::detect(config.icons);
    status.install(&config.hud)?;
    let mut last_variants = Vec::new();
    let mut last_format = String::new();
    while enabled(tmux).unwrap_or(false) {
        if let Ok(next) = Config::load(path.map(Path::to_path_buf)) {
            if next.icons != config.icons {
                icons = IconSet::detect(next.icons);
            }
            if next.hud.entry_width != config.hud.entry_width
                || next.hud.max_agents != config.hud.max_agents
            {
                status.install(&next.hud)?;
            }
            config = next;
        }
        if !config.hud.enabled {
            break;
        }
        let mut panes = tmux.panes()?;
        monitor.refresh(&mut panes);
        let items = ranked(&panes, config.hud.max_agents);
        let variants: Vec<_> = (1..=items.len())
            .map(|count| render(&items[..count], &icons, config.hud.entry_width))
            .collect();
        let mut changed = variants != last_variants;
        if changed {
            for (index, value) in variants.iter().enumerate() {
                set(tmux, &format!("@muxscope-hud-{}", index + 1), value)?;
            }
            last_variants = variants;
        }
        let mut format = String::new();
        // Keep at least 40 columns for the session/window list. Each client
        // independently chooses how many complete agent summaries fit.
        for count in 1..=items.len() {
            let required = 40 + count * (usize::from(config.hud.entry_width) + 2);
            format = format!(
                "#{{?#{{>=:#{{client_width}},{required}}},#{{@muxscope-hud-{count}}},{format}}}"
            );
        }
        let format = format!(
            "#{{?#{{&&:#{{>=:#{{client_width}},{}}},#{{>=:#{{client_height}},{}}}}},{format},}}",
            config.hud.min_width, config.hud.min_height
        );
        if format != last_format {
            set(tmux, "@muxscope-hud-line", &format)?;
            last_format = format;
            changed = true;
        }
        // A tmux config reload may replace status-right while the monitor lives.
        if !option(tmux, "status-right")?.contains(PREFIX) {
            status.install(&config.hud)?;
            changed = true;
        }
        if changed {
            for client in tmux
                .call(&["list-clients", "-F", "#{client_name}"])?
                .lines()
            {
                let _ = tmux.call(&["refresh-client", "-S", "-t", client]);
            }
        }
        std::thread::sleep(Duration::from_millis(config.hud.refresh_ms));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Icons;

    fn pane(pid: u32, state: State, updated_ms: i64) -> Pane {
        Pane {
            session: "$1".into(),
            session_name: "project".into(),
            attached: true,
            activity: 1,
            window: format!("@{pid}"),
            window_index: pid,
            window_name: "tab".into(),
            window_active: false,
            id: format!("%{pid}"),
            index: 0,
            active: true,
            pid,
            command: "codex".into(),
            title: "Task".into(),
            cwd: "/tmp/project".into(),
            dead: false,
            agents: vec![Agent {
                provider: "codex".into(),
                title: "界 Task".into(),
                pid,
                session_id: format!("thread-{pid}"),
                state,
                detail: String::new(),
                updated_ms,
                source: "hook".into(),
            }],
        }
    }

    #[test]
    fn prioritizes_running_then_recency_and_deduplicates_linked_panes() {
        let mut panes = vec![
            pane(1, State::Input, 400),
            pane(2, State::Running, 100),
            pane(3, State::Running, 300),
            pane(4, State::Approval, 200),
        ];
        let mut linked = panes[2].clone();
        linked.session = "$2".into();
        panes.push(linked);
        let mut dead = pane(5, State::Running, 500);
        dead.dead = true;
        panes.push(dead);
        assert_eq!(
            ranked(&panes, 3)
                .iter()
                .map(|item| item.agent.pid)
                .collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(ranked(&panes, 20).len(), 4);
    }

    #[test]
    fn renders_icons_titles_and_escapes_terminal_and_tmux_control_sequences() {
        let mut panes = vec![pane(1, State::Running, 1)];
        let text = render(&ranked(&panes, 3), &IconSet::detect(Icons::Text), 32);
        assert!(text.contains("#a6e3a1]▶") && text.contains("project:1 界 Task"));
        assert!(!text.contains("RUNNING") && !text.contains("working"));
        panes[0].agents[0].title = "#[reverse]#(false)".into();
        let text = render(&ranked(&panes, 3), &IconSet::detect(Icons::Text), 80);
        assert!(text.contains("##[reverse]##(false)"));
        assert_eq!(clipped("界ab", 3), "界a");
        assert_eq!(clipped("hello\x1b\n\r\x07", 40), "hello");
    }
}
