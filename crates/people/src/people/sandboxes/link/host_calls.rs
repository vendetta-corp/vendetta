//! Host-served sandbox plugin commands, tools delivery reports, activity feed,
//! and sandbox agent notes.

use super::{Link, Links};
use crate::people::sandboxes::{Sandbox, secrets};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use vendetta_protocol::{
    Event,
    rpc::{plugins::COMMAND_TIME, ui::Note},
};

pub(super) type ActivityRead = vendetta_protocol::rpc::activity::Activity;

/// The most sandbox activity entries waiting for the host's notifications.
pub(super) const MAX_ACTIVITY: usize = 256;

vendetta_instance::instance_local! {
    /// Sandboxes' activity entries, keys wrapped, waiting to be routed.
    pub(super) static ACTIVITY: Mutex<Vec<vendetta_protocol::rpc::activity::ActivityEntry>> =
        Mutex::new(Vec::new());
}

/// The sandboxes' activity entries read since the last call, oldest first:
/// what their agents did, for the host to route as it routes its own.
pub fn take_activity() -> Vec<vendetta_protocol::rpc::activity::ActivityEntry> {
    std::mem::take(&mut *ACTIVITY.lock().unwrap())
}

/// The number after which a read's notes are news, given the newest taken
/// before (`seen`, then the newest now): none at the first read, and none
/// when the numbers went back (a restarted sandbox, or one that said a number
/// it never reached), so nothing is shown twice.
pub(super) fn notes_after(seen: &mut Option<u64>, newest: u64) -> Option<u64> {
    let after = seen.filter(|seen| *seen <= newest);
    *seen = Some(newest);
    after
}

/// The notes a sandbox's worker wrote that the host shows, as `(host key,
/// text)`: only for a chat of an agent the sandbox itself lists, under that
/// sandbox's key (`sandbox_key`, which refuses a key already wrapped), and
/// only as the host's own notes are, one short line. A key naming any other
/// agent, the host's included, is dropped.
pub(super) fn accepted_notes(
    sandbox: &str,
    known: &BTreeSet<String>,
    notes: &[Note],
) -> Vec<(String, String)> {
    notes
        .iter()
        .filter(|note| known.contains(&note.conversation_key))
        .filter(|note| vendetta_agents::agents::annotations::one_line(&note.text))
        .filter_map(|note| {
            Some((
                vendetta_protocol::sandbox_key(sandbox, &note.conversation_key)?,
                note.text.clone(),
            ))
        })
        .collect()
}

/// A branch name a sandbox may claim: plain, as git allows.
fn plain_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '.', '/'])
        && !branch.contains("..")
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
}

/// What the host's plugin is told of a sandbox agent's call: its key wrapped
/// with this sandbox's name, and paths only inside this sandbox's clone. The
/// sandbox's claims of its work tree and branch are checked, never trusted
/// further: the plugin reads the clone only by fetching from it.
pub(crate) fn host_caller(sandbox: &Sandbox, caller: &Value) -> Result<Value> {
    let key = caller["conversation_key"]
        .as_str()
        .context("Inside a sandbox, only its agents run plugin commands")?;
    let wrapped =
        vendetta_protocol::sandbox_key(&sandbox.name, key).context("Not an agent's key")?;
    let inside = |field: &str| -> Result<Option<String>> {
        let Some(path) = caller[field].as_str() else {
            return Ok(None);
        };
        let path_ref = std::path::Path::new(path);
        ensure!(
            path_ref.is_absolute()
                && path_ref.starts_with(&sandbox.clone)
                && !path_ref
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "sandbox_unsupported: run it inside the project's clone"
        );
        Ok(Some(path.to_owned()))
    };
    let cwd = inside("cwd")?.context("sandbox_unsupported: run it inside the project's clone")?;
    let top = inside("top")?;
    let branch = caller["branch"].as_str().filter(|b| plain_branch(b));
    Ok(
        json!({"conversation_key": wrapped, "cwd": cwd, "owner": false,
        "sandbox": sandbox.name, "top": top, "branch": branch}),
    )
}

/// Serves every call the sandbox holds that no host took, and ends the ones served
/// here that it holds no more: their callers went while no link said so, or with the
/// sandbox's last worker.
pub(super) fn take_held(link: &Arc<Link>, links: &Arc<Links>) {
    let (link, links) = (link.clone(), links.clone());
    let _ = vendetta_instance::Builder::new()
        .name("host-calls".into())
        .spawn(move || {
            // Read before the sandbox is asked: one it announces meanwhile is not judged.
            let served = link.serving.calls();
            let Ok(held) = link.call("host_calls", json!({}), Duration::from_secs(10)) else {
                return;
            };
            let numbers = |field: &str| -> Option<Vec<u64>> {
                let calls = held[field].as_array()?;
                Some(calls.iter().filter_map(Value::as_u64).collect())
            };
            let untaken = numbers("calls").unwrap_or_default();
            // An older image does not say which are taken: none is known to be gone.
            if let Some(taken) = numbers("taken") {
                for call in served {
                    if !taken.contains(&call) && !untaken.contains(&call) {
                        link.serving.lost(call);
                    }
                }
            }
            for call in untaken {
                let (link, links) = (link.clone(), links.clone());
                let _ = vendetta_instance::Builder::new()
                    .name("host-call".into())
                    .spawn(move || serve_host_call(&link, &links, call));
            }
        });
}

/// The calls of a sandbox's this host answers now, each with what ends it.
#[derive(Default)]
pub(super) struct Serving(Mutex<Vec<Entry>>);

struct Entry {
    call: u64,
    ended: Arc<AtomicBool>,
    /// A save: done here though its sandbox's worker went, as its caller cannot
    /// send the values again.
    finishes: bool,
}

/// One of [`Serving`], until it is answered.
pub(super) struct Served<'a> {
    serving: &'a Serving,
    pub(super) ended: Arc<AtomicBool>,
}

impl Serving {
    pub(super) fn begin(&self, call: u64) -> Served<'_> {
        let ended = Arc::new(AtomicBool::new(false));
        self.0.lock().unwrap().push(Entry {
            call,
            ended: ended.clone(),
            finishes: false,
        });
        Served {
            serving: self,
            ended,
        }
    }

    /// The sandbox's caller of `call` went.
    pub(super) fn end(&self, call: u64) {
        self.end_if(call, |_| true);
    }

    /// The sandbox holds `call` no more, and did not say its caller went.
    pub(super) fn lost(&self, call: u64) {
        self.end_if(call, |entry| !entry.finishes);
    }

    fn end_if(&self, call: u64, ends: impl Fn(&Entry) -> bool) {
        for entry in &*self.0.lock().unwrap() {
            if entry.call == call && ends(entry) {
                entry.ended.store(true, Ordering::Release);
            }
        }
    }

    fn calls(&self) -> Vec<u64> {
        let serving = self.0.lock().unwrap();
        serving.iter().map(|entry| entry.call).collect()
    }
}

impl Served<'_> {
    /// It is a save: see [`Entry::finishes`].
    pub(super) fn finishes(&self) {
        for entry in &mut *self.serving.0.lock().unwrap() {
            if Arc::ptr_eq(&entry.ended, &self.ended) {
                entry.finishes = true;
            }
        }
    }
}

impl Drop for Served<'_> {
    fn drop(&mut self) {
        let mut serving = self.serving.0.lock().unwrap();
        serving.retain(|entry| !Arc::ptr_eq(&entry.ended, &self.ended));
    }
}

/// Takes one of a sandbox's plugin commands, asks the host's plugin, and answers.
pub(super) fn serve_host_call(link: &Link, links: &Links, call: u64) {
    // Before it is taken: its end may be told at once after.
    let served = link.serving.begin(call);
    let Ok(payload) = link.call("host_take", json!({"call": call}), Duration::from_secs(10)) else {
        return;
    };
    if secrets::is_save(&payload) {
        served.finishes();
    }
    let result = (|| -> Result<Value> {
        if secrets::is_secret(&payload) {
            return secrets::serve(&link.sandbox.name, &payload, &served.ended);
        }
        if let Some(answer) = crate::people::above::above().serve_workflows(link, &payload) {
            return answer;
        }
        let caller = host_caller(&link.sandbox, &payload["caller"])?;
        let params = json!({"plugin": payload["plugin"], "action": payload["action"], "args": payload["args"]});
        let (inner, plugin, answer) = vendetta_plugins::ui::begin_command(&params, caller)?;
        (links.publish)(&Event::UiCall {
            call: inner,
            plugin,
        });
        vendetta_plugins::ui::wait(inner, &answer, COMMAND_TIME)
    })();
    if served.ended.load(Ordering::Acquire) {
        return;
    }
    let reply = match result {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    if let Err(error) = link.call("host_reply", reply, Duration::from_secs(10)) {
        eprintln!(
            "Sandbox {}: answering a plugin command: {error:#}",
            link.sandbox.name
        );
    }
}
