use crate::{
    codex::{State, ranked_agents},
    hooks::HookState,
    tmux::Pane,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const JOURNAL_LIMIT: usize = 256;
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Started,
    Working,
    Input,
    Approval,
    Completed,
    Interrupted,
    Stopped,
    Error,
    Detected,
}

impl Activity {
    pub fn of(state: State, detail: &str) -> Self {
        match state {
            State::Running => Self::Working,
            State::Approval => Self::Approval,
            State::Input if detail.starts_with("Turn complete") => Self::Completed,
            State::Input if detail.starts_with("Agent error") => Self::Error,
            State::Input => Self::Input,
            State::Idle if detail == "Session ended" => Self::Stopped,
            State::Idle if detail == "Interrupted" => Self::Interrupted,
            State::Idle => Self::Started,
            State::Unknown => Self::Detected,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Working => "started working",
            Self::Input => "asked for input",
            Self::Approval => "asked for permission",
            Self::Completed => "completed · ready for you",
            Self::Interrupted => "interrupted",
            Self::Stopped => "stopped",
            Self::Error => "reported an error",
            Self::Detected => "detected",
        }
    }
    pub fn attention(self) -> bool {
        matches!(
            self,
            Self::Input | Self::Approval | Self::Completed | Self::Error
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub server: String,
    pub pane: String,
    pub tmux_session: String,
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    pub state: State,
    pub detail: String,
    pub updated_ms: i64,
    pub title: String,
    pub project: String,
    pub tab: String,
}

impl Entry {
    /// Process identity stays stable across linked sessions and conversation renames.
    pub fn agent_key(&self) -> (String, String, u32, String) {
        (
            self.server.clone(),
            self.provider.clone(),
            self.pid,
            self.process_start.clone(),
        )
    }

    pub fn matches_pane(&self, pane: &Pane) -> bool {
        pane.id == self.pane && pane.session == self.tmux_session
    }
    pub fn activity(&self) -> Activity {
        Activity::of(self.state, &self.detail)
    }
    fn identity(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            self.server,
            self.tmux_session,
            self.pane,
            self.provider,
            self.pid,
            self.process_start,
            self.session_id
        )
    }
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{:?}",
            self.identity(),
            self.updated_ms,
            self.activity()
        )
    }
    fn same_agent(&self, other: &Self) -> bool {
        self.server == other.server
            && self.pane == other.pane
            && self.tmux_session == other.tmux_session
            && self.provider == other.provider
            && self.pid == other.pid
            && self.process_start == other.process_start
            && self.session_id == other.session_id
    }
}

pub fn directory() -> PathBuf {
    crate::hooks::directory().join("history")
}

pub fn server_identity(server: &str) -> String {
    let Some(pid) = server
        .rsplit_once(',')
        .and_then(|(_, pid)| pid.parse::<u32>().ok())
    else {
        return String::new();
    };
    let start = crate::codex::process_start(pid);
    if start.is_empty() {
        String::new()
    } else {
        format!("{server},{start}")
    }
}

pub fn record_hook(signal: &HookState) -> Result<()> {
    let (Ok(tmux), Ok(pane)) = (std::env::var("TMUX"), std::env::var("TMUX_PANE")) else {
        return Ok(());
    };
    let Some((server, session)) = tmux.rsplit_once(',') else {
        return Ok(());
    };
    let server = server_identity(server);
    if server.is_empty() {
        return Ok(());
    }
    let entry = Entry {
        server,
        pane,
        tmux_session: format!("${session}"),
        provider: signal.provider.clone(),
        pid: signal.pid,
        process_start: signal.process_start.clone(),
        session_id: signal.session_id.clone(),
        state: signal.state,
        detail: signal.detail.clone(),
        updated_ms: signal.updated_ms,
        title: String::new(),
        project: String::new(),
        tab: String::new(),
    };
    append(&directory(), "hook", &entry)?;
    Ok(())
}

// Each writer has a bounded journal. Atomic replacement keeps readers away from
// partial JSON; a nonblocking lock coalesces concurrent hooks/chooser instances.
fn append(dir: &Path, source: &str, entry: &Entry) -> Result<bool> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Coordinate expiry with writers, including writers waiting on a journal
    // lock. Lock the directory inode so cleanup cannot split a lock namespace.
    let directory_lock = fs::File::open(dir)?;
    if directory_lock.try_lock_shared().is_err() {
        return Ok(false);
    }
    let name = format!(
        "{source}-{}-{}-{}",
        entry.provider, entry.pid, entry.process_start
    );
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(format!("{name}.lock")))?;
    // A concurrent hook (or a fork briefly inheriting its lock) may still be
    // finishing. Retry briefly, with a strict bound on observer latency.
    for attempt in 0..5 {
        if lock.try_lock().is_ok() {
            break;
        }
        if attempt == 4 {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let destination = dir.join(format!("{name}.json"));
    let mut entries = fs::read(&destination)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        .unwrap_or_default();
    if entries
        .last()
        .is_some_and(|last| last.same_agent(entry) && last.activity() == entry.activity())
    {
        return Ok(false);
    }
    entries.push(entry.clone());
    if entries.len() > JOURNAL_LIMIT {
        entries.drain(..entries.len() - JOURNAL_LIMIT);
    }
    let temporary = dir.join(format!(".{name}-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(&entries)?)?;
    fs::rename(&temporary, destination)?;
    Ok(true)
}
fn expired(modified: std::time::SystemTime) -> bool {
    modified
        .elapsed()
        .is_ok_and(|age| age.as_millis() >= MAX_AGE_MS as u128)
}

fn reclaim(path: &Path) {
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return;
    };
    if !stem.starts_with("hook-") && !stem.starts_with("observed-") {
        return;
    }
    let mut identity = stem.rsplitn(3, '-');
    let Some(start) = identity.next().filter(|start| start.parse::<u64>().is_ok()) else {
        return;
    };
    let Some(pid) = identity.next().and_then(|pid| pid.parse::<u32>().ok()) else {
        return;
    };
    let current = crate::codex::process_start(pid);
    let dead = if current.is_empty() {
        fs::metadata(format!("/proc/{pid}"))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    } else {
        current != start
    };
    if !dead {
        return;
    }
    if path.extension().is_some_and(|ext| ext == "lock") {
        match fs::metadata(path.with_extension("json")) {
            Ok(metadata) if metadata.modified().is_ok_and(expired) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return,
        }
        // Never unlink a journal lock while a writer holds it.
        let Ok(lock) = fs::OpenOptions::new().write(true).open(path) else {
            return;
        };
        if lock.try_lock().is_ok() {
            let _ = fs::remove_file(path);
        }
    } else {
        let lock_path = path.with_extension("lock");
        if lock_path.exists() {
            let Ok(lock) = fs::OpenOptions::new().write(true).open(lock_path) else {
                return;
            };
            if lock.try_lock().is_err() {
                return;
            }
            let _ = fs::remove_file(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn load(dir: &Path, server: &str, now: i64) -> Vec<Entry> {
    let Ok(files) = fs::read_dir(dir) else {
        return vec![];
    };
    let cleanup_lock = fs::File::open(dir)
        .ok()
        .filter(|lock| lock.try_lock().is_ok());
    let mut files: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let extension = path.extension()?;
            if extension != "json" && extension != "lock" {
                return None;
            }
            let modified = file.metadata().ok()?.modified().ok()?;
            if expired(modified) {
                if cleanup_lock.is_some() {
                    reclaim(&path);
                }
                return None;
            }
            (extension == "json").then_some((modified, path))
        })
        .collect();
    drop(cleanup_lock);
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut entries: Vec<_> = files
        .into_iter()
        .take(256)
        .filter_map(|(_, path)| fs::read(path).ok())
        .filter_map(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        .flat_map(|entries| entries.into_iter().rev())
        .filter(|entry| entry.server == server && entry.updated_ms >= now - MAX_AGE_MS)
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
    let mut seen = std::collections::HashSet::new();
    let mut last_activity = std::collections::HashMap::new();
    entries.retain(|entry| {
        let agent = entry.identity();
        seen.insert(entry.key())
            && last_activity.insert(agent, entry.activity()) != Some(entry.activity())
    });
    entries
}

pub fn refresh(server: &str, panes: &[Pane], limit: usize) -> Vec<Entry> {
    let dir = directory();
    let now = chrono::Utc::now().timestamp_millis();
    let entries = load(&dir, server, now);
    let mut live = live_entries(server, panes);
    // Existing agents without the new hooks still contribute observed changes.
    // Never invent activity during intervals when neither hooks nor the chooser ran.
    for current in &live {
        let mut entry = current.clone();
        if entry.updated_ms == 0 {
            entry.updated_ms = now;
        }
        if let Some(last) = entries.iter().find(|last| last.same_agent(&entry))
            && (last.activity() == entry.activity() || last.updated_ms > entry.updated_ms)
        {
            continue;
        }
        let _ = append(&dir, "observed", &entry);
    }
    // Journals retain transitions, not navigable targets. Only the monitor's
    // current process lifetimes belong in history, just as in the HUD.
    live.truncate(limit);
    live
}

fn live_entries(server: &str, panes: &[Pane]) -> Vec<Entry> {
    ranked_agents(panes, usize::MAX)
        .into_iter()
        .map(|item| {
            let pane = item.pane;
            let agent = item.agent;
            Entry {
                server: server.into(),
                pane: pane.id.clone(),
                tmux_session: pane.session.clone(),
                provider: agent.provider.clone(),
                pid: agent.pid,
                process_start: crate::codex::process_start(agent.pid),
                session_id: agent.session_id.clone(),
                state: agent.state,
                detail: agent.detail.clone(),
                updated_ms: agent.updated_ms,
                title: agent.title.clone(),
                project: pane.session_name.clone(),
                tab: format!("{}: {}", pane.window_index, pane.window_name),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_preserves_live_recent_and_locked_journals() {
        let dir = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now()
            - std::time::Duration::from_millis(MAX_AGE_MS as u64 + 60_000);
        let write = |name: &str, aged: bool| {
            let path = dir.path().join(name);
            fs::write(&path, b"[]").unwrap();
            if aged {
                fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
            path
        };
        let expired = write("hook-codex-4294967295-1.json", true);
        let expired_lock = write("hook-codex-4294967295-1.lock", true);
        let recent = write("hook-codex-4294967295-2.json", false);
        let recent_lock = write("hook-codex-4294967295-2.lock", true);
        let held = write("hook-codex-4294967295-3.json", true);
        let held_lock = write("hook-codex-4294967295-3.lock", true);
        let lock = fs::OpenOptions::new().write(true).open(&held_lock).unwrap();
        lock.try_lock().unwrap();
        let pid = std::process::id();
        let live = write(
            &format!("hook-codex-{pid}-{}.json", crate::codex::process_start(pid)),
            true,
        );
        let unknown = write("unrelated.json", true);
        load(dir.path(), "fixture", chrono::Utc::now().timestamp_millis());
        assert!(!expired.exists());
        assert!(!expired_lock.exists());
        for path in [&recent, &recent_lock, &held, &held_lock, &live, &unknown] {
            assert!(path.exists(), "removed {}", path.display());
        }
        drop(lock);
        load(dir.path(), "fixture", chrono::Utc::now().timestamp_millis());
        assert!(!held.exists());
        assert!(!held_lock.exists());
    }

    fn entry() -> Entry {
        Entry {
            server: "/tmp/socket,123".into(),
            pane: "%4".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: 42,
            process_start: "99".into(),
            session_id: "thread".into(),
            state: State::Running,
            detail: "Working".into(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
            title: "Task".into(),
            project: "project".into(),
            tab: "1: agent".into(),
        }
    }
    #[test]
    fn journals_persist_transitions_without_tool_spam_and_separate_servers() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = entry();
        assert!(append(dir.path(), "hook", &e).unwrap());
        e.detail = "Tool: exec_command".into();
        assert!(!append(dir.path(), "hook", &e).unwrap());
        e.state = State::Input;
        e.detail = "Question needs an answer".into();
        e.updated_ms += 1;
        assert!(append(dir.path(), "hook", &e).unwrap());
        e.detail = "Turn complete · ready for you".into();
        e.updated_ms += 1;
        assert!(append(dir.path(), "hook", &e).unwrap());
        let loaded = load(dir.path(), &e.server, e.updated_ms);
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].activity(), Activity::Completed);
        assert_eq!(loaded[1].activity(), Activity::Input);
        assert!(load(dir.path(), "/tmp/socket,456", e.updated_ms).is_empty());
        assert!(load(dir.path(), &e.server, e.updated_ms + MAX_AGE_MS + 1).is_empty());
    }
    #[test]
    fn journals_bound_retention_and_ignore_damaged_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = entry();
        for i in 0..300 {
            e.state = if i % 2 == 0 {
                State::Running
            } else {
                State::Input
            };
            e.updated_ms += 1;
            assert!(append(dir.path(), "hook", &e).unwrap());
        }
        fs::write(dir.path().join("broken.json"), b"{partial").unwrap();
        let loaded = load(dir.path(), &e.server, e.updated_ms);
        assert_eq!(loaded.len(), JOURNAL_LIMIT);
        assert_eq!(loaded[0].updated_ms, e.updated_ms);
    }
}
