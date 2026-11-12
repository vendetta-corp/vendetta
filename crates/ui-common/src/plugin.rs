//! What a supervised presentation plugin needs: its config, the end-of-life
//! signals from the worker, and a feed of agent changes from the control socket.
use anyhow::{Context, Result};
use muxscope_protocol::{AgentInfo, Client, Event, SOCKET_ENV, Topic, config_path};
use serde::de::DeserializeOwned;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: i32) {
    TERMINATE.store(true, Ordering::Release);
}

/// Whether the worker asked this plugin to end: SIGTERM, or its stdin closed.
pub fn terminating() -> bool {
    TERMINATE.load(Ordering::Acquire)
}

/// Watch for the worker's SIGTERM and for its stdin pipe reaching end of file.
pub fn watch_termination() -> Result<()> {
    // SAFETY: the handler only stores to an atomic flag.
    unsafe {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        signal(15, on_terminate);
    }
    thread::Builder::new()
        .name("supervisor-pipe".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            TERMINATE.store(true, Ordering::Release);
        })?;
    Ok(())
}

/// Parse the shared config file. A missing default file reads as empty.
pub fn load_config<T: DeserializeOwned>(explicit: Option<&Path>) -> Result<T> {
    let (path, explicit) = config_path(explicit.map(Path::to_path_buf));
    if !explicit && !path.exists() {
        return Ok(toml::from_str("")?);
    }
    let raw = std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("Parse {}", path.display()))
}

/// The control socket the worker passed to this plugin.
pub fn control_socket() -> Result<PathBuf> {
    std::env::var_os(SOCKET_ENV)
        .map(PathBuf::from)
        .with_context(|| format!("{SOCKET_ENV} is not set; this plugin is started by the worker"))
}

/// Core change hints, and the agent list they ask a plugin to reread.
pub struct Feed {
    client: Client,
    dirty: bool,
}

impl Feed {
    /// Connect, subscribe, and start dirty so the first read is complete.
    pub fn connect(name: &str) -> Result<Self> {
        let client = Client::connect(&control_socket()?, name)?;
        client.subscribe(&[Topic::Agents, Topic::Resync])?;
        client.call("report_health", serde_json::json!({"state":"running"}))?;
        Ok(Self {
            client,
            dirty: true,
        })
    }

    /// Wait up to `timeout` for a change hint; this is the plugin's tick.
    pub fn wait(&mut self, timeout: Duration) -> Result<()> {
        if let Some(event) = self.client.next_event(timeout)? {
            self.dirty |= matches!(event, Event::Agents | Event::Resync);
            for event in self.client.drain_events()? {
                self.dirty |= matches!(event, Event::Agents | Event::Resync);
            }
        }
        Ok(())
    }

    /// Whether agents changed since the last [`Feed::agents`].
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Read the agents again on the next [`Feed::agents`], as for a new view.
    pub fn refresh(&mut self) {
        self.dirty = true;
    }

    /// The control connection, for calls beyond the agents.
    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn closed(&self) -> bool {
        self.client.closed()
    }

    /// The live agents, rebuilt from the core. An error leaves the feed dirty
    /// so the next tick retries.
    pub fn agents(&mut self) -> Result<Vec<AgentInfo>> {
        let listing = self.client.call("list_agents", serde_json::json!({}))?;
        self.dirty = false;
        Ok(listing["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|agent| serde_json::from_value(agent.clone()).ok())
            .collect())
    }
}
