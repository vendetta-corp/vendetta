//! Calls a plugin answers on someone's behalf: plugin UI actions
//! (`ui_call`) and plugin commands (`plugin_call`). The worker announces
//! each by number, the owning plugin reads it once (`take`) and answers it
//! (`reply`); one call per busy key at a time, never resent, and every call
//! fails when its plugin's connection ends.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

/// A call waiting for its plugin.
struct Call {
    owner: u64,
    busy: String,
    payload: Value,
    taken: bool,
    reply: SyncSender<Result<Value, String>>,
}

/// The calls of one kind, with the words its errors start with.
pub(super) struct Calls {
    calls: HashMap<u64, Call>,
    next: u64,
    /// What errors start with: `ui` reads `ui_busy`, `ui_timeout`, ….
    prefix: &'static str,
}

impl Calls {
    pub(super) fn new(prefix: &'static str) -> Self {
        Self {
            calls: HashMap::new(),
            next: 0,
            prefix,
        }
    }

    /// Starts a call to connection `owner`: its number, for the event, and
    /// where its answer comes. Refused while a call with the same `busy` key
    /// is under way. `payload` is what `take` gives, with `call` added.
    pub(super) fn begin(
        &mut self,
        owner: u64,
        busy: String,
        payload: Value,
        doing: &str,
    ) -> Result<(u64, Receiver<Result<Value, String>>)> {
        ensure!(
            !self.calls.values().any(|call| call.busy == busy),
            "{}_busy: {doing}",
            self.prefix
        );
        self.next += 1;
        let id = self.next;
        let (reply, answer) = mpsc::sync_channel(1);
        self.calls.insert(
            id,
            Call {
                owner,
                busy,
                payload,
                taken: false,
                reply,
            },
        );
        Ok((id, answer))
    }

    /// A call no answer came for in time: dropped, never resent.
    pub(super) fn abandon(&mut self, call: u64) {
        self.calls.remove(&call);
    }

    /// The owning connection reads a call announced to it, once.
    pub(super) fn take(&mut self, connection: u64, call: u64) -> Result<Value> {
        let prefix = self.prefix;
        let entry = self
            .calls
            .get_mut(&call)
            .filter(|entry| entry.owner == connection)
            .with_context(|| format!("{prefix}_call_unknown: no such call for this plugin"))?;
        ensure!(!entry.taken, "{prefix}_call_taken: already read");
        entry.taken = true;
        let mut payload = entry.payload.clone();
        payload["call"] = call.into();
        Ok(payload)
    }

    /// The owning connection answers a call it read.
    pub(super) fn reply(
        &mut self,
        connection: u64,
        call: u64,
        result: Result<Value, String>,
    ) -> Result<()> {
        let owned = self
            .calls
            .get(&call)
            .is_some_and(|entry| entry.owner == connection && entry.taken);
        ensure!(
            owned,
            "{}_call_unknown: no such call for this plugin",
            self.prefix
        );
        let entry = self.calls.remove(&call).expect("checked");
        let _ = entry.reply.try_send(result);
        Ok(())
    }

    /// A connection ended: its calls fail with `gone`.
    pub(super) fn forget(&mut self, connection: u64, gone: &str) {
        self.calls.retain(|_, call| {
            if call.owner == connection {
                let _ = call.reply.try_send(Err(gone.to_owned()));
                false
            } else {
                true
            }
        });
    }
}

/// Waits for a call's answer within `time`; past it `abandon` drops the
/// call and the caller hears `timeout`.
pub(super) fn wait(
    answer: &Receiver<Result<Value, String>>,
    time: Duration,
    abandon: impl FnOnce(),
    timeout: &str,
) -> Result<Value> {
    match answer.recv_timeout(time) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(anyhow!(error)),
        Err(_) => {
            abandon();
            bail!("{timeout}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_is_taken_once_by_its_owner_and_fails_with_it() {
        let mut calls = Calls::new("ui");
        let (id, answer) = calls
            .begin(7, "a".into(), json!({"node": "n"}), "doing n")
            .unwrap();
        let busy = calls
            .begin(7, "a".into(), json!({}), "doing n")
            .unwrap_err();
        assert!(busy.to_string().starts_with("ui_busy"), "{busy}");
        assert!(calls.take(8, id).is_err());
        assert_eq!(calls.take(7, id).unwrap(), json!({"node": "n", "call": id}));
        assert!(
            calls
                .take(7, id)
                .unwrap_err()
                .to_string()
                .starts_with("ui_call_taken")
        );
        calls.reply(7, id, Ok(json!({"notice": "ok"}))).unwrap();
        assert_eq!(answer.recv().unwrap(), Ok(json!({"notice": "ok"})));
        let (_, answer) = calls.begin(7, "b".into(), json!({}), "b").unwrap();
        calls.forget(7, "ui_gone: its plugin stopped");
        assert_eq!(
            answer.recv().unwrap(),
            Err("ui_gone: its plugin stopped".into())
        );
    }
}
