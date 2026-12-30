//! Messages to agents in this host's own sandboxes, saved here before they are given
//! (`message_log::inbox`, whose worker's side gives them): which chats that is for, whether an
//! agent of theirs runs, and the calls over the link. A sandbox keeps no log of its own.

use super::listings::sandbox_history;
use super::{Handle, Target, id_target};
use crate::people::remote::text;
use crate::people::sandboxes::link::{Lease, Link, Links, Snapshot, links};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_agents::agents::{message_log, prompts::Delivery};
use vendetta_protocol::rpc::conversation::{Cancelled, SendMessage};
use vendetta_protocol::{
    SandboxState, conversation_identity, process_identity, sandbox_identity, sandbox_key,
};

/// How long one call about a message may take.
const CALL: Duration = Duration::from_secs(60);

/// A chat of a sandbox's, by this host's keys.
pub struct Chat {
    /// Its messages are saved here.
    pub saves: bool,
    pub provider: String,
    pub conversation: String,
    /// Its last process.
    pub process: String,
    pub ended: bool,
    /// Its sandbox does not say now: it may have ended since.
    pub unsure: bool,
}

/// Whether the messages to `entry`, an agent or a conversation as its sandbox lists it, are saved
/// here. An attached sandbox's own host keeps its log, and what several people write to goes as it
/// always did.
pub(in crate::people::sandboxes) fn saves(link: &Link, entry: &Value) -> bool {
    let name = &link.sandbox.name;
    let inner = text(entry, "conversation_key");
    let Some((provider, _)) = conversation_identity(inner) else {
        return false;
    };
    let keys: Vec<String> = [inner, text(entry, "process_key")]
        .iter()
        .filter_map(|key| sandbox_key(name, key))
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let its = vendetta_agents::agents::harness::capabilities(provider);
    let its = match entry["headless"] == true {
        true => its.kept(),
        false => its,
    };
    entry["takes_given"] == true
        && !link.sandbox.attached
        && message_log::inbox::saves(its)
        && crate::people::peers::shares::current()
            .given(&keys)
            .is_empty()
}

/// The chat `target` names, where that is known.
fn chat(links: &Links, target: &Target) -> Option<Chat> {
    let link = links.get(&target.sandbox)?;
    let past = |field: &str| {
        let (_, entries) = sandbox_history(&link, usize::MAX);
        let mut entries = entries.into_iter();
        entries.find(|entry| text(entry, field) == target.key)
    };
    let running = || {
        link.with_snapshot(|snapshot| {
            let mut agents = snapshot.agents.iter();
            let agent = agents.find(|agent| text(agent, "process_key") == target.key);
            agent.cloned()
        })
    };
    let (entry, ended) = match target.history {
        true => {
            let entry = past("conversation_key")?;
            let ended = entry["exited"] == true;
            (entry, ended)
        }
        false => match running() {
            Some(agent) => (agent, false),
            // It ended since it was listed.
            None => (past("process_key")?, true),
        },
    };
    let (provider, _) = conversation_identity(text(&entry, "conversation_key"))?;
    Some(Chat {
        saves: saves(&link, &entry),
        provider: provider.to_owned(),
        conversation: sandbox_key(&target.sandbox, text(&entry, "conversation_key"))?,
        process: sandbox_key(&target.sandbox, text(&entry, "process_key"))?,
        ended,
        unsure: matches!(side(&link), Side::Unknown),
    })
}

/// `send_message` for a chat whose messages are saved here; none for one that goes as it always did.
pub(super) fn take(control: &mut dyn Handle, links: &Links, args: &Value) -> Result<Option<Value>> {
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    control.save_for_sandbox(chat(links, &target), args)
}

/// Whether a stop that was answered so ends its agent, or may.
fn ends(closed: &Result<Value>) -> bool {
    match closed {
        Ok(closed) => closed["terminated"] == true || closed["stopping"] == true,
        Err(error) => vendetta_protocol_rt::uncertain(error),
    }
}

/// Carries out a stop of the agent `target`, which takes back what waited for it, unless refused.
pub(super) fn closing(
    control: &mut dyn Handle,
    links: &Links,
    target: &Target,
    close: impl FnOnce(&mut dyn Handle) -> Result<Value>,
) -> Result<Value> {
    let Some(chat) = chat(links, target).filter(|chat| !chat.ended) else {
        return close(control);
    };
    let waited = control.stop_begins(&chat);
    let closed = close(control);
    control.stop_over(&chat, &waited, ends(&closed));
    closed
}

/// A `send_message` of a caller here, without what only the inbox says of a message it gives.
pub(super) fn callers(args: &Value) -> Value {
    let mut args = args.clone();
    if let Some(fields) = args.as_object_mut() {
        fields.remove("given");
        fields.remove("owner_waits");
    }
    args
}

/// An agent's process in its sandbox.
pub struct Process {
    /// Its key there.
    pub key: String,
    pub pid: u32,
    pub start: String,
    /// It is given a message under an id of this host's.
    pub takes_given: bool,
    /// An approval of the owner's is open.
    pub asks: bool,
}

/// What this host knows of a conversation's agent.
pub enum Runs {
    Yes(Process),
    Ended,
    Unknown,
}

/// How a link's sandbox is, as far as what runs in it goes.
enum Side {
    /// Its snapshot says.
    Told,
    /// Nothing runs in it.
    Still,
    Unknown,
}

fn side(link: &Link) -> Side {
    if !link.read() {
        return Side::Unknown;
    }
    match link.known().state {
        Some(SandboxState::Running) if link.linked().is_some() && link.history_read() => Side::Told,
        Some(SandboxState::Stopped) | None => Side::Still,
        _ => Side::Unknown,
    }
}

fn is_process(entry: &Value, pid: u32, start: &str) -> bool {
    process_identity(text(entry, "process_key"))
        .is_some_and(|(_, _, its, began)| its == pid && began == start)
}

/// The agent that runs the conversation `key`, this host's of a sandbox's.
pub fn runs(key: &str) -> Runs {
    let (Some((name, inner)), Some(links)) = (sandbox_identity(key), links()) else {
        return Runs::Unknown;
    };
    let Some(link) = links.get(name) else {
        return match crate::people::sandboxes::chats::is_removed(&links, key) {
            Ok(true) => Runs::Ended,
            _ => Runs::Unknown,
        };
    };
    let told = |snapshot: &Snapshot| {
        let is = |entry: &&Value| text(entry, "conversation_key") == inner;
        if let Some(agent) = snapshot.agents.iter().find(is) {
            let process = text(agent, "process_key");
            let Some((_, _, pid, start)) = process_identity(process) else {
                return Runs::Unknown;
            };
            return Runs::Yes(Process {
                key: process.to_owned(),
                pid,
                start: start.to_owned(),
                takes_given: agent["takes_given"] == true,
                asks: agent["state"] == "approval",
            });
        }
        // Listed as a past one that has not ended, it is just starting.
        match snapshot.history.iter().flatten().find(is) {
            Some(entry) if entry["exited"] != true => Runs::Unknown,
            _ => Runs::Ended,
        }
    };
    match side(&link) {
        Side::Told => link.with_snapshot(told),
        Side::Still => Runs::Ended,
        Side::Unknown => Runs::Unknown,
    }
}

/// Whether the owner stopped the sandbox of the conversation `key` after `sent_ms`, and nothing
/// started it since.
pub fn stopped_since(key: &str, sent_ms: i64) -> bool {
    sandbox_identity(key)
        .and_then(|(name, _)| crate::people::sandboxes::cli::stopped_ms(name))
        .is_some_and(|stopped| sent_ms <= stopped)
}

/// Whether messages to the agent of the conversation `key` are saved here and given under their ids.
pub fn is_given(key: &str) -> bool {
    let (Some((name, inner)), Some(links)) = (sandbox_identity(key), links()) else {
        return false;
    };
    links.get(name).is_some_and(|link| {
        link.with_snapshot(|snapshot| {
            let mut agents = snapshot.agents.iter();
            let agent = agents.find(|entry| text(entry, "conversation_key") == inner);
            agent.is_some_and(|agent| saves(&link, agent))
        })
    })
}

/// Whether the process with this pid and start, which ran the conversation `key`, surely ended.
pub(in crate::people::sandboxes) fn has_ended(key: &str, pid: u32, start: &str) -> bool {
    let (Some((name, _)), Some(links)) = (sandbox_identity(key), links()) else {
        return false;
    };
    let Some(link) = links.get(name) else {
        return crate::people::sandboxes::chats::is_removed(&links, key).unwrap_or(false);
    };
    match side(&link) {
        Side::Told => link.with_snapshot(|snapshot| {
            let of = |entry: &&Value| is_process(entry, pid, start);
            let mut history = snapshot.history.iter().flatten().filter(of);
            !snapshot.agents.iter().any(|agent| of(&agent))
                && history.all(|entry| entry["exited"] == true)
        }),
        Side::Still => true,
        Side::Unknown => false,
    }
}

/// Whether the agent `key` names by its process, this host's key of a sandbox's, surely ended. One
/// just started is in no list yet: its sandbox looks at the process itself.
pub fn is_gone(key: &str) -> bool {
    let Some((name, inner)) = sandbox_identity(key) else {
        return false;
    };
    let Some((_, _, pid, start)) = process_identity(inner) else {
        return false;
    };
    let Some(link) = links().and_then(|links| links.get(name)) else {
        return has_ended(key, pid, start);
    };
    let asked = || link.call("process_gone", json!({"process_key": inner}), CALL);
    match side(&link) {
        Side::Told if has_ended(key, pid, start) => asked().is_ok_and(|told| told["gone"] == true),
        Side::Still => true,
        _ => false,
    }
}

/// A connection to the agent of a conversation, with its handle there.
pub struct Line {
    lease: Lease,
    id: String,
    pub process: Process,
}

/// Reaches the agent of the conversation `key` before anything is sent to it; none when that is not
/// known to run, or its sandbox does not answer now.
pub fn reach(key: &str) -> Option<Line> {
    let Runs::Yes(process) = runs(key) else {
        return None;
    };
    let (name, _) = sandbox_identity(key)?;
    let mut lease = links()?.get(name)?.lease().ok()?;
    let id = crate::people::remote::inner_handle(
        |method, params| lease.call(method, params, Duration::from_secs(30)),
        &process.key,
        false,
    );
    Some(Line {
        lease,
        id: id.ok()?,
        process,
    })
}

impl Line {
    /// Sends `message`. An error says nothing of whether it arrived.
    pub fn send(mut self, mut message: Value) -> Result<Value> {
        message["id"] = json!(self.id);
        self.lease.call("send_message", message, CALL)
    }
}

/// Asks the sandbox of the conversation `key` to take back the message given under `given`.
pub fn cancel(key: &str, given: &str) -> Result<Cancelled> {
    let (name, _) = sandbox_identity(key).context("Not a sandbox's conversation")?;
    let links = links().context("No sandbox is linked")?;
    let link = super::link(&links, name)?;
    let answer = link.call("cancel_prompt", json!({"prompt": given}), CALL)?;
    Ok(serde_json::from_value(answer)?)
}

/// A prompt this host gave a sandbox's agent under an id of its log: shown by that.
pub(super) fn is_ours(prompt: &Value) -> bool {
    prompt["prompt"].as_str().is_some_and(SendMessage::is_given)
}

/// Tells the log what a sandbox says became of the messages given it.
pub(in crate::people::sandboxes) fn told(link: &Link, prompts: &[Value]) {
    if link.sandbox.attached {
        return;
    }
    let fate = |prompt: &Value| {
        let delivery: Delivery = serde_json::from_value(prompt["delivery"].clone()).ok()?;
        Some((text(prompt, "prompt").to_owned(), delivery))
    };
    let ours = prompts.iter().filter(|prompt| is_ours(prompt));
    message_log::told(&link.sandbox.name, ours.filter_map(fate).collect());
}

/// A first message saved here before anything starts in the sandbox.
pub(super) struct First {
    pub chat: String,
    pub conversation: String,
    /// The create sends it itself, and says what became of it.
    pub sends: bool,
}

/// A create's first message, a new manager's brief included, saved before anything starts there,
/// when it is: words alone, of a chat whose id its harness takes. The chat is the one the create
/// names, or one of its own when the create itself sends the message.
pub(super) fn save_first(
    control: &mut dyn Handle,
    link: &Link,
    provider: Option<&str>,
    args: &Value,
) -> Result<Option<First>> {
    let Some(provider) = provider else {
        return Ok(None);
    };
    let empty = |field: &Value| field.as_array().is_none_or(Vec::is_empty);
    let waits = args["check_only"] == true || args["defer_prompt"] == true;
    let has_first = args["manager"] == true || !text(args, "prompt").is_empty();
    let sends = !waits && has_first && args["chat"].is_null();
    let words_alone = empty(&args["images"]) && empty(&args["save_first"]["files"]);
    let asked = sends || waits && args["save_first"].is_object() && args["chat"].is_string();
    if !asked || !words_alone || link.sandbox.attached {
        return Ok(None);
    }
    if !sends && !control.goes_on_with_a_chat()? {
        return Ok(None);
    }
    let chat = match args["chat"].as_str() {
        Some(chat) => chat.to_owned(),
        None => vendetta_protocol_rt::process::uuid()?,
    };
    let chat = chat.as_str();
    vendetta_agents::agents::session_profiles::check_chat(chat)?;
    let inner = vendetta_protocol::conversation_key("", provider, 0, "", chat);
    let conversation = sandbox_key(&link.sandbox.name, &inner).context("Invalid chat id")?;
    let saved = control.save_first_for_sandbox(provider, chat, &conversation, args, waits)?;
    Ok(saved.then(|| First {
        chat: chat.to_owned(),
        conversation,
        sends,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_that_was_refused_or_reached_nothing_ends_no_agent() {
        let refused = json!({"terminated": false, "stopping": false, "reason": "busy"});
        assert!(!ends(&Ok(refused)));
        let down = "sandbox_unreachable: demo's link is down";
        assert!(!ends(&Err(anyhow::anyhow!(down))));
        assert!(ends(&Ok(json!({"terminated": true}))));
        assert!(ends(&Ok(json!({"terminated": false, "stopping": true}))));
        let lost = vendetta_protocol_rt::Uncertain("The sandbox's link ended".into());
        assert!(ends(&Err(lost.into())));
    }

    #[test]
    fn a_callers_message_is_forwarded_with_what_a_caller_says() {
        let args = json!({"id": "a", "text": "words", "given": "one", "owner_waits": true});
        assert_eq!(callers(&args), json!({"id": "a", "text": "words"}));
    }
}
