use crate::runtime::runtime_file;
use anyhow::{Result, ensure};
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

/// Where `muxscope-hud-kitty start` leaves the desktop it resolved for the panel.
pub fn record_path(socket: &Path) -> Result<PathBuf> {
    runtime_file(socket, "desktop.json")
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

/// The live Hyprland desktop, for the Kitty panel: only a local one, with
/// Kitty's panel kitten. Long-lived tmux shells keep an old signature after a
/// compositor restart, so the live one is found and handed only to the
/// panel's own programs.
pub fn check() -> Result<Connection> {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    ensure!(
        !display.is_empty(),
        "The rectangular HUD requires a local Hyprland desktop and Kitty's panel kitten"
    );
    let connection = crate::hyprland::connection()?;
    crate::hyprland::query_at::<serde_json::Value>(&connection, "monitors")?;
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

/// Whether `ancestor` is `pid` or one of its parents.
pub fn descendant(mut pid: u32, ancestor: u32) -> bool {
    if ancestor == 0 {
        return false;
    }
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        let parent = crate::process::info(pid).map(|(parent, _)| parent);
        let Some(parent) = parent.filter(|parent| *parent > 0 && *parent != pid) else {
            return false;
        };
        pid = parent;
    }
    false
}
