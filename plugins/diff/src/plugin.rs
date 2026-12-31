//! Core `Plugin` state, repository mirror refresh, polling, and turn/change helpers.

use crate::{
    LOOK, PASS, PLUGIN, cache, comments, git, pages,
    store::{State, Store},
    turn, watch, work,
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::Client;

use crate::now_ms;

/// A live agent as the listing showed it.
#[derive(Clone, Debug)]
pub(crate) struct Live {
    pub(crate) id: String,
    pub(crate) pid: u32,
    pub(crate) state: String,
    pub(crate) process_key: String,
    /// When its state last changed, by the agent's own records.
    pub(crate) updated_ms: i64,
    /// While it runs a turn: when the worker says that turn began. A new
    /// value is a new turn, signalled by its harness where it can.
    pub(crate) turn_ms: Option<i64>,
}

/// Who asks a command, as the worker found them.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Caller {
    #[serde(default)]
    pub(crate) conversation_key: Option<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) owner: bool,
    /// An agent in this sandbox: its work tree's top and branch, as the
    /// sandbox claims them and its host checked them.
    #[serde(default)]
    pub(crate) sandbox: Option<String>,
    #[serde(default)]
    pub(crate) top: Option<String>,
    #[serde(default)]
    pub(crate) branch: Option<String>,
}

impl Caller {
    /// Where the caller works. A sandbox's work tree is read from files
    /// alone: nothing runs in a container's clone.
    pub(crate) fn place(&self, cwd: &str) -> Result<git::Place> {
        if self.sandbox.is_none() {
            return git::place(Path::new(cwd));
        }
        let top = self
            .top
            .as_deref()
            .context("The sandbox did not say where its work tree is")?;
        git::place_from_files(Path::new(top), self.branch.clone())
    }
}

pub(crate) struct Plugin {
    pub(crate) client: Client,
    /// Whether the worker asked this plugin to end: a pass over many changes
    /// stops between them, as the worker kills a plugin not gone in 20 s.
    pub(crate) stopping: fn() -> bool,
    /// The longest one pass over a repo's changes runs before it yields to the
    /// main loop, which beats its heartbeat and goes on with the rest next turn.
    pub(crate) pass: Duration,
    /// The longest the changes of deleted chats are read again before the owner
    /// closes them, the git call under way included.
    pub(crate) look: Duration,
    /// Repos whose last pass yielded before reading every change: the change
    /// it goes on from.
    pub(crate) unfinished: BTreeMap<PathBuf, String>,
    pub(crate) root: PathBuf,
    pub(crate) store: Store,
    pub(crate) mirrors: HashMap<PathBuf, git::Mirror>,
    pub(crate) stamps: HashMap<PathBuf, u64>,
    pub(crate) cache: cache::Cache,
    /// What each built view holds, to read marks on it back.
    pub(crate) index: HashMap<String, crate::build::PageIndex>,
    /// Files the owner opened on a page, whose hunks it now shows.
    pub(crate) expanded: HashSet<(String, String)>,
    /// How many commits a commits page shows.
    pub(crate) more: HashMap<String, usize>,
    /// Each change's work tree as last read.
    pub(crate) snapshots: HashMap<String, Rc<work::Snapshot>>,
    /// Each agent's work tree as its latest turn began.
    pub(crate) turns: turn::Snapshots,
    /// How many files each change's This turn view last showed.
    pub(crate) turn_counts: HashMap<String, usize>,
    /// Work tree views to read again when next built: opened, or the agent's turn ended.
    pub(crate) reread: HashSet<String>,
    pub(crate) watch: watch::Watch,
    /// Pages built on request, the least recently wanted first.
    pub(crate) held: VecDeque<String>,
    pub(crate) context: pages::Context,
    pub(crate) live: HashMap<String, Live>,
    /// Ids of ended conversations, for their transcripts.
    pub(crate) archived: HashMap<String, String>,
    /// Whose the history's conversations are, and whether it is to be read again.
    pub(crate) past: BTreeMap<String, pages::Who>,
    pub(crate) history_stale: bool,
    /// Conversations the worker's journal says were deleted, none before it was
    /// first read; its generation then, and whether it is to be read again.
    pub(crate) deleted: Option<HashSet<String>>,
    pub(crate) deletions: Option<u64>,
    pub(crate) deletions_stale: bool,
    /// Changes of deleted chats whose repo could not be read: tried again at
    /// the next deletion or start, not at every turn.
    pub(crate) unread: HashSet<String>,
    /// Closing deleted chats' changes yielded to the main loop: it goes on next turn.
    pub(crate) deleting: bool,
    pub(crate) texts: comments::Texts,
    pub(crate) badge: Option<usize>,
    /// The last error said of each thing, so a lasting one is said once.
    pub(crate) said: HashMap<String, String>,
    /// Since when each change's owner may hold a message the owner sent
    /// through the worker, which marks ride in: its transcript is read for
    /// them as it is written, and at its turn's end, until [`crate::MARKS_FOR`]
    /// passes. A transcript written with no such message holds none.
    pub(crate) prompted: HashMap<String, Instant>,
    /// When each agent's current turn began: after the state it was last
    /// seen in, by its own records.
    pub(crate) turn_began: HashMap<String, i64>,
    /// Each idle agent's newest final reply, by anchor, as last read.
    pub(crate) last_final: HashMap<String, String>,
    /// When the plugin started: a turn it did not see begin began no later.
    pub(crate) started_ms: i64,
    /// Each live agent's current change as last annotated: (link, title, pull request).
    pub(crate) annotated: HashMap<String, (String, String, Option<String>)>,
}

impl Plugin {
    pub(crate) fn new(client: Client, root: PathBuf, store: Store) -> Self {
        Plugin {
            client,
            stopping: vendetta_protocol_rt::terminating,
            pass: PASS,
            look: LOOK,
            unfinished: BTreeMap::new(),
            root,
            store,
            mirrors: HashMap::new(),
            stamps: HashMap::new(),
            cache: cache::Cache::default(),
            index: HashMap::new(),
            expanded: HashSet::new(),
            more: HashMap::new(),
            snapshots: HashMap::new(),
            turns: turn::Snapshots::default(),
            turn_counts: HashMap::new(),
            reread: HashSet::new(),
            watch: watch::Watch::new(),
            held: VecDeque::new(),
            context: pages::Context::default(),
            live: HashMap::new(),
            archived: HashMap::new(),
            past: BTreeMap::new(),
            history_stale: true,
            deleted: None,
            deletions: None,
            deletions_stale: true,
            unread: HashSet::new(),
            deleting: false,
            texts: comments::Texts::default(),
            badge: None,
            said: HashMap::new(),
            prompted: HashMap::new(),
            turn_began: HashMap::new(),
            last_final: HashMap::new(),
            started_ms: now_ms(),
            annotated: HashMap::new(),
        }
    }

    pub(crate) fn store_path(&self) -> PathBuf {
        self.root.join("changes.json")
    }

    pub(crate) fn save(&self) -> Result<()> {
        self.store.save(&self.store_path())
    }

    pub(crate) fn mirror(&mut self, common: &Path) -> Result<&mut git::Mirror> {
        if !self.mirrors.contains_key(common) {
            let mirror = git::Mirror::open(&self.root.join("mirrors"), common)?;
            self.mirrors.insert(common.to_path_buf(), mirror);
        }
        Ok(self.mirrors.get_mut(common).expect("just added"))
    }

    /// The branch an unnamed base means in a repo: `origin/HEAD`'s, else
    /// `main`, else `master`.
    pub(crate) fn default_base(&mut self, common: &Path) -> Result<String> {
        let head = git::origin_head(common);
        let mirror = self.mirror(common)?;
        for candidate in head.into_iter().chain(["main".into(), "master".into()]) {
            if mirror.has_branch(&candidate)
                || mirror
                    .resolve(&format!("refs/remotes/origin/{candidate}"))
                    .is_some()
            {
                return Ok(candidate);
            }
        }
        bail!("No base branch found: name one with --base")
    }

    /// Fetches a repo into its mirror and reads its open changes again, for
    /// at most [`PASS`]: the rest wait in `unfinished` for the next turn.
    /// Whether any changed.
    pub(crate) fn refresh_repo(&mut self, common: &Path) -> Result<bool> {
        self.refresh_repo_from(common, None, None)
    }

    /// [`Self::refresh_repo`], reading change `first` before the others.
    pub(crate) fn refresh_repo_first(&mut self, common: &Path, first: &str) -> Result<bool> {
        self.refresh_repo_from(common, Some(first), None)
    }

    /// A pass that yielded, going on from the change it stopped at.
    pub(crate) fn resume_repo(&mut self, common: &Path) -> Result<bool> {
        let from = self.unfinished.get(common).cloned();
        self.refresh_repo_from(common, None, from.as_deref())
    }

    /// Learns in one call which of a fetched repo's open changes of deleted chats are
    /// on no branch any more. Where it cannot tell, each says why as it is read.
    pub(crate) fn read_loose(&mut self, common: &Path) {
        let mirror = self.mirrors.get_mut(common).expect("fetched");
        let tips: Vec<&str> = self
            .store
            .changes
            .values()
            .filter(|c| c.repo.common == common && pages::of_deleted(c, &self.context))
            .filter(|c| c.unnamed(mirror))
            .filter_map(|c| c.worked().map(|work| work.tip.as_str()))
            .collect();
        let _ = mirror.read_loose(tips.into_iter());
    }

    fn refresh_repo_from(
        &mut self,
        common: &Path,
        first: Option<&str>,
        from: Option<&str>,
    ) -> Result<bool> {
        let started = Instant::now();
        let mirror = self.mirror(common)?;
        if mirror.fetch(common)? {
            mirror.maintain();
        }
        self.cache.fetched();
        self.read_loose(common);
        let now = now_ms();
        let mut ids: Vec<String> = self
            .store
            .changes
            .values()
            .filter(|c| c.repo.common == common && c.state != State::Closed)
            .filter(|c| from.is_none_or(|from| c.id.as_str() >= from))
            .map(|c| c.id.clone())
            .collect();
        ids.sort_by_key(|id| Some(id.as_str()) != first);
        self.unfinished.remove(common);
        let mut changed = false;
        // A pair checked is kept even when nothing else changed, so a pass
        // cut short is not checked again from the start.
        let mut checked = false;
        for (n, id) in ids.into_iter().enumerate() {
            if (self.stopping)() {
                break;
            }
            if n > 0 && started.elapsed() >= self.pass {
                self.unfinished.insert(common.to_path_buf(), id);
                break;
            }
            let was = self.store.changes[&id].checked.clone();
            changed |= self.read_change(&id, now).0;
            checked |= self.store.changes[&id].checked != was;
        }
        if changed || checked {
            self.save()?;
        }
        Ok(changed)
    }

    /// Reads a change of a fetched repo again: whether anything changed, what it
    /// read before failing included, and whether it failed.
    pub(crate) fn read_change(&mut self, id: &str, now: i64) -> (bool, Result<()>) {
        let change = self.store.changes.get_mut(id).expect("a change");
        let mirror = self.mirrors.get_mut(&change.repo.common).expect("fetched");
        let deleted = self.context.deleted.contains(&change.owner);
        let (before, gone) = (change.revisions.len(), change.branch_gone);
        let read = change.refresh(mirror, deleted, now);
        let more = change.revisions.len() > before;
        let mut changed = *read
            .as_ref()
            .unwrap_or(&(more || change.branch_gone != gone));
        self.say(&format!("change {id}"), read.as_ref().err());
        // A new revision: uncommitted comments whose line it holds move onto it.
        if more {
            match self.carry(id) {
                Ok(moved) => changed |= moved,
                Err(error) => eprintln!("vendetta-diff: carrying comments of {id}: {error:#}"),
            }
        }
        (changed, read.map(|_| ()))
    }

    /// The repos with changes still open, which are watched.
    pub(crate) fn watched(&self) -> Vec<PathBuf> {
        let mut repos: Vec<PathBuf> = self
            .store
            .changes
            .values()
            .filter(|c| c.state == State::Open)
            .map(|c| c.repo.common.clone())
            .collect();
        repos.sort();
        repos.dedup();
        repos
    }

    /// Repos whose refs moved since last looked; fetched and read again.
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        for common in self.watched() {
            if (self.stopping)() {
                break;
            }
            let stamp = git::refs_stamp(&common);
            if self.stamps.get(&common) == Some(&stamp) {
                continue;
            }
            self.stamps.insert(common.clone(), stamp);
            match self.refresh_repo(&common) {
                Ok(moved) => changed |= moved,
                Err(error) => eprintln!("vendetta-diff: {}: {error:#}", common.display()),
            }
        }
        changed
    }

    pub(crate) fn recheck(&mut self) -> bool {
        let mut changed = false;
        for common in self.watched() {
            if (self.stopping)() {
                break;
            }
            match self.refresh_repo(&common) {
                Ok(moved) => changed |= moved,
                Err(error) => eprintln!("vendetta-diff: {}: {error:#}", common.display()),
            }
        }
        changed
    }

    /// Says an error of `what` once, until it changes or clears.
    pub(crate) fn say(&mut self, what: &str, error: Option<&anyhow::Error>) {
        match error {
            Some(error) => {
                let said = format!("{error:#}");
                if self.said.get(what) != Some(&said) {
                    eprintln!("vendetta-diff: {what}: {said}");
                    self.said.insert(what.to_owned(), said);
                }
            }
            None => {
                self.said.remove(what);
            }
        }
    }
}

/// Whether a commit made at `time_ms` belongs to a turn that began at
/// `began` and went idle at `ended` (0 or earlier than `began`: unknown),
/// with 2 s either side, as commit times are whole seconds.
pub(crate) fn in_turn(time_ms: i64, began: i64, ended: i64) -> bool {
    let ended = if ended >= began { ended } else { i64::MAX };
    time_ms >= began - 2_000 && time_ms <= ended.saturating_add(2_000)
}

/// A change's link, which the apps open.
pub(crate) fn change_link(id: &str) -> String {
    format!("vendetta://page/{PLUGIN}/{}", pages::change_page(id, None))
}

/// One change as `chats_git` reads it.
pub(crate) struct ChatChange<'a> {
    pub(crate) owner: &'a str,
    pub(crate) state: State,
    pub(crate) active_ms: i64,
    pub(crate) added: u32,
    pub(crate) removed: u32,
    /// Its pull request's number and state, where one is found.
    pub(crate) pr: Option<(u64, &'a str)>,
}

/// What a chat's row shows of its changes: its open change, else its most
/// recently active, with that change's totals and pull request.
pub(crate) fn chats_git(changes: &[ChatChange]) -> Value {
    let mut best: std::collections::BTreeMap<&str, &ChatChange> = std::collections::BTreeMap::new();
    for change in changes {
        let rank = |c: &ChatChange| (c.state == State::Open, c.active_ms);
        if best
            .get(change.owner)
            .is_none_or(|old| rank(change) > rank(old))
        {
            best.insert(change.owner, change);
        }
    }
    let chats: Vec<Value> = best
        .values()
        .map(|c| {
            let mut chat = json!({"owner": c.owner, "added": c.added, "removed": c.removed,
                "state": c.state.word()});
            if let Some((number, state)) = c.pr {
                chat["pr"] = json!({"number": number, "state": state});
            }
            chat
        })
        .collect();
    json!({"chats": chats})
}
