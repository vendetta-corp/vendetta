//! The server's control connections. The worker answers a connection's calls in turn, and one
//! may wait on another worker that hangs: each request takes a connection nobody else uses, so
//! none waits behind another's.

use super::*;
use vendetta_protocol_rt::{Client, deadline};

/// Connections kept open for the next requests once nobody uses them.
const SPARE: usize = 2;

pub(super) struct Connections {
    control: PathBuf,
    /// Those in use, whose holders have them too, and the spare ones.
    open: Mutex<Vec<Arc<Client>>>,
    history: Mutex<Option<Arc<Client>>>,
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

    /// The connection the history is listed on: a resume names an entry by its
    /// handle, which belongs to it.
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
