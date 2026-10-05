//! Private owned backing servers. A gate preserves the root PID across exec so
//! provenance is installed before providers or their hooks can run.
use crate::tmux::{LaunchDestination, LaunchReceipt, Tmux};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const OWNER: &str = "@muxscope_storage";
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
    project_at(owner, metadata, pid, &crate::codex::process_start(pid))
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
    let dir = crate::hooks::directory().join("managed-storage");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    let uid = fs::metadata("/proc/self")?.uid();
    ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "Managed storage lock directory must be private and owned"
    );
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(0x20000 | 0x800)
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
pub(crate) fn queue(args: &[&str]) -> String {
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
    Ok(fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    version: u32,
    origin: PathBuf,
    owner: String,
    server: Option<String>,
}

pub(crate) fn canonical_socket(socket: &Path) -> Result<PathBuf> {
    let absolute;
    let socket = if socket.is_absolute() {
        socket
    } else {
        absolute = std::env::current_dir()?.join(socket);
        absolute.as_path()
    };
    if let Ok(path) = fs::canonicalize(socket) {
        return Ok(path);
    }
    Ok(
        fs::canonicalize(socket.parent().context("Missing socket parent")?)?
            .join(socket.file_name().context("Missing socket filename")?),
    )
}

fn private_dir(path: &Path, create: bool) -> Result<bool> {
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        meta.is_dir()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0,
        "Backing directory is not private and owned"
    );
    Ok(true)
}

fn runtime() -> Result<PathBuf> {
    Ok(PathBuf::from(format!(
        "/tmp/muxscope-{}",
        fs::metadata("/proc/self")?.uid()
    )))
}

fn read_origin(dir: &Path) -> Result<Origin> {
    use std::io::Read;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(0x20000 | 0x800)
        .open(dir.join("origin.json"))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0,
        "Backing origin is not private and owned"
    );
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let origin: Origin = serde_json::from_str(&text)?;
    ensure!(
        origin.version == 1 && valid_owner(&origin.owner) && origin.origin.is_absolute(),
        "Invalid backing origin"
    );
    Ok(origin)
}

fn write_origin(dir: &Path, origin: &Origin) -> Result<()> {
    use std::io::Write;
    let temporary = dir.join(format!("origin-{}.tmp", nonce()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(origin)?)?;
    file.sync_all()?;
    fs::rename(temporary, dir.join("origin.json"))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn verify_backing(tmux: &Tmux, origin: &Origin) -> Result<()> {
    ensure!(
        origin.server.as_deref() == Some(tmux.server_key()?.as_str()),
        "Backing server changed or creation is uncertain"
    );
    let options = tmux.call(&[
        "show-options",
        "-gqv",
        "@muxscope_backing",
        ";",
        "show-options",
        "-gqv",
        "@muxscope_origin",
    ])?;
    let mut lines = options.lines();
    ensure!(
        lines.next() == Some(origin.owner.as_str())
            && lines.next() == origin.origin.to_str()
            && lines.next().is_none(),
        "Backing server ownership changed"
    );
    Ok(())
}

/// Read-only mapping for inherited CLI/MCP calls; never create or adopt storage.
pub(crate) fn scope_for_socket(socket: &Path) -> Result<Option<PathBuf>> {
    let socket = canonical_socket(socket)?;
    let root = runtime()?;
    if !socket.starts_with(&root) {
        return Ok(None);
    }
    ensure!(
        socket.file_name().is_some_and(|name| name == "s"),
        "Unrecognized private socket"
    );
    let dir = socket.parent().context("Missing backing directory")?;
    ensure!(
        dir.parent() == Some(root.as_path())
            && private_dir(&root, false)?
            && private_dir(dir, false)?,
        "Invalid backing directory"
    );
    let origin = read_origin(dir)?;
    ensure!(
        canonical_socket(&origin.origin)? == origin.origin
            && dir.file_name().and_then(|name| name.to_str())
                == Some(origin_hash(&origin.origin).as_str()),
        "Backing origin path association changed"
    );
    verify_backing(&Tmux { socket }, &origin)?;
    Ok(Some(origin.origin))
}

fn origin_hash(socket: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(socket.as_os_str().as_encoded_bytes())
    )
}

/// Callers creating storage hold the shared managed lock through gated launch.
pub(crate) fn backing(public: &Tmux, create: bool) -> Result<Option<Tmux>> {
    let public_socket = canonical_socket(&public.socket)?;
    let root = runtime()?;
    if !private_dir(&root, create)? {
        return Ok(None);
    }
    let dir = root.join(origin_hash(&public_socket));
    if !private_dir(&dir, create)? {
        return Ok(None);
    }
    let tmux = Tmux {
        socket: dir.join("s"),
    };
    let origin_path = dir.join("origin.json");
    let prior = if origin_path.try_exists()? {
        Some(read_origin(&dir)?)
    } else {
        None
    };
    if let Some(origin) = &prior {
        ensure!(
            origin.origin == public_socket,
            "Backing origin association changed"
        );
    }
    if tmux.server_running()? {
        verify_backing(&tmux, prior.as_ref().context("Unowned backing server")?)?;
        return Ok(Some(tmux));
    }
    if !create {
        return Ok(None);
    }
    if let Some(origin) = &prior {
        let server = origin
            .server
            .as_ref()
            .context("Backing creation uncertain; refusing replay")?;
        let (_, pid, start, _) =
            crate::history::server_parts(server).context("Invalid previous backing identity")?;
        ensure!(
            crate::history::process_exited(pid, start),
            "Previous backing lifetime is uncertain"
        );
    }
    let mut origin = Origin {
        version: 1,
        origin: public_socket,
        owner: format!("v1-{}", nonce()?),
        server: None,
    };
    write_origin(&dir, &origin)?;
    let output = tmux
        .command()
        .args([
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "bootstrap",
            "--",
            "/bin/sleep",
            "infinity",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "Backing creation uncertain: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    tmux.call(&[
        "set-option",
        "-g",
        "@muxscope_backing",
        &origin.owner,
        ";",
        "set-option",
        "-g",
        "@muxscope_origin",
        origin.origin.to_str().context("Non-UTF8 origin")?,
        ";",
        "set-option",
        "-g",
        "exit-empty",
        "off",
        ";",
        "set-option",
        "-g",
        "status",
        "off",
        ";",
        "set-option",
        "-g",
        "prefix",
        "None",
        ";",
        "set-option",
        "-g",
        "prefix2",
        "None",
        ";",
        "unbind-key",
        "-a",
        ";",
        "kill-session",
        "-t",
        "bootstrap",
    ])?;
    origin.server = Some(tmux.server_key()?);
    write_origin(&dir, &origin)?;
    verify_backing(&tmux, &origin)?;
    Ok(Some(tmux))
}

fn launch_environment(
    public: &Tmux,
    destination: &LaunchDestination<'_>,
) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::FileTypeExt,
    };
    if !public.server_running()? {
        return Ok(std::env::vars_os()
            .filter(|(key, _)| key != "TMUX" && key != "TMUX_PANE")
            .collect());
    }
    let server = public.server_key()?;
    let root = runtime()?;
    private_dir(&root, true)?;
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
        .custom_flags(0x20000 | 0x800) // O_NOFOLLOW | O_NONBLOCK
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
    let mut args = vec!["run-shell", "-b"];
    if let LaunchDestination::Existing { session_id, .. } = destination {
        args.extend(["-t", session_id]);
    }
    args.push(&script);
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

fn inherit_environment(
    tmux: &Tmux,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<()> {
    let prior = tmux.call(&["show-options", "-gqv", "@muxscope_environment_names"])?;
    let mut names: std::collections::BTreeSet<String> =
        prior.split_whitespace().map(str::to_owned).collect();
    // Mark absent startup keys unset rather than leaking backing-server defaults.
    for (key, _) in std::env::vars_os() {
        if key != "TMUX" && key != "TMUX_PANE" {
            let key = key.to_str().context("Non-UTF8 environment key")?.to_owned();
            ensure!(
                key.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                "Unsupported environment key"
            );
            names.insert(key);
        }
    }
    for (key, _) in environment {
        let key = key.to_str().context("Non-UTF8 environment key")?;
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
            "Unsupported environment key"
        );
        names.insert(key.into());
    }
    let names = names.into_iter().collect::<Vec<_>>().join(" ");
    tmux.call(&[
        "set-option",
        "-g",
        "update-environment",
        &names,
        ";",
        "set-option",
        "-g",
        "@muxscope_environment_names",
        &names,
    ])?;
    Ok(())
}

pub(crate) fn launch(
    tmux: &Tmux,
    cwd: &str,
    project: &str,
    destination: &LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    let _lock = lock()?;
    if let LaunchDestination::Existing { server, session_id } = destination {
        ensure!(
            tmux.server_key()? == *server,
            "Selected public server changed"
        );
        ensure!(
            tmux.raw_panes()?
                .iter()
                .any(|pane| pane.session == *session_id),
            "Selected project disappeared"
        );
    }
    let environment = launch_environment(tmux, destination)?;
    let tmux = backing(tmux, true)?.context("Missing private backing")?;
    inherit_environment(&tmux, &environment)?;
    let current = Some(tmux.server_key()?);
    let fresh_owner = format!("v1-{}", nonce()?);
    let owner = fresh_owner.as_str();
    let channel = format!("muxscope-launch-{}", nonce()?);
    let socket_path = if tmux.socket.is_absolute() {
        tmux.socket.clone()
    } else {
        std::env::current_dir()?.join(&tmux.socket)
    };
    let socket = socket_path.to_str().context("Non-UTF8 tmux socket")?;
    let cwd = cwd.replace('#', "##");
    let selection = format!("terminal-{}", nonce()?);
    let mut args = vec![
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{session_id}:#{window_id}.#{pane_id}\x1f#{socket_path},#{pid}\x1f#{pane_pid}",
        "-c",
        &cwd,
        "-s",
        &selection,
        "--",
        "/bin/sh",
        "-c",
        "socket=$1; channel=$2; shift 2; tmux -S \"$socket\" wait-for \"$channel\" && exec /usr/bin/env -- \"$@\"",
        "muxscope-launch",
        socket,
        &channel,
    ];
    args.extend_from_slice(command);
    let server = current.as_ref().context("Missing private server")?;
    let (_, pid, _, _) =
        crate::history::server_parts(server).context("Invalid private server identity")?;
    let condition = format!("#{{==:#{{pid}},{pid}}}");
    let output = tmux
        .command()
        .env_clear()
        .envs(environment)
        .args(["if-shell", "-F", &condition, &queue(&args)])
        .output()
        .context("Managed launch may have started; do not replay")?;
    ensure!(
        output.status.success(),
        "Managed launch may have started; do not replay: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let launched =
        String::from_utf8(output.stdout).context("Invalid launch identity; do not replay")?;
    let fields: Vec<_> = launched.trim_end_matches('\n').split('\x1f').collect();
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
    let server_key = crate::history::server_identity(fields[1]);
    let (_, server_pid, start, boot) = crate::history::server_parts(&server_key)
        .context("Missing launch server identity; do not replay")?;
    ensure!(
        !start.is_empty()
            && boot.is_some()
            && current
                .as_ref()
                .is_none_or(|expected| *expected == server_key),
        "Managed launch server changed; do not replay"
    );
    let pid: u32 = fields[2].parse()?;
    let start = crate::codex::process_start(pid);
    ensure!(
        !start.is_empty(),
        "Managed root process unavailable; gate remains closed; do not replay"
    );
    let metadata = serde_json::to_string(&Provenance {
        owner: owner.into(),
        project: project.into(),
        pid,
        start,
    })?;
    let mut install = format!("{} ; ", queue(&["set-option", "-t", session, OWNER, owner]));
    install.push_str(&queue(&[
        "set-option",
        "-p",
        "-t",
        pane,
        METADATA,
        &metadata,
    ]));
    install.push_str(" ; ");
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
    use super::*;
    const TOKEN: &str = "v1-12345678-1234-1234-1234-123456789abc";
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
    fn names_and_foreign_storage_cannot_grant_provenance() {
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
}
