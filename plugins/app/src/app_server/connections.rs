//! The server's control connections. The worker answers a connection's calls in turn, and one
//! may wait on another worker that hangs: each request takes a connection nobody else uses, so
//! none waits behind another's.

use super::*;
use std::{collections::HashMap, sync::Weak};
use vendetta_protocol_rt::{Client, deadline};

/// Connections kept open for the next requests once nobody uses them.
const SPARE: usize = 2;
/// Entries whose resume keeps its connection, the last ones.
const RESUMED: usize = 8;

/// Handles kept of the history at most, over every connection it was listed on.
const HANDLES: usize = 20_000;

/// A history entry: its conversation and the process that ended.
type Entry = (String, String);

/// What a handle the history gave the apps names, and the connection that gave it.
struct Handle {
    entry: Entry,
    from: Weak<Client>,
}

pub(super) struct Connections {
    control: PathBuf,
    /// Those in use, whose holders have them too, and the spare ones.
    open: Mutex<Vec<Arc<Client>>>,
    history: Mutex<Option<Arc<Client>>>,
    entries: Mutex<HashMap<String, Handle>>,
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
        let client = self.history()?;
        let listed = client.call_timeout("list_history", args, CALL_TIMEOUT)?;
        let text = |entry: &Value, field: &str| entry[field].as_str().map(str::to_owned);
        let named = listed["entries"].as_array().into_iter().flatten();
        let named = named.filter_map(|listed| {
            let entry = (
                text(listed, "conversation_key")?,
                text(listed, "process_key")?,
            );
            let from = Arc::downgrade(&client);
            Some((text(listed, "id")?, Handle { entry, from }))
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
        let handle = args["id"].as_str().and_then(|id| {
            let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let handle = entries.get(id)?;
            Some((handle.entry.clone(), handle.from.upgrade()))
        });
        // One never listed: the worker says so.
        let Some((entry, from)) = handle else {
            return self
                .history()?
                .call_timeout("resume_agent", args, run_time());
        };
        let client = self.for_resume(&entry, from.as_ref())?;
        if !from.is_some_and(|from| Arc::ptr_eq(&from, &client)) {
            args["id"] = handle_there(&client, &entry)?;
        }
        client.call_timeout("resume_agent", args, run_time())
    }

    /// The connection `entry` is resumed on, and was before: the one its handle is `from`, unless
    /// something runs there, which the next listing does without; else a new one.
    fn for_resume(&self, entry: &Entry, from: Option<&Arc<Client>>) -> Result<Arc<Client>> {
        let mut resumed = self.resumed.lock().unwrap_or_else(|p| p.into_inner());
        resumed.retain(|(_, client)| !client.closed());
        if let Some((_, client)) = resumed.iter().find(|(own, _)| own == entry) {
            return Ok(client.clone());
        }
        let known = from.filter(|from| {
            let mut history = self.history.lock().unwrap_or_else(|p| p.into_inner());
            let its = |client: &Arc<Client>| Arc::ptr_eq(from, client);
            let kept = resumed.iter().filter(|(_, client)| its(client)).count();
            let lists = history.as_ref().is_some_and(its);
            // The caller has it once more.
            let idle = Arc::strong_count(from) == kept + usize::from(lists) + 1;
            let free = idle && !from.closed() && !from.behind();
            if free && lists {
                *history = None;
            }
            free
        });
        let client = match known {
            Some(client) => client.clone(),
            None => self.connect()?,
        };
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

    /// One of its own.
    pub(super) fn connect(&self) -> Result<Arc<Client>> {
        let connected = deadline::by(Instant::now() + CALL_TIMEOUT, || {
            Client::connect(&self.control, "messaging")
        });
        Ok(Arc::new(connected?))
    }
}

/// `client`'s own handle for `entry`.
fn handle_there(client: &Client, entry: &Entry) -> Result<Value> {
    let listed = client.call_timeout(
        "list_history",
        json!({"conversation_key": entry.0}),
        CALL_TIMEOUT,
    );
    // Nothing was resumed yet: never an uncertain outcome.
    let listed = listed.map_err(|error| anyhow::anyhow!("Nothing was resumed: {error:#}"))?;
    let entries = listed["entries"].as_array().into_iter().flatten();
    let here = entries.into_iter().find(|one| {
        one["conversation_key"] == entry.0.as_str() && one["process_key"] == entry.1.as_str()
    });
    Ok(here.context("History entry no longer exists")?["id"].clone())
}
