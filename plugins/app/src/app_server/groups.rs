//! Group chats: follows them with who keeps them, and carries out what the owner does in them
//! (docs/app-protocol.md, "Group chats"). What the devices see of them is `app/groups.rs`.

use super::{
    CALL_TIMEOUT, Lane, Shared,
    agents::{attachments, chat_conversation},
    connections::client,
    handle::spawn_in,
    live_log, log,
    projections::with_references,
};
use crate::app::{Attachment, AttachmentKind, State, groups::Listed, ledger::Outcome};
use crate::app_wire as wire;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, MutexGuard, atomic::Ordering},
    thread,
    time::Duration,
};
use vendetta_groups::{Data, NoMember, Was};
use vendetta_protocol::{
    Topic,
    rpc::{Request, group_chats as rpc},
};
use vendetta_protocol_rt::{Answered, Client, unanswered};

/// How soon groups that can't be reached are asked for again; `VENDETTA_TEST_GROUPS_AGAIN_MS` in a
/// test.
const AGAIN: Duration = Duration::from_secs(2);
/// How long a group that could not take a message takes none, so that the next in the queue is not
/// saved before it; less than a device lets it rest. `VENDETTA_TEST_GROUP_REST_MS` in a test.
const REST: Duration = Duration::from_secs(1);
/// The group has trouble of its own, and gets over it or says so (`out_of_use`).
const TROUBLE: [&str; 2] = ["group_unusable", "group_failed"];
/// What there is no group chat behind: the switch is off, or this Vendetta has none.
const NONE_HERE: [&str; 4] = [
    "group_off",
    "group_elsewhere",
    "owner_only",
    "Unknown method",
];

const AWAY: &str = "The groups can't be reached";

pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-groups".into())
        .spawn(move || {
            let mut events = None;
            while !shared.stop.load(Ordering::Acquire) {
                if follow(&shared, &mut events).is_err() {
                    events = None;
                    take(&shared, Listed::Away);
                    thread::sleep(vendetta_protocol::timer("GROUPS_AGAIN", AGAIN));
                }
            }
        })?;
    Ok(())
}

/// Lists the groups, then waits for news of them. An error is that they can't be reached.
fn follow(shared: &Shared, events: &mut Option<Client>) -> Result<()> {
    let changes = {
        let state = shared.hub.lock();
        // A send that found nobody said so.
        ensure!(events.is_none() || !state.groups_away(), AWAY);
        state.groups.changes
    };
    let news = match events {
        Some(events) => events,
        None => {
            let client = log::connect(shared, false)?;
            client.subscribe(&[Topic::Groups])?;
            events.insert(client)
        }
    };
    list(shared, changes)?;
    while !shared.stop.load(Ordering::Acquire) {
        if news.next_event(Duration::from_secs(1))?.is_some() {
            // One list tells all that is said by now.
            news.drain_events()?;
            return Ok(());
        }
        ensure!(!shared.hub.lock().groups_away(), AWAY);
    }
    Ok(())
}

/// Takes the list of the groups; `changes` as they were counted when it was found due.
fn list(shared: &Shared, mut changes: u64) -> Result<()> {
    loop {
        let listed = match call(shared, &rpc::GroupList {}) {
            Ok(listed) => Listed::All(listed.groups),
            Err(error) => {
                let text = error.to_string();
                let none =
                    error.is::<Answered>() && NONE_HERE.iter().any(|it| text.starts_with(it));
                ensure!(none, error);
                Listed::Off
            }
        };
        let state = shared.hub.lock();
        if state.groups.changes == changes {
            took(shared, state, listed);
            return Ok(());
        }
        // This may be from before a send found nobody: what waits behind that one is refused first.
        ensure!(!state.groups_away(), AWAY);
        // Or from before the owner made or deleted a group.
        changes = state.groups.changes;
    }
}

fn take(shared: &Shared, listed: Listed) {
    took(shared, shared.hub.lock(), listed);
}

fn took(shared: &Shared, mut state: MutexGuard<State>, listed: Listed) {
    if let Err(error) = state.groups_listed(listed) {
        eprintln!("app: the group chats could not be taken: {error:#}");
    }
    let shown = state.groups_shown();
    drop(state);
    shared.hub.groups.store(shown, Ordering::Relaxed);
    shared.hub.changed.notify_all();
}

fn call<R: Request>(shared: &Shared, asked: &R) -> Result<R::Reply> {
    client(shared)?.request_timeout(asked, CALL_TIMEOUT)
}

/// [`call`] for the owner: a refusal is told in its sentence alone.
fn ask<R: Request>(shared: &Shared, asked: &R) -> Result<R::Reply> {
    call(shared, asked).map_err(|error| {
        let text = error.to_string();
        match (error.is::<Answered>(), sentence(shared, &text)) {
            (true, Some(sentence)) => anyhow!(sentence),
            _ => error,
        }
    })
}

/// What a refusal of the groups' says to the owner.
fn sentence(shared: &Shared, text: &str) -> Option<String> {
    let (code, said) = text.split_once(": ")?;
    let title = |agent: &str| {
        let state = shared.hub.lock();
        state.title_of(agent).unwrap_or("That agent".to_owned())
    };
    match code {
        // AGENT: WORD: why
        "group_no_member" => {
            let mut parts = said.splitn(3, ": ");
            let (agent, _, why) = (parts.next()?, parts.next()?, parts.next()?);
            Some(format!("{} can't join: {}", title(agent), lower(why)))
        }
        "group_unreachable" => {
            let agent = said.strip_suffix(" can't be asked now")?;
            Some(format!("{} can't be reached now", title(agent)))
        }
        _ => code.starts_with("group_").then(|| said.to_owned()),
    }
}

fn lower(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_ascii_lowercase());
    first.into_iter().chain(chars).collect()
}

/// One thing the owner does in a group, carried out off the connection's thread.
pub(super) type Act = Box<dyn FnOnce(&Shared) -> Result<Value> + Send>;

fn act<R: Request + Send + 'static>(asked: R) -> Act {
    // How the group is then comes with the `groups` event.
    Box::new(move |shared| ask(shared, &asked).map(|_| json!({})))
}

#[derive(Deserialize)]
struct Create {
    group: String,
    title: String,
    agents: Vec<New>,
}

#[derive(Deserialize)]
struct New {
    topic: String,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Of {
    no: u32,
}

#[derive(Deserialize)]
struct Ask {
    row: i64,
    no: u32,
}

/// The `agents` action when it is of a group; none when it is of anything else, or works in a group
/// as in any chat.
pub(super) fn action(shared: &Shared, action: &str, args: &Value) -> Result<Option<Act>> {
    let topic = args["topic"].as_str();
    let group = topic.and_then(|topic| {
        let state = shared.hub.lock();
        Some(state.group_chat_of(topic)?.chat.id.clone())
    });
    if action == "group_create" {
        let new: Create = args_of(args)?;
        ensure!(rpc::is_group_id(&new.group), "Invalid group");
        let agents = new.agents.into_iter();
        let agents = agents.map(|agent| member(shared, &agent.topic, agent.name));
        let new = rpc::GroupCreate {
            group: new.group,
            title: new.title,
            agents: agents.collect::<Result<_>>()?,
        };
        return Ok(Some(Box::new(move |shared| {
            let made = ask(shared, &new)?;
            let topic = shared.hub.lock().group_made(made)?;
            shared.hub.changed.notify_all();
            Ok(json!({"topic": topic}))
        })));
    }
    let (Some(topic), Some(group)) = (topic, group) else {
        ensure!(
            !action.starts_with("group_"),
            "That group is not there any more"
        );
        return Ok(None);
    };
    let topic = topic.to_owned();
    Ok(Some(match action {
        "snooze" | "unsnooze" | "settle" | "unsettle" => return Ok(None),
        "mute" => {
            let muted = args["muted"].as_bool().context("Missing muted")?;
            Box::new(move |shared| {
                shared.hub.lock().mute_group(&topic, muted)?;
                shared.hub.changed.notify_all();
                Ok(json!({}))
            })
        }
        "delete" => Box::new(move |shared| {
            ask(shared, &rpc::GroupDelete { group })?;
            shared.hub.lock().group_deleted(&topic)?;
            shared.hub.changed.notify_all();
            Ok(json!({"deleted": true}))
        }),
        "rename" => {
            let Named { name } = args_of(args)?;
            act(rpc::GroupRename {
                group,
                no: None,
                name,
            })
        }
        "group_rename_member" => {
            let (Of { no }, Named { name }) = (args_of(args)?, args_of(args)?);
            act(rpc::GroupRename {
                group,
                no: Some(no),
                name,
            })
        }
        "group_add" => {
            let agent = args["agent"].as_str().context("Missing agent")?;
            let name = args["name"].as_str().map(str::to_owned);
            let rpc::GroupAgent { agent, name } = member(shared, agent, name)?;
            act(rpc::GroupAdd { group, agent, name })
        }
        "group_remove" => {
            let Of { no } = args_of(args)?;
            act(rpc::GroupRemove { group, no })
        }
        "interrupt" => {
            let no = args.get("no").filter(|no| !no.is_null());
            let no = no.map(|_| args_of::<Of>(args)).transpose()?.map(|of| of.no);
            act(rpc::GroupInterrupt { group, no })
        }
        "group_ask_again" => {
            let Ask { row, no } = args_of(args)?;
            act(rpc::GroupAskAgain { group, row, no })
        }
        "group_cancel_ask" => {
            let Ask { row, no } = args_of(args)?;
            act(rpc::GroupCancelAsk { group, row, no })
        }
        _ => bail!("That doesn't work in a group"),
    }))
}

fn args_of<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T> {
    // What was wrong may be a name's words.
    T::deserialize(args).map_err(|_| anyhow!("Invalid group request"))
}

/// The agent of the chat `topic`, as a member.
fn member(shared: &Shared, topic: &str, name: Option<String>) -> Result<rpc::GroupAgent> {
    let agent = chat_conversation(shared, topic)?
        .context("That agent can't join yet: its conversation has not begun")?;
    let name = name.filter(|name| !name.trim().is_empty());
    Ok(rpc::GroupAgent { agent, name })
}

/// The group's id when a device writes to a group's chat.
pub(super) fn written_to(shared: &Shared, topic: Option<&str>) -> Option<String> {
    let state = shared.hub.lock();
    Some(state.group_chat_of(topic?)?.chat.id.clone())
}

/// What the owner writes to a group: under its `client_id` it is the same message however often it
/// comes, so one whose answer was lost just goes again.
pub(super) fn send(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    (group, client_id): (String, String),
    send: wire::SendRequest,
) -> Result<Option<Value>> {
    let device = device.to_owned();
    let lane = Lane::of(format!("group {group}"));
    spawn_in(shared, connection, Some(lane), true, move |shared| {
        let sent = said(shared, &device, group, &client_id, send);
        answer(shared, &device, client_id, sent)
    })?;
    Ok(None)
}

fn answer(shared: &Shared, device: &str, client_id: String, sent: Result<()>) -> Value {
    let error = match sent {
        Ok(()) => {
            let mut state = shared.hub.lock();
            // Its row has the name; this one only tells it from what waits.
            let id = state.next_id().to_string();
            let outcome = Some(wire::Outcome::Accepted);
            let kept = Outcome::Sent {
                message: id.clone(),
                outcome,
            };
            if let Err(error) = state.record_command(device, &client_id, kept) {
                eprintln!("app: a message to a group was not noted as sent: {error:#}");
            }
            return wire::tagged(
                "sent",
                &wire::Sent {
                    client_id,
                    id,
                    outcome,
                },
            );
        }
        Err(error) => error,
    };
    // The device keeps it, and sends it once the group says it is back.
    let (reason, message) = match error.is::<Refused>() {
        false => {
            let starting = wire::Refusal::Starting;
            (Some(starting), starting.sentence().to_owned())
        }
        true => (None, error.to_string()),
    };
    wire::tagged(
        "send_failed",
        &wire::SendFailed {
            client_id,
            reason,
            unsure: false,
            message,
        },
    )
}

/// The message itself can't go, now or later. Any other failure is that it can't go yet.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn said(
    shared: &Shared,
    device: &str,
    group: String,
    client_id: &str,
    send: wire::SendRequest,
) -> Result<()> {
    {
        let state = shared.hub.lock();
        if let Some(Outcome::Sent { .. }) = state.command(device, client_id) {
            return Ok(());
        }
        // What was refused before it goes first.
        ensure!(!state.groups_away() && !state.group_rests(&group), AWAY);
    }
    let lost = |error: anyhow::Error| {
        let mut state = shared.hub.lock();
        // A list asked for before knows nothing of this.
        state.groups.changes += 1;
        took(shared, state, Listed::Away);
        error
    };
    let new = message(shared, device, group.clone(), client_id, send);
    let new = new.map_err(
        |error| match unanswered(&error) || error.is::<live_log::NotRead>() {
            true => lost(error),
            false => Refused(format!("{error:#}")).into(),
        },
    )?;
    let sent = call(shared, &new);
    // The log has its own copy; an answer that never came may still be reading these.
    if sent
        .as_ref()
        .err()
        .is_none_or(|error| error.is::<Answered>())
    {
        forget(new.files.iter().map(PathBuf::from));
    }
    sent.map(drop).map_err(|error| {
        if !error.is::<Answered>() || unanswered(&error) {
            return lost(error);
        }
        let text = error.to_string();
        let trouble = TROUBLE.contains(&text.split(':').next().unwrap_or_default());
        if trouble && !shared.hub.lock().group_is_lost(&group) {
            let rest = vendetta_protocol::timer("GROUP_REST", REST);
            shared.hub.lock().rest_group(group, rest);
            return error;
        }
        Refused(sentence(shared, &text).unwrap_or(text)).into()
    })
}

fn message(
    shared: &Shared,
    device: &str,
    group: String,
    client_id: &str,
    send: wire::SendRequest,
) -> Result<rpc::GroupSend> {
    let topic = send.topic.as_deref();
    let re = match send.reply_to.as_deref() {
        Some(target) => {
            let (chat, key) = target
                .rsplit_once('.')
                .context("The replied-to message is no longer available")?;
            let row = live_log::replied_to(shared, topic, chat, key)?;
            row.in_group.map(|it| it.n.cast_signed())
        }
        None => None,
    };
    let attached = send.attachments.as_deref().unwrap_or_default();
    let attached = attachments(shared, device, attached)?;
    ensure!(
        send.marks.is_none()
            && send.page.is_none()
            && send.page_marks.is_none()
            && attached.iter().all(|it| it.kind != AttachmentKind::Voice),
        "A group takes text, photos and files"
    );
    let kinds: Vec<AttachmentKind> = attached.iter().map(|it| it.kind).collect();
    let mentions = send.mentions.as_deref().unwrap_or_default();
    let text = send.text.as_deref().unwrap_or_default();
    Ok(rpc::GroupSend {
        group,
        client_id: client_id.to_owned(),
        text: with_references(shared, text, mentions, &kinds)?,
        re,
        files: kept(shared, &attached)?,
    })
}

/// Puts what is attached where whoever keeps the groups reads it from.
fn kept(shared: &Shared, attached: &[Attachment]) -> Result<Vec<String>> {
    if attached.is_empty() {
        return Ok(Vec::new());
    }
    let mut cache = super::starting::file_cache(shared)?;
    let mut paths = Vec::new();
    for it in attached {
        let name = it.file_name.as_deref();
        let path = match &it.video {
            Some(staged) => {
                let video = it.kind == AttachmentKind::Video;
                cache.put_file(staged.path(), video, &it.mime, name)
            }
            None => {
                // Its type is told by its name.
                let photo = format!("photo.{}", vendetta_media::file::extension(&it.mime));
                let is_photo = it.kind == AttachmentKind::Photo;
                cache.put_document(&it.bytes, if is_photo { Some(&photo) } else { name })
            }
        };
        match path {
            Ok(path) => paths.push(path),
            Err(error) => {
                forget(paths.into_iter());
                return Err(error);
            }
        }
    }
    let paths = paths.into_iter().map(|path| path.into_os_string());
    let paths = paths.map(|path| path.into_string().map_err(|_| anyhow!("Invalid path")));
    paths.collect()
}

fn forget(paths: impl Iterator<Item = PathBuf>) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

/// Deletes the group `conversation` names, from the list of the logged chats.
pub(super) fn delete(shared: &Shared, conversation: &str) -> Result<Value> {
    let topic = shared.hub.lock().topic_of_group_key(conversation);
    let topic = topic.context("That group is not there any more")?;
    let args = json!({"topic": topic});
    action(shared, "delete", &args)?.context("That group is not there any more")?(shared)
}

/// What a notice in a group tells, in a sentence.
pub(super) fn notice(data: Option<&Value>) -> Option<String> {
    let data = Data::deserialize(data?).ok()?;
    let who = data.who.unwrap_or_default();
    let name = &who.name;
    Some(match data.what? {
        Was::Joined => format!("{name} joined"),
        Was::Left => match who.why {
            None => format!("{name} left"),
            Some(why) => {
                let why = match why {
                    NoMember::Shared => "another person shares it",
                    NoMember::Gone => "its chat is gone",
                    NoMember::NoTranscripts => "its messages are not kept",
                    NoMember::Place => "it works in another place now",
                    NoMember::Computer => "its computer left",
                    NoMember::AlreadyIn => "it is in the group already",
                };
                format!("{name} left: {why}")
            }
        },
        Was::Renamed => format!("{} is now {name}", who.was),
        Was::Cleared => format!("{name} began a new conversation and reads the group anew"),
        Was::Stopped if name.is_empty() => "You stopped the group".to_owned(),
        Was::Stopped => format!("You stopped {name}"),
        Was::OwnChat => format!("{name} answered in its own chat"),
    })
}
