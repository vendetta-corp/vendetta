use crate::{
    codex::{Monitor, RankedAgent, State, ranked_agents},
    config::Config,
    icons::IconSet,
    tmux::Tmux,
};
use anyhow::{Context, Result, ensure};
use muxscope_protocol::Provider;
use ratatui::text::Span;
use std::{
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const ENABLED: &str = "@muxscope-hud-enabled";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start the optional background monitor; repeated starts are harmless.
    Start,
    /// Stop the monitor and close its desktop panel.
    Stop,
    /// Enable or disable the panel.
    Toggle,
    /// Run the monitor in the foreground.
    #[command(hide = true)]
    Run,
    /// Draw the contents of an owned desktop panel.
    #[command(hide = true)]
    View {
        data: PathBuf,
        parent: u32,
        parent_start: String,
    },
}

pub fn command(tmux: Tmux, path: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Stop => {
            tmux.call(&["set-option", "-g", ENABLED, "0"])?;
            Ok(())
        }
        Command::Toggle if enabled(&tmux)? => self::command(tmux, path, Command::Stop),
        Command::Start | Command::Toggle => {
            // A live monitor already owns its desktop connection. In particular,
            // an SSH client must not need desktop credentials to start it again.
            if try_monitor_lock(&tmux)?.is_none() {
                tmux.call(&["set-option", "-g", ENABLED, "1"])?;
                return Ok(());
            }
            let config = Config::load(path.clone())?;
            ensure!(
                config.hud.enabled,
                "The panel is disabled by hud.enabled in your config"
            );
            let desktop = crate::desktop::check()?;
            tmux.call(&["set-option", "-g", ENABLED, "1"])?;
            let mut child = std::process::Command::new(std::env::current_exe()?);
            desktop.apply(&mut child);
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
        Command::View {
            data,
            parent,
            parent_start,
        } => view(&data, parent, &parent_start),
    }
}

fn enabled(tmux: &Tmux) -> Result<bool> {
    Ok(tmux.call(&["show-options", "-gqv", ENABLED])?.trim() == "1")
}

pub(crate) fn runtime_file(tmux: &Tmux, extension: &str) -> Result<PathBuf> {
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

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Row {
    provider: Provider,
    state: State,
    label: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Display {
    rows: Vec<Row>,
    icons: String,
    updated_ms: i64,
}

fn rows(items: &[RankedAgent<'_>]) -> Vec<Row> {
    items
        .iter()
        .map(|item| Row {
            provider: item.agent.provider,
            state: item.agent.state,
            label: clipped(
                &format!(
                    "{}:{} {}",
                    item.pane.project(),
                    item.pane.window_index,
                    if item.agent.title.is_empty() {
                        &item.pane.window_name
                    } else {
                        &item.agent.title
                    }
                ),
                512,
            ),
        })
        .collect()
}

fn draw(frame: &mut ratatui::Frame, rows: &[Row], icons: &IconSet) {
    use ratatui::{
        layout::Rect,
        style::{Color, Style},
        text::{Line, Span},
        widgets::{Block, BorderType, Borders, Paragraph},
    };
    let area = frame.area();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Rgb(137, 180, 250)))
        .style(
            Style::default()
                .bg(Color::Rgb(30, 30, 46))
                .fg(Color::Rgb(205, 214, 244)),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    for (index, row) in rows.iter().take(inner.height as usize).enumerate() {
        let (provider, provider_color) = icons.provider(row.provider);
        let color = match row.state {
            State::Running => Color::Rgb(166, 227, 161),
            State::Input => Color::Rgb(249, 226, 175),
            State::Approval => Color::Rgb(243, 139, 168),
            State::Idle => Color::Rgb(137, 180, 250),
            State::Unknown => Color::Rgb(127, 132, 156),
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{provider} "), provider_color),
                Span::styled(format!("{} ", icons.state(row.state)), color),
                Span::raw(&row.label),
            ])),
            Rect::new(inner.x, inner.y + index as u16, inner.width, 1),
        );
    }
}

fn view(path: &Path, parent: u32, parent_start: &str) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        let mut mode = crate::config::Icons::Auto;
        let mut icons = IconSet::detect(mode);
        let mut previous = Vec::new();
        let mut size = None;
        while crate::codex::process_start(parent) == parent_start {
            let Ok(raw) = fs::read(path) else {
                break;
            };
            let next_size = terminal.size()?;
            if raw != previous || size != Some(next_size) {
                let display: Display = serde_json::from_slice(&raw)?;
                let next = match display.icons.as_str() {
                    "nerd" => crate::config::Icons::Nerd,
                    "text" => crate::config::Icons::Text,
                    _ => crate::config::Icons::Auto,
                };
                if mode != next {
                    mode = next;
                    icons = IconSet::detect(mode);
                }
                terminal.draw(|frame| draw(frame, &display.rows, &icons))?;
                previous = raw;
                size = Some(next_size);
            }
            if crossterm::event::poll(Duration::from_millis(200))? {
                let _ = crossterm::event::read()?;
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

fn try_monitor_lock(tmux: &Tmux) -> Result<Option<File>> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime_file(tmux, "lock")?)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn run(tmux: &Tmux, path: Option<&Path>) -> Result<()> {
    let Some(_lock) = try_monitor_lock(tmux)? else {
        return Ok(());
    };
    let data = runtime_file(tmux, "display.json")?;
    let mut desktop = crate::desktop::Panel::new(&data);
    let mut monitor = Monitor::default();
    let mut config = Config::load(path.map(Path::to_path_buf))?;
    let mut refreshed = std::time::Instant::now() - Duration::from_secs(60);
    let mut displayed = 0;
    let mut last_error = String::new();
    let mut controlled = std::time::Instant::now() - Duration::from_secs(60);
    let mut published: Option<(Vec<Row>, String)> = None;
    let mut visible = true;
    loop {
        if controlled.elapsed() >= Duration::from_secs(1) {
            if !enabled(tmux).unwrap_or(false) {
                break;
            }
            if let Ok(next) = Config::load(path.map(Path::to_path_buf)) {
                config = next;
            }
            if !config.hud.enabled {
                break;
            }
            controlled = std::time::Instant::now();
        }
        let scan_interval = Duration::from_millis(config.hud.refresh_ms);
        let scan_interval = if visible {
            scan_interval
        } else {
            scan_interval.max(Duration::from_secs(5))
        };
        if refreshed.elapsed() >= scan_interval {
            let mut panes = tmux.panes()?;
            monitor.refresh(&mut panes);
            let rows = rows(&ranked_agents(&panes, config.hud.max_agents));
            displayed = rows.len();
            let display = Display {
                rows,
                icons: match config.icons {
                    crate::config::Icons::Auto => "auto",
                    crate::config::Icons::Nerd => "nerd",
                    crate::config::Icons::Text => "text",
                }
                .into(),
                updated_ms: chrono::Utc::now().timestamp_millis(),
            };
            if published
                .as_ref()
                .is_none_or(|(rows, icons)| rows != &display.rows || icons != &display.icons)
            {
                let temporary = data.with_extension("tmp");
                fs::write(&temporary, serde_json::to_vec(&display)?)?;
                fs::rename(temporary, &data)?;
                published = Some((display.rows, display.icons));
            }
            refreshed = std::time::Instant::now();
        }
        match desktop.update(tmux, &config.hud, displayed) {
            Ok(next_visible) => {
                if next_visible && !visible {
                    refreshed = std::time::Instant::now() - Duration::from_secs(60);
                }
                visible = next_visible;
                last_error.clear();
            }
            Err(error) => {
                visible = false;
                let message = format!("{error:#}");
                if message != last_error {
                    eprintln!("muxscope HUD: {message}");
                }
                last_error = message;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{codex::Agent, config::Icons, tmux::Pane};

    fn pane(pid: u32, state: State, updated_ms: i64) -> Pane {
        Pane {
            server: "test,1".into(),
            session: "$1".into(),
            session_name: "project".into(),
            managed_project: None,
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
                provider: Provider::Codex,
                title: "界 Task".into(),
                pid,
                session_id: format!("thread-{pid}"),
                state,
                question_pending: false,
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
            ranked_agents(&panes, 3)
                .iter()
                .map(|item| item.agent.pid)
                .collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(ranked_agents(&panes, 20).len(), 4);
    }

    #[test]
    fn rectangular_rows_keep_icons_titles_and_literal_data() {
        let mut panes = vec![pane(1, State::Running, 1)];
        panes[0].agents[0].title = "界 #[reverse]\x1b\nTask".into();
        let rows = rows(&ranked_agents(&panes, 3));
        assert_eq!(rows[0].label, "project:1 界 #[reverse]Task");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(48, 3)).unwrap();
        terminal
            .draw(|frame| draw(frame, &rows, &IconSet::detect(Icons::Text)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Codex ▶ project:1"));
        assert!(text.contains("#[reverse]Task"));
        assert!(text.contains('╭') && text.contains('╯'));
        assert_eq!(buffer[(7, 1)].fg, ratatui::style::Color::Rgb(166, 227, 161));
        assert_eq!(clipped("界ab", 3), "界a");
    }
}
