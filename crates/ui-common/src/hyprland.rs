//! Hyprland's request socket, for the desktop this process runs on or one
//! named by its [`Connection`]: the one Hyprland client, bounded in time and
//! size, with no `hyprctl` to run.
use crate::desktop::Connection;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const IO_TIME: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 8 * 1024 * 1024;

static INSTANCE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The live instance's socket: the one this environment names while it
/// runs, else the one serving this Wayland display, else the only one. A
/// compositor restart leaves long-lived services with an old signature.
fn resolve() -> Result<PathBuf> {
    let hypr = instances()?;
    let socket = |instance: &PathBuf| instance.join(".socket.sock");
    if let Some(signature) = vendetta_instance::var_os("HYPRLAND_INSTANCE_SIGNATURE") {
        let named = hypr.join(signature);
        if UnixStream::connect(socket(&named)).is_ok() {
            return Ok(socket(&named));
        }
    }
    let live: Vec<PathBuf> = fs::read_dir(&hypr)
        .context("No running Hyprland desktop found")?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|instance| UnixStream::connect(socket(instance)).is_ok())
        .collect();
    let display = vendetta_instance::var("WAYLAND_DISPLAY").unwrap_or_default();
    // hyprland.lock: the compositor's pid, then its Wayland display.
    let serving: Vec<&PathBuf> = live
        .iter()
        .filter(|instance| {
            fs::read_to_string(instance.join("hyprland.lock"))
                .is_ok_and(|lock| lock.lines().nth(1) == Some(display.as_str()))
        })
        .collect();
    if let [instance] = serving.as_slice() {
        return Ok(socket(instance));
    }
    match live.as_slice() {
        [instance] => Ok(socket(instance)),
        [] => bail!("No running Hyprland desktop found"),
        _ => bail!("Several Hyprland desktops are running; set HYPRLAND_INSTANCE_SIGNATURE"),
    }
}

/// Where Hyprland keeps its instances.
fn instances() -> Result<PathBuf> {
    Ok(vendetta_instance::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR is not set")?
        .join("hypr"))
}

/// The live desktop, as [`resolve`] finds it, to hand to programs started for it.
pub fn connection() -> Result<Connection> {
    let socket = resolve()?;
    let instance = socket
        .parent()
        .context("Hyprland's socket has no instance")?;
    let lock = fs::read_to_string(instance.join("hyprland.lock"))
        .context("Hyprland's lock file is unreadable")?;
    let wl_socket = lock
        .lines()
        .nth(1)
        .filter(|display| !display.is_empty() && !display.contains('/'))
        .context("Hyprland's lock file names no Wayland display")?;
    Ok(Connection {
        instance: instance
            .file_name()
            .context("Hyprland's instance has no name")?
            .to_string_lossy()
            .into_owned(),
        wl_socket: wl_socket.to_owned(),
    })
}

/// The live desktop's Wayland socket, from the display its lock file names,
/// as an absolute path beside its instance directory.
pub fn display() -> Result<PathBuf> {
    let socket = resolve()?;
    let instance = socket
        .parent()
        .context("Hyprland's socket has no instance")?;
    let lock = fs::read_to_string(instance.join("hyprland.lock"))
        .context("Hyprland's lock file is unreadable")?;
    let display = lock
        .lines()
        .nth(1)
        .filter(|display| !display.is_empty() && !display.contains('/'))
        .context("Hyprland's lock file names no Wayland display")?;
    // The runtime directory holding `hypr`, wherever this one links it from.
    let runtime = fs::canonicalize(instance)?
        .parent()
        .and_then(Path::parent)
        .context("Hyprland's instance is outside a runtime directory")?
        .to_owned();
    Ok(runtime.join(display))
}

fn connect() -> Result<UnixStream> {
    let mut cached = INSTANCE.lock().unwrap();
    if let Some(path) = cached.as_ref()
        && let Ok(stream) = UnixStream::connect(path)
    {
        return Ok(stream);
    }
    let path = resolve()?;
    let stream = UnixStream::connect(&path).context("Hyprland's socket is unavailable")?;
    *cached = Some(path);
    Ok(stream)
}

/// One request, such as `j/monitors`, and Hyprland's whole reply.
pub fn request(command: &str) -> Result<Vec<u8>> {
    exchange(connect()?, command)
}

fn exchange(mut stream: UnixStream, command: &str) -> Result<Vec<u8>> {
    stream.set_read_timeout(Some(IO_TIME))?;
    stream.set_write_timeout(Some(IO_TIME))?;
    stream.write_all(command.as_bytes())?;
    let mut reply = Vec::new();
    stream.take(MAX_REPLY + 1).read_to_end(&mut reply)?;
    ensure!(
        reply.len() as u64 <= MAX_REPLY,
        "Hyprland's reply is too large"
    );
    Ok(reply)
}

pub fn query<T: DeserializeOwned>(what: &str) -> Result<T> {
    serde_json::from_slice(&request(&format!("j/{what}"))?)
        .with_context(|| format!("Hyprland returned invalid {what}"))
}

/// [`query`] on the desktop `connection` names.
pub fn query_at<T: DeserializeOwned>(connection: &Connection, what: &str) -> Result<T> {
    ensure!(
        !connection.instance.is_empty()
            && !connection.instance.contains('/')
            && connection.instance != ".."
            && connection.instance != ".",
        "Invalid Hyprland instance"
    );
    let path = instances()?.join(&connection.instance).join(".socket.sock");
    let stream = UnixStream::connect(&path).context("Hyprland's socket is unavailable")?;
    serde_json::from_slice(&exchange(stream, &format!("j/{what}"))?)
        .with_context(|| format!("Hyprland returned invalid {what}"))
}

/// Run one dispatcher expression, such as `hl.dsp.focus({ ... })`.
pub fn dispatch(expression: &str) -> Result<()> {
    let reply = request(&format!("dispatch {expression}"))?;
    ensure!(
        reply.trim_ascii() == b"ok",
        "Hyprland refused the dispatch: {}",
        String::from_utf8_lossy(&reply).trim()
    );
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
pub struct Monitor {
    #[serde(default)]
    pub id: i32,
    pub name: String,
    #[serde(default)]
    pub x: i32,
    pub y: i32,
    /// In the monitor's own pixels; `scale` divides them into the layout's.
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub focused: bool,
    /// Room other surfaces reserve: left, top, right, bottom.
    #[serde(default)]
    pub reserved: [i32; 4],
    /// Odd turns it a quarter, swapping width and height.
    #[serde(default)]
    pub transform: u8,
}

fn one() -> f64 {
    1.0
}

/// A window; `activewindow` with none focused answers with every field missing.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Window {
    pub address: String,
    pub pid: i64,
    /// 0 is the focused window, then older focus; -1 never had it.
    #[serde(rename = "focusHistoryID")]
    pub focus_history: i64,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub monitor: i32,
    pub hidden: bool,
}

/// A window address safe to name in a dispatcher expression.
pub fn valid_address(value: &str) -> bool {
    value.strip_prefix("0x").is_some_and(|hex| {
        !hex.is_empty() && hex.len() <= 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_and_addresses_are_checked() {
        let monitors: Vec<Monitor> = serde_json::from_str(
            r#"[{"name":"DP-2","x":2560,"y":0,"focused":true,"reserved":[0,36,0,0]}]"#,
        )
        .unwrap();
        assert_eq!(monitors[0].reserved[1], 36);
        let none: Window = serde_json::from_str("{}").unwrap();
        assert_eq!((none.pid, none.hidden), (0, false));
        let window: Window = serde_json::from_str(
            r#"{"address":"0x1","pid":42,"at":[10,20],"size":[800,600],"monitor":1,"hidden":false,"focusHistoryID":0}"#,
        )
        .unwrap();
        assert_eq!((window.pid, window.at, window.monitor), (42, [10, 20], 1));
        assert!(valid_address("0x55ad39459e30"));
        assert!(!valid_address("0x1\" }) os.execute(\"x\")"));
        assert!(!valid_address("55ad"));
    }
}
