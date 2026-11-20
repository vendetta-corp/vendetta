//! What a supervised presentation plugin needs: its config, the end-of-life
//! signals from the worker, and a feed of agent changes from the control socket.
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use vendetta_protocol::{AgentInfo, Client, Event, SOCKET_ENV, Topic, config_path};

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
    /// The worker's harnesses, and whether they changed since the last read.
    harnesses: vendetta_protocol::Harnesses,
    harnesses_due: bool,
    /// Whether a hint of the extra topics arrived since [`Feed::take_extra`].
    extra: bool,
}

impl Feed {
    /// Connect, subscribe, and start dirty so the first read is complete.
    pub fn connect(name: &str) -> Result<Self> {
        Self::connect_with(name, &[])
    }

    /// [`Feed::connect`], also hearing `extra` topics, which
    /// [`Feed::take_extra`] reports.
    pub fn connect_with(name: &str, extra: &[Topic]) -> Result<Self> {
        let client = Client::connect(&control_socket()?, name)?;
        let mut topics = vec![Topic::Agents, Topic::Harnesses, Topic::Resync];
        topics.extend_from_slice(extra);
        client.subscribe(&topics)?;
        client.call("report_health", serde_json::json!({"state":"running"}))?;
        Ok(Self {
            client,
            dirty: true,
            harnesses: Default::default(),
            harnesses_due: true,
            extra: true,
        })
    }

    /// Wait up to `timeout` for a change hint; this is the plugin's tick.
    pub fn wait(&mut self, timeout: Duration) -> Result<()> {
        if let Some(event) = self.client.next_event(timeout)? {
            self.note(&event);
            for event in self.client.drain_events()? {
                self.note(&event);
            }
        }
        Ok(())
    }

    fn note(&mut self, event: &Event) {
        match event {
            Event::Agents => self.dirty = true,
            Event::Harnesses => self.harnesses_due = true,
            Event::Resync => (self.dirty, self.harnesses_due, self.extra) = (true, true, true),
            _ => self.extra = true,
        }
    }

    /// Whether an extra topic's hint, or a resync, arrived since the last call.
    pub fn take_extra(&mut self) -> bool {
        std::mem::take(&mut self.extra)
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

    /// The worker's harnesses, read again after it says they changed; the
    /// last ones while a read fails, so the next tick retries.
    pub fn harnesses(&mut self) -> &vendetta_protocol::Harnesses {
        if self.harnesses_due
            && let Ok(harnesses) = self.client.harnesses()
        {
            self.harnesses = harnesses;
            self.harnesses_due = false;
        }
        &self.harnesses
    }

    /// The live agents, rebuilt from the core. An error leaves the feed dirty
    /// so the next tick retries.
    pub fn agents(&mut self) -> Result<Vec<AgentInfo>> {
        let listing = self
            .client
            .request(&vendetta_protocol::rpc::agents::ListAgents {})?;
        self.dirty = false;
        Ok(listing.agents)
    }
}
