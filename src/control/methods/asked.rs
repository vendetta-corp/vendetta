//! The one command a connection runs under a `request_id`
//! ([`crate::control::requests`]): begun, passed on to the worker that runs
//! it, and ended.

use super::{Control, shown};
use crate::control::requests::{self, Begin, Ticket};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use vendetta_people::people::{peers, remote::PassedOn, sandboxes};
use vendetta_protocol::{Uncertain, peer_identity, sandbox_identity, worker_identity};

pub(super) struct Asked {
    ticket: Ticket,
    /// Asked again, the handle its caller named the agent by, for the answer:
    /// it ran on this connection's own for where the first ask went.
    named: Option<Value>,
}

impl Control {
    /// See [`vendetta_people::people::handle::Handle::begin_asked`].
    pub(crate) fn begin_asked(
        &mut self,
        person: Option<&str>,
        method: &str,
        params: &mut Value,
    ) -> Result<Option<Result<Value>>> {
        self.asked = None;
        let ticket = match requests::begin(person, method, params)? {
            None => return Ok(None),
            Some(Begin::Answer(answer)) => return Ok(Some(answer)),
            Some(Begin::Run(ticket)) => ticket,
        };
        if let Some(id) = params["id"].as_str().filter(|_| person.is_none()) {
            self.adopt(id);
        }
        // Where the first ask went decides, never a handle: a new connection
        // knows none of the first's.
        let named = ticket
            .before()
            .filter(|_| params.get("id").is_some())
            .cloned()
            .and_then(|before| self.handle_of(&before))
            .map(|handle| std::mem::replace(&mut params["id"], json!(handle)));
        self.asked = Some(Asked { ticket, named });
        Ok(None)
    }

    /// Takes `id`, a handle another open connection was given, as this one's
    /// too: a command asked again names its agent by the first's. What it
    /// names is checked as any handle's is. A link's control, kept from what
    /// other connections reach, takes none.
    fn adopt(&mut self, id: &str) {
        if self.without_peers || self.sandboxes_only || self.agents.contains_key(id) {
            return;
        }
        match shown::named(id) {
            Some(shown::Named::Agent(identity)) => {
                self.agents.insert(id.to_owned(), identity);
            }
            Some(shown::Named::Sandbox(target)) => self.sandbox_handles.adopt(id, target),
            Some(shown::Named::Peer(target)) => self.peer_handles.adopt(id, target),
            Some(shown::Named::Worker(target)) => self.fleet_handles.adopt(id, target),
            None => {}
        }
    }

    /// See [`vendetta_people::people::handle::Handle::end_asked`].
    pub(crate) fn end_asked(&mut self, result: Result<Value>) -> Result<Value> {
        let Some(Asked { ticket, named }) = self.asked.take() else {
            return result;
        };
        let result = result.map(|mut value| {
            if let Some(named) = named {
                vendetta_people::people::remote::restore_id(&mut value, named);
            }
            value
        });
        ticket.finish(result)
    }

    /// See [`vendetta_people::people::handle::Handle::pass_on`].
    pub(crate) fn pass_on(&mut self, method: &str, to: PassedOn, args: &mut Value) -> Result<()> {
        let Some(asked) = self.asked.as_mut().filter(|a| a.ticket.method() == method) else {
            return Ok(());
        };
        let id = asked.ticket.id_for(&to);
        asked.ticket.pass_on(to)?;
        args["request_id"] = json!(id);
        Ok(())
    }

    /// Takes back [`Self::pass_on`]: where the command goes keeps no IDs.
    pub(crate) fn keep_here(&mut self, method: &str) {
        if let Some(asked) = self.asked.as_mut().filter(|a| a.ticket.method() == method) {
            asked.ticket.keep_here();
        }
    }

    /// See [`vendetta_people::people::handle::Handle::passed_on`].
    pub(crate) fn passed_on(&self, method: &str) -> Option<PassedOn> {
        self.asked
            .as_ref()
            .filter(|asked| asked.ticket.method() == method)
            .and_then(|asked| asked.ticket.before().cloned())
    }

    /// Refuses to run here what its first ask passed on to another worker,
    /// where it may have run: a launch whose place changed since, or whose
    /// worker is out of reach.
    pub(crate) fn runs_here(&self, method: &str) -> Result<()> {
        if let Some(before) = self.passed_on(method) {
            bail!("{} cannot be asked now, where it first went", before.to);
        }
        Ok(())
    }

    /// This connection's handle for the agent or entry a command was passed on to.
    fn handle_of(&mut self, to: &PassedOn) -> Option<String> {
        let (key, history) = (&to.to, to.history);
        if worker_identity(key).is_some() {
            return Some(self.fleet_handle(crate::worker::fleet::Target {
                key: key.clone(),
                history,
            }));
        }
        if let Some((sandbox, inner)) = sandbox_identity(key) {
            return Some(self.sandbox_handle(sandboxes::route::Target {
                sandbox: sandbox.to_owned(),
                key: inner.to_owned(),
                history,
            }));
        }
        let (person, inner) = peer_identity(key)?;
        Some(self.peer_handle(peers::route::Target {
            person: person.to_owned(),
            key: inner.to_owned(),
            history,
        }))
    }
}

/// `result` of a command asked again after its outcome was unknown, unless the
/// worker it went to answered it: whatever refused this ask says nothing of
/// the first.
pub(crate) fn still_unknown(method: &str, result: Result<Value>) -> anyhow::Error {
    let why = match result {
        Ok(value) => value["reason"].as_str().unwrap_or("refused").to_owned(),
        Err(error) if vendetta_protocol::uncertain(&error) => return error,
        Err(error) => format!("{error:#}"),
    };
    Uncertain(format!(
        "{method} was asked before, and its outcome is still unknown: {why}"
    ))
    .into()
}
