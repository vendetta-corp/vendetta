//! Native project agent panes. A gate preserves the root PID across exec so
//! provenance is installed before providers or their hooks can run.
use crate::{LaunchDestination, LaunchReceipt, Tmux, server_identity, server_parts};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};
use vendetta_protocol_rt::{acting, process::process_start, unknown};

pub const WINDOW_OPTION: &str = "@vendetta_agents";
const METADATA: &str = "@vendetta_launch";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    owner: String,
    project: String,
    pid: u32,
    start: String,
}

pub(crate) fn valid_owner(owner: &str) -> bool {
    owner.strip_prefix("v1-").is_some_and(|token| {
        token.len() == 36 && token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    })
}

fn project_at(owner: &str, metadata: &str, pid: u32, start: &str) -> Option<String> {
    if !valid_owner(owner) || start.is_empty() {
        return None;
    }
    let saved: Provenance = serde_json::from_str(metadata).ok()?;
    (saved.owner == owner
        && saved.pid == pid
        && saved.start == start
        && !saved.project.is_empty()
        && !saved.project.chars().any(char::is_control))
    .then_some(saved.project)
}

pub(crate) fn project(owner: &str, metadata: &str, pid: u32) -> Option<String> {
    if metadata.is_empty() || !valid_owner(owner) {
        return None;
    }
    project_at(owner, metadata, pid, &process_start(pid))
}

// A single permanent filesystem lock also serializes aliases of the same socket
// and startup before a tmux server exists. Never unlink a lock with waiters.
pub(crate) struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
pub(crate) fn lock() -> Result<Lock> {
    let dir = vendetta_protocol_rt::state_directory().join("managed-storage");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    let uid = vendetta_protocol_rt::process::uid();
    ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "Managed storage lock directory must be private and owned"
    );
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("launch.lock"))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "Managed storage lock must be a private owned regular file"
    );
    file.lock()?;
    Ok(Lock(file))
}

pub(crate) fn quote(value: &str) -> String {
    let mut quoted = Vec::new();
    append_quoted(&mut quoted, value.as_bytes());
    String::from_utf8(quoted).expect("quoting adds ASCII between characters")
}
pub fn queue(args: &[&str]) -> String {
    args.iter()
        .map(|arg| quote(arg))
        .collect::<Vec<_>>()
        .join(" ")
}
fn id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
pub(crate) fn nonce() -> Result<String> {
    vendetta_protocol_rt::process::uuid()
}

fn launch_environment(
    public: &Tmux,
    destination: &LaunchDestination<'_>,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::unix::ffi::OsStrExt;
    let mut environment = session_environment(public, destination)?;
    environment
        .retain(|(name, _)| shell_name(name.as_bytes()) && !SSH_KEYS.iter().any(|key| name == key));
    Ok(environment)
}

/// What tmux sets in each pane itself. The terminal the server was started from has its
/// own, which this host's tmux, run by the pane's gate, may not know.
const TERMINAL_KEYS: [&str; 4] = ["TERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "COLORTERM"];

/// What says a process runs in an SSH session. Agents run on this host, not
/// in the session of the client that last attached (a phone over SSH): agy
/// takes one for a host without a keyring and reads its login from a file.
const SSH_KEYS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

fn session_environment(
    public: &Tmux,
    destination: &LaunchDestination<'_>,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    if !public.server_running()? {
        return Ok(std::env::vars_os()
            .filter(|(key, _)| key != "TMUX" && key != "TMUX_PANE")
            .collect());
    }
    let LaunchDestination::Existing { session_id, .. } = destination else {
        return tmux_environment(public, None);
    };
    // What a process tmux starts in that session gets: the global environment
    // with the session's own changes over it. Read from tmux itself, never by
    // a job in the session, so it needs no GNU tools (macOS has neither
    // `timeout` nor a `dd` with `conv=nocreat`).
    let server = public.server_key()?;
    let mut environment = tmux_environment(public, Some(session_id))?;
    ensure!(
        public.server_key()? == server,
        "Public environment server changed"
    );
    if DISPLAY_KEYS
        .iter()
        .any(|key| !environment.iter().any(|(name, _)| name == key))
    {
        restore_display(&mut environment, &tmux_environment(public, None)?);
    }
    Ok(environment)
}

/// The local desktop's display. Agents always run on this host, so their
/// clipboard (image paste) is the desktop's even when the session's last
/// client, such as an SSH attach from a phone, removed these from its environment.
const DISPLAY_KEYS: [&str; 3] = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

fn restore_display(
    environment: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
    global: &[(std::ffi::OsString, std::ffi::OsString)],
) {
    for key in DISPLAY_KEYS {
        if environment.iter().any(|(name, _)| name == key) {
            continue;
        }
        if let Some(entry) = global.iter().find(|(name, _)| name == key) {
            environment.push(entry.clone());
        }
    }
}

/// A name a shell variable can have. tmux keeps any, such as the
/// `BASH_FUNC_which%%` of an exported bash function; agents start without those.
fn shell_name(name: &[u8]) -> bool {
    name.first().is_some_and(|byte| !byte.is_ascii_digit())
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// One entry of a tmux environment: its name, and its value unless removed.
type Entry = (Vec<u8>, Option<Vec<u8>>);

/// The server's global environment, then `session`'s changes to it.
fn environment_entries(public: &Tmux, session: Option<&str>) -> Result<Vec<Entry>> {
    let mut scopes = vec![("global", vec!["show-environment", "-g", "-s"])];
    if let Some(session) = session {
        scopes.push(("session's", vec!["show-environment", "-s", "-t", session]));
    }
    let mut entries = Vec::new();
    for (scope, args) in scopes {
        let output = public.command().args(&args).output()?;
        ensure!(
            output.status.success(),
            "Cannot read the {scope} environment"
        );
        entries.extend(parse_entries(&output.stdout)?);
    }
    Ok(entries)
}

/// Reads `show-environment -s`: `NAME="value"; export NAME;`, and `unset NAME;`
/// for a removed name. A shell would refuse the names [`shell_name`] does.
fn parse_entries(mut data: &[u8]) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    while !data.is_empty() {
        // Never the entry itself: it can hold a credential.
        let (entry, rest) = parse_assigned(data)
            .or_else(|| parse_removed(data))
            .context("Invalid tmux environment entry")?;
        entries.push(entry);
        data = rest;
    }
    Ok(entries)
}

/// The entry `data` starts with, and what follows it. A name can hold a newline
/// but no `=`, so what stands before the first `="` counts only if exported.
fn parse_assigned(data: &[u8]) -> Option<(Entry, &[u8])> {
    let at = data.windows(2).position(|pair| pair == b"=\"")?;
    let name = &data[..at];
    let (value, rest) = parse_value(&data[at + 2..])?;
    let rest = rest
        .strip_prefix(b"; export ")?
        .strip_prefix(name)?
        .strip_prefix(b";\n")?;
    Some(((name.to_vec(), Some(value)), rest))
}

fn parse_removed(data: &[u8]) -> Option<(Entry, &[u8])> {
    let data = data.strip_prefix(b"unset ")?;
    let end = data.windows(2).position(|pair| pair == b";\n")?;
    Some(((data[..end].to_vec(), None), &data[end + 2..]))
}

/// A value up to its closing quote, and what follows that. A backslash stands
/// before each `$`, backtick, `"` and `\`; tmux 3.3 to 3.5 also write control
/// characters and bytes that are no UTF-8 as C escapes.
fn parse_value(mut data: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut value = Vec::new();
    loop {
        let (byte, rest) = data.split_first()?;
        data = rest;
        if *byte == b'"' {
            return Some((value, data));
        }
        if *byte != b'\\' {
            value.push(*byte);
            continue;
        }
        if let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', rest @ ..] = data {
            value.push((a - b'0') << 6 | (b - b'0') << 3 | (c - b'0'));
            data = rest;
            continue;
        }
        let (escaped, rest) = data.split_first()?;
        data = rest;
        value.push(match escaped {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            byte => *byte,
        });
    }
}

// A new project session starts from the server's global environment, as a
// client-less new-session would; a launch into an existing session from the
// global environment with that session's changes (`session`), as tmux gives
// the processes it starts there. run-shell without a target borrows whichever
// session tmux picks, and a session created without a display would spread
// its removed DISPLAY/WAYLAND_DISPLAY to every project launched after it.
fn tmux_environment(
    public: &Tmux,
    session: Option<&str>,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::unix::ffi::OsStringExt;
    // A later entry, the session's, takes the place of an earlier one.
    let entries: std::collections::BTreeMap<_, _> =
        environment_entries(public, session)?.into_iter().collect();
    Ok(entries
        .into_iter()
        .filter(|(name, _)| name != b"TMUX" && name != b"TMUX_PANE")
        .filter_map(|(name, value)| {
            Some((
                std::ffi::OsString::from_vec(name),
                std::ffi::OsString::from_vec(value?),
            ))
        })
        .collect())
}

// The pane gets the tmux environment by itself, or, with no server yet, the one
// this launch's tmux starts it with. What differs goes in -e options: those are
// not part of pane_start_command, and tmux takes at most 16 KB in one command.
// Never embed captured credentials in the gate's retained shell command or change
// public environment options. tmux environ_put ignores bare NAME, so absent keys
// need env -u.
fn inherit_environment(
    tmux: &Tmux,
    destination: &LaunchDestination<'_>,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    args: &mut Vec<std::ffi::OsString>,
) -> Result<std::ffi::OsString> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    // sh can be bash, which takes a function named tmux from the environment.
    let mut script = b"unset -f tmux; tmux -S \"$1\" wait-for \"$2\" && \
        { shift 2; exec /usr/bin/env"
        .to_vec();
    if tmux.server_running()? {
        let session = match destination {
            LaunchDestination::Existing { session_id, .. } => Some(*session_id),
            LaunchDestination::New { .. } => None,
        };
        let given: std::collections::BTreeMap<_, _> =
            environment_entries(tmux, session)?.into_iter().collect();
        let changed: Vec<_> = environment
            .iter()
            .filter(|(name, value)| {
                given.get(name.as_bytes()).and_then(Option::as_deref) != Some(value.as_bytes())
            })
            .cloned()
            .collect();
        environment_options(&changed, args);
        for name in given.keys() {
            // tmux gives the pane these itself; env takes no empty name.
            let kept = name.is_empty()
                || name == b"TMUX"
                || name == b"TMUX_PANE"
                || TERMINAL_KEYS.iter().any(|key| name == key.as_bytes())
                || environment.iter().any(|(key, _)| key.as_bytes() == name);
            if !kept {
                script.extend_from_slice(b" -u '");
                script.extend_from_slice(
                    &name
                        .split(|byte| *byte == b'\'')
                        .collect::<Vec<_>>()
                        .join(&br"'\''"[..]),
                );
                script.push(b'\'');
            }
        }
    }
    script.extend_from_slice(b" -- \"$@\"; }");
    Ok(std::ffi::OsString::from_vec(script))
}

fn environment_options(
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    args: &mut Vec<std::ffi::OsString>,
) {
    for (key, value) in environment {
        if TERMINAL_KEYS.iter().any(|name| key == name) {
            continue;
        }
        let mut assignment = key.clone();
        assignment.push("=");
        assignment.push(value);
        args.push("-e".into());
        args.push(assignment);
    }
}

/// Quotes `value` for a tmux command. Inside quotes tmux still joins a line that
/// ends in a backslash with the next, drops a line's indentation and comment
/// lines, and ends at a 0xff byte, so newlines and that byte stand outside them.
fn append_quoted(output: &mut Vec<u8>, value: &[u8]) {
    output.push(b'\'');
    for byte in value {
        match byte {
            b'\'' => output.extend_from_slice(br"'\''"),
            b'\n' => output.extend_from_slice(br"'\n'"),
            0xff => output.extend_from_slice(br"'\377'"),
            _ => output.push(*byte),
        }
    }
    output.push(b'\'');
}

fn queue_os(args: &[std::ffi::OsString]) -> std::ffi::OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut output = Vec::new();
    for arg in args {
        if !output.is_empty() {
            output.push(b' ');
        }
        append_quoted(&mut output, arg.as_bytes());
    }
    std::ffi::OsString::from_vec(output)
}

/// The size a detached project's Agents tab is made, and grown to.
const DETACHED_WIDTH: &str = "160";
const DETACHED_HEIGHT: &str = "44";

/// The size an Agents tab no client shows grows to before another agent
/// splits it, when it is smaller.
fn detached_growth(attached: &str, width: &str, height: &str) -> Option<(String, String)> {
    let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
        return None;
    };
    let (least_width, least_height): (u32, u32) =
        (DETACHED_WIDTH.parse().ok()?, DETACHED_HEIGHT.parse().ok()?);
    (attached == "0" && (width < least_width || height < least_height)).then(|| {
        (
            width.max(least_width).to_string(),
            height.max(least_height).to_string(),
        )
    })
}

// window_layout describes the underlying (not zoomed) geometry. Split the
// largest available leaf, not the selected/zoomed pane repeatedly. Keeping at
// least three rows per pane leaves room for configured pane-border status.
fn split_target(layout: &str) -> Option<(String, &'static str)> {
    let mut best = None;
    let mut area = 0u64;
    for (pane, width, height) in panes(layout)? {
        let direction = if width >= 7 && (width >= height.saturating_mul(2) || height < 7) {
            "-h"
        } else if height >= 7 {
            "-v"
        } else {
            continue;
        };
        let size = u64::from(width) * u64::from(height);
        if size > area {
            area = size;
            best = Some((pane, direction));
        }
    }
    best
}

/// Each pane's ID, width, and height in a `window_layout`, in layout order:
/// tmux 3.8's JSON, or the older `checksum,WxH,x,y{...}` form.
fn panes(layout: &str) -> Option<Vec<(String, u32, u32)>> {
    let mut panes = Vec::new();
    if layout.starts_with('{') {
        let layout: serde_json::Value = serde_json::from_str(layout).ok()?;
        let mut pending = vec![layout.get("L")?];
        while let Some(node) = pending.pop() {
            if let Some(children) = node.get("c").and_then(serde_json::Value::as_array) {
                pending.extend(children.iter().rev());
                continue;
            }
            let pane = node.get("I").and_then(serde_json::Value::as_str);
            let size = |key| node.get(key)?.as_u64()?.try_into().ok();
            if node.get("t").and_then(serde_json::Value::as_str) == Some("p")
                && let (Some(pane), Some(width), Some(height)) = (pane, size("w"), size("h"))
                && id(pane, '%')
            {
                panes.push((pane.to_owned(), width, height));
            }
        }
        return Some(panes);
    }
    let (_, layout) = layout.split_once(',')?;
    for group in layout.split(['{', '}', '[', ']']) {
        let fields: Vec<_> = group.split(',').collect();
        for (index, field) in fields.iter().enumerate() {
            let Some((width, height)) = field.split_once('x') else {
                continue;
            };
            let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
                continue;
            };
            let Some(pane) = fields.get(index + 3) else {
                continue;
            };
            if pane.is_empty() || !pane.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            panes.push((format!("%{pane}"), width, height));
        }
    }
    Some(panes)
}

pub(crate) fn launch(
    tmux: &Tmux,
    cwd: &str,
    project: &str,
    destination: &LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    let _lock = lock()?;
    // Named launches (including resume and schedules) reuse a real project.
    // Resolve under the launch lock before capturing its session environment.
    let existing = if let LaunchDestination::New { name } = destination
        && tmux.server_running()?
    {
        let server = tmux.server_key()?;
        let sessions = tmux.call(&["list-sessions", "-F", "#{session_id}\t#{session_name}"])?;
        sessions
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(session, candidate)| id(session, '$') && candidate == name)
            .map(|(session, _)| (server, session.to_owned()))
    } else {
        None
    };
    let resolved;
    let destination = if let Some((server, session_id)) = &existing {
        resolved = LaunchDestination::Existing { server, session_id };
        &resolved
    } else {
        destination
    };
    if let LaunchDestination::Existing { server, session_id } = destination {
        ensure!(
            tmux.server_key()? == *server,
            "Selected public server changed"
        );
        ensure!(
            tmux.raw_panes::<()>()?
                .iter()
                .any(|pane| pane.session == *session_id),
            "Selected project disappeared"
        );
    }
    ensure!(!command.is_empty(), "Missing agent command");
    let environment = launch_environment(tmux, destination)?;
    let current = if tmux.server_running()? {
        Some(tmux.server_key()?)
    } else {
        None
    };
    if let LaunchDestination::Existing { server, .. } = destination {
        ensure!(
            current.as_deref() == Some(*server),
            "Selected public server changed"
        );
    }
    let mut owner = format!("v1-{}", nonce()?);
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut expected_window = None;
    let mut zoom_singleton = false;
    match destination {
        LaunchDestination::New { name } => {
            args.extend(["new-session", "-d", "-s"].map(std::ffi::OsString::from));
            args.push(name.replace('#', "##").into());
            args.extend(["-n", "Agents"].map(std::ffi::OsString::from));
            // No client sizes a detached session: tmux's 80x24 leaves each
            // agent a sliver once a few share the tab.
            args.extend(
                ["-x", DETACHED_WIDTH, "-y", DETACHED_HEIGHT].map(std::ffi::OsString::from),
            );
        }
        LaunchDestination::Existing { session_id, .. } => {
            let windows = tmux.call(&[
                "list-windows", "-t", session_id, "-F",
                "#{window_id}\t#{window_index}\t#{@vendetta_agents}\t#{window_layout}\t#{window_linked_sessions}\t#{session_attached}\t#{window_width}\t#{window_height}",
            ])?;
            let mut owned = None;
            let mut zero = false;
            for line in windows.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                ensure!(fields.len() == 8, "Invalid project window identity");
                zero |= fields[1] == "0";
                if fields[2].is_empty() {
                    continue;
                }
                ensure!(valid_owner(fields[2]), "Invalid Agents window ownership");
                ensure!(owned.is_none(), "Multiple owned Agents windows in project");
                ensure!(fields[4] == "1", "Agents window is linked across projects");
                owned = Some(fields);
            }
            if let Some(fields) = owned {
                let mut layout = fields[3].to_owned();
                if let Some((width, height)) = detached_growth(fields[5], fields[6], fields[7]) {
                    // Grown for no client before it splits; resize-window
                    // leaves the size set by hand, so a client showing it
                    // again sizes it as before.
                    layout = tmux
                        .call(&[
                            "resize-window",
                            "-t",
                            fields[0],
                            "-x",
                            &width,
                            "-y",
                            &height,
                            ";",
                            "set-option",
                            "-wu",
                            "-t",
                            fields[0],
                            "window-size",
                            ";",
                            "display-message",
                            "-p",
                            "-t",
                            fields[0],
                            "#{window_layout}",
                        ])?
                        .trim()
                        .to_owned();
                }
                let (pane, direction) = split_target(&layout)
                    .context("Agents window has no room for another pane; enlarge the window")?;
                owner = fields[2].into();
                expected_window = Some(fields[0].to_owned());
                zoom_singleton = !layout.contains(['{', '[']);
                args.extend(
                    ["split-window", "-d", "-Z", direction, "-t", &pane]
                        .map(std::ffi::OsString::from),
                );
            } else {
                args.extend(
                    [
                        "new-window",
                        "-d",
                        "-n",
                        "Agents",
                        "-t",
                        &format!("{session_id}:0"),
                    ]
                    .map(std::ffi::OsString::from),
                );
                if zero {
                    // tmux inserts before index zero and shifts occupied indexes,
                    // preserving window IDs, contents and client selections.
                    args.push("-b".into());
                }
            }
        }
    }
    let channel = format!("vendetta-launch-{}", nonce()?);
    let socket_path = if tmux.socket.is_absolute() {
        tmux.socket.clone()
    } else {
        std::env::current_dir()?.join(&tmux.socket)
    };
    let socket = socket_path.to_str().context("Non-UTF8 tmux socket")?;
    let cwd = cwd.replace('#', "##");
    let gate = inherit_environment(tmux, destination, &environment, &mut args)?;
    args.extend(
        [
            "-P",
            "-F",
            "#{session_id}:#{window_id}.#{pane_id}\t#{socket_path},#{pid}\t#{pane_pid}",
            "-c",
            &cwd,
            "--",
            "/bin/sh",
            "-c",
        ]
        .map(std::ffi::OsString::from),
    );
    args.push(gate);
    args.extend(["vendetta-launch", socket, &channel].map(std::ffi::OsString::from));
    args.extend(command.iter().map(|arg| std::ffi::OsString::from(*arg)));
    let mut launch = tmux.command();
    launch.env_clear().envs(environment);
    if let Some(server) = &current {
        let (_, pid, _, _) = server_parts(server).context("Invalid public server identity")?;
        launch
            .args(["if-shell", "-F", &format!("#{{==:#{{pid}},{pid}}}")])
            .arg(queue_os(&args));
    } else {
        // Direct argv treats a trailing semicolon as a command separator.
        // Queued commands above already protect it through quoting.
        use std::os::unix::ffi::OsStringExt;
        for arg in args {
            let mut bytes = arg.into_vec();
            if bytes.last() == Some(&b';') {
                bytes.insert(bytes.len() - 1, b'\\');
            }
            launch.arg(std::ffi::OsString::from_vec(bytes));
        }
    }
    if current.is_none() {
        tmux.prepare_socket_folder()
            .context("Managed launch did not start")?;
    }
    let output = launch
        .output()
        .context("Managed launch may have started; do not replay")
        .map_err(unknown)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        // With no server before and none after, nothing of this launch runs:
        // its pane would hold the server open on the gate.
        if current.is_none() && matches!(tmux.server_running(), Ok(false)) {
            bail!("Managed launch did not start: {}", error.trim());
        }
        return Err(unknown(anyhow!(
            "Managed launch may have started; do not replay: {error}"
        )));
    }
    // The pane is there, and its gate may open: nothing past here is a refusal.
    acting(|| {
        let launched =
            String::from_utf8(output.stdout).context("Invalid launch identity; do not replay")?;
        let fields: Vec<_> = launched.trim_end_matches('\n').split('\t').collect();
        ensure!(
            fields.len() == 3,
            "Managed launch returned no identity; do not replay"
        );
        let target = fields[0];
        let (session, rest) = target
            .split_once(':')
            .context("Invalid managed target; do not replay")?;
        let (window, pane) = rest
            .split_once('.')
            .context("Invalid managed target; do not replay")?;
        ensure!(
            id(session, '$') && id(window, '@') && id(pane, '%'),
            "Invalid managed target; do not replay"
        );
        let server_key = server_identity(fields[1]);
        let (_, server_pid, start, boot) =
            server_parts(&server_key).context("Missing launch server identity; do not replay")?;
        ensure!(
            !start.is_empty()
                && boot.is_some()
                && current
                    .as_ref()
                    .is_none_or(|expected| *expected == server_key),
            "Managed launch server changed; do not replay"
        );
        let pid: u32 = fields[2].parse()?;
        let start = process_start(pid);
        ensure!(
            !start.is_empty(),
            "Managed root process unavailable; gate remains closed; do not replay"
        );
        if let LaunchDestination::Existing { session_id, .. } = destination {
            ensure!(
                session == *session_id,
                "Managed project changed; gate remains closed"
            );
        }
        ensure!(
            expected_window
                .as_deref()
                .is_none_or(|expected| expected == window),
            "Agents window changed; gate remains closed"
        );
        let metadata = serde_json::to_string(&Provenance {
            owner: owner.clone(),
            project: project.into(),
            pid,
            start,
        })?;
        // Native panes retain live scrollback across switches and disappear on exit;
        // no dead panes or placeholder shells accumulate. All other terminal options
        // (including history-limit, prefix and mouse) inherit the user's configuration.
        let mut install = queue(&["set-option", "-w", "-t", window, WINDOW_OPTION, &owner]);
        install.push_str(" ; ");
        install.push_str(&queue(&[
            "set-option",
            "-w",
            "-t",
            window,
            "remain-on-exit",
            "off",
        ]));
        install.push_str(" ; ");
        install.push_str(&queue(&[
            "set-option",
            "-w",
            "-t",
            window,
            "automatic-rename",
            "off",
        ]));
        install.push_str(" ; ");
        install.push_str(&queue(&["rename-window", "-t", window, "Agents"]));
        install.push_str(" ; ");
        let indices = tmux.call(&[
            "list-windows",
            "-t",
            session,
            "-F",
            "#{window_id} #{window_index}",
        ])?;
        let pinned_identity = format!("{window} 0");
        let pinned = indices.lines().any(|line| line == pinned_identity);
        if !pinned {
            let destination = format!("{session}:0");
            let occupied = indices.lines().any(|line| line.ends_with(" 0"));
            let mut pin = vec!["move-window", "-d", "-s", window, "-t", &destination];
            if occupied {
                pin.push("-b");
            }
            install.push_str(&queue(&pin));
            install.push_str(" ; ");
        }
        install.push_str(&queue(&[
            "set-option",
            "-p",
            "-t",
            pane,
            METADATA,
            &metadata,
        ]));
        install.push_str(" ; ");
        if zoom_singleton {
            // A singleton is fullscreen without tmux's zoom flag. Preserve that
            // presentation after its first background split without selecting it.
            install.push_str(&queue(&[
                "if-shell",
                "-F",
                "-t",
                window,
                "#{==:#{window_zoomed_flag},0}",
                &queue(&["resize-pane", "-Z", "-t", window]),
            ]));
            install.push_str(" ; ");
        }
        install.push_str(&queue(&["wait-for", "-S", &channel]));
        install.push_str(" ; display-message -p managed-ready");
        let condition =
            format!("#{{&&:#{{==:#{{pid}},{server_pid}}},#{{==:#{{pane_pid}},{pid}}}}}");
        let released = tmux
            .call(&["if-shell", "-F", "-t", target, &condition, &install])
            .context("Managed launch release is uncertain; do not replay")?;
        ensure!(
            released.trim() == "managed-ready",
            "Managed launch target changed; do not replay"
        );
        Ok(LaunchReceipt {
            target: target.into(),
            server_key,
            launch_token: None,
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn launches_regain_the_desktop_display_a_remote_attach_removed() {
        let pair = |k: &str, v: &str| (k.into(), v.into());
        let mut session = vec![pair("PATH", "/bin"), pair("DISPLAY", ":7")];
        let global = vec![
            pair("DISPLAY", ":1"),
            pair("WAYLAND_DISPLAY", "wayland-1"),
            pair("SSH_CONNECTION", "phone"),
        ];
        restore_display(&mut session, &global);
        // Present values stay; only missing display keys are filled.
        assert_eq!(
            session,
            vec![
                pair("PATH", "/bin"),
                pair("DISPLAY", ":7"),
                pair("WAYLAND_DISPLAY", "wayland-1"),
            ]
        );
    }

    use super::*;

    #[test]
    fn a_first_launch_makes_the_socket_folder_private_and_a_missing_parent_starts_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let tmux = Tmux {
            socket: dir.path().join("tmux-test").join("default"),
        };
        let launched = launch(
            &tmux,
            &cwd,
            "first",
            &LaunchDestination::New { name: "first" },
            &["sleep", "30"],
        );
        let running = tmux.server_running();
        let _ = tmux.command().arg("kill-server").status();
        launched.unwrap();
        assert!(running.unwrap());
        let mode = std::fs::metadata(dir.path().join("tmux-test"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);

        let tmux = Tmux {
            socket: dir.path().join("missing").join("tmux-test").join("default"),
        };
        let error = launch(
            &tmux,
            &cwd,
            "first",
            &LaunchDestination::New { name: "first" },
            &["sleep", "30"],
        )
        .unwrap_err();
        let error = format!("{error:#}");
        assert!(error.starts_with("Managed launch did not start"), "{error}");
        assert!(!error.contains("may have started"), "{error}");
    }
    #[test]
    fn a_second_agent_starts_whatever_terminal_the_server_was_started_from() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let tmux = Tmux {
            socket: dir.path().join("tmux-test").join("default"),
        };
        let told = dir.path().join("term");
        let tell = format!(
            "echo \"$TERM $TERM_PROGRAM\" > '{}'; sleep 30",
            told.display()
        );
        let place = |command: &[&str]| {
            launch(
                &tmux,
                &cwd,
                "proj",
                &LaunchDestination::New { name: "proj" },
                command,
            )
        };
        let first = place(&["sleep", "30"]);
        let set = tmux.call(&[
            "set-environment",
            "-g",
            "TERM",
            "unknown-terminal",
            ";",
            "set-environment",
            "-g",
            "TERM_PROGRAM",
            "unknown-program",
        ]);
        let second = place(&["sh", "-c", &tell]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut term = String::new();
        while !term.ends_with('\n') && std::time::Instant::now() < deadline {
            term = std::fs::read_to_string(&told).unwrap_or_default();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let own = tmux.call(&["show-options", "-gv", "default-terminal"]);
        let _ = tmux.command().arg("kill-server").status();
        first.unwrap();
        set.unwrap();
        second.unwrap();
        assert_eq!(term, format!("{} tmux\n", own.unwrap().trim()));
    }
    #[test]
    fn a_second_agent_in_a_project_splits_its_agents_tab_and_both_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let tmux = Tmux {
            socket: dir.path().join("tmux-test").join("default"),
        };
        let place = || {
            launch(
                &tmux,
                &cwd,
                "proj",
                &LaunchDestination::New { name: "proj" },
                &["sleep", "30"],
            )
        };
        let (first, second) = (place(), place());
        let panes = tmux.raw_panes::<()>();
        let _ = tmux.command().arg("kill-server").status();
        let (first, second, panes) = (first.unwrap(), second.unwrap(), panes.unwrap());
        let split = |target: &str| {
            let (session, rest) = target.split_once(':').unwrap();
            let (window, pane) = rest.split_once('.').unwrap();
            (session.to_owned(), window.to_owned(), pane.to_owned())
        };
        let (a, b) = (split(&first.target), split(&second.target));
        // Same project and Agents tab, its own pane.
        assert_eq!((&a.0, &a.1), (&b.0, &b.1));
        assert_ne!(a.2, b.2);
        assert_eq!(first.server_key, second.server_key);
        let listed: Vec<_> = panes.iter().filter(|pane| pane.window == a.1).collect();
        assert_eq!(listed.len(), 2, "{panes:?}");
        let mut ids: Vec<_> = listed.iter().map(|pane| pane.id.as_str()).collect();
        ids.sort_unstable();
        let mut placed = [a.2.as_str(), b.2.as_str()];
        placed.sort_unstable();
        assert_eq!(ids, placed);
        for pane in listed {
            assert_eq!(pane.window_name, "Agents");
            assert_eq!(pane.managed_project.as_deref(), Some("proj"));
            assert!(!pane.dead);
        }
        assert_eq!(panes.len(), 2, "no other window or session: {panes:?}");
    }

    /// No client sizes a detached project: its Agents tab is made wide, and
    /// one left at tmux's 80x24 grows before another agent splits it, so
    /// each agent's pane stays wide enough to read its prompt.
    #[test]
    fn a_detached_projects_agents_tab_is_wide_enough_to_split() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let tmux = Tmux {
            socket: dir.path().join("tmux-test").join("default"),
        };
        let place = || {
            launch(
                &tmux,
                &cwd,
                "proj",
                &LaunchDestination::New { name: "proj" },
                &["sleep", "30"],
            )
        };
        let size = |pane: &str| {
            tmux.call(&[
                "display-message",
                "-p",
                "-t",
                pane,
                "#{window_width}x#{window_height}",
            ])
            .map(|size| size.trim().to_owned())
        };
        let pane_of = |target: &str| target.rsplit_once('.').unwrap().1.to_owned();
        let first = place().map(|launched| pane_of(&launched.target));
        let made = first.as_ref().ok().map(|pane| size(pane));
        // Left at tmux's default, as before this was made wide.
        if let Ok(pane) = &first {
            let _ = tmux.call(&["resize-window", "-t", pane, "-x", "80", "-y", "24"]);
            let _ = tmux.call(&["set-option", "-wu", "-t", pane, "window-size"]);
        }
        let second = place().map(|launched| pane_of(&launched.target));
        let grown = second.as_ref().ok().map(|pane| size(pane));
        let manual = second
            .as_ref()
            .ok()
            .map(|pane| tmux.call(&["show-options", "-wq", "-t", pane, "window-size"]));
        let _ = tmux.command().arg("kill-server").status();
        first.unwrap();
        second.unwrap();
        assert_eq!(made.unwrap().unwrap(), "160x44");
        assert_eq!(grown.unwrap().unwrap(), "160x44");
        assert_eq!(
            manual.unwrap().unwrap().trim(),
            "",
            "a client sizes it again"
        );
        assert_eq!(detached_growth("1", "80", "24"), None, "a client sizes it");
        assert_eq!(detached_growth("0", "200", "50"), None);
        assert_eq!(
            detached_growth("0", "200", "24"),
            Some(("200".into(), "44".into()))
        );
    }

    const TOKEN: &str = "v1-12345678-1234-1234-1234-123456789abc";

    #[test]
    fn new_projects_use_the_global_environment_not_a_session_override() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let run = |args: &[&str]| {
            let status = tmux.command().args(args).status().unwrap();
            assert!(status.success(), "{args:?}");
        };
        run(&["-f", "/dev/null", "new-session", "-d", "-s", "stale"]);
        let value = "wayland-1 \"$quoted\" `x` \\\nnext";
        run(&["set-environment", "-g", "VENDETTA_TEST_DISPLAY", value]);
        run(&[
            "set-environment",
            "-t",
            "stale",
            "-r",
            "VENDETTA_TEST_DISPLAY",
        ]);
        let environment = launch_environment(&tmux, &LaunchDestination::New { name: "fresh" });
        let _ = tmux.command().arg("kill-server").status();
        let environment = environment.unwrap();
        assert!(
            environment
                .iter()
                .any(|(key, found)| key == "VENDETTA_TEST_DISPLAY" && found == value)
        );
        assert!(environment.iter().all(|(key, _)| key != "TMUX"));
    }
    #[test]
    fn an_existing_session_uses_the_global_environment_with_its_own_changes() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let run = |args: &[&str]| {
            let status = tmux.command().args(args).status().unwrap();
            assert!(status.success(), "{args:?}");
        };
        run(&["-f", "/dev/null", "new-session", "-d", "-s", "work"]);
        let value = "session \"$quoted\" `x` \\\nnext";
        run(&["set-environment", "-g", "VENDETTA_TEST_KEPT", "global"]);
        run(&["set-environment", "-g", "VENDETTA_TEST_OVER", "global"]);
        run(&["set-environment", "-g", "VENDETTA_TEST_GONE", "global"]);
        run(&["set-environment", "-t", "work", "VENDETTA_TEST_OVER", value]);
        run(&["set-environment", "-t", "work", "-r", "VENDETTA_TEST_GONE"]);
        // A phone's SSH attach leaves its session's mark; agents never take it.
        run(&["set-environment", "-t", "work", "SSH_CONNECTION", "1 2 3 4"]);
        let session = String::from_utf8(
            tmux.command()
                .args(["display-message", "-p", "-t", "work", "#{session_id}"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let started = std::time::Instant::now();
        let environment = launch_environment(
            &tmux,
            &LaunchDestination::Existing {
                server: "owned",
                session_id: session.trim(),
            },
        );
        let _ = tmux.command().arg("kill-server").status();
        let environment = environment.unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        let get = |name: &str| {
            environment
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, found)| found.to_string_lossy().into_owned())
        };
        assert_eq!(get("VENDETTA_TEST_KEPT").as_deref(), Some("global"));
        assert_eq!(get("SSH_CONNECTION"), None);
        assert_eq!(get("VENDETTA_TEST_OVER").as_deref(), Some(value));
        assert_eq!(get("VENDETTA_TEST_GONE"), None);
        assert!(environment.iter().all(|(key, _)| key != "TMUX"));
    }
    #[test]
    fn an_agent_starts_without_the_names_a_shell_cannot_hold() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let run = |args: &[&str]| {
            let status = tmux.command().args(args).status().unwrap();
            assert!(status.success(), "{args:?}");
        };
        // Its second line is an entry of its own to a reader that goes by lines.
        let value = "a \"b\" 'c' `d` $HOME \\\nVENDETTA_TEST_FAKE=\"x\"; export VENDETTA_TEST_FAKE;\n  \
                     # note\n# note\n#(id)}\n\t\r\x1b[1m\n\\";
        // Together more than tmux takes in one command.
        let long = "x".repeat(12_000);
        let argument = "one\n  two\n# three\n\\\nfour";
        run(&["-f", "/dev/null", "new-session", "-d", "-s", "work"]);
        for (name, value) in [
            ("BASH_FUNC_one%%", "() {  echo \"$1\"\n}"),
            ("BASH_FUNC_tmux%%", "() {  false\n}"),
            ("BASH_FUNC_unset%%", "() {  false\n}"),
            ("VENDETTA_TEST\nLINES", "name"),
            ("VENDETTA_TEST_LONG_1", &long),
            ("VENDETTA_TEST_LONG_2", &long),
            ("DISPLAY", ":9"),
            ("1VENDETTA_TEST", "digit"),
            ("VENDETTA.TEST", "dot"),
            ("VENDETTA_TEST_ODD", value),
            ("VENDETTA_TEST_EMPTY", ""),
            // Read-only in bash, so no shell could be given it.
            ("PPID", "7"),
        ] {
            run(&["set-environment", "-g", name, value]);
        }
        run(&[
            "set-environment",
            "-t",
            "work",
            "BASH_FUNC_two%%",
            "() { :; }",
        ]);
        for name in ["BASH_FUNC_one%%", "VENDETTA_TEST\nGONE", "DISPLAY"] {
            run(&["set-environment", "-t", "work", "-r", name]);
        }
        let bytes = std::ffi::OsStr::from_bytes(b"a\xffb");
        let status = tmux
            .command()
            .args(["set-environment", "-g", "VENDETTA_TEST_BYTES"])
            .arg(bytes)
            .status();
        assert!(status.unwrap().success());
        let told = |tmux: &Tmux, project: &str| {
            let path = dir.path().join(project);
            let tell = format!(
                "{{ /usr/bin/env -0; printf 'ARGUMENT=%s\\0' \"$1\"; }} > '{0}.part' && \
                 mv '{0}.part' '{0}'; sleep 30",
                path.display()
            );
            launch(
                tmux,
                &cwd,
                project,
                &LaunchDestination::New { name: project },
                &["sh", "-c", &tell, "sh", argument],
            )?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !path.exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            anyhow::Ok(fs::read(path)?)
        };
        // A session that exists, and a new one.
        let environments = ["work", "fresh"].map(|project| told(&tmux, project));
        // With no server yet, the launch's own environment is the agent's.
        let unstarted = Tmux {
            socket: dir.path().join("first.sock"),
        };
        let first = told(&unstarted, "first");
        for tmux in [&tmux, &unstarted] {
            let _ = tmux.command().arg("kill-server").status();
        }
        let first = first.unwrap();
        for name in ["HOME", "PATH"] {
            let mut entry = std::ffi::OsString::from(format!("{name}="));
            entry.push(std::env::var_os(name).unwrap());
            assert!(
                first
                    .split(|byte| *byte == 0)
                    .any(|item| item == entry.as_bytes()),
                "{name}"
            );
        }
        for environment in environments {
            let environment = environment.unwrap();
            let entries: Vec<_> = environment.split(|byte| *byte == 0).collect();
            let has = |entry: &str| entries.contains(&entry.as_bytes());
            assert!(has(&format!("VENDETTA_TEST_ODD={value}")));
            assert!(has("VENDETTA_TEST_EMPTY="));
            assert!(has(&format!("VENDETTA_TEST_LONG_1={long}")));
            assert!(has(&format!("VENDETTA_TEST_LONG_2={long}")));
            assert!(has("DISPLAY=:9"));
            assert!(has(&format!("ARGUMENT={argument}")));
            assert!(entries.contains(&&b"VENDETTA_TEST_BYTES=a\xffb"[..]));
            for name in [
                "BASH_FUNC_",
                "1VENDETTA_TEST",
                "VENDETTA.TEST",
                "VENDETTA_TEST_FAKE",
                "VENDETTA_TEST\n",
            ] {
                assert!(
                    !entries
                        .iter()
                        .any(|entry| entry.starts_with(name.as_bytes())),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn tmux_environment_entries_are_read_as_tmux_writes_them() {
        let entry = |name: &str, value: Option<&[u8]>| {
            (name.as_bytes().to_vec(), value.map(<[u8]>::to_vec))
        };
        assert_eq!(
            parse_entries(
                b"A=\"1\"; export A;\nunset B;\nF%%=\"() {  echo \\\"\\$1\\\"\n}\"; export F%%;\nC=\"\\\\\xff\"; export C;\n\
                  unset G\nH;\nI\nJ=\"\"; export I\nJ;\nK=\"\\033\\r\\377\\\\033\\\\r\"; export K;\n"
            )
            .unwrap(),
            vec![
                entry("A", Some(b"1")),
                entry("B", None),
                entry("F%%", Some(b"() {  echo \"$1\"\n}")),
                entry("C", Some(b"\\\xff")),
                entry("G\nH", None),
                entry("I\nJ", Some(b"")),
                entry("K", Some(b"\x1b\r\xff\\033\\r")),
            ]
        );
        for broken in ["A", "A=\"1", "A=\"1\"; export B;\n", "A=\"1\\", "unset A"] {
            let error = parse_entries(broken.as_bytes()).unwrap_err();
            assert_eq!(error.to_string(), "Invalid tmux environment entry");
        }
    }
    fn saved() -> String {
        serde_json::to_string(&Provenance {
            owner: TOKEN.into(),
            project: "literal project".into(),
            pid: 42,
            start: "123".into(),
        })
        .unwrap()
    }
    #[test]
    fn provenance_survives_reader_restart_but_not_respawn_or_pid_reuse() {
        let record = saved();
        assert_eq!(
            project_at(TOKEN, &record, 42, "123").as_deref(),
            Some("literal project")
        );
        assert_eq!(project_at(TOKEN, &record, 43, "123"), None);
        assert_eq!(project_at(TOKEN, &record, 42, "124"), None);
        assert_eq!(project_at(TOKEN, &record, 42, ""), None);
    }
    #[test]
    fn names_and_foreign_windows_cannot_grant_provenance() {
        let record = saved();
        assert_eq!(project_at("", &record, 42, "123"), None);
        assert_eq!(project_at("vendetta-managed", &record, 42, "123"), None);
        assert_eq!(
            project_at(
                "v1-aaaaaaaa-1234-1234-1234-123456789abc",
                &record,
                42,
                "123"
            ),
            None
        );
        assert_eq!(project_at(TOKEN, "{}", 42, "123"), None);
    }
    #[test]
    fn native_splits_use_underlying_balanced_geometry() {
        assert_eq!(split_target("abcd,80x24,0,0,7"), Some(("%7".into(), "-h")));
        assert_eq!(
            split_target("abcd,80x24,0,0{39x24,0,0,1,40x24,40,0,2}"),
            Some(("%2".into(), "-v"))
        );
        assert_eq!(
            split_target("abcd,80x24,0,0{39x24,0,0[39x11,0,0,1,39x12,0,12,3],40x24,40,0,2}"),
            Some(("%2".into(), "-v"))
        );
        // tmux 3.8 describes the same geometry as JSON, zoomed or not.
        assert_eq!(
            split_target(
                r#"{"V":2,"L":{"t":"p","w":80,"h":24,"x":0,"y":0,"a":true,"i":0,"I":"%7"}}"#
            ),
            Some(("%7".into(), "-h"))
        );
        assert_eq!(
            split_target(
                r#"{"V":2,"L":{"t":"h","w":80,"h":24,"x":0,"y":0,"c":[
                    {"t":"v","w":39,"h":24,"x":0,"y":0,"c":[
                        {"t":"p","w":39,"h":11,"x":0,"y":0,"i":0,"I":"%1"},
                        {"t":"p","w":39,"h":12,"x":0,"y":12,"i":1,"I":"%3"}]},
                    {"t":"p","w":40,"h":24,"x":40,"y":0,"a":true,"i":2,"I":"%2"}]}}"#
            ),
            Some(("%2".into(), "-v"))
        );
    }

    #[test]
    fn native_capacity_rejects_tiny_or_invalid_layouts() {
        assert_eq!(split_target("abcd,6x6,0,0,1"), None);
        assert_eq!(split_target("invalid"), None);
        assert_eq!(split_target("abcd,80x24,0,0"), None);
        assert_eq!(
            split_target(r#"{"V":2,"L":{"t":"p","w":6,"h":6,"x":0,"y":0,"I":"%1"}}"#),
            None
        );
        assert_eq!(
            split_target(r#"{"V":2,"L":{"t":"p","w":80,"h":24,"I":"1"}}"#),
            None
        );
        assert_eq!(split_target("{not json"), None);
    }

    #[test]
    fn native_environment_options_preserve_bytes_without_retained_shell_secrets() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut args = Vec::new();
        environment_options(
            &[(
                "VALUE".into(),
                std::ffi::OsString::from_vec(b"a'\n\xff".to_vec()),
            )],
            &mut args,
        );
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "-e");
        assert_eq!(args[1].as_bytes(), b"VALUE=a'\n\xff");
        let queued = queue_os(&args);
        assert_eq!(queued.as_bytes(), br"'-e' 'VALUE=a'\'''\n''\377''");
        assert_eq!(quote("a\\\n  b"), r"'a\'\n'  b'");
    }
}
