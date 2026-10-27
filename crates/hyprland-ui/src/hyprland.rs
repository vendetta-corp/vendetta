//! Hyprland's request socket, for the desktop this process runs on.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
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
    let hypr = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR is not set")?
        .join("hypr");
    let socket = |instance: &PathBuf| instance.join(".socket.sock");
    if let Some(signature) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE") {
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
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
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
    let mut stream = connect()?;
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
    pub name: String,
    pub y: i32,
    #[serde(default)]
    pub focused: bool,
    /// Room other surfaces reserve: left, top, right, bottom.
    #[serde(default)]
    pub reserved: [i32; 4],
}

#[derive(Clone, Debug, Deserialize)]
pub struct Window {
    pub address: String,
    #[serde(default)]
    pub pid: i64,
    /// 0 is the focused window, then older focus; -1 never had it.
    #[serde(default, rename = "focusHistoryID")]
    pub focus_history: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Layer {
    pub y: i32,
    pub h: i32,
    pub namespace: String,
}

#[derive(Deserialize)]
struct Levels {
    levels: BTreeMap<String, Vec<Layer>>,
}

/// Every layer surface, by monitor name.
pub fn layers() -> Result<BTreeMap<String, Vec<Layer>>> {
    let monitors: BTreeMap<String, Levels> = query("layers")?;
    Ok(monitors
        .into_iter()
        .map(|(monitor, levels)| (monitor, levels.levels.into_values().flatten().collect()))
        .collect())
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
        let layers: BTreeMap<String, Levels> = serde_json::from_str(
            r#"{"DP-2":{"levels":{"0":[],"3":[{"address":"0x1","x":7140,"y":52,"w":524,"h":276,"namespace":"muxscope-hud","pid":-1}]}}}"#,
        )
        .unwrap();
        assert_eq!(layers["DP-2"].levels["3"][0].h, 276);
        assert!(valid_address("0x55ad39459e30"));
        assert!(!valid_address("0x1\" }) os.execute(\"x\")"));
        assert!(!valid_address("55ad"));
    }
}
