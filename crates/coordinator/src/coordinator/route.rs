//! Routing on the coordinator: each linked worker's link, the listings of
//! the others merged for whichever worker asks, and a call about one
//! worker's agent sent to that worker, its keys unwrapped there and wrapped
//! again on the way back (`worker:ID:inner`). The worker runs what the
//! coordinator sends as its owner's calls; each worker checked its own
//! caller's rights before asking.
//!
//! Routing reads only what the calls name: the method, and the keys and
//! handles in their arguments. A listing's entries pass through as the
//! worker wrote them, keys wrapped.

use super::{
    agents::News,
    link::{Lease, Link, Unsent, agents},
    policy,
    registry::Registry,
    shared::Stores,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_people::people::remote::{Wrapping, run_time};
use vendetta_protocol::reach::{Reach, reach};
use vendetta_protocol::rpc::coordinator::{
    FleetCall, WORKER_REMOVED, WORKER_UNCERTAIN, valid_worker_id,
};
use vendetta_protocol::secrets::{Changed, SECRET_REQUESTS};
use vendetta_protocol::{
    Event, prompt_lines::Own, prompt_worker, relayed_key, rpc::control::TeamUpdate,
    worker_identity, worker_key, worker_prompt,
};
use vendetta_protocol_rt::deadline;

/// The listing asked of the owner's own computers alone, no host one of them made.
pub const HARNESS_LIMITS: &str = "harness_limits";

/// The listings a worker may ask the fleet's of, beside those the coordinator
/// has copies of (`Joined::others`). Of `list_history` these are the
/// conversations named by key.
pub(crate) const LISTINGS: &[&str] = &[
    HARNESS_LIMITS,
    "launch_options",
    "list_agents",
    "list_history",
    "list_sandboxes",
    "resources_snapshot",
    "schedule_history",
    "secret_requests",
];

/// What one worker asks of another by its name or id, beside what `reach` says
/// runs where it is asked ([`Reach::At`]) or on who gave the id it names
/// ([`Reach::Given`]).
const WORKER_CALLS: &[&str] = &[
    "create_agent",
    "read_final",
    "run_schedule",
    "service_call",
    "trigger_schedule",
    "ui_call",
    "ui_page",
];
/// What another worker asks of the Master's: starting it, and the command
/// feed's prompt to it.
const MASTER_CALLS: &[&str] = &["start_master", "master_feed"];

/// How each listing call is bounded: a worker slow to answer is left out.
const LISTING_TIME: Duration = Duration::from_secs(10);
/// How long a worker has for its approval cards, its channel's hello included:
/// the owner's press on another waits for them. `VENDETTA_TEST_SECRET_CARDS_MS`
/// in a test.
fn cards_time() -> Duration {
    vendetta_protocol::deadline("SECRET_CARDS", Duration::from_secs(2))
}

/// How one worker's answers are made safe for another: every key wrapped
/// with its id, paths on its side that another could open removed.
pub const WRAPPING: Wrapping = Wrapping {
    key: worker_key,
    prompt: worker_prompt,
    prompt_of: prompt_worker,
    marker: "worker",
    removed: &["image_refs", "local_root"],
    emptied: &[],
};

/// [`WRAPPING`] for the coordinator's own app, which shows the agents of people
/// who share with a worker too: its keys of them are wrapped, not dropped.
pub(super) const RELAYED: Wrapping = Wrapping {
    key: relayed_key,
    ..WRAPPING
};

/// Fields of a call's arguments that may hold keys, unwrapped on the way in.
const KEY_ARGS: &[&str] = &[
    "key",
    "process_key",
    "conversation_key",
    "agent",
    "agents",
    "manager",
    "managers",
    "members",
    "previous",
    "current",
];

struct Session {
    name: String,
    link: Arc<Link>,
}

pub struct Router {
    /// Names a worker that is not linked, for a refusal.
    registry: Arc<Registry>,
    sessions: Mutex<HashMap<String, Session>>,
    agents: super::agents::Agents,
    /// When each contained worker told each manager last: `(worker, manager)`.
    updates: Mutex<HashMap<(String, String), VecDeque<Told>>>,
}

/// When a team update went, and its request id: asked again after a cut, it
/// counts once.
type Told = (Instant, Option<String>);

/// The team updates one contained worker sends one manager in a minute. Its
/// relay sends three at most, and idle notices and reminders beside them.
const UPDATES_A_MINUTE: usize = 6;
const MINUTE: Duration = Duration::from_secs(60);

impl Router {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self {
            registry,
            sessions: Mutex::default(),
            agents: Default::default(),
            updates: Mutex::default(),
        }
    }

    /// Worker `id`'s newest link. One it replaces ends at once, with every
    /// channel on it, so nothing waits on a link its worker left.
    pub fn add(&self, id: &str, name: &str, link: Arc<Link>) {
        self.agents.linked(id, &link);
        let older = self.sessions.lock().unwrap().insert(
            id.to_owned(),
            Session {
                name: name.to_owned(),
                link: link.clone(),
            },
        );
        if let Some(older) = older
            && !Arc::ptr_eq(&older.link, &link)
        {
            eprintln!("Coordinator: worker {name} linked again; its older link ends");
            older.link.request_suspend();
        }
    }

    /// Drops `link` as worker `id`'s, unless a newer one replaced it.
    pub fn remove(&self, id: &str, link: &Arc<Link>) {
        self.agents.left(id, link, self.registry.name(id).is_some());
        let mut sessions = self.sessions.lock().unwrap();
        if sessions
            .get(id)
            .is_some_and(|session| Arc::ptr_eq(&session.link, link))
        {
            sessions.remove(id);
        }
    }

    /// Worker `id`'s link, whatever Vendetta it runs: for what the coordinator
    /// tells it of its own.
    pub fn linked(&self, id: &str) -> Option<Arc<Link>> {
        let sessions = self.sessions.lock().unwrap();
        sessions.get(id).map(|session| session.link.clone())
    }

    /// Worker `id`'s link for another's call, refused to one that needs its
    /// update.
    pub fn link(&self, id: &str) -> Result<Arc<Link>> {
        let link = self.linked(id);
        self.registry.current(id)?;
        link.with_context(|| match self.registry.name(id) {
            Some(name) => {
                format!("worker_unreachable: {name} is not linked to the coordinator now")
            }
            None => WORKER_REMOVED.into(),
        })
    }

    /// Every linked worker, those that need their update too: `(id, name, link)`.
    pub fn all(&self) -> Vec<(String, String, Arc<Link>)> {
        self.others("")
    }

    fn others(&self, except: &str) -> Vec<(String, String, Arc<Link>)> {
        let mut others: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| id.as_str() != except)
            .map(|(id, session)| (id.clone(), session.name.clone(), session.link.clone()))
            .collect();
        others.sort_by(|a, b| a.1.cmp(&b.1));
        others
    }

    /// Worker `id` told its list of agents, or what changed in it.
    pub(super) fn told(&self, id: &str, name: &str, link: &Arc<Link>, told: agents::Told) -> News {
        let owners = self.registry.is_owner_worker(id);
        let news = self.agents.told(id, name, link, told, owners);
        if news == News::Everyone {
            self.event(id, Event::Agents);
        }
        news
    }

    /// Waits up to `most` while the agents of a worker linked beside `caller` are
    /// on their way.
    pub(super) fn wait_for_agents(&self, caller: &str, most: Duration) {
        let mut others = self.others(caller);
        others.retain(|(id, _, _)| self.registry.current(id).is_ok());
        (self.agents).wait(most, |id| others.iter().any(|(other, ..)| other == id));
    }

    /// The processes worker `id` lists in the conversation `key` names there.
    pub(super) fn processes(&self, id: &str, key: &str) -> Vec<String> {
        self.agents.processes(id, key)
    }

    /// Worker `id` answered that it deleted the conversation of `processes`.
    pub(super) fn deleted(&self, id: &str, processes: Vec<String>) {
        self.agents.deleted(id, processes);
    }

    /// Tells the others of each list that is no longer taken as right, nothing
    /// having been told of it for long.
    pub(super) fn quieted(&self) -> bool {
        let quieted = self.agents.quieted();
        for id in &quieted {
            let name = self.registry.name(id).unwrap_or_default();
            eprintln!("Coordinator: {name} tells nothing of its agents, though it is linked");
            self.event(id, Event::Agents);
        }
        !quieted.is_empty()
    }

    /// Worker `id`'s agents as it last told them, its link up or not, by its
    /// own keys.
    pub fn last_agents(&self, id: &str) -> Option<super::agents::Last> {
        self.agents.last(id)
    }

    /// How many agents worker `id` lists now, without those of people who share
    /// with it, which run elsewhere; an error while that is not known.
    pub(super) fn agents_now(&self, id: &str) -> Result<usize> {
        let listed = self.agents.listed(id)?;
        Ok(listed["agents"].as_array().map_or(0, Vec::len))
    }

    /// Worker `id` is no longer enrolled.
    pub(super) fn forget(&self, id: &str) {
        self.agents.forget(id);
    }

    /// Worker `from`'s event, told to the others `policy::event` names: a key
    /// in it wrapped as `from`'s.
    pub fn event(&self, from: &str, event: Event) {
        let event = match event {
            Event::Transcript { process_key } => match worker_key(from, &process_key) {
                Some(process_key) => Event::Transcript { process_key },
                None => return,
            },
            Event::PersonNotes { conversation_key } => match worker_key(from, &conversation_key) {
                Some(conversation_key) => Event::PersonNotes { conversation_key },
                None => return,
            },
            // The coordinator's proxies' own to hear (`proxies.rs`).
            Event::ProxyTargets => return,
            // Its open requests are the others' to show, and nothing else of its secrets.
            Event::Secrets { changed } if changed.contains(&Changed::Requests) => Event::Secrets {
                changed: vec![Changed::Requests],
            },
            event if vendetta_base::link::wire::passed_on(&event) => event,
            _ => return,
        };
        let every = policy::event(&event) == policy::For::Every;
        for (id, _, link) in self.others(from) {
            if every || self.registry.is_owner_worker(&id) {
                link.event(&event);
            }
        }
    }

    /// A call from worker `caller` on a channel it opened, which
    /// `policy.rs` admitted.
    pub fn handle(
        &self,
        caller: &str,
        owner_caller: bool,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        match method {
            "fleet_list" => self.list(caller, owner_caller, params),
            _ => bail!("Unknown method {method} on the coordinator's link"),
        }
    }

    fn list(&self, caller: &str, owner_caller: bool, params: Value) -> Result<Value> {
        let method = params["method"].as_str().unwrap_or_default().to_owned();
        anyhow::ensure!(
            LISTINGS.contains(&method.as_str()),
            "Not a listing the fleet serves: {method}"
        );
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let mut others = self.others(caller);
        others.retain(|(id, _, _)| self.registry.current(id).is_ok());
        if method == HARNESS_LIMITS {
            others.retain(|(id, _, _)| self.registry.is_owner_worker(id));
        }
        let within = match method.as_str() {
            SECRET_REQUESTS => cards_time(),
            _ => LISTING_TIME * 2,
        };
        let workers: Vec<Value> = std::thread::scope(|scope| {
            let calls: Vec<_> = others
                .iter()
                .map(|(id, name, link)| {
                    let (method, args) = (&method, args.clone());
                    vendetta_instance::scoped(scope, move || -> Value {
                        let answer = match method.as_str() {
                            // Told as they change, so never asked for.
                            "list_agents" => self.agents.listed(id),
                            _ => deadline::by(Instant::now() + within, || {
                                link.lease_for_caller(owner_caller)?.call(
                                    method,
                                    args,
                                    LISTING_TIME,
                                )
                            }),
                        };
                        match answer {
                            Ok(result) => {
                                let owners = self.registry.is_owner_worker(id);
                                let result = listed(&WRAPPING, id, owners, method, result);
                                json!({"id": id, "name": name, "result": result})
                            }
                            // Linked but not answering: named, so the caller
                            // shows it unreachable rather than not at all.
                            Err(error) => {
                                let error = match error.downcast_ref::<Unsent>() {
                                    Some(unsent) => unsent.why().to_owned(),
                                    None => format!("{error:#}"),
                                };
                                json!({"id": id, "name": name, "error": error})
                            }
                        }
                    })
                })
                .collect();
            calls
                .into_iter()
                .filter_map(|call| call.join().ok())
                .collect()
        });
        Ok(json!({"workers": workers}))
    }

    /// The worker `call` is for, by its id: read once, from the agent's key or
    /// the call itself, `master` being the Master's. Refused when it is not one
    /// to ask so.
    pub fn named(&self, call: &FleetCall, master: Option<&str>) -> Result<String> {
        let method = call.method.as_str();
        let (id, may) = match (&call.key, &call.worker, call.master) {
            (Some(key), None, false) => {
                let (id, _) =
                    worker_identity(key).with_context(|| format!("Not a worker's key: {key}"))?;
                // A group's calls, and what a move asks, are the coordinator's own word there.
                let own = ["hello", "proxy_call", "chat_stands", "chat_takes"].contains(&method)
                    || method.starts_with("fleet_")
                    || vendetta_protocol::rpc::groups::CALLS.contains(&method);
                (id.to_owned(), !own)
            }
            (None, Some(worker), false) => {
                let may = WORKER_CALLS.contains(&method)
                    || matches!(reach(method), Some(Reach::At | Reach::Given(_)));
                let id = match valid_worker_id(worker) || !may {
                    true => worker.clone(),
                    false => self.registry.id_of(worker).with_context(|| {
                        format!("worker_unreachable: no worker {worker} is linked")
                    })?,
                };
                (id, may)
            }
            (None, None, true) => {
                let master = master.context("master_unknown: no worker runs the Master")?;
                (master.to_owned(), MASTER_CALLS.contains(&method))
            }
            _ => bail!("fleet_call names an agent, a worker, or the Master's worker"),
        };
        ensure!(may, "Not a call for the one it names: {method}");
        Ok(id)
    }

    /// Worker `caller`'s `call` on worker `to` ([`Self::named`]), one round trip
    /// there: its keys and prompts by that worker's own names, and its answer's
    /// by the fleet's. Its request id is made `caller`'s own, so that no two
    /// workers' meet where they are remembered.
    pub fn call(
        &self,
        caller: &str,
        owner_caller: bool,
        to: &str,
        mut call: FleetCall,
    ) -> Result<Value> {
        ensure!(
            !call.master || caller != to,
            "master_here: this worker runs the Master itself"
        );
        if call.params.is_null() {
            call.params = json!({});
        }
        let method = call.method.clone();
        let creates = method == "create_agent";
        // An owner's computer names a new manager's members wherever they run.
        let members = (creates && owner_caller)
            .then(|| call.params.get_mut("members").map(Value::take))
            .flatten();
        unwrap_keys(to, &mut call.params)?;
        // A manager on any worker, and those members: that worker's own keys
        // unwrapped, as the teams it shares hold them.
        if let Some(mut members) = members {
            for key in members.as_array_mut().into_iter().flatten() {
                own_again(to, key);
            }
            call.params["members"] = members;
        }
        if creates && let Some(manager) = call.params.get_mut("managed_by") {
            own_again(to, manager);
        }
        WRAPPING.unwrap_prompts(to, &method, &mut call.params);
        let within = run_time(&method, &call.params);
        let agent = (call.key.as_deref())
            .and_then(worker_identity)
            .map(|(_, inner)| inner.to_owned());
        // One that runs it again may be told before the answer is read.
        let ends = match &agent {
            Some(key) if method == "delete_agent" => self.agents.processes(to, key),
            _ => Vec::new(),
        };
        let asked = serde_json::to_value(FleetCall {
            key: agent,
            worker: None,
            master: false,
            caller: owner_caller.then_some(call.caller).flatten(),
            request_id: call.request_id.map(|id| scoped(caller, &id)),
            ..call
        })?;
        let mut answer = deadline::by(Instant::now() + within, || {
            let lease = self.link(to).and_then(|link| leased(&link, owner_caller));
            let mut lease = match lease {
                // A contained worker is told no other's name, nor whether it is enrolled.
                Err(_) if !owner_caller => bail!(
                    "worker_unreachable: its worker can't be reached through the coordinator now"
                ),
                lease => lease?,
            };
            passed(&mut lease, "fleet_call", asked, within)
        })?;
        if method == "delete_agent" && answer["deleted"] == true {
            self.agents.deleted(to, ends);
        }
        // The caller's own keys stay its own, and of what a worker has itself
        // one call answers with a key.
        if to != caller && (reach(&method) != Some(Reach::At) || method == "adopt_declared") {
            WRAPPING.wrap_answer(to, &method, &mut answer);
        }
        Ok(answer)
    }

    /// Contained worker `caller`'s one `fleet_call`: a team update to a
    /// manager with an agent of its own in its team. The manager's worker
    /// hears it is from `host`, not the owner's, and quotes it whole.
    pub fn team_update(
        &self,
        shared: &Stores,
        caller: &str,
        host: &str,
        call: FleetCall,
    ) -> Result<Value> {
        let refused = |why: &str| {
            format!(
                "{}: worker {caller} runs on a host another worker made, and {why}",
                vendetta_protocol::rpc::hosts::PROVISIONED_HOST
            )
        };
        let told = (call.method == policy::TO_OTHERS)
            .then(|| serde_json::from_value::<TeamUpdate>(call.params.clone()).ok())
            .flatten()
            .filter(|told| {
                told.update
                    && told.name == Own::TeamUpdate.name()
                    && told.request.is_none()
                    && call.key.as_ref() == Some(&told.manager)
            })
            .with_context(|| refused("tells another worker's agents team updates alone"))?;
        // It tells its own managers itself; carried, each would wait on it.
        ensure!(
            worker_identity(&told.manager).is_none_or(|(worker, _)| worker != caller),
            refused("that manager is its own")
        );
        ensure!(
            shared.has_member_on(&told.manager, caller),
            refused("no agent of its is in that manager's team")
        );
        ensure!(
            self.may_update(caller, &told.manager, &call.request_id, Instant::now()),
            refused("it told that manager enough this minute")
        );
        let told = TeamUpdate {
            host: Some(host.to_owned()),
            ..told
        };
        let update = FleetCall {
            method: policy::TO_OTHERS.to_owned(),
            params: serde_json::to_value(&told)?,
            key: Some(told.manager),
            request_id: call.request_id,
            ..Default::default()
        };
        self.call(caller, false, &self.named(&update, None)?, update)
    }

    /// Counts an update of `caller`'s to `manager` at `now`, unless that is
    /// one more than [`UPDATES_A_MINUTE`]; one asked again under its request
    /// `id` is counted already.
    fn may_update(&self, caller: &str, manager: &str, id: &Option<String>, now: Instant) -> bool {
        let mut updates = self.updates.lock().unwrap();
        updates.retain(|_, sent| {
            while sent.front().is_some_and(|(at, _)| now - *at >= MINUTE) {
                sent.pop_front();
            }
            !sent.is_empty()
        });
        let sent = updates
            .entry((caller.to_owned(), manager.to_owned()))
            .or_default();
        if id.is_some() && sent.iter().any(|(_, counted)| counted == id) {
            return true;
        }
        let may = sent.len() < UPDATES_A_MINUTE;
        if may {
            sent.push_back((now, id.clone()));
        }
        may
    }
}

/// Worker `id`'s answer to a listing, its keys wrapped as its. Of a project
/// file only its agents' conversations are keys (a `manager` there is an id in
/// the file), and one placed on another worker is that worker's already. A
/// made host (none of the `owners`) runs no project file, so it lists none.
/// An alert may be another worker's agent's, as an owner's worker says.
pub(super) fn listed(
    wrapping: &Wrapping,
    id: &str,
    owners: bool,
    method: &str,
    mut listing: Value,
) -> Value {
    if method == "alerts" && owners {
        let chats: Vec<Value> = (listing["alerts"].as_array().into_iter().flatten())
            .map(|alert| alert["conversation_key"].clone())
            .collect();
        wrapping.wrap_answer(id, method, &mut listing);
        let alerts = listing["alerts"].as_array_mut().into_iter().flatten();
        for (alert, chat) in alerts.zip(chats) {
            let elsewhere = chat.as_str().and_then(worker_identity);
            if elsewhere.is_some_and(|(worker, _)| worker != id) {
                alert["conversation_key"] = chat;
            }
        }
        return listing;
    }
    if method != "project_files" {
        wrapping.wrap_answer(id, method, &mut listing);
        return listing;
    }
    if !owners {
        return json!({"files": []});
    }
    fn each<'a>(value: &'a mut Value, field: &str) -> impl Iterator<Item = &'a mut Value> {
        let entries = value.get_mut(field).and_then(Value::as_array_mut);
        entries.into_iter().flatten()
    }
    let wrap = |agent: &mut Value| {
        if let Some(Value::String(key)) = agent.get_mut("conversation_key")
            && worker_identity(key).is_none()
        {
            agent["conversation_key"] = json!(worker_key(id, key));
        }
    };
    for file in each(&mut listing, "files") {
        each(file, "agents").for_each(wrap);
        each(file, "pending")
            .filter_map(|item| item.get_mut("agent"))
            .for_each(wrap);
    }
    listing
}

/// A channel into a worker for one call of another's. Without one nothing was
/// sent, and the error says that the worker cannot be reached.
fn leased(link: &Arc<Link>, owner_caller: bool) -> Result<Lease> {
    link.lease_for_caller(owner_caller)
        .map_err(|error| unsent(&error))
}

/// `error` as the asking worker is told it when it came before the call was
/// sent: with the code it has, or `worker_unreachable`. The link's own error
/// names its other end the coordinator, which here is the worker.
pub(super) fn unsent(error: &anyhow::Error) -> anyhow::Error {
    let said = match error.downcast_ref::<Unsent>() {
        Some(unsent) => unsent.why().to_owned(),
        None => format!("{error:#}"),
    };
    let coded = said.split_once(": ").is_some_and(|(code, _)| {
        code.contains('_') && code.bytes().all(|b| b == b'_' || b.is_ascii_lowercase())
    });
    match coded {
        true => anyhow::anyhow!("{said}"),
        false => anyhow::anyhow!("worker_unreachable: {said}"),
    }
}

/// `error` of a call over a worker's channel: that worker's own refusal, or
/// that its link went before the call did.
fn refused(error: anyhow::Error) -> anyhow::Error {
    match error.is::<Unsent>() {
        true => unsent(&error),
        false => error,
    }
}

/// Another's call, passed on over `lease`: one whose answer did not come may
/// have run, in words, all of an error that crosses to the asking worker. A
/// worker of a release without a read may have nothing to tell, which is an answer.
pub(super) fn passed(
    lease: &mut Lease,
    method: &str,
    args: Value,
    within: Duration,
) -> Result<Value> {
    let asked = args["method"].as_str().unwrap_or_default().to_owned();
    let answer = lease.call(method, args, within);
    if let Err(error) = &answer
        && let Some(none) =
            vendetta_protocol::rpc::conversation::without_it(&asked, &format!("{error:#}"))
    {
        return Ok(none);
    }
    answer.map_err(|error| {
        if vendetta_protocol_rt::uncertain(&error) {
            anyhow::anyhow!("{WORKER_UNCERTAIN}: {error:#}; it may have run")
        } else {
            refused(error)
        }
    })
}

/// Request `id` of worker `caller`'s, as the worker that remembers it knows it.
pub(super) fn scoped(caller: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{caller}\0{id}"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `key` as worker `to` names it: its own unwrapped, another's as it is.
fn own_again(to: &str, key: &mut Value) {
    if let Value::String(key) = key
        && let Some((owner, inner)) = worker_identity(key)
        && owner == to
    {
        *key = inner.to_owned();
    }
}

/// The keys `args` names, each worker `id`'s own again; another's is refused.
pub(super) fn unwrap_keys(id: &str, args: &mut Value) -> Result<()> {
    let unwrap = |key: &mut String| -> Result<()> {
        if let Some((owner, inner)) = worker_identity(key) {
            anyhow::ensure!(
                owner == id,
                "worker_unsupported: a call naming agents of two workers"
            );
            *key = inner.to_owned();
        }
        Ok(())
    };
    for field in KEY_ARGS {
        match args.get_mut(*field) {
            Some(Value::String(key)) => unwrap(key)?,
            Some(Value::Array(keys)) => {
                for key in keys {
                    if let Value::String(key) = key {
                        unwrap(key)?;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(ctx) = args.get_mut("context").and_then(Value::as_object_mut) {
        for field in ["conversation_key", "process_key"] {
            if let Some(key) = ctx.get_mut(field) {
                own_again(id, key);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::link::wire::Line;
    use vendetta_protocol::Frame;

    #[test]
    fn keys_are_the_named_workers_and_no_others() {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let a = worker_key("00112233aabbccdd", &inner).unwrap();
        let b = worker_key("ffeeddccbbaa9988", &inner).unwrap();
        let mut args = json!({"conversation_key": a, "agents": [a, "plain"], "text": a});
        unwrap_keys("00112233aabbccdd", &mut args).unwrap();
        assert_eq!(args["conversation_key"], json!(inner));
        assert_eq!(args["agents"], json!([inner, "plain"]));
        // Only the fields that hold keys are read: a prompt's text is the prompt.
        assert_eq!(args["text"], json!(a));
        let mut mixed = json!({"agents": [a, b]});
        assert!(unwrap_keys("00112233aabbccdd", &mut mixed).is_err());
    }

    #[test]
    fn a_project_file_names_the_agents_it_placed_on_another_worker() {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let own = worker_key("00112233aabbccdd", &inner).unwrap();
        let elsewhere = worker_key("ffeeddccbbaa9988", &inner).unwrap();
        let agents = json!([{"id": "own", "conversation_key": inner},
            {"id": "placed", "conversation_key": elsewhere}, {"id": "none", "manager": "own"}]);
        let pending = json!([{"kind": "agent", "id": "added",
            "agent": {"id": "added", "conversation_key": inner, "manager": "own"}}]);
        let listing = json!({"files": [{"folder": "/none"},
            {"agents": agents, "pending": pending}]});
        let wrapped = |owners, method| {
            let listing = listing.clone();
            listed(&WRAPPING, "00112233aabbccdd", owners, method, listing)
        };
        // Every other word of the file is as it was written.
        let mut expected = listing.clone();
        expected["files"][1]["agents"][0]["conversation_key"] = json!(own);
        expected["files"][1]["pending"][0]["agent"]["conversation_key"] = json!(own);
        assert_eq!(wrapped(true, "project_files"), expected);
        // Any other listing names a worker's own alone.
        let other = &wrapped(true, "list_agents")["files"][1]["agents"];
        assert!(other[1]["conversation_key"].is_null());
        // A made host runs no project file.
        assert_eq!(wrapped(false, "project_files"), json!({"files": []}));
    }

    #[test]
    fn an_alert_names_the_agent_of_another_worker_it_belongs_to() {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let own = worker_key("00112233aabbccdd", &inner).unwrap();
        let elsewhere = worker_key("ffeeddccbbaa9988", &inner).unwrap();
        let chats = |owners| {
            let of = |key: &str| json!({"id": 1, "conversation_key": key});
            let alerts = json!({"alerts": [of(&inner), of(&elsewhere), of(&own), {"id": 2}]});
            let listed = listed(&WRAPPING, "00112233aabbccdd", owners, "alerts", alerts);
            [0, 1, 2, 3].map(|at| listed["alerts"][at]["conversation_key"].clone())
        };
        let none = Value::Null;
        assert_eq!(
            chats(true),
            [json!(own), json!(elsewhere), none.clone(), none.clone()]
        );
        // A made host names its own agents alone.
        assert_eq!(chats(false), [json!(own), none.clone(), none.clone(), none]);
    }

    /// The coordinator's proxies and plugins start with the first worker that
    /// links, its update still to come; no other worker's call reaches it.
    #[test]
    fn one_that_needs_its_update_is_linked_for_the_coordinator_alone() {
        use super::super::registry::tests::{hello, record};
        let dir = tempfile::tempdir().unwrap();
        let build = vendetta_protocol::BuildInfo::default();
        let file = dir.path().join("workers.json");
        let registry = Arc::new(Registry::open(file, build, Box::new(|_| {})).unwrap());
        let id = "00112233aabbccdd";
        registry.enroll(record(id, "old"), "token").unwrap();
        let spoken = vendetta_protocol::rpc::coordinator::WORKERS_PROTOCOL - 1;
        let hello = vendetta_protocol::rpc::coordinator::LinkHello {
            protocol: spoken,
            ..hello(id, "token", "b1")
        };
        registry.link(&hello).unwrap();
        let router = Router::new(registry);
        let (link, lines) = Link::new(
            vendetta_link::Side::Listener,
            Box::new(|| bail!("no channel of the worker's")),
            Box::new(|_| {}),
        );
        router.add(id, "old", link);
        assert!(router.linked(id).is_some());
        assert_eq!(router.all().len(), 1);
        let refused = format!("{:#}", router.link(id).err().unwrap());
        assert!(refused.contains("old needs the update"), "{refused}");
        let asked = json!({"method": "list_agents", "params": {}});
        let listed = router.handle("mac", true, "fleet_list", asked).unwrap();
        assert_eq!(listed, json!({"workers": []}));
        assert!(lines.try_recv().is_none(), "it was asked");
    }

    /// A worker's link that ends with a channel said hello on, and nothing
    /// asked over it yet: the worker is out of reach, in the coordinator's
    /// words. A refusal in the worker's own stays as it said it.
    #[test]
    fn a_call_whose_worker_left_before_it_went_names_that_worker() {
        let (link, lines) = Link::new(
            vendetta_link::Side::Listener,
            Box::new(|| bail!("no channel of the worker's")),
            Box::new(|_| {}),
        );
        // The worker's answer to the next it is asked.
        let answer = |error: Option<&str>| {
            loop {
                let Some(line) = lines.try_recv() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                let Line::Frame { c, frame } = Line::parse(&line).unwrap() else {
                    continue;
                };
                let Ok(Frame::Request { id, .. }) = serde_json::from_str(frame.get()) else {
                    panic!("{}", frame.get());
                };
                let (result, error) = (Some(json!({})), error.map(str::to_owned));
                let frame = Frame::Response { id, result, error };
                let frame = serde_json::value::to_raw_value(&frame).unwrap();
                link.received(Line::Frame { c, frame }).unwrap();
                break;
            }
        };
        let within = Duration::from_secs(10);
        let ask = |lease: &mut Lease| {
            let refused = passed(lease, "jobs", json!({}), within).unwrap_err();
            format!("{refused:#}")
        };
        std::thread::scope(|scope| {
            let leasing = scope.spawn(|| leased(&link, true));
            answer(None);
            let mut lease = leasing.join().unwrap().unwrap();
            let own = "coordinator_unreachable: it holds the projects";
            let asking = scope.spawn(|| {
                let said = ask(&mut lease);
                (lease, said)
            });
            answer(Some(own));
            let (mut lease, said) = asking.join().unwrap();
            assert_eq!(said, own);
            link.close();
            assert_eq!(ask(&mut lease), "worker_unreachable: the link is down");
        });
    }

    #[test]
    fn a_workers_answer_is_wrapped_as_its_own() {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let mut listing =
            json!({"agents": [{"process_key": inner, "image_refs": ["/x"], "cwd": "/w"}]});
        WRAPPING.wrap("00112233aabbccdd", &mut listing);
        let entry = &listing["agents"][0];
        assert_eq!(
            worker_identity(entry["process_key"].as_str().unwrap()),
            Some(("00112233aabbccdd", inner.as_str()))
        );
        assert!(entry.get("image_refs").is_none());
        assert_eq!(entry["cwd"], json!("/w"));
    }

    #[test]
    fn an_update_asked_again_under_its_id_spends_the_minutes_share_once() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            vendetta_protocol::BuildInfo::default(),
            Box::new(|_| {}),
        );
        let router = Router::new(Arc::new(registry.unwrap()));
        let now = Instant::now();
        let may = |id: Option<&str>| router.may_update("made", "m", &id.map(str::to_owned), now);
        for _ in 0..UPDATES_A_MINUTE * 2 {
            assert!(may(Some("cut off")));
        }
        for _ in 1..UPDATES_A_MINUTE {
            assert!(may(None));
        }
        assert!(!may(None) && !may(Some("another")));
        assert!(may(Some("cut off")), "it may have run: asked again still");
    }

    /// It asks both itself, over the link; a message that waited is handed on by the chat's computer.
    #[test]
    fn what_a_move_asks_is_the_coordinators_own_question() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            vendetta_protocol::BuildInfo::default(),
            Box::new(|_| {}),
        );
        let router = Router::new(Arc::new(registry.unwrap()));
        let named = |method: &str| {
            let chat = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "chat");
            let key = vendetta_protocol::worker_key("00112233aabbccdd", &chat).unwrap();
            let call = json!({"key": key, "method": method, "params": {"agent": key}});
            router.named(&serde_json::from_value(call).unwrap(), None)
        };
        for method in ["chat_stands", "chat_takes"] {
            let refused = format!("{:#}", named(method).unwrap_err());
            assert!(refused.starts_with("Not a call for the one"), "{refused}");
        }
        assert_eq!(named("take_waiting").unwrap(), "00112233aabbccdd");
    }

    #[test]
    fn a_call_that_names_a_worker_is_about_what_that_worker_gave_an_id() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            vendetta_protocol::BuildInfo::default(),
            Box::new(|_| {}),
        );
        let router = Router::new(Arc::new(registry.unwrap()));
        let of_worker = |method, params| {
            let call = json!({"worker": "00112233aabbccdd", "method": method, "params": params});
            let call: FleetCall = serde_json::from_value(call).unwrap();
            let named = router.named(&call, None);
            let answer = named.and_then(|to| router.call("mac", true, &to, call));
            format!("{:#}", answer.unwrap_err())
        };
        for (method, params) in [
            ("prompts", json!({"prompts": ["5f-1"]})),
            ("cancel_prompt", json!({"prompt": "5f-1"})),
            ("cancel_alert", json!({"id": 3})),
            ("secret_decide", json!({"request": "9c", "allow": false})),
        ] {
            let unlinked = of_worker(method, params);
            assert!(unlinked.starts_with("worker_unreachable:"), "{unlinked}");
        }
        let agents = of_worker("send_message", json!({"id": "a", "text": "x"}));
        assert!(agents.starts_with("Not a call for the one"), "{agents}");
    }
}
