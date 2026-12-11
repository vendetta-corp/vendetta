//! Agents' committed work as changes the owner reads and marks in the apps
//! (docs/dev/plans/diff-plugin.md): `vendetta diff` opens and keeps them,
//! the plugin follows each branch through its own mirror of the repo, and
//! publishes the Changes page, each agent's and team's, and each change at
//! each revision, built when a device opens it.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Event, Heartbeat, Topic};
use vendetta_ui_common::plugin::plugin_table;

mod build;
mod cache;
mod cli;
mod comments;
mod diff;
mod git;
mod pages;
mod store;
mod views;
mod watch;
mod work;

use pages::{Context as PageContext, Who};
use store::{Change, CommentState, State, Store};

const CALL_TIME: Duration = Duration::from_secs(30);
/// How often repos with open changes are checked for moved refs.
const POLL: Duration = Duration::from_secs(2);
/// How often every open change is read again, for its base.
const RECHECK: Duration = Duration::from_secs(60);
/// The same, while refs are watched: only for what a watch can miss.
const RECHECK_WATCHED: Duration = Duration::from_secs(15 * 60);
/// How long moved refs stay still before one fetch takes them all.
const REFS_SETTLE: Duration = Duration::from_millis(300);
/// The shortest time between two reads of agents and teams.
const SETTLE: Duration = Duration::from_millis(500);
/// Pages built on request the plugin keeps: the worker's most.
const HELD: usize = 32;
const HISTORY: usize = 60;
/// How often an open change's pull request is looked up again.
const PULLS: Duration = Duration::from_secs(600);
const PLUGIN: &str = "diff";

/// Changes: each agent's committed work as diffs you read and comment on in the apps.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `vendetta diff …` runs `vendetta-diff cli …`.
    if args.first().map(String::as_str) == Some("cli") {
        args.remove(0);
        vendetta_protocol::run_main("vendetta diff", || cli::run(args));
        return;
    }
    vendetta_protocol::run_main("vendetta-diff", run);
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// A live agent as the listing showed it.
#[derive(Clone, Debug)]
struct Live {
    id: String,
    pid: u32,
    state: String,
    process_key: String,
    /// When its state last changed, by the agent's own records.
    updated_ms: i64,
}

/// Who asks a command, as the worker found them.
#[derive(Debug, Default, Deserialize)]
struct Caller {
    #[serde(default)]
    conversation_key: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    owner: bool,
    /// An agent in this sandbox: its work tree's top and branch, as the
    /// sandbox claims them and its host checked them.
    #[serde(default)]
    sandbox: Option<String>,
    #[serde(default)]
    top: Option<String>,
    #[serde(default)]
    branch: Option<String>,
}

impl Caller {
    /// Where the caller works. A sandbox's work tree is read from files
    /// alone: nothing runs in a container's clone.
    fn place(&self, cwd: &str) -> Result<git::Place> {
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

struct Plugin {
    client: Client,
    root: PathBuf,
    store: Store,
    mirrors: HashMap<PathBuf, git::Mirror>,
    stamps: HashMap<PathBuf, u64>,
    cache: cache::Cache,
    /// What each built view holds, to read marks on it back.
    index: HashMap<String, build::PageIndex>,
    /// Files the owner opened on a page, whose hunks it now shows.
    expanded: HashSet<(String, String)>,
    /// How many commits a commits page shows.
    more: HashMap<String, usize>,
    /// Each change's work tree as last read.
    snapshots: HashMap<String, Rc<work::Snapshot>>,
    /// Work tree views to read again when next built: opened, or the agent's turn ended.
    reread: HashSet<String>,
    watch: watch::Watch,
    /// Pages built on request, the least recently wanted first.
    held: VecDeque<String>,
    context: PageContext,
    live: HashMap<String, Live>,
    /// Ids of ended conversations, for their transcripts.
    archived: HashMap<String, String>,
    texts: comments::Texts,
    badge: Option<usize>,
    /// The last error said of each thing, so a lasting one is said once.
    said: HashMap<String, String>,
    /// Since when each change's owner may hold a message the owner sent
    /// through the worker, which marks ride in: its transcript is read for
    /// them as it is written, and at its turn's end, until [`MARKS_FOR`]
    /// passes. A transcript written with no such message holds none.
    prompted: HashMap<String, Instant>,
    /// When each agent's current turn began: after the state it was last
    /// seen in, by its own records.
    turn_began: HashMap<String, i64>,
    /// Each idle agent's newest final reply, by anchor, as last read.
    last_final: HashMap<String, String>,
    /// When the plugin started: a turn it did not see begin began no later.
    started_ms: i64,
    /// Each live agent's current change as last annotated: (link, title, pull request).
    annotated: HashMap<String, (String, String, Option<String>)>,
}

/// How long after a prompt an owner's transcript is read for marks: a
/// message sent while the agent works lands in it later.
const MARKS_FOR: Duration = Duration::from_secs(10 * 60);

impl Plugin {
    fn new(client: Client, root: PathBuf, store: Store) -> Self {
        Plugin {
            client,
            root,
            store,
            mirrors: HashMap::new(),
            stamps: HashMap::new(),
            cache: cache::Cache::default(),
            index: HashMap::new(),
            expanded: HashSet::new(),
            more: HashMap::new(),
            snapshots: HashMap::new(),
            reread: HashSet::new(),
            watch: watch::Watch::new(),
            held: VecDeque::new(),
            context: PageContext::default(),
            live: HashMap::new(),
            archived: HashMap::new(),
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

    fn store_path(&self) -> PathBuf {
        self.root.join("changes.json")
    }

    fn save(&self) -> Result<()> {
        self.store.save(&self.store_path())
    }

    fn mirror(&mut self, common: &Path) -> Result<&mut git::Mirror> {
        if !self.mirrors.contains_key(common) {
            let mirror = git::Mirror::open(&self.root.join("mirrors"), common)?;
            self.mirrors.insert(common.to_path_buf(), mirror);
        }
        Ok(self.mirrors.get_mut(common).expect("just added"))
    }

    /// The branch an unnamed base means in a repo: `origin/HEAD`'s, else
    /// `main`, else `master`.
    fn default_base(&mut self, common: &Path) -> Result<String> {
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

    /// Fetches a repo into its mirror and reads its open changes again.
    /// Whether any changed.
    fn refresh_repo(&mut self, common: &Path) -> Result<bool> {
        let mirror = self.mirror(common)?;
        mirror.fetch(common)?;
        mirror.maintain();
        self.cache.fetched();
        let now = now_ms();
        let ids: Vec<String> = self
            .store
            .changes
            .values()
            .filter(|c| c.repo.common == common && c.state != State::Closed)
            .map(|c| c.id.clone())
            .collect();
        let mut changed = false;
        for id in ids {
            let mirror = self.mirrors.get_mut(common).expect("opened above");
            let change = self.store.changes.get_mut(&id).expect("listed above");
            let before = change.revisions.len();
            let refreshed = change.refresh(mirror, now);
            if let Ok(moved) = &refreshed {
                changed |= moved;
            }
            self.say(&format!("change {id}"), refreshed.as_ref().err());
            // A new revision: uncommitted comments whose line it holds move onto it.
            if self.store.changes[&id].revisions.len() > before {
                match self.carry(&id) {
                    Ok(moved) => changed |= moved,
                    Err(error) => eprintln!("vendetta-diff: carrying comments of {id}: {error:#}"),
                }
            }
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// The repos with changes still open, which are watched.
    fn watched(&self) -> Vec<PathBuf> {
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
    fn poll(&mut self) -> bool {
        let mut changed = false;
        for common in self.watched() {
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

    fn recheck(&mut self) -> bool {
        let mut changed = false;
        for common in self.watched() {
            match self.refresh_repo(&common) {
                Ok(moved) => changed |= moved,
                Err(error) => eprintln!("vendetta-diff: {}: {error:#}", common.display()),
            }
        }
        changed
    }

    /// Reads agents, ended conversations, and teams.
    fn read_context(&mut self) -> Result<()> {
        let agents = self
            .client
            .call_timeout("list_agents", json!({}), CALL_TIME)?;
        let history = self
            .client
            .call_timeout("list_history", json!({}), CALL_TIME)?;
        let teams = self.client.call_timeout("teams", json!({}), CALL_TIME)?;
        let mut people = BTreeMap::new();
        let mut archived = HashMap::new();
        for entry in history["entries"].as_array().into_iter().flatten() {
            let key = entry["conversation_key"].as_str().unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            people.insert(
                key.to_owned(),
                Who {
                    title: entry["title"].as_str().unwrap_or_default().to_owned(),
                    project: entry["project"].as_str().unwrap_or_default().to_owned(),
                },
            );
            if let Some(id) = entry["id"].as_str() {
                archived.insert(key.to_owned(), id.to_owned());
            }
        }
        let mut live = HashMap::new();
        for agent in agents["agents"].as_array().into_iter().flatten() {
            let key = agent["conversation_key"].as_str().unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            people.insert(
                key.to_owned(),
                Who {
                    title: agent["title"].as_str().unwrap_or_default().to_owned(),
                    project: agent["project"].as_str().unwrap_or_default().to_owned(),
                },
            );
            live.insert(
                key.to_owned(),
                Live {
                    id: agent["id"].as_str().unwrap_or_default().to_owned(),
                    pid: agent["pid"].as_u64().unwrap_or(0) as u32,
                    state: agent["state"].as_str().unwrap_or_default().to_owned(),
                    process_key: agent["process_key"].as_str().unwrap_or_default().to_owned(),
                    updated_ms: agent["updated_ms"].as_i64().unwrap_or(0),
                },
            );
        }
        let managers: BTreeMap<String, Vec<String>> =
            serde_json::from_value(teams["managers"].clone()).unwrap_or_default();
        let now = now_ms();
        let working = |agent: &Live| matches!(agent.state.as_str(), "running" | "starting");
        // A turn began after the state the agent was last seen in, by its own
        // records' time: never later than its first commit, however late
        // this plugin, settling its reads, saw it running.
        let since = |agent: &Live| Some(agent.updated_ms).filter(|ms| (1..=now).contains(ms));
        for (key, agent) in &live {
            let before = self.live.get(key);
            if working(agent) && !before.is_some_and(working) {
                let began = before
                    .and_then(since)
                    .or_else(|| since(agent))
                    .unwrap_or(now);
                self.turn_began.insert(key.clone(), began);
            }
        }
        self.turn_began.retain(|key, _| live.contains_key(key));
        // A turn ended: seen running, now idle; or, too quick for two reads to
        // see it run, an idle time that moved on with a new final reply. An
        // idle agent's time also moves without a turn, as when it is renamed.
        let mut ended: Vec<(String, i64)> = Vec::new();
        let seen: Vec<(String, Live)> = self
            .live
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, before) in &seen {
            let Some(after) = live.get(key).filter(|after| after.state == "idle") else {
                continue;
            };
            if working(before) {
                // Its newest reply, for telling a quick turn later.
                self.replied_since(key, after);
                ended.push((key.clone(), after.updated_ms));
            } else if before.state == "idle"
                && after.updated_ms > before.updated_ms
                && self.replied_since(key, after)
            {
                if let Some(began) = since(before) {
                    self.turn_began.insert(key.clone(), began);
                }
                ended.push((key.clone(), after.updated_ms));
            }
        }
        self.live = live;
        self.archived = archived;
        self.context.people = people;
        self.context.managers = managers;
        for (key, ended_ms) in ended {
            // Its open Uncommitted views read the work tree again.
            let pages: Vec<String> = self
                .held
                .iter()
                .filter(|page| {
                    comments::page_of(page).is_some_and(|(id, shows)| {
                        shows == comments::Shows::Work
                            && self.store.changes.get(&id).is_some_and(|c| c.owner == key)
                    })
                })
                .cloned()
                .collect();
            self.reread.extend(pages);
            // A message sent mid-turn is in its transcript by the turn's end.
            if self.prompted.remove(&key).is_some()
                && let Err(error) = self.read_comments(&key)
            {
                eprintln!("vendetta-diff: comments of {key}: {error:#}");
            }
            if let Err(error) = self.turn_ended(&key, ended_ms) {
                eprintln!("vendetta-diff: checking {key}'s branch: {error:#}");
            }
            // A pull request it may have opened this turn: its replies link the change.
            self.check_pulls(false, Some(&key));
        }
        Ok(())
    }

    /// Where an agent works. A sandbox's agent: its sandbox says, and the
    /// work tree must be inside that sandbox's clone, read from files alone;
    /// its pid is the container's, never read here.
    fn agent_place(&self, key: &str, live: &Live) -> Option<git::Place> {
        if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(key) {
            let said = self
                .client
                .call_timeout("agent_place", json!({"id": live.id}), CALL_TIME)
                .ok()?;
            let top = PathBuf::from(said["top"].as_str()?);
            let clone = vendetta_protocol::state_directory()
                .join("sandboxes")
                .join(sandbox)
                .join(sandbox);
            if !top.starts_with(&clone)
                || top
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return None;
            }
            return git::place_from_files(&top, said["branch"].as_str().map(str::to_owned)).ok();
        }
        let cwd = vendetta_protocol::process::cwd(live.pid)?;
        git::place(&cwd).ok()
    }

    /// Whether an idle agent wrote a final reply since its newest one known;
    /// the first asked of an agent only learns which is newest.
    fn replied_since(&mut self, key: &str, live: &Live) -> bool {
        let Ok(history) = self.client.call_timeout(
            "read_agent_history",
            json!({"id": live.id, "limit": 4}),
            CALL_TIME,
        ) else {
            return false;
        };
        let newest = history["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|entry| entry["owner"] != true && entry["anchor"].is_string())
            .and_then(|entry| entry["anchor"].as_str())
            .unwrap_or_default()
            .to_owned();
        let known = self.last_final.insert(key.to_owned(), newest.clone());
        known.is_some_and(|known| known != newest)
    }

    /// An agent ended its turn: its changes follow its branch; commits it
    /// made this turn on a branch none of its changes follows open one,
    /// titled as the agent is, else by the branch's first commit. Commits
    /// in none of its changes are noted on its pages.
    fn turn_ended(&mut self, key: &str, ended_ms: i64) -> Result<()> {
        let Some(live) = self.live.get(key).cloned() else {
            return Ok(());
        };
        let Some(place) = self.agent_place(key, &live) else {
            self.context.uncovered.remove(key);
            return Ok(());
        };
        let Some(branch) = place.branch.clone() else {
            return Ok(());
        };
        let stamp = git::refs_stamp(&place.common);
        if self.stamps.get(&place.common) != Some(&stamp) {
            self.refresh_repo(&place.common)?;
            self.stamps.insert(place.common.clone(), stamp);
        }
        let base = self.default_base(&place.common)?;
        if branch == base {
            self.context.uncovered.remove(key);
            return Ok(());
        }
        let mirror = self.mirror(&place.common)?;
        let Some(tip) = mirror.resolve(&format!("refs/heads/{branch}")) else {
            return Ok(());
        };
        let base_ref = [
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ]
        .into_iter()
        .find(|r| mirror.resolve(r).is_some())
        .context("No base")?;
        let fork = mirror.merge_base(&base_ref, &tip)?;
        let commits = mirror.commits(&fork, &tip)?;
        let mine = |c: &&Change| {
            c.repo.common == place.common && c.owner == key && c.state != State::Closed
        };
        let revisions = || {
            self.store
                .changes
                .values()
                .filter(mine)
                .flat_map(|c| c.revisions.iter())
        };
        let covered: HashSet<&str> = revisions()
            .flat_map(|r| r.commits.iter())
            .map(|commit| commit.sha.as_str())
            .collect();
        // A revision keeps only its newest commits: those before them are its too.
        let oldest: HashSet<&str> = revisions()
            .filter(|r| !r.whole())
            .filter_map(|r| r.commits.first())
            .map(|commit| commit.sha.as_str())
            .collect();
        let older = commits
            .iter()
            .rposition(|c| oldest.contains(c.sha.as_str()))
            .map_or(0, |at| at + 1);
        let uncovered: Vec<&git::Commit> = commits[older..]
            .iter()
            .filter(|c| !covered.contains(c.sha.as_str()))
            .collect();
        if uncovered.is_empty() {
            self.context.uncovered.remove(key);
            return Ok(());
        }
        // Committed this turn, by the agent's own records of when it began and
        // went idle, on a branch none of its changes follows: a change of its
        // own. A commit made after, by anyone, is not this turn's.
        let began = self.turn_began.get(key).copied().unwrap_or(self.started_ms);
        let this_turn = |time_ms: i64| in_turn(time_ms, began, ended_ms);
        let followed = self
            .store
            .changes
            .values()
            .filter(mine)
            .any(|c| c.branch.as_deref() == Some(branch.as_str()));
        if !followed && uncovered.iter().any(|c| this_turn(c.time_ms)) {
            // An untitled agent is listed by its project or folder: no title.
            let folder = place.top.file_name().map(|n| n.to_string_lossy());
            let title = self
                .context
                .people
                .get(key)
                .map(|who| (who.title.trim(), who.project.as_str()))
                .filter(|(title, project)| {
                    !title.is_empty() && title != project && Some(*title) != folder.as_deref()
                })
                .map(|(title, _)| title.to_owned())
                .unwrap_or_else(|| commits[0].subject.trim().to_owned());
            let title: String = title.chars().take(200).collect();
            let sandbox =
                vendetta_protocol::sandbox_identity(key).map(|(sandbox, _)| sandbox.to_owned());
            let id = self.start(
                key.to_owned(),
                &place,
                sandbox,
                base,
                Some(branch),
                None,
                title,
            )?;
            eprintln!("vendetta-diff: opened {id} for {key}");
            return Ok(());
        }
        self.context
            .uncovered
            .insert(key.to_owned(), (branch, uncovered.len()));
        Ok(())
    }

    /// Each live agent's current change, its newest active one not closed,
    /// as annotations the team updates carry: `change`, its link, and
    /// `change_title`. Only what changed is sent.
    fn annotate(&mut self) {
        let mut want: HashMap<String, (String, String, Option<String>)> = HashMap::new();
        let mut newest: HashMap<&str, i64> = HashMap::new();
        for change in self.store.changes.values() {
            if change.state == State::Closed || !self.live.contains_key(&change.owner) {
                continue;
            }
            let active = change.active_ms.max(change.created_ms);
            if newest
                .get(change.owner.as_str())
                .is_some_and(|n| *n > active)
            {
                continue;
            }
            newest.insert(&change.owner, active);
            let title = change
                .title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // A pull request URL past what an annotation holds is left out.
            let pull = change
                .pr
                .as_ref()
                .map(|pr| pr.url.clone())
                .filter(|url| url.starts_with("https://") && url.chars().count() <= 120);
            want.insert(
                change.owner.clone(),
                (
                    change_link(&change.id),
                    title.chars().take(120).collect(),
                    pull,
                ),
            );
        }
        let mut set = Vec::new();
        for (key, wanted @ (link, title, pull)) in &want {
            if self.annotated.get(key) != Some(wanted) {
                set.push(json!({"conversation_key": key, "key": "change", "value": link}));
                set.push(json!({"conversation_key": key, "key": "change_title", "value": title}));
                set.push(json!({"conversation_key": key, "key": "change_pr", "value": pull}));
            }
        }
        for key in self.annotated.keys().filter(|key| !want.contains_key(*key)) {
            for name in ["change", "change_title", "change_pr"] {
                set.push(json!({"conversation_key": key, "key": name, "value": null}));
            }
        }
        if set.is_empty() {
            return;
        }
        let sent = set.chunks(512).try_for_each(|chunk| {
            self.client
                .call_timeout("annotate_agents", json!({"set": chunk}), CALL_TIME)
                .map(drop)
        });
        self.say("annotations", sent.as_ref().err());
        if sent.is_ok() {
            self.annotated = want;
        }
    }

    /// Reads a conversation's recent transcript for the owner's marks on
    /// its changes. Whether any were new.
    fn read_comments(&mut self, key: &str) -> Result<bool> {
        if !self.store.changes.values().any(|c| c.owner == key) {
            return Ok(false);
        }
        let id = match self.live.get(key) {
            Some(live) => live.id.clone(),
            None => match self.archived.get(key) {
                Some(id) => id.clone(),
                None => return Ok(false),
            },
        };
        let history = self.client.call_timeout(
            "read_agent_history",
            json!({"id": id, "limit": HISTORY}),
            CALL_TIME,
        )?;
        let entries = history["messages"].as_array().cloned().unwrap_or_default();
        let mut added = false;
        for (i, entry) in entries.iter().enumerate() {
            if entry["owner"] != true {
                continue;
            }
            let text = entry["text"].as_str().unwrap_or_default();
            let sent = comments::parse(text);
            if sent.is_empty() {
                continue;
            }
            let message = entry["key"].as_str().unwrap_or_default().to_owned();
            let sent_ms = entry["ts_ms"].as_i64().unwrap_or(0);
            if let Some(reply) = entries[i + 1..]
                .iter()
                .find(|e| e["owner"] != true && e["response"] != true)
            {
                self.texts.replies.insert(
                    message.clone(),
                    (
                        reply["text"].as_str().unwrap_or_default().to_owned(),
                        reply["ts_ms"].as_i64().unwrap_or(0),
                    ),
                );
            }
            for mark in sent {
                self.texts
                    .notes
                    .insert((message.clone(), mark.mark), mark.note.clone());
                let Some(change_id) = comments::page_change(&mark.page) else {
                    continue;
                };
                let known = self.store.changes.get(&change_id).is_some_and(|c| {
                    c.owner == key
                        && !c
                            .comments
                            .iter()
                            .any(|old| old.message == message && old.mark == mark.mark)
                });
                if !known {
                    continue;
                }
                if let Some(comment) = self.comment_from(&mark, &message, sent_ms)? {
                    let change = self.store.changes.get_mut(&change_id).expect("found");
                    change.comments.push(comment);
                    change.active_ms = now_ms();
                    added = true;
                }
            }
        }
        if added {
            self.save()?;
        }
        Ok(added)
    }

    /// Looks up open changes' pull requests on GitHub, through the github
    /// plugin, once their branch is on the remote. Whether any changed.
    /// Looks up open changes' pull requests: each every [`PULLS`], or with
    /// `force` now; `of` an agent, only its changes with none found yet.
    fn check_pulls(&mut self, force: bool, of: Option<&str>) -> bool {
        let now = now_ms();
        let due: Vec<(String, String, String)> = self
            .store
            .changes
            .values()
            .filter(|c| c.state == State::Open)
            .filter(|c| of.is_none_or(|key| c.owner == key && c.pr.is_none()))
            .filter(|c| {
                force
                    || of.is_some()
                    || c.pr
                        .as_ref()
                        .is_none_or(|pr| now - pr.checked_ms >= PULLS.as_millis() as i64)
            })
            .filter_map(|c| {
                let base = git::web_base(c.repo.remote.as_deref()?)?;
                let repo = base.strip_prefix("https://github.com/")?.to_owned();
                let branch = c.branch.clone()?;
                let mirror = self.mirrors.get(&c.repo.common)?;
                mirror
                    .resolve(&format!("refs/remotes/origin/{branch}"))
                    .map(|_| (c.id.clone(), repo, branch))
            })
            .collect();
        let mut changed = false;
        for (id, repo, branch) in due {
            let Ok(found) = self.client.call_timeout(
                "plugin_call",
                json!({"plugin": "github", "action": "pulls", "args": {"repo": repo, "branch": branch}}),
                Duration::from_secs(15),
            ) else {
                continue;
            };
            let Some(pull) = found["pulls"].as_array().and_then(|pulls| pulls.first()) else {
                continue;
            };
            let pr = store::Pr {
                url: pull["url"].as_str().unwrap_or_default().to_owned(),
                number: pull["number"].as_u64().unwrap_or(0),
                state: pull["state"].as_str().unwrap_or_default().to_owned(),
                checked_ms: now,
            };
            let change = self.store.changes.get_mut(&id).expect("listed");
            if change
                .pr
                .as_ref()
                .is_none_or(|old| old.url != pr.url || old.state != pr.state)
            {
                changed = true;
            }
            if pr.state == "merged" && change.state == State::Open {
                change.state = State::Merged;
                change.merged = Some(store::Merged {
                    how: "pr".into(),
                    at_ms: now,
                    landed: change.latest().map_or(0, |r| r.commit_count()),
                });
                changed = true;
            }
            change.pr = Some(pr);
        }
        if changed {
            let _ = self.save();
        }
        changed
    }

    /// Builds one page.
    fn build(&mut self, page: &str) -> Result<Value> {
        self.context.now_ms = now_ms();
        if let Some(wanted) = pages::wanted(page) {
            return Ok(match wanted {
                pages::Wanted::Changes => pages::changes(&self.store.changes, &self.context),
                pages::Wanted::Agent(hash) => {
                    let key = self.key_of(&hash).context("No such agent")?;
                    pages::agent(page, &key, &self.store.changes, &self.context)
                }
                pages::Wanted::Team(hash) => {
                    let key = self.key_of(&hash).context("No such team")?;
                    pages::team(page, &key, &self.store.changes, &self.context)
                }
            });
        }
        self.build_view(page)?.context("No such page")
    }

    fn key_of(&self, hash: &str) -> Option<String> {
        self.context
            .people
            .keys()
            .chain(self.store.changes.values().map(|c| &c.owner))
            .find(|key| pages::short(key) == hash)
            .cloned()
    }

    /// A page built on request: published, the least recently wanted
    /// dropped when over the worker's bound.
    fn publish_wanted(&mut self, page: &str) -> Result<()> {
        // Opened again: a view of the work tree reads it again.
        self.reread.insert(page.to_owned());
        let built = self.build(page);
        self.reread.remove(page);
        let built = built?;
        self.held.retain(|held| held != page);
        while self.held.len() >= HELD {
            if let Some(old) = self.held.pop_front() {
                let _ = self
                    .client
                    .call_timeout("ui_remove_page", json!({"page": old}), CALL_TIME);
            }
        }
        self.client.call_timeout("ui_set_page", built, CALL_TIME)?;
        self.held.push_back(page.to_owned());
        Ok(())
    }

    /// Says an error of `what` once, until it changes or clears.
    fn say(&mut self, what: &str, error: Option<&anyhow::Error>) {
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

    /// Sets a page, saying once why the worker refused it: one page refused
    /// never ends the plugin, whose other pages and commands go on.
    fn set_page(&mut self, page: &str, built: Value) {
        let result = self.client.call_timeout("ui_set_page", built, CALL_TIME);
        self.say(&format!("page {page}"), result.as_ref().err());
    }

    /// Everything published again: the Changes page, each page held, and
    /// the nav's badge.
    fn publish(&mut self) -> Result<()> {
        self.annotate();
        match self.build(pages::CHANGES) {
            Ok(changes) => self.set_page(pages::CHANGES, changes),
            Err(error) => self.say("page changes", Some(&error)),
        }
        for page in self.held.clone() {
            match self.build(&page) {
                Ok(built) => self.set_page(&page, built),
                Err(_) => {
                    let _ = self.client.call_timeout(
                        "ui_remove_page",
                        json!({"page": page}),
                        CALL_TIME,
                    );
                    self.held.retain(|held| *held != page);
                }
            }
        }
        let badge = self
            .store
            .changes
            .values()
            .filter(|c| pages::counts(c))
            .count();
        if self.badge != Some(badge) {
            let set = self.client.call_timeout(
                "ui_set_contributions",
                json!({"contributions": pages::contributions(badge),
                    "on_demand": ["change-", "commits-", "commit-", "work-", "agent-", "team-"],
                    "fresh": ["work-"]}),
                CALL_TIME,
            );
            self.say("contributions", set.as_ref().err());
            if set.is_ok() {
                self.badge = Some(badge);
            }
        }
        Ok(())
    }

    /// A call waiting for this plugin: a page's action or a command.
    fn answer(&mut self, call: u64) -> Result<bool> {
        let taken = self
            .client
            .call_timeout("ui_take", json!({"call": call}), CALL_TIME)?;
        let action = taken["action"].as_str().unwrap_or_default().to_owned();
        let outcome = if taken["node"].is_null() && taken.get("caller").is_some() {
            let caller: Caller =
                serde_json::from_value(taken["caller"].clone()).unwrap_or_default();
            self.command(&action, &taken["args"], &caller)
        } else {
            self.action(&action, &taken)
        };
        let changed = outcome.is_ok();
        let reply = match outcome {
            Ok(result) => json!({"call": call, "result": result}),
            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
        };
        self.client.call_timeout("ui_reply", reply, CALL_TIME)?;
        Ok(changed)
    }

    /// A click on a node or contribution of this plugin's.
    fn action(&mut self, action: &str, taken: &Value) -> Result<Value> {
        match action {
            "chat_changes" => {
                let key = taken["context"]["conversation_key"]
                    .as_str()
                    .context("Open it from a chat")?;
                Ok(json!({"on": {"page": format!("agent-{}", pages::short(key))}}))
            }
            "load" | "more" => {
                let page = taken["page"].as_str().context("A page's action")?;
                self.load(page, &taken["args"], action == "more")?;
                Ok(json!({}))
            }
            other => bail!("Unknown action {other}"),
        }
    }

    /// Whether `caller` may change `change`: the owner, its agent, or one of
    /// its managers.
    fn may_change(&self, caller: &Caller, change: &Change) -> bool {
        caller.owner
            || caller.conversation_key.as_deref() == Some(change.owner.as_str())
            || caller.conversation_key.as_ref().is_some_and(|key| {
                self.context
                    .managers
                    .get(&change.owner)
                    .is_some_and(|managers| managers.contains(key))
            })
    }

    /// The change a command names, or the caller's only open one on its
    /// current branch.
    fn named(&self, args: &Value, caller: &Caller) -> Result<String> {
        if let Some(id) = args["id"].as_str() {
            ensure!(self.store.changes.contains_key(id), "No change {id}");
            return Ok(id.to_owned());
        }
        let key = caller
            .conversation_key
            .as_deref()
            .context("Name the change")?;
        let place = caller.cwd.as_deref().and_then(|cwd| caller.place(cwd).ok());
        let mine: Vec<&Change> = self
            .store
            .changes
            .values()
            .filter(|c| c.owner == key && c.state == State::Open)
            .collect();
        let on_branch: Vec<&&Change> = mine
            .iter()
            .filter(|c| {
                place.as_ref().is_some_and(|p| {
                    p.common == c.repo.common && p.branch.as_deref() == c.branch.as_deref()
                })
            })
            .collect();
        match (on_branch.as_slice(), mine.as_slice()) {
            ([one], _) => Ok(one.id.clone()),
            ([], [one]) => Ok(one.id.clone()),
            ([], []) => bail!("You have no open change: open one with `vendetta diff open TITLE`"),
            _ => bail!("You have several open changes: name one"),
        }
    }

    fn summary(&self, change: &Change) -> Value {
        let latest = change.latest();
        json!({
            "id": change.id, "title": change.title, "branch": change.branch, "base": change.base,
            "state": change.state.word(), "merged": change.merged.as_ref().map(|m| m.how.clone()),
            "branch_gone": change.branch_gone,
            "revision": latest.map(|r| r.n), "commits": latest.map_or(0, |r| r.commit_count()),
            "add": latest.map_or(0, |r| r.add), "del": latest.map_or(0, |r| r.del),
            "open_comments": change.open_comments(), "owner": change.owner,
            "link": change_link(&change.id),
        })
    }

    /// `vendetta diff …`.
    fn command(&mut self, action: &str, args: &Value, caller: &Caller) -> Result<Value> {
        match action {
            "open" => self.open(args, caller),
            "update" => {
                let id = self.named(args, caller)?;
                let common = self.store.changes[&id].repo.common.clone();
                self.refresh_repo(&common)?;
                if let Some(title) = args["title"].as_str().filter(|t| !t.trim().is_empty()) {
                    ensure!(
                        self.may_change_id(caller, &id),
                        "Only its agent, a manager of it, or the owner changes it"
                    );
                    let change = self.store.changes.get_mut(&id).expect("named");
                    change.title = title.trim().to_owned();
                    self.save()?;
                }
                Ok(self.summary(&self.store.changes[&id]))
            }
            "list" => {
                let key = caller.conversation_key.clone();
                let team = args["team"] == true;
                let all = args["all"] == true || (caller.owner && key.is_none());
                let list: Vec<Value> = self
                    .store
                    .changes
                    .values()
                    .filter(|c| {
                        all || key.as_deref() == Some(c.owner.as_str())
                            || (team
                                && key.as_ref().is_some_and(|key| {
                                    self.context
                                        .managers
                                        .get(&c.owner)
                                        .is_some_and(|m| m.contains(key))
                                }))
                    })
                    .map(|c| self.summary(c))
                    .collect();
                Ok(json!({"changes": list}))
            }
            "show" => {
                let id = self.named(args, caller)?;
                let key = self.store.changes[&id].owner.clone();
                let _ = self.read_comments(&key);
                let change = &self.store.changes[&id];
                let mut summary = self.summary(change);
                summary["revisions"] = json!(change.revisions.iter().map(|r| json!({
                    "n": r.n, "tip": r.tip, "count": r.commit_count(), "commits": r.commits.iter().map(|c| json!({"sha": c.sha, "subject": c.subject})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>());
                summary["comments"] = json!(change.comments.iter().enumerate().map(|(i, c)| json!({
                    "number": i + 1, "mark": c.mark, "revision": c.rev, "path": c.path, "side": c.side,
                    "line": c.line, "state": match c.state { CommentState::Open => "open", CommentState::Addressed => "addressed" },
                    "note": self.texts.notes.get(&(c.message.clone(), c.mark)),
                })).collect::<Vec<_>>());
                Ok(summary)
            }
            "addressed" => {
                let id = self.named(args, caller)?;
                ensure!(
                    self.may_change_id(caller, &id),
                    "Only its agent, a manager of it, or the owner changes it"
                );
                let all = args["all"] == true;
                let numbers: Vec<u64> = args["comments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .collect();
                ensure!(all || !numbers.is_empty(), "Name the comments, or all");
                let change = self.store.changes.get_mut(&id).expect("named");
                for number in &numbers {
                    ensure!(
                        (1..=change.comments.len() as u64).contains(number),
                        "No comment {number}"
                    );
                }
                let mut marked = 0;
                for (i, comment) in change.comments.iter_mut().enumerate() {
                    if all || numbers.contains(&(i as u64 + 1)) {
                        comment.state = CommentState::Addressed;
                        marked += 1;
                    }
                }
                change.active_ms = now_ms();
                self.save()?;
                Ok(json!({"id": id, "addressed": marked}))
            }
            "close" => {
                let id = self.named(args, caller)?;
                ensure!(
                    self.may_change_id(caller, &id),
                    "Only its agent, a manager of it, or the owner closes it"
                );
                let change = self.store.changes.get_mut(&id).expect("named");
                ensure!(
                    change.state != State::Merged || args["force"] == true,
                    "It is merged already"
                );
                change.state = State::Closed;
                change.closed_ms = Some(now_ms());
                change.active_ms = now_ms();
                self.save()?;
                Ok(self.summary(&self.store.changes[&id]))
            }
            "forget" => {
                ensure!(
                    caller.owner,
                    "Only the owner forgets a change, from their own shell"
                );
                let id = args["id"].as_str().context("Name the change")?.to_owned();
                let change = self
                    .store
                    .changes
                    .remove(&id)
                    .with_context(|| format!("No change {id}"))?;
                if let Ok(mirror) = self.mirror(&change.repo.common) {
                    let _ = mirror.unpin(&format!("{id}/"));
                }
                self.index
                    .retain(|page, _| comments::page_change(page).as_deref() != Some(id.as_str()));
                self.snapshots.remove(&id);
                self.save()?;
                Ok(json!({"id": id, "forgotten": true}))
            }
            other => bail!("Unknown command {other}"),
        }
    }

    fn may_change_id(&self, caller: &Caller, id: &str) -> bool {
        self.store
            .changes
            .get(id)
            .is_some_and(|change| self.may_change(caller, change))
    }

    fn open(&mut self, args: &Value, caller: &Caller) -> Result<Value> {
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty() && title.chars().count() <= 200)
            .context("Give the change a title of at most 200 characters")?
            .to_owned();
        let owner = match (caller.conversation_key.clone(), args["agent"].as_str()) {
            (_, Some(agent)) if caller.owner => agent.to_owned(),
            (Some(key), None) => key,
            (_, Some(_)) => bail!("An agent opens changes for itself"),
            (None, None) => bail!("Run it from the agent's own shell, or name --agent"),
        };
        let cwd = args["cwd"]
            .as_str()
            .filter(|_| caller.owner)
            .or(caller.cwd.as_deref())
            .context("No working directory")?;
        let place = caller.place(cwd)?;
        self.mirror(&place.common)?.fetch(&place.common)?;
        self.stamps
            .insert(place.common.clone(), git::refs_stamp(&place.common));
        let base = match args["base"].as_str() {
            Some(base) => base.to_owned(),
            None => self.default_base(&place.common)?,
        };
        let range = match args["range"].as_str() {
            Some(range) => {
                let (from, to) = range.split_once("..").context("A range is FROM..TO")?;
                let mirror = self.mirror(&place.common)?;
                let from = mirror
                    .resolve(from)
                    .with_context(|| format!("No commit {from}"))?;
                let to = mirror
                    .resolve(to)
                    .with_context(|| format!("No commit {to}"))?;
                Some((from, to))
            }
            None => None,
        };
        let branch = args["branch"]
            .as_str()
            .map(str::to_owned)
            .or(place.branch.clone());
        if range.is_none() {
            let branch = branch
                .as_deref()
                .context("Detached HEAD: name --branch, or a --range")?;
            ensure!(
                branch != base,
                "You are on {base}, the base: commit on a branch of your own, or open a --range"
            );
            ensure!(
                self.mirror(&place.common)?.has_branch(branch),
                "No branch {branch}"
            );
            if let Some(open) = self.store.changes.values().find(|c| {
                c.owner == owner
                    && c.state == State::Open
                    && c.repo.common == place.common
                    && c.branch.as_deref() == Some(branch)
                    && c.range.is_none()
            }) {
                bail!(
                    "{branch} already has your open change {} ({}): run `vendetta diff update`",
                    open.id,
                    open.title
                );
            }
        }
        let id = self.start(
            owner,
            &place,
            caller.sandbox.clone(),
            base,
            branch,
            range,
            title,
        )?;
        Ok(self.summary(&self.store.changes[&id]))
    }

    /// Opens a change and follows it. Its id.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        owner: String,
        place: &git::Place,
        sandbox: Option<String>,
        base: String,
        branch: Option<String>,
        range: Option<(String, String)>,
        title: String,
    ) -> Result<String> {
        let who = self.context.people.get(&owner).cloned().unwrap_or_default();
        let now = now_ms();
        let id = self.store.new_id(&format!(
            "{owner}\n{}\n{title}\n{now}",
            place.common.display()
        ));
        let mut change = Change {
            id: id.clone(),
            title,
            repo: store::Repo {
                common: place.common.clone(),
                top: place.top.clone(),
                remote: git::origin_url(&place.common),
                sandbox,
            },
            branch,
            base,
            range,
            owner,
            owner_title: who.title,
            project: if who.project.is_empty() {
                place
                    .top
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                who.project
            },
            created_ms: now,
            closed_ms: None,
            state: State::Open,
            revisions: Vec::new(),
            merged: None,
            branch_gone: false,
            pr: None,
            comments: Vec::new(),
            active_ms: now,
            checked: None,
        };
        change.refresh(self.mirror(&place.common)?, now)?;
        ensure!(
            !change.revisions.is_empty(),
            "Nothing to show: {} has no commits",
            change.branch.as_deref().unwrap_or("the range")
        );
        self.store.changes.insert(id.clone(), change);
        self.context
            .uncovered
            .remove(&self.store.changes[&id].owner);
        self.save()?;
        self.watch.watch(&self.watched());
        Ok(id)
    }
}

/// Whether a commit made at `time_ms` belongs to a turn that began at
/// `began` and went idle at `ended` (0 or earlier than `began`: unknown),
/// with 2 s either side, as commit times are whole seconds.
fn in_turn(time_ms: i64, began: i64, ended: i64) -> bool {
    let ended = if ended >= began { ended } else { i64::MAX };
    time_ms >= began - 2_000 && time_ms <= ended.saturating_add(2_000)
}

/// A change's link, which the apps open.
fn change_link(id: &str) -> String {
    format!("vendetta://page/{PLUGIN}/{}", pages::change_page(id, None))
}

fn run() -> Result<()> {
    let explicit = vendetta_ui_common::plugin::config_flag(
        "vendetta-diff",
        env!("CARGO_PKG_VERSION"),
        "Agents' committed changes in the Vendetta apps; started by the notification worker",
    );
    vendetta_protocol::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "diff")?;
    config.settings.context("Configure [plugins.diff]")?;
    let client = Client::from_env(PLUGIN)?;
    client.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::Transcripts,
        Topic::Teams,
        Topic::UiCalls,
        Topic::Resync,
        Topic::Prompts,
    ])?;
    let root = vendetta_protocol::state_directory().join("diff");
    let store = Store::load(&root.join("changes.json"))?;
    let mut plugin = Plugin::new(client, root, store);
    plugin.read_context()?;
    let owners: Vec<String> = plugin
        .store
        .changes
        .values()
        .map(|c| c.owner.clone())
        .collect();
    for key in owners.iter().collect::<HashSet<_>>() {
        let _ = plugin.read_comments(key);
    }
    plugin.recheck();
    plugin.watch.watch(&plugin.watched());
    plugin.publish()?;
    plugin
        .client
        .call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new(PLUGIN, Duration::from_secs(120));
    let mut polled = Instant::now();
    let mut checked = Instant::now();
    let mut read = Instant::now();
    let mut context_dirty = false;
    let mut dirty = false;
    while heartbeat.running(&plugin.client)? {
        let mut events = Vec::new();
        // Idle, nothing wakes the loop but events and moved refs.
        let wait = if !plugin.watch.works() {
            Duration::from_millis(250)
        } else if plugin.watch.pending() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(2)
        };
        if let Some(event) = plugin.client.next_event(wait)? {
            events.push(event);
            events.extend(plugin.client.drain_events()?);
        }
        let mut transcripts = HashSet::new();
        for event in events {
            match event {
                Event::UiWanted { plugin: name, page } if name == PLUGIN => {
                    if let Err(error) = plugin.publish_wanted(&page) {
                        eprintln!("vendetta-diff: page {page}: {error:#}");
                    }
                }
                Event::UiCall { call, plugin: name } if name == PLUGIN => {
                    dirty |= plugin.answer(call)?;
                }
                Event::Transcript { process_key } => {
                    transcripts.insert(process_key);
                }
                Event::Agents | Event::History | Event::Teams | Event::Resync => {
                    context_dirty = true;
                }
                // A prompt sent: each change's owner may hold the owner's marks.
                Event::Prompts => {
                    let now = Instant::now();
                    for change in plugin.store.changes.values() {
                        plugin.prompted.insert(change.owner.clone(), now);
                    }
                }
                _ => {}
            }
        }
        if context_dirty && read.elapsed() >= SETTLE {
            read = Instant::now();
            context_dirty = false;
            plugin.read_context()?;
            dirty = true;
        }
        plugin
            .prompted
            .retain(|_, since| since.elapsed() < MARKS_FOR);
        let keys: Vec<String> = plugin
            .live
            .iter()
            .filter(|(key, live)| {
                transcripts.contains(&live.process_key) && plugin.prompted.contains_key(*key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            match plugin.read_comments(&key) {
                Ok(added) => dirty |= added,
                Err(error) => eprintln!("vendetta-diff: comments of {key}: {error:#}"),
            }
        }
        // Moved refs, once a burst of moves settles: one fetch each.
        for common in plugin.watch.settled(REFS_SETTLE) {
            match plugin.refresh_repo(&common) {
                Ok(moved) => dirty |= moved,
                Err(error) => eprintln!("vendetta-diff: {}: {error:#}", common.display()),
            }
            plugin.watch.watch(&plugin.watched());
        }
        if !plugin.watch.works() && polled.elapsed() >= POLL {
            polled = Instant::now();
            dirty |= plugin.poll();
        }
        let recheck = if plugin.watch.works() {
            RECHECK_WATCHED
        } else {
            RECHECK
        };
        if checked.elapsed() >= recheck {
            checked = Instant::now();
            dirty |= plugin.recheck();
            dirty |= plugin.check_pulls(false, None);
        }
        if dirty {
            dirty = false;
            plugin.publish()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod turn_tests {
    use super::in_turn;

    #[test]
    fn a_commit_belongs_to_the_turn_it_was_made_in() {
        // Began at 10 s, idle at 20 s.
        assert!(in_turn(15_000, 10_000, 20_000));
        assert!(
            in_turn(9_000, 10_000, 20_000),
            "whole-second times round down"
        );
        assert!(in_turn(21_000, 10_000, 20_000));
        assert!(!in_turn(7_000, 10_000, 20_000), "before the turn");
        // Made after the agent went idle, though seen at a late turn end.
        assert!(!in_turn(23_000, 10_000, 20_000));
        // An end unknown, or older than the start: no upper bound.
        assert!(in_turn(99_000, 10_000, 0));
        assert!(in_turn(99_000, 10_000, 5_000));
    }
}
