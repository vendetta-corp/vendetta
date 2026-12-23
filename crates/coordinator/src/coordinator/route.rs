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
use vendetta_protocol::{Event, NoFinal, worker_identity, worker_key};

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
    marker: "worker",
    removed: &["image_refs", "local_root"],
    emptied: &[],
};

/// Fields of a call's arguments that may hold keys, unwrapped on the way in.
const KEY_ARGS: &[&str] = &[
    "process_key",
    "conversation_key",
    "agent",
    "agents",
    "manager",
    "managers",
    "members",
];

struct Session {
    name: String,
    link: Arc<Link>,
}

#[derive(Default)]
pub struct Router {
    sessions: Mutex<HashMap<String, Session>>,
}

impl Router {
    /// Worker `id`'s newest link. One it replaces ends at once, with every
    /// channel on it, so nothing waits on a link its worker left.
    pub fn add(&self, id: &str, name: &str, link: Arc<Link>) {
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
            .with_context(|| format!("worker_unreachable: worker {id} is not linked"))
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

    /// Worker `from`'s event, told to every other worker: a transcript's
    /// key wrapped as `from`'s.
    pub fn event(&self, from: &str, event: Event) {
        let event = match event {
            Event::Transcript { process_key } => match worker_key(from, &process_key) {
                Some(process_key) => Event::Transcript { process_key },
                None => return,
            },
            // The coordinator's proxies' own to hear (`proxies.rs`).
            Event::ProxyTargets => return,
            event if vendetta_base::link::wire::passed_on(&event) => event,
            _ => return,
        };
        for (_, _, link) in self.others(from) {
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
            "fleet_list" => self.list(caller, params),
            "fleet_call" => self.call(owner_caller, params),
            "fleet_create" => self.create(caller, params),
            "fleet_schedule" => self.schedule(caller, params),
            "fleet_host" => self.host(params),
            _ => bail!("Unknown method {method} on the coordinator's link"),
        }
    }

    /// The full text of a reply on worker `worker`, its reference that
    /// worker's own again; the answer wrapped as its. `enrolled` says which
    /// workers there are, linked or not.
    pub fn final_text(&self, enrolled: impl Fn(&str) -> bool, params: Value) -> Result<Value> {
        let worker = params["worker"]
            .as_str()
            .ok_or_else(|| NoFinal::refused("fleet_final names a worker"))?;
        if !enrolled(worker) {
            return Err(NoFinal::gone("its worker is removed"));
        }
        let mut result = self.link(worker)?.lease()?.call(
            "read_final",
            params.get("params").cloned().unwrap_or_else(|| json!({})),
            Duration::from_secs(60),
        )?;
        WRAPPING.wrap(worker, &mut result);
        Ok(result)
    }

    fn list(&self, caller: &str, params: Value) -> Result<Value> {
        let method = params["method"].as_str().unwrap_or_default().to_owned();
        anyhow::ensure!(
            LISTINGS.contains(&method.as_str()),
            "Not a listing the fleet serves: {method}"
        );
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        let others = self.others(caller);
        let workers: Vec<Value> = std::thread::scope(|scope| {
            let calls: Vec<_> = others
                .iter()
                .map(|(id, name, link)| {
                    let (method, args) = (&method, args.clone());
                    vendetta_instance::scoped(scope, move || -> Value {
                        let answer = link
                            .lease()
                            .and_then(|mut lease| lease.call(method, args, LISTING_TIME));
                        match answer {
                            Ok(mut result) => {
                                WRAPPING.wrap(id, &mut result);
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
    /// a handle in its arguments is that worker's own for it again.
    fn call(&self, owner_caller: bool, params: Value) -> Result<Value> {
        let key = params["key"].as_str().context("fleet_call names a key")?;
        let (id, inner) =
            worker_identity(key).with_context(|| format!("Not a worker's key: {key}"))?;
        let method = params["method"]
            .as_str()
            .context("fleet_call names a method")?;
        anyhow::ensure!(
            method != "hello" && !method.starts_with("fleet_") && method != "proxy_call",
            "Not a call for an agent: {method}"
        );
        enforce_call_policy(owner_caller, method)?;
        let history = params["history"] == true;
        let mut args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        unwrap_keys(id, &mut args)?;
        let link = self.link(id)?;
        let mut lease = link.lease_for_caller(owner_caller)?;
        if args.get("id").is_some() {
            let id = vendetta_people::people::remote::inner_handle(
                |method, params| lease.call(method, params, Duration::from_secs(30)),
                inner,
                history,
            )?;
            args["id"] = json!(id);
        }
        let timeout = BOUNDS.timeout(method, &args);
        let mut result = lease.call(method, args, timeout)?;
        WRAPPING.wrap(id, &mut result);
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
    /// A call about the hosts worker `{worker}` (its name) makes, there:
    /// `{method, params}`, `method` one of [`HOST_CALLS`]. The asking worker
    /// checked that its caller is the owner; the named worker runs it as
    /// the owner's.
    fn host(&self, params: Value) -> Result<Value> {
        let name = params["worker"]
            .as_str()
            .context("fleet_host names a worker")?;
        let method = params["method"].as_str().unwrap_or_default();
        anyhow::ensure!(
            HOST_CALLS.contains(&method),
            "Not a call about a worker's hosts: {method}"
        );
        let link = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .find(|session| session.name == name)
            .map(|session| session.link.clone())
            .with_context(|| format!("worker_unreachable: no worker {name} is linked"))?;
        let args = params.get("params").cloned().unwrap_or_else(|| json!({}));
        link.lease()?.call(method, args, BOUNDS.long)
    }
}

/// What a worker asks of another's hosts: the owner's, checked by the asking
/// worker.
pub(crate) const HOST_CALLS: &[&str] = &[
    "host_options",
    "host_list",
    "host_create",
    "host_start",
    "host_stop",
    "host_update",
    "host_destroy",
    "jobs",
];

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
    match method {
        "read_agent_file"
        | "read_agent_file_image"
        | "read_agent_tool"
        | "stage_agent_file"
        | "answer_agent_approval"
        | "answer_agent_dialog"
        | "screen"
        | "resume_agent"
        | "quiet_schedule"
        | "service_call" => CallerPolicy::OwnerWorkerOnly,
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
    fn a_reply_of_a_removed_worker_is_gone_and_one_not_linked_is_not_now() {
        let read = |enrolled: bool, params: Value| {
            let error = Router::default()
                .final_text(|_| enrolled, params)
                .unwrap_err();
            NoFinal::of(&format!("{error:#}"))
        };
        let params = json!({"worker": "00112233aabbccdd", "params": {}});
        assert_eq!(read(false, params.clone()), NoFinal::Gone);
        assert_eq!(read(true, params), NoFinal::NotNow);
        assert_eq!(read(true, json!({})), NoFinal::Refused);
    }

    #[test]
    fn a_final_reference_comes_out_marked_whatever_its_fields() {
        let reference = json!({"provider": "claude", "session_id": "s", "conversation": "c",
            "path": "/x", "record_id": "r", "digest": "0".repeat(64), "offset": 1});
        let mut value = json!({"messages": [
            {"final_reference": reference},
            {"final_reference": {"path": "/x"}},
            {"final_reference": "/x"},
            {"final_reference": null},
        ], "kept": reference});
        WRAPPING.wrap("00112233aabbccdd", &mut value);
        assert_eq!(
            value["messages"][0]["final_reference"]["worker"],
            "00112233aabbccdd"
        );
        assert_eq!(
            value["messages"][1]["final_reference"]["worker"],
            "00112233aabbccdd"
        );
        // What is no reference names nothing here.
        assert_eq!(value["messages"][2]["final_reference"], Value::Null);
        assert_eq!(value["messages"][3]["final_reference"], Value::Null);
        assert_eq!(value["kept"]["worker"], "00112233aabbccdd");
        // Read, it goes to them as they wrote it, never to a file here.
        let args = json!({"reference": value["messages"][0]["final_reference"]});
        let (to, args) = WRAPPING.final_reference(&args).unwrap();
        assert_eq!(
            (to.as_str(), &args["reference"]),
            ("00112233aabbccdd", &reference)
        );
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
