//! Copies the transcripts of the sandboxes' conversations out over their links, for the message
//! log this worker keeps (`vendetta_agents::agents::message_log::sandboxes`, which holds the
//! copies). A thread of its own asks one part at a time, each call bounded, and rests after it;
//! nothing is asked of a sandbox where nothing changed. An attached sandbox's own host copies its.

use super::{
    link::{Link, Links},
    projects,
    provisioner::Runtime,
    route,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io,
    ops::Deref,
    rc::Rc,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use vendetta_agents::agents::message_log::{
    self, said,
    sandboxes::{self as copies, Found, Took},
};
use vendetta_link::Backoff;
use vendetta_protocol::{Event, rpc::ui::TranscriptBytes, sandbox_identity};

/// How long one part may take: far below what the worker's heartbeat allows.
const PART: Duration = Duration::from_secs(10);
/// Without news the chats are compared this often with what is here, which asks no sandbox.
const LOOK: Duration = Duration::from_secs(60);
/// What changes together is asked for together.
const GAP: Duration = Duration::from_secs(1);
/// The most parts of one chat, and of one sandbox, before the others' turn.
const CHAT_PARTS: usize = 16;
const SANDBOX_PARTS: usize = 64;
/// The most conversations one question names: as many as it may.
const KEYS: usize = 256;
/// How long one sandbox's turn takes, but for the part it is at.
const TURN: Duration = Duration::from_secs(15);
/// The rest after a part, in times as long as it took.
const REST: u32 = 3;
const LONGEST_REST: Duration = Duration::from_secs(5);
/// The most transcripts remembered as changed: past it, every running one may have.
const MAX_CHANGED: usize = 4096;

/// What the links heard since the last look.
#[derive(Default)]
pub(super) struct Heard {
    news: Mutex<News>,
    woken: Condvar,
}

#[derive(Default)]
struct News {
    any: bool,
    /// Whose transcripts grew, by the host's keys of their processes.
    changed: BTreeSet<String>,
    /// More than it could keep.
    lost: bool,
}

impl Heard {
    pub(super) fn events(&self, events: &[Event]) {
        let mut news = self.news.lock().unwrap();
        for event in events {
            match event {
                Event::Transcript { process_key } if news.changed.len() < MAX_CHANGED => {
                    news.changed.insert(process_key.clone());
                }
                Event::Transcript { .. } => news.lost = true,
                Event::History | Event::Sandboxes => {}
                _ => continue,
            }
            news.any = true;
        }
        if news.any {
            self.woken.notify_all();
        }
    }

    fn wait(&self, time: Duration) {
        let news = self.news.lock().unwrap();
        drop(self.woken.wait_timeout_while(news, time, |news| !news.any));
    }

    fn take(&self) -> News {
        std::mem::take(&mut *self.news.lock().unwrap())
    }
}

/// Starts copying; not in a sandbox, whose host does.
pub(super) fn start(links: Arc<Links>) {
    vendetta_instance::Builder::new()
        .name("sandbox-chats".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Sandbox chats", Duration::from_secs(300));
            let app = || {
                let chats = message_log::app_chats().ok()?.into_iter();
                Some(chats.map(|chat| chat.conversation_key).collect())
            };
            let mut copier = Copier::new(move || heartbeat.beat()).with_app(Rc::new(app));
            let mut more = false;
            while !vendetta_instance::ended() {
                (copier.beat)();
                if !more {
                    links
                        .chats
                        .wait(vendetta_protocol::timer("SANDBOX_CHATS_LOOK", LOOK));
                    std::thread::sleep(vendetta_protocol::timer("SANDBOX_CHATS_GAP", GAP));
                }
                more = copier.pass(&links);
            }
        })
        .expect("sandbox chats thread");
}

/// What is known of one sandbox's link.
#[derive(Default)]
struct Side {
    /// Which of its links was asked last.
    link: usize,
    /// Its image is from before this.
    without: bool,
    backoff: Backoff,
    /// What this computer's app lists of it that it no longer lists itself, as after seven days:
    /// asked for by key, once a link. Those still to be asked for; none until the app told.
    unasked: Option<Vec<String>>,
    /// The entries it answered with, each until it lists that conversation itself again.
    older: Vec<Value>,
    /// Waits after a question about those that had no answer, apart from the copying.
    asks: Backoff,
}

pub(super) struct Copier<B: Fn()> {
    beat: B,
    sides: HashMap<String, Side>,
    /// A trouble of this computer's own, told once.
    told: Option<io::ErrorKind>,
    app: AppChats,
}

/// The conversations this computer's app lists; none while it can't say.
type AppChats = Rc<dyn Fn() -> Option<Vec<String>>>;

/// How a chat's turn ended.
enum Turn {
    /// It is all here, or none of it can be had.
    Done,
    /// It has more, after the others.
    More,
    /// No more of this sandbox for now.
    Link,
    /// No more of any: this computer has no room, or another trouble.
    Here,
}

impl<B: Fn()> Copier<B> {
    pub(super) fn new(beat: B) -> Self {
        Self {
            beat,
            sides: HashMap::new(),
            told: None,
            app: Rc::new(|| None),
        }
    }

    pub(super) fn with_app(mut self, app: AppChats) -> Self {
        self.app = app;
        self
    }

    /// Copies what is new of every linked sandbox; whether there is more to do at once.
    pub(super) fn pass(&mut self, links: &Links) -> bool {
        let news = links.chats.take();
        let all: Vec<_> = links.all();
        let mine = all.iter().filter(|link| !link.sandbox.attached);
        let mine: Vec<_> = (mine.filter_map(|link| Some((link, link.linked()?)))).collect();
        let names = mine.iter().map(|(link, _)| link.sandbox.name.clone());
        copies::linked(&names.collect());
        self.sides
            .retain(|name, _| all.iter().any(|link| link.sandbox.name == *name));
        let mut more = false;
        let app = self.app.clone();
        let app = std::cell::LazyCell::new(|| app());
        for (link, number) in mine {
            (self.beat)();
            let side = self.sides.entry(link.sandbox.name.clone()).or_default();
            let Ok(made) = projects::made(&link.sandbox.directory) else {
                continue;
            };
            // What grew while it was not linked, nobody heard.
            let anew = std::mem::replace(&mut side.link, number) != number;
            if anew {
                side.without = false;
                side.unasked = None;
                side.older.clear();
                side.asks.reset();
            }
            more |= side.ask_older(link, &app, &self.beat);
            let mut due = Vec::new();
            for (found, process) in chats(link, &made) {
                let grew = news.changed.contains(&process);
                if grew || found.is_live() && (anew || news.lost) {
                    copies::changed(&found);
                }
                if copies::is_due(&found) {
                    due.push(found);
                }
            }
            let older = side.older.iter();
            let older = older.filter_map(|entry| found(link, &made, entry));
            due.extend(older.filter(copies::is_due));
            // The next pass finds them due still.
            if side.without || !side.backoff.ready() {
                continue;
            }
            due.sort_by_key(|found| std::cmp::Reverse(found.recency()));
            match self.copy(link, &made, &due) {
                Turn::Done | Turn::Link => {}
                Turn::More => more = true,
                Turn::Here => return false,
            }
        }
        more
    }

    fn copy(&mut self, link: &Link, made: &str, due: &[Found]) -> Turn {
        let until = Instant::now() + vendetta_protocol::deadline("SANDBOX_CHATS_TURN", TURN);
        let mut parts = 0;
        let mut more = false;
        for found in due {
            if parts >= SANDBOX_PARTS || parts > 0 && Instant::now() >= until {
                return Turn::More;
            }
            match self.chat(link, made, found, &mut parts, until) {
                Turn::Done => {}
                Turn::More => more = true,
                stop => return stop,
            }
        }
        match more {
            true => Turn::More,
            false => Turn::Done,
        }
    }

    fn chat(
        &mut self,
        link: &Link,
        made: &str,
        found: &Found,
        parts: &mut usize,
        until: Instant,
    ) -> Turn {
        for at in 0..CHAT_PARTS {
            if at > 0 && Instant::now() >= until {
                break;
            }
            (self.beat)();
            let asked = match copies::ask(found) {
                Ok(Some(asked)) => asked,
                Ok(None) => return Turn::Done,
                Err(error) => return self.trouble(&error),
            };
            *parts += 1;
            let began = Instant::now();
            let params = serde_json::to_value(&asked.part).unwrap_or_default();
            let answer = link.call(
                "transcript_part",
                params,
                vendetta_protocol::deadline("SANDBOX_CHATS_PART", PART),
            );
            let rest = (began.elapsed() * REST).min(LONGEST_REST);
            let side = self.sides.entry(link.sandbox.name.clone()).or_default();
            let part: Result<TranscriptBytes> = match answer {
                Ok(answer) => serde_json::from_value(answer).map_err(Into::into),
                Err(error) => {
                    let said = error.to_string();
                    if said.starts_with("Unknown method") {
                        side.without = true;
                        return Turn::Link;
                    }
                    let sandboxes =
                        vendetta_protocol_rt::uncertain(&error) || said.starts_with("sandbox_");
                    if sandboxes || link.linked().is_none() {
                        side.backoff.failed();
                        return Turn::Link;
                    }
                    Err(error)
                }
            };
            side.backoff.reset();
            // Another of its name may have answered, once this one was removed.
            if !projects::made(&link.sandbox.directory).is_ok_and(|now| now == made) {
                return Turn::Link;
            }
            let took = part
                .and_then(|part| Ok((copies::take(found, &asked, &part)?, !part.data.is_empty())));
            let turn = match took {
                Ok((took, new)) => {
                    if new {
                        let (harness, conversation) = found.key();
                        said(harness, conversation);
                    }
                    match took {
                        Took::More => None,
                        Took::All => Some(Turn::Done),
                        Took::DiskFull => Some(Turn::Here),
                    }
                }
                Err(error) => match error.downcast_ref::<io::Error>() {
                    Some(error) => Some(self.trouble(error)),
                    // This one chat's: its words may quote it, so they are not told.
                    None => {
                        copies::left(found);
                        Some(Turn::Done)
                    }
                },
            };
            std::thread::sleep(rest);
            if let Some(turn) = turn {
                return turn;
            }
        }
        Turn::More
    }

    fn trouble(&mut self, error: &io::Error) -> Turn {
        if self.told.replace(error.kind()) != Some(error.kind()) {
            eprintln!("Sandbox chats: a transcript's copy could not be written: {error}");
        }
        Turn::Here
    }
}

/// A conversation as the sandbox lists it.
fn found(link: &Link, made: &str, entry: &Value) -> Option<Found> {
    Found::new(
        (&link.sandbox.name, made),
        key_of(entry)?,
        route::listed_as(&link.sandbox, entry).0,
        entry["title"].as_str().unwrap_or_default(),
        entry["updated_ms"].as_i64().unwrap_or_default(),
        entry["exited"] == false,
    )
}

/// The conversations the sandbox last listed, each with its process's key here.
fn chats(link: &Link, made: &str) -> Vec<(Found, String)> {
    let listed = |entry: &Value| {
        let found = found(link, made, entry)?;
        let process = entry["process_key"].as_str().unwrap_or_default();
        let process = vendetta_protocol::sandbox_key(&link.sandbox.name, process);
        Some((found, process.unwrap_or_default()))
    };
    link.with_history(|entries| entries.iter().filter_map(listed).collect())
}

impl Side {
    /// Asks for what is still to be asked for by key, one turn's time at most; whether some is left
    /// for the next.
    fn ask_older(
        &mut self,
        link: &Link,
        app: &impl Deref<Target = Option<Vec<String>>>,
        beat: &impl Fn(),
    ) -> bool {
        let listed: BTreeSet<String> = link.with_history(|entries| {
            let keys = entries.iter().filter_map(key_of);
            keys.map(str::to_owned).collect()
        });
        self.older
            .retain(|entry| key_of(entry).is_some_and(|key| !listed.contains(key)));
        if !self.asks.ready() {
            return false;
        }
        if self.unasked.is_none() {
            let of_it = |key: &String| {
                let (sandbox, inner) = sandbox_identity(key).filter(|_| copies::is_wanted(key))?;
                let is_it = sandbox == link.sandbox.name && !listed.contains(inner);
                is_it.then(|| inner.to_owned())
            };
            let app = app.as_ref();
            self.unasked = app.map(|app| app.iter().filter_map(of_it).collect());
        }
        let Some(unasked) = &mut self.unasked else {
            self.asks.failed();
            return false;
        };
        let until = Instant::now() + vendetta_protocol::deadline("SANDBOX_CHATS_TURN", TURN);
        while !unasked.is_empty() {
            if Instant::now() >= until {
                return true;
            }
            beat();
            let keys = &unasked[..unasked.len().min(KEYS)];
            let answer = link.call(
                "list_history",
                json!({"conversation_keys": keys}),
                vendetta_protocol::deadline("SANDBOX_CHATS_PART", PART),
            );
            let Some(answer) = answer.ok().filter(|answer| answer["incomplete"] != true) else {
                self.asks.failed();
                return false;
            };
            let entries = answer["entries"].as_array().into_iter().flatten();
            let asked = |entry: &&Value| {
                key_of(entry).is_some_and(|key| keys.iter().any(|asked| asked == key))
            };
            self.older.extend(entries.filter(asked).cloned());
            unasked.drain(..keys.len());
        }
        false
    }
}

fn key_of(entry: &Value) -> Option<&str> {
    entry["conversation_key"].as_str()
}

/// Tells the sandbox named `name` now from the earlier ones of its name; none for one there is not,
/// or that is attached.
pub(crate) fn todays(name: &str) -> Option<String> {
    let link = super::link::links()?.get(name)?;
    let made = || projects::made(&link.sandbox.directory).ok();
    (!link.sandbox.attached).then(made)?
}

/// Whether what the message log has of the conversation `key` is of the sandbox that has its name
/// now: not of an earlier one, nor of one attached, whose own host has it.
pub(crate) fn is_of_todays(key: &str) -> bool {
    let now = sandbox_identity(key).and_then(|(name, _)| todays(name));
    now.is_some_and(|now| copies::made(key).is_ok_and(|made| made == Some(now)))
}

/// Whether `key` is of a sandbox that is gone with all it had: no longer configured here, or
/// purged. What is left of its chats is this worker's alone.
pub(super) fn is_removed(links: &Links, key: &str) -> Result<bool> {
    let Some((name, _)) = sandbox_identity(key) else {
        return Ok(false);
    };
    let Some(link) = links.get(name) else {
        return Ok(!links.settings()?.projects.contains_key(name));
    };
    let sandbox = &link.sandbox;
    if sandbox.attached || !link.read() || sandbox.directory.try_exists()? {
        return Ok(false);
    }
    // The supervisor's last look may be from before the purge, which takes the folder last.
    if link.known().state.is_some() {
        let runtime = Runtime::for_sandbox(&links.settings()?, sandbox);
        let now = runtime.and_then(|runtime| runtime.inspect(&sandbox.container));
        return Ok(now.is_ok_and(|container| container.is_none()));
    }
    Ok(true)
}
