use crate::{
    codex::{Monitor, State},
    config::Config,
    icons::IconSet,
    tmux::{Pane, Tmux},
};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

const ENABLED: &str = "@muxscope-tabs-enabled";
const LABEL: &str = "@muxscope-tab-label";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start supplying labels; repeated starts are harmless.
    Start,
    /// Stop supplying labels and clear them from the tab bar.
    Stop,
    #[command(hide = true)]
    Run,
}

pub fn command(tmux: Tmux, path: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Stop => {
            tmux.call(&["set-option", "-g", ENABLED, "0"])?;
            Ok(())
        }
        Command::Start => {
            Config::load(path.clone())?;
            tmux.call(&["set-option", "-g", ENABLED, "1"])?;
            let mut child = std::process::Command::new(std::env::current_exe()?);
            child.arg("--socket").arg(&tmux.socket);
            if let Some(path) = path {
                child.arg("--config").arg(path);
            }
            child
                .args(["tabs", "run"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(
                    File::options()
                        .create(true)
                        .append(true)
                        .open(crate::hud::runtime_file(&tmux, "tabs.log")?)?,
                )
                .process_group(0)
                .spawn()
                .context("Start tmux tab label monitor")?;
            Ok(())
        }
        Command::Run => run(&tmux, path),
    }
}

fn title(value: &str, width: usize) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    let clipped = ratatui::text::Span::raw(&clean).width() > width;
    let limit = width.saturating_sub(usize::from(clipped));
    let mut used = 0;
    let mut output = String::new();
    for c in clean.chars() {
        used += ratatui::text::Span::raw(c.to_string()).width();
        if used > limit {
            break;
        }
        output.push(c);
    }
    if clipped {
        output.push('…');
    }
    // The label is inserted as a user option, without E: re-expansion. Escape
    // hashes as well so title text cannot introduce tmux styling directives.
    output.replace('#', "##")
}

fn labels(
    panes: &[Pane],
    public_server: &str,
    projections: &[(String, crate::tmux::TerminalRef)],
    icons: &IconSet,
    width: usize,
) -> HashMap<String, String> {
    let mut windows = BTreeMap::<_, BTreeMap<_, _>>::new();
    for pane in panes.iter().filter(|pane| !pane.dead) {
        let ordinary = pane.server == public_server && pane.managed_project.is_none();
        let location = (!ordinary).then(|| pane.location());
        let windows_for_pane = ordinary.then_some(pane.window.as_str()).into_iter().chain(
            projections
                .iter()
                .filter(|(_, target)| location.as_ref() == Some(target))
                .map(|(window, _)| window.as_str()),
        );
        for window in windows_for_pane {
            for agent in &pane.agents {
                windows
                    .entry(window)
                    .or_default()
                    .insert((pane.index, agent.pid, &agent.provider), (pane, agent));
            }
        }
    }
    windows
        .into_iter()
        .map(|(window, agents)| {
            let mut seen = HashSet::new();
            let parts: Vec<_> = agents
                .values()
                .filter_map(|(pane, agent)| {
                    if !seen.insert((&agent.provider, agent.pid)) {
                        return None;
                    }
                    let (provider, provider_color) = icons.provider(&agent.provider);
                    let color = match agent.state {
                        State::Running => "#a6e3a1",
                        State::Input => "#f9e2af",
                        State::Approval => "#f38ba8",
                        State::Idle => "#89b4fa",
                        State::Unknown => "#7f849c",
                    };
                    let name = if agent.title.is_empty() {
                        &pane.window_name
                    } else {
                        &agent.title
                    };
                    // Theme formats change their default foreground while drawing
                    // tab numbers/separators. Use Muxscope's text color explicitly;
                    // leave the theme's current/inactive background untouched.
                    Some(format!(
                        "#[fg={provider_color}]{} #[fg={color}]{} #[fg=#cdd6f4]{}",
                        provider,
                        icons.state(agent.state),
                        title(name, width)
                    ))
                })
                .collect();
            (window.to_owned(), parts.join(" · "))
        })
        .collect()
}

fn publish(tmux: &Tmux, labels: &HashMap<String, String>) -> Result<()> {
    let windows = tmux.call(&[
        "list-windows",
        "-a",
        "-F",
        &format!("#{{window_id}}\x1f#{{{LABEL}}}"),
    ])?;
    let mut seen = HashSet::new();
    for line in windows.lines() {
        let Some((window, previous)) = line.split_once('\x1f') else {
            continue;
        };
        if !seen.insert(window) {
            continue;
        }
        let next = labels.get(window).map(String::as_str).unwrap_or_default();
        if previous != next {
            // Windows can close between discovery and publishing. The next scan
            // reconciles labels, including cleared or externally changed options.
            let _ = if next.is_empty() {
                tmux.call(&["set-option", "-wuq", "-t", window, LABEL])
            } else {
                tmux.call(&["set-option", "-w", "-t", window, LABEL, next])
            };
        }
    }
    Ok(())
}

fn run(tmux: &Tmux, path: Option<PathBuf>) -> Result<()> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(crate::hud::runtime_file(tmux, "tabs.lock")?)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let result = (|| -> Result<()> {
        let mut config = Config::load(path.clone())?;
        let mut mode = config.icons;
        let mut icons = IconSet::detect(mode);
        let mut monitor = Monitor::default();
        let mut refreshed = Instant::now() - Duration::from_secs(60);
        let mut checked = Instant::now() - Duration::from_secs(60);
        loop {
            if checked.elapsed() >= Duration::from_secs(1) {
                if !tmux
                    .call(&["show-options", "-gqv", ENABLED])
                    .is_ok_and(|v| v.trim() == "1")
                {
                    break;
                }
                checked = Instant::now();
            }
            if refreshed.elapsed() >= Duration::from_millis(config.tabs.refresh_ms) {
                if let Ok(next) = Config::load(path.clone()) {
                    config = next;
                }
                if config.icons != mode {
                    mode = config.icons;
                    icons = IconSet::detect(mode);
                }
                let mut panes = tmux.panes()?;
                monitor.refresh(&mut panes);
                publish(
                    tmux,
                    &labels(
                        &panes,
                        &tmux.server_key()?,
                        &crate::projections::locations(tmux)?,
                        &icons,
                        config.tabs.title_width.into(),
                    ),
                )?;
                refreshed = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    })();
    let _ = publish(tmux, &HashMap::new());
    result
}
