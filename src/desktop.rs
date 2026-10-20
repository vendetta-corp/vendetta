use crate::{config::Hud, tmux::Tmux};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize)]
pub struct Connection {
    instance: String,
    wl_socket: String,
}

impl Connection {
    pub fn apply(&self, command: &mut Command) {
        command
            .env("HYPRLAND_INSTANCE_SIGNATURE", &self.instance)
            .env("WAYLAND_DISPLAY", &self.wl_socket);
    }
}

fn connection(
    instances: &[Connection],
    signature: Option<&str>,
    display: &str,
) -> Result<Connection> {
    let instances: Vec<_> = instances
        .iter()
        .filter(|instance| !instance.instance.is_empty() && !instance.wl_socket.is_empty())
        .collect();
    ensure!(!instances.is_empty(), "No running Hyprland desktop found");
    if let Some(instance) = instances
        .iter()
        .find(|instance| Some(instance.instance.as_str()) == signature)
    {
        return Ok((*instance).clone());
    }
    let matching: Vec<_> = instances
        .iter()
        .filter(|instance| instance.wl_socket == display)
        .collect();
    if matching.len() == 1 {
        return Ok((**matching[0]).clone());
    }
    ensure!(
        instances.len() == 1,
        "Multiple Hyprland desktops are running; set HYPRLAND_INSTANCE_SIGNATURE to the intended instance"
    );
    Ok(instances[0].clone())
}

pub fn check() -> Result<Connection> {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    ensure!(
        !display.is_empty(),
        "The rectangular HUD requires a local Hyprland desktop and Kitty's panel kitten"
    );
    // Long-lived tmux shells retain the old signature after a compositor restart.
    // Resolve a live instance and pass its environment only to HUD subprocesses.
    let instances = json::<Vec<Connection>>(&["-j", "instances"])?;
    let connection = connection(
        &instances,
        std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok().as_deref(),
        &display,
    )?;
    let mut query = Command::new("hyprctl");
    connection.apply(&mut query);
    json_command::<Vec<Monitor>>(query.args(["-j", "monitors"]))?;
    ensure!(
        Command::new("kitten")
            .args(["panel", "--help"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "Kitty's panel kitten is unavailable"
    );
    Ok(connection)
}

fn json<T: serde::de::DeserializeOwned>(args: &[&str]) -> Result<T> {
    json_command(Command::new("hyprctl").args(args))
}

fn json_command<T: serde::de::DeserializeOwned>(command: &mut Command) -> Result<T> {
    let output = command.output().context("Query Hyprland")?;
    ensure!(
        output.status.success(),
        "Hyprland query failed: {}",
        String::from_utf8_lossy(if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        })
        .trim()
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Window {
    pid: u32,
    at: [i32; 2],
    size: [i32; 2],
    monitor: i32,
    hidden: bool,
}

#[derive(Deserialize)]
struct Monitor {
    id: i32,
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
    transform: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Geometry {
    output: String,
    left: i32,
    top: i32,
    width: i32,
    lines: usize,
    font: (Option<u32>, Option<String>),
}

impl Geometry {
    fn settings(&self) -> Vec<String> {
        vec![
            format!("margin-left={}", self.left),
            format!("margin-top={}", self.top),
            format!("columns={}px", self.width),
            format!("lines={}", self.lines),
        ]
    }
}

fn geometry(
    window: &Window,
    monitor: &Monitor,
    config: &Hud,
    rows: usize,
    terminal_rows: u16,
) -> Option<Geometry> {
    if rows == 0
        || window.hidden
        || window.size[0] <= 0
        || window.size[1] <= 0
        || monitor.scale <= 0.0
    {
        return None;
    }
    let (mw, mh) = if monitor.transform % 2 == 1 {
        (monitor.height, monitor.width)
    } else {
        (monitor.width, monitor.height)
    };
    let mw = (f64::from(mw) / monitor.scale).round() as i32;
    let mh = (f64::from(mh) / monitor.scale).round() as i32;
    let margin = i32::from(config.margin_px);
    let width = i32::from(config.width_px)
        .min(window.size[0] - 2 * margin)
        .min(mw);
    // Reserve a conservative amount of vertical room. Let Kitty measure actual
    // line height: estimating pixel height here clips rows at fractional scaling.
    let line_height = config.font_size.map_or_else(
        || window.size[1] as f32 / f32::from(terminal_rows.max(1)),
        |size| size * 2.5,
    );
    let height = ((rows + 2) as f32 * line_height.ceil()).ceil() as i32;
    if width < 160 || height > window.size[1] - 2 * margin || height > mh {
        return None;
    }
    let left = (window.at[0] - monitor.x + window.size[0] - margin - width).clamp(0, mw - width);
    let top = (window.at[1] - monitor.y + margin).clamp(0, mh - height);
    Some(Geometry {
        output: monitor.name.clone(),
        left,
        top,
        width,
        lines: rows + 2,
        font: (
            config.font_size.map(f32::to_bits),
            config.font_family.clone(),
        ),
    })
}

fn descendant(mut pid: u32, ancestor: u32) -> bool {
    if ancestor == 0 {
        return false;
    }
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let parent = stat
            .rsplit_once(')')
            .and_then(|(_, tail)| tail.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u32>().ok());
        let Some(parent) = parent.filter(|parent| *parent > 0 && *parent != pid) else {
            return false;
        };
        pid = parent;
    }
    false
}

fn desired(
    tmux: &Tmux,
    config: &Hud,
    rows: usize,
    choosers: &Path,
    monitors: &mut Option<(Instant, Vec<Monitor>)>,
) -> Result<Option<Geometry>> {
    if rows == 0 {
        return Ok(None);
    }
    let window: Window = json(&["-j", "activewindow"])?;
    if window.pid == 0 || window.hidden {
        return Ok(None);
    }
    let clients = tmux.call(&[
        "list-clients",
        "-F",
        "#{client_pid}\x1f#{client_width}\x1f#{client_height}\x1f#{client_name}\x1f#{window_id}",
    ])?;
    let local_clients: Vec<_> = clients
        .lines()
        .map(|line| line.split('\x1f').collect::<Vec<_>>())
        .filter(|f| {
            f.len() == 5
                && f[1].parse::<u16>().unwrap_or(0) >= config.min_width
                && f[2].parse::<u16>().unwrap_or(0) >= config.min_height
                && descendant(f[0].parse().unwrap_or(0), window.pid)
        })
        .map(|f| (f[3], f[4], f[2].parse::<u16>().unwrap_or(1)))
        .collect();
    let visible_clients: Vec<_> = local_clients
        .iter()
        .map(|(name, window, _)| (*name, *window))
        .collect();
    if local_clients.is_empty()
        || muxscope_ui_common::visibility::visible(
            &muxscope_ui_common::tmux::Tmux::new(tmux.socket.clone()),
            choosers,
            &visible_clients,
        )?
    {
        return Ok(None);
    }
    if monitors
        .as_ref()
        .is_none_or(|(updated, _)| updated.elapsed() >= Duration::from_secs(1))
    {
        *monitors = Some((Instant::now(), json(&["-j", "monitors"])?));
    }
    let monitors = &monitors.as_ref().expect("monitor cache initialized").1;
    Ok(monitors
        .iter()
        .find(|m| m.id == window.monitor)
        .and_then(|m| geometry(&window, m, config, rows, local_clients[0].2)))
}

pub struct Panel {
    child: Option<Child>,
    geometry: Option<Geometry>,
    data: PathBuf,
    socket: PathBuf,
    attempted: Instant,
    monitors: Option<(Instant, Vec<Monitor>)>,
}

impl Panel {
    pub fn new(data: &Path) -> Self {
        Self {
            child: None,
            geometry: None,
            data: data.into(),
            socket: data.with_extension("kitty.sock"),
            attempted: Instant::now() - Duration::from_secs(60),
            monitors: None,
        }
    }

    fn close(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.geometry = None;
        let _ = fs::remove_file(&self.socket);
    }

    pub fn update(&mut self, tmux: &Tmux, config: &Hud, rows: usize) -> Result<bool> {
        let desired = match desired(
            tmux,
            config,
            rows,
            &self.data.with_extension("choosers"),
            &mut self.monitors,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        let Some(geometry) = desired else {
            self.close();
            return Ok(false);
        };
        if self
            .child
            .as_mut()
            .is_some_and(|child| child.try_wait().is_ok_and(|exit| exit.is_some()))
        {
            self.close();
        }
        if self
            .geometry
            .as_ref()
            .is_some_and(|old| old.output != geometry.output || old.font != geometry.font)
        {
            self.close();
        }
        if self.child.is_none() {
            if self.attempted.elapsed() < Duration::from_secs(1) {
                return Ok(true);
            }
            self.attempted = Instant::now();
            let mut command = Command::new("kitten");
            // The owned desktop terminal uses colors for agent states. A CLI
            // launcher's output preferences must not disable that visual UI.
            command.env_remove("NO_COLOR");
            command
                .args([
                    "panel",
                    "--edge=none",
                    "--layer=overlay",
                    "--focus-policy=not-allowed",
                    "--exclusive-zone=-1",
                    "--app-id=muxscope-hud",
                ])
                .arg(format!("--output-name={}", geometry.output))
                .arg(format!("--listen-on=unix:{}", self.socket.display()))
                .args([
                    "-o",
                    "allow_remote_control=socket-only",
                    "-o",
                    "background=#1e1e2e",
                    "-o",
                    "foreground=#cdd6f4",
                    "-o",
                    "window_padding_width=0",
                    "-o",
                    "tab_bar_style=hidden",
                ]);
            if let Some(size) = config.font_size {
                command.arg("-o").arg(format!("font_size={size}"));
            }
            if let Some(family) = &config.font_family {
                command.arg("-o").arg(format!("font_family={family}"));
            }
            for setting in geometry.settings() {
                command.arg(format!("--{setting}"));
            }
            // Keep launching this worker's executable after an atomic install
            // unlinks it. current_exe() then returns a non-executable "(deleted)"
            // path; the PID-qualified proc link remains valid for its lifetime.
            command
                .arg(format!("/proc/{}/exe", std::process::id()))
                .arg("--socket")
                .arg(&tmux.socket)
                .args(["hud", "view"])
                .arg(&self.data)
                .arg(std::process::id().to_string())
                .arg(crate::codex::process_start(std::process::id()))
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            self.child = Some(command.spawn().context("Open rectangular Kitty panel")?);
            self.geometry = Some(geometry);
        } else if self.geometry.as_ref() != Some(&geometry) {
            let output = Command::new("kitten")
                .arg("@")
                .arg("--to")
                .arg(format!("unix:{}", self.socket.display()))
                .args(["resize-os-window", "--action=os-panel", "--incremental"])
                .args(geometry.settings())
                .output()?;
            if !output.status.success() {
                self.close();
                anyhow::bail!("Could not reposition the owned Kitty panel");
            }
            self.geometry = Some(geometry);
        }
        Ok(true)
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.close();
        let _ = fs::remove_file(&self.data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_restarted_desktops_without_guessing_between_multiple_instances() {
        let first = Connection {
            instance: "current".into(),
            wl_socket: "wayland-1".into(),
        };
        let second = Connection {
            instance: "other".into(),
            wl_socket: "wayland-2".into(),
        };
        let instances = [first.clone(), second];
        assert_eq!(
            connection(&instances, Some("current"), "old")
                .unwrap()
                .instance,
            "current"
        );
        assert_eq!(
            connection(&instances, Some("stale"), "wayland-2")
                .unwrap()
                .instance,
            "other"
        );
        assert_eq!(
            connection(&[first], Some("stale"), "old")
                .unwrap()
                .wl_socket,
            "wayland-1"
        );
        assert!(connection(&instances, Some("stale"), "old").is_err());
        assert!(connection(&[], None, "wayland-1").is_err());
    }

    #[test]
    fn rectangle_is_inside_the_terminal_on_scaled_and_offset_monitors() {
        let monitor = Monitor {
            id: 1,
            name: "DP-1".into(),
            x: 2560,
            y: 162,
            width: 5120,
            height: 2160,
            scale: 1.25,
            transform: 0,
        };
        let window = Window {
            pid: 1,
            at: [2600, 200],
            size: [1600, 1000],
            monitor: 1,
            hidden: false,
        };
        let config = Hud::default();
        let rect = geometry(&window, &monitor, &config, 3, 40).unwrap();
        assert_eq!(rect.left, 988);
        assert_eq!(rect.top, 50);
        assert_eq!(rect.width, 640);
        assert_eq!(rect.lines, 5);
        assert!(
            geometry(
                &Window {
                    size: [100, 100],
                    ..window
                },
                &monitor,
                &config,
                3,
                40
            )
            .is_none()
        );
        assert!(geometry(&Window::default(), &monitor, &config, 0, 40).is_none());
        assert!(descendant(std::process::id(), std::process::id()));
        assert!(!descendant(std::process::id(), 0));
    }
}
