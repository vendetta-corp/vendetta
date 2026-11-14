//! The chooser's connection to the worker's control socket. Agent, schedule,
//! task, and history actions use the same core methods as the app and
//! messaging; tmux stays local for the pane tree and navigation.
use anyhow::{Context, Result, ensure};
use muxscope_protocol::Client;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

pub(crate) struct Server(Client);

impl Server {
    fn connect(tmux_socket: &Path) -> Result<Self> {
        let path = muxscope_protocol::socket_path()?;
        let client = Client::connect(&path, "chooser")
            .context("The Muxscope worker is not running; start it with `muxscope notify start`")?;
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let served = &client.welcome().tmux_socket;
        ensure!(
            canonical(served) == canonical(tmux_socket),
            "The Muxscope worker serves tmux {}, not this chooser's {}",
            served.display(),
            tmux_socket.display()
        );
        Ok(Self(client))
    }

    /// Call a core method. A lost connection after the request was written is
    /// uncertain and is never retried here.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.0.call(method, params)
    }

    /// Call a typed core method ([`muxscope_protocol::rpc`]), never retried here.
    pub(crate) fn request<R: muxscope_protocol::rpc::Request>(
        &self,
        request: &R,
    ) -> Result<R::Reply> {
        self.0.request(request)
    }

    pub(crate) fn closed(&self) -> bool {
        self.0.closed()
    }

    /// Wait up to `timeout` for a change event; an error means the connection ended.
    pub(crate) fn next_event(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Option<muxscope_protocol::Event>> {
        self.0.next_event(timeout)
    }
}

/// A separate connection subscribed to change events, for one listener that
/// rereads what changed. It reconnects by calling this again.
pub(crate) fn watch(tmux_socket: &Path, topics: &[muxscope_protocol::Topic]) -> Result<Server> {
    let server = Server::connect(tmux_socket)?;
    server.0.subscribe(topics)?;
    Ok(server)
}

/// A connection of its own for one call that can take a while, such as
/// starting a manager, which waits for it to take its brief: the worker
/// serves a connection's calls in turn, so the shared one never waits.
pub(crate) fn dedicated(tmux_socket: &Path) -> Result<Server> {
    Server::connect(tmux_socket)
}

/// The chooser's one connection, reopened after the worker restarts. Handles
/// such as agent IDs belong to a connection, so each action lists and acts on
/// the same one.
pub(crate) fn shared(tmux_socket: &Path) -> Result<Arc<Server>> {
    static SHARED: Mutex<Option<Arc<Server>>> = Mutex::new(None);
    let mut shared = SHARED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(server) = shared.as_ref().filter(|server| !server.0.closed()) {
        return Ok(server.clone());
    }
    let server = Arc::new(Server::connect(tmux_socket)?);
    *shared = Some(server.clone());
    Ok(server)
}
