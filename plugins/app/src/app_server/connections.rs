//! The server's control connections. The worker answers a connection's calls in turn, and one
//! may wait on another worker that hangs: each request takes a connection nobody else uses, so
//! none waits behind another's.

use super::*;
use std::collections::HashMap;
use vendetta_protocol_rt::{Client, deadline};

/// Connections kept open for the next requests once nobody uses them.
const SPARE: usize = 2;
/// Entries whose resume keeps its connection, the last ones.
const RESUMED: usize = 8;

/// Handles kept of the history at most, over every connection it was listed on.
const HANDLES: usize = 20_000;

/// A history entry: its conversation and the process that ended.
type Entry = (String, String);

pub(super) struct Connections {
    control: PathBuf,
    /// Those in use, whose holders have them too, and the spare ones.
    open: Mutex<Vec<Arc<Client>>>,
    history: Mutex<Option<Arc<Client>>>,
    /// What each handle the history gave the apps names.
    entries: Mutex<HashMap<String, Entry>>,
    /// Each entry's own connection for its resume, where the worker refuses a second one.
    resumed: Mutex<VecDeque<(Entry, Arc<Client>)>>,
}

/// A connection for one request, its own for as long as it holds it. Agent
/// handles belong to the connection that listed them.
pub(super) fn client(shared: &Shared) -> Result<Arc<Client>> {
    shared.connections.one()
}

impl Connections {
    pub(super) fn new(control: PathBuf) -> Self {
        Self {
            control,
            open: Mutex::default(),
            history: Mutex::default(),
            entries: Mutex::default(),
            resumed: Mutex::default(),
        }
    }

    pub(super) fn one(&self) -> Result<Arc<Client>> {
        let unused = |client: &Arc<Client>| Arc::strong_count(client) == 1;
        {
            let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
            let mut spare = 0;
            open.retain(|client| {
                let keep =
                    !unused(client) || !(client.closed() || client.behind() || spare == SPARE);
                spare += usize::from(keep && unused(client));
                keep
            });
            if let Some(client) = open.iter().find(|client| unused(client)) {
                return Ok(client.clone());
            }
        }
        let client = self.connect()?;
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        open.push(client.clone());
        Ok(client)
    }

    /// The history, whose handles stay the same from one listing to the next.
    pub(super) fn list_history(&self, args: Value) -> Result<Value> {
        let listed = self
            .history()?
            .call_timeout("list_history", args, CALL_TIMEOUT)?;
        let text = |entry: &Value, field: &str| entry[field].as_str().map(str::to_owned);
        let named = listed["entries"].as_array().into_iter().flatten();
        let named = named.filter_map(|entry| {
            let names = (
                text(entry, "conversation_key")?,
                text(entry, "process_key")?,
            );
            Some((text(entry, "id")?, names))
        });
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries.len() > HANDLES {
            entries.clear();
        }
        entries.extend(named);
        Ok(listed)
    }

    /// Resumes the entry `args` names by its handle, on a connection of its own: a sandbox that
    /// starts for it takes a minute, and the history is listed meanwhile.
    pub(super) fn resume(&self, mut args: Value) -> Result<Value> {
        let entry = args["id"].as_str().and_then(|id| {
            let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            entries.get(id).cloned()
        });
        // One never listed: the worker says so.
        let Some(entry) = entry else {
            return self
                .history()?
                .call_timeout("resume_agent", args, RUN_TIMEOUT);
        };
        let client = self.for_resume(&entry)?;
        let listed = client.call_timeout(
            "list_history",
            json!({"conversation_key": entry.0}),
            CALL_TIMEOUT,
        );
        // Nothing was resumed yet: never an uncertain outcome.
        let listed = listed.map_err(|error| anyhow::anyhow!("Nothing was resumed: {error:#}"))?;
        let here = listed["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|one| {
                one["conversation_key"] == entry.0.as_str()
                    && one["process_key"] == entry.1.as_str()
            });
        args["id"] = here.context("History entry no longer exists")?["id"].clone();
        client.call_timeout("resume_agent", args, RUN_TIMEOUT)
    }

    fn for_resume(&self, entry: &Entry) -> Result<Arc<Client>> {
        let mut resumed = self.resumed.lock().unwrap_or_else(|p| p.into_inner());
        resumed.retain(|(_, client)| !client.closed());
        if let Some((_, client)) = resumed.iter().find(|(own, _)| own == entry) {
            return Ok(client.clone());
        }
        let client = self.connect()?;
        while resumed.len() >= RESUMED {
            resumed.pop_front();
        }
        resumed.push_back((entry.clone(), client.clone()));
        Ok(client)
    }

    /// The connection the history is listed on.
    pub(super) fn history(&self) -> Result<Arc<Client>> {
        let mut history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(client) = &*history
            && !client.closed()
            && !client.behind()
        {
            return Ok(client.clone());
        }
        let client = self.connect()?;
        *history = Some(client.clone());
        Ok(client)
    }

    fn connect(&self) -> Result<Arc<Client>> {
        let connected = deadline::by(Instant::now() + CALL_TIMEOUT, || {
            Client::connect(&self.control, "messaging")
        });
        Ok(Arc::new(connected?))
    }
}
