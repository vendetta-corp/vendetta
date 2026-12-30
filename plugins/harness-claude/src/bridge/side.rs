//! What the record and its socket ask of Claude ([`Harness`]), with a Mod or without a terminal,
//! and when a model, an effort or a compaction newly told is in Claude's transcript too.

use super::jobs::Jobs;
use super::wire::{Compacted, HeaderEffort, Held, SwitchLines, Switching, queued, recorded};
use super::{POLICY_WAIT_FOR, background_shells, command_time, limit, login_renewed};
use anyhow::Result;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::native::{Running, Usage};
use vendetta_harness::status::BackgroundKind;
use vendetta_keeper::host::Harness;
use vendetta_keeper::wire::{Hit, Queued};

/// A Claude's record and socket.
pub(super) type Host = vendetta_keeper::host::Host<Side>;

#[derive(Default)]
pub(super) struct Side {
    /// The Mod's poll waiting for a command: while it is open, the Mod is there.
    pub(super) held: Option<Held>,
    /// Since when the Mod waits on Claude's organization policy, which refuses
    /// its posts until it loads; ends at the Mod's next state (#255).
    pub(super) policy_wait: Option<Instant>,
    /// The model and effort Claude's header names, or a Claude without a terminal its own.
    pub(super) effort: Option<HeaderEffort>,
    /// Those last noted.
    pub(super) header: Option<HeaderEffort>,
    pub(super) switching: Option<Switching>,
    pub(super) switches: SwitchLines,
    /// A compaction that ended, until the transcript tells of it.
    pub(super) compacted: Option<Compacted>,
    /// Which commands and watchers the transcript says were left running, and which are over.
    pub(super) jobs: Jobs,
}

impl Harness for Side {
    fn command_time(command: &Value, slash: bool) -> Duration {
        command_time(command, slash)
    }
    fn there(&self) -> bool {
        self.held.is_some()
    }
    fn policy_waits(&self) -> bool {
        self.policy_wait
            .is_some_and(|since| since.elapsed() < POLICY_WAIT_FOR)
    }
    fn shells(root: u32) -> Vec<(String, u32)> {
        background_shells(root)
    }
    fn look(&mut self, session: &str, turn: bool, now_ms: i64) -> bool {
        self.jobs.look(session, turn, now_ms)
    }
    fn left(&self, turn: bool) -> Vec<(String, BackgroundKind)> {
        (self.jobs.open(turn).into_iter())
            .map(|(id, kind)| (id.to_owned(), kind))
            .collect()
    }
    fn over(&self, id: &str, turn: bool) -> bool {
        self.jobs.over(id, turn)
    }
    fn resets_ms(hit: &Hit, usage: Option<&Usage>) -> Option<i64> {
        limit::resets_ms(hit, usage, chrono::Utc::now())
    }
    fn login_renewed(process_start: &str) -> bool {
        login_renewed(process_start)
    }
    fn queued(session: &str) -> Option<Queued> {
        queued(session)
    }
    fn recorded(was: &Queued, session: &str) -> bool {
        recorded(was, session)
    }
    /// One account's sessions share their limits.
    fn config() -> Option<PathBuf> {
        std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))
            .and_then(|dir| fs::canonicalize(dir).ok())
    }
    fn running(&self, config: Option<&Path>) -> Option<Running> {
        self.effort.as_ref().map(|effort| effort.running(config))
    }
}

/// What Claude tells a moment before its transcript, which `agent_info` reads, does.
pub(super) trait Told {
    /// Notes a model or effort the header newly names.
    fn note_header(&mut self);
    /// Notes that the compaction last told of is over, as this state says.
    fn note_compacted(&mut self);
    /// Tells of a noted change once `agent_info` answers with it, else after
    /// [`super::SWITCH_WAIT`] and again if a switch's line comes later.
    fn settle_switch(&mut self) -> Result<()>;
}

impl Told for Host {
    fn note_header(&mut self) {
        let Some(now) = self.own.effort.clone() else {
            return;
        };
        if self.own.header.as_ref() == Some(&now) {
            return;
        }
        let was = self.own.header.replace(now.clone());
        self.own.switching = match (was, self.own.switching.take()) {
            (Some(was), Some(switching)) => Some(switching.then(was, now)),
            (Some(was), None) => Some(Switching::new(was, now)),
            // The first a helper reads is no change. One an earlier helper of the
            // session did not live to tell has its line since that one last did.
            (None, _) => {
                let session = &self.identity.session_id;
                let earlier = self.observed.as_ref().filter(|was| was.session == *session);
                self.own.switches = SwitchLines::since(earlier.map_or_else(
                    || chrono::Utc::now().timestamp_millis(),
                    |was| was.choice_ms.map_or(was.heard, |told| told + 1),
                ));
                earlier.map(|_| Switching::handed_over(now))
            }
        };
    }
    fn note_compacted(&mut self) {
        let session = &self.identity.session_id;
        let was = self.observed.as_ref().filter(|was| was.session == *session);
        let compacts = self.snapshot.as_ref().is_some_and(|s| s.compacting);
        if let Some(since) = was.and_then(|was| was.compacting_ms).filter(|_| !compacts) {
            self.own.compacted = Some(Compacted::new(since));
        }
    }
    fn settle_switch(&mut self) -> Result<()> {
        let session = &self.identity.session_id;
        let mut tell = false;
        if let Some(switching) = &mut self.own.switching {
            let (now, over) = switching.look(&mut self.own.switches, session);
            tell = now;
            if over {
                self.own.switching = None;
            }
        }
        if let Some(compacted) = &mut self.own.compacted
            && compacted.look(&mut self.own.switches, session)
        {
            self.own.compacted = None;
            tell = true;
        }
        if tell {
            let now = chrono::Utc::now().timestamp_millis();
            self.choice_ms = Some(self.choice_ms.map_or(now, |was| now.max(was + 1)));
            self.persist()?;
        }
        Ok(())
    }
}
