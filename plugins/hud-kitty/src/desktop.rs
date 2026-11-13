//! The owned Kitty layer panel: placement over the active local terminal and
//! its lifecycle.
use crate::config::Hud;
use anyhow::{Context, Result};
use muxscope_tmux::Tmux;
use muxscope_ui_common::{
    desktop::{Connection, descendant},
    hyprland::{Monitor, Window, query_at},
    process::process_start,
};
use std::{
    fs,
    io::{ErrorKind, Read},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Placement is rechecked on desktop events, row and chooser changes, and at
/// this cadence for what has no event (terminal resizes, tmux window switches).
const REFRESH: Duration = Duration::from_secs(1);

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

fn desired(
    tmux: &Tmux,
    connection: &Connection,
    config: &Hud,
    rows: usize,
    choosers: &Path,
    monitors: &mut Option<(Instant, Vec<Monitor>)>,
) -> Result<Option<Geometry>> {
    if rows == 0 {
        return Ok(None);
    }
    let window: Window = query_at(connection, "activewindow")?;
    let Some(pid) = u32::try_from(window.pid).ok().filter(|pid| *pid > 0) else {
        return Ok(None);
    };
    if window.hidden {
        return Ok(None);
    }
    let clients = tmux.call(&[
        "list-clients",
        "-F",
        "#{client_pid}\t#{client_width}\t#{client_height}\t#{client_name}\t#{window_id}",
    ])?;
    let local_clients: Vec<_> = clients
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|f| {
            f.len() == 5
                && f[1].parse::<u16>().unwrap_or(0) >= config.min_width
                && f[2].parse::<u16>().unwrap_or(0) >= config.min_height
                && descendant(f[0].parse().unwrap_or(0), pid)
        })
        .map(|f| (f[3], f[4], f[2].parse::<u16>().unwrap_or(1)))
        .collect();
    let visible_clients: Vec<_> = local_clients
        .iter()
        .map(|(name, window, _)| (*name, *window))
        .collect();
    if local_clients.is_empty()
        || muxscope_ui_common::visibility::visible(tmux, choosers, &visible_clients)?
    {
        return Ok(None);
    }
    if monitors
        .as_ref()
        .is_none_or(|(updated, _)| updated.elapsed() >= Duration::from_secs(1))
    {
        *monitors = Some((Instant::now(), query_at(connection, "monitors")?));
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
    events: Events,
    checked: Option<(Instant, usize, Records)>,
}

/// Hyprland's event socket. Without it, every tick counts as an event.
struct Events {
    stream: Option<UnixStream>,
    instance: String,
    connected: Instant,
}

impl Events {
    /// Whether the desktop reported anything since the last call.
    fn pending(&mut self, connection: &Connection) -> bool {
        if self.instance != connection.instance {
            self.instance = connection.instance.clone();
            self.stream = None;
            self.connected = Instant::now() - REFRESH;
        }
        if self.stream.is_none() && self.connected.elapsed() >= REFRESH {
            self.connected = Instant::now();
            self.stream = std::env::var_os("XDG_RUNTIME_DIR")
                .map(|runtime| {
                    Path::new(&runtime)
                        .join("hypr")
                        .join(&connection.instance)
                        .join(".socket2.sock")
                })
                .and_then(|path| UnixStream::connect(path).ok())
                .filter(|stream| stream.set_nonblocking(true).is_ok());
            return true;
        }
        let Some(stream) = self.stream.as_mut() else {
            return true;
        };
        let mut buffer = [0; 8192];
        let mut any = false;
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => any = true,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return any,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        self.stream = None;
        true
    }
}

/// Chooser records by name and modification time.
type Records = Vec<(String, i64, i64)>;

fn records(directory: &Path) -> Records {
    let mut records: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((
                entry.file_name().to_string_lossy().into_owned(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        })
        .collect();
    records.sort();
    records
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
            events: Events {
                stream: None,
                instance: String::new(),
                connected: Instant::now() - REFRESH,
            },
            checked: None,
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

    pub fn update(
        &mut self,
        tmux: &Tmux,
        connection: &Connection,
        config: &Hud,
        rows: usize,
    ) -> Result<bool> {
        let choosers = records(&self.data.with_extension("choosers"));
        let event = self.events.pending(connection);
        if !event
            && self.checked.as_ref().is_some_and(|(at, shown, seen)| {
                at.elapsed() < REFRESH && *shown == rows && *seen == choosers
            })
        {
            return Ok(self.child.is_some());
        }
        self.checked = Some((Instant::now(), rows, choosers));
        let desired = match desired(
            tmux,
            connection,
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
            connection.apply(&mut command);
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
                    "--app-id=muxscope-hud-kitty",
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
                .arg("view")
                .arg(&self.data)
                .arg(std::process::id().to_string())
                .arg(process_start(std::process::id()))
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            self.child = Some(command.spawn().context("Open rectangular Kitty panel")?);
            self.geometry = Some(geometry);
        } else if self.geometry.as_ref() != Some(&geometry) {
            let mut resize = Command::new("kitten");
            connection.apply(&mut resize);
            let output = resize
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
            focused: true,
            reserved: [0; 4],
        };
        let window = Window {
            pid: 1,
            at: [2600, 200],
            size: [1600, 1000],
            monitor: 1,
            ..Window::default()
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
