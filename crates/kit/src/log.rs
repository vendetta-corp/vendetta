//! The chats an app reads from the message log (docs/app-protocol.md, "The message log"): what it
//! has of each computer, what to ask next, and what to draw. An app sends what [`LogBook::asks`]
//! says as `log` requests, hands back each answer, and passes on the `log` event; it never merges
//! a row itself.
//!
//! Every row has a name (`key`) and a change number (`rev`); a later one replaces an earlier, so
//! an answer that comes twice or late changes nothing. The book follows each computer's changes
//! from one place on. A chat's rows are as of a place of their own (`at`): a chat opened late, or
//! left out of the changes while it was closed, is read again rather than patched.
//!
//! What a person shares is held like a computer's, but only while the app runs: [`LogBook::saved`]
//! leaves it out, and it goes once they share it no more.

use crate::chat::Written;
use crate::live_log::{self, Composed, Memory, Source};
use crate::models::Message;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use vendetta_app_wire::{
    ChatInLog, LOG_OF_GROUPS, LogArgs, LogChanges, LogChat, LogChats, LogComputers, LogPage,
    LogPlace, LogRow, group_of_host, shared_by,
};

/// Whether `worker` is a computer of the owner's: no person who shares chats, and no group that the
/// host keeps for this person. Those come and go, may be away for long, and end.
fn is_computer(worker: &str) -> bool {
    shared_by(worker).is_none() && group_of_host(worker).is_none()
}

/// The chats held of one person, and how often in a row their changes are asked for more.
const MOST_SHARED: usize = 5_000;
const ROUNDS: u32 = 100;
/// The most chats whose rows one `changes` brings.
const OPEN: usize = 32;
/// Rows a page asks for, and the most it may.
const ROWS: u32 = 50;
const MOST_ROWS: u64 = 200;
/// With more new rows than this in a chat, the reader's place in it is let go.
const FAR: u64 = 2_000;
/// Closed chats whose rows are kept, the last ones, and how many of each, as of an open one on disk.
const CLOSED: usize = 20;
const KEPT: usize = 100;
/// Further behind a log than this many changes, its chats are read from their newest again.
const FAR_BEHIND: u64 = 500;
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
    /// How many of its lost logs its chats were listed with.
    #[serde(default)]
    earlier: u32,
    /// There may be changes after `at`.
    #[serde(skip)]
    news: bool,
    /// They were read since the connection opened.
    #[serde(skip)]
    answered: bool,
    /// The log asked has not come as far as this.
    #[serde(skip)]
    behind: bool,
    /// The last changes read were not all there are.
    #[serde(skip)]
    more: bool,
    /// The server can't read its log.
    #[serde(skip)]
    failed: bool,
    /// How often in a row a person's changes had more to come, a log read anew for many.
    #[serde(skip)]
    rounds: u32,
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
        (listed, self.drop_held(chat))
    }

    /// Lets a chat's rows go: whether there were any to show. One that is open stays so, should it
    /// be named again.
    fn drop_held(&mut self, chat: &str) -> bool {
        let Some(held) = self.held.remove(chat) else {
            return false;
        };
        if held.open {
            let gone = Held {
                open: true,
                opened: held.opened,
                gone: true,
                ..Held::default()
            };
            self.held.insert(chat.to_owned(), gone);
        }
        !held.gone
    }

    /// Lists a chat; one that is open and was let go is read again. The one its conversation had here
    /// before is of a log that was lost: its rows stay until the listing is through.
    fn list(&mut self, chat: LogChat) {
        if chat.fleet_key.is_some() {
            let same = |known: &LogChat| known.fleet_key == chat.fleet_key && known.id != chat.id;
            self.chats.retain(|_, known| !same(known));
        }
        if let Some(held) = self.held.get_mut(&chat.id) {
            held.gone = false;
        }
        self.chats.insert(chat.id.clone(), chat);
    }

    /// The listing named all it had, and the changes since it began are taken: a chat that got
    /// something meanwhile may have been passed by. Drops what is not there: the chats held of
    /// them, and all of them.
    fn end_listing(&mut self) -> (Vec<String>, BTreeSet<String>) {
        let Some(listing) = self.listing.take() else {
            return Default::default();
        };
        // Deleted where no change told of it. One not in the log yet, or that came after the
        // place the changes are taken up to, is none of those.
        let since = self.at.as_ref();
        let before = |at: &LogPlace| since.is_some_and(|since| earlier(at, since));
        let gone = self.held.iter().filter(|(id, held)| {
            let read = !held.rows.is_empty() && held.at.as_ref().is_none_or(before);
            !listing.named.contains(*id) && (read || self.chats.contains_key(*id))
        });
        let mut shown: Vec<_> = gone.map(|(id, _)| id.clone()).collect();
        let mut gone: BTreeSet<_> = shown.iter().cloned().collect();
        self.chats.retain(|id, _| {
            let there = listing.named.contains(id);
            if !there {
                gone.insert(id.clone());
            }
            there
        });
        shown.retain(|id| self.drop_held(id));
        (shown, gone)
    }

    /// The log asked has yet to get all that its own computer was seen to have.
    fn is_partly(&self) -> bool {
        self.at.as_ref().is_some_and(is_partly)
    }
}

#[derive(Clone, Debug, Default)]
struct Listing {
    named: BTreeSet<String>,
    /// Deleted meanwhile: an answer under way may name them still.
    gone: BTreeSet<String>,
    after: Option<(i64, String)>,
    /// All were named: it ends with the changes since.
    named_all: bool,
    /// Those were asked for.
    asked: bool,
    /// How many it was told.
    taken: usize,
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
    /// The place those on their way were asked for before.
    #[serde(skip)]
    below: Option<u64>,
    /// Rows came since it was last seen whether any is missing between them. Those kept on the
    /// device may be of a version that did not look.
    #[serde(skip, default = "yes")]
    unchecked: bool,
    /// The latest place any of them was read at.
    #[serde(skip)]
    read_to: Option<LogPlace>,
    /// The places that do not follow each other, as `(before, after)`.
    #[serde(skip)]
    gaps: Vec<(u64, u64)>,
    /// It is read again for them: how many rows were missing.
    #[serde(skip)]
    missing: Option<u32>,
    /// What was here before it was read again, shown until that reaches as far up.
    #[serde(skip)]
    before: Option<Before>,
    /// It was too far behind for that: its newest rows are shown.
    #[serde(skip)]
    jumped: bool,
    /// How often it was.
    #[serde(skip)]
    jumps: u32,
    /// It is not in the log, or was deleted.
    #[serde(skip)]
    gone: bool,
    #[serde(skip)]
    live: Memory,
    /// Another one each time the rows that are shown change; 0 for none yet.
    #[serde(skip)]
    stamp: u64,
}

#[derive(Clone, Debug, Default)]
struct Before {
    rows: BTreeMap<u64, LogRow>,
    more: bool,
    /// The app asked for older ones than these.
    older: bool,
}

fn yes() -> bool {
    true
}

fn oldest(rows: &BTreeMap<u64, LogRow>) -> Option<u64> {
    rows.values().filter_map(|row| row.n).min()
}

impl Held {
    /// Lets go of all but the newest rows, which can be read again.
    fn trim(&mut self) {
        self.stamp = live_log::stamp();
        let shown = self.before.as_mut();
        let shown = shown.map(|before| (&mut before.rows, &mut before.more));
        for (rows, more) in shown.into_iter().chain([(&mut self.rows, &mut self.more)]) {
            let mut places: Vec<_> = rows.values().filter_map(|row| row.n).collect();
            places.sort_unstable();
            if places.len() > KEPT {
                let from = places[places.len() - KEPT];
                rows.retain(|_, row| row.n.is_none_or(|n| n >= from));
                *more = true;
            }
        }
    }

    fn oldest(&self) -> Option<u64> {
        oldest(&self.rows)
    }

    /// The rows that are shown.
    fn shown(&self) -> &BTreeMap<u64, LogRow> {
        self.before.as_ref().map_or(&self.rows, |of| &of.rows)
    }

    /// The places here that do not follow each other: a log has no holes.
    fn gaps(&self) -> Vec<(u64, u64)> {
        let mut places: Vec<_> = self.rows.values().filter_map(|row| row.n).collect();
        places.sort_unstable();
        let mut last = (!self.more).then_some(0);
        let mut gaps = Vec::new();
        for n in places {
            if let Some(last) = last.replace(n)
                && n != last + 1
            {
                gaps.push((last, n));
            }
        }
        gaps
    }

    /// How many rows are still to be read until these reach as far up as those before did.
    fn short_of_before(&self) -> Option<u64> {
        let before = oldest(&self.before.as_ref()?.rows)?;
        let from = self.oldest().filter(|_| self.more)?;
        (from > before).then(|| from - before)
    }

    /// Shows the rows read again once they reach as far up as those before did, all at once.
    fn swap(&mut self) {
        self.stamp = live_log::stamp();
        let newest = |rows: &BTreeMap<_, LogRow>| rows.values().filter_map(|row| row.n).max();
        let was = self.before.as_ref().and_then(|before| newest(&before.rows));
        let missed = newest(&self.rows)
            .unwrap_or(0)
            .saturating_sub(was.unwrap_or(0));
        let is_short = self.short_of_before().is_some();
        self.jumped = is_short && missed > FAR;
        self.jumps += u32::from(self.jumped);
        if (!is_short || self.jumped)
            && let Some(before) = self.before.take()
        {
            self.older = before.older && self.more && !self.jumped;
        }
    }

    fn take(&mut self, row: LogRow, from: Option<u64>) {
        let known = self.rows.get(&row.key);
        if known.is_some_and(|known| known.rev > row.rev) {
            return;
        }
        self.stamp = live_log::stamp();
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
    // Change numbers go on from one epoch to the next, and all of an earlier one's may not be read.
    let mut before = one.before.iter();
    let shared = before.find(|epoch| epoch.epoch == other.epoch);
    shared.is_none_or(|epoch| other.rev > epoch.until.min(one.rev))
}

/// Whether the log at `at` lacks changes its own computer was seen to have.
fn is_partly(at: &LogPlace) -> bool {
    at.seen > at.rev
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
    /// It was so far behind that what was shown is let go: these are its newest rows. Until the app
    /// asks for older ones, or opens or closes it. Another number each time, 0 while it is not so:
    /// it may be again while the reader still sees the last.
    pub jumped: u32,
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
    /// The list of chats, or the computers whose log can't be read.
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
    /// The computers were asked for on this connection, and nothing says to ask again.
    #[serde(skip)]
    listed: bool,
    /// The last answer did not have all who share chats.
    #[serde(skip)]
    partly: bool,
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

    /// The book for the phone's disk: the list, and the newest rows of the chats it holds, but
    /// nothing a person shares.
    pub fn saved(&self) -> String {
        let computers = self.computers.iter();
        let computers = computers.filter(|(worker, _)| shared_by(worker).is_none());
        let computers = computers.map(|(worker, computer)| {
            let mut computer = computer.clone();
            computer.unlisted();
            computer.held.retain(|_, held| !held.gone);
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
            computer.answered = false;
            // This server may have what the one before lacked.
            for held in computer
                .held
                .values_mut()
                .filter(|held| !held.gaps.is_empty())
            {
                held.gaps.clear();
                held.unchecked = true;
            }
        }
    }

    /// The connection ended: no row can come until the next one's first changes are answered.
    pub fn disconnected(&mut self) {
        for computer in self.computers.values_mut() {
            computer.answered = false;
        }
    }

    /// The `log` event: `worker` has something new, or any may have.
    pub fn told(&mut self, worker: Option<&str>) {
        let known = |worker| self.computers.get(worker).is_some_and(|of| of.at.is_some());
        match worker {
            Some(worker) if known(worker) => {
                self.failed.retain(|about| about.worker() != Some(worker));
            }
            // One not known yet, or known to have had nothing; or any.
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
        let followed = |about: &About| about.is_followed() || matches!(about, About::Older(..));
        self.failed.retain(|about| !followed(about));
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
        (held.open, held.opened, held.jumped) = (true, opened, false);
        self.mend(worker);
    }

    /// Reads those open chats of `worker` again that miss a row between others, once all that is
    /// known of is here: which ones that changed. One whose log has the same gap is not read for it
    /// again: [`LogBook::says`] says it.
    fn mend(&mut self, worker: &str) -> BTreeSet<(String, String)> {
        let mut changed = BTreeSet::new();
        // Some numbers there are of rows that a person is not shown.
        if group_of_host(worker).is_some() {
            return changed;
        }
        let Some(computer) = self.computers.get_mut(worker) else {
            return changed;
        };
        let Some(at) = &computer.at else {
            return changed;
        };
        if computer.more || computer.behind || is_partly(at) {
            return changed;
        }
        for (chat, held) in &mut computer.held {
            let stands = |read: &LogPlace| !earlier(read, at);
            let known = |read: &LogPlace| !earlier(at, read);
            let settled = held.before.is_none()
                && held.at.as_ref().is_some_and(stands)
                && held.read_to.as_ref().is_none_or(known);
            if !held.open || !held.unchecked || !settled {
                continue;
            }
            held.unchecked = false;
            let gaps = held.gaps();
            if gaps == held.gaps && held.missing.is_none() {
                continue;
            }
            held.missing = None;
            if gaps.iter().any(|gap| !held.gaps.contains(gap)) {
                let missing = gaps
                    .iter()
                    .map(|(last, n)| n.saturating_sub(last + 1).max(1));
                held.missing = Some(missing.sum::<u64>().try_into().unwrap_or(u32::MAX));
                held.at = None;
            }
            held.gaps = gaps;
            changed.insert((worker.to_owned(), chat.clone()));
        }
        changed
    }

    /// Whether the log itself lacks rows between a chat's.
    pub(crate) fn lacks(&self, worker: &str, chat: &str) -> bool {
        let held = self.computers.get(worker).and_then(|of| of.held.get(chat));
        held.is_some_and(|held| !held.gaps.is_empty() && held.missing.is_none())
    }

    pub fn close(&mut self, worker: &str, chat: &str) {
        if let Some(held) = self.held_mut(worker, chat) {
            (held.open, held.older, held.jumped) = (false, false, false);
            held.trim();
            // A gap may have been above the rows it keeps.
            held.unchecked = true;
        }
        if let Some(computer) = self.computers.get_mut(worker) {
            computer.held.retain(|_, held| held.open || !held.gone);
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
            held.jumped = false;
            match &mut held.before {
                Some(before) => before.older = before.more,
                None => held.older = held.more && held.at.is_some(),
            }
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
            let asked = LogArgs {
                people: true,
                ..Default::default()
            };
            wanted.push((About::Computers, asked, Vec::new()));
        }
        for (worker, chat) in &self.deleting {
            let about = About::Delete(worker.clone(), chat.clone());
            wanted.push((about, of(worker, chat), Vec::new()));
        }
        for (worker, computer) in &self.computers {
            if let Some(listing) = &computer.listing
                && !listing.named_all
            {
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
            for (chat, held) in &computer.held {
                if !held.open || held.gone {
                    continue;
                }
                // One that changes may bring up to date waits for them.
                let missed = |at: &LogPlace| {
                    let known = computer.at.as_ref();
                    !following && !computer.behind && known.is_some_and(|known| earlier(at, known))
                };
                if held.at.as_ref().is_none_or(missed) {
                    let asked = LogArgs {
                        limit: Some(ROWS),
                        missing: held.missing,
                        ..of(worker, chat)
                    };
                    let about = About::Newest(worker.clone(), chat.clone());
                    wanted.push((about, asked, Vec::new()));
                } else if held.older || held.before.is_some() {
                    let short = held.short_of_before().unwrap_or_default();
                    let asked = LogArgs {
                        limit: Some(short.clamp(ROWS.into(), MOST_ROWS) as u32),
                        before: held.oldest(),
                        missing: held.missing,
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
                About::Computers => {
                    // What is told from here on may be after the answer.
                    self.listed = true;
                    "computers"
                }
                About::Chats(_) => "chats",
                About::Changes(worker) => {
                    // What is told from here on is asked for after this.
                    if let Some(computer) = self.computers.get_mut(worker) {
                        computer.news = false;
                        if let Some(listing) = &mut computer.listing {
                            listing.asked = listing.named_all;
                        }
                    }
                    "changes"
                }
                About::Newest(..) => "page",
                About::Older(worker, chat) => {
                    if let Some(held) = self.held_mut(worker, chat) {
                        held.below = args.before;
                    }
                    "page"
                }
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
                    let known = computer.chats.contains_key(chat);
                    computer.news |= !known;
                    // One of those: whether its log can be read at all is said with the computers.
                    self.listed &= computer.failed || !known;
                }
                changed.chats.insert((worker.clone(), chat.clone()));
            }
            About::Older(worker, chat) => {
                changed.chats.insert((worker.clone(), chat.clone()));
                let held = self.held_mut(worker, chat);
                // The app did not ask for these: nobody else would ask again.
                if held.is_some_and(|held| {
                    held.older = false;
                    held.before.is_some()
                }) {
                    changed.again_ms = Some(self.pause(&about));
                    self.failed.insert(about);
                } else {
                    changed.say = why.map(|_| "Earlier messages couldn't be read");
                }
                return changed;
            }
            About::Delete(worker, chat) => {
                self.deleting.remove(&(worker.clone(), chat.clone()));
                return changed;
            }
            About::Changes(worker) => {
                if let Some(computer) = self.computers.get_mut(worker) {
                    computer.news = true;
                    // As above.
                    self.listed &= computer.failed;
                }
                changed.chats = self.open_chats(worker);
            }
            About::Computers | About::Chats(_) => {
                self.listed &= about != About::Computers;
                // Whose chats someone shares can't be listed says nothing of the owner's own.
                let is_own = about.worker().is_none_or(is_computer);
                if let Some(why) = why.filter(|_| is_own) {
                    self.unlisted = Some(why.to_owned());
                    changed.list = true;
                }
            }
        }
        if about.is_followed() {
            changed.chats.append(&mut self.nowhere());
            changed.again_ms = Some(self.pause(&about));
        }
        self.failed.insert(about);
        changed
    }

    /// How long until what was refused once more is asked for again.
    fn pause(&mut self, about: &About) -> u32 {
        let times = self.refused.entry(about.clone()).or_default();
        *times += 1;
        (AGAIN_MS << (*times - 1).min(16)).min(LONGEST_MS)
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
                if !matches!(about, About::Delete(..))
                    && let Some(worker) = about.worker()
                    && let Some(computer) = self.computers.get_mut(worker)
                {
                    changed.list |= std::mem::take(&mut computer.failed);
                }
                // Of a person who is away, their coming back tells.
                let unread = |(worker, of): (&String, &Computer)| {
                    of.failed && of.at.is_none() && is_computer(worker)
                };
                let partly = std::mem::take(&mut self.partly);
                if about == About::Computers && (partly || self.computers.iter().any(unread)) {
                    self.listed = false;
                    changed.again_ms = Some(self.pause(&about));
                    self.failed.insert(about.clone());
                } else if self.refused.remove(&about).is_some()
                    && let About::Changes(worker) = &about
                {
                    changed.chats.append(&mut self.open_chats(worker));
                }
                // A listing ends with the changes since it began.
                if about.is_followed() && self.is_listed() {
                    let was = std::mem::replace(&mut self.whole, true);
                    changed.list |= self.unlisted.take().is_some() || !was;
                }
                if about.is_followed() {
                    changed.chats.append(&mut self.nowhere());
                }
                if let Some(worker) = about.worker() {
                    changed.chats.append(&mut self.mend(worker));
                }
                changed
            }
            None => self.failed(id, Some("The answer couldn't be read")),
        }
    }

    /// Whether `worker` has groups alone, and whoever keeps those can't be reached.
    pub(crate) fn is_group_away(&self, worker: &str) -> bool {
        (group_of_host(worker).is_some() || worker == LOG_OF_GROUPS)
            && self.computers.get(worker).is_some_and(|of| of.failed)
    }

    /// Every computer's chats are listed here, whatever of those people share.
    fn is_listed(&self) -> bool {
        let lists = |about: &About| match about {
            About::Computers => true,
            About::Chats(worker) => is_computer(worker),
            _ => false,
        };
        let mut own = self
            .computers
            .iter()
            .filter(|(worker, _)| is_computer(worker));
        self.listed
            && !self.failed.iter().any(lists)
            && own.all(|(_, known)| known.listing.is_none())
    }

    fn take_computers(&mut self, answer: LogComputers) -> Changed {
        self.partly = answer.partly;
        let there = |worker: &str| answer.computers.iter().any(|of| of.worker == worker);
        let known = self.computers.keys();
        let ended = known.filter(|worker| !is_computer(worker) && !there(worker));
        let ended: Vec<_> = ended.filter(|_| !answer.partly).cloned().collect();
        let mut changed = Changed::default();
        for person in ended {
            self.end_share(&person, &mut changed);
        }
        // One the server does not have keeps what is here: another may. Nothing says any more that
        // it can't be read.
        for (worker, computer) in &mut self.computers {
            if !answer.computers.iter().any(|of| of.worker == *worker) {
                changed.list |= std::mem::take(&mut computer.failed);
            }
        }
        for listed in answer.computers {
            let computer = self.computers.entry(listed.worker.clone()).or_default();
            changed.list |= computer.failed != listed.failed;
            if computer.failed && !listed.failed {
                // What was refused meanwhile is read now.
                let newest =
                    |about: &About| matches!(about, About::Newest(of, _) if *of == listed.worker);
                self.failed.retain(|about| !newest(about));
            }
            computer.failed = listed.failed;
            // The changes say when it can be read again.
            computer.news |= listed.failed && computer.at.is_some();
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
                computer.earlier = listed.earlier;
                if computer.is_partly() {
                    let held = computer.held.keys();
                    let held = held.map(|chat| (listed.worker.clone(), chat.clone()));
                    changed.chats.extend(held);
                }
                // The answer to an earlier listing says nothing of this one.
                let earlier = About::Chats(listed.worker);
                self.under_way.retain(|_, (about, _)| *about != earlier);
            }
        }
        changed
    }

    /// A person shares nothing any more: all that is held of them goes, also what is on its way.
    fn end_share(&mut self, person: &str, changed: &mut Changed) {
        let is_theirs = |about: &About| about.worker() == Some(person);
        self.under_way.retain(|_, (about, _)| !is_theirs(about));
        self.failed.retain(|about| !is_theirs(about));
        self.refused.retain(|about, _| !is_theirs(about));
        let Some(mut computer) = self.computers.remove(person) else {
            return;
        };
        changed.list |= !computer.chats.is_empty();
        let chats: BTreeSet<_> = (computer.chats.keys().chain(computer.held.keys()))
            .cloned()
            .collect();
        for chat in chats {
            let named = (person.to_owned(), chat);
            if computer.remove(&named.1).1 {
                changed.chats.insert(named.clone());
            }
            changed.gone.insert(named);
        }
        // An open one says so for as long as it is.
        if !computer.held.is_empty() {
            let left = Computer {
                name: computer.name,
                held: computer.held,
                ..Computer::default()
            };
            self.computers.insert(person.to_owned(), left);
        }
    }

    fn take_chats(&mut self, worker: &str, answer: LogChats) -> Changed {
        let Some(computer) = self.computers.get_mut(worker) else {
            return Changed::default();
        };
        let Some(listing) = &mut computer.listing else {
            return Changed::default();
        };
        let changed = Changed {
            list: true,
            ..Default::default()
        };
        listing.taken += answer.chats.len();
        listing.after = (answer.chats.last()).map(|last| (last.ts, last.id.clone()));
        let mut named = Vec::new();
        for chat in answer.chats {
            // What changes told since the listing began is as new, or newer; what was known before
            // says nothing.
            if !listing.gone.contains(&chat.id) && listing.named.insert(chat.id.clone()) {
                named.push(chat);
            }
        }
        let is_full = shared_by(worker).is_some() && listing.taken >= MOST_SHARED;
        if !answer.more || listing.after.is_none() || is_full {
            listing.named_all = true;
            computer.news = true;
        }
        for chat in named {
            computer.list(chat);
        }
        changed
    }

    fn take_changes(&mut self, worker: &str, open: &[String], mut answer: LogChanges) -> Changed {
        let mut changed = Changed::default();
        let Some(computer) = self.computers.get_mut(worker) else {
            return changed;
        };
        if shared_by(worker).is_some() {
            computer.rounds += match (answer.anew, answer.more) {
                (true, _) => ROUNDS / 10,
                (_, true) => 1,
                _ => 0,
            };
            if !answer.anew && !answer.more {
                computer.rounds = 0;
            } else if computer.rounds > ROUNDS {
                // The rest comes with what is new there next.
                computer.rounds = 0;
                if answer.anew {
                    return changed;
                }
                answer.more = false;
            }
        }
        let stood = (computer.behind, computer.more, computer.is_partly());
        (computer.behind, computer.more) = (answer.behind, answer.more);
        let partly = answer.at.as_ref().map_or(stood.2, is_partly);
        if stood != (answer.behind, answer.more, partly) {
            for chat in computer.held.keys() {
                changed.chats.insert((worker.into(), chat.clone()));
            }
        }
        if answer.behind {
            return changed;
        }
        // The newest its computer had, and a copy may have yet to come that far: where this one
        // stands is asked for, as with a log that is none of this place's.
        let far = |at: &LogPlace| answer.more && at.seen.saturating_sub(at.rev) > FAR_BEHIND;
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
        if !std::mem::replace(&mut computer.answered, true) {
            // What waits in them for its row is given its time from here on, also with nothing new.
            let open = computer.held.iter().filter(|(_, held)| held.open);
            (changed.chats).extend(open.map(|(chat, _)| (worker.into(), chat.clone())));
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
                held.unchecked = true;
                // Also when the chat itself stays behind them: what lies between has yet to come.
                if (held.read_to.as_ref()).is_none_or(|read| earlier(read, &at)) {
                    held.read_to = Some(at.clone());
                }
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
            let is_known = computer.chats.contains_key(&chat.id);
            if shared_by(worker).is_some() && !is_known && computer.chats.len() >= MOST_SHARED {
                continue;
            }
            computer.list(chat);
        }
        for id in answer.gone {
            if computer.remove(&id).1 {
                changed.chats.insert((worker.into(), id.clone()));
            }
            changed.gone.insert((worker.into(), id));
        }
        computer.at = Some(at);
        computer.news |= answer.more;
        if !answer.more && computer.listing.as_ref().is_some_and(|of| of.asked) {
            changed.list = true;
            let (shown, gone) = computer.end_listing();
            let of = |id| (worker.to_owned(), id);
            changed.chats.extend(shown.into_iter().map(of));
            changed.gone.extend(gone.into_iter().map(of));
        }
        // Changes name no chat that only a lost log had.
        if computer.listing.is_none()
            && let Some(earlier) = answer.earlier
            && computer.earlier != earlier
        {
            computer.earlier = earlier;
            computer.listing = Some(Listing::default());
        }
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
        // Asked for before it was let go, it brings nothing back.
        let Some(held) = computer.held.get_mut(chat).filter(|held| !held.gone) else {
            return Changed::default();
        };
        if older {
            // Rows moved meanwhile, and the oldest here is further on than what these end at: those
            // between are in neither. They are asked for again, from there.
            let below = held.below.take();
            let oldest = held.oldest().unwrap_or(u64::MAX);
            if held.at.is_some() && below.is_some_and(|below| oldest > below) {
                return Changed::default();
            }
            held.older = false;
            // Read again from its newest meanwhile.
            if held.at.is_none() {
                return Changed::default();
            }
            let known = |read: &LogPlace| !earlier(read, &answer.at);
            if !held.read_to.as_ref().is_some_and(known) {
                held.read_to = Some(answer.at.clone());
            }
            held.more = false;
            // Rows that moved since it was read, or yet to come from there, may be missing: all is
            // read again.
            if (held.at.as_ref()).is_some_and(|at| earlier(&answer.at, at)) {
                let told_apart = (held.at.as_ref()).is_some_and(|at| !earlier(at, &answer.at));
                held.at = told_apart.then_some(answer.at);
            }
        } else {
            let here = Before {
                rows: std::mem::take(&mut held.rows),
                more: held.more,
                older: held.older,
            };
            let before = held.before.take();
            *held = Held {
                read_to: Some(answer.at.clone()),
                gaps: std::mem::take(&mut held.gaps),
                missing: held.missing,
                at: Some(answer.at),
                opened: held.opened,
                open: held.open,
                jumped: held.jumped,
                jumps: held.jumps,
                before: before.or_else(|| (!here.rows.is_empty()).then_some(here)),
                live: std::mem::take(&mut held.live),
                stamp: live_log::stamp(),
                ..Default::default()
            };
        }
        for row in answer.rows {
            held.take(row, None);
        }
        held.more = answer.more;
        held.unchecked = true;
        if held.before.is_some() {
            held.swap();
        }
        Changed {
            chats: BTreeSet::from([(worker.into(), chat.into())]),
            ..Default::default()
        }
    }

    fn take_deleted(&mut self, worker: &str, chat: &str, answer: Deleted) -> Changed {
        let mut changed = Changed {
            say: (answer.waits).then_some("It will be deleted when its computer is back"),
            ..Default::default()
        };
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

    /// The names of the computers whose log can't be read now: what is new there is not here. No
    /// person's, who may be away for long.
    pub fn unreadable(&self) -> Vec<&str> {
        let computers = self.computers.iter();
        let computers = computers.filter(|(worker, _)| is_computer(worker));
        let failed = computers.map(|(_, of)| of).filter(|of| of.failed);
        failed
            .map(|of| of.name.as_deref().unwrap_or("an unknown computer"))
            .collect()
    }

    /// A chat's rows, oldest first: by their place, then those still waiting for one.
    pub fn rows(&self, worker: &str, chat: &str) -> Vec<&LogRow> {
        let held = self.computers.get(worker);
        let held = held.and_then(|computer| computer.held.get(chat));
        let rows = held.map(Held::shown);
        let mut rows: Vec<_> = rows.into_iter().flat_map(BTreeMap::values).collect();
        rows.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
        rows
    }

    /// The row of what an app sent as `request`, in any chat of a computer.
    pub(crate) fn sent(&self, worker: &str, request: &str) -> Option<&LogRow> {
        let held = self.computers.get(worker)?.held.values();
        let mut rows = held.flat_map(|held| held.shown().values());
        rows.find(|row| row.request.as_deref() == Some(request))
    }

    /// Another one each time the rows of any chat change.
    pub(crate) fn stamp(&self) -> u64 {
        let held = self.computers.values().flat_map(|it| it.held.values());
        held.map(|held| held.stamp).max().unwrap_or(0)
    }

    /// Of `messages`, by their ids, the chat other than `log` of its computer that has the row, where
    /// `log` has not. One pass over the rows: there are thousands, and it is asked at each change.
    pub(crate) fn elsewhere(
        &self,
        log: &ChatInLog,
        messages: &[&Message],
    ) -> HashMap<String, String> {
        let mut left = HashMap::new();
        let Some(held) = self.computers.get(&log.worker).map(|it| &it.held) else {
            return left;
        };
        let mut sent: HashMap<&str, Vec<&Message>> = HashMap::new();
        let mut said: HashMap<&str, Vec<&Message>> = HashMap::new();
        for message in messages {
            if let Some(request) = &message.client_id {
                sent.entry(request).or_default().push(message);
            }
            for source in &message.sources {
                said.entry(source).or_default().push(message);
            }
        }
        fn of<'a, 'm>(
            by: &'a HashMap<&str, Vec<&'m Message>>,
            name: Option<&String>,
        ) -> &'a [&'m Message] {
            name.and_then(|name| by.get(name.as_str()))
                .map_or(&[], Vec::as_slice)
        }
        let own = held.get(&log.chat);
        let own_rows = || own.into_iter().flat_map(|own| own.shown().values());
        let here: HashSet<&str> = own_rows()
            .flat_map(|row| {
                let sent = of(&sent, row.request.as_ref());
                sent.iter().chain(of(&said, row.source.as_ref()))
            })
            .map(|message| message.id.as_str())
            .collect();
        // A reply names only its record, which the copy of a conversation has too: against a copy,
        // which has others of its records as well, the chat its server said it is of stands. It does
        // not against a conversation begun by a `/clear` the server had not seen yet.
        let sources: HashSet<&str> = own_rows().filter_map(|it| it.source.as_deref()).collect();
        let is_read = own.is_some_and(|own| own.at.is_some());
        for (chat, other) in held.iter().filter(|(chat, _)| **chat != log.chat) {
            let rows = || other.shown().values();
            let copies = std::cell::LazyCell::new(|| {
                !is_read || {
                    let mut others = rows().filter_map(|it| it.source.as_deref());
                    others.any(|source| sources.contains(source))
                }
            });
            for row in rows() {
                let said = of(&said, row.source.as_ref()).iter();
                let said = said.filter(|message| message.log_chat.is_none() || !*copies);
                for message in of(&sent, row.request.as_ref()).iter().chain(said) {
                    if !here.contains(message.id.as_str()) && !left.contains_key(&message.id) {
                        left.insert(message.id.clone(), chat.clone());
                    }
                }
            }
        }
        left
    }

    /// Draws an app's chat `topic`, which the log has as `log`: its rows, and of its `live` messages
    /// what is no row yet; with them, up to which `Topic::unnamed` holds, and what its agent writes
    /// now. `drawn` is what this made of the chat the last time.
    pub fn live(
        &mut self,
        log: &ChatInLog,
        topic: &str,
        (live, unnamed, written): (&[Message], u64, &[Written]),
        running: bool,
        now_ms: i64,
        drawn: &mut Composed,
    ) {
        let held = self.held_mut(&log.worker, &log.chat);
        let mut memory = held
            .map(|held| std::mem::take(&mut held.live))
            .unwrap_or_default();
        let computer = self.computers.get(&log.worker);
        let held = computer.and_then(|computer| computer.held.get(&log.chat));
        let none = BTreeMap::new();
        live_log::compose(
            &mut memory,
            drawn,
            &Source {
                log,
                topic,
                rows: held.map_or(&none, Held::shown),
                stamp: held.map_or(0, |held| held.stamp),
                stand: &self.stand(&log.worker, &log.chat),
                answered: computer.is_some_and(|computer| computer.answered),
                live,
                unnamed,
                written,
                running,
                now_ms,
            },
        );
        if let Some(held) = self.held_mut(&log.worker, &log.chat) {
            held.live = memory;
        }
    }

    /// When a chat's oldest and newest rows here were said.
    pub fn span(&self, worker: &str, chat: &str) -> Option<(i64, i64)> {
        let times = self.rows(worker, chat).into_iter().map(|row| row.ts);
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
        let caught_up = !computer.news && !computer.behind && !computer.more;
        (read && caught_up && !computer.failed && !computer.is_partly()).then_some(true)
    }

    pub fn stand(&self, worker: &str, chat: &str) -> Stand {
        let Some(computer) = self.computers.get(worker) else {
            return Stand::default();
        };
        let Some(held) = computer.held.get(chat).filter(|held| !held.gone) else {
            return Stand {
                // Of a person who shares nothing any more, or a group that was left, there is no place.
                gone: !computer.chats.contains_key(chat)
                    && (computer.at.is_some()
                        || !is_computer(worker) && computer.held.contains_key(chat)),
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
            more: held.before.as_ref().map_or(held.more, |before| before.more),
            catching_up: computer.behind
                || computer.more
                || computer.is_partly()
                || held.before.is_some()
                || held.at.as_ref().is_none_or(missed),
            as_of: computer.as_of,
            failed: refused || self.refused.contains_key(&About::Changes(worker.into())),
            gone: false,
            jumped: if held.jumped { held.jumps } else { 0 },
        }
    }
}

/// `delete`'s answer.
#[derive(Deserialize)]
struct Deleted {
    #[serde(default)]
    deleted: bool,
    /// Its computer is off, and it goes once that is back.
    #[serde(default)]
    waits: bool,
}

fn read<T: serde::de::DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_str(value).ok()
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
