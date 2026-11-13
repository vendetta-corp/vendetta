use std::env;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use muxscope_dictation::frontend::Outcome;
use serde::Deserialize;

use crate::settings::Settings;

const MAX_HYPRCTL_OUTPUT_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowTarget {
    address: String,
    class: String,
    title: String,
    /// The window's process; 0 when Hyprland does not know it.
    pub pid: u32,
}

impl WindowTarget {
    #[cfg(test)]
    pub(crate) fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            class: String::new(),
            title: String::new(),
            pid: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ActiveWindow {
    address: String,
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    pid: i64,
}

pub fn capture_target(config: &Settings) -> Result<WindowTarget> {
    let mut command = Command::new(&config.hyprctl_command);
    command.args(["-j", "activewindow"]);
    let (status, output) = run_with_output(
        &mut command,
        command_timeout(config),
        &config.hyprctl_command,
    )?;
    if !status.success() {
        bail!("hyprctl could not read the active window");
    }
    let active: ActiveWindow =
        serde_json::from_slice(&output).context("hyprctl returned invalid window data")?;
    if !valid_window_address(&active.address) || active.address == "0x0" {
        bail!("there is no active Hyprland window");
    }
    Ok(WindowTarget {
        address: active.address,
        class: active.class,
        title: active.title,
        pid: u32::try_from(active.pid).unwrap_or(0),
    })
}

pub fn deliver(transcript: &str, target: &WindowTarget, config: &Settings) -> Result<Outcome> {
    copy_to_clipboard(transcript, config)?;
    if !config.allow_multiline_paste && transcript.contains(['\r', '\n']) {
        return Ok(Outcome::Multiline);
    }
    if class_is_blocked(target, config) {
        return Ok(Outcome::Blocked);
    }
    if config.paste_delay_ms > 0 {
        thread::sleep(Duration::from_millis(config.paste_delay_ms));
    }

    if config.require_same_window {
        let current = match capture_target(config) {
            Ok(current) => current,
            Err(_) => {
                return Ok(Outcome::TargetUnavailable);
            }
        };
        if delivery_decision(target, &current) != Outcome::Pasted {
            return Ok(Outcome::FocusChanged);
        }
    }

    let dispatch = targeted_paste_dispatch(target, config)?;
    let mut command = Command::new(&config.hyprctl_command);
    command.args(["dispatch", &dispatch]);
    let (status, output) = run_with_output(
        &mut command,
        command_timeout(config),
        &config.hyprctl_command,
    )?;
    if !status.success() || output.as_slice().trim_ascii() != b"ok" {
        return Ok(Outcome::TargetUnavailable);
    }
    Ok(Outcome::Pasted)
}

pub fn copy_only(transcript: &str, config: &Settings) -> Result<Outcome> {
    copy_to_clipboard(transcript, config)?;
    Ok(Outcome::Copied)
}

pub fn delivery_decision(captured: &WindowTarget, current: &WindowTarget) -> Outcome {
    if captured == current {
        Outcome::Pasted
    } else {
        Outcome::FocusChanged
    }
}

pub fn valid_paste_modifiers(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'+' | b'_' | b'-'))
}

pub fn valid_paste_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_'))
}

pub fn command_exists(command: &str) -> bool {
    let command = Path::new(command);
    if command.components().count() > 1 {
        return is_executable_file(command);
    }
    env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
        .map(|directory| directory.join(command))
        .any(|candidate| is_executable_file(&candidate))
}

fn copy_to_clipboard(transcript: &str, config: &Settings) -> Result<()> {
    let timeout = command_timeout(config);
    let deadline = Instant::now() + timeout;
    let mut command = Command::new(&config.wl_copy_command);
    command
        .args(["--type", "text/plain;charset=utf-8"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().context("could not run wl-copy")?;
    let Some(mut stdin) = child.stdin.take() else {
        terminate_child_group(&mut child);
        bail!("wl-copy did not expose standard input");
    };
    let (write_result, written) = mpsc::sync_channel(1);
    let transcript_bytes = transcript.as_bytes().to_vec();
    if let Err(error) = thread::Builder::new()
        .name("dictation-clipboard".into())
        .spawn(move || {
            let result = stdin.write_all(&transcript_bytes);
            let _ = write_result.send(result);
        })
    {
        terminate_child_group(&mut child);
        return Err(error).context("could not start the wl-copy input worker");
    }
    let status = wait_for_child_until(&mut child, deadline, timeout, &config.wl_copy_command)?;
    receive_before_deadline(written, deadline, &mut child, &config.wl_copy_command)
        .context("wl-copy could not read the transcript")??;
    if !status.success() {
        bail!("wl-copy could not set the clipboard");
    }
    Ok(())
}

fn class_is_blocked(target: &WindowTarget, config: &Settings) -> bool {
    config
        .blocked_window_classes
        .iter()
        .any(|blocked| blocked.eq_ignore_ascii_case(&target.class))
}

/// The paste shortcut's modifiers for this window: a terminal's, or the usual.
fn paste_modifiers<'a>(target: &WindowTarget, config: &'a Settings) -> &'a str {
    let terminal = config
        .terminal_window_classes
        .iter()
        .any(|class| class.eq_ignore_ascii_case(&target.class));
    if terminal {
        &config.terminal_paste_modifiers
    } else {
        &config.paste_modifiers
    }
}

fn valid_window_address(value: &str) -> bool {
    value.strip_prefix("0x").is_some_and(|hex| {
        !hex.is_empty() && hex.len() <= 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn targeted_paste_dispatch(target: &WindowTarget, config: &Settings) -> Result<String> {
    let modifiers = paste_modifiers(target, config);
    if !valid_window_address(&target.address)
        || !valid_paste_modifiers(modifiers)
        || !valid_paste_key(&config.paste_key)
    {
        bail!("could not construct a safe targeted Hyprland paste");
    }
    Ok(format!(
        "hl.dsp.send_shortcut({{ mods = \"{}\", key = \"{}\", window = \"address:{}\" }})",
        modifiers, config.paste_key, target.address
    ))
}

fn command_timeout(config: &Settings) -> Duration {
    Duration::from_millis(config.command_timeout_ms)
}

#[cfg(test)]
fn run_for_status(command: &mut Command, timeout: Duration, name: &str) -> Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    command.process_group(0);
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not run {name}"))?;
    wait_for_child_until(&mut child, deadline, timeout, name)
}

fn run_with_output(
    command: &mut Command,
    timeout: Duration,
    name: &str,
) -> Result<(ExitStatus, Vec<u8>)> {
    let deadline = Instant::now() + timeout;
    command.process_group(0);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not run {name}"))?;
    let Some(stdout) = child.stdout.take() else {
        terminate_child_group(&mut child);
        bail!("{name} did not expose standard output");
    };
    let (output_result, output_receiver) = mpsc::sync_channel(1);
    if let Err(error) = thread::Builder::new()
        .name("dictation-command-output".into())
        .spawn(move || {
            let mut output = Vec::new();
            let result = stdout
                .take(MAX_HYPRCTL_OUTPUT_BYTES + 1)
                .read_to_end(&mut output)
                .map(|_| output);
            let _ = output_result.send(result);
        })
    {
        terminate_child_group(&mut child);
        return Err(error).with_context(|| format!("could not start the {name} output worker"));
    }
    let status = wait_for_child_until(&mut child, deadline, timeout, name)?;
    let output = receive_before_deadline(output_receiver, deadline, &mut child, name)
        .with_context(|| format!("{name} output was not available"))??;
    if output.len() as u64 > MAX_HYPRCTL_OUTPUT_BYTES {
        bail!("{name} returned unexpectedly large output");
    }
    Ok((status, output))
}

fn receive_before_deadline<T>(
    receiver: Receiver<T>,
    deadline: Instant,
    child: &mut Child,
    name: &str,
) -> Result<T> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(remaining) {
        Ok(value) => Ok(value),
        Err(RecvTimeoutError::Timeout) => {
            terminate_child_group(child);
            bail!("{name} retained an I/O pipe beyond its deadline");
        }
        Err(RecvTimeoutError::Disconnected) => {
            terminate_child_group(child);
            bail!("{name} I/O worker stopped unexpectedly");
        }
    }
}

fn wait_for_child_until(
    child: &mut Child,
    deadline: Instant,
    timeout: Duration,
    name: &str,
) -> Result<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                terminate_child_group(child);
                bail!("{name} timed out after {} ms", timeout.as_millis());
            }
            Err(error) => {
                terminate_child_group(child);
                return Err(error).with_context(|| format!("could not wait for {name}"));
            }
        }
    }
}

fn terminate_child_group(child: &mut Child) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if let Ok(raw_pid) = i32::try_from(child.id()) {
        // The child leads its own process group; take its descendants too.
        // SAFETY: kill takes plain integers and reads no memory.
        unsafe { kill(-raw_pid, 9) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    use tempfile::tempdir;

    use super::*;

    /// An executable script, written by another process: had this one held
    /// it open, a test forking meanwhile could keep it busy when it runs.
    #[cfg(unix)]
    fn executable(path: &std::path::Path, body: &str) {
        use std::io::Write;
        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
    }

    #[test]
    fn focus_change_falls_back_to_clipboard() {
        let captured = WindowTarget::new("0xabc");
        let current = WindowTarget::new("0xdef");

        assert_eq!(
            delivery_decision(&captured, &current),
            Outcome::FocusChanged
        );
    }

    #[test]
    fn exact_target_allows_paste() {
        let target = WindowTarget::new("0xabc");

        assert_eq!(delivery_decision(&target, &target), Outcome::Pasted);
    }

    #[test]
    fn paste_dispatch_targets_the_captured_address_without_enter() {
        let target = WindowTarget::new("0xabc");
        let dispatch = targeted_paste_dispatch(&target, &Settings::default()).unwrap();

        assert_eq!(
            dispatch,
            "hl.dsp.send_shortcut({ mods = \"CTRL\", key = \"V\", window = \"address:0xabc\" })"
        );
        assert!(!dispatch.contains("Return"));
    }

    #[test]
    fn terminals_paste_with_ctrl_shift() {
        let terminal = WindowTarget {
            class: "Kitty".into(),
            ..WindowTarget::new("0xabc")
        };
        let config = Settings::default();
        assert!(
            targeted_paste_dispatch(&terminal, &config)
                .unwrap()
                .contains("mods = \"CTRL SHIFT\"")
        );
        let editor = WindowTarget {
            class: "org.gnome.TextEditor".into(),
            ..WindowTarget::new("0xabc")
        };
        assert!(
            targeted_paste_dispatch(&editor, &config)
                .unwrap()
                .contains("mods = \"CTRL\"")
        );
        let none = Settings {
            terminal_window_classes: Vec::new(),
            ..Settings::default()
        };
        assert!(
            targeted_paste_dispatch(&terminal, &none)
                .unwrap()
                .contains("mods = \"CTRL\"")
        );
    }

    #[test]
    fn paste_dispatch_rejects_lua_injection_and_invalid_addresses() {
        let config = Settings {
            paste_key: "V\" }) os.execute(\"bad\")".into(),
            ..Settings::default()
        };
        assert!(targeted_paste_dispatch(&WindowTarget::new("0xabc"), &config).is_err());
        assert!(
            targeted_paste_dispatch(
                &WindowTarget::new("0xabc\" }) os.execute(\"bad\")"),
                &Settings::default()
            )
            .is_err()
        );
    }

    #[test]
    fn title_change_falls_back_to_clipboard() {
        let captured = WindowTarget {
            address: "0xabc".into(),
            class: "editor".into(),
            title: "one.txt".into(),
            pid: 42,
        };
        let current = WindowTarget {
            title: "two.txt".into(),
            ..captured.clone()
        };

        assert_eq!(
            delivery_decision(&captured, &current),
            Outcome::FocusChanged
        );
    }

    #[test]
    fn blocked_class_is_case_insensitive() {
        let target = WindowTarget {
            address: "0xabc".into(),
            class: "PasswordManager".into(),
            title: "Vault".into(),
            pid: 42,
        };
        let config = Settings {
            blocked_window_classes: vec!["passwordmanager".into()],
            ..Settings::default()
        };

        assert!(class_is_blocked(&target, &config));
    }

    #[cfg(unix)]
    #[test]
    fn command_check_requires_executable_permission() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("tool");
        fs::write(&path, b"fixture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!command_exists(path.to_str().unwrap()));

        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(command_exists(path.to_str().unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn current_window_lookup_is_optional_and_fails_clipboard_only() {
        let directory = tempdir().unwrap();
        let helper = directory.path().join("desktop-helper");
        executable(
            &helper,
            r#"#!/bin/sh
case "$1" in
  --type) cat >/dev/null ;;
  -j) exit 9 ;;
  dispatch) printf 'ok\n' ;;
  *) exit 10 ;;
esac
"#,
        );
        let helper = helper.to_string_lossy().into_owned();
        let mut config = Settings {
            require_same_window: false,
            paste_delay_ms: 0,
            command_timeout_ms: 5_000,
            hyprctl_command: helper.clone(),
            wl_copy_command: helper,
            ..Settings::default()
        };
        let target = WindowTarget::new("0xabc");

        assert_eq!(deliver("hello", &target, &config).unwrap(), Outcome::Pasted);

        config.require_same_window = true;
        assert_eq!(
            deliver("hello", &target, &config).unwrap(),
            Outcome::TargetUnavailable
        );
    }

    #[cfg(unix)]
    #[test]
    fn child_process_is_killed_at_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 1"]);

        let error = run_for_status(&mut command, Duration::from_millis(10), "fixture")
            .unwrap_err()
            .to_string();

        assert!(error.contains("timed out"));
    }

    #[cfg(unix)]
    #[test]
    fn descendant_cannot_hold_an_output_pipe_past_the_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "(sleep 5) >&1 & exit 0"]);
        let started = Instant::now();

        let error =
            run_with_output(&mut command, Duration::from_millis(50), "fixture").unwrap_err();
        let error = format!("{error:#}");

        assert!(error.contains("beyond its deadline"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn descendant_cannot_hold_clipboard_input_past_the_deadline() {
        let directory = tempdir().unwrap();
        let helper = directory.path().join("clipboard-helper");
        executable(&helper, "#!/bin/sh\nexec 3<&0\n(sleep 5) <&3 &\nexit 0\n");
        let config = Settings {
            wl_copy_command: helper.to_string_lossy().into_owned(),
            command_timeout_ms: 50,
            ..Settings::default()
        };
        let transcript = "x".repeat(2 * 1024 * 1024);
        let started = Instant::now();

        let error = copy_to_clipboard(&transcript, &config).unwrap_err();
        let error = format!("{error:#}");

        assert!(error.contains("beyond its deadline"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
