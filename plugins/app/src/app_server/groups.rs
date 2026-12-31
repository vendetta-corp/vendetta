//! Group chats: follows them with who keeps them, and carries out what the owner does in them
//! (docs/app-protocol.md, "Group chats"). What the devices see of them is `app/groups.rs`.

use super::{
    CALL_TIMEOUT, Lane, Shared,
    agents::{attachments, chat_conversation},
    connections::client,
    handle::spawn_in,
    host_groups, live_log,
    projections::with_references,
};
use crate::app::{
    Attachment, AttachmentKind, State,
    groups::{Group, Listed},
    ledger::Outcome,
};
use crate::app_wire as wire;
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    sync::{Arc, MutexGuard, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_media::photo_cache::document_extension;
use vendetta_protocol::{
    Topic,
    rpc::{
        Request, group_chats as rpc, group_people as persons,
        hosts::PROVISIONED_HOST,
        people::{People, StageAgentFile},
    },
};
use vendetta_protocol_rt::{Answered, Client, unanswered};

/// How soon groups that can't be reached are asked for again; `VENDETTA_TEST_GROUPS_AGAIN_MS` in a
/// test.
const AGAIN: Duration = Duration::from_secs(2);
/// The longest rest between two questions for the groups of a host that is away. That its link is
/// back is told, so this is for what nobody tells.
const LONGEST: Duration = Duration::from_secs(60);
/// How long a person who wrote as much as the host takes in a minute writes no more.
const TOO_FAST: Duration = Duration::from_secs(10);
/// How long a group that could not take a message takes none, so that the next in the queue is not
/// saved before it; less than a device lets it rest. `VENDETTA_TEST_GROUP_REST_MS` in a test.
const REST: Duration = Duration::from_secs(1);
/// The group has trouble of its own, and gets over it or says so (`out_of_use`).
const TROUBLE: [&str; 2] = ["group_unusable", "group_failed"];
/// What there is no group chat behind: the switch is off, this Vendetta has none, or
/// its host is another worker's.
const NONE_HERE: [&str; 4] = [
    "group_off",
    PROVISIONED_HOST,
    "owner_only",
    "Unknown method",
];

const AWAY: &str = "The groups can't be reached";

pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-groups".into())
        .spawn(move || {
            let again = || vendetta_protocol::timer("GROUPS_AGAIN", AGAIN);
            let (mut events, mut seen) = (None, host_groups::Seen::default());
            let mut rest = again();
            while !shared.stop.load(Ordering::Acquire) {
                if follow(&shared, &mut events, &mut seen).is_ok() {
                    rest = again();
                    continue;
                }
                take(&shared, Listed::Away);
                if !shared.person {
                    events = None;
                    thread::sleep(again());
                    continue;
                }
                // The host may be away for days.
                if !rests(&shared, events.as_deref(), rest) {
                    events = None;
                    thread::sleep(again());
                }
                rest = (rest * 2).min(LONGEST);
            }
        })?;
    Ok(())
}

/// Waits for news of the groups, `rest` at most; false when nobody can tell of any.
fn rests(shared: &Shared, events: Option<&Client>, rest: Duration) -> bool {
    let Some(events) = events else {
        return false;
    };
    let until = Instant::now() + rest;
    while !shared.stop.load(Ordering::Acquire) {
        let left = until.saturating_duration_since(Instant::now());
        match events.next_event(left.min(Duration::from_secs(1))) {
            Ok(None) if !left.is_zero() => {}
            Ok(_) => return events.drain_events().is_ok(),
            Err(_) => return false,
        }
    }
    true
}

/// Lists the groups, then waits for news of them. An error is that they can't be reached.
fn follow(
    shared: &Shared,
    events: &mut Option<Arc<Client>>,
    seen: &mut host_groups::Seen,
) -> Result<()> {
    let changes = {
        let state = shared.hub.lock();
        // A send that found nobody said so.
        ensure!(
            events.is_none() || shared.person || !state.groups_away(),
            AWAY
        );
        state.groups.changes
    };
    let news = match events {
        Some(events) => events,
        None => {
            // Not one for the log: the coordinator tells such a one of nothing else.
            let client = shared.connections.connect()?;
            client.subscribe(&[Topic::Groups])?;
            events.insert(client)
        }
    };
    list(shared, changes)?;
    if let Err(error) = seen.look(shared) {
        ensure!(!is_out_of_reach(&error), error);
        // One of them has trouble of its own: all are looked at again soon.
        rests(shared, Some(news), LONGEST);
        return Ok(());
    }
    let look = vendetta_protocol::timer("GROUPS_AGAIN", AGAIN).min(Duration::from_secs(1));
    while !shared.stop.load(Ordering::Acquire) {
        if news.next_event(look)?.is_some() {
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
        let all = if shared.person {
            call(shared, &persons::PersonGroups {}).map(|listed| Listed::All {
                groups: listed.groups.into_iter().map(Group::Person).collect(),
                partial: listed.partial,
            })
        } else {
            call(shared, &rpc::GroupList {}).map(|listed| Listed::All {
                groups: listed.groups.into_iter().map(Group::Chat).collect(),
                partial: listed.partial,
            })
        };
        let listed = match all {
            Ok(listed) => listed,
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

pub(super) fn call<R: Request>(shared: &Shared, asked: &R) -> Result<R::Reply> {
    client(shared)?.request_timeout(asked, CALL_TIMEOUT)
}

/// Whether nobody who has the groups answered: the worker did not, or not the coordinator it asks.
pub(super) fn is_out_of_reach(error: &anyhow::Error) -> bool {
    let is_away = || code(&error.to_string()) == "group_away";
    !error.is::<Answered>() || unanswered(error) || is_away()
}

fn code(refusal: &str) -> &str {
    refusal.split(':').next().unwrap_or_default()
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
        PROVISIONED_HOST => Some(said.to_owned()),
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

#[derive(Deserialize)]
struct NewPerson {
    person: String,
    name: Option<String>,
    #[serde(default)]
    all: bool,
}

/// The `agents` action when it is of a group; none when it is of anything else, or works in a group
/// as in any chat.
pub(super) fn action(shared: &Shared, action: &str, args: &Value) -> Result<Option<Act>> {
    let topic = args["topic"].as_str();
    let group = topic.and_then(|topic| {
        let state = shared.hub.lock();
        Some(state.group_chat_of(topic)?.group.clone())
    });
    if action == "group_create" {
        ensure!(!shared.person, "Only the host makes groups");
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
    if action == "group_people" {
        ensure!(!shared.person, "Only the host adds people");
        return Ok(Some(Box::new(|shared| {
            let listed = call(shared, &People {})?.people.into_iter();
            // The admin is the owner.
            let people = listed.filter(|person| !person.admin);
            let people = people.map(|person| wire::GroupInvite {
                name: match person.display_name.is_empty() {
                    true => person.name.clone(),
                    false => person.display_name,
                },
                person: person.name,
            });
            Ok(serde_json::to_value(wire::GroupPeople {
                people: people.collect(),
            })?)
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
    let group = match group {
        Group::Chat(group) => group.id,
        Group::Person(group) => return persons_action(topic, group.id, action, args),
    };
    Ok(Some(match action {
        "snooze" | "unsnooze" | "settle" | "unsettle" => return Ok(None),
        "mute" => {
            let muted = args["muted"].as_bool().context("Missing muted")?;
            Box::new(move |shared| {
                let now = ask(shared, &rpc::GroupMute { group, muted })?;
                let mut state = shared.hub.lock();
                state.groups.changes += 1;
                state.mute_group(&topic, now.muted)?;
                drop(state);
                shared.hub.changed.notify_all();
                Ok(json!({}))
            })
        }
        "delete" => Box::new(move |shared| {
            ask(shared, &rpc::GroupDelete { group })?;
            shared.hub.lock().group_over(&topic)?;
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
        "group_add_person" => {
            let NewPerson { person, name, all } = args_of(args)?;
            let name = name.filter(|name| !name.trim().is_empty());
            act(persons::GroupAddPerson {
                group,
                person,
                worker: None,
                name,
                all,
            })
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

/// What a person may do in a group of the host.
fn persons_action(topic: String, group: String, action: &str, args: &Value) -> Result<Option<Act>> {
    Ok(Some(match action {
        "snooze" | "unsnooze" | "settle" | "unsettle" => return Ok(None),
        "mute" => mute(topic, args)?,
        "interrupt" => {
            let no = args.get("no").filter(|no| !no.is_null());
            let no = no.map(|_| args_of::<Of>(args)).transpose()?.map(|of| of.no);
            let row = None;
            act(persons::PersonGroupStop { group, no, row })
        }
        "group_cancel_ask" => {
            let Ask { row, no } = args_of(args)?;
            let (row, no) = (Some(row), Some(no));
            act(persons::PersonGroupStop { group, no, row })
        }
        "group_ask_again" => {
            let Ask { row, no } = args_of(args)?;
            act(persons::PersonGroupSend {
                group,
                again: Some(persons::PersonAskOf { row, no }),
                ..Default::default()
            })
        }
        "group_leave" => Box::new(move |shared| {
            ask(shared, &persons::PersonGroupLeave { group })?;
            shared.hub.lock().group_over(&topic)?;
            shared.hub.changed.notify_all();
            Ok(json!({}))
        }),
        _ => bail!("Only the host can do that in a group"),
    }))
}

/// A person's own, which nobody else is told of.
fn mute(topic: String, args: &Value) -> Result<Act> {
    let muted = args["muted"].as_bool().context("Missing muted")?;
    Ok(Box::new(move |shared| {
        shared.hub.lock().mute_group(&topic, muted)?;
        shared.hub.changed.notify_all();
        Ok(json!({}))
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
    Some(state.group_chat_of(topic?)?.group.id().to_owned())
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
        ensure!(
            !state.group_waits(&group) && !state.group_rests(&group),
            AWAY
        );
    }
    let sent = message(shared, device, &group, client_id, send);
    let sent = sent.map_err(|error| {
        let asked = error.is::<Answered>() || error.is::<live_log::NotRead>() || unanswered(&error);
        match asked {
            true => error,
            false => Refused(format!("{error:#}")).into(),
        }
    });
    let sent = sent.and_then(|(mut new, attached)| {
        if shared.person {
            call(shared, &persons_message(new, &attached)?)?;
        } else {
            new.files = attach(shared, client_id, &attached)?;
            call(shared, &new)?;
        }
        Ok(())
    });
    let Err(error) = sent else {
        shared.hub.lock().groups.detach(client_id);
        return Ok(());
    };
    let mut state = shared.hub.lock();
    if error.is::<Refused>() {
        state.groups.detach(client_id);
        return Err(error);
    }
    if is_out_of_reach(&error) || error.is::<live_log::NotRead>() {
        // A list asked for before knows nothing of this.
        state.groups.changes += 1;
        took(shared, state, Listed::Away);
        return Err(error);
    }
    let text = error.to_string();
    let mut rest = vendetta_protocol::timer("GROUP_REST", REST);
    let goes_again = match code(&text) {
        "group_too_fast" => {
            rest = vendetta_protocol::timer("GROUP_TOO_FAST", TOO_FAST);
            true
        }
        // What went ahead of it is there no more, as after a day: it goes anew.
        "group_files" => state.groups.detach(client_id),
        code => TROUBLE.contains(&code) && !state.group_is_lost(&group),
    };
    if goes_again {
        state.rest_group(group, rest);
        return Err(error);
    }
    state.groups.detach(client_id);
    drop(state);
    Err(Refused(sentence(shared, &text).unwrap_or(text)).into())
}

/// The message but for its files, and those. Any error but one of who was asked is final.
fn message(
    shared: &Shared,
    device: &str,
    group: &str,
    client_id: &str,
    send: wire::SendRequest,
) -> Result<(rpc::GroupSend, Vec<Attachment>)> {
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
    let new = rpc::GroupSend {
        group: group.to_owned(),
        client_id: client_id.to_owned(),
        text: with_references(shared, text, mentions, &kinds)?,
        re,
        files: Vec::new(),
    };
    Ok((new, attached))
}

/// The same message as a person sends it: its files go with it.
fn persons_message(
    new: rpc::GroupSend,
    attached: &[Attachment],
) -> Result<persons::PersonGroupSend> {
    let size: u64 = (attached.iter().map(Attachment::size)).sum();
    if size > PERSONS_FILES {
        let said = persons::said("group_too_large:");
        let (_, said) = said.split_once(": ").unwrap_or_default();
        return Err(Refused(said.to_owned()).into());
    }
    let mut files = Vec::with_capacity(attached.len());
    for it in attached {
        let read;
        let bytes = match &it.video {
            Some(staged) => {
                read = std::fs::read(staged.path()).map_err(|_| unreadable())?;
                &read[..]
            }
            None => &it.bytes[..],
        };
        files.push(persons::PersonUpload {
            extension: extension(it).to_owned(),
            data: STANDARD.encode(bytes),
        });
    }
    Ok(persons::PersonGroupSend {
        group: new.group,
        client_id: new.client_id,
        text: new.text,
        re: new.re,
        files,
        again: None,
    })
}

/// The most the files of a person's message have together.
const PERSONS_FILES: u64 = 8 * 1024 * 1024;

fn extension(it: &Attachment) -> &str {
    match it.kind {
        AttachmentKind::Photo => vendetta_media::file::extension(&it.mime),
        AttachmentKind::Video if it.mime == "video/quicktime" => "mov",
        AttachmentKind::Video => "mp4",
        _ => document_extension(it.file_name.as_deref()),
    }
}

/// Gives what is attached to the message `client_id` to who keeps the groups, but for what went
/// already: where each file is there.
fn attach(shared: &Shared, client_id: &str, attached: &[Attachment]) -> Result<Vec<String>> {
    let give = |it: &Attachment| {
        let video = it.kind == AttachmentKind::Video;
        let extension = extension(it);
        match &it.video {
            Some(staged) => {
                let file = File::open(staged.path()).map_err(|_| unreadable())?;
                give(shared, file, staged.size(), video, extension)
            }
            None => give(
                shared,
                &it.bytes[..],
                it.bytes.len() as u64,
                video,
                extension,
            ),
        }
    };
    let mut files = shared.hub.lock().groups.attached(client_id);
    for it in attached.iter().skip(files.len()) {
        files.push(give(it)?);
        shared.hub.lock().groups.attach(client_id, &files);
    }
    Ok(files)
}

fn unreadable() -> anyhow::Error {
    Refused("An attached file can't be read. Attach it again".to_owned()).into()
}

/// One file of `size` bytes, piece by piece.
fn give(
    shared: &Shared,
    mut file: impl Read,
    size: u64,
    video: bool,
    extension: &str,
) -> Result<String> {
    let (mut upload, mut offset) = (None, 0);
    loop {
        let mut piece = vec![0; (size - offset).min(rpc::GROUP_PIECE as u64) as usize];
        file.read_exact(&mut piece).map_err(|_| unreadable())?;
        let given = call(
            shared,
            &rpc::GroupAttach {
                file: StageAgentFile {
                    id: String::new(),
                    upload: upload.take(),
                    offset,
                    size,
                    data: STANDARD.encode(&piece),
                    video,
                    extension: extension.to_owned(),
                },
            },
        )?;
        offset += piece.len() as u64;
        if let Some(path) = given.path {
            let path = path.into_os_string().into_string();
            return path.map_err(|_| unreadable());
        }
        if offset >= size {
            return Err(unreadable());
        }
        upload = Some(given.upload);
    }
}

/// Deletes the group `conversation` names, from the list of the logged chats.
pub(super) fn delete(shared: &Shared, conversation: &str) -> Result<Value> {
    let topic = shared.hub.lock().topic_of_group_key(conversation);
    let topic = topic.context("That group is not there any more")?;
    let args = json!({"topic": topic});
    action(shared, "delete", &args)?.context("That group is not there any more")?(shared)
}
