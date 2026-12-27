//! Host-served sandbox plugin commands, tools delivery reports, activity feed,
//! and sandbox agent notes.

use super::{Lease, Link, Links, conn::Conn};
use crate::people::sandboxes::{Sandbox, secrets};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event,
    rpc::{plugins::COMMAND_TIME, ui::Note},
};
use vendetta_secrets::Handing;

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
    let taken = link.lease().and_then(|mut lease| {
        let payload = lease.call("host_take", json!({"call": call}), REPLY_TIME)?;
        Ok((lease.conn().clone(), payload))
    });
    let Ok((took, payload)) = taken else {
        return;
    };
    let until = Instant::now() + secrets::patience(&payload);
    if secrets::is_save(&payload) {
        served.finishes();
    }
    let handing = (|| -> Result<Handing<'static>> {
        if secrets::is_secret(&payload) {
            return secrets::serve(&link.sandbox.name, &payload, &served.ended);
        }
        if let Some(answer) =
            crate::people::sandboxes::project_file::serve_pause(&link.sandbox.name, &payload)
        {
            return answer.map(|answer| Handing::plain(Ok(answer)));
        }
        if let Some(answer) = crate::people::above::above().serve_workflows(link, &payload) {
            return answer.map(|answer| Handing::plain(Ok(answer)));
        }
        let caller = host_caller(&link.sandbox, &payload["caller"])?;
        let params = json!({"plugin": payload["plugin"], "action": payload["action"], "args": payload["args"]});
        let (inner, plugin, answer) = vendetta_plugins::ui::begin_command(&params, caller)?;
        (links.publish)(&Event::UiCall {
            call: inner,
            plugin,
        });
        vendetta_plugins::ui::wait(inner, &answer, COMMAND_TIME)
            .map(|answer| Handing::plain(Ok(answer)))
    })()
    .unwrap_or_else(|error| Handing::plain(Err(error)));
    let over = HandOver {
        link,
        call,
        took: &took,
        ended: &served.ended,
        until,
    };
    over.run(handing);
}

/// How long the sandbox has to take one request about a call.
const REPLY_TIME: Duration = Duration::from_secs(10);
/// Between tries of an answer whose link is down.
const RETRY: Duration = Duration::from_millis(500);

/// The answer to a call this host took, on its way back to the sandbox.
pub(super) struct HandOver<'a> {
    pub(super) link: &'a Link,
    pub(super) call: u64,
    /// The connection the call was taken over.
    pub(super) took: &'a Arc<Conn>,
    pub(super) ended: &'a AtomicBool,
    /// When the sandbox gives the call up.
    pub(super) until: Instant,
}

/// What became of an answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Sent {
    /// The call has it.
    Taken,
    /// It may have it.
    Unsure,
    /// It has not, and will not.
    Missed,
}

/// What the sandbox says of a call.
enum Standing {
    /// It waits for its answer.
    Waits,
    /// It has one.
    Answered,
    /// It is not there.
    Gone,
    /// An older image, which says too little to tell.
    Unknown,
}

impl HandOver<'_> {
    pub(super) fn run(&self, mut handing: Handing<'_>) {
        match self.send(&mut handing) {
            Sent::Taken => handing.taken(),
            Sent::Unsure => handing.unsure(),
            Sent::Missed => handing.missed(),
        }
    }

    /// Sends the answer, again over the sandbox's next link when this one is down,
    /// until the call has it, ended, or is past its time.
    pub(super) fn send(&self, handing: &mut Handing<'_>) -> Sent {
        // A try may have arrived, or may yet: only the sandbox knows, and from then on
        // the answer is this call's alone.
        let mut unsure = false;
        let mut said: Option<anyhow::Error> = None;
        loop {
            if !unsure && self.ended.load(Ordering::Acquire) {
                break;
            }
            match self.try_once(handing, &mut unsure) {
                Ok(true) => return Sent::Taken,
                Ok(false) => break,
                Err(error) => said = Some(error),
            }
            if Instant::now() >= self.until {
                break;
            }
            std::thread::sleep(vendetta_protocol::timer("HOST_REPLY", RETRY));
        }
        if let Some(error) = said {
            eprintln!(
                "Sandbox {}: answering a plugin command: {error:#}",
                self.link.sandbox.name
            );
        }
        if unsure { Sent::Unsure } else { Sent::Missed }
    }

    /// Whether the call has its answer, or never will; an error is worth another try.
    fn try_once(&self, handing: &mut Handing<'_>, unsure: &mut bool) -> Result<bool> {
        let mut lease = self.link.lease()?;
        // The same worker still holds it, unless a try may have arrived. Over another
        // connection, only a sandbox that says it holds this very call is answered.
        if *unsure || !Arc::ptr_eq(lease.conn(), self.took) {
            match self.standing(&mut lease)? {
                Standing::Waits => {}
                Standing::Answered => return Ok(true),
                Standing::Gone | Standing::Unknown => return Ok(false),
            }
        }
        let reply = match handing.answer(self.ended) {
            Ok(result) => json!({"call": self.call, "result": result}),
            Err(error) => json!({"call": self.call, "error": format!("{error:#}")}),
        };
        match lease.call("host_reply", reply, REPLY_TIME) {
            Ok(_) => Ok(true),
            Err(error) if vendetta_protocol_rt::uncertain(&error) => {
                *unsure = true;
                Err(error)
            }
            Err(error) => {
                let gone = format!("{error:#}").starts_with("host_gone");
                if !*unsure {
                    handing.back();
                } else if gone {
                    // An earlier try may be what ended it.
                    return Ok(matches!(self.standing(&mut lease)?, Standing::Answered));
                }
                if gone { Ok(false) } else { Err(error) }
            }
        }
    }

    fn standing(&self, lease: &mut Lease) -> Result<Standing> {
        let held = lease.call("host_calls", json!({}), REPLY_TIME)?;
        let has = |field: &str| -> Option<bool> {
            let calls = held[field].as_array()?;
            Some(calls.iter().any(|call| call.as_u64() == Some(self.call)))
        };
        Ok(match (has("taken"), has("answered")) {
            (None, _) => {
                eprintln!(
                    "Sandbox {}: its image is too old to say whether call {} still waits; its answer is not sent. `vendetta sandbox update-all` renews it",
                    self.link.sandbox.name, self.call
                );
                Standing::Unknown
            }
            (Some(true), _) => Standing::Waits,
            (_, Some(true)) => Standing::Answered,
            _ => Standing::Gone,
        })
    }
}
