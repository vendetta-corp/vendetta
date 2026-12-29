//! Services (docs/protocol.md, "Services"): methods a supervised plugin
//! serves (`set_services`) that the worker, other plugins, the chooser, and
//! agents call through the worker (`service_call`). The worker checks who may
//! call each method, from the kernel's peer, never a request field; announces
//! the call by number (`service_call` event); the plugin reads it
//! (`service_take`) and answers (`service_reply`). A call is never resent: past
//! its deadline, or when its caller goes, it is cancelled; when its plugin
//! ends, it fails.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Caller, CallerKind, Event, MethodDeclaration, PeopleDeclaration, Remote, ServiceCall,
    ServiceDeclaration,
    rpc::plugins::{ServiceEntry, ServiceList, ServiceMethod},
    valid_service_name,
};

use vendetta_protocol::services::{
    DEFAULT_ARGS, DEFAULT_CALLS, DEFAULT_DEADLINE, DEFAULT_RESULT, MAX_CALLS, MAX_DEADLINE,
    MAX_LIMITS, MAX_METHODS, MAX_PAYLOAD, MAX_PEOPLE_ARGS, MAX_SERVICES, RAISABLE_EVENTS,
};

/// How often a waiting call checks whether its caller is still there.
const POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
struct Method {
    name: String,
    callers: Vec<CallerKind>,
    deadline: Duration,
    max_args: usize,
    max_result: usize,
    max_calls: usize,
    /// People's use of the admin's copy, `max_args` resolved.
    people: Option<PeopleDeclaration>,
    /// The method's own bounds, listed for callers.
    limits: std::collections::BTreeMap<String, u64>,
    /// Which other workers may call this worker's copy.
    remote: Vec<Remote>,
    /// Another computer's copy fills in each top-level field this one leaves
    /// null, false, or out.
    fill: bool,
    /// Field name carrying a session id in args/result.
    session_key: Option<String>,
    /// With `session_key`: this method ends the session.
    session_end: bool,
}

#[derive(Clone, Debug)]
struct Service {
    name: String,
    methods: Vec<Method>,
    events: Vec<String>,
}

struct Call {
    owner: u64,
    service: String,
    method: String,
    args: Value,
    caller: Caller,
    deadline_ms: u64,
    max_result: usize,
    taken: bool,
    reply: SyncSender<Result<Value, String>>,
}

#[derive(Default)]
struct Registry {
    /// Each plugin connection's services, with its plugin name.
    plugins: BTreeMap<u64, (String, Vec<Service>)>,
    calls: HashMap<u64, Call>,
    next: u64,
}

fn registry() -> &'static Mutex<Registry> {
    vendetta_instance::instance_local! {
        static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    }
    REGISTRY.get_or_init(Mutex::default)
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;
/// Where a call's answer comes.
type Answer = Receiver<Result<Value, String>>;

fn publisher() -> &'static Mutex<Option<Publish>> {
    vendetta_instance::instance_local! {
        static PUBLISH: OnceLock<Mutex<Option<Publish>>> = OnceLock::new();
    }
    PUBLISH.get_or_init(Mutex::default)
}

/// Returns `(fill, session_key)` if `(service, method)` is currently served locally.
pub fn local_method_flags(service: &str, method: &str) -> Option<(bool, Option<String>)> {
    let registry = registry().lock().unwrap();
    for (_, services) in registry.plugins.values() {
        for s in services {
            if s.name == service
                && let Some(m) = s.methods.iter().find(|m| m.name == method)
            {
                return Some((m.fill, m.session_key.clone()));
            }
        }
    }
    None
}

/// Where the worker's own calls publish their events: its control server.
pub fn install(publish: Publish) {
    *publisher().lock().unwrap() = Some(publish);
}

fn method(declared: &MethodDeclaration) -> Result<Method> {
    ensure!(
        valid_service_name(&declared.name),
        "service method {:?}: a lowercase name of up to 32",
        declared.name
    );
    ensure!(
        !declared.callers.contains(&CallerKind::Worker),
        "service method {}: the worker may always call; list only other callers",
        declared.name
    );
    let deadline = declared
        .deadline_ms
        .map_or(DEFAULT_DEADLINE, Duration::from_millis);
    ensure!(
        !deadline.is_zero() && deadline <= MAX_DEADLINE,
        "service method {}: deadline_ms 1 to {}",
        declared.name,
        MAX_DEADLINE.as_millis()
    );
    let bound = |value: Option<usize>, default: usize, field: &str| -> Result<usize> {
        let value = value.unwrap_or(default);
        ensure!(
            (1..=MAX_PAYLOAD).contains(&value),
            "service method {}: {field} 1 to {MAX_PAYLOAD}",
            declared.name
        );
        Ok(value)
    };
    let max_calls = declared.max_calls.unwrap_or(DEFAULT_CALLS);
    ensure!(
        (1..=MAX_CALLS).contains(&max_calls),
        "service method {}: max_calls 1 to {MAX_CALLS}",
        declared.name
    );
    let mut callers = declared.callers.clone();
    callers.sort_by_key(|kind| *kind as u8);
    callers.dedup();
    let max_args = bound(declared.max_args, DEFAULT_ARGS, "max_args")?;
    let people = declared
        .people
        .map(|people| -> Result<PeopleDeclaration> {
            ensure!(
                people.each >= 1 && people.each <= people.all && people.all <= MAX_CALLS,
                "service method {}: people takes 1 <= each <= all <= {MAX_CALLS}",
                declared.name
            );
            let limit = max_args.min(MAX_PEOPLE_ARGS);
            let args = people.max_args.unwrap_or(limit);
            ensure!(
                (1..=limit).contains(&args),
                "service method {}: people.max_args 1 to {limit}",
                declared.name
            );
            Ok(PeopleDeclaration {
                max_args: Some(args),
                ..people
            })
        })
        .transpose()?;
    ensure!(
        declared.limits.len() <= MAX_LIMITS
            && declared.limits.keys().all(|name| {
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            }),
        "service method {}: at most {MAX_LIMITS} limits, named in snake_case",
        declared.name
    );
    if let Some(key) = &declared.session_key {
        ensure!(
            valid_service_name(key),
            "service method {}: session_key {:?} is a lowercase name of up to 32",
            declared.name,
            key
        );
    }
    ensure!(
        !declared.session_end || declared.session_key.is_some(),
        "service method {}: session_end requires session_key",
        declared.name
    );
    Ok(Method {
        name: declared.name.clone(),
        callers,
        deadline,
        max_args,
        max_result: bound(declared.max_result, DEFAULT_RESULT, "max_result")?,
        max_calls,
        people,
        limits: declared.limits.clone(),
        remote: {
            let mut remote = declared.remote.clone();
            remote.sort_by_key(|from| *from as u8);
            remote.dedup();
            remote
        },
        fill: declared.fill || people.is_some_and(|p| p.fill),
        session_key: declared.session_key.clone(),
        session_end: declared.session_end,
    })
}

fn service(declared: &ServiceDeclaration) -> Result<Service> {
    ensure!(
        valid_service_name(&declared.name),
        "service {:?}: a lowercase name of up to 32",
        declared.name
    );
    ensure!(
        (1..=MAX_METHODS).contains(&declared.methods.len()),
        "service {}: 1 to {MAX_METHODS} methods",
        declared.name
    );
    let methods = declared
        .methods
        .iter()
        .map(method)
        .collect::<Result<Vec<_>>>()?;
    let mut names: Vec<&str> = methods.iter().map(|method| method.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    ensure!(
        names.len() == methods.len(),
        "service {}: method names repeat",
        declared.name
    );
    for event in &declared.events {
        ensure!(
            RAISABLE_EVENTS.contains(&event.as_str()),
            "service {}: a plugin raises only {RAISABLE_EVENTS:?}",
            declared.name
        );
        // Each event belongs to its service's contract: `tasks` to `tasks`.
        ensure!(
            *event == declared.name,
            "service {}: only the {event} service raises {event}",
            declared.name
        );
    }
    let mut events = declared.events.clone();
    events.sort_unstable();
    events.dedup();
    Ok(Service {
        name: declared.name.clone(),
        methods,
        events,
    })
}

/// A plugin's services, replacing what it declared before. Names and the
/// events they raise are each one plugin's.
pub fn set(connection: u64, plugin: &str, declared: &[ServiceDeclaration]) -> Result<()> {
    ensure!(
        declared.len() <= MAX_SERVICES,
        "A plugin serves at most {MAX_SERVICES} services"
    );
    let services = declared.iter().map(service).collect::<Result<Vec<_>>>()?;
    let mut names: Vec<&str> = services
        .iter()
        .map(|service| service.name.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    ensure!(names.len() == services.len(), "Service names repeat");
    let mut registry = registry().lock().unwrap();
    for (other, (_, theirs)) in &registry.plugins {
        if *other == connection {
            continue;
        }
        for service in theirs {
            ensure!(
                !names.contains(&service.name.as_str()),
                "service_taken: another plugin serves {}",
                service.name
            );
            for event in &service.events {
                ensure!(
                    !services.iter().any(|ours| ours.events.contains(event)),
                    "service_taken: another plugin raises {event}"
                );
            }
        }
    }
    if services.is_empty() {
        registry.plugins.remove(&connection);
    } else {
        registry
            .plugins
            .insert(connection, (plugin.to_owned(), services));
    }
    Ok(())
}

/// A plugin's connection ended: its services go, and its calls fail.
pub fn forget(connection: u64) -> bool {
    let mut registry = registry().lock().unwrap();
    registry.calls.retain(|_, call| {
        if call.owner == connection {
            let _ = call
                .reply
                .try_send(Err("service_gone: its plugin stopped".into()));
            false
        } else {
            true
        }
    });
    registry.plugins.remove(&connection).is_some()
}

/// Every service, by name: its plugin, its methods and who may call them,
/// and the events it raises.
pub fn listing() -> ServiceList {
    let registry = registry().lock().unwrap();
    let mut services: Vec<ServiceEntry> = registry
        .plugins
        .values()
        .flat_map(|(plugin, services)| {
            services.iter().map(move |service| ServiceEntry {
                name: service.name.clone(),
                plugin: plugin.clone(),
                events: service.events.clone(),
                methods: service
                    .methods
                    .iter()
                    .map(|method| ServiceMethod {
                        name: method.name.clone(),
                        callers: method.callers.clone(),
                        deadline_ms: method.deadline.as_millis() as u64,
                        max_args: method.max_args,
                        max_result: method.max_result,
                        max_calls: method.max_calls,
                        people: method.people,
                        limits: method.limits.clone(),
                        remote: method.remote.clone(),
                        fill: method.fill,
                        session_key: method.session_key.clone(),
                        session_end: method.session_end,
                    })
                    .collect(),
            })
        })
        .collect();
    services.sort_by(|a, b| a.name.cmp(&b.name));
    ServiceList {
        services,
        away: Vec::new(),
    }
}

/// [`listing`] as JSON.
pub fn list() -> Value {
    serde_json::to_value(listing()).unwrap_or_default()
}

/// Who may call a method, besides the worker.
pub fn callers(service: &str, method: &str) -> Result<Vec<CallerKind>> {
    let registry = registry().lock().unwrap();
    let (_, found) = find(&registry, service, method)?;
    Ok(found.callers.clone())
}

/// Refuses a call from another worker, `from`, unless the method takes it.
pub fn takes_remote(service: &str, method: &str, from: Remote) -> Result<()> {
    let registry = registry().lock().unwrap();
    let (_, found) = find(&registry, service, method)?;
    ensure!(
        found.remote.contains(&from),
        "service_refused: {service} {method} takes no call from {}",
        match from {
            Remote::Host => "the host",
            Remote::Admin => "the admin",
        }
    );
    Ok(())
}

/// Whether a plugin of this worker serves the method.
pub fn declares(service: &str, method: &str) -> bool {
    find(&registry().lock().unwrap(), service, method).is_ok()
}

/// How people may use this worker's copy of a method, if they may.
pub fn people(service: &str, method: &str) -> Option<PeopleDeclaration> {
    find(&registry().lock().unwrap(), service, method)
        .ok()
        .and_then(|(_, method)| method.people)
}

/// What people may call of this worker's services: `{services: [{name,
/// methods: [{name, people}]}]}`, only the methods that declare `people`.
pub fn shared() -> Value {
    let registry = registry().lock().unwrap();
    let mut services: Vec<Value> = registry
        .plugins
        .values()
        .flat_map(|(_, services)| services.iter())
        .filter_map(|service| {
            let methods: Vec<Value> = service
                .methods
                .iter()
                .filter_map(|method| {
                    let people = method.people?;
                    Some(json!({"name": method.name, "people": people}))
                })
                .collect();
            (!methods.is_empty()).then(|| json!({"name": service.name, "methods": methods}))
        })
        .collect();
    services.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json!({ "services": services })
}

fn find<'a>(registry: &'a Registry, service: &str, method: &str) -> Result<(u64, &'a Method)> {
    let (connection, found) = registry
        .plugins
        .iter()
        .find_map(|(connection, (_, services))| {
            services
                .iter()
                .find(|s| s.name == service)
                .map(|found| (*connection, found))
        })
        .with_context(|| format!("service_unknown: no service {service}"))?;
    let method = found
        .methods
        .iter()
        .find(|m| m.name == method)
        .with_context(|| format!("service_unknown: {service} has no method {method}"))?;
    Ok((connection, method))
}

/// Whether the plugin on `connection` serves a service that raises `event`.
pub fn raises(connection: u64, event: &str) -> bool {
    registry()
        .lock()
        .unwrap()
        .plugins
        .get(&connection)
        .is_some_and(|(_, services)| {
            services
                .iter()
                .any(|service| service.events.iter().any(|e| e == event))
        })
}

use vendetta_protocol::now_ms;

/// A call refused before its plugin was told of it, so nothing was done.
#[derive(Debug)]
pub struct NotCalled(pub String);

impl std::fmt::Display for NotCalled {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for NotCalled {}

/// Starts a call, already authorized as `caller`: its number, for the event,
/// where its answer comes, and how long to wait, the method's deadline or the
/// caller's shorter one.
fn begin(
    service: &str,
    method: &str,
    args: Value,
    caller: Caller,
    deadline: Option<Duration>,
) -> Result<(u64, Answer, Duration)> {
    ensure!(
        args.is_null() || args.is_object(),
        "service_call args are an object"
    );
    let args = if args.is_null() { json!({}) } else { args };
    let size = serde_json::to_vec(&args)?.len();
    let mut registry = registry().lock().unwrap();
    let (owner, found) = find(&registry, service, method)?;
    ensure!(
        caller.kind == CallerKind::Worker || found.callers.contains(&caller.kind),
        "service_refused: {service} {method} is not for this caller"
    );
    ensure!(
        size <= found.max_args,
        "service_too_large: {service} {method} takes at most {} bytes of args",
        found.max_args
    );
    let wait = deadline.map_or(found.deadline, |asked| asked.min(found.deadline));
    ensure!(!wait.is_zero(), "service_call deadline_ms must be positive");
    let (max_calls, max_result) = (found.max_calls, found.max_result);
    let running = registry
        .calls
        .values()
        .filter(|call| call.service == service && call.method == method)
        .count();
    ensure!(
        running < max_calls,
        "service_busy: {service} {method} has {max_calls} calls under way"
    );
    registry.next += 1;
    let id = registry.next;
    let (reply, answer) = mpsc::sync_channel(1);
    registry.calls.insert(
        id,
        Call {
            owner,
            service: service.to_owned(),
            method: method.to_owned(),
            args,
            caller,
            deadline_ms: now_ms() + wait.as_millis() as u64,
            max_result,
            taken: false,
            reply,
        },
    );
    Ok((id, answer, wait))
}

/// A call its caller stopped waiting for: dropped, never resent. Whether it
/// was still waiting.
fn cancel(call: u64) -> bool {
    registry().lock().unwrap().calls.remove(&call).is_some()
}

/// The owning plugin reads a call announced to it, once.
pub fn take(connection: u64, call: u64) -> Result<ServiceCall> {
    let mut registry = registry().lock().unwrap();
    let entry = registry
        .calls
        .get_mut(&call)
        .filter(|entry| entry.owner == connection)
        .context("service_call_unknown: no such call for this plugin")?;
    ensure!(!entry.taken, "service_call_taken: already read");
    entry.taken = true;
    Ok(ServiceCall {
        call,
        service: entry.service.clone(),
        method: entry.method.clone(),
        args: entry.args.clone(),
        caller: entry.caller.clone(),
        deadline_ms: entry.deadline_ms,
    })
}

/// The owning plugin answers a call it read. A result over the method's bound
/// fails the call instead, and the plugin hears so.
pub fn reply(connection: u64, call: u64, result: Result<Value, String>) -> Result<()> {
    let mut registry = registry().lock().unwrap();
    let owned = registry
        .calls
        .get(&call)
        .is_some_and(|entry| entry.owner == connection && entry.taken);
    ensure!(owned, "service_call_unknown: no such call for this plugin");
    let entry = registry.calls.remove(&call).expect("checked");
    let result = match result {
        Ok(value) if serde_json::to_vec(&value).map_or(true, |v| v.len() > entry.max_result) => {
            let error = format!(
                "service_too_large: {} {} answers at most {} bytes",
                entry.service, entry.method, entry.max_result
            );
            let _ = entry.reply.try_send(Err(error.clone()));
            bail!(error);
        }
        result => result,
    };
    let _ = entry.reply.try_send(result);
    Ok(())
}

/// Calls a service as `caller` and waits for its answer: until the deadline,
/// or until `stop` says the caller went. Either cancels the call, never
/// resent. `publish` announces it to the plugin.
pub fn call(
    publish: &dyn Fn(&Event),
    service: &str,
    method: &str,
    args: Value,
    caller: Caller,
    deadline: Option<Duration>,
    stop: &AtomicBool,
) -> Result<Value> {
    let (call, answer, wait) = begin(service, method, args, caller, deadline)
        .map_err(|error| NotCalled(format!("{error:#}")))?;
    publish(&Event::ServiceCall {
        call,
        service: service.to_owned(),
    });
    let until = Instant::now() + wait;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match answer.recv_timeout(left.min(POLL)) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(error)) => return Err(anyhow!(error)),
            Err(RecvTimeoutError::Disconnected) => {
                bail!("service_gone: its plugin stopped")
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let gone = stop.load(Ordering::Acquire);
        if gone || left.is_zero() {
            if cancel(call) {
                publish(&Event::ServiceCancelled { call });
            } else if let Ok(answered) = answer.try_recv() {
                // Answered as it ran out.
                return answered.map_err(|error| anyhow!(error));
            }
            if gone {
                bail!("service_cancelled: the caller went; nothing was resent");
            }
            bail!("service_timeout: {service} did not answer in time; nothing was resent");
        }
    }
}

/// The worker's own call, on behalf of `on_behalf` if given.
pub fn call_as_worker(
    service: &str,
    method: &str,
    args: Value,
    on_behalf: Option<&str>,
    deadline: Option<Duration>,
    stop: &AtomicBool,
) -> Result<Value> {
    let publish = |event: &Event| {
        if let Some(publish) = publisher().lock().unwrap().as_ref() {
            publish(event);
        }
    };
    call(
        &publish,
        service,
        method,
        args,
        Caller {
            kind: CallerKind::Worker,
            plugin: None,
            on_behalf: on_behalf.map(str::to_owned),
        },
        deadline,
        stop,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Declares services as a plugin sends them.
    fn set(connection: u64, plugin: &str, services: &Value) -> Result<()> {
        let declared: Vec<ServiceDeclaration> = serde_json::from_value(services.clone())?;
        super::set(connection, plugin, &declared)
    }

    fn hub(callers: &[&str]) -> Value {
        json!([
            {"name": "test-hub", "methods": [
                {"name": "snapshot", "callers": callers, "deadline_ms": 2000, "max_calls": 1, "max_result": 64},
                {"name": "slow", "deadline_ms": 50},
            ]},
            {"name": "tasks", "events": ["tasks"], "methods": [{"name": "projection"}]},
        ])
    }

    vendetta_instance::instance_local! {
        /// The registry is the process's: these tests take turns.
        static TURN: Mutex<()> = Mutex::new(());
    }

    fn plugin_caller() -> Caller {
        Caller {
            kind: CallerKind::Plugin,
            plugin: Some("messaging".into()),
            on_behalf: None,
        }
    }

    #[test]
    fn only_a_method_declaring_a_remote_takes_its_calls() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let connection = 7101;
        set(
            connection,
            "shared",
            &json!([{"name": "remote-test", "methods": [
                {"name": "reload", "remote": ["host", "admin", "host"]},
                {"name": "status", "remote": ["host"]},
                {"name": "local"},
            ]}]),
        )
        .unwrap();
        takes_remote("remote-test", "reload", Remote::Host).unwrap();
        takes_remote("remote-test", "reload", Remote::Admin).unwrap();
        takes_remote("remote-test", "status", Remote::Host).unwrap();
        for (method, from) in [("status", Remote::Admin), ("local", Remote::Host)] {
            let refused = takes_remote("remote-test", method, from)
                .unwrap_err()
                .to_string();
            assert!(refused.starts_with("service_refused"), "{refused}");
        }
        assert!(
            takes_remote("remote-test", "missing", Remote::Host)
                .unwrap_err()
                .to_string()
                .starts_with("service_unknown")
        );
        let bad = set(
            connection,
            "shared",
            &json!([{"name": "remote-test", "methods": [{"name": "x", "remote": ["sandbox"]}]}]),
        );
        assert!(bad.is_err());
        let listed = list();
        let ours = listed["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "remote-test")
            .unwrap();
        assert_eq!(ours["methods"][0]["remote"], json!(["host", "admin"]));
        assert_eq!(ours["methods"][2]["remote"], json!([]));
        forget(connection);
    }

    #[test]
    fn declarations_are_checked_and_names_are_one_plugins() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (owner, other) = (7001, 7002);
        set(owner, "hub", &hub(&["plugin"])).unwrap();
        let taken = set(other, "other", &hub(&["any"])).unwrap_err();
        assert!(taken.to_string().contains("service_taken"), "{taken}");
        let event = set(
            other,
            "other",
            &json!([{"name": "elsewhere", "events": ["tasks"], "methods": [{"name": "x"}]}]),
        )
        .unwrap_err();
        assert!(event.to_string().contains("raises tasks"), "{event}");
        // Only the tasks service raises tasks.
        assert!(
            set(
                other,
                "other",
                &json!([{"name": "elsewhere", "events": ["tasks"],
                "methods": [{"name": "x"}]}])
            )
            .unwrap_err()
            .to_string()
            .contains("only the tasks service")
        );
        for bad in [
            json!([{"name": "Bad", "methods": [{"name": "x"}]}]),
            json!([{"name": "b", "methods": []}]),
            json!([{"name": "b", "methods": [{"name": "x", "callers": ["worker"]}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "deadline_ms": 1000000}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "max_args": 60000000}]}]),
            json!([{"name": "b", "methods": [{"name": "x"}, {"name": "x"}]}]),
            json!([{"name": "b", "events": ["agents"], "methods": [{"name": "x"}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "secret": 1}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "people": {"each": 2, "all": 1}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "people": {"each": 0, "all": 1}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "people": {"each": 1, "all": 17}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "max_args": 1000, "people": {"each": 1, "all": 1, "max_args": 1001}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "limits": {"Max": 1}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "limits": {"max": -1}}]}]),
            json!([{"name": "b", "methods": [{"name": "x", "limits": {"a": 1, "b": 1, "c": 1, "d": 1, "e": 1, "f": 1, "g": 1, "h": 1, "i": 1}}]}]),
        ] {
            assert!(set(other, "other", &bad).is_err(), "{bad}");
        }
        assert!(raises(owner, "tasks") && !raises(other, "tasks"));
        let listed = list();
        let ours = listed["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "test-hub")
            .unwrap();
        assert_eq!(ours["plugin"], "hub");
        assert_eq!(ours["methods"][0]["callers"], json!(["plugin"]));
        assert_eq!(ours["methods"][1]["callers"], json!([]));
        // People's use: bounded, its args within the method's and a link's.
        set(
            other,
            "other",
            &json!([{"name": "shared-test", "methods": [
                {"name": "offer", "people": {"each": 1, "all": 2, "fill": true}},
                {"name": "big", "max_args": 40000000, "people": {"each": 1, "all": 1}},
                {"name": "private", "limits": {"max_seconds": 1800}},
            ]}]),
        )
        .unwrap();
        let listed = list();
        let private = &listed["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "shared-test")
            .unwrap()["methods"][2];
        assert_eq!(private["limits"], json!({"max_seconds": 1800}), "{private}");
        assert!(declares("shared-test", "private") && !declares("shared-test", "absent"));
        assert_eq!(
            people("shared-test", "offer"),
            Some(PeopleDeclaration {
                each: 1,
                all: 2,
                max_args: Some(DEFAULT_ARGS),
                fill: true
            })
        );
        assert_eq!(
            people("shared-test", "big").unwrap().max_args,
            Some(MAX_PEOPLE_ARGS)
        );
        assert_eq!(people("shared-test", "private"), None);
        let shared = shared();
        let ours = shared["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "shared-test")
            .unwrap();
        assert_eq!(ours["methods"].as_array().unwrap().len(), 2, "{ours}");
        assert!(
            !shared["services"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["name"] == "test-hub"),
            "a service with no people's methods is not shared"
        );
        assert!(forget(other));
        assert!(forget(owner));
        assert!(
            !list()["services"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["name"] == "test-hub")
        );
    }

    #[test]
    fn calls_reach_their_plugin_once_and_end_with_it() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let owner = 7101;
        set(owner, "hub", &hub(&["plugin"])).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let publish = {
            let events = events.clone();
            move |event: &Event| events.lock().unwrap().push(event.clone())
        };
        let stop = AtomicBool::new(false);
        // Only the callers the method names, and the worker.
        let refused = begin(
            "test-hub",
            "snapshot",
            json!({}),
            Caller {
                kind: CallerKind::Any,
                plugin: None,
                on_behalf: None,
            },
            None,
        )
        .unwrap_err();
        assert!(refused.to_string().contains("service_refused"), "{refused}");
        let refused = begin("test-hub", "slow", json!({}), plugin_caller(), None).unwrap_err();
        assert!(refused.to_string().contains("service_refused"), "{refused}");
        // Answered: the plugin reads it once, with its caller.
        std::thread::scope(|scope| {
            let caller = vendetta_instance::scoped(scope, || {
                call(
                    &publish,
                    "test-hub",
                    "snapshot",
                    json!({"q": 1}),
                    plugin_caller(),
                    None,
                    &stop,
                )
            });
            let call = loop {
                if let Some(Event::ServiceCall { call, .. }) = events.lock().unwrap().first() {
                    break *call;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            // Refused before the plugin hears of it, which its caller can tell.
            for (service, args, code) in [
                ("test-hub", json!({}), "service_busy"),
                ("test-none", json!({}), "service_unknown"),
                (
                    "test-hub",
                    json!({"q": "y".repeat(100_000)}),
                    "service_too_large",
                ),
            ] {
                let refused =
                    call_as_worker(service, "snapshot", args, None, None, &stop).unwrap_err();
                assert!(refused.to_string().starts_with(code), "{refused}");
                assert!(refused.is::<NotCalled>(), "{refused}");
            }
            assert!(take(7999, call).is_err(), "another plugin read the call");
            let read = take(owner, call).unwrap();
            assert_eq!(read.args, json!({"q": 1}));
            assert_eq!(read.caller.plugin.as_deref(), Some("messaging"));
            assert!(take(owner, call).is_err(), "read twice");
            reply(owner, call, Ok(json!({"ok": true}))).unwrap();
            assert_eq!(caller.join().unwrap().unwrap(), json!({"ok": true}));
        });
        // A result over the bound fails the call, and the plugin hears so.
        std::thread::scope(|scope| {
            events.lock().unwrap().clear();
            let caller = vendetta_instance::scoped(scope, || {
                call(
                    &publish,
                    "test-hub",
                    "snapshot",
                    json!({}),
                    plugin_caller(),
                    None,
                    &stop,
                )
            });
            let call = loop {
                if let Some(Event::ServiceCall { call, .. }) = events.lock().unwrap().first() {
                    break *call;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            take(owner, call).unwrap();
            let large = reply(owner, call, Ok(json!({"x": "y".repeat(100)}))).unwrap_err();
            assert!(large.to_string().contains("service_too_large"));
            let error = caller.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("service_too_large"), "{error}");
            assert!(!error.is::<NotCalled>(), "the plugin did it: {error}");
        });
        // Unanswered: a timeout, cancelled with an event, never resent.
        events.lock().unwrap().clear();
        let late = call_as_worker("test-hub", "slow", json!({}), Some("ana"), None, &stop);
        assert!(late.unwrap_err().to_string().contains("service_timeout"));
        // The caller goes: cancelled.
        let gone = AtomicBool::new(true);
        let cancelled = call(
            &publish,
            "test-hub",
            "slow",
            json!({}),
            Caller {
                kind: CallerKind::Worker,
                plugin: None,
                on_behalf: None,
            },
            None,
            &gone,
        )
        .unwrap_err();
        assert!(cancelled.to_string().contains("service_cancelled"));
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, Event::ServiceCancelled { .. }))
        );
        // Its plugin ends: a call waiting fails, and the service goes.
        std::thread::scope(|scope| {
            events.lock().unwrap().clear();
            let caller = vendetta_instance::scoped(scope, || {
                call(
                    &publish,
                    "test-hub",
                    "snapshot",
                    json!({}),
                    plugin_caller(),
                    None,
                    &stop,
                )
            });
            while events.lock().unwrap().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(forget(owner));
            let error = caller.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("service_gone"), "{error}");
        });
        assert!(
            begin("test-hub", "snapshot", json!({}), plugin_caller(), None)
                .unwrap_err()
                .to_string()
                .contains("service_unknown")
        );
    }
}
