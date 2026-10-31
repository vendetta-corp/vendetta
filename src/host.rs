//! The boundary between the agent core and a terminal host that shows agents.
//!
//! The core finds, identifies, and controls agents on its own. A host only
//! answers where an agent is shown and what can be done there: its panes, the
//! project sessions that hold them, typed input, screen capture, and placing a
//! launch. The core's launch rules (`crate::launch`) run on top of that. tmux
//! (`muxscope-tmux`) is the one host today; agents outside every host need
//! none of this.
use crate::{
    codex::Agent,
    history::Entry,
    master_start::{Guard, Receipt},
};
use anyhow::Result;
use crossterm::event::KeyEvent;
use muxscope_protocol::Provider;
use muxscope_tmux::Tmux;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) use muxscope_tmux::{LaunchDestination, LaunchReceipt, Session, TerminalRef};

/// A host pane with the agents the core placed in it.
pub(crate) type Pane = muxscope_tmux::Pane<Agent>;

/// Input pinned to one pane's exact process. Each call rechecks that the
/// process still owns the pane before anything is typed.
pub(crate) trait Input {
    fn submit(&self, text: &str) -> Result<()>;
    fn key(&self, key: KeyEvent) -> Result<()>;
}

/// The host at `socket`, or the one this process runs in.
pub(crate) fn open(socket: Option<PathBuf>) -> Result<Arc<dyn Host>> {
    Ok(Arc::new(Tmux::new(socket)?))
}

/// The host at an already resolved `socket`.
pub(crate) fn at(socket: &Path) -> Arc<dyn Host> {
    Arc::new(Tmux {
        socket: socket.to_owned(),
    })
}

pub(crate) trait Host: Send + Sync {
    /// The host's own address. It scopes the Master, Personal Hub, and the
    /// launches the scheduler makes into this host.
    fn socket(&self) -> &Path;

    /// The current host lifetime; placed agents carry it as their server.
    fn server_key(&self) -> Result<String>;

    /// Every pane, without agents placed into them yet.
    fn panes(&self) -> Result<Vec<Pane>>;

    /// Project sessions, with the host lifetime they were read in.
    fn sessions(&self) -> Result<(String, Vec<Session>)>;

    /// The last `lines` lines of a pane's screen and scrollback.
    fn capture(&self, pane: &Pane, lines: u32) -> Result<String>;

    /// A pane's visible screen with its text attributes.
    fn screen(&self, pane: &Pane) -> Result<muxscope_tmux::Screen>;

    /// An opaque record of the clients currently showing the pane and their
    /// last input; empty when none does.
    fn pane_viewers(&self, pane: &Pane) -> Result<String>;

    /// An opaque revision that changes whenever someone types into the pane.
    fn input_revision(&self, server: &str, pane: &str) -> Result<String>;

    /// An opaque fingerprint of every pane's input revision.
    fn input_revisions(&self) -> String;

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>>;

    /// The project a launch destination names, checked against the live host.
    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String>;

    /// Start `command` in a fresh pane of the destination's project. The core
    /// has already checked and fenced the launch; the host only places it.
    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    /// The live process the pane at `location` was started with.
    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt>;

    /// Settle a starting Master once its agent is discovered.
    fn observe_master_start(&self, server: &str, panes: &[Pane]) {
        crate::launch::observe_master_start(self, server, panes)
    }

    fn launch_agent(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::agent(self, provider, cwd, destination, arguments)
    }

    fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::profile(self, provider, cwd, destination, profile, arguments)
    }

    /// Start an agent for a schedule, resuming `session_id` when given.
    fn schedule_launch(
        &self,
        provider: Provider,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        crate::launch::scheduled(self, provider, cwd, session, arguments, session_id)
    }

    fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::command(self, cwd, destination, command)
    }

    fn launch_master_command(
        &self,
        guard: &Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        crate::launch::master_command(self, guard, project, cwd, destination, command)
    }

    /// Reopen an exited conversation from history.
    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt> {
        crate::launch::restore(self, entry)
    }

    /// Prove an idle agent can be restored exactly before it is stopped, and
    /// with `persist`, record what restoring it needs.
    fn validate_idle_restore(
        &self,
        entry: &Entry,
        pane_pid: u32,
        pane_start: &str,
        persist: bool,
    ) -> Result<()> {
        crate::launch::validate_idle_restore(entry, pane_pid, pane_start, persist)
    }
}

impl Host for Tmux {
    fn socket(&self) -> &Path {
        &self.socket
    }

    fn server_key(&self) -> Result<String> {
        Tmux::server_key(self)
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        Tmux::panes(self)
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        Tmux::sessions(self)
    }

    fn capture(&self, pane: &Pane, lines: u32) -> Result<String> {
        Tmux::capture(self, pane, lines)
    }

    fn screen(&self, pane: &Pane) -> Result<muxscope_tmux::Screen> {
        pane.tmux()?.screen(&pane.id)
    }

    fn pane_viewers(&self, pane: &Pane) -> Result<String> {
        Tmux::pane_viewers(self, pane)
    }

    fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        Tmux::input_revision(self, server, pane)
    }

    fn input_revisions(&self) -> String {
        Tmux::input_revisions(self)
    }

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>> {
        Ok(Box::new(PinnedPane {
            tmux: self.clone(),
            target: muxscope_tmux::input::Target::new(pane)?,
        }))
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        Tmux::launch_project(self, destination)
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::place(self, cwd, destination, command)
    }

    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt> {
        let root = self.root(location)?;
        Ok(Receipt {
            target: root.target,
            server: root.server,
            pane_pid: root.pane_pid,
            pane_start: root.pane_start,
        })
    }
}

/// Typed input pinned to one tmux pane's exact process.
struct PinnedPane {
    tmux: Tmux,
    target: muxscope_tmux::input::Target,
}

impl Input for PinnedPane {
    fn submit(&self, text: &str) -> Result<()> {
        self.target.submit(&self.tmux, text)
    }

    fn key(&self, key: KeyEvent) -> Result<()> {
        self.target.key(&self.tmux, key)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn panes() -> Vec<Pane> {
        (0..3)
            .map(|i| Pane {
                server: "test,1".into(),
                session: "$1".into(),
                session_name: "project".into(),
                managed_project: None,
                attached: true,
                activity: 1,
                window: format!("@{}", i / 2),
                window_index: i / 2,
                window_name: format!("tab {}", i / 2),
                window_active: i == 0,
                id: format!("%{i}"),
                index: i % 2,
                active: i % 2 == 0,
                pid: 100 + i,
                command: "fish".into(),
                title: "Terminal title".into(),
                cwd: "/tmp/project".into(),
                dead: false,
                agents: vec![],
            })
            .collect()
    }

    pub(crate) fn master_pane() -> Pane {
        muxscope_tmux::parse_pane(
            &[
                "$1",
                "configured-master",
                "0",
                "0",
                "@1",
                "0",
                "Master",
                "1",
                "%1",
                "0",
                "1",
                "100",
                "fish",
                "/tmp",
                "0",
                "Master",
            ]
            .join("\x1f"),
        )
        .unwrap()
    }
}
