//! A machine's Claude sessions kept in step with what the admin shares: the
//! shared plugin folder the admin's proxy keeps at [`MOUNT`], which Claude
//! loads (`CLAUDE_CODE_PLUGIN_DIRS`).
//!
//! Claude reads a plugin's skills and MCP servers when a session starts or
//! its plugins reload. A change to the shared skills reloads each idle
//! session's plugins (`/reload-plugins`, no cost: the conversation and its
//! cache stay). New or removed MCP servers change the session's tools, which
//! Claude reloads only when asked to (`--force`, the next message is not
//! cached): only at the admin's request, for the sessions that predate the
//! change, each once idle, never one working, asking, or awaiting approval,
//! and never again on its own. A reload is confirmed by the Mod registering
//! again, as a plugin reload restarts it; then its chat gets a one-line
//! note. A session the reload cannot reach (no Mod connection, or the reload
//! is refused or never confirmed) gets one note to restart the conversation
//! instead, once, never again and never after a reload.
//!
//! What is kept across a restart of this plugin (`shared-reload.json` in its
//! state folder): the digests last seen, when the servers last changed, and
//! which sessions reloaded or were told, by process key. Never a prompt.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Where a machine sees its Claude proxy target; `shared/` is the plugin.
pub const MOUNT: &str = "/run/vendetta-claude";
/// How long a dispatched reload has to show the Mod registering again.
pub const CONFIRM: Duration = Duration::from_secs(30);
/// An idle session is reloaded once it has stayed idle this long;
/// `VENDETTA_TEST_SHARED_SETTLED_MS` in a test.
pub const SETTLED: Duration = Duration::from_secs(3);
/// The digest of nothing shared.
pub const EMPTY: &str = "e3b0c44298fc1c14";
const NOTES: usize = 64;
/// Refusals of an idle session's reload before it is given up on.
pub const REFUSALS: u8 = 5;
/// How long an admin's request that found nothing waits for the server
/// change it was made for.
const ARM: Duration = Duration::from_secs(30);

/// The shared folder this machine's Claude loads.
pub fn local_dir() -> PathBuf {
    Path::new(MOUNT).join("shared")
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Digests {
    pub skills: String,
    pub mcp: String,
}

pub fn digests(dir: &Path) -> Option<(Digests, i64)> {
    let path = dir.join("state.json");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let modified = std::fs::metadata(&path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some((
        Digests {
            skills: state["skills"].as_str()?.to_owned(),
            mcp: state["mcp"].as_str()?.to_owned(),
        },
        modified,
    ))
}

#[derive(Clone, Debug)]
pub struct Pending {
    pub force: bool,
    pub from: Option<String>,
    pub id: String,
    pub conversation_key: String,
    pub provider: String,
    pub pid: u32,
    pub start: String,
    /// When it went out, and the Mod's helper then.
    pub dispatched: Option<(Instant, Option<String>)>,
    pub idle_since: Option<Instant>,
    pub refusals: u8,
}

/// What survives a restart: no reload runs twice for one change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub seen: Option<Digests>,
    /// Sessions that started before this (ms) predate the shared servers.
    pub mcp_since_ms: i64,
    /// Sessions whose plugins reloaded since the current servers.
    pub loaded: BTreeMap<String, String>,
    /// Sessions told to restart for new tools: told once, never again.
    pub told: BTreeSet<String>,
}

#[derive(Default)]
pub struct Reloader {
    pub kept: Kept,
    pub pending: BTreeMap<String, Pending>,
    /// Stale sessions, as the last pass counted them.
    pub stale: usize,
    /// Notes for chats, newest last, by an id that grows across restarts.
    pub notes: VecDeque<(u64, String, String)>,
    next_note: u64,
    /// Notes not yet handed to the worker (`agent_note`).
    pub outbox: Vec<(String, String)>,
    /// An admin's request that found nothing yet, until when, and from whom.
    pub armed: Option<(Instant, Option<String>)>,
}

/// One live Claude session of this machine with a Mod bridge, outside shares.
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub provider: String,
    pub process_key: String,
    pub conversation_key: String,
    pub pid: u32,
    pub start: String,
    pub started_ms: i64,
    pub idle: bool,
}

/// The sessions of `provider` in a `list_agents` listing.
pub fn sessions(listed: &Value, provider: &str) -> Vec<Session> {
    listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|agent| agent["provider"] == provider && agent.get("shared").is_none())
        .filter_map(|agent| {
            let process_key = agent["process_key"].as_str()?.to_owned();
            if vendetta_protocol::machine_identity(&process_key).is_some() {
                return None;
            }
            let pid = u32::try_from(agent["pid"].as_u64()?).ok()?;
            let start = vendetta_protocol::process::process_start(pid);
            let started_ms = vendetta_protocol::process::started_ms(&start)?;
            Some(Session {
                id: agent["id"].as_str()?.to_owned(),
                provider: provider.to_owned(),
                conversation_key: agent["conversation_key"]
                    .as_str()
                    .unwrap_or(&process_key)
                    .to_owned(),
                process_key,
                pid,
                start,
                started_ms,
                idle: matches!(agent["state"].as_str(), Some("idle" | "input"))
                    && agent["question_pending"] != true,
            })
        })
        .collect()
}

/// The Mod's helper for `provider`'s process: a plugin reload starts a new one.
pub fn helper(state_dir: &Path, provider: &str, pid: u32, start: &str) -> Option<String> {
    let prefix = vendetta_harness::native::record_prefix(provider, pid, start);
    std::fs::read_dir(state_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let rest = name
                .strip_prefix(&prefix)?
                .strip_suffix(".json")?
                .to_owned();
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, rest))
        })
        .max()
        .map(|(_, rest)| rest)
}

impl Reloader {
    /// The shared folder as it is now: a server change starts a new
    /// "predates" (sessions that started before it), a skill change queues
    /// a plain reload of every session, and an admin's request that came
    /// before the change arrived applies to it. Both the pass and a request
    /// run it, so a request that comes before the pass has seen a delivery
    /// judges by what is there.
    pub fn observe(&mut self, current: &Digests, modified: i64, live: &[Session]) {
        match self.kept.seen.clone() {
            None => self.kept.mcp_since_ms = modified,
            Some(seen) => {
                if seen.mcp != current.mcp {
                    self.kept.mcp_since_ms = modified;
                    self.kept.loaded.clear();
                    if let Some((until, from)) = self.armed.take()
                        && Instant::now() < until
                    {
                        for session in live {
                            if self.stale(session, current, modified) {
                                self.queue(session, true, from.as_deref());
                            }
                        }
                    }
                }
                // Skills changed: every idle session reloads, at no cost.
                if seen.skills != current.skills {
                    for session in live {
                        self.queue(session, false, None);
                    }
                }
            }
        }
        self.kept.seen = Some(current.clone());
    }

    /// `session` waits for a reload once idle: the admin's (`force`) or a
    /// plain one. A plain reload not yet out becomes the admin's.
    pub fn queue(&mut self, session: &Session, force: bool, from: Option<&str>) {
        let entry = self
            .pending
            .entry(session.process_key.clone())
            .or_insert(Pending {
                force,
                from: None,
                id: session.id.clone(),
                conversation_key: session.conversation_key.clone(),
                provider: session.provider.clone(),
                pid: session.pid,
                start: session.start.clone(),
                dispatched: None,
                idle_since: None,
                refusals: 0,
            });
        if force && entry.dispatched.is_none() {
            entry.force = true;
            entry.from = from.map(str::to_owned);
        }
    }

    /// The conversations waiting for the admin's reload: `reload_pending`.
    pub fn forced(&self) -> BTreeSet<String> {
        self.pending
            .values()
            .filter(|pending| pending.force)
            .map(|pending| pending.conversation_key.clone())
            .collect()
    }

    /// A reload that cannot reach `key`: it is dropped and, if it was the
    /// admin's and the session has neither reloaded for these servers nor
    /// been told before, its chat is told once to restart. Returns whether
    /// a note was added.
    pub fn give_up(&mut self, key: &str, mcp: &str) -> bool {
        let Some(pending) = self.pending.remove(key) else {
            return false;
        };
        if !pending.force
            || self.kept.loaded.get(key).map(String::as_str) == Some(mcp)
            || !self.kept.told.insert(key.to_owned())
        {
            return false;
        }
        let from = pending.from.unwrap_or_else(|| "the admin".into());
        self.note(
            &pending.conversation_key,
            &format!("Restart this conversation to use the new tools from {from}"),
        );
        true
    }

    pub fn stale(&self, session: &Session, current: &Digests, since: i64) -> bool {
        current.mcp != EMPTY
            && session.started_ms < since
            && self.kept.loaded.get(&session.process_key) != Some(&current.mcp)
    }

    pub fn note(&mut self, conversation_key: &str, text: &str) {
        // Ids grow across restarts, so a host following them never skips one.
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64 * 1000;
        self.next_note = (self.next_note + 1).max(now);
        self.notes
            .push_back((self.next_note, conversation_key.to_owned(), text.to_owned()));
        while self.notes.len() > NOTES {
            self.notes.pop_front();
        }
        self.outbox
            .push((conversation_key.to_owned(), text.to_owned()));
    }

    /// The admin's request against the shared folder as it is now: each
    /// session that predates its servers waits to reload once idle, and one
    /// with no Mod connection (`has_mod`) is told to restart. Finding none,
    /// the request holds for [`ARM`]: the delivery it was made for may not
    /// be here yet.
    pub fn ask(
        &mut self,
        current: &Digests,
        modified: i64,
        live: &[Session],
        from: Option<&str>,
        has_mod: impl Fn(&Session) -> bool,
    ) -> Vec<Value> {
        self.observe(current, modified, live);
        let since = self.kept.mcp_since_ms;
        let mut sessions = Vec::new();
        for session in live {
            if !self.stale(session, current, since) {
                continue;
            }
            self.queue(session, true, from);
            // No Mod connection: told to restart now, not when idle.
            if !has_mod(session) {
                self.give_up(&session.process_key, &current.mcp);
                sessions.push(json!({"conversation_key": session.conversation_key,
                    "state": "restart"}));
                continue;
            }
            sessions.push(json!({"conversation_key": session.conversation_key,
                "state": if session.idle { "reloading" } else { "pending" }}));
        }
        self.armed = sessions
            .is_empty()
            .then(|| (Instant::now() + ARM, from.map(str::to_owned)));
        sessions
    }

    /// Forgets sessions that ended.
    pub fn retain(&mut self, live: &[Session]) {
        let alive: BTreeSet<&str> = live.iter().map(|s| s.process_key.as_str()).collect();
        self.pending.retain(|key, _| alive.contains(key.as_str()));
        self.kept
            .loaded
            .retain(|key, _| alive.contains(key.as_str()));
        self.kept.told.retain(|key| alive.contains(key.as_str()));
    }

    /// `{stale, pending}`: sessions that predate the shared servers, and
    /// reloads waiting for idle.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.stale as u64,
            self.pending.values().filter(|p| p.force).count() as u64,
        )
    }

    /// The notes after `after`, as `status` says them.
    pub fn notes_after(&self, after: u64) -> Vec<Value> {
        self.notes
            .iter()
            .filter(|(id, _, _)| *id > after)
            .map(|(id, key, text)| json!({"id": id, "conversation_key": key, "text": text}))
            .collect()
    }
}

/// The kept part, read at start; nothing when it is missing or unreadable.
pub fn load(path: &Path) -> Kept {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes the kept part whole, private to this account.
pub fn save(path: &Path, kept: &Kept) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let partial = path.with_extension("json.partial");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)
        .with_context(|| format!("Open {}", partial.display()))?;
    file.write_all(&serde_json::to_vec(kept)?)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(started_ms: i64) -> Session {
        Session {
            id: "a".into(),
            provider: "claude".into(),
            process_key: "p".into(),
            conversation_key: "c".into(),
            pid: 1,
            start: "1".into(),
            started_ms,
            idle: true,
        }
    }

    fn shared(mcp: &str) -> Digests {
        Digests {
            skills: EMPTY.into(),
            mcp: mcp.into(),
        }
    }

    #[test]
    fn a_session_predates_the_shared_servers_until_it_reloads() {
        let session = session(1_000);
        let mut state = Reloader::default();
        let current = shared("abc");
        assert!(state.stale(&session, &current, 2_000));
        assert!(
            !state.stale(&session, &current, 500),
            "started after the change"
        );
        state.kept.loaded.insert("p".into(), "abc".into());
        assert!(!state.stale(&session, &current, 2_000));
        let nothing = Digests {
            skills: "x".into(),
            mcp: EMPTY.into(),
        };
        assert!(!Reloader::default().stale(&session, &nothing, 2_000));
    }

    // 19:07, before the share at 19:38.
    fn shopping() -> Session {
        session(1_907)
    }

    #[test]
    fn a_request_before_the_pass_sees_the_new_server_still_reloads_what_predates_it() {
        let live = [shopping()];
        let mut state = Reloader::default();
        // The machine's worker started at 18:00 and its pass saw what was shared then.
        state.observe(&shared(EMPTY), 1_800, &live);
        // At 19:38 the server is delivered, and the admin's request comes
        // before the next pass.
        let said = state.ask(&shared("ebag"), 1_938, &live, Some("Georgi"), |_| true);
        assert_eq!(
            said,
            vec![json!({"conversation_key": "c", "state": "reloading"})]
        );
        let pending = &state.pending["p"];
        assert!(pending.force && pending.from.as_deref() == Some("Georgi"));
        assert!(state.armed.is_none(), "it found its sessions");
        assert_eq!(state.forced(), BTreeSet::from(["c".to_owned()]));
        // The pass after it sees nothing new and keeps the reload.
        state.observe(&shared("ebag"), 1_938, &live);
        assert!(state.pending["p"].force);
    }

    #[test]
    fn a_request_before_the_delivery_takes_the_server_that_comes_soon_after() {
        let live = [shopping()];
        let mut state = Reloader::default();
        state.observe(&shared(EMPTY), 1_800, &live);
        let said = state.ask(&shared(EMPTY), 1_800, &live, Some("Georgi"), |_| true);
        assert!(said.is_empty() && state.pending.is_empty());
        // Delivered after the request: the pass takes it as the admin's.
        state.observe(&shared("ebag"), 1_938, &live);
        let pending = &state.pending["p"];
        assert!(pending.force && pending.from.as_deref() == Some("Georgi"));
        // Once: a later change is not the admin's request.
        state.pending.clear();
        state.observe(&shared("other"), 1_950, &live);
        assert!(state.pending.is_empty(), "reloaded again on its own");
    }

    #[test]
    fn a_request_that_found_nothing_holds_only_a_while() {
        let live = [shopping()];
        let mut state = Reloader::default();
        state.observe(&shared(EMPTY), 1_800, &live);
        state.ask(&shared(EMPTY), 1_800, &live, None, |_| true);
        state.armed.as_mut().unwrap().0 = Instant::now() - Duration::from_secs(1);
        state.observe(&shared("ebag"), 1_938, &live);
        assert!(state.pending.is_empty(), "a stale request reloaded");
    }

    fn waiting(force: bool) -> Pending {
        Pending {
            force,
            from: Some("Georgi".into()),
            id: "a".into(),
            conversation_key: "c".into(),
            provider: "claude".into(),
            pid: 1,
            start: "1".into(),
            dispatched: None,
            idle_since: None,
            refusals: 0,
        }
    }

    #[test]
    fn a_reload_that_cannot_reach_a_session_tells_its_chat_to_restart_once() {
        let mut state = Reloader::default();
        state.pending.insert("p".into(), waiting(true));
        assert!(state.give_up("p", "abc"));
        assert!(state.pending.is_empty());
        let texts: Vec<_> = state.outbox.clone();
        assert_eq!(
            texts,
            [(
                "c".to_owned(),
                "Restart this conversation to use the new tools from Georgi".to_owned()
            )]
        );
        // Asked again and failing again: never a second note.
        state.pending.insert("p".into(), waiting(true));
        assert!(!state.give_up("p", "abc"));
        assert_eq!(state.notes.len(), 1);
        // A skills reload is not the admin's request: nothing to say.
        state.pending.insert("q".into(), waiting(false));
        assert!(!state.give_up("q", "abc"));
        // A session that already reloaded for these servers is never told.
        state.kept.loaded.insert("r".into(), "abc".into());
        state.pending.insert("r".into(), waiting(true));
        assert!(!state.give_up("r", "abc"));
        assert_eq!(state.notes.len(), 1);
    }

    #[test]
    fn what_is_kept_survives_a_restart_and_reloads_nothing_twice() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("harness-claude/shared-reload.json");
        assert_eq!(load(&path), Kept::default());
        let live = [shopping()];
        let mut state = Reloader::default();
        state.observe(&shared(EMPTY), 1_800, &live);
        state.ask(&shared("ebag"), 1_938, &live, Some("Georgi"), |_| true);
        // The reload went through.
        state.pending.clear();
        state.kept.loaded.insert("p".into(), "ebag".into());
        save(&path, &state.kept).unwrap();
        // A restarted plugin, asked again for the same servers.
        let mut again = Reloader {
            kept: load(&path),
            ..Reloader::default()
        };
        assert_eq!(again.kept, state.kept);
        let said = again.ask(&shared("ebag"), 1_938, &live, Some("Georgi"), |_| true);
        assert!(said.is_empty() && again.pending.is_empty(), "{said:?}");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn note_ids_grow_across_a_restart() {
        let mut first = Reloader::default();
        first.note("c", "one");
        let id = first.notes[0].0;
        let mut second = Reloader::default();
        second.note("c", "two");
        assert!(second.notes[0].0 >= id);
        assert_eq!(first.notes_after(id), Vec::<Value>::new());
        assert_eq!(first.notes_after(id - 1).len(), 1);
    }

    #[test]
    fn the_empty_digest_is_that_of_nothing() {
        use sha2::{Digest, Sha256};
        let digest: String = Sha256::digest(b"")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(&digest[..16], EMPTY);
    }
}
