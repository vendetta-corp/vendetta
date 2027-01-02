//! The coordinator's own lists of what its workers have, joined from a copy of
//! each worker's, in memory only: each tells its lists as they change
//! (`link::lists`), and nothing is asked of any. So one that is slow or off
//! holds up no other's rows: its own show as they last were, with the time.
//! They decide nothing: a call about an agent goes to its worker, which refuses
//! or takes it. The live agents' copies are `agents.rs`'s.
//!
//! The coordinator's app (`app.rs`), its ntfy (`served.rs`) and the owner's
//! other workers ([`Joined::others`]) read them.

use super::{
    Line, Own, joins,
    link::{
        Link,
        agents::{Copy as Told, MOST_BYTES, Told as TellsList, Took, quiet_after},
        lists::{self, List},
    },
    now_ms,
    registry::Record,
    route,
    serve::Coordinator,
};
use anyhow::Context;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_people::people::remote::{SECTIONS, sort_history, sort_overview, text};
use vendetta_protocol::{
    Event, peer_identity,
    rpc::coordinator::{HARNESSES_PROTOCOL, OFFERS_PROTOCOL},
    rpc::harnesses::{HarnessList, HarnessLogo},
    rpc::overview::Dashboard,
    rpc::plugins::{Notification, PluginOffer, PluginOffersReply},
    worker_identity, worker_key,
};

/// The newest notes kept.
const NOTES: usize = 64;

/// The most bytes kept of all the lists of a host that is not the owner's own.
const CONTAINED: usize = 4 * 1024 * 1024;

/// How long after a made host's alert it is worth sending, as any worker's, and
/// how many of its are sent in a minute.
const LASTING: i64 = 60_000;
const PUSHES: usize = 6;
const MINUTE: Duration = Duration::from_secs(60);

/// The lists a worker reads of the others'.
const OF_OTHERS: &[&str] = &[
    "list_history",
    "overview",
    "list_projects",
    "project_files",
    "alerts",
    "live",
    "agent_notes",
    "plugin_offers",
    "harnesses",
];
/// How many conversations `list_history` answers when not told.
const HISTORY: usize = 256;

const NOT_LINKED: &str = "Not linked to the coordinator now";
const OLD: &str = "It needs the update: its Vendetta is older than the coordinator's";
const UNTOLD: &str = "It has not told this list yet";
const UNTOLD_ANEW: &str = "It has not told this list since it linked";
const WRONG: &str = "A change in it was missed, and it is told anew";
const QUIET: &str = "It tells nothing of this list, though it is linked";
const TOO_MUCH: &str = "It lists more than the coordinator keeps";

/// Why a list is not there that is on its way: these pass by themselves.
const COMING: [&str; 3] = [UNTOLD, UNTOLD_ANEW, WRONG];

/// The longest an action waits for a list on its way, as long as a worker once
/// had to answer one.
pub(super) fn longest_wait() -> Duration {
    vendetta_protocol::timer("LIST_WAIT", Duration::from_secs(10))
}

/// Why worker `id` can't be asked now.
fn away(coordinator: &Coordinator, id: &str) -> Option<&'static str> {
    if coordinator.registry.current(id).is_err() {
        return Some(OLD);
    }
    coordinator.router.link(id).is_err().then_some(NOT_LINKED)
}

/// A worker's list as it told it.
#[derive(Default)]
struct Kept {
    copy: Told,
    /// When its last line was taken.
    heard: Option<Instant>,
    /// When it was last right.
    at_ms: i64,
    /// It is longer than a copy may be.
    too_much: bool,
    /// Its answer, its keys wrapped as that worker's, until its next change.
    answer: Option<Arc<Value>>,
    /// Asking for it again was logged on this link.
    logged: bool,
}

#[derive(Default)]
struct Worker {
    /// None once it ended.
    link: Option<Arc<Link>>,
    lists: BTreeMap<&'static str, Kept>,
    /// The number of its newest note filed.
    newest_note: Option<u64>,
    /// Conversations it deleted while its history may still list them.
    gone: HashSet<String>,
    /// Of a made host's.
    pushed: Pushed,
    /// A made host's notifications passed on already, by id and time.
    passed: HashSet<(u64, i64)>,
}

/// The pushes taken of a made host in the last minute, by what each says.
#[derive(Default)]
struct Pushed(HashMap<u64, Instant>);

impl Pushed {
    /// Leaves in `rows` the pushes to send: at most [`PUSHES`] in a minute,
    /// each for a [`LASTING`] at the longest.
    fn bound(&mut self, rows: &mut [Value], now_ms: i64, now: Instant) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        self.0.retain(|_, at| now.duration_since(*at) < MINUTE);
        for row in rows.iter_mut().filter(|row| row["push"].is_object()) {
            let at_ms = row["at_ms"].as_i64().unwrap_or(0);
            let ends = row["push"]["expires_ms"].as_i64().unwrap_or(0);
            let ends = ends.min(at_ms.saturating_add(LASTING));
            row["push"]["expires_ms"] = json!(ends);
            let mut hasher = DefaultHasher::new();
            row["push"].to_string().hash(&mut hasher);
            let push = hasher.finish();
            let due = ends > now_ms && at_ms <= now_ms.saturating_add(LASTING);
            if due && (self.0.len() < PUSHES || self.0.contains_key(&push)) {
                self.0.entry(push).or_insert(now);
            } else {
                row["push"] = Value::Null;
            }
        }
    }
}

#[derive(Default)]
struct State {
    workers: HashMap<String, Worker>,
    /// The workers' new notes in one numbering, the newest last.
    notes: Vec<Value>,
    last_note: u64,
    /// Last-known `plugin_offers` per enrolled owner worker, persisted on disk
    /// so offline computers still show their away plugins across restarts.
    last_offers: HashMap<String, Vec<PluginOffer>>,
}

#[derive(Default)]
pub struct Joined {
    state: Mutex<State>,
    /// Persisted last-known `plugin_offers` file (`plugin-offers.json`).
    offers_path: Option<std::path::PathBuf>,
    /// A list was told, or a link came or ended: who waits for one looks again.
    news: Condvar,
}

/// A worker's rows as they are kept, for one list.
struct Copy {
    id: String,
    name: String,
    /// None when it never answered.
    answer: Option<Arc<Value>>,
    at_ms: i64,
    /// Why they are not what it has now.
    why: Option<&'static str>,
}

impl Kept {
    /// Why it is not what its worker has now, that being linked.
    fn why(&self) -> Option<&'static str> {
        if self.too_much {
            return Some(TOO_MUCH);
        }
        if self.copy.entries().is_none() {
            return Some(if self.at_ms > 0 { UNTOLD_ANEW } else { UNTOLD });
        }
        if self.copy.wrong() {
            return Some(WRONG);
        }
        let quiet = self.heard.is_none_or(|at| at.elapsed() >= quiet_after());
        quiet.then_some(QUIET)
    }
}

impl Joined {
    pub(super) fn open(offers_path: std::path::PathBuf) -> anyhow::Result<Self> {
        let last_offers: HashMap<String, Vec<PluginOffer>> =
            vendetta_protocol_rt::load_json(&offers_path, super::MAX_STATE).unwrap_or_default();
        Ok(Self {
            state: Mutex::new(State {
                last_offers,
                ..Default::default()
            }),
            offers_path: Some(offers_path),
            news: Condvar::new(),
        })
    }

    fn save_offers(&self, offers: &HashMap<String, Vec<PluginOffer>>) {
        if let Some(path) = &self.offers_path
            && let Ok(bytes) = serde_json::to_vec(offers)
        {
            let _ = vendetta_protocol_rt::write_private(path, &bytes);
        }
    }
}

/// Strips volatile UI fields (`badge`, `badge_chats`, `status`) so badge
/// ticks do not rewrite `plugin-offers.json` on disk.
fn stable_offers(plugins: &[PluginOffer]) -> Vec<PluginOffer> {
    plugins
        .iter()
        .map(|offer| {
            let mut copy = offer.clone();
            for c in &mut copy.contributions {
                c.badge = None;
                c.badge_chats = None;
                c.status = None;
            }
            copy
        })
        .collect()
}

/// Returns `(services_changed, changed_ui_plugins)` between a worker's previous
/// and current `plugin_offers`.
pub(super) fn diff_offers(before: &[PluginOffer], after: &[PluginOffer]) -> (bool, Vec<String>) {
    let before_map: HashMap<&str, &PluginOffer> =
        before.iter().map(|o| (o.plugin.as_str(), o)).collect();
    let after_map: HashMap<&str, &PluginOffer> =
        after.iter().map(|o| (o.plugin.as_str(), o)).collect();
    let mut services_changed = false;
    let mut ui_plugins = Vec::new();
    let mut all_names: Vec<&str> = before_map.keys().chain(after_map.keys()).copied().collect();
    all_names.sort_unstable();
    all_names.dedup();
    for name in all_names {
        let old = before_map.get(name).copied();
        let new = after_map.get(name).copied();
        if old.map(|o| &o.services) != new.map(|o| &o.services) {
            services_changed = true;
        }
        if old != new {
            ui_plugins.push(name.to_owned());
        }
    }
    (services_changed, ui_plugins)
}

impl Joined {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Worker `id` linked: its lists come, and until then each is as it was.
    pub(super) fn linked(&self, id: &str, link: &Arc<Link>) {
        let mut state = self.lock();
        let worker = state.workers.entry(id.to_owned()).or_default();
        worker.ended();
        worker.link = Some(link.clone());
        for kept in worker.lists.values_mut() {
            kept.copy.linked_again();
            kept.logged = false;
        }
        self.news.notify_all();
    }

    /// Worker `id`'s `link` ended, unless a newer one replaced it.
    pub(super) fn left(&self, id: &str, link: &Arc<Link>) {
        let mut state = self.lock();
        if let Some(worker) = state.workers.get_mut(id).filter(|worker| worker.has(link)) {
            worker.ended();
            worker.link = None;
        }
        self.news.notify_all();
    }

    /// Worker `id`, one of the `owners`' or on a host one made, told `method`'s
    /// list, or what changed in it: whether it is another now, or right again.
    pub(super) fn told(
        &self,
        (id, name): (&str, &str),
        owners: bool,
        link: &Arc<Link>,
        method: &str,
        line: TellsList,
    ) -> bool {
        let Some(list) = lists::list(method) else {
            return false;
        };
        let mut state = self.lock();
        let state = &mut *state;
        let Some(worker) = state.workers.get_mut(id).filter(|worker| worker.has(link)) else {
            return false;
        };
        let most = match owners {
            true => MOST_BYTES,
            false => {
                let others = worker.lists.iter().filter(|(of, _)| **of != list.method);
                CONTAINED.saturating_sub(others.map(|(_, kept)| kept.copy.bytes()).sum())
            }
        };
        let kept = worker.lists.entry(list.method).or_default();
        let missing = kept.why().is_some();
        let took = kept.copy.take_within(line, most);
        match took {
            Took::Changed | Took::Same => {
                (kept.heard, kept.at_ms, kept.too_much) = (Some(Instant::now()), now_ms(), false);
            }
            Took::Waiting => {}
            Took::Again(why) => {
                if !std::mem::replace(&mut kept.logged, true) {
                    eprintln!("Coordinator: {name}'s {method} is asked for again: {why}");
                }
                let list = method.to_owned();
                // A link that stopped reading ends by itself.
                let _ = link.send(&Line::Other(Own::ListAgain { list }));
            }
            Took::TooMuch => {
                if !std::mem::replace(&mut kept.too_much, true) {
                    eprintln!("Coordinator: {name}'s {method} is more than is kept");
                }
            }
        }
        let right_again = missing && kept.why().is_none();
        self.news.notify_all();
        let changed = took == Took::Changed;
        if changed {
            kept.answer = None;
            if list.method == "list_history" {
                worker.gone.clear();
            }
            if list.method == "plugin_offers" && owners {
                let answer = list.answer(kept.copy.last());
                if let Ok(reply) = serde_json::from_value::<PluginOffersReply>(answer) {
                    let stable = stable_offers(&reply.plugins);
                    if state.last_offers.get(id) != Some(&stable) {
                        state.last_offers.insert(id.to_owned(), stable);
                        self.save_offers(&state.last_offers);
                    }
                }
            }
            if list.method == "agent_notes" {
                let notes = kept.wrapped(id, owners, list);
                let newest = file_notes(id, worker.newest_note, &notes, |mut note| {
                    state.last_note = (state.last_note + 1).max(now_ms().unsigned_abs());
                    note["id"] = json!(state.last_note);
                    state.notes.push(note);
                });
                worker.newest_note = Some(newest);
                let old = state.notes.len().saturating_sub(NOTES);
                state.notes.drain(..old);
            }
        }
        changed || right_again
    }

    /// The notifications of made host `id` to pass on now, each once: those
    /// [`Pushed::bound`] leaves a push.
    pub(super) fn to_pass(&self, id: &str) -> Vec<Notification> {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(id) else {
            return Vec::new();
        };
        let list = lists::list("notifications").zip(worker.lists.get("notifications"));
        let Some(mut answer) = list.map(|(list, kept)| list.answer(kept.copy.last())) else {
            return Vec::new();
        };
        let Some(rows) = answer["notifications"].as_array_mut() else {
            return Vec::new();
        };
        worker.pushed.bound(rows, now_ms(), Instant::now());
        let listed: Vec<Notification> = (rows.iter())
            .filter(|row| row["push"].is_object())
            .filter_map(|row| Notification::deserialize(row).ok())
            .collect();
        let before = std::mem::take(&mut worker.passed);
        let key = |notice: &Notification| (notice.id, notice.at_ms);
        worker.passed = listed.iter().map(key).collect();
        // Oldest first.
        (listed.into_iter().rev())
            .filter(|notice| !before.contains(&key(notice)))
            .collect()
    }

    /// Worker `id` answered that it deleted the conversation or process `key`,
    /// which its history may say only after: whoever asked reads it next.
    pub(super) fn deleted(&self, id: &str, key: &str) {
        if let Some(worker) = self.lock().workers.get_mut(id) {
            worker.gone.insert(key.to_owned());
        }
    }

    /// Worker `id` is no longer enrolled: its rows go.
    pub(super) fn forget(&self, id: &str) {
        let mut state = self.lock();
        state.workers.remove(id);
        state.notes.retain(|note| note["worker"] != id);
        if state.last_offers.remove(id).is_some() {
            self.save_offers(&state.last_offers);
        }
        self.news.notify_all();
    }

    /// The plugin names worker `id` last offered (for publishing `Event::Ui`).
    pub(super) fn offered_plugins(&self, id: &str) -> Vec<String> {
        self.lock()
            .last_offers
            .get(id)
            .map(|offers| offers.iter().map(|o| o.plugin.clone()).collect())
            .unwrap_or_default()
    }

    /// Worker `id`'s current live `plugin_offers` (or last known if not yet told).
    pub(super) fn live_offers(&self, id: &str) -> Vec<PluginOffer> {
        let state = self.lock();
        state
            .workers
            .get(id)
            .and_then(|w| w.lists.get("plugin_offers"))
            .and_then(|kept| {
                let list = lists::list("plugin_offers")?;
                serde_json::from_value::<PluginOffersReply>(list.answer(kept.copy.last()))
                    .ok()
                    .map(|reply| reply.plugins)
            })
            .or_else(|| state.last_offers.get(id).cloned())
            .unwrap_or_default()
    }

    /// Every enrolled owner worker's plugin offers, sorted in the one fleet
    /// routing order (Master → join order). Linked workers
    /// use their live offers; offline workers keep their last-known offers
    /// once any restart wait (`registry.comes`) is over; workers older than
    /// `OFFERS_PROTOCOL` offer nothing.
    pub(super) fn plugin_offers(
        &self,
        coordinator: &Coordinator,
    ) -> Vec<vendetta_base::link::offers::WorkerOffers> {
        let master = master(coordinator);
        let records = coordinator.registry.records();
        let state = self.lock();
        let mut workers: Vec<vendetta_base::link::offers::WorkerOffers> = records
            .into_iter()
            .filter(|record| !record.made())
            .filter_map(|record| {
                let link = coordinator.router.link(&record.id).ok();
                let linked = link.as_ref().is_some_and(|l| !l.hangs());
                if !linked && coordinator.registry.comes(&record.id) {
                    return None;
                }
                let speaks = coordinator.registry.speaks(&record.id, OFFERS_PROTOCOL);
                let plugins = if linked && !speaks {
                    Vec::new()
                } else if linked {
                    state
                        .workers
                        .get(&record.id)
                        .and_then(|w| w.lists.get("plugin_offers"))
                        .filter(|kept| kept.why().is_none())
                        .and_then(|kept| {
                            let list = lists::list("plugin_offers")?;
                            serde_json::from_value::<PluginOffersReply>(
                                list.answer(kept.copy.last()),
                            )
                            .ok()
                            .map(|reply| reply.plugins)
                        })
                        .or_else(|| state.last_offers.get(&record.id).cloned())
                        .unwrap_or_default()
                } else {
                    state
                        .last_offers
                        .get(&record.id)
                        .cloned()
                        .unwrap_or_default()
                };
                Some(vendetta_base::link::offers::WorkerOffers {
                    id: record.id.clone(),
                    name: record.name.clone(),
                    linked: linked && speaks,
                    caller: false,
                    master: master.as_deref() == Some(record.id.as_str()),
                    enrolled_ms: record.enrolled_ms,
                    plugins,
                })
            })
            .collect();
        vendetta_base::link::offers::order(&mut workers);
        workers
    }

    /// Waits up to `most` for `method`'s list of each linked worker `of` takes,
    /// while it is on its way: for an action that decides by it, right after a
    /// link. One whose list is still to come, by its name, with why.
    pub(super) fn wait(
        &self,
        coordinator: &Coordinator,
        method: &str,
        most: Duration,
        of: impl Fn(&str) -> bool,
    ) -> Option<(String, &'static str)> {
        let mut records = coordinator.registry.records();
        records.retain(|record| of(&record.id));
        let end = Instant::now() + most;
        let mut state = self.lock();
        loop {
            let coming = records.iter().find_map(|record| {
                let worker = state.workers.get(&record.id)?;
                worker.link.as_ref()?;
                let kept = worker.lists.get(method);
                let why = kept.map_or(Some(UNTOLD), Kept::why)?;
                let comes = COMING.contains(&why) && away(coordinator, &record.id).is_none();
                comes.then(|| (record.name.clone(), why))
            });
            let left = end.saturating_duration_since(Instant::now());
            if coming.is_none() || left.is_zero() {
                return coming;
            }
            let waited = self.news.wait_timeout(state, left);
            state = waited.unwrap_or_else(|poison| poison.into_inner()).0;
        }
    }

    /// Worker `id` by its name, with why it can't be asked now.
    pub(super) fn away(
        &self,
        coordinator: &Coordinator,
        id: &str,
    ) -> Option<(String, &'static str)> {
        let why = away(coordinator, id)?;
        Some((coordinator.registry.name(id).unwrap_or_default(), why))
    }

    /// The first worker `of` takes whose `method`'s list is not what it has now,
    /// by its name, with why.
    pub(super) fn silent(
        &self,
        coordinator: &Coordinator,
        method: &str,
        of: impl Fn(&str) -> bool,
    ) -> Option<(String, &'static str)> {
        let copies = self.copies(coordinator, method).into_iter();
        { copies }.find_map(|copy| of(&copy.id).then_some((copy.name, copy.why?)))
    }

    /// Every enrolled worker's rows of `method`.
    fn copies(&self, coordinator: &Coordinator, method: &str) -> Vec<Copy> {
        let mut records = coordinator.registry.records();
        records.sort_by(|a, b| a.name.cmp(&b.name));
        let list = lists::list(method);
        let mut state = self.lock();
        let copies = records.into_iter().map(|record| {
            let mut copy = Copy {
                answer: None,
                at_ms: 0,
                why: away(coordinator, &record.id),
                id: record.id,
                name: record.name,
            };
            let worker = state.workers.get_mut(&copy.id);
            let kept = worker.and_then(|worker| worker.lists.get_mut(method));
            let (Some(kept), Some(list)) = (kept, list) else {
                copy.why = copy.why.or(Some(UNTOLD));
                return copy;
            };
            copy.why = copy.why.or(kept.why());
            copy.at_ms = kept.at_ms;
            if kept.at_ms > 0 {
                let owners = coordinator.registry.is_owner_worker(&copy.id);
                copy.answer = Some(kept.wrapped(&copy.id, owners, list));
            }
            copy
        });
        copies.collect()
    }

    /// Whether a worker's `fleet_list` of `method` with `params` is answered by
    /// [`Self::others`].
    pub(super) fn holds(method: &str, params: &Value) -> bool {
        OF_OTHERS.contains(&method) && super::app::whole(method, params)
    }

    /// Whether the others hear a worker's `event` by [`Self::tell_others`]: one
    /// that read before the change was here would keep what it read. That its
    /// projects changed they hear at once too, on which they sync their places.
    pub(super) fn tells(event: &Event) -> bool {
        matches!(
            event,
            Event::History
                | Event::ProjectFiles
                | Event::Alerts
                | Event::Live
                | Event::Notes
                | Event::Harnesses
        )
    }

    /// Has the other workers read `method`'s list of worker `id` again.
    pub(super) fn tell_others(&self, coordinator: &Coordinator, id: &str, method: &str) {
        if OF_OTHERS.contains(&method) {
            for event in super::app::events_of(method) {
                coordinator.router.event(id, event.clone());
            }
        }
    }

    /// What the owner's worker `caller` reads of `method`: every other linked
    /// worker's list as that one told it, or why it is not what it has now.
    pub(super) fn others(
        &self,
        coordinator: &Coordinator,
        caller: &str,
        method: &str,
        params: &Value,
    ) -> Value {
        if method == "plugin_offers" {
            let workers: Vec<Value> = self
                .plugin_offers(coordinator)
                .into_iter()
                .filter(|w| w.id != caller)
                .map(|w| {
                    json!({
                        "id": w.id,
                        "name": w.name,
                        "linked": w.linked,
                        "master": w.master,
                        "enrolled_ms": w.enrolled_ms,
                        "result": {"plugins": w.plugins},
                    })
                })
                .collect();
            return json!({"workers": workers});
        }
        if method == "harnesses" {
            return self.others_harnesses(coordinator, caller);
        }
        let mut records = coordinator.registry.records();
        records.retain(|record| record.id != caller && away(coordinator, &record.id).is_none());
        records.sort_by(|a, b| a.name.cmp(&b.name));
        let workers = records.iter().map(|record| self.of(record, method, params));
        json!({"workers": workers.collect::<Vec<_>>()})
    }

    /// [`Self::others`] of the owner's workers' harnesses: also of one that is off, or whose list
    /// is on its way again, as it last told them.
    fn others_harnesses(&self, coordinator: &Coordinator, caller: &str) -> Value {
        let mut copies = self.copies(coordinator, "harnesses");
        copies.retain(|copy| copy.id != caller && coordinator.registry.is_owner_worker(&copy.id));
        let workers = copies.into_iter().filter_map(|copy| match copy.answer {
            Some(answer) => Some(json!({"id": copy.id, "name": copy.name, "result": &*answer})),
            // One that is off and told none has no part.
            None => away(coordinator, &copy.id)
                .is_none()
                .then(|| json!({"id": copy.id, "name": copy.name, "error": copy.why})),
        });
        json!({"workers": workers.collect::<Vec<_>>()})
    }

    /// Worker `record`'s part of [`Self::others`]. What it may offer goes by the
    /// record alone: a contained one that has just left is one still.
    fn of(&self, record: &Record, method: &str, params: &Value) -> Value {
        let (id, name, owners) = (&record.id, &record.name, !record.made());
        let mut answer = match self.present(id, method) {
            Ok(answer) => answer,
            Err(why) => return json!({"id": id, "name": name, "error": why}),
        };
        if method == "list_history" {
            sort_history(&mut answer);
            let most = params["limit"].as_u64();
            let most = most.map_or(HISTORY, |most| most as usize);
            // Of too many, the running ones stay, as the worker itself cuts them.
            if let Some(entries) = answer["entries"].as_array_mut() {
                entries.sort_by_key(|entry| entry["exited"] == true);
                entries.truncate(most);
            }
            sort_history(&mut answer);
        }
        let mut result = route::listed(&route::WRAPPING, id, owners, method, answer);
        if method == "list_projects" && !owners {
            joins::leave_out_made_runs(&mut result);
        }
        json!({"id": id, "name": name, "result": result})
    }

    /// Worker `id`'s answer to `method`, by its own keys, or why the copy is not
    /// what it has now.
    fn present(&self, id: &str, method: &str) -> Result<Value, &'static str> {
        let state = self.lock();
        let worker = state.workers.get(id).ok_or(UNTOLD)?;
        let kept = worker.lists.get(method).ok_or(UNTOLD)?;
        if let Some(why) = kept.why() {
            return Err(why);
        }
        let list = lists::list(method).ok_or(UNTOLD)?;
        let mut answer = list.answer(kept.copy.last());
        if method == "list_history"
            && !worker.gone.is_empty()
            && let Some(entries) = answer["entries"].as_array_mut()
        {
            entries.retain(|entry| {
                let gone = |field| {
                    let key = worker_key(id, text(entry, field));
                    key.is_some_and(|key| worker.gone.contains(&key))
                };
                !gone("conversation_key") && !gone("process_key")
            });
        }
        for list in ["entries"].iter().chain(&SECTIONS) {
            let Some(rows) = answer.get_mut(*list).and_then(Value::as_array_mut) else {
                continue;
            };
            // People's agents are of the worker they share with alone.
            rows.retain(|row| peer_identity(text(row, "conversation_key")).is_none());
            // A handle is its own connection's: whoever reads this gives its own.
            for row in rows {
                row["id"] = json!("");
            }
        }
        Ok(answer)
    }

    /// The worker whose row of the joined `alerts` or `notifications` has the
    /// number `id`, and its own number there; of an alert, `id` may be that too.
    pub(super) fn own_number(
        &self,
        coordinator: &Coordinator,
        method: &str,
        id: u64,
    ) -> Option<(String, u64)> {
        let copies = self.copies(coordinator, method);
        let find = |is: &dyn Fn(&str, u64) -> bool| {
            answered(&copies).find_map(|(copy, answer)| {
                let rows = answer[method].as_array()?.iter();
                let mut numbers = rows.filter_map(|row| row["id"].as_u64());
                let own = numbers.find(|own| is(&copy.id, *own))?;
                Some((copy.id.clone(), own))
            })
        };
        find(&|worker, own| joins::alert_id(worker, own) == id).or_else(|| {
            let own = (method == "alerts").then(|| master(coordinator)).flatten();
            find(&|worker, number| number == id && own.as_deref() == Some(worker))
                .or_else(|| find(&|_, number| method == "alerts" && number == id))
        })
    }

    /// Worker `id`'s past conversation `chat`, by its wrapped key, as listed last.
    pub(super) fn past(&self, coordinator: &Coordinator, id: &str, chat: &str) -> Option<Value> {
        let copies = self.copies(coordinator, "list_history");
        let (_, answer) = answered(&copies).find(|(copy, _)| copy.id == id)?;
        let mut entries = answer["entries"].as_array()?.iter();
        entries
            .find(|entry| entry["conversation_key"] == chat)
            .cloned()
    }

    /// The worker that drew picture `id`.
    pub(super) fn drew(&self, coordinator: &Coordinator, id: &str) -> Option<String> {
        let copies = self.copies(coordinator, "pictures");
        let drew = answered(&copies).find(|(copy, answer)| {
            let mut pictures = answer["pictures"].as_array().into_iter().flatten();
            copy.why.is_none() && pictures.any(|picture| picture["picture"] == id)
        });
        drew.map(|(copy, _)| copy.id.clone())
    }

    /// Each of the owner's workers' harnesses as it last told them, by its id and
    /// whether that is what it has now: those first, the Master's worker's before
    /// the others'.
    fn told_harnesses(&self, coordinator: &Coordinator) -> Vec<(String, bool, HarnessList)> {
        let master = master(coordinator);
        let mut copies = self.copies(coordinator, "harnesses");
        copies.retain(|copy| coordinator.registry.is_owner_worker(&copy.id));
        copies.sort_by_key(|copy| (copy.why.is_some(), Some(&copy.id) != master.as_ref()));
        let told = copies.into_iter().filter_map(|copy| {
            let list = HarnessList::deserialize(&*copy.answer?).ok()?;
            Some((copy.id, copy.why.is_none(), list))
        });
        told.collect()
    }

    /// The harnesses of all the owner's workers. Those of one that is off stay as
    /// it last told them: its chats show them still. `partial` while one that is
    /// linked, or about to, never told its own.
    pub(super) fn harnesses(&self, coordinator: &Coordinator) -> anyhow::Result<HarnessList> {
        let told = self.told_harnesses(coordinator);
        anyhow::ensure!(
            !told.is_empty(),
            "coordinator_unreachable: no worker has told its harnesses yet; try again"
        );
        Ok(HarnessList {
            partial: self.harnesses_untold(coordinator),
            ..joins::harnesses(told.into_iter().map(|(_, _, list)| list))
        })
    }

    /// Whether one of the owner's workers, linked or about to, has not told its harnesses yet.
    fn harnesses_untold(&self, coordinator: &Coordinator) -> bool {
        self.copies(coordinator, "harnesses").iter().any(|copy| {
            copy.answer.is_none()
                && coordinator.registry.is_owner_worker(&copy.id)
                && left_out(coordinator, copy)
        })
    }

    /// A linked worker that has the logo `asked` for.
    pub(super) fn has_logo(
        &self,
        coordinator: &Coordinator,
        asked: &HarnessLogo,
    ) -> anyhow::Result<String> {
        let has = |list: &HarnessList| {
            let harness = list.harnesses.get(asked.id.as_str());
            let logo = harness.and_then(|harness| harness.icon.logo.as_ref());
            logo.is_some_and(|logo| {
                logo.hash == asked.hash || logo.dark.as_ref() == Some(&asked.hash)
            })
        };
        self.told_harnesses(coordinator)
            .into_iter()
            .find_map(|(id, now, list)| (now && has(&list)).then_some(id))
            .with_context(|| {
                format!(
                    "worker_unreachable: no linked worker has {}'s logo",
                    asked.id
                )
            })
    }

    /// Marks each of `rows` with the picture drawn for its conversation and the
    /// owner's deletion of it that waits.
    pub(super) fn mark<'a>(
        &self,
        coordinator: &Coordinator,
        rows: impl Iterator<Item = &'a mut Value>,
    ) {
        let copies = self.copies(coordinator, "pictures");
        let mut pictures: HashMap<&str, &Value> = HashMap::new();
        for (_, answer) in answered(&copies).filter(|(copy, _)| copy.why.is_none()) {
            for picture in answer["pictures"].as_array().into_iter().flatten() {
                pictures.insert(text(picture, "conversation_key"), &picture["picture"]);
            }
        }
        for row in rows {
            let key = text(row, "conversation_key").to_owned();
            if let Some(picture) = pictures.get(key.as_str()) {
                row["picture"] = (*picture).clone();
            }
            match coordinator.deletions.of(&key) {
                Some(deletion) => row["deletion"] = json!(deletion),
                None => {
                    row.as_object_mut().map(|row| row.remove("deletion"));
                }
            }
        }
    }

    /// `method`'s list, joined, every row marked with its worker. The rows of
    /// one that is off or tells nothing are left out, but its projects, each a
    /// place that can't be reached, and its `notifications`. While those of one
    /// that is linked, or about to link after a restart, are left out, the
    /// agents are `partial` and the history is `incomplete`; the agents are too
    /// while one has not told its harnesses, as theirs may be unknown.
    pub(super) fn answer(&self, coordinator: &Coordinator, method: &str) -> Value {
        let mut copies = match method {
            "list_agents" => agents(coordinator),
            _ => self.copies(coordinator, method),
        };
        let left_out = copies.iter().any(|copy| left_out(coordinator, copy));
        let board = match method {
            "overview" => board(coordinator, &copies),
            _ => Value::Null,
        };
        if !["notifications", "list_projects"].contains(&method) {
            copies.retain(|copy| copy.why.is_none());
        }
        match method {
            "list_agents" => {
                let mut listing = entries(coordinator, &copies, &["agents"]);
                if left_out || self.harnesses_untold(coordinator) {
                    listing["partial"] = json!(true);
                }
                listing
            }
            "list_history" => {
                let mut listing = entries(coordinator, &copies, &["entries"]);
                let incomplete = |(_, answer): (_, &Value)| answer["incomplete"] == true;
                if left_out || answered(&copies).any(incomplete) {
                    listing["incomplete"] = json!(true);
                }
                let state = self.lock();
                let gone = |row: &Value| {
                    let worker = state.workers.get(text(&row["worker"], "id"));
                    worker.is_some_and(|worker| {
                        let mut keys = ["conversation_key", "process_key"].iter();
                        keys.any(|key| worker.gone.contains(text(row, key)))
                    })
                };
                if let Some(rows) = listing["entries"].as_array_mut() {
                    rows.retain(|row| !gone(row));
                }
                sort_history(&mut listing);
                listing
            }
            "overview" => {
                let mut files = self.copies(coordinator, "project_files");
                files.retain(|copy| copy.why.is_none());
                overview(coordinator, board, &copies, &files)
            }
            "list_projects" => projects(coordinator, &copies),
            "project_files" => json!({"files": files(coordinator, &copies)}),
            // Each has its worker's mark, the Master's too: it may move before
            // one is reported.
            "notifications" => {
                let rows = answered(&copies).flat_map(|(copy, answer)| {
                    let mut rows = joins::numbered(&copy.id, method, answer, false);
                    if !coordinator.registry.is_owner_worker(&copy.id)
                        && let Some(worker) = self.lock().workers.get_mut(&copy.id)
                    {
                        worker.pushed.bound(&mut rows, now_ms(), Instant::now());
                    }
                    rows
                });
                json!({method: rows.collect::<Vec<_>>()})
            }
            "alerts" => {
                let own = master(coordinator);
                let rows = answered(&copies).flat_map(|(copy, answer)| {
                    joins::numbered(&copy.id, method, answer, own.as_ref() == Some(&copy.id))
                });
                json!({method: rows.collect::<Vec<_>>()})
            }
            "agent_notes" => json!({"notes": self.lock().notes}),
            "live" => {
                let own = master(coordinator);
                let live = answered(&copies).flat_map(|(copy, answer)| {
                    joins::activities(&copy.id, answer, own.as_ref() == Some(&copy.id))
                });
                json!({"activities": live.collect::<Vec<_>>()})
            }
            _ => json!({}),
        }
    }
}

/// Whether what `copy` lacks is still to come: its worker is linked, or about to
/// link after a restart.
fn left_out(coordinator: &Coordinator, copy: &Copy) -> bool {
    match copy.why {
        None | Some(OLD) => false,
        Some(NOT_LINKED) => coordinator.registry.comes(&copy.id),
        Some(_) => true,
    }
}

/// The overview's schedules and tasks, as the Master's worker last told them.
fn board(coordinator: &Coordinator, copies: &[Copy]) -> Value {
    let master = master(coordinator);
    let board = answered(copies).find(|(copy, _)| Some(&copy.id) == master.as_ref());
    // Its schedules and tasks are the Master's worker's.
    let board = board.filter(|(_, answer)| answer.is_object());
    let mut board = board.map_or_else(unknown_board, |(_, answer)| answer.clone());
    // When the Master's worker's was last right: 0 while it never told one.
    let master = copies.iter().find(|copy| Some(&copy.id) == master.as_ref());
    let made = master.map_or(0, |copy| copy.why.map_or_else(now_ms, |_| copy.at_ms));
    board["as_of_ms"] = json!(made);
    board
}

fn overview(coordinator: &Coordinator, mut board: Value, copies: &[Copy], files: &[Copy]) -> Value {
    let sections = entries(coordinator, copies, &SECTIONS);
    for section in SECTIONS {
        board[section] = sections[section].clone();
    }
    let files = self::files(coordinator, files);
    board["project_files"] = json!(vendetta_projects::projects::file::waiting(files));
    sort_overview(&mut board);
    board
}

/// The overview while the Master's worker never answered: what it alone says
/// is unknown, not none.
fn unknown_board() -> Value {
    let mut board = Dashboard::default();
    board.tasks.message = Some("The Master's computer has not answered yet".into());
    json!(board)
}

/// Worker `id`'s answer, its keys wrapped as its. Only the `owners`' workers
/// tell of people's agents.
fn listed(id: &str, owners: bool, method: &str, mut answer: Value) -> Value {
    if method == "pictures" {
        if !owners {
            return json!({});
        }
        vendetta_protocol::computers::name(id, &mut answer);
        return answer;
    }
    if owners {
        return route::listed(&route::RELAYED, id, owners, method, answer);
    }
    for rows in answer.as_object_mut().into_iter().flat_map(Map::values_mut) {
        if let Some(rows) = rows.as_array_mut() {
            rows.retain(|row| peer_identity(text(row, "conversation_key")).is_none());
        }
    }
    route::listed(&route::WRAPPING, id, owners, method, answer)
}

impl Kept {
    /// The whole answer, as worker `id`'s, one of the `owners`' or not.
    fn wrapped(&mut self, id: &str, owners: bool, list: &List) -> Arc<Value> {
        let answer = self.answer.get_or_insert_with(|| {
            let answer = list.answer(self.copy.last());
            Arc::new(listed(id, owners, list.method, answer))
        });
        answer.clone()
    }
}

impl Worker {
    fn has(&self, link: &Arc<Link>) -> bool {
        (self.link.as_ref()).is_some_and(|own| Arc::ptr_eq(own, link))
    }

    /// Its link ends: what was right is so until now.
    fn ended(&mut self) {
        if self.link.is_some() {
            for kept in self.lists.values_mut().filter(|kept| kept.why().is_none()) {
                kept.at_ms = now_ms();
            }
        }
    }
}

/// Hands `file` the notes of worker `id` that came after number `last`, and
/// says the newest. The first read files none: what was written before is not
/// news. Numbers that went back begin again the same way.
fn file_notes(id: &str, last: Option<u64>, answer: &Value, mut file: impl FnMut(Value)) -> u64 {
    let notes = joins::objects(answer, "notes");
    let number = |note: &Value| note["id"].as_u64().unwrap_or(0);
    let newest = notes.iter().map(number).max().unwrap_or(0);
    let Some(last) = last.filter(|last| *last <= newest) else {
        return newest;
    };
    for note in notes {
        let own = worker_identity(text(&note, "conversation_key"));
        let its = own.is_some_and(|(worker, _)| worker == id);
        let said = text(&note, "text");
        if number(&note) > last && its && vendetta_agents::agents::annotations::one_line(said) {
            file(
                json!({"id": note["id"], "conversation_key": note["conversation_key"],
                "text": said, "worker": id}),
            );
        }
    }
    newest
}

/// Every worker's live agents, as it told them.
fn agents(coordinator: &Coordinator) -> Vec<Copy> {
    let mut records = coordinator.registry.records();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    let copies = records.into_iter().map(|record| {
        let last = coordinator.router.last_agents(&record.id);
        let until_ms = last.as_ref().and_then(|last| last.until_ms);
        let why = away(coordinator, &record.id).or(match &last {
            None => Some("It has told no agents"),
            Some(_) => until_ms.map(|_| "It has not told its agents since it linked"),
        });
        let answer = last.map(|last| {
            let answer = json!({"agents": last.agents});
            {
                let owners = coordinator.registry.is_owner_worker(&record.id);
                Arc::new(listed(&record.id, owners, "list_agents", answer))
            }
        });
        Copy {
            answer,
            at_ms: until_ms.unwrap_or(0),
            id: record.id,
            name: record.name,
            why,
        }
    });
    copies.collect()
}

fn answered(copies: &[Copy]) -> impl Iterator<Item = (&Copy, &Value)> {
    copies
        .iter()
        .filter_map(|copy| Some((copy, &**copy.answer.as_ref()?)))
}

pub(super) fn master(coordinator: &Coordinator) -> Option<String> {
    let master = coordinator.master.resolve(&coordinator.registry);
    master.map(|master| master.id)
}

/// Which worker's row of each agent of a person's is shown, by the person's own
/// key of it: they may share one with several of the owner's workers, and it is
/// one agent. Of those that are up to date the Master's worker's, else the
/// first's by name, so that its chat keeps one key.
fn people(copies: &[Copy], lists: &[&str], master: Option<&String>) -> HashMap<String, String> {
    let mut shown = HashMap::new();
    let mut copies: Vec<_> = answered(copies).collect();
    copies.sort_by_key(|(copy, _)| (copy.why.is_some(), Some(&copy.id) != master));
    for (copy, answer) in copies {
        for row in lists.iter().flat_map(|list| answer[*list].as_array()) {
            for key in row.iter().filter_map(persons) {
                (shown.entry(key.to_owned())).or_insert_with(|| copy.id.clone());
            }
        }
    }
    shown
}

/// The person's own key of a row's agent, when a person shares it.
fn persons(row: &Value) -> Option<&str> {
    let (_, own) = worker_identity(text(row, "conversation_key"))?;
    Some(peer_identity(own)?.1)
}

/// The agents or conversations in every copy's `lists`, each marked as its
/// worker's. A handle is its own connection's, so they have none.
fn entries(coordinator: &Coordinator, copies: &[Copy], lists: &[&str]) -> Value {
    let (teams, master) = (coordinator.shared.teams(), master(coordinator));
    let people = people(copies, lists, master.as_ref());
    let mut joined = json!({});
    for list in lists {
        let mut rows = Vec::new();
        for (copy, answer) in answered(copies) {
            let is_master = master.as_ref() == Some(&copy.id);
            for mut row in joins::objects(answer, list) {
                if persons(&row).is_some_and(|key| people.get(key) != Some(&copy.id)) {
                    continue;
                }
                joins::entry(&mut row, &copy.id, &copy.name, is_master);
                joins::managed(&mut row, &teams);
                row["id"] = json!("");
                rows.push(row);
            }
        }
        coordinator.homes.arrange(&mut rows);
        joined[*list] = json!(rows);
    }
    joined
}

fn files(
    coordinator: &Coordinator,
    copies: &[Copy],
) -> Vec<vendetta_protocol::project_file::FileStatus> {
    let records = coordinator.registry.records().into_iter();
    let names: Vec<String> = records.map(|record| record.name).collect();
    joins::files(taken(copies), None, "", &names)
}

fn taken(copies: &[Copy]) -> Vec<(String, String, Value)> {
    answered(copies)
        .map(|(copy, answer)| (copy.id.clone(), copy.name.clone(), answer.clone()))
        .collect()
}

fn projects(coordinator: &Coordinator, copies: &[Copy]) -> Value {
    let records = coordinator.registry.records();
    let mut answered = taken(copies);
    // A project's record is taken as the first lists it: one that is up to
    // date, the Master's worker before the others.
    let master = master(coordinator);
    answered.sort_by_key(|(id, _, _)| {
        let behind = copies
            .iter()
            .any(|copy| copy.id == *id && copy.why.is_some());
        (behind, Some(id) != master.as_ref())
    });
    for (id, _, listing) in &mut answered {
        // A host another worker made makes no runs.
        if records
            .iter()
            .any(|record| record.id == *id && record.made())
        {
            joins::leave_out_made_runs(listing);
        }
        if let Some(why) = copies
            .iter()
            .find(|copy| copy.id == *id)
            .and_then(|copy| copy.why)
            && coordinator.router.link(id).is_err()
        {
            joins::unreachable(listing, why);
        }
    }
    let unanswered = copies.iter().filter(|copy| copy.answer.is_none());
    let unanswered = unanswered.map(|copy| joins::Unanswered {
        id: copy.id.clone(),
        name: copy.name.clone(),
        why: copy.why.unwrap_or(NOT_LINKED).to_owned(),
        linked: coordinator.router.link(&copy.id).is_ok(),
    });
    let runs = records.iter().filter(|record| record.run.is_some());
    let runs: Vec<String> = runs.map(|record| record.id.clone()).collect();
    let known = coordinator.projects.places(&coordinator.registry.list());
    let mut listing = json!({"projects": [], "runs": []});
    joins::projects(&mut listing, answered, unanswered.collect(), &known, &runs);
    let apart = records
        .iter()
        .filter(|record| record.run.is_some() || record.made());
    let apart: Vec<String> = apart.map(|record| record.id.clone()).collect();
    // An app's launch goes to one worker, which may not know the place yet in an update.
    let knows = |id: &str| (coordinator.registry).speaks(id, HARNESSES_PROTOCOL);
    if super::plugins::pick(coordinator).is_some_and(|(id, _)| knows(&id)) {
        joins::offer_auto(&mut listing, &apart);
    }
    listing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overview_without_the_masters_answer_says_what_is_unknown() {
        let board: Dashboard = serde_json::from_value(unknown_board()).unwrap();
        assert!(!board.schedules.available && !board.tasks.available);
        assert!(board.tasks.message.is_some());
    }

    #[test]
    fn only_the_owners_own_computers_tell_of_peoples_agents() {
        const WORKER: &str = "00112233aabbccdd";
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "s");
        let theirs = vendetta_protocol::peer_key("ana", &own).unwrap();
        for (method, field) in [("list_agents", "agents"), ("list_history", "entries")] {
            let answer = json!({field: [{"conversation_key": own}, {"conversation_key": theirs}]});
            let keys = |owners| -> Vec<Value> {
                let listed = listed(WORKER, owners, method, answer.clone());
                let rows = listed[field].as_array().unwrap().iter();
                rows.map(|row| row["conversation_key"].clone()).collect()
            };
            let wrapped = |key| json!(vendetta_protocol::relayed_key(WORKER, key).unwrap());
            assert_eq!(keys(true), [wrapped(&own), wrapped(&theirs)]);
            assert_eq!(keys(false), [wrapped(&own)]);
        }
    }

    #[test]
    fn a_persons_agent_is_shown_from_a_computer_that_is_up_to_date() {
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "s");
        let theirs = vendetta_protocol::peer_key("ana", &own).unwrap();
        let copy = |id: &str, why| {
            let key = vendetta_protocol::relayed_key(id, &theirs).unwrap();
            Copy {
                id: id.into(),
                name: id.into(),
                answer: Some(Arc::new(json!({"agents": [{"conversation_key": key}]}))),
                at_ms: 1,
                why,
            }
        };
        let (master, other) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        let shown = |why| {
            let copies = [copy(other, None), copy(master, why)];
            people(&copies, &["agents"], Some(&master.to_owned()))[&own].clone()
        };
        assert_eq!(shown(None), master);
        assert_eq!(shown(Some(NOT_LINKED)), other);
    }

    #[test]
    fn a_made_hosts_alerts_last_a_minute_and_a_few_are_sent_in_one() {
        let (now, start) = (1_000_000, Instant::now());
        let alert = |id: i64, at_ms: i64| {
            json!({"id": id, "at_ms": at_ms,
                "push": {"title": id.to_string(), "body": "", "expires_ms": i64::MAX}})
        };
        let mut pushed = Pushed::default();
        let mut sent = |mut rows: Vec<Value>, now_ms, at| {
            pushed.bound(&mut rows, now_ms, at);
            let sent = rows.iter().filter(|row| row["push"].is_object());
            sent.map(|row| (row["id"].clone(), row["push"]["expires_ms"].clone()))
                .collect::<Vec<_>>()
        };
        // Until a minute after it was made, the same at every read.
        let one = || vec![alert(0, now)];
        let until = vec![(json!(0), json!(now + LASTING))];
        assert_eq!(sent(one(), now, start), until);
        assert_eq!(sent(one(), now + 5, start), until);
        assert!(sent(one(), now + LASTING, start).is_empty());
        assert!(sent(vec![alert(1, i64::MAX)], now, start).is_empty());
        let many = || (1..40).map(|id| alert(id, now)).collect::<Vec<_>>();
        assert_eq!(sent(many(), now, start).len(), PUSHES - 1);
        assert_eq!(sent(many(), now, start).len(), PUSHES - 1);
        assert_eq!(sent(many(), now, start + MINUTE).len(), PUSHES);
    }

    #[test]
    fn a_host_that_is_not_the_owners_fills_a_bounded_part_over_all_lists() {
        use super::super::link::agents::Teller;
        let accept = Box::new(|| anyhow::bail!("Nothing asks here"));
        let link = Link::new(vendetta_link::Side::Listener, accept, Box::new(|_| ())).0;
        let joined = Joined::default();
        joined.linked("lab", &link);
        let rows = json!([{"title": "x".repeat(CONTAINED / 2)}]);
        let tell = |list: &str| {
            let line = Teller::default().line(&rows, false).unwrap();
            joined.told(("lab", "lab"), false, &link, list, line);
            let state = joined.lock();
            state.workers["lab"].lists[list].too_much
        };
        assert!(!tell("live"));
        assert!(tell("alerts"), "both are more than it may fill");
    }

    #[test]
    fn a_list_found_wrong_is_not_the_present_one_until_it_is_told_anew() {
        use super::super::link::agents::Teller;
        let rows = json!([{"title": "one"}]);
        let (mut teller, mut kept) = (Teller::default(), Kept::default());
        kept.copy.take(teller.line(&rows, false).unwrap());
        kept.heard = Some(Instant::now());
        assert_eq!(kept.why(), None);
        teller.line(&rows, true).unwrap();
        kept.copy.take(teller.line(&rows, true).unwrap());
        assert_eq!(kept.why(), Some(WRONG));
        teller.again();
        kept.copy.take(teller.line(&rows, false).unwrap());
        assert_eq!(kept.why(), None);
    }

    /// Its record is what the list was begun with, and no worker is enrolled here.
    #[test]
    fn a_contained_worker_that_has_just_left_offers_no_run_nor_project_file() {
        use super::super::{link::agents::Teller, registry::tests::record};
        const LAB: &str = "00112233aabbccdd";
        let accept = Box::new(|| anyhow::bail!("Nothing asks here"));
        let link = Link::new(vendetta_link::Side::Listener, accept, Box::new(|_| ())).0;
        let joined = Joined::default();
        joined.linked(LAB, &link);
        for (method, answer) in [
            (
                "list_projects",
                json!({"runs": [{"kind": "svc"}], "projects": [{"id": "p",
                    "places": [{"place": "host", "kind": "host"},
                               {"place": "svc", "kind": "run"}]}]}),
            ),
            (
                "project_files",
                json!({"files": [{"folder": "/svc", "agents": []}]}),
            ),
        ] {
            let rows = lists::list(method).unwrap().rows(answer);
            let line = Teller::default().line(&rows, true).unwrap();
            assert!(joined.told((LAB, "lab"), false, &link, method, line));
            let read = |made: bool| {
                let record = Record {
                    provisioned_by: made.then(|| "maker".into()),
                    ..record(LAB, "lab")
                };
                joined.of(&record, method, &json!({}))["result"].to_string()
            };
            assert!(read(false).contains("svc"), "{method}: an owner's does");
            let left = read(true);
            assert!(left != "null" && !left.contains("svc"), "{method}: {left}");
        }
    }

    /// Whoever read it meanwhile heard why it is not here, and reads it again.
    #[test]
    fn a_list_that_is_right_again_is_news_though_nothing_changed() {
        use super::super::link::agents::Teller;
        let accept = Box::new(|| anyhow::bail!("Nothing asks here"));
        let link = Link::new(vendetta_link::Side::Listener, accept, Box::new(|_| ())).0;
        let joined = Joined::default();
        joined.linked("lab", &link);
        let rows = json!([{"title": "one"}]);
        let mut teller = Teller::default();
        let mut tell = |again: bool| {
            if again {
                joined.linked("lab", &link);
                teller.again();
            }
            let line = teller.line(&rows, true).unwrap();
            joined.told(("lab", "lab"), true, &link, "live", line)
        };
        assert!(tell(false));
        assert!(!tell(false), "the same is no news");
        assert!(tell(true));
        assert!(!tell(false));
    }

    #[test]
    fn a_workers_notes_are_news_after_its_first_read() {
        const WORKER: &str = "00112233aabbccdd";
        let key = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "a");
        let key = vendetta_protocol::worker_key(WORKER, &key).unwrap();
        let note = |id: u64| json!({"id": id, "conversation_key": key, "text": id.to_string()});
        let mut filed = Vec::new();
        let mut read = |last, notes: Value| {
            file_notes(WORKER, last, &json!({"notes": notes}), |note| {
                filed.push(note["id"].as_u64().unwrap())
            })
        };
        assert_eq!(read(None, json!([note(1), note(2)])), 2);
        assert_eq!(read(Some(2), json!([note(1), note(2), note(3)])), 3);
        // Its worker restarted: its numbers begin again.
        assert_eq!(read(Some(3), json!([note(1)])), 1);
        assert_eq!(read(Some(1), json!([note(1), note(2)])), 2);
        assert_eq!(filed, [3, 2]);
    }
}
