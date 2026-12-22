//! Host-served sandbox plugin commands, tools delivery reports, activity feed,
//! and sandbox agent notes.

use super::{Link, Links};
use crate::people::sandboxes::{Sandbox, secrets};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};
use vendetta_protocol::{Event, rpc::ui::Note};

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

/// Serves every plugin command the sandbox holds that no host took.
pub(super) fn take_held(link: &Arc<Link>, links: &Arc<Links>) {
    let (link, links) = (link.clone(), links.clone());
    let _ = vendetta_instance::Builder::new()
        .name("host-calls".into())
        .spawn(move || {
            let Ok(held) = link.call("host_calls", json!({}), Duration::from_secs(10)) else {
                return;
            };
            for call in held["calls"].as_array().into_iter().flatten() {
                if let Some(call) = call.as_u64() {
                    let (link, links) = (link.clone(), links.clone());
                    let _ = vendetta_instance::Builder::new()
                        .name("host-call".into())
                        .spawn(move || serve_host_call(&link, &links, call));
                }
            }
        });
}

/// How long the host tries to take a call, and then to answer it, over links
/// that are cut: the longest one waits in its sandbox. One that ended sooner
/// says so at the first ask that reaches it.
const HELD: Duration = Duration::from_millis(vendetta_protocol::secrets::MAX_WAIT_MS)
    .saturating_add(crate::people::sandboxes::host_calls::WAIT);

/// One of a sandbox's calls being served here, until dropped.
struct Serving<'a>(&'a Link, u64);

impl<'a> Serving<'a> {
    /// None for a call served already, as its announcement and a new link's
    /// look at the held ones both name it, and past the most a sandbox holds,
    /// whatever it says.
    fn begin(link: &'a Link, call: u64) -> Option<Self> {
        let mut serving = link.serving.lock().unwrap();
        if serving.len() >= crate::people::sandboxes::host_calls::MAX || !serving.insert(call) {
            return None;
        }
        Some(Self(link, call))
    }
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        self.0.serving.lock().unwrap().remove(&self.1);
    }
}

/// Takes one of a sandbox's plugin commands, asks the host's plugin once, and
/// answers. The take and the answer are each repeated over the next link when
/// one is cut: neither loses the command, and nothing runs it twice.
pub(super) fn serve_host_call(link: &Link, links: &Links, call: u64) {
    let Some(_serving) = Serving::begin(link, call) else {
        return;
    };
    let Ok(request_id) = vendetta_protocol_rt::process::uuid() else {
        return;
    };
    let take = json!({"call": call, "request_id": request_id});
    let Ok(payload) = link.persist("host_take", take, HELD) else {
        return;
    };
    let result = (|| -> Result<Value> {
        if secrets::is_secret(&payload) {
            return secrets::serve(&link.sandbox.name, &payload, &AtomicBool::new(false));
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
        vendetta_plugins::ui::wait(inner, &answer, vendetta_plugins::ui::COMMAND_TIME)
    })();
    let reply = match result {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    if let Err(error) = link.persist("host_reply", reply, HELD) {
        eprintln!(
            "Sandbox {}: answering a plugin command: {error:#}",
            link.sandbox.name
        );
    }
}
