//! The boundary between the agent core and a terminal host that shows agents.
//!
//! The core finds, identifies, and controls agents on its own. A host only
//! answers where an agent is shown and what can be done there: its panes, the
//! project sessions that hold them, typed input, screen capture, and launches.
//! tmux is the one host today; agents outside every host need none of this.
use crate::{
    history::Entry,
    master_start::{Guard, Receipt},
};
use anyhow::Result;
use crossterm::event::KeyEvent;
use muxscope_protocol::Provider;
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) use crate::tmux::{LaunchDestination, LaunchReceipt, Pane, TerminalRef};

/// A project session the host shows.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Session {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub attached_clients: u32,
    pub activity: u64,
}

/// Input pinned to one pane's exact process. Each call rechecks that the
/// process still owns the pane before anything is typed.
pub(crate) trait Input {
    fn submit(&self, text: &str) -> Result<()>;
    fn key(&self, key: KeyEvent) -> Result<()>;
}

/// The host at `socket`, or the one this process runs in.
pub(crate) fn open(socket: Option<PathBuf>) -> Result<Arc<dyn Host>> {
    Ok(Arc::new(crate::tmux::Tmux::new(socket)?))
}

/// The host at an already resolved `socket`.
pub(crate) fn at(socket: &Path) -> Arc<dyn Host> {
    Arc::new(crate::tmux::Tmux {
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

    /// Settle a starting Master once its agent is discovered.
    fn observe_master_start(&self, server: &str, panes: &[Pane]);

    /// Project sessions, with the host lifetime they were read in.
    fn sessions(&self) -> Result<(String, Vec<Session>)>;

    /// The last `lines` lines of a pane's screen and scrollback.
    fn capture(&self, pane: &Pane, lines: u32) -> Result<String>;

    /// An opaque record of the clients currently showing the pane and their
    /// last input; empty when none does.
    fn pane_viewers(&self, pane: &Pane) -> Result<String>;

    /// An opaque revision that changes whenever someone types into the pane.
    fn input_revision(&self, server: &str, pane: &str) -> Result<String>;

    /// An opaque fingerprint of every pane's input revision.
    fn input_revisions(&self) -> String;

    fn pin(&self, pane: &Pane) -> Result<Box<dyn Input>>;

    fn launch_agent(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<LaunchReceipt>;

    fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        arguments: &[&str],
    ) -> Result<LaunchReceipt>;

    /// Start an agent for a schedule, resuming `session_id` when given.
    fn schedule_launch(
        &self,
        provider: Provider,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt>;

    fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    fn launch_master_command(
        &self,
        guard: &Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt>;

    fn master_receipt(&self, location: &TerminalRef) -> Result<Receipt>;

    /// Reopen an exited conversation from history.
    fn restore(&self, entry: &Entry) -> Result<LaunchReceipt>;

    /// Prove an idle agent can be restored exactly before it is stopped, and
    /// with `persist`, record what restoring it needs.
    fn validate_idle_restore(
        &self,
        entry: &Entry,
        pane_pid: u32,
        pane_start: &str,
        persist: bool,
    ) -> Result<()>;
}
