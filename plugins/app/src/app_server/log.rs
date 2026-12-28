//! `log`: chats read from the message log (docs/app-protocol.md, "The message log"), beside the
//! chats the router shows. A computer's app reads that computer's log; the coordinator's the
//! copies of every computer's. The apps list and show them to read, and draw their own
//! chats the old way still: [`compare`] says where the two part, by counts and ids, never by words.

use super::{CALL_TIMEOUT, Lane, Shared, run_time, spawn_reply, spawn_request};
use crate::app::{log_anchor, log_is_shared as is_shared, sent_as};
use crate::app_wire as wire;
use crate::media_store::FilesOf;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, Topic, rpc::chat_log as rpc};
use vendetta_protocol_rt::{Answered, Client, deadline};

/// The control connections' name: the coordinator reads the copies for it, and passes on nothing.
const NAME: &str = "message-log";
/// That of the ones for what people share: the coordinator has no copy of it, and passes these on.
const PEOPLES: &str = "messaging";
/// How often one chat is compared, at most.
const COMPARE: Duration = Duration::from_secs(60);
/// How long the news of a row waits for the message it is to name it, and how often that is looked at.
const NAMING: Duration = Duration::from_millis(250);
const STEP: Duration = Duration::from_millis(50);
/// The newest replies compared, and how old one is that both have had time for.
const COMPARED: u32 = 200;
const SETTLED: Duration = Duration::from_secs(30);

/// The chats taken of one person: the last active ones.
pub(super) const MOST_CHATS: usize = 5_000;

#[derive(Default)]
pub(super) struct Log {
    /// For computers' logs, and for people's: nobody's being away holds up a computer's.
    clients: [Mutex<Option<Arc<Client>>>; 2],
    followers: Mutex<Followers>,
    compared: Mutex<HashMap<String, (Instant, Parted)>>,
    /// Chats' conversations, by computer and the log's own ID: a row names its chat alone.
    conversations: Mutex<HashMap<(String, String), Option<String>>>,
}

/// Connections that asked for the log, each with the computers it was told have something new and
/// has not asked about since. An empty name is any of them.
#[derive(Default)]
struct Followers {
    told: HashMap<u64, HashSet<String>>,
    /// Those that asked for people's logs too: an app that did not knows none.
    people: HashSet<u64>,
    /// The messages with files noted late whose rows each was sent again, by their counts.
    filed: HashMap<u64, HashSet<u64>>,
    /// A thread listens for them, one for computers and one for people.
    listening: [bool; 2],
}

/// How many replies are in one of the two alone.
type Parted = (usize, usize);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// One `log` request.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    request: String,
    frame: wire::LogRequest,
) -> Result<()> {
    let action = frame.action.unwrap_or_default();
    let known = ["computers", "chats", "page", "changes", "file", "delete"];
    anyhow::ensure!(known.contains(&action.as_str()), "Unknown log action");
    let args = frame.args;
    follow(shared, connection, &action, &args)?;
    let asked = action.clone();
    spawn_request(
        shared,
        connection,
        (action == "delete").then(|| Lane::of(device)),
        "log",
        request,
        action,
        move |shared| answer(shared, connection, &asked, args),
    )
}

fn answer(shared: &Shared, connection: u64, action: &str, args: wire::LogArgs) -> Result<Value> {
    let worker = args.worker.clone().unwrap_or_default();
    let chat = || args.chat.clone().context("Missing chat");
    let value = match action {
        "computers" => serde_json::to_value(computers(shared, args.people)?),
        "chats" => {
            let asked = rpc::ChatLogChats {
                worker: worker.clone(),
                after: args.after,
                limit: args.limit.map(|limit| limit as usize),
            };
            let listed: rpc::LogChats = call(shared, is_shared(&worker), &asked)?;
            serde_json::to_value(wire::LogChats {
                chats: chats(shared, &worker, listed.chats),
                more: listed.more,
            })
        }
        "page" => {
            let asked = rpc::ChatLogPage {
                worker: worker.clone(),
                chat: chat()?,
                before: args.before.map(u64::cast_signed),
                limit: args.limit.map(|limit| limit as usize),
            };
            let page: rpc::LogPage = call(shared, is_shared(&worker), &asked)?;
            if let Some(missing) = args.missing {
                tell_missing(&asked, missing, &page);
            }
            serde_json::to_value(wire::LogPage {
                rows: rows(shared, &worker, page.rows),
                more: page.more,
                at: place(page.at),
            })
        }
        "changes" => {
            let asked = rpc::ChatLogChanges {
                worker: worker.clone(),
                after: given(args.at.context("Missing place")?),
                open: args.open,
            };
            let mut changes: rpc::LogChanges = call(shared, is_shared(&worker), &asked)?;
            if !changes.behind && !changes.anew {
                filed(shared, connection, &asked, &mut changes.rows);
            }
            serde_json::to_value(wire::LogChanges {
                behind: changes.behind,
                anew: changes.anew,
                rows: rows(shared, &worker, changes.rows),
                chats: chats(shared, &worker, changes.chats),
                gone: changes.gone,
                at: changes.at.map(place),
                more: changes.more,
                earlier: changes.earlier,
            })
        }
        "file" => {
            let asked = rpc::ChatLogFile {
                chat: args.chat.filter(|_| is_shared(&worker)),
                worker: worker.clone(),
                hash: args.hash.context("Missing file")?,
                offset: args.offset.unwrap_or_default(),
            };
            let part: rpc::LogFilePart = call(shared, is_shared(&worker), &asked)?;
            serde_json::to_value(wire::LogFilePart { data: part.data })
        }
        "delete" => return delete(shared, &worker, &chat()?),
        _ => bail!("Unknown log action"),
    };
    Ok(value?)
}

/// Says that an app missed rows between those it had, and reads the chat again; and whether this
/// page of it lacks some too, so that the log does. Counts and the chat's id alone.
fn tell_missing(asked: &rpc::ChatLogPage, missing: u32, page: &rpc::LogPage) {
    let chat = &asked.chat;
    if asked.before.is_none() {
        eprintln!("Message log: an app missed {missing} rows of chat {chat} and reads it again");
    }
    // A copy with more to come may have a part of a move.
    let lacks = lacking(page, asked.before);
    if lacks > 0 && page.at.seen <= page.at.rev {
        eprintln!("Message log: the log itself lacks {lacks} rows of chat {chat}");
    }
}

/// How many rows are missing between those of a page, and between it and its ends.
fn lacking(page: &rpc::LogPage, before: Option<i64>) -> i64 {
    let mut last = (!page.more).then_some(0);
    let places = page.rows.iter().filter_map(|row| row.n).chain(before);
    let lacks = places.filter_map(|n| last.replace(n).map(|last| (n - last - 1).max(0)));
    lacks.sum()
}

/// Deletes the chat everywhere, as Delete does, whether or not an agent of it is listed.
fn delete(shared: &Shared, worker: &str, chat: &str) -> Result<Value> {
    anyhow::ensure!(!is_shared(worker), "Only who shares it can delete it");
    let kept = kept(shared, worker, |kept| kept.id == chat)?.context("That chat is not kept")?;
    let conversation = kept.conversation.context("That chat has no conversation")?;
    let agent = match shared.coordinator {
        true => vendetta_protocol::worker_key(worker, &conversation).context("Unknown computer")?,
        false => conversation,
    };
    // It may take a while, and other reads go on.
    let deleted: Value = connect(shared, false)?.call_timeout(
        "delete_agent",
        json!({"agent": agent}),
        run_time(),
    )?;
    if deleted["rejected"] == true {
        let reason = deleted["reason"].as_str().unwrap_or("It was refused");
        bail!("{reason}. Nothing was deleted.");
    }
    // Its computer is off: nothing is deleted yet.
    if deleted["deletion"].is_object() {
        return Ok(json!({"deleted": false, "waits": true}));
    }
    Ok(json!({"deleted": deleted["deleted"], "message": deleted["continues"]}))
}

/// The first kept chat of `worker` that `which` takes.
fn kept(
    shared: &Shared,
    worker: &str,
    which: impl Fn(&rpc::LogChat) -> bool,
) -> Result<Option<rpc::LogChat>> {
    let mut after = None;
    let mut looked = 0;
    loop {
        let asked = rpc::ChatLogChats {
            worker: worker.into(),
            after,
            limit: None,
        };
        let listed: rpc::LogChats = call(shared, is_shared(worker), &asked)?;
        after = listed
            .chats
            .last()
            .map(|last| (last.at_ms, last.id.clone()));
        looked += listed.chats.len();
        if let Some(found) = listed.chats.into_iter().find(&which) {
            return Ok(Some(found));
        }
        if !listed.more || is_shared(worker) && looked >= MOST_CHATS {
            return Ok(None);
        }
    }
}

/// Whose logs can be read: the computers', or those of who shares with the owner.
pub(super) fn listed(shared: &Shared, people: bool) -> Result<Vec<rpc::LogComputer>> {
    let mut listed: rpc::ChatLogs = call(shared, people, &rpc::ChatLog { people })?;
    (listed.computers).retain(|computer| is_shared(&computer.worker) == people);
    Ok(listed.computers)
}

fn computers(shared: &Shared, people: bool) -> Result<wire::LogComputers> {
    let mut all = listed(shared, false)?;
    let mut partly = false;
    if people {
        match listed(shared, true) {
            Ok(mut listed) => all.append(&mut listed),
            // A worker that refuses has none; one that does not answer may.
            Err(error) => partly = !error.is::<Answered>(),
        }
    }
    let state = shared.hub.lock();
    let computers = all.into_iter().map(|computer| {
        let name = wire::shared_by(&computer.worker);
        wire::LogComputer {
            name: (name.or_else(|| state.worker_name(&computer.worker))).map(str::to_owned),
            worker: computer.worker,
            at: computer.at.map(place),
            as_of: computer.as_of_ms,
            failed: computer.failed,
            earlier: computer.earlier,
        }
    });
    Ok(wire::LogComputers {
        partly,
        computers: computers.collect(),
    })
}

fn chats(shared: &Shared, worker: &str, chats: Vec<rpc::LogChat>) -> Vec<wire::LogChat> {
    let mut known = lock(&shared.log.conversations);
    for chat in &chats {
        let named = (worker.to_owned(), chat.id.clone());
        known.insert(named, chat.conversation.clone());
    }
    drop(known);
    let own = match is_shared(worker) {
        true => shared.hub.lock().own_id().map(str::to_owned),
        false => (!worker.is_empty()).then(|| worker.to_owned()),
    };
    let chats = chats.into_iter().filter(|chat| !chat.queue_only);
    let chats = chats.map(|chat| wire::LogChat {
        fleet_key: (chat.conversation.as_ref())
            .map(|key| vendetta_protocol::reference::place_hash(key, own.as_deref())),
        id: chat.id,
        harness: chat.harness,
        project: chat.project,
        title: (chat.title).map(|title| wire::clean_title(&title, None)),
        created: chat.created_ms,
        n: chat.n.cast_unsigned(),
        ts: chat.at_ms,
        read_n: chat.read_n.cast_unsigned(),
    });
    chats.collect()
}

/// The conversation of the chat a row names. One no list has said yet is looked up once.
fn conversation(shared: &Shared, worker: &str, chat: &str) -> Option<String> {
    let named = (worker.to_owned(), chat.to_owned());
    if let Some(known) = lock(&shared.log.conversations).get(&named) {
        return known.clone();
    }
    let found = kept(shared, worker, |kept| kept.id == chat).ok()?;
    let conversation = found.and_then(|found| found.conversation);
    lock(&shared.log.conversations).insert(named, conversation.clone());
    conversation
}

fn rows(shared: &Shared, worker: &str, rows: Vec<rpc::LogRow>) -> Vec<wire::LogRow> {
    super::people::know_me(shared, &rows);
    let mut topics: HashMap<String, Option<String>> = HashMap::new();
    for row in &rows {
        if !topics.contains_key(&row.chat) {
            let topic = conversation(shared, worker, &row.chat)
                .and_then(|key| shared.hub.lock().log_topic(worker, &key));
            topics.insert(row.chat.clone(), topic);
        }
    }
    let drawn = rows.into_iter().map(|row| {
        // Let go between rows: a page of long ones takes a while to draw.
        let message = (shared.hub).log_message(&shared.hub.lock(), &topics[&row.chat], &row);
        let data = |name: &str| row.data.as_ref().map(|data| data[name].clone());
        let text = |name: &str| data(name).and_then(|text| text.as_str().map(str::to_owned));
        let name = match row.kind.as_str() {
            "tool" | "question" | "approval" => Some(row.text.clone()),
            // The call's own row names the tool.
            "decision" => row.about.is_none().then(|| row.text.clone()),
            "notice" => text("what"),
            _ => None,
        };
        wire::LogRow {
            source: row.source,
            decision: (data("allowed").and_then(|allowed| allowed.as_bool()))
                .filter(|_| row.kind == "decision")
                .map(|allowed| wire::LogDecision {
                    call: text("call"),
                    allowed,
                    by: text("by").unwrap_or_default(),
                }),
            line: text("line"),
            message,
            name,
            failed: data("failed").and_then(|failed| failed.as_bool()),
            chat: row.chat,
            key: row.key.cast_unsigned(),
            n: row.n.map(i64::cast_unsigned),
            rev: row.rev.cast_unsigned(),
            kind: row.kind,
            state: row.state,
            why: row.why,
            about: row.about.map(i64::cast_unsigned),
            request: row.request,
            ts: row.at_ms,
            erased: row.erased,
            files: (row.files.into_iter())
                .map(|file| wire::LogFile {
                    hash: file.hash,
                    size: file.size.cast_unsigned(),
                    mime: file.media_type,
                })
                .collect(),
        }
    });
    drawn.collect()
}

/// Adds to `rows` those of the open chats whose files were noted after they may have been sent, as a
/// video's that was converted first: nothing of the row itself changed.
fn filed(
    shared: &Shared,
    connection: u64,
    asked: &rpc::ChatLogChanges,
    rows: &mut Vec<rpc::LogRow>,
) {
    // Let go before the state is locked: who holds that takes this.
    let noted = shared.hub.media().noted();
    for (count, noted) in noted {
        let sent = lock(&shared.log.followers);
        if (sent.filed.get(&connection)).is_some_and(|sent| sent.contains(&count)) {
            continue;
        }
        drop(sent);
        let row = shared.hub.lock().row_of_noted(&noted);
        let Some((log, said_ms)) =
            row.filter(|(log, _)| log.worker == asked.worker && asked.open.contains(&log.chat))
        else {
            continue;
        };
        let Ok(row) = noted_row(shared, log, said_ms, &noted.of) else {
            continue;
        };
        // One that is not here yet comes with its files.
        if let Some(row) = row
            && rows
                .iter()
                .all(|known| (&known.chat, known.key) != (&row.chat, row.key))
        {
            rows.push(row);
        }
        let mut followers = lock(&shared.log.followers);
        if followers.told.contains_key(&connection) {
            followers.filed.entry(connection).or_default().insert(count);
        }
    }
}

fn noted_row(
    shared: &Shared,
    log: wire::ChatInLog,
    said_ms: i64,
    of: &FilesOf,
) -> Result<Option<rpc::LogRow>> {
    let people = is_shared(&log.worker);
    let last: rpc::OneLogRow = call(
        shared,
        people,
        &rpc::ChatLogRow {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
            key: None,
            until_ms: Some(said_ms),
        },
    )?;
    let Some(n) = last.row.and_then(|row| row.n) else {
        return Ok(None);
    };
    // Others may have been said at the same time.
    let page: rpc::LogPage = call(
        shared,
        people,
        &rpc::ChatLogPage {
            worker: log.worker,
            chat: log.chat,
            before: Some(n + 1),
            limit: Some(10),
        },
    )?;
    let is_it = |row: &rpc::LogRow| match of {
        FilesOf::Reply(anchor) => log_anchor(row).as_ref() == Some(anchor),
        FilesOf::Sent(name) => sent_as(row) == Some(name),
    };
    Ok(page.rows.into_iter().rev().find(is_it))
}

fn place(place: rpc::LogPlace) -> wire::LogPlace {
    let before = place
        .before
        .into_iter()
        .map(|(epoch, until)| wire::LogEpoch {
            epoch,
            until: until.cast_unsigned(),
        });
    wire::LogPlace {
        epoch: place.epoch,
        rev: place.rev.cast_unsigned(),
        seen: place.seen.cast_unsigned(),
        before: before.collect(),
    }
}

fn given(place: wire::LogPlace) -> rpc::LogPlace {
    let before = place.before.into_iter();
    rpc::LogPlace {
        epoch: place.epoch,
        rev: place.rev.cast_signed(),
        seen: place.seen.cast_signed(),
        before: before
            .map(|before| (before.epoch, before.until.cast_signed()))
            .collect(),
    }
}

/// Connects for computers' logs, or for people's.
pub(super) fn connect(shared: &Shared, people: bool) -> Result<Client> {
    let name = if people { PEOPLES } else { NAME };
    deadline::by(Instant::now() + CALL_TIMEOUT, || {
        Client::connect(&shared.control, name)
    })
}

/// Asks on the connection for computers' logs, or that for people's, made anew once it closed.
pub(super) fn call<R: vendetta_protocol::rpc::Request>(
    shared: &Shared,
    people: bool,
    asked: &R,
) -> Result<R::Reply> {
    let client = {
        let mut held = lock(&shared.log.clients[usize::from(people)]);
        match &*held {
            Some(client) if !client.closed() && !client.behind() => client.clone(),
            _ => held.insert(Arc::new(connect(shared, people)?)).clone(),
        }
    };
    client.request_timeout(asked, CALL_TIMEOUT)
}

/// `connection` asked for the log: it is told of what is new from now on, once for each time it
/// asks. Who lists the computers hears where each stands.
fn follow(shared: &Arc<Shared>, connection: u64, action: &str, args: &wire::LogArgs) -> Result<()> {
    let mut followers = lock(&shared.log.followers);
    let told = followers.told.entry(connection).or_default();
    if action == "computers" {
        told.clear();
    }
    told.remove("");
    let worker = args.worker.as_deref().unwrap_or_default();
    told.remove(worker);
    if args.people || is_shared(worker) {
        followers.people.insert(connection);
    }
    let people = followers.people.contains(&connection);
    for people in [false].into_iter().chain(people.then_some(true)) {
        if !followers.listening[usize::from(people)] {
            let of = shared.clone();
            thread::Builder::new()
                .name("app-log".into())
                .spawn(move || listen(&of, people))?;
            followers.listening[usize::from(people)] = true;
        }
    }
    Ok(())
}

pub(super) fn forget(shared: &Shared, connection: u64) {
    let mut followers = lock(&shared.log.followers);
    followers.told.remove(&connection);
    followers.people.remove(&connection);
    followers.filed.remove(&connection);
}

/// Passes on which computers have something new, or which people, while a connection asks for it.
fn listen(shared: &Shared, people: bool) {
    let mut events = None;
    let mut noted = u64::MAX;
    loop {
        let files = shared.hub.media().noted();
        let new = |(count, _): &&(u64, _)| *count > noted && !people;
        for (_, files) in files.iter().filter(new) {
            let row = shared.hub.lock().row_of_noted(files);
            if let Some((log, _)) = row {
                let people = is_shared(&log.worker);
                tell(shared, people, &log.worker);
            }
        }
        noted = files.last().map_or(0, |(count, _)| *count);
        {
            let mut followers = lock(&shared.log.followers);
            let asked = match people {
                true => !followers.people.is_empty(),
                false => !followers.told.is_empty(),
            };
            if !asked || shared.stop.load(Ordering::Acquire) {
                followers.listening[usize::from(people)] = false;
                return;
            }
        }
        let client = match &events {
            Some(client) => client,
            None => {
                let subscribed = connect(shared, people).and_then(|client| {
                    client.subscribe(&[Topic::ChatLog])?;
                    Ok(client)
                });
                let Ok(client) = subscribed else {
                    thread::sleep(Duration::from_secs(5));
                    continue;
                };
                // What was new meanwhile went untold.
                tell(shared, people, "");
                events.insert(client)
            }
        };
        match client.next_event(Duration::from_secs(1)) {
            // The other thread tells of those.
            Ok(Some(Event::ChatLog { worker })) if is_shared(&worker) != people => {}
            Ok(Some(Event::ChatLog { worker })) => {
                rows_named(shared, &worker);
                tell(shared, people, &worker);
            }
            Ok(Some(_)) => tell(shared, people, ""),
            Ok(None) => {}
            Err(_) => events = None,
        }
    }
}

/// Waits a moment for the messages just sent to have the names of their rows, so an app hears those
/// before it asks for the rows.
fn rows_named(shared: &Shared, worker: &str) {
    let until = Instant::now() + vendetta_protocol::timer("ROW_NAMED", NAMING);
    let mut state = shared.hub.lock();
    while state.awaits_a_row(worker, vendetta_protocol::now_ms().cast_signed()) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || shared.stop.load(Ordering::Acquire) {
            return;
        }
        let waited = shared.hub.changed.wait_timeout(state, left.min(STEP));
        state = waited.unwrap_or_else(|poison| poison.into_inner()).0;
    }
}

/// `worker` has something new, or any of the computers, or of the `people`.
fn tell(shared: &Shared, people: bool, worker: &str) {
    let mut followers = lock(&shared.log.followers);
    let followers = &mut *followers;
    let mut state = shared.hub.lock();
    for (connection, told) in &mut followers.told {
        if people && !followers.people.contains(connection) {
            continue;
        }
        if told.insert(worker.to_owned()) {
            let worker = (!worker.is_empty()).then_some(worker);
            state.reply(*connection, wire::tagged("log", &json!({"worker": worker})));
        }
    }
    drop(state);
    shared.hub.changed.notify_all();
}

/// Compares the chats a device has just read with the log, off its thread.
pub(super) fn compare(shared: &Arc<Shared>, connection: u64, topics: impl Iterator<Item = String>) {
    for topic in topics.take(1) {
        {
            let mut compared = lock(&shared.log.compared);
            let last = compared.entry(topic.clone());
            let last = last.or_insert_with(|| (Instant::now(), (0, 0)));
            if last.0 > Instant::now() {
                continue;
            }
            last.0 = Instant::now() + COMPARE;
        }
        // A read waits for no comparison: with too much to do there is none.
        let _ = spawn_reply(shared, connection, move |shared| {
            // No log here, or not of this chat: nothing to compare.
            if let Ok(Some(parted)) = parted(shared, &topic) {
                let mut compared = lock(&shared.log.compared);
                if let Some((_, last)) = compared.get_mut(&topic)
                    && std::mem::replace(last, parted) != parted
                {
                    let (shown, logged) = parted;
                    eprintln!(
                        "Message log: chat {topic} shows {shown} replies the log lacks, and \
                         lacks {logged} the log has"
                    );
                }
            }
            Value::Null
        });
    }
}

fn parted(shared: &Shared, topic: &str) -> Result<Option<Parted>> {
    let (conversation, own) = {
        let state = shared.hub.lock();
        (state.bound_conversation(topic), state.log_worker())
    };
    let Some(conversation) = conversation else {
        return Ok(None);
    };
    let (worker, conversation) = match vendetta_protocol::worker_identity(&conversation) {
        Some((worker, conversation)) => (worker.to_owned(), conversation.to_owned()),
        None => (own, conversation),
    };
    let same = |kept: &rpc::LogChat| kept.conversation.as_ref() == Some(&conversation);
    let Some(chat) = kept(shared, &worker, same)? else {
        return Ok(None);
    };
    let page: rpc::LogPage = call(
        shared,
        is_shared(&worker),
        &rpc::ChatLogPage {
            worker,
            chat: chat.id,
            before: None,
            limit: Some(COMPARED as usize),
        },
    )?;
    let shown = shared.hub.lock().shown_replies(topic);
    let until = crate::app_devices::now_ms() - SETTLED.as_millis() as i64;
    Ok(Some(count(shown, &page, until)))
}

/// How many replies are shown alone, and logged alone, of the time both reach back to: where the log
/// has more than its `page`, that of the first reply there. Other rows may be of long before those
/// around them, as a decision noted late is. A reply's time differs a little between the two.
fn count(shown: Vec<(i64, String)>, page: &rpc::LogPage, until: i64) -> Parted {
    let logged = page.rows.iter();
    let logged = logged.filter_map(|row| Some((row.at_ms, log_anchor(row)?)));
    let logged: Vec<(i64, String)> = logged.collect();
    let oldest = shown.iter().map(|(at, _)| *at).min().unwrap_or(until);
    let reaches = match page.more {
        true => logged.first().map_or(until, |(at, _)| *at),
        false => i64::MIN,
    };
    let from = reaches.max(oldest);
    let ids = |of: &[(i64, String)]| -> BTreeSet<String> {
        of.iter().map(|(_, anchor)| anchor.clone()).collect()
    };
    let (in_chat, in_log) = (ids(&shown), ids(&logged));
    let alone = |of: Vec<(i64, String)>, others: &BTreeSet<String>| {
        let within = |at: i64| at > from && at < until;
        of.iter()
            .filter(|(at, anchor)| within(*at) && !others.contains(anchor))
            .count()
    };
    (alone(shown, &in_log), alone(logged, &in_chat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_in_one_of_the_two_alone_are_counted_where_both_reach() {
        let shown = |replies: &[(i64, &str)]| -> Vec<_> {
            let anchor = vendetta_protocol::reference::reply_anchor;
            let replies = replies.iter();
            replies.map(|(at, text)| (*at, anchor(text))).collect()
        };
        let page = |rows: &[(i64, &str, &str)], more: bool| rpc::LogPage {
            rows: (rows.iter())
                .map(|(at_ms, kind, text)| rpc::LogRow {
                    at_ms: *at_ms,
                    kind: (*kind).into(),
                    text: (*text).into(),
                    ..Default::default()
                })
                .collect(),
            more,
            ..Default::default()
        };
        let reply = |at: i64, text: &'static str| (at, "reply", text);
        let (a, b, c) = (reply(10, "a"), reply(20, "b"), reply(30, "c"));
        let all = page(&[reply(1, "old"), a, b, c, reply(99, "new")], false);
        // Before what the chat shows, and too new to be sure of.
        let same = shown(&[(10, "a"), (21, "b"), (30, "c")]);
        assert_eq!(count(same, &all, 50), (0, 0));
        let other = shown(&[(10, "a"), (25, "x"), (30, "c")]);
        assert_eq!(count(other, &all, 50), (1, 1));
        // Older than the log's page reaches, also where that begins with a notice of long before.
        let long = || shown(&[(5, "older"), (10, "a"), (20, "b"), (30, "c")]);
        assert_eq!(count(long(), &page(&[a, b, c], true), 50), (0, 0));
        let late = (3, "notice", "");
        assert_eq!(count(long(), &page(&[late, b, c], true), 50), (0, 0));
        assert_eq!(count(long(), &page(&[late, b], true), 50), (1, 0));
        // Without a reply the page says nothing of them.
        assert_eq!(count(long(), &page(&[late], true), 50), (0, 0));
    }

    #[test]
    fn a_page_that_lacks_rows_is_told_from_a_whole_one() {
        let page = |places: &[i64], more: bool| rpc::LogPage {
            rows: (places.iter())
                .map(|n| rpc::LogRow {
                    n: Some(*n),
                    ..Default::default()
                })
                .collect(),
            more,
            ..Default::default()
        };
        assert_eq!(lacking(&page(&[1, 2, 3], false), None), 0);
        assert_eq!(lacking(&page(&[7, 8], true), Some(9)), 0);
        assert_eq!(lacking(&page(&[], false), None), 0);
        // Between two, at its end, and at the chat's beginning.
        assert_eq!(lacking(&page(&[7, 10], true), Some(12)), 3);
        assert_eq!(lacking(&page(&[3], false), None), 2);
    }
}
