//! The terminal hosts as the chooser reaches them over their sockets
//! ([`muxscope_host::client::Hosts`]), and the pane that carries the agents
//! the worker placed in it.
pub(crate) use muxscope_host::{
    Input as Typed, KeyPress, LaunchReceipt, Pin, TerminalRef,
    client::{Hosts, pinned},
    is_shell, validate_session,
};
use std::path::PathBuf;

/// A host pane with the agents the worker listed in it.
pub(crate) type Pane = muxscope_host::Pane<muxscope_protocol::agent::Agent>;

/// Every host of this user on the tmux server at `socket`.
pub(crate) fn hosts(socket: PathBuf) -> Hosts {
    Hosts::new(
        socket,
        muxscope_host::client::Settings {
            default_kind: Box::new(crate::launch_options::host),
            raise: Box::new(|pid| {
                let _ = crate::ui::focus_window(pid);
            }),
            discover: !cfg!(test),
            local: Vec::new(),
        },
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Hosts for a unit test: tmux at `socket` in this process, never the
    /// hosts the owner runs.
    pub(crate) fn hosts(socket: PathBuf) -> Hosts {
        Hosts::new(
            socket.clone(),
            muxscope_host::client::Settings {
                default_kind: Box::new(|| muxscope_host::TMUX.to_owned()),
                raise: Box::new(|_| {}),
                discover: false,
                local: vec![std::sync::Arc::new(muxscope_tmux::Tmux { socket })],
            },
        )
    }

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
}
