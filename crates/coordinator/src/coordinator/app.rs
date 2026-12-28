//! The coordinator's app (docs/dev/coordinator-apps.md, "Calls"): each of its
//! connections speaks the worker's control protocol, and is answered here.
//!
//! What every worker has is read from the lists they told (`joined.rs`), with
//! no worker asked. A call about an agent, a prompt, an alert or a worker's own
//! goes straight to that worker, one whole call with the rights the app has as
//! a plugin there. The rest (teams, order, schedules, speech, tasks, plugin
//! pages, the vault, what the app serves) goes over a channel to one worker,
//! the Master's first (`plugins.rs`); without one linked, that alone fails.

use super::{
    joins,
    link::settled::{ask_again, cut_off},
    plugins::{self, Rest},
    route::{self, WRAPPING},
    serve::Coordinator,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::BufReader,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use vendetta_base::conduit::{Conduit, Outgoing, Reply, respond};
use vendetta_people::people::remote::{
    Handles, SECTIONS, Target, Wrapping, add_named, keys_in, restore_id, run_time, sort_history,
    text,
};
use vendetta_protocol::{
    Event, Frame, Hello, Subscribe, Topic, Welcome,
    reach::{Reach, changes_nothing, reach},
    relayed_key,
    rpc::{
        coordinator::{FleetCall, valid_worker_id},
        hosts::PROVISIONED_HOST,
    },
    worker_identity, worker_key,
};
use vendetta_protocol_rt::deadline;

/// The events told from here; every other is the rest's worker's.
const TOPICS: &[Topic] = &[
    Topic::Agents,
    Topic::Transcripts,
    Topic::History,
    Topic::Projects,
    Topic::ProjectFiles,
    Topic::Alerts,
    Topic::Live,
    Topic::Notifications,
    Topic::Notes,
    Topic::Sandboxes,
    Topic::Prompts,
    Topic::Workers,
    Topic::Resync,
];

/// The lists read here, when asked for whole.
const LISTS: &[&str] = &[
    "list_agents",
    "list_history",
    "overview",
    "alerts",
    "live",
    "notifications",
    "list_projects",
    "project_files",
    "agent_notes",
];

/// What the app says of itself as it connects. Without a worker linked it is
/// taken as said, and the app connects anew once one is.
const SAID: &[&str] = &["subscribe", "set_services", "report_health", "hold_alerts"];

/// The most conversations one `list_history` names.
const NAMED: usize = 256;

/// How an owner's worker's answer reads to the app: its keys wrapped as its,
/// those of people's agents too, and a key that says its worker kept. Keys in a
/// made host's answers are its own.
const ANSWERS: Wrapping = Wrapping {
    key: said_by,
    ..WRAPPING
};

fn said_by(worker: &str, key: &str) -> Option<String> {
    match worker_identity(key) {
        Some(_) => Some(key.to_owned()),
        None => relayed_key(worker, key),
    }
}

/// An agent, or with `history` a conversation, as a handle names it: by its
/// wrapped key.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Named {
    key: String,
    history: bool,
}

impl Target for Named {
    const PREFIX: &'static str = "coordinator";
}

/// One call straight to a worker.
struct Direct {
    worker: String,
    method: String,
    /// Its keys still wrapped.
    params: Value,
    /// The agent's wrapped key.
    key: Option<String>,
    history: bool,
}

impl Direct {
    fn to(worker: &str, method: &str, params: &Value) -> Self {
        Self {
            worker: worker.to_owned(),
            method: method.to_owned(),
            params: params.clone(),
            key: None,
            history: false,
        }
    }

    fn of(named: Named, method: &str, params: &Value) -> Result<Self> {
        let (worker, _) = worker_identity(&named.key).context("Not a worker's key")?;
        Ok(Self {
            history: named.history,
            key: Some(named.key.clone()),
            ..Self::to(worker, method, params)
        })
    }
}

/// Makes `call` with the rights `plugin` has on its worker. Cut off on its way,
/// one that changes something is asked again under its request id, and the
/// worker that ran it gives its first answer.
fn ask(coordinator: &Coordinator, plugin: &str, call: Direct) -> Result<Value> {
    let Direct {
        worker,
        method,
        mut params,
        key,
        history,
    } = call;
    if params.is_null() {
        params = json!({});
    }
    route::unwrap_keys(&worker, &mut params)?;
    WRAPPING.unwrap_prompts(&worker, &method, &mut params);
    let within = run_time(&method, &params);
    let named = params
        .as_object_mut()
        .and_then(|params| params.remove("request_id"));
    let request_id = match named {
        Some(Value::String(id)) => Some(route::scoped(plugin, &id)),
        _ if changes_nothing(&method) => None,
        _ => Some(vendetta_protocol_rt::process::uuid()?),
    };
    let key = key.as_deref().and_then(worker_identity);
    let call = FleetCall {
        method,
        params,
        key: key.map(|(_, own)| own.to_owned()),
        history,
        request_id,
        ..Default::default()
    };
    let once = |within: Duration| {
        deadline::by(Instant::now() + within, || {
            let link = coordinator.router.link(&worker)?;
            let lease = link.lease_of_plugin(plugin);
            let mut lease = lease.map_err(|error| route::unsent(&error))?;
            route::passed(
                &mut lease,
                "fleet_call",
                serde_json::to_value(&call)?,
                within,
            )
        })
    };
    let end = Instant::now() + within + Duration::from_secs(5);
    let mut answer = match once(within) {
        Err(error) if call.request_id.is_some() && cut_off(&error) => {
            ask_again(error, end, |left| Some(once(left)))?
        }
        answer => answer?,
    };
    // What a worker has itself, as a sandbox, names no agent but by plain keys.
    if reach(&call.method) != Some(Reach::At) {
        let wrapping = match coordinator.registry.is_owner_worker(&worker) {
            true => ANSWERS,
            false => WRAPPING,
        };
        wrapping.wrap_answer(&worker, &call.method, &mut answer);
    }
    vendetta_protocol::computers::name(&worker, &mut answer);
    Ok(answer)
}

/// The worker a call is for and what `id` names there; `None` when no list
/// tells, and the Master's worker is asked.
type Place = Result<Option<(String, Value)>>;

/// Finds what a call names, waiting so long at most for the lists that are on
/// their way, and says whether one still is that may have it.
type Finds = fn(&Coordinator, &Value, Duration) -> (Place, bool);

/// The calls that name something only a worker's list places.
const PLACED: &[(&str, Finds)] = &[
    ("cancel_alert", place_alert),
    ("picture_read", place_picture),
];

/// Asks `method` of the worker `on` names, of what it is there.
fn ask_placed(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: &Value,
    (worker, own): (String, Value),
) -> Result<Value> {
    let mut call = Direct::to(&worker, method, params);
    call.params["id"] = own;
    let mut answer = ask(coordinator, plugin, call)?;
    if method == "cancel_alert" {
        answer["id"] = params["id"].clone();
    }
    Ok(answer)
}

/// `why` the worker `name` can't say whether it has what a call names.
fn unsaid((name, why): (String, &str)) -> anyhow::Error {
    anyhow::anyhow!("worker_unreachable: {name}: {why}")
}

/// The worker that set the alert `params` name, by its number in the joined
/// list or that worker's own.
fn place_alert(coordinator: &Coordinator, params: &Value, most: Duration) -> (Place, bool) {
    let Some(id) = params["id"].as_u64() else {
        return (Ok(None), false);
    };
    let joined = &coordinator.joined;
    let find = || joined.own_number(coordinator, "alerts", id);
    let place = |(worker, own): (String, u64)| {
        // Off now: its list is as it last was.
        match joined.away(coordinator, &worker) {
            Some(away) => Err(unsaid(away)),
            None => Ok(Some((worker, json!(own)))),
        }
    };
    if id & joins::ELSEWHERE != 0 {
        let its = |worker: &str| joins::alert_id(worker, id) == id;
        let comes = joined.wait(coordinator, "alerts", most, its).is_some();
        return match (find(), joined.silent(coordinator, "alerts", its)) {
            (Some(found), _) => (place(found), false),
            (None, Some(silent)) => (Err(unsaid(silent)), comes),
            (None, None) => (Err(anyhow::anyhow!("No alert {id} is waiting")), false),
        };
    }
    // The Master's worker's own number, which phones hold, before any other's.
    let master = super::joined::master(coordinator);
    let its = |worker: &str| master.as_deref() == Some(worker);
    let silent = joined.wait(coordinator, "alerts", most, its);
    match find() {
        Some(found) if silent.is_none() || its(&found.0) => return (place(found), false),
        _ => {}
    }
    match silent.or_else(|| joined.wait(coordinator, "alerts", most, |_| true)) {
        Some(silent) => (Err(unsaid(silent)), true),
        None => (find().map_or(Ok(None), place), false),
    }
}

/// The worker that drew the picture `params` name.
fn place_picture(coordinator: &Coordinator, params: &Value, most: Duration) -> (Place, bool) {
    let id = params["id"].as_str().unwrap_or_default();
    let joined = &coordinator.joined;
    let find = || {
        let drew = joined.drew(coordinator, id);
        drew.map(|worker| (worker, params["id"].clone()))
    };
    if let Some(drew) = find() {
        return (Ok(Some(drew)), false);
    }
    let silent = joined.wait(coordinator, "pictures", most, |_| true);
    match (find(), silent) {
        (None, Some(silent)) => (Err(unsaid(silent)), true),
        (drew, _) => (Ok(drew), false),
    }
}

/// One connection of the app's.
struct App {
    coordinator: Arc<Coordinator>,
    plugin: String,
    conduit: Arc<Conduit>,
    /// Its hello, said again to the worker the rest goes to.
    hello: Value,
    handles: Handles<Named>,
    /// In each of its handles, random: a client may keep one longer than its
    /// connection, or the coordinator, lasts.
    namespace: String,
    rest: Option<Rest>,
}

/// Serves one connection of the coordinator's plugin `plugin`.
pub(super) fn serve(
    stream: UnixStream,
    plugin: &str,
    coordinator: &Arc<Coordinator>,
    outgoing: &Arc<Outgoing>,
) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(Frame::Request { id, method, params }) = vendetta_protocol::read_frame(&mut reader)?
    else {
        bail!("A control connection starts with a request");
    };
    // The copies of the message logs are read there, with no worker.
    let reads = params["plugin"] == super::message_logs::reading::READER;
    if method == "hello" && reads && plugins::speaks_for_devices(plugin) {
        let taken = (reader, Arc::new(Mutex::new(stream)));
        return super::message_logs::reading::serve(coordinator, id, taken);
    }
    let conduit = Conduit::new(&stream, outgoing)?;
    let mut buf = Reply::default();
    let welcome = welcome(coordinator, &method, &params);
    let refused = welcome.is_err();
    respond(&conduit, &mut buf, id, welcome)?;
    let mut app = App {
        coordinator: coordinator.clone(),
        plugin: plugin.to_owned(),
        conduit: conduit.clone(),
        hello: params,
        handles: Handles::default(),
        namespace: vendetta_protocol_rt::process::uuid()?,
        rest: None,
    };
    while !refused && let Ok(Some(line)) = vendetta_link::read_line(&mut reader) {
        let Ok(Frame::Request { id, method, params }) = serde_json::from_slice::<Frame>(&line)
        else {
            continue;
        };
        let answer = match app.answer(id, &method, params) {
            Ok(Some(answer)) => Ok(answer),
            // Its worker answers.
            Ok(None) => continue,
            Err(error) => Err(error),
        };
        if respond(&conduit, &mut buf, id, answer).is_err() {
            break;
        }
    }
    if let Some(rest) = app.rest.take() {
        rest.end(coordinator);
    }
    conduit.close();
    let _ = stream.shutdown(std::net::Shutdown::Both);
    Ok(())
}

fn welcome(coordinator: &Coordinator, method: &str, params: &Value) -> Result<Value> {
    ensure!(method == "hello", "hello must come first");
    let hello: Hello = serde_json::from_value(params.clone())?;
    ensure!(
        hello.protocol == vendetta_protocol::PROTOCOL,
        "Protocol {} is not {}",
        hello.protocol,
        vendetta_protocol::PROTOCOL
    );
    Ok(serde_json::to_value(Welcome {
        protocol: vendetta_protocol::PROTOCOL,
        tmux_socket: Default::default(),
        build: coordinator.registry.build().clone(),
    })?)
}

impl App {
    /// Request `id`'s answer, or `None` when the rest's worker answers it.
    fn answer(&mut self, id: u64, method: &str, params: Value) -> Result<Option<Value>> {
        let coordinator = self.coordinator.clone();
        if let Some(answer) = plugins::answered(&coordinator, &self.plugin, method, &params) {
            return answer.map(Some);
        }
        if method == "subscribe" {
            return self.subscribe(id, params);
        }
        if LISTS.contains(&method) && whole(method, &params) {
            return Ok(Some(self.list(method, &params)));
        }
        if self.later(id, method, &params)? {
            return Ok(None);
        }
        if let Some(answer) = self.direct(method, &params)? {
            return Ok(Some(answer));
        }
        self.pass(id, method, params)
    }

    fn list(&mut self, method: &str, params: &Value) -> Value {
        let mut listing = self.coordinator.joined.answer(&self.coordinator, method);
        let lists: &[&str] = match method {
            "list_agents" => &["agents"],
            "list_history" => &["entries"],
            "overview" => &SECTIONS,
            _ => &[],
        };
        if method == "list_history"
            && let (Some(limit), Some(entries)) =
                (params["limit"].as_u64(), listing["entries"].as_array_mut())
        {
            entries.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        for list in lists {
            if let Some(rows) = listing[*list].as_array_mut() {
                self.name(rows, method == "list_history");
            }
        }
        listing
    }

    /// Gives each of `rows` this connection's handle, its picture and its
    /// waiting deletion.
    fn name(&mut self, rows: &mut [Value], history: bool) {
        let field = match history {
            true => "conversation_key",
            false => "process_key",
        };
        for row in &mut *rows {
            let key = text(row, field).to_owned();
            row["id"] = match worker_identity(&key).map(|(worker, _)| worker.to_owned()) {
                Some(worker) => {
                    let namespace = format!("{worker}-{}", self.namespace);
                    json!(self.handles.handle(&namespace, Named { key, history }))
                }
                None => Value::Null,
            };
        }
        let coordinator = &self.coordinator;
        coordinator.joined.mark(coordinator, rows.iter_mut());
    }

    /// The answer of the worker `params` name something of; `None` when they
    /// name none.
    fn direct(&mut self, method: &str, params: &Value) -> Result<Option<Value>> {
        let coordinator = self.coordinator.clone();
        let ask = |call: Direct| ask(&coordinator, &self.plugin, call);
        let handle = params["id"].as_str().unwrap_or_default();
        if let Some(named) = self.handles.get(handle).cloned() {
            let mut answer = ask(Direct::of(named, method, params)?)?;
            restore_id(&mut answer, json!(handle));
            return Ok(Some(answer));
        }
        let elsewhere = |fields: &[&str]| {
            let keys = keys_in(params, fields).into_iter();
            keys.filter(|key| worker_identity(key).is_some())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        if let Some((_, place)) = PLACED.iter().find(|(placed, _)| *placed == method) {
            let on = place(&coordinator, params, Duration::ZERO).0?;
            let ask = |on| ask_placed(&coordinator, &self.plugin, method, params, on);
            return on.map(ask).transpose();
        }
        match method {
            "prompts" => return self.prompts(params),
            "list_history" => return self.history(params),
            "cancel_prompt" | "edit_prompt" | "hear_prompt" => {
                let prompt = params["prompt"].as_str().unwrap_or_default();
                let worker = vendetta_protocol::prompt_worker(prompt);
                let call = worker.map(|(worker, _)| Direct::to(worker, method, params));
                return call.map(ask).transpose();
            }
            _ => {}
        }
        match reach(method) {
            Some(Reach::Agent(names, _)) if names.contains(&"id") => {
                // One of an earlier connection's.
                ensure!(
                    !handle.starts_with("coordinator-"),
                    "Agent closed or restarted; refresh list_agents"
                );
                let named = elsewhere(&["conversation_key"]).into_iter().next();
                let Some(key) = named.filter(|_| handle.is_empty()) else {
                    return Ok(None);
                };
                let named = Named { key, history: true };
                let mut answer = ask(Direct::of(named, method, params)?)?;
                restore_id(&mut answer, params["id"].clone());
                Ok(Some(answer))
            }
            Some(Reach::Agent(names, _)) => {
                let keys = elsewhere(names);
                let on = |key: &String| worker_identity(key).map(|(worker, _)| worker.to_owned());
                let one = keys.len() == keys_in(params, names).len()
                    && keys.iter().all(|key| on(key) == on(&keys[0]));
                let Some(key) = keys.first().filter(|_| one) else {
                    return Ok(None);
                };
                let named = Named {
                    key: key.clone(),
                    history: false,
                };
                ask(Direct::of(named, method, params)?).map(Some)
            }
            Some(Reach::Kept) => {
                let Some(key) = elsewhere(&["conversation_key"]).into_iter().next() else {
                    return Ok(None);
                };
                let named = Named {
                    key,
                    history: false,
                };
                ask(Direct::of(named, method, params)?).map(Some)
            }
            // Which of a worker's agents a file takes is the rest's to find.
            Some(Reach::At) if method != "adopt_declared" && params["person"].is_null() => {
                let at = params["at"].as_str().unwrap_or_default();
                if at.is_empty() {
                    return Ok(None);
                }
                let worker = match valid_worker_id(at) {
                    true => at.to_owned(),
                    false => (coordinator.registry.id_of(at))
                        .with_context(|| format!("worker_unreachable: no worker {at} is linked"))?,
                };
                let mut call = Direct::to(&worker, method, params);
                if let Some(params) = call.params.as_object_mut() {
                    params.remove("at");
                }
                ask(call).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// A conversation's prompts of its worker, and those named by id each of
    /// the worker it was sent to. One whose worker can't be asked is
    /// `unanswered`, never left out as though that worker had forgotten it.
    fn prompts(&self, params: &Value) -> Result<Option<Value>> {
        let ask = |call: Direct| ask(&self.coordinator, &self.plugin, call);
        if let Some((worker, _)) = params["conversation_key"]
            .as_str()
            .and_then(worker_identity)
        {
            return ask(Direct::to(worker, "prompts", params)).map(Some);
        }
        let mut on: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for prompt in keys_in(params, &["prompts"]) {
            let Some((worker, _)) = vendetta_protocol::prompt_worker(prompt) else {
                return Ok(None);
            };
            on.entry(worker).or_default().push(prompt);
        }
        if on.is_empty() {
            return Ok(None);
        }
        let answers: Vec<_> = std::thread::scope(|scope| {
            let asked: Vec<_> = (on.iter())
                .map(|(worker, prompts)| {
                    let call = Direct::to(worker, "prompts", &json!({"prompts": prompts}));
                    (
                        worker,
                        prompts,
                        vendetta_instance::scoped(scope, || ask(call)),
                    )
                })
                .collect();
            let join = asked.into_iter().filter_map(|(worker, prompts, asked)| {
                asked.join().ok().map(|answer| (worker, prompts, answer))
            });
            join.collect()
        });
        let mut listed = json!({"prompts": []});
        for (worker, prompts, answer) in answers {
            match answer {
                Ok(answer) => {
                    for field in ["prompts", "unanswered"] {
                        add_named(&mut listed, field, answer[field].clone());
                    }
                }
                // Never to be answered: the app may not follow it, or its worker left.
                Err(error) if never_to_ask(&error) => {}
                Err(_) if self.coordinator.registry.name(worker).is_none() => {}
                Err(_) => add_named(&mut listed, "unanswered", json!(prompts)),
            }
        }
        Ok(Some(listed))
    }

    /// `list_history` of conversations named by key, each asked of its worker,
    /// which finds one of any age. A worker that can't be asked fails the call:
    /// its conversation is unknown, never gone.
    fn history(&mut self, params: &Value) -> Result<Option<Value>> {
        let coordinator = self.coordinator.clone();
        let keys = keys_in(params, &["conversation_key", "conversation_keys"]);
        let mut on: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for key in &keys {
            let Some((worker, _)) = worker_identity(key) else {
                return Ok(None);
            };
            on.entry(worker).or_default().push(key);
        }
        if on.is_empty() {
            return Ok(None);
        }
        ensure!(
            keys.len() <= NAMED,
            "conversation_keys names at most {NAMED}"
        );
        let master = super::joined::master(&coordinator);
        let teams = coordinator.shared.teams();
        let mut listing = json!({"entries": []});
        let mut rows = Vec::new();
        for (worker, keys) in on {
            let own = |key: &&str| worker_identity(key).map(|(_, own)| own.to_owned());
            let own: Vec<String> = keys.iter().filter_map(own).collect();
            let asked = json!({"conversation_keys": own});
            let name = coordinator.registry.name(worker);
            let answer = match &name {
                None => super::serve::history_of_former(&coordinator, worker, &asked)?,
                Some(name) => {
                    let call = Direct {
                        key: Some(keys[0].to_owned()),
                        ..Direct::to(worker, "list_history", &asked)
                    };
                    ask(&coordinator, &self.plugin, call).map_err(|error| unheard(name, error))?
                }
            };
            for field in ["recorded", "deleted"] {
                add_named(&mut listing, field, answer[field].clone());
            }
            if answer["incomplete"] == true {
                listing["incomplete"] = json!(true);
            }
            for mut row in joins::objects(&answer, "entries") {
                if keys.contains(&text(&row, "conversation_key")) {
                    let name = name.as_deref().unwrap_or_default();
                    joins::entry(&mut row, worker, name, master.as_deref() == Some(worker));
                    joins::managed(&mut row, &teams);
                    rows.push(row);
                }
            }
        }
        self.name(&mut rows, true);
        listing["entries"] = json!(rows);
        sort_history(&mut listing);
        Ok(Some(listing))
    }

    /// Answers request `id`, one of [`PLACED`], on a thread of its own once the
    /// lists that say whose it is have come: the calls after it on this
    /// connection go on. False when none is on its way.
    fn later(&self, id: u64, method: &str, params: &Value) -> Result<bool> {
        let Some(&(_, place)) = PLACED.iter().find(|(placed, _)| *placed == method) else {
            return Ok(false);
        };
        if !place(&self.coordinator, params, Duration::ZERO).1 {
            return Ok(false);
        }
        let (coordinator, plugin) = (self.coordinator.clone(), self.plugin.clone());
        let (conduit, method, params) = (self.conduit.clone(), method.to_owned(), params.clone());
        vendetta_instance::Builder::new()
            .name("coord-app-waits".into())
            .spawn(move || {
                let most = super::joined::longest_wait();
                let answer = (place(&coordinator, &params, most).0)
                    .and_then(|on| match on {
                        Some(on) => Ok(on),
                        // As the rest goes: the Master's worker says what it knows of it.
                        None => (super::joined::master(&coordinator))
                            .map(|master| (master, params["id"].clone()))
                            .context("worker_unreachable: the Master's worker is not known"),
                    })
                    .and_then(|on| ask_placed(&coordinator, &plugin, &method, &params, on));
                let _ = respond(&conduit, &mut Reply::default(), id, answer);
            })?;
        Ok(true)
    }

    fn subscribe(&mut self, id: u64, params: Value) -> Result<Option<Value>> {
        let asked: Subscribe = serde_json::from_value(params)?;
        let (here, rest): (Vec<Topic>, Vec<Topic>) =
            (asked.topics.into_iter()).partition(|topic| TOPICS.contains(topic));
        self.coordinator.subscribers.follow(&self.conduit, here);
        if rest.is_empty() {
            return Ok(Some(json!({})));
        }
        self.pass(id, "subscribe", json!({"topics": rest}))
    }

    /// Hands request `id` to the rest's worker, which answers it.
    fn pass(&mut self, id: u64, method: &str, params: Value) -> Result<Option<Value>> {
        let coordinator = &self.coordinator;
        if self.rest.is_none() {
            if SAID.contains(&method) && plugins::pick(coordinator).is_none() {
                coordinator.app_waits.add(&self.conduit);
                if plugins::pick(coordinator).is_some() {
                    coordinator.app_waits.end();
                }
                return Ok(Some(json!({})));
            }
            let rest = Rest::open(coordinator, &self.plugin, &self.hello, &self.conduit)?;
            self.rest = Some(rest);
        }
        let rest = self.rest.as_mut().context("its worker is gone")?;
        rest.pass(coordinator, &self.plugin, id, method, params)?;
        Ok(None)
    }
}

/// Whether `params` ask for all of `method`'s list.
pub(super) fn whole(method: &str, params: &Value) -> bool {
    let mut fields = params.as_object().into_iter().flatten();
    fields.all(|(field, value)| {
        value.is_null() || method == "list_history" && field == "limit" && value.is_u64()
    })
}

/// Whether a worker's refusal says that the app may never ask it this.
fn never_to_ask(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}");
    let codes = ["owner_only", PROVISIONED_HOST];
    codes.iter().any(|code| said.contains(&format!("{code}: ")))
}

/// Why worker `name` gave no history. One that just started says so itself.
fn unheard(name: &str, error: anyhow::Error) -> anyhow::Error {
    let said = format!("{error:#}");
    let codes = ["worker_unreachable: ", "worker_starting: "];
    match codes.iter().any(|code| said.starts_with(code)) {
        true => error,
        false => error.context(format!(
            "worker_unreachable: {name} did not give its history"
        )),
    }
}

/// The connections made while no worker was linked, which end once one is.
#[derive(Default)]
pub struct Waits(Mutex<Vec<Weak<Conduit>>>);

impl Waits {
    fn add(&self, conduit: &Arc<Conduit>) {
        let mut waits = self.0.lock().unwrap();
        waits.retain(|one| one.strong_count() > 0);
        waits.push(Arc::downgrade(conduit));
    }

    /// A worker linked: the app connects anew, and says to it what it said here.
    pub(super) fn end(&self) {
        for conduit in std::mem::take(&mut *self.0.lock().unwrap()) {
            if let Some(conduit) = conduit.upgrade() {
                shut(&conduit);
            }
        }
    }
}

/// Ends the app's connection, which it makes again by itself.
pub(super) fn shut(conduit: &Conduit) {
    if let Ok(peer) = conduit.peer() {
        let _ = peer.shutdown(std::net::Shutdown::Both);
    }
}

/// Tells the app of worker `id`'s `event`. Of what changed in its lists it hears
/// once they are here ([`list_told`]).
pub(super) fn heard(coordinator: &Coordinator, id: &str, event: &Event) {
    let wrap = match coordinator.registry.is_owner_worker(id) {
        true => relayed_key,
        false => worker_key,
    };
    let event = match event {
        Event::Transcript { process_key } => {
            wrap(id, process_key).map(|process_key| Event::Transcript { process_key })
        }
        Event::PersonNotes { conversation_key } => wrap(id, conversation_key)
            .map(|conversation_key| Event::PersonNotes { conversation_key }),
        Event::Sandboxes | Event::Prompts => Some(event.clone()),
        _ => None,
    };
    if let Some(event) = event {
        coordinator.subscribers.publish(&event);
    }
}

/// What is read again once a worker's list `method` is another.
pub(super) fn events_of(method: &str) -> &'static [Event] {
    match method {
        "list_history" => &[Event::History],
        "list_projects" => &[Event::Projects],
        "project_files" => &[Event::ProjectFiles],
        "alerts" => &[Event::Alerts],
        "agent_notes" => &[Event::Notes],
        "live" => &[Event::Live],
        "notifications" => &[Event::Notifications],
        "pictures" => &[Event::Agents, Event::History],
        // The overview is read again after these.
        "overview" => &[Event::Agents],
        _ => &[],
    }
}

/// A worker's list `method` is another now.
pub(super) fn list_told(coordinator: &Coordinator, method: &str) {
    for event in events_of(method) {
        coordinator.subscribers.publish(event);
    }
}

/// A worker's link came or went: every list is another.
pub(super) fn links_changed(coordinator: &Coordinator) {
    for event in [
        Event::Agents,
        Event::History,
        Event::Projects,
        Event::ProjectFiles,
        Event::Alerts,
        Event::Live,
        Event::Notifications,
        Event::Notes,
        Event::Sandboxes,
        Event::Prompts,
    ] {
        coordinator.subscribers.publish(&event);
    }
}

/// What the rows say beside what their workers told: the teams, the deletions
/// that wait, the workers' names and which is the Master's.
#[derive(Default, PartialEq)]
pub struct Marks {
    shared: Vec<u64>,
    deletions: u64,
    names: Vec<(String, String)>,
    master: Option<String>,
}

/// Has the rows read again when their marks are others.
pub(super) fn marks_changed(coordinator: &Coordinator) {
    if !coordinator.runs_app {
        return;
    }
    let records = coordinator.registry.records().into_iter();
    let now = Marks {
        shared: coordinator.shared.versions().to_vec(),
        deletions: coordinator.deletions.version(),
        names: records.map(|record| (record.id, record.name)).collect(),
        master: super::joined::master(coordinator),
    };
    let news = {
        let mut told = coordinator.app_marks.lock().unwrap();
        *told != now && {
            *told = now;
            true
        }
    };
    if news {
        coordinator.subscribers.publish(&Event::Agents);
        coordinator.subscribers.publish(&Event::History);
    }
}
