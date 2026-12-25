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

use super::link::Link;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_people::people::remote::{Bounds, Wrapping};
use vendetta_protocol::reach::{Asker, Reach, reach};
use vendetta_protocol::rpc::coordinator::WORKER_UNCERTAIN;
use vendetta_protocol::secrets::Changed;
use vendetta_protocol::{Event, prompt_worker, worker_identity, worker_key, worker_prompt};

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

const BOUNDS: Bounds = Bounds {
    wait_max: 600,
    slow: &[
        "create_agent",
        "start_master",
        "resume_agent",
        "delete_agent",
        "close_agent",
        "kill_agent",
        "restart_agent",
        "close_idle_agent",
    ],
    long: Duration::from_secs(180),
    short: Duration::from_secs(60),
};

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
    /// Whether it is one of the owner's workers, not on a host one made.
    owners: bool,
    link: Arc<Link>,
}

#[derive(Default)]
pub struct Router {
    sessions: Mutex<HashMap<String, Session>>,
    /// Each worker's name by its id, kept while it is not linked: a refusal
    /// names it.
    names: Mutex<HashMap<String, String>>,
}

impl Router {
    /// The workers enrolled before this run, `(id, name)`.
    pub fn knowing(names: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            names: Mutex::new(names.into_iter().collect()),
            ..Self::default()
        }
    }

    /// Worker `id`'s newest link. One it replaces ends at once, with every
    /// channel on it, so nothing waits on a link its worker left.
    pub fn add(&self, id: &str, name: &str, owners: bool, link: Arc<Link>) {
        self.names
            .lock()
            .unwrap()
            .insert(id.to_owned(), name.to_owned());
        let older = self.sessions.lock().unwrap().insert(
            id.to_owned(),
            Session {
                name: name.to_owned(),
                owners,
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
        let mut sessions = self.sessions.lock().unwrap();
        if sessions
            .get(id)
            .is_some_and(|session| Arc::ptr_eq(&session.link, link))
        {
            sessions.remove(id);
        }
    }

    pub fn link(&self, id: &str) -> Result<Arc<Link>> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|session| session.link.clone())
            .with_context(|| match self.names.lock().unwrap().get(id) {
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

    /// Worker `from`'s event, told to every other worker, a key in it wrapped
    /// as `from`'s. A note between people is told to the owner's workers alone.
    pub fn event(&self, from: &str, event: Event) {
        let private = matches!(event, Event::PersonNotes { .. });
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
        let told: Vec<Arc<Link>> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, session)| *id != from && (session.owners || !private))
            .map(|(_, session)| session.link.clone())
            .collect();
        for link in told {
            link.event(&event);
        }
    }

    /// A call from worker `caller` on a channel it opened.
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
        let mut result = self.link(worker)?.lease()?.call(
            "read_final",
            params.get("params").cloned().unwrap_or_else(|| json!({})),
            Duration::from_secs(60),
        )?;
        WRAPPING.wrap(worker, &mut result);
        Ok(result)
    }

    fn list(&self, caller: &str, owner_caller: bool, params: Value) -> Result<Value> {
        let method = params["method"].as_str().unwrap_or_default().to_owned();
        anyhow::ensure!(
            LISTINGS.contains(&method.as_str()),
            "Not a listing the fleet serves: {method}"
        );
        enforce_call_policy(owner_caller, &method)?;
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let others = self.others(caller);
        let workers: Vec<Value> = std::thread::scope(|scope| {
            let calls: Vec<_> = others
                .iter()
                .map(|(id, name, link)| {
                    let (method, args) = (&method, args.clone());
                    vendetta_instance::scoped(scope, move || -> Value {
                        let answer = link
                            .lease_for_caller(owner_caller)
                            .and_then(|mut lease| lease.call(method, args, LISTING_TIME));
                        match answer {
                            Ok(mut result) => {
                                let placed = placed_elsewhere(method, &result);
                                WRAPPING.wrap_answer(id, method, &mut result);
                                name_placed(placed, &mut result);
                                json!({"id": id, "name": name, "result": result})
                            }
                            // Linked but not answering: named, so the caller
                            // shows it unreachable rather than not at all.
                            Err(error) => {
                                json!({"id": id, "name": name, "error": format!("{error:#}")})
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
        enforce_call_policy(owner_caller, method)?;
        let history = params["history"] == true;
        let mut args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        unwrap_keys(id, &mut args)?;
        WRAPPING.unwrap_prompts(id, method, &mut args);
        let link = self.link(id)?;
        let mut lease = link.lease_for_caller(owner_caller)?;
        if let Some(inner) = agent
            && args.get("id").is_some()
        {
            let id = vendetta_people::people::remote::inner_handle(
                |method, params| lease.call(method, params, Duration::from_secs(30)),
                inner,
                history,
            )?;
            args["id"] = json!(id);
        }
        // Asked by a router between its chats' messages.
        let timeout = match method {
            "prompts" | "chat_people" | "person_notes" => LISTING_TIME,
            _ => BOUNDS.timeout(method, &args),
        };
        let mut result = lease.call(method, args, timeout).map_err(|error| {
            // Said in the error's words, all of it that crosses to the asking worker.
            if vendetta_protocol_rt::uncertain(&error) {
                anyhow::anyhow!("{WORKER_UNCERTAIN}: {error:#}; it may have run")
            } else {
                error
            }
        })?;
        WRAPPING.wrap_answer(id, method, &mut result);
        Ok(result)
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
        let mut result = link
            .lease()?
            .call(method, args.clone(), BOUNDS.timeout(method, &args))?;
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
        let mut result = link.lease()?.call(
            "create_agent",
            args.clone(),
            BOUNDS.timeout("create_agent", &args),
        )?;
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
        let mut result = link.lease()?.call(method, args, BOUNDS.long)?;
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
        enforce_call_policy(owner_caller, method)?;
        let link = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .find(|session| session.name == name)
            .map(|session| session.link.clone())
            .with_context(|| format!("worker_unreachable: no worker {name} is linked"))?;
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        link.lease_for_caller(owner_caller)?
            .call(method, args, BOUNDS.long)
    }
}

/// Where a listing of project files names its declared agents, each a pointer
/// into it.
fn declared(listing: &Value) -> Vec<String> {
    let files = listing["files"].as_array().map_or(0, Vec::len);
    (0..files)
        .flat_map(|file| {
            let agents = listing["files"][file]["agents"].as_array();
            let agents = agents.map_or(0, Vec::len);
            (0..agents).map(move |agent| format!("/files/{file}/agents/{agent}/conversation_key"))
        })
        .collect()
}

/// The declared agents a worker placed on another, by where its listing names
/// each: the one listing whose keys are not all its own, which wrapping drops.
fn placed_elsewhere(method: &str, listing: &Value) -> Vec<(String, Value)> {
    if method != "project_files" {
        return Vec::new();
    }
    declared(listing)
        .into_iter()
        .filter_map(|at| {
            let key = listing.pointer(&at)?;
            worker_identity(key.as_str()?)?;
            Some((at, key.clone()))
        })
        .collect()
}

/// Puts back the keys [`placed_elsewhere`] found, once the rest are wrapped.
fn name_placed(placed: Vec<(String, Value)>, listing: &mut Value) {
    for (at, key) in placed {
        if let Some(named) = listing.pointer_mut(&at) {
            *named = key;
        }
    }
}

/// What one worker asks of another's schedule.
pub(crate) const SCHEDULE_CALLS: &[&str] = &["run_schedule", "trigger_schedule"];

/// Caller policy for methods routed by [`Router::call`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallerPolicy {
    /// Any enrolled worker may call this method.
    AnyWorker,
    /// Only the owner's own enrolled workers (never provisioned hosts).
    OwnerWorkerOnly,
}

fn call_policy(method: &str) -> CallerPolicy {
    match reach(method) {
        Some(
            Reach::Agent(_, Asker::Owner | Asker::OwnerOrWorker)
            | Reach::Given(_)
            | Reach::Kept
            | Reach::At,
        ) => CallerPolicy::OwnerWorkerOnly,
        _ if matches!(
            method,
            "project_files"
                | "quiet_schedule"
                | "schedule_history"
                | "secret_requests"
                | "service_call"
        ) =>
        {
            CallerPolicy::OwnerWorkerOnly
        }
        _ => CallerPolicy::AnyWorker,
    }
}

fn enforce_call_policy(owner_caller: bool, method: &str) -> Result<()> {
    anyhow::ensure!(
        owner_caller || call_policy(method) != CallerPolicy::OwnerWorkerOnly,
        "owner_only: {method} is only for the owner's workers"
    );
    Ok(())
}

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
        let elsewhere = worker_key("ffeeddccbbaa9988", &inner).unwrap();
        let agents = json!([{"id": "own", "conversation_key": inner},
            {"id": "placed", "conversation_key": elsewhere}, {"id": "none"}]);
        let listing = json!({"files": [{"folder": "/none"}, {"agents": agents}]});
        let wrapped = |method| {
            let mut listing = listing.clone();
            let placed = placed_elsewhere(method, &listing);
            WRAPPING.wrap_answer("00112233aabbccdd", method, &mut listing);
            name_placed(placed, &mut listing);
            listing["files"][1]["agents"].clone()
        };
        let files = wrapped("project_files");
        assert_eq!(
            files[0]["conversation_key"],
            json!(worker_key("00112233aabbccdd", &inner).unwrap())
        );
        assert_eq!(files[1]["conversation_key"], json!(elsewhere));
        // Any other listing names a worker's own alone.
        assert!(wrapped("list_agents")[1]["conversation_key"].is_null());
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
    fn fleet_call_enforces_owner_only_policy() {
        let router = Router::default();
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        let key = worker_key("00112233aabbccdd", &inner).unwrap();
        let error = router
            .handle(
                "provisioned-vm",
                false,
                "fleet_call",
                json!({"key": key, "method": "read_agent_file", "params": {"id": "a", "anchor": "x", "path": "/etc/passwd"}}),
            )
            .unwrap_err();
        assert!(format!("{error:#}").starts_with("owner_only:"), "{error:#}");
        let service_error = router
            .handle(
                "provisioned-vm",
                false,
                "fleet_call",
                json!({"key": key, "method": "service_call", "params": {"service": "telegram-group", "method": "post", "args": {}}}),
            )
            .unwrap_err();
        assert!(
            format!("{service_error:#}").starts_with("owner_only:"),
            "{service_error:#}"
        );
        // A call's output is the owner's to read, as a file is.
        let tool = router
            .handle(
                "provisioned-vm",
                false,
                "fleet_call",
                json!({"key": key, "method": "read_agent_tool",
                    "params": {"conversation_key": inner, "key": "kaaaaaaaaaaaa"}}),
            )
            .unwrap_err();
        assert!(format!("{tool:#}").starts_with("owner_only"), "{tool:#}");
        let choice = router
            .handle(
                "provisioned-vm",
                false,
                "fleet_call",
                json!({"key": key, "method": "set_agent_choice",
                    "params": {"conversation_key": inner, "model": "opus"}}),
            )
            .unwrap_err();
        assert!(
            format!("{choice:#}").starts_with("owner_only:"),
            "{choice:#}"
        );
        // What a worker gave an id is the owner's to ask of it, and no agent's call is.
        let of_worker = |owner, method, params| {
            let call = json!({"worker": "00112233aabbccdd", "method": method, "params": params});
            let error = router.handle("vm", owner, "fleet_call", call).unwrap_err();
            format!("{error:#}")
        };
        for (method, params) in [
            ("prompts", json!({"prompts": ["5f-1"]})),
            ("cancel_prompt", json!({"prompt": "5f-1"})),
            ("cancel_alert", json!({"id": 3})),
            ("secret_decide", json!({"request": "9c", "allow": false})),
        ] {
            let refused = of_worker(false, method, params.clone());
            assert!(refused.starts_with("owner_only:"), "{refused}");
            let unlinked = of_worker(true, method, params);
            assert!(unlinked.starts_with("worker_unreachable:"), "{unlinked}");
        }
        let agents = of_worker(true, "send_message", json!({"id": "a", "text": "x"}));
        assert!(
            agents.starts_with("Not a call for a worker itself"),
            "{agents}"
        );
        // Non-owner worker still fails at lookup rather than policy for AnyWorker methods.
        let unlinked = router
            .handle(
                "provisioned-vm",
                false,
                "fleet_call",
                json!({"key": key, "method": "agent_info", "params": {"id": "a"}}),
            )
            .unwrap_err();
        assert!(
            format!("{unlinked:#}").starts_with("worker_unreachable:"),
            "{unlinked:#}"
        );
    }
}
