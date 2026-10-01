//! Detached storage on the selected tmux socket. The gate's root PID survives
//! exec, so provenance is installed before any provider (or its hooks) can run.
//! No pane is moved, respawned, killed, or adopted by its name or working directory.
use crate::tmux::{LaunchDestination, LaunchReceipt, Tmux};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

const STORAGE: &str = "muxscope-managed";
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
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
fn lock() -> Result<Lock> {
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

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
fn queue(args: &[&str]) -> String {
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
fn nonce() -> Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned())
}

fn storage_session<'a>(
    sessions: &'a str,
    selected: Option<&str>,
) -> Result<Option<(&'a str, &'a str)>> {
    let mut storage = None;
    let mut selection_exists = selected.is_none();
    for line in sessions.lines() {
        let mut fields = line.split('\x1f');
        let session = fields.next().context("Missing tmux session")?;
        let name = fields.next().context("Missing tmux session name")?;
        let owner = fields.next().context("Missing tmux storage ownership")?;
        ensure!(
            fields.next().is_none() && id(session, '$'),
            "Invalid tmux storage discovery"
        );
        if selected == Some(session) {
            selection_exists = true;
        }
        if valid_owner(owner) {
            ensure!(
                storage.is_none(),
                "Multiple owned storage sessions; refusing ambiguous placement"
            );
            storage = Some((session, owner));
        } else {
            ensure!(
                name != STORAGE,
                "Storage session name is occupied by an unowned session; refusing to adopt it"
            );
        }
    }
    ensure!(
        selection_exists,
        "Selected tmux session disappeared; refresh discovery"
    );
    Ok(storage)
}

pub(crate) fn launch(
    tmux: &Tmux,
    cwd: &str,
    project: &str,
    destination: &LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    let _lock = lock()?;
    let current = if tmux.server_running()? {
        Some(crate::history::server_identity(
            tmux.call(&["display-message", "-p", "#{socket_path},#{pid}"])?
                .trim(),
        ))
    } else {
        None
    };
    let mut selected = None;
    if let LaunchDestination::Existing { server, session_id } = destination {
        ensure!(
            current.as_deref() == Some(*server),
            "Selected tmux server changed; refresh discovery"
        );
        selected = Some(*session_id);
    }
    let sessions = if current.is_some() {
        tmux.call(&[
            "list-sessions",
            "-F",
            "#{session_id}\x1f#{session_name}\x1f#{@muxscope_storage}",
        ])?
    } else {
        String::new()
    };
    let storage = storage_session(&sessions, selected)?;
    let fresh_owner = format!("v1-{}", nonce()?);
    let owner = storage.map(|(_, owner)| owner).unwrap_or(&fresh_owner);
    let channel = format!("muxscope-launch-{}", nonce()?);
    let socket_path = if tmux.socket.is_absolute() {
        tmux.socket.clone()
    } else {
        std::env::current_dir()?.join(&tmux.socket)
    };
    let socket = socket_path.to_str().context("Non-UTF8 tmux socket")?;
    let cwd = cwd.replace('#', "##");
    let selection = storage
        .map(|(session, _)| format!("{session}:"))
        .unwrap_or_else(|| STORAGE.into());
    let mut args = vec![
        if storage.is_some() {
            "new-window"
        } else {
            "new-session"
        },
        "-d",
        "-P",
        "-F",
        "#{session_id}:#{window_id}.#{pane_id}\x1f#{socket_path},#{pid}\x1f#{pane_pid}",
        "-c",
        &cwd,
        if storage.is_some() { "-t" } else { "-s" },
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
    let launched = if let Some(server) = &current {
        let (_, pid, _, _) =
            crate::history::server_parts(server).context("Invalid tmux server identity")?;
        let condition = if let Some(session) = selected {
            format!("#{{&&:#{{==:#{{pid}},{pid}}},#{{==:#{{session_id}},{session}}}}}")
        } else {
            format!("#{{==:#{{pid}},{pid}}}")
        };
        let command = queue(&args);
        let mut guarded = vec!["if-shell", "-F"];
        if let Some(session) = selected {
            guarded.extend(["-t", session]);
        }
        guarded.extend([condition.as_str(), command.as_str()]);
        tmux.call(&guarded)
    } else {
        tmux.call(&args)
    }
    .context("Managed launch may have started; do not replay")?;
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
    let mut install = if storage.is_none() {
        format!("{} ; ", queue(&["set-option", "-t", session, OWNER, owner]))
    } else {
        String::new()
    };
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
    let mut condition =
        format!("#{{&&:#{{==:#{{pid}},{server_pid}}},#{{==:#{{pane_pid}},{pid}}}}}");
    if storage.is_some() {
        condition = format!("#{{&&:{condition},#{{==:#{{{OWNER}}},{owner}}}}}");
    }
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
    #[test]
    fn storage_selection_refuses_collisions_and_stale_selections_before_launch() {
        assert!(storage_session("$1\x1fmuxscope-managed\x1f\n", None).is_err());
        assert!(storage_session("$1\x1fwork\x1f\n", Some("$9")).is_err());
        assert_eq!(
            storage_session("$1\x1fwork\x1f\n", Some("$1")).unwrap(),
            None
        );
        let renamed = format!("$2\x1fuser-renamed-storage\x1f{TOKEN}\n");
        assert_eq!(
            storage_session(&renamed, None).unwrap(),
            Some(("$2", TOKEN))
        );
        let duplicate = format!("{renamed}$3\x1fother\x1f{TOKEN}\n");
        assert!(storage_session(&duplicate, None).is_err());
        let collision = format!("{renamed}$3\x1fmuxscope-managed\x1f\n");
        assert!(storage_session(&collision, None).is_err());
    }
}
