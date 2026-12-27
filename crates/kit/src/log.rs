//! The chats an app reads from the message log (docs/app-protocol.md, "The message log"): what it
//! has of each computer, what to ask next, and what to draw. An app sends what [`LogBook::asks`]
//! says as `log` requests, hands back each answer, and passes on the `log` event; it never merges
//! a row itself.
//!
//! Every row has a name (`key`) and a change number (`rev`); a later one replaces an earlier, so
//! an answer that comes twice or late changes nothing. The book follows each computer's changes
//! from one place on. A chat's rows are as of a place of their own (`at`): a chat opened late, or
//! left out of the changes while it was closed, is read again rather than patched.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use vendetta_app_wire::{
    LogArgs, LogChanges, LogChat, LogChats, LogComputers, LogPage, LogPlace, LogRow,
};

/// The most chats whose rows one `changes` brings.
const OPEN: usize = 32;
/// Rows a page asks for.
const ROWS: u32 = 50;
/// Closed chats whose rows are kept, the last ones, and how many of each, as of an open one on disk.
const CLOSED: usize = 20;
const KEPT: usize = 100;
/// Further behind a log than this many changes, its chats are read from their newest again.
const FAR: u64 = 500;
/// How long after a refusal what the app follows is asked for again: twice as long each time.
const AGAIN_MS: u32 = 2_000;
const LONGEST_MS: u32 = 300_000;

/// One `log` request to send: its answer goes to [`LogBook::answered`] by `id`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ask {
    pub id: String,
    pub action: &'static str,
    pub args: LogArgs,
}

/// What an ask is about; one of each is under way at most.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum About {
    Computers,
    Chats(String),
    Changes(String),
    Newest(String, String),
    Older(String, String),
    Delete(String, String),
}

impl About {
    /// Whether the app follows it without having been asked to, so that nobody would try again.
    fn is_followed(&self) -> bool {
        matches!(self, Self::Computers | Self::Chats(_) | Self::Changes(_))
    }

    fn worker(&self) -> Option<&str> {
        match self {
            Self::Computers => None,
            Self::Chats(worker)
            | Self::Changes(worker)
            | Self::Newest(worker, _)
            | Self::Older(worker, _)
            | Self::Delete(worker, _) => Some(worker),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Computer {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    as_of: Option<i64>,
    /// Its changes were taken up to here; none until its chats are to be listed.
    #[serde(default)]
    at: Option<LogPlace>,
    #[serde(default)]
    chats: BTreeMap<String, LogChat>,
    #[serde(default)]
    held: BTreeMap<String, Held>,
    /// The listing under way: the chats it has named, and the last one.
    #[serde(skip)]
    listing: Option<Listing>,
    /// There may be changes after `at`.
    #[serde(skip)]
    news: bool,
    /// The log asked has not come as far as this.
    #[serde(skip)]
    behind: bool,
    /// The last changes read were not all there are.
    #[serde(skip)]
    more: bool,
}

impl Computer {
    /// A listing cut short starts again: not all its chats are here.
    fn unlisted(&mut self) {
        if self.listing.take().is_some() {
            self.at = None;
        }
    }

    fn kept(&self, worker: &str, chat: &LogChat) -> Kept {
        Kept {
            worker: worker.to_owned(),
            computer: self.name.clone(),
            as_of: self.as_of,
            chat: chat.clone(),
        }
    }

    /// A chat was deleted: whether it was listed here, and whether its rows were held.
    fn remove(&mut self, chat: &str) -> (bool, bool) {
        if let Some(listing) = &mut self.listing {
            listing.named.remove(chat);
            listing.gone.insert(chat.to_owned());
        }
        let listed = self.chats.remove(chat).is_some();
        (listed, self.held.remove(chat).is_some())
    }
}

#[derive(Clone, Debug, Default)]
struct Listing {
    named: BTreeSet<String>,
    /// Deleted meanwhile: an answer under way may name them still.
    gone: BTreeSet<String>,
    after: Option<(i64, String)>,
}

/// A chat's rows: every one from the oldest here to the newest, and the waiting ones.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Held {
    rows: BTreeMap<u64, LogRow>,
    /// There are older ones.
    more: bool,
    /// They are as of here; none until read.
    #[serde(default)]
    at: Option<LogPlace>,
    /// When it was last opened, by a count; and whether it is now.
    #[serde(default)]
    opened: u64,
    #[serde(skip)]
    open: bool,
    /// The app asked for older ones.
    #[serde(skip)]
    older: bool,
}

impl Held {
    /// Lets go of all but the newest rows, which can be read again.
    fn trim(&mut self) {
        let mut places: Vec<_> = self.rows.values().filter_map(|row| row.n).collect();
        places.sort_unstable();
        if places.len() > KEPT {
            let from = places[places.len() - KEPT];
            self.rows.retain(|_, row| row.n.is_none_or(|n| n >= from));
            self.more = true;
        }
    }

    fn oldest(&self) -> Option<u64> {
        self.rows.values().filter_map(|row| row.n).min()
    }

    fn take(&mut self, row: LogRow, from: Option<u64>) {
        let known = self.rows.get(&row.key);
        if known.is_some_and(|known| known.rev > row.rev) {
            return;
        }
        // One of a page not read yet comes with that.
        if self.more && row.n.is_some_and(|n| from.is_none_or(|from| n < from)) {
            self.rows.remove(&row.key);
            return;
        }
        self.rows.insert(row.key, row);
    }
}

/// Whether `one` comes before `other`, or can't be told not to: a place names only the last of the
/// epochs before it, and what is read once too often does no harm.
fn earlier(one: &LogPlace, other: &LogPlace) -> bool {
    if one.epoch == other.epoch {
        return one.rev < other.rev;
    }
    !one.before.iter().any(|epoch| epoch.epoch == other.epoch)
}

/// How a chat stands, for what the app shows above and below its rows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stand {
    /// Its rows were read: with none it is empty.
    pub read: bool,
    /// There are older rows: [`LogBook::older`].
    pub more: bool,
    /// Newer ones than these are known of, or were seen elsewhere, and have yet to come.
    pub catching_up: bool,
    /// Its computer can't be reached: this is how it was then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<i64>,
    /// It, or what is new in it, could not be read; opening it again tries once more.
    pub failed: bool,
    /// It was deleted.
    pub gone: bool,
}

/// A kept chat in the list of all computers'.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Kept {
    pub worker: String,
    /// Its computer's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<i64>,
    #[serde(flatten)]
    pub chat: LogChat,
}

/// What an answer changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Changed {
    /// The list of chats.
    pub list: bool,
    /// Chats held here whose rows or standing changed, as `[worker, chat]`.
    pub chats: BTreeSet<(String, String)>,
    /// Chats deleted, held here or not: their files the app keeps go too.
    pub gone: BTreeSet<(String, String)>,
    /// What the app follows was refused: call [`LogBook::again`] after so long.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub again_ms: Option<u32>,
    /// What the app tells its reader in passing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub say: Option<&'static str>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LogBook {
    computers: BTreeMap<String, Computer>,
    opened: u64,
    /// The computers were listed on this connection.
    #[serde(skip)]
    listed: bool,
    #[serde(skip)]
    asked: u64,
    /// Under way, with the chats a `changes` asked for.
    #[serde(skip)]
    under_way: BTreeMap<String, (About, Vec<String>)>,
    /// Refused or lost: asked again once something says it may go better.
    #[serde(skip)]
    failed: BTreeSet<About>,
    /// How often each that is followed was refused since it was last answered.
    #[serde(skip)]
    refused: BTreeMap<About, u32>,
    #[serde(skip)]
    deleting: BTreeSet<(String, String)>,
    /// Every computer's chats were listed since the app started.
    #[serde(skip)]
    pub(crate) whole: bool,
    /// Why a part of the last listing failed.
    #[serde(skip)]
    pub(crate) unlisted: Option<String>,
}

impl LogBook {
    /// What [`LogBook::saved`] gave; an empty book for anything else.
    pub fn restored(saved: &str) -> Self {
        serde_json::from_str(saved).unwrap_or_default()
    }

    /// The book for the phone's disk: the list, and the newest rows of the chats it holds.
    pub fn saved(&self) -> String {
        let computers = self.computers.iter().map(|(worker, computer)| {
            let mut computer = computer.clone();
            computer.unlisted();
            for held in computer.held.values_mut() {
                held.trim();
            }
            (worker.clone(), computer)
        });
        serde_json::to_string(&Self {
            computers: computers.collect(),
            opened: self.opened,
            ..Self::default()
        })
        .unwrap_or_default()
    }

    /// A connection opened, to this server or another: what was under way is lost, and whatever
    /// changed meanwhile is asked for.
    pub fn connected(&mut self) {
        self.under_way.clear();
        self.failed.clear();
        self.refused.clear();
        self.deleting.clear();
        self.listed = false;
        for computer in self.computers.values_mut() {
            computer.unlisted();
            computer.news = true;
            computer.more = false;
        }
    }

    /// The `log` event: `worker` has something new, or any may have.
    pub fn told(&mut self, worker: Option<&str>) {
        match worker {
            Some(worker) if self.computers.contains_key(worker) => {
                self.failed.retain(|about| about.worker() != Some(worker));
            }
            // One not known yet, or any.
            _ => {
                self.failed.clear();
                self.listed = false;
            }
        }
        for (id, computer) in &mut self.computers {
            computer.news |= worker.is_none_or(|worker| worker == id);
        }
    }

    /// The pause after a refusal is over: what was refused is asked for again.
    pub fn again(&mut self) {
        self.failed.retain(|about| !about.is_followed());
    }

    /// Computers came or went: their standing is asked for again.
    pub fn refresh(&mut self) {
        self.unlisted = None;
        self.told(None);
    }

    /// Shows a chat: its rows are read, and followed until [`LogBook::close`].
    pub fn open(&mut self, worker: &str, chat: &str) {
        self.opened += 1;
        let opened = self.opened;
        self.failed
            .remove(&About::Newest(worker.into(), chat.into()));
        self.failed
            .remove(&About::Older(worker.into(), chat.into()));
        self.again();
        let computer = self.computers.entry(worker.into()).or_default();
        let held = computer.held.entry(chat.into()).or_default();
        (held.open, held.opened) = (true, opened);
    }

    pub fn close(&mut self, worker: &str, chat: &str) {
        if let Some(held) = self.held_mut(worker, chat) {
            held.open = false;
            held.older = false;
            held.trim();
        }
        // Older rows on their way would leave a hole above the ones it keeps.
        let above = About::Older(worker.into(), chat.into());
        self.under_way.retain(|_, (about, _)| *about != above);
        let closed = self.computers.iter().flat_map(|(worker, computer)| {
            let closed = computer.held.iter().filter(|(_, held)| !held.open);
            closed.map(move |(chat, held)| (held.opened, worker.clone(), chat.clone()))
        });
        let mut closed: Vec<_> = closed.collect();
        closed.sort_unstable();
        let let_go = closed.len().saturating_sub(CLOSED);
        for (_, worker, chat) in closed.into_iter().take(let_go) {
            if let Some(computer) = self.computers.get_mut(&worker) {
                computer.held.remove(&chat);
            }
        }
    }

    /// The app reached the top of a chat's rows.
    pub fn older(&mut self, worker: &str, chat: &str) {
        self.failed
            .remove(&About::Older(worker.into(), chat.into()));
        if let Some(held) = self.held_mut(worker, chat) {
            held.older = held.more && held.at.is_some();
        }
    }

    /// Deletes a chat everywhere. It stays in the list until the answer says it is gone.
    pub fn delete(&mut self, worker: &str, chat: &str) {
        let about = About::Delete(worker.into(), chat.into());
        self.failed.remove(&about);
        self.deleting.insert((worker.into(), chat.into()));
    }

    fn held_mut(&mut self, worker: &str, chat: &str) -> Option<&mut Held> {
        self.computers.get_mut(worker)?.held.get_mut(chat)
    }

    /// The requests to send now. Each is given once.
    pub fn asks(&mut self) -> Vec<Ask> {
        let mut wanted: Vec<(About, LogArgs, Vec<String>)> = Vec::new();
        let args = |worker: &str| LogArgs {
            worker: Some(worker.to_owned()),
            ..Default::default()
        };
        let of = |worker: &str, chat: &str| LogArgs {
            chat: Some(chat.to_owned()),
            ..args(worker)
        };
        if !self.listed {
            wanted.push((About::Computers, LogArgs::default(), Vec::new()));
        }
        for (worker, chat) in &self.deleting {
            let about = About::Delete(worker.clone(), chat.clone());
            wanted.push((about, of(worker, chat), Vec::new()));
        }
        for (worker, computer) in &self.computers {
            if let Some(listing) = &computer.listing {
                let asked = LogArgs {
                    after: listing.after.clone(),
                    ..args(worker)
                };
                wanted.push((About::Chats(worker.clone()), asked, Vec::new()));
            }
            let changes = About::Changes(worker.clone());
            let mut following = self.under_way.values().any(|(about, _)| *about == changes);
            if let Some(at) = &computer.at
                && computer.news
            {
                let mut open: Vec<_> = computer.held.iter().filter(|(_, held)| held.open).collect();
                open.sort_by_key(|(_, held)| std::cmp::Reverse(held.opened));
                let open: Vec<_> = open
                    .iter()
                    .take(OPEN)
                    .map(|(id, _)| (*id).clone())
                    .collect();
                let asked = LogArgs {
                    at: Some(at.clone()),
                    open: open.clone(),
                    ..args(worker)
                };
                wanted.push((changes, asked, open));
                following = true;
            }
            for (chat, held) in computer.held.iter().filter(|(_, held)| held.open) {
                // One that changes may bring up to date waits for them.
                let missed = |at: &LogPlace| {
                    let known = computer.at.as_ref();
                    !following && !computer.behind && known.is_some_and(|known| earlier(at, known))
                };
                if held.at.as_ref().is_none_or(missed) {
                    let asked = LogArgs {
                        limit: Some(ROWS),
                        ..of(worker, chat)
                    };
                    let about = About::Newest(worker.clone(), chat.clone());
                    wanted.push((about, asked, Vec::new()));
                } else if held.older {
                    let asked = LogArgs {
                        limit: Some(ROWS),
                        before: held.oldest(),
                        ..of(worker, chat)
                    };
                    let about = About::Older(worker.clone(), chat.clone());
                    wanted.push((about, asked, Vec::new()));
                }
            }
        }
        let mut asks = Vec::new();
        for (about, args, open) in wanted {
            let under_way = self.under_way.values().any(|(other, _)| *other == about);
            if under_way || self.failed.contains(&about) {
                continue;
            }
            self.asked += 1;
            let id = format!("log-{}", self.asked);
            let action = match &about {
                About::Computers => "computers",
                About::Chats(_) => "chats",
                About::Changes(worker) => {
                    // What is told from here on is asked for after this.
                    if let Some(computer) = self.computers.get_mut(worker) {
                        computer.news = false;
                    }
                    "changes"
                }
                About::Newest(..) | About::Older(..) => "page",
                About::Delete(..) => "delete",
            };
            self.under_way.insert(id.clone(), (about, open));
            asks.push(Ask { id, action, args });
        }
        asks
    }

    /// Whether an ask `id` is still waited for.
    pub fn waits_for(&self, id: &str) -> bool {
        self.under_way.contains_key(id)
    }

    /// Ask `id` was refused, or nothing answered it: `why`, in words; none where the connection
    /// ended, which says so itself.
    pub fn failed(&mut self, id: &str, why: Option<&str>) -> Changed {
        let mut changed = Changed::default();
        let Some((about, _)) = self.under_way.remove(id) else {
            return changed;
        };
        match &about {
            About::Newest(worker, chat) => {
                // One not in the list was deleted, or began since: the changes say which.
                if let Some(computer) = self.computers.get_mut(worker) {
                    computer.news |= !computer.chats.contains_key(chat);
                }
                changed.chats.insert((worker.clone(), chat.clone()));
            }
            About::Older(worker, chat) => {
                if let Some(held) = self.held_mut(worker, chat) {
                    held.older = false;
                }
                changed.chats.insert((worker.clone(), chat.clone()));
                changed.say = why.map(|_| "Earlier messages couldn't be read");
                return changed;
            }
            About::Delete(worker, chat) => {
                self.deleting.remove(&(worker.clone(), chat.clone()));
                return changed;
            }
            About::Changes(worker) => {
                if let Some(computer) = self.computers.get_mut(worker) {
                    computer.news = true;
                }
                changed.chats = self.open_chats(worker);
            }
            About::Computers | About::Chats(_) => {
                if let Some(why) = why {
                    self.unlisted = Some(why.to_owned());
                    changed.list = true;
                }
            }
        }
        if about.is_followed() {
            changed.chats.append(&mut self.nowhere());
            let times = self.refused.entry(about.clone()).or_default();
            changed.again_ms = Some((AGAIN_MS << (*times).min(16)).min(LONGEST_MS));
            *times += 1;
        }
        self.failed.insert(about);
        changed
    }

    fn open_chats(&self, worker: &str) -> BTreeSet<(String, String)> {
        let held = self.computers.get(worker).into_iter();
        let held = held.flat_map(|computer| &computer.held);
        held.filter(|(_, held)| held.open)
            .map(|(chat, _)| (worker.to_owned(), chat.clone()))
            .collect()
    }

    /// Open chats that were refused: what is learnt of the list may say why.
    fn nowhere(&self) -> BTreeSet<(String, String)> {
        let open = self
            .computers
            .keys()
            .flat_map(|worker| self.open_chats(worker));
        open.filter(|(worker, chat)| {
            let newest = About::Newest(worker.clone(), chat.clone());
            self.failed.contains(&newest)
        })
        .collect()
    }

    /// Takes the answer (`value`) to ask `id`. One no longer waited for changes nothing.
    pub fn answered(&mut self, id: &str, value: &str) -> Changed {
        let Some((about, open)) = self.under_way.get(id).cloned() else {
            return Changed::default();
        };
        let taken = match &about {
            About::Computers => read(value).map(|answer| self.take_computers(answer)),
            About::Chats(worker) => read(value).map(|answer| self.take_chats(worker, answer)),
            About::Changes(worker) => {
                read(value).map(|answer| self.take_changes(worker, &open, answer))
            }
            About::Newest(worker, chat) => {
                read(value).map(|answer| self.take_page(worker, chat, answer, false))
            }
            About::Older(worker, chat) => {
                read(value).map(|answer| self.take_page(worker, chat, answer, true))
            }
            About::Delete(worker, chat) => read(value).map(|answer| {
                self.deleting.remove(&(worker.clone(), chat.clone()));
                self.take_deleted(worker, chat, answer)
            }),
        };
        match taken {
            Some(mut changed) => {
                self.under_way.remove(id);
                if self.refused.remove(&about).is_some()
                    && let About::Changes(worker) = &about
                {
                    changed.chats.append(&mut self.open_chats(worker));
                }
                if matches!(about, About::Computers | About::Chats(_)) && self.is_listed() {
                    let was = std::mem::replace(&mut self.whole, true);
                    changed.list |= self.unlisted.take().is_some() || !was;
                }
                if about.is_followed() {
                    changed.chats.append(&mut self.nowhere());
                }
                changed
            }
            None => self.failed(id, Some("The answer couldn't be read")),
        }
    }

    /// Every computer's chats are listed here.
    fn is_listed(&self) -> bool {
        let lists = |about: &About| matches!(about, About::Computers | About::Chats(_));
        self.listed
            && !self.failed.iter().any(lists)
            && self.computers.values().all(|known| known.listing.is_none())
    }

    fn take_computers(&mut self, answer: LogComputers) -> Changed {
        self.listed = true;
        let mut changed = Changed::default();
        // One the server does not have keeps what is here: another may.
        for listed in answer.computers {
            let computer = self.computers.entry(listed.worker.clone()).or_default();
            if (&computer.name, computer.as_of) != (&listed.name, listed.as_of) {
                (computer.name, computer.as_of) = (listed.name, listed.as_of);
                changed.list = true;
                for chat in computer.held.keys() {
                    changed.chats.insert((listed.worker.clone(), chat.clone()));
                }
            }
            // Followed from before its chats are listed, so none is missed. What is new of one
            // known already is asked for by itself.
            if let (None, Some(at)) = (&computer.at, listed.at) {
                computer.at = Some(at);
                computer.listing = Some(Listing::default());
                // The answer to an earlier listing says nothing of this one.
                let earlier = About::Chats(listed.worker);
                self.under_way.retain(|_, (about, _)| *about != earlier);
            }
        }
        changed
    }

    fn take_chats(&mut self, worker: &str, answer: LogChats) -> Changed {
        let Some(computer) = self.computers.get_mut(worker) else {
            return Changed::default();
        };
        let Some(listing) = &mut computer.listing else {
            return Changed::default();
        };
        let mut changed = Changed {
            list: true,
            ..Default::default()
        };
        listing.after = (answer.chats.last()).map(|last| (last.ts, last.id.clone()));
        for chat in answer.chats {
            if listing.gone.contains(&chat.id) {
                continue;
            }
            listing.named.insert(chat.id.clone());
            // Changes may have told more of it already.
            let known = computer.chats.get(&chat.id);
            if known.is_none_or(|known| known.n <= chat.n) {
                computer.chats.insert(chat.id.clone(), chat);
            }
        }
        if !answer.more || listing.after.is_none() {
            let named = std::mem::take(&mut listing.named);
            computer.listing = None;
            // Deleted where no change told of it. One not in the log yet, or that came after the
            // place the changes are taken up to, is none of those.
            let since = computer.at.as_ref();
            let before = |at: &LogPlace| since.is_some_and(|since| earlier(at, since));
            let gone = computer.held.iter().filter(|(id, held)| {
                let read = !held.rows.is_empty() && held.at.as_ref().is_none_or(before);
                !named.contains(*id) && (read || computer.chats.contains_key(*id))
            });
            let gone: Vec<_> = gone.map(|(id, _)| id.clone()).collect();
            for id in gone {
                computer.held.remove(&id);
                changed.chats.insert((worker.into(), id.clone()));
                changed.gone.insert((worker.into(), id));
            }
            computer.chats.retain(|id, _| {
                let there = named.contains(id);
                if !there {
                    changed.gone.insert((worker.into(), id.clone()));
                }
                there
            });
        }
        changed
    }

    fn take_changes(&mut self, worker: &str, open: &[String], answer: LogChanges) -> Changed {
        let mut changed = Changed::default();
        let Some(computer) = self.computers.get_mut(worker) else {
            return changed;
        };
        let was = (computer.behind, computer.more);
        (computer.behind, computer.more) = (answer.behind, answer.more);
        if was != (answer.behind, answer.more) {
            for chat in computer.held.keys() {
                changed.chats.insert((worker.into(), chat.clone()));
            }
        }
        if answer.behind {
            return changed;
        }
        // The newest its computer had, and a copy may have yet to come that far: where this one
        // stands is asked for, as with a log that is none of this place's.
        let far = |at: &LogPlace| answer.more && at.seen.saturating_sub(at.rev) > FAR;
        if answer.anew || answer.at.as_ref().is_some_and(far) {
            // What is shown stays until it is read again.
            computer.at = None;
            computer.listing = None;
            computer.more = false;
            for held in computer.held.values_mut() {
                held.at = None;
            }
            self.listed = false;
            return changed;
        }
        let Some(at) = answer.at else {
            return changed;
        };
        // Places before these rows moved any.
        let from: BTreeMap<String, Option<u64>> = (computer.held.iter())
            .map(|(id, held)| (id.clone(), held.oldest()))
            .collect();
        for row in answer.rows {
            if let Some(held) = computer.held.get_mut(&row.chat)
                && held.at.is_some()
            {
                changed.chats.insert((worker.into(), row.chat.clone()));
                let from = from.get(&row.chat).copied().flatten();
                held.take(row, from);
            }
        }
        for id in open {
            if let Some(held) = computer.held.get_mut(id)
                // One read before what this follows on lacks what lies between.
                && held.at.as_ref().is_some_and(|read| {
                    let since = computer.at.as_ref();
                    since.is_some_and(|since| !earlier(read, since)) && earlier(read, &at)
                })
            {
                held.at = Some(at.clone());
            }
        }
        changed.list = !answer.chats.is_empty() || !answer.gone.is_empty();
        for chat in answer.chats {
            if let Some(listing) = &mut computer.listing {
                listing.gone.remove(&chat.id);
                listing.named.insert(chat.id.clone());
            }
            computer.chats.insert(chat.id.clone(), chat);
        }
        for id in answer.gone {
            if computer.remove(&id).1 {
                changed.chats.insert((worker.into(), id.clone()));
            }
            changed.gone.insert((worker.into(), id));
        }
        computer.at = Some(at);
        computer.news |= answer.more;
        changed
    }

    fn take_page(&mut self, worker: &str, chat: &str, answer: LogPage, older: bool) -> Changed {
        if !older {
            // One asked for from the oldest row of before leaves a hole.
            let above = About::Older(worker.into(), chat.into());
            self.under_way.retain(|_, (about, _)| *about != above);
        }
        let Some(computer) = self.computers.get_mut(worker) else {
            return Changed::default();
        };
        // Which of the two is ahead, the changes say: reading the page again might never.
        computer.news |= (computer.at.as_ref()).is_some_and(|known| earlier(&answer.at, known));
        let Some(held) = computer.held.get_mut(chat) else {
            return Changed::default();
        };
        if older {
            held.older = false;
            // Read again from its newest meanwhile.
            if held.at.is_none() {
                return Changed::default();
            }
            held.more = false;
            // Rows that moved since it was read, or yet to come from there, may be missing: all is
            // read again.
            if (held.at.as_ref()).is_some_and(|at| earlier(&answer.at, at)) {
                let told_apart = (held.at.as_ref()).is_some_and(|at| !earlier(at, &answer.at));
                held.at = told_apart.then_some(answer.at);
            }
        } else {
            *held = Held {
                at: Some(answer.at),
                opened: held.opened,
                open: held.open,
                ..Default::default()
            };
        }
        for row in answer.rows {
            held.take(row, None);
        }
        held.more = answer.more;
        Changed {
            chats: BTreeSet::from([(worker.into(), chat.into())]),
            ..Default::default()
        }
    }

    fn take_deleted(&mut self, worker: &str, chat: &str, answer: Deleted) -> Changed {
        let mut changed = Changed::default();
        if answer.deleted
            && let Some(computer) = self.computers.get_mut(worker)
        {
            let (listed, held) = computer.remove(chat);
            changed.list = listed;
            changed.gone.insert((worker.into(), chat.into()));
            if held {
                changed.chats.insert((worker.into(), chat.into()));
            }
        }
        changed
    }

    /// Every kept chat of every computer, the last active first.
    pub fn kept(&self) -> Vec<Kept> {
        let kept = self.computers.iter().flat_map(|(worker, computer)| {
            let chats = computer.chats.values();
            chats.map(|chat| computer.kept(worker, chat))
        });
        let mut kept: Vec<_> = kept.collect();
        kept.sort_by(|one, other| {
            let order = |kept: &Kept| (kept.chat.ts, kept.chat.id.clone());
            order(other).cmp(&order(one))
        });
        kept
    }

    /// A chat of the list.
    pub fn chat(&self, worker: &str, chat: &str) -> Option<Kept> {
        let computer = self.computers.get(worker)?;
        Some(computer.kept(worker, computer.chats.get(chat)?))
    }

    /// A computer's name.
    pub fn computer(&self, worker: &str) -> Option<&str> {
        self.computers.get(worker)?.name.as_deref()
    }

    /// A chat's rows, oldest first: by their place, then those still waiting for one.
    pub fn rows(&self, worker: &str, chat: &str) -> Vec<&LogRow> {
        let held = self.computers.get(worker);
        let held = held.and_then(|computer| computer.held.get(chat));
        let mut rows: Vec<_> = held
            .into_iter()
            .flat_map(|held| held.rows.values())
            .collect();
        rows.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
        rows
    }

    /// When a chat's oldest and newest rows here were said.
    pub fn span(&self, worker: &str, chat: &str) -> Option<(i64, i64)> {
        let held = self.computers.get(worker)?.held.get(chat)?;
        let times = held.rows.values().map(|row| row.ts);
        times.clone().min().zip(times.max())
    }

    /// Whether the list has every chat its computer has now, not only those it had when it was
    /// kept: none if that can't be known.
    fn knows_all(&self, worker: &str, computer: &Computer) -> Option<bool> {
        let followed = [
            About::Computers,
            About::Chats(worker.into()),
            About::Changes(worker.into()),
        ];
        let mut under_way = self.under_way.values();
        let refused = followed
            .iter()
            .any(|about| self.refused.contains_key(about));
        if refused || computer.as_of.is_some() {
            return None;
        }
        if under_way.any(|(about, _)| followed.contains(about)) {
            return Some(false);
        }
        let read = self.listed && computer.at.is_some() && computer.listing.is_none();
        (read && !computer.news && !computer.behind && !computer.more).then_some(true)
    }

    pub fn stand(&self, worker: &str, chat: &str) -> Stand {
        let Some(computer) = self.computers.get(worker) else {
            return Stand::default();
        };
        let Some(held) = computer.held.get(chat) else {
            return Stand {
                gone: computer.at.is_some() && !computer.chats.contains_key(chat),
                ..Default::default()
            };
        };
        let newest = About::Newest(worker.into(), chat.into());
        // Opened at its address and refused: deleted, if it is not among all there are.
        let refused = self.failed.contains(&newest);
        let nowhere = refused && held.rows.is_empty() && !computer.chats.contains_key(chat);
        if nowhere && let Some(gone) = self.knows_all(worker, computer) {
            return Stand {
                gone,
                ..Default::default()
            };
        }
        let known = computer.at.as_ref();
        let missed = |at: &LogPlace| known.is_some_and(|known| earlier(at, known));
        Stand {
            read: held.at.is_some() || !held.rows.is_empty(),
            more: held.more,
            catching_up: computer.behind || computer.more || held.at.as_ref().is_none_or(missed),
            as_of: computer.as_of,
            failed: refused || self.refused.contains_key(&About::Changes(worker.into())),
            gone: false,
        }
    }
}

/// `delete`'s answer.
#[derive(Deserialize)]
struct Deleted {
    #[serde(default)]
    deleted: bool,
}

fn read<T: serde::de::DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_str(value).ok()
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
