//! Native project agent panes. A gate preserves the root PID across exec so
//! provenance is installed before providers or their hooks can run.
use crate::{LaunchDestination, LaunchReceipt, Tmux, server_identity, server_parts};
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::process::process_start;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

pub const WINDOW_OPTION: &str = "@muxscope_agents";
const METADATA: &str = "@muxscope_launch";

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
    let dir = muxscope_protocol::state_directory().join("managed-storage");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    let uid = muxscope_protocol::process::uid();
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
    format!("'{}'", value.replace('\'', "'\\''"))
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
    muxscope_protocol::process::uuid()
}

fn launch_environment(
    public: &Tmux,
    destination: &LaunchDestination<'_>,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::unix::{ffi::OsStrExt, fs::FileTypeExt};
    if !public.server_running()? {
        return Ok(std::env::vars_os()
            .filter(|(key, _)| key != "TMUX" && key != "TMUX_PANE")
            .collect());
    }
    if matches!(destination, LaunchDestination::New { .. }) {
        return global_environment(public);
    }
    let server = public.server_key()?;
    let root = muxscope_protocol::state_directory().join("managed-storage");
    // launch holds lock(), which creates and validates this private handoff directory.
    let path = root.join(format!("env-{}", nonce()?));
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    unsafe extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    // SAFETY: name is a live NUL-terminated path; mkfifo retains no pointer.
    if unsafe { mkfifo(name.as_ptr(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _remove = Remove(path.clone());
    let mut stream = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let metadata = stream.metadata()?;
    ensure!(
        metadata.file_type().is_fifo()
            && metadata.uid() == fs::metadata(&root)?.uid()
            && metadata.mode() & 0o077 == 0,
        "Invalid environment handoff FIFO"
    );
    // Empty NUL records cannot occur in env output, so the final one proves
    // successful completion. nocreat prevents a late producer recreating an
    // already-cleaned FIFO as a regular file containing environment secrets.
    // Use an explicit POSIX shell regardless of tmux's configured shell.
    let script = queue(&[
        "/usr/bin/timeout",
        "5s",
        "/bin/sh",
        "-c",
        "(/usr/bin/env -0 && printf '\\0') | /usr/bin/dd of=\"$1\" conv=nocreat oflag=nofollow status=none",
        "muxscope-environment",
        path.to_str().context("Non-UTF8 environment FIFO")?,
    ]);
    let LaunchDestination::Existing { session_id, .. } = destination else {
        unreachable!("new sessions use the global environment");
    };
    let args = ["run-shell", "-b", "-t", session_id, &script];
    public.call(&args)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    use std::io::Read;
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        ensure!(
            std::time::Instant::now() < deadline,
            "Public environment handoff timed out"
        );
        let count = match stream.read(&mut buffer) {
            Ok(0) if !data.is_empty() => anyhow::bail!("Public environment capture failed"),
            Ok(0) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        ensure!(
            data.len() + count <= 8 * 1024 * 1024,
            "Public environment exceeds handoff limit"
        );
        data.extend_from_slice(&buffer[..count]);
        if data == [0] || data.ends_with(&[0, 0]) {
            break;
        }
    }
    ensure!(
        public.server_key()? == server,
        "Public environment server changed"
    );
    let mut environment = parse_environment(&data)?;
    if DISPLAY_KEYS
        .iter()
        .any(|key| !environment.iter().any(|(name, _)| name == key))
    {
        restore_display(&mut environment, &global_environment(public)?);
    }
    Ok(environment)
}

/// The local desktop's display. Agents always run on this machine, so their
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

// A new project session starts from the server's global environment, as a
// client-less new-session would. run-shell without a target borrows whichever
// session tmux picks, and a session created without a display would spread
// its removed DISPLAY/WAYLAND_DISPLAY to every project launched after it.
fn global_environment(public: &Tmux) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::io::Write;
    let output = public
        .command()
        .args(["show-environment", "-g", "-s"])
        .output()?;
    ensure!(
        output.status.success(),
        "Cannot read the global environment"
    );
    // tmux quotes -s output for a POSIX shell; evaluate it in an empty one.
    let mut shell = std::process::Command::new("/bin/sh")
        .arg("-s")
        .env_clear()
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut stdin = shell.stdin.take().context("Missing shell input")?;
    stdin.write_all(&output.stdout)?;
    stdin.write_all(b"\nexec /usr/bin/env -0\n")?;
    drop(stdin);
    let output = shell.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Cannot evaluate the global environment"
    );
    parse_environment(&output.stdout)
}

fn parse_environment(data: &[u8]) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::unix::ffi::OsStringExt;
    let mut environment = Vec::new();
    for item in data
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
    {
        let split = item
            .iter()
            .position(|byte| *byte == b'=')
            .context("Invalid environment record")?;
        let key = &item[..split];
        if key == b"TMUX" || key == b"TMUX_PANE" {
            continue;
        }
        ensure!(
            !key.is_empty()
                && key
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_'),
            "Unsupported environment key"
        );
        environment.push((
            std::ffi::OsString::from_vec(key.to_vec()),
            std::ffi::OsString::from_vec(item[split + 1..].to_vec()),
        ));
    }
    Ok(environment)
}

// Native -e options are not part of pane_start_command. Never embed captured
// credentials in the gate's retained shell command or change public environment
// options. tmux environ_put ignores bare NAME, so absent keys need env -u.
fn inherit_environment(
    tmux: &Tmux,
    destination: &LaunchDestination<'_>,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    args: &mut Vec<std::ffi::OsString>,
) -> Result<String> {
    use std::os::unix::ffi::OsStrExt;
    let mut absent = std::collections::BTreeSet::new();
    if tmux.server_running()? {
        let mut scopes = vec![vec!["show-environment", "-g"]];
        if let LaunchDestination::Existing { session_id, .. } = destination {
            scopes.push(vec!["show-environment", "-t", session_id]);
        }
        for scope in scopes {
            let output = tmux.command().args(scope).output()?;
            ensure!(
                output.status.success(),
                "Cannot read inherited environment names"
            );
            for line in output.stdout.split(|byte| *byte == b'\n') {
                let key = line.split(|byte| *byte == b'=').next().unwrap_or_default();
                let key = key.strip_prefix(b"-").unwrap_or(key);
                if key.is_empty()
                    || !key
                        .iter()
                        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                    || key == b"TMUX"
                    || key == b"TMUX_PANE"
                    || environment.iter().any(|(name, _)| name.as_bytes() == key)
                {
                    continue;
                }
                absent.insert(std::str::from_utf8(key)?.to_owned());
            }
        }
    }
    environment_options(environment, args);
    let mut script = String::from("tmux -S \"$1\" wait-for \"$2\" && { shift 2; exec /usr/bin/env");
    for key in absent {
        script.push_str(" -u ");
        script.push_str(&quote(&key));
    }
    script.push_str(" -- \"$@\"; }");
    Ok(script)
}

fn environment_options(
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    args: &mut Vec<std::ffi::OsString>,
) {
    for (key, value) in environment {
        let mut assignment = key.clone();
        assignment.push("=");
        assignment.push(value);
        args.push("-e".into());
        args.push(assignment);
    }
}

fn append_quoted(output: &mut Vec<u8>, value: &[u8]) {
    output.push(b'\'');
    for byte in value {
        if *byte == b'\'' {
            output.extend_from_slice(b"'\\''");
        } else {
            output.push(*byte);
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
        }
        LaunchDestination::Existing { session_id, .. } => {
            let windows = tmux.call(&[
                "list-windows", "-t", session_id, "-F",
                "#{window_id}\t#{window_index}\t#{@muxscope_agents}\t#{window_layout}\t#{window_linked_sessions}",
            ])?;
            let mut owned = None;
            let mut zero = false;
            for line in windows.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                ensure!(fields.len() == 5, "Invalid project window identity");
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
                let (pane, direction) = split_target(fields[3])
                    .context("Agents window has no room for another pane; enlarge the window")?;
                owner = fields[2].into();
                expected_window = Some(fields[0].to_owned());
                zoom_singleton = !fields[3].contains(['{', '[']);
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
    let channel = format!("muxscope-launch-{}", nonce()?);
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
            &gate,
            "muxscope-launch",
            socket,
            &channel,
        ]
        .map(std::ffi::OsString::from),
    );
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
        .context("Managed launch may have started; do not replay")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        // With no server before and none after, nothing of this launch runs:
        // its pane would hold the server open on the gate.
        if current.is_none() && matches!(tmux.server_running(), Ok(false)) {
            bail!("Managed launch did not start: {}", error.trim());
        }
        bail!("Managed launch may have started; do not replay: {error}");
    }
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
    let condition = format!("#{{&&:#{{==:#{{pid}},{server_pid}}},#{{==:#{{pane_pid}},{pid}}}}}");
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
        run(&["set-environment", "-g", "MUXSCOPE_TEST_DISPLAY", value]);
        run(&[
            "set-environment",
            "-t",
            "stale",
            "-r",
            "MUXSCOPE_TEST_DISPLAY",
        ]);
        let environment = launch_environment(&tmux, &LaunchDestination::New { name: "fresh" });
        let _ = tmux.command().arg("kill-server").status();
        let environment = environment.unwrap();
        assert!(
            environment
                .iter()
                .any(|(key, found)| key == "MUXSCOPE_TEST_DISPLAY" && found == value)
        );
        assert!(environment.iter().all(|(key, _)| key != "TMUX"));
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
        assert_eq!(project_at("muxscope-managed", &record, 42, "123"), None);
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
        assert_eq!(queued.as_bytes(), b"'-e' 'VALUE=a'\\''\n\xff'");
    }
}
