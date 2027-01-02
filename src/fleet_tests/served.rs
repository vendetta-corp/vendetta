//! A plugin as a bridge at a socket, so that a test is that plugin.

use super::app_delete::BRIDGE;
use super::*;

/// The coordinator with `plugin` a bridge at the socket returned: what connects
/// there is that plugin to it.
pub(super) fn bridged(dir: &std::path::Path, plugin: &str) -> (Coordinator, PathBuf) {
    bridged_until(dir, plugin, None)
}

/// As [`bridged`]; told to end, the plugin does once `ends` is there.
pub(super) fn bridged_until(
    dir: &std::path::Path,
    plugin: &str,
    ends: Option<&std::path::Path>,
) -> (Coordinator, PathBuf) {
    let (toml, socket) = bridge(dir, plugin, ends);
    (Coordinator::start(&of_coordinator(&toml)), socket)
}

/// `toml` as a coordinator's file has it: its app is `[app]`.
pub(super) fn of_coordinator(toml: &str) -> String {
    toml.replace("[plugins.app]", "[app]")
}

/// The table of a worker's `plugin` that is [`bridged`], and its socket.
pub(super) fn bridge(
    dir: &std::path::Path,
    plugin: &str,
    ends: Option<&std::path::Path>,
) -> (String, PathBuf) {
    let (bridge, socket) = (dir.join("bridge.py"), dir.join("plugin.sock"));
    let ends = ends.map(|ends| {
        let wait =
            format!("import signal, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n{BRIDGE}");
        let until = format!("while not os.path.exists({ends:?}): time.sleep(0.01)\nos._exit(0)");
        wait.replace("os._exit(0)", &until)
    });
    std::fs::write(&bridge, ends.as_deref().unwrap_or(BRIDGE)).unwrap();
    let extra = match plugin {
        "ntfy" => "url = \"https://ntfy.invalid/topic\"\n",
        _ => "",
    };
    let toml = format!(
        "[plugins.{plugin}]\ncommand = [\"python3\", {:?}, {:?}]\n{extra}",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    );
    (toml, socket)
}
