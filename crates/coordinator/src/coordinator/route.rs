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
    link::{Lease, Link, Unsent, agents::Told},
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
use vendetta_people::people::remote::{FLEET, Wrapping};
use vendetta_protocol::reach::{Reach, reach};
use vendetta_protocol::rpc::coordinator::WORKER_UNCERTAIN;
use vendetta_protocol::secrets::{Changed, SECRET_REQUESTS};
use vendetta_protocol::{
    Event, prompt_lines::Own, prompt_worker, rpc::control::TeamUpdate, worker_identity, worker_key,
    worker_prompt,
};
use vendetta_protocol_rt::deadline;

/// The listings a worker may ask the fleet's of.
pub(crate) const LISTINGS: &[&str] = &[
    "list_agents",
    "list_history",
    "list_sandboxes",
    "overview",
    "resources_snapshot",
    "list_projects",
    "alerts",
    "live",
    "notifications",
    "agent_notes",
    "project_files",
    "schedule_history",
    "secret_requests",
];

/// What another worker asks of the Master's: starting it, and the command
/// feed's prompt to it.
pub(crate) const MASTER_CALLS: &[&str] = &["start_master", "master_feed"];

/// How each listing call is bounded: a worker slow to answer is left out.
const LISTING_TIME: Duration = Duration::from_secs(10);
/// How long a worker has for its approval cards, its channel's hello included:
/// the owner's press on another waits for them. `VENDETTA_TEST_SECRET_CARDS_MS`
/// in a test.
fn cards_time() -> Duration {
    vendetta_protocol::deadline("SECRET_CARDS", Duration::from_secs(2))
}

/// How long a worker has for `method`, a call on what it has itself, as a
/// sandbox's start. `VENDETTA_TEST_FLEET_HOST_MS` in a test.
fn host_time(method: &str) -> Duration {
    match method {
        // A page someone waits for.
        "page_state" | "read_page" | "save_page_state" => FLEET.timeout(method, &Value::Null),
        _ => vendetta_protocol::deadline("FLEET_HOST", FLEET.long),
    }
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
    updates: Mutex<HashMap<(String, String), VecDeque<Instant>>>,
}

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

    /// Worker `id`'s newest link, which speaks `protocol`. One it replaces ends at once, with every
    /// channel on it, so nothing waits on a link its worker left.
    pub fn add(&self, id: &str, name: &str, link: Arc<Link>, protocol: u32) {
        self.agents.linked(id, &link, protocol);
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

    pub fn link(&self, id: &str) -> Result<Arc<Link>> {
        let sessions = self.sessions.lock().unwrap();
        let link = sessions.get(id).map(|session| session.link.clone());
        drop(sessions);
        link.with_context(|| match self.registry.name(id) {
            Some(name) => {
                format!("worker_unreachable: {name} is not linked to the coordinator now")
            }
            None => "worker_unreachable: its worker is not one of the coordinator's".into(),
        })
    }

    /// Every linked worker: `(id, name, link)`.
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
    pub(super) fn told(&self, id: &str, name: &str, link: &Arc<Link>, told: Told) {
        if self.agents.told(id, name, link, told) {
            self.event(id, Event::Agents);
        }
    }

    /// Tells the others of each list that is no longer taken as right, nothing
    /// having been told of it for long.
    pub(super) fn quieted(&self) {
        for id in self.agents.quieted() {
            eprintln!("Coordinator: worker {id} tells nothing of its agents, though it is linked");
            self.event(&id, Event::Agents);
        }
    }

    /// Worker `id`'s agents as it last told them, its link up or not, by its
    /// own keys.
    pub fn last_agents(&self, id: &str) -> Option<super::agents::Last> {
        self.agents.last(id)
    }

    /// Worker `id` is no longer enrolled.
    pub(super) fn forget(&self, id: &str) {
        self.agents.forget(id);
    }

    /// Worker `from`'s event, told to the others `policy::event` names: a
    /// transcript's key wrapped as `from`'s.
    pub fn event(&self, from: &str, event: Event) {
        let event = match event {
            Event::Transcript { process_key } => match worker_key(from, &process_key) {
                Some(process_key) => Event::Transcript { process_key },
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
            "fleet_call" => self.call(owner_caller, params),
            "fleet_create" => self.create(caller, params),
            "fleet_schedule" => self.schedule(caller, params),
            "fleet_host" => self.host(owner_caller, params),
            "fleet_final" => self.final_text(params),
            _ => bail!("Unknown method {method} on the coordinator's link"),
        }
    }

    /// The full text of a reply on worker `worker`, its reference that
    /// worker's own again; the answer wrapped as its.
    fn final_text(&self, params: Value) -> Result<Value> {
        let worker = params["worker"]
            .as_str()
            .context("fleet_final names a worker")?;
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let link = self.link(worker)?;
        let within = Duration::from_secs(60);
        let mut result = passed(&mut leased(&link, false)?, "read_final", args, within)?;
        WRAPPING.wrap(worker, &mut result);
        Ok(result)
    }

    fn list(&self, caller: &str, owner_caller: bool, params: Value) -> Result<Value> {
        let method = params["method"].as_str().unwrap_or_default().to_owned();
        anyhow::ensure!(
            LISTINGS.contains(&method.as_str()),
            "Not a listing the fleet serves: {method}"
        );
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let others = self.others(caller);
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
                                let result = listed(id, owners, method, result);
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

    /// A call about one worker's agent or entry, named by its wrapped `key`:
    /// a handle in its arguments is that worker's own for it again. Or one
    /// about what a worker gave an id itself, named by `worker`.
    fn call(&self, owner_caller: bool, params: Value) -> Result<Value> {
        let method = params["method"]
            .as_str()
            .context("fleet_call names a method")?;
        let (id, agent) = match params["worker"].as_str() {
            Some(worker) => {
                anyhow::ensure!(
                    matches!(reach(method), Some(Reach::Given(_))),
                    "Not a call for a worker itself: {method}"
                );
                (worker, None)
            }
            None => {
                let key = params["key"].as_str().context("fleet_call names a key")?;
                let (id, inner) =
                    worker_identity(key).with_context(|| format!("Not a worker's key: {key}"))?;
                (id, Some(inner))
            }
        };
        anyhow::ensure!(
            method != "hello" && !method.starts_with("fleet_") && method != "proxy_call",
            "Not a call for an agent: {method}"
        );
        let history = params["history"] == true;
        let mut args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        unwrap_keys(id, &mut args)?;
        WRAPPING.unwrap_prompts(id, method, &mut args);
        // Asked by a router between its chats' messages, as what an agent does now is (`FLEET`).
        let within = match method {
            "prompts" | "list_history" => LISTING_TIME,
            _ => FLEET.timeout(method, &args),
        };
        // Its handle there is part of the call's time.
        let mut result = deadline::by(Instant::now() + within, || -> Result<Value> {
            let lease = self.link(id).and_then(|link| leased(&link, owner_caller));
            let mut lease = match lease {
                // A contained worker is told no other's name, nor whether it is enrolled.
                Err(_) if !owner_caller => {
                    bail!(
                        "worker_unreachable: its worker can't be reached through the coordinator now"
                    )
                }
                lease => lease?,
            };
            if let Some(inner) = agent
                && args.get("id").is_some()
            {
                let id = vendetta_people::people::remote::inner_handle(
                    |method, params| {
                        let listing = lease.call(method, params, Duration::from_secs(30));
                        // Asking for its handle ran nothing, answered or not.
                        listing.map_err(|error| match vendetta_protocol_rt::uncertain(&error) {
                            true => unsent(&error),
                            false => refused(error),
                        })
                    },
                    inner,
                    history,
                )?;
                args["id"] = json!(id);
            }
            passed(&mut lease, method, args, within)
        })?;
        if method == "delete_agent" && result["deleted"] == true {
            for key in agent.into_iter().chain(result["agent"].as_str()) {
                self.agents.deleted(id, key);
            }
        }
        WRAPPING.wrap_answer(id, method, &mut result);
        Ok(result)
    }

    /// Contained worker `caller`'s one `fleet_call`: a team update to a
    /// manager with an agent of its own in its team. The manager's worker
    /// hears it is from `host`, not the owner's, and quotes it whole.
    pub fn team_update(
        &self,
        shared: &Stores,
        caller: &str,
        host: &str,
        params: &Value,
    ) -> Result<Value> {
        let refused = |why: &str| {
            format!(
                "{}: worker {caller} runs on a host another worker made, and {why}",
                vendetta_protocol::rpc::hosts::PROVISIONED_HOST
            )
        };
        let told = (params["method"] == policy::TO_OTHERS)
            .then(|| serde_json::from_value::<TeamUpdate>(params["params"].clone()).ok())
            .flatten()
            .filter(|told| {
                told.update
                    && told.name == Own::TeamUpdate.name()
                    && told.request.is_none()
                    && params["key"] == told.manager.as_str()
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
            self.may_update(caller, &told.manager, Instant::now()),
            refused("it told that manager enough this minute")
        );
        let told = TeamUpdate {
            host: Some(host.to_owned()),
            ..told
        };
        self.call(
            false,
            json!({"key": told.manager, "method": policy::TO_OTHERS, "params": told}),
        )
    }

    /// Counts an update of `caller`'s to `manager` at `now`, unless that is
    /// one more than [`UPDATES_A_MINUTE`].
    fn may_update(&self, caller: &str, manager: &str, now: Instant) -> bool {
        let mut updates = self.updates.lock().unwrap();
        updates.retain(|_, sent| {
            while sent.front().is_some_and(|at| now - *at >= MINUTE) {
                sent.pop_front();
            }
            !sent.is_empty()
        });
        let sent = updates
            .entry((caller.to_owned(), manager.to_owned()))
            .or_default();
        let may = sent.len() < UPDATES_A_MINUTE;
        if may {
            sent.push_back(now);
        }
        may
    }

    /// A call for the Master, on worker `master`, which runs it: `{method,
    /// params}`, `method` one of [`MASTER_CALLS`].
    pub fn master(&self, caller: &str, master: &str, params: Value) -> Result<Value> {
        let method = params["method"].as_str().unwrap_or_default();
        anyhow::ensure!(
            MASTER_CALLS.contains(&method),
            "Not a call for the Master: {method}"
        );
        anyhow::ensure!(
            caller != master,
            "master_here: this worker runs the Master itself"
        );
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let link = self.link(master)?;
        let within = FLEET.timeout(method, &args);
        let mut result = passed(&mut leased(&link, false)?, method, args, within)?;
        WRAPPING.wrap(master, &mut result);
        Ok(result)
    }

    /// `create_agent` on the worker named `worker`: the caller itself when it
    /// is named, as a worker that did not know its own name would.
    fn create(&self, caller: &str, params: Value) -> Result<Value> {
        let name = params["worker"]
            .as_str()
            .context("fleet_create names a worker")?;
        let (id, link) = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|(_, session)| session.name == name)
            .map(|(id, session)| (id.clone(), session.link.clone()))
            .with_context(|| format!("worker_unreachable: no worker {name} is linked"))?;
        let mut args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        unwrap_keys(&id, &mut args)?;
        // A manager on any worker: that worker's own key unwrapped, as the
        // teams it shares hold it.
        if let Some(Value::String(manager)) = args.get_mut("managed_by")
            && let Some((owner, inner)) = worker_identity(manager)
            && owner == id
        {
            *manager = inner.to_owned();
        }
        let within = FLEET.timeout("create_agent", &args);
        let mut result = passed(&mut leased(&link, false)?, "create_agent", args, within)?;
        // The caller's own keys stay its own.
        if id != caller {
            WRAPPING.wrap(&id, &mut result);
        }
        Ok(result)
    }
}

impl Router {
    /// A call on a schedule that runs on worker `{worker}` (its id), there:
    /// running it now.
    fn schedule(&self, caller: &str, params: Value) -> Result<Value> {
        let worker = params["worker"]
            .as_str()
            .context("fleet_schedule names a worker")?;
        let method = params["method"].as_str().unwrap_or_default();
        anyhow::ensure!(
            SCHEDULE_CALLS.contains(&method),
            "Not a call on another worker's schedule: {method}"
        );
        anyhow::ensure!(worker != caller, "This worker runs that schedule itself");
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let link = self.link(worker)?;
        let mut result = passed(&mut leased(&link, false)?, method, args, FLEET.long)?;
        WRAPPING.wrap(worker, &mut result);
        Ok(result)
    }
}

impl Router {
    /// A call about what worker `{worker}` (its name) has, there: its hosts,
    /// sandboxes, and jobs. `{method, params}`, `method` one that runs on the
    /// worker it names. The asking worker checked that its caller is the owner;
    /// the named worker runs it as the owner's.
    fn host(&self, owner_caller: bool, params: Value) -> Result<Value> {
        let name = params["worker"]
            .as_str()
            .context("fleet_host names a worker")?;
        let method = params["method"].as_str().unwrap_or_default();
        anyhow::ensure!(
            reach(method) == Some(Reach::At),
            "Not a call for a worker by its name: {method}"
        );
        let (id, link) = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|(_, session)| session.name == name)
            .map(|(id, session)| (id.clone(), session.link.clone()))
            .with_context(|| format!("worker_unreachable: no worker {name} is linked"))?;
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let within = host_time(method);
        let mut answer = deadline::by(Instant::now() + within, || {
            passed(&mut leased(&link, owner_caller)?, method, args, within)
        })?;
        // The one of these calls that answers with a key.
        if method == "adopt_declared" {
            WRAPPING.wrap_answer(&id, method, &mut answer);
        }
        Ok(answer)
    }
}

/// Worker `id`'s answer to a listing, its keys wrapped as its. Of a project
/// file only its agents' conversations are keys (a `manager` there is an id in
/// the file), and one placed on another worker is that worker's already. A
/// made host (none of the `owners`) runs no project file, so it lists none.
fn listed(id: &str, owners: bool, method: &str, mut listing: Value) -> Value {
    if method != "project_files" {
        WRAPPING.wrap_answer(id, method, &mut listing);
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
fn unsent(error: &anyhow::Error) -> anyhow::Error {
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
/// have run, in words, all of an error that crosses to the asking worker.
fn passed(lease: &mut Lease, method: &str, args: Value, within: Duration) -> Result<Value> {
    lease.call(method, args, within).map_err(|error| {
        if vendetta_protocol_rt::uncertain(&error) {
            anyhow::anyhow!("{WORKER_UNCERTAIN}: {error:#}; it may have run")
        } else {
            refused(error)
        }
    })
}

/// What one worker asks of another's schedule.
pub(crate) const SCHEDULE_CALLS: &[&str] = &["run_schedule", "trigger_schedule"];

/// The keys `args` names, each worker `id`'s own again; another's is refused.
fn unwrap_keys(id: &str, args: &mut Value) -> Result<()> {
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
        let wrapped = |owners, method| listed("00112233aabbccdd", owners, method, listing.clone());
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
            let error = router.handle("mac", true, "fleet_call", call).unwrap_err();
            format!("{error:#}")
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
        assert!(
            agents.starts_with("Not a call for a worker itself"),
            "{agents}"
        );
    }
}
