use crate::{runtime::runtime_file, tmux::Tmux};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Connection {
    pub instance: String,
    pub wl_socket: String,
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

/// Where `muxscope hud-kitty start` leaves the desktop it resolved for the panel.
pub fn record_path(tmux: &Tmux) -> Result<PathBuf> {
    runtime_file(tmux, "desktop.json")
}

/// Privately record the resolved desktop for the panel plugin to use.
pub fn save(path: &Path, connection: &Connection) -> Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(connection)?)?;
    drop(file);
    fs::rename(temporary, path)?;
    Ok(())
}

pub fn load(path: &Path) -> Option<Connection> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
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

/// A `hyprctl -j` query against the given desktop, or the ambient one.
pub fn query<T: serde::de::DeserializeOwned>(
    connection: Option<&Connection>,
    args: &[&str],
) -> Result<T> {
    let mut command = Command::new("hyprctl");
    if let Some(connection) = connection {
        connection.apply(&mut command);
    }
    json_command(command.args(args))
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
pub struct Window {
    pub pid: u32,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub monitor: i32,
    pub hidden: bool,
}

#[derive(Deserialize)]
pub struct Monitor {
    pub id: i32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub transform: u8,
}

/// Whether `ancestor` is `pid` or one of its parents.
pub fn descendant(mut pid: u32, ancestor: u32) -> bool {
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
}
