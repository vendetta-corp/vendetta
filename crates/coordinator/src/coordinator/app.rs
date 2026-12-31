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
    plugins::{self, Rest, UnderWay},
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
use vendetta_base::link::offers::{self, ServicePick, SessionPick, UiPick};
use vendetta_people::people::remote::{
    Handles, SECTIONS, Target, Wrapping, add_named, keys_in, restore_id, run_time, sort_history,
    text,
};
use vendetta_protocol::{
    Event, Frame, Hello, Subscribe, Topic, Welcome,
    reach::{Reach, changes_nothing, reach},
    relayed_key,
    rpc::{
        coordinator::{FleetCall, OFFERS_PROTOCOL, valid_worker_id},
        harnesses::HarnessLogo,
        homes::redirect,
        hosts::PROVISIONED_HOST,
        plugins::CallService,
        ui::{ContributionList, PluginContribution, UiPageKeys},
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
    Topic::Ui,
    Topic::Services,
    Topic::Harnesses,
    Topic::Groups,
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

/// The worker that set an alert and its own number of it; `None` when no list
/// tells, and the Master's worker is asked.
type Place = Result<Option<(String, u64)>>;

/// Cancels the alert `params` name as its worker `on` numbers it.
fn cancel_on(
    coordinator: &Coordinator,
    plugin: &str,
    params: &Value,
    (worker, own): (String, u64),
) -> Result<Value> {
    let call = Direct::to(&worker, "cancel_alert", &json!({"id": own}));
    let mut cancelled = ask(coordinator, plugin, call)?;
    cancelled["id"] = params["id"].clone();
    Ok(cancelled)
}

/// `why` the worker `name` can't say whether it has what a call names.
fn unsaid((name, why): (String, &str)) -> anyhow::Error {
    anyhow::anyhow!("worker_unreachable: {name}: {why}")
}

/// The worker that set the alert `params` name, by its number in the joined
/// list or that worker's own, waiting so long at most for a list on its way; and
/// whether one still is that may have it.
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
            None => Ok(Some((worker, own))),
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
    let owners = |worker: &str| coordinator.registry.is_owner_worker(worker);
    match silent.or_else(|| joined.wait(coordinator, "alerts", most, owners)) {
        Some(silent) => (Err(unsaid(silent)), true),
        None => (find().map_or(Ok(None), place), false),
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
    under_way: Arc<UnderWay>,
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
        under_way: Arc::default(),
    };
    while !refused && let Ok(Some(line)) = vendetta_link::read_line(&mut reader) {
        let Ok(Frame::Request { id, method, params }) = serde_json::from_slice::<Frame>(&line)
        else {
            continue;
        };
        if !app.under_way.begin(id, &method, &params) {
            let moved = "coordinator_unreachable: not run, the app connects anew; try again";
            let _ = respond(&conduit, &mut buf, id, Err(anyhow::anyhow!(moved)));
            break;
        }
        let answer = match app.answer(id, &method, params) {
            Ok(Some(answer)) => Ok(answer),
            // Its worker answers.
            Ok(None) => continue,
            Err(error) => Err(error),
        };
        let carried_out = answer.is_ok();
        if respond(&conduit, &mut buf, id, answer).is_err() {
            break;
        }
        app.under_way.done(id, carried_out);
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

/// Groups are for the admin's devices alone.
fn may_ask_for_groups(plugin: &str, what: &str) -> Result<()> {
    ensure!(
        plugins::speaks_for_devices(plugin),
        "owner_only: {what} is for the owner's app, not the {plugin} plugin"
    );
    Ok(())
}

fn may_follow(plugin: &str, topics: &[Topic]) -> Result<()> {
    match topics.contains(&Topic::Groups) {
        true => may_ask_for_groups(plugin, "the topic of groups"),
        false => Ok(()),
    }
}

impl App {
    /// Request `id`'s answer, or `None` when the rest's worker answers it.
    fn answer(&mut self, id: u64, method: &str, mut params: Value) -> Result<Option<Value>> {
        let coordinator = self.coordinator.clone();
        redirect(&mut params, |key| coordinator.homes.present(key));
        if let Some(answer) = plugins::answered(&coordinator, &self.plugin, method, &params) {
            return answer.map(Some);
        }
        if method == "subscribe" {
            return self.subscribe(id, params);
        }
        if vendetta_protocol::rpc::group_chats::OWNERS.contains(&method) {
            // The admin's devices alone, and no worker is asked for it.
            may_ask_for_groups(&self.plugin, method)?;
            return super::groups::answer(&coordinator, None, method, params).map(Some);
        }
        if LISTS.contains(&method) && whole(method, &params) {
            return Ok(Some(self.list(method, &params)));
        }
        if method == "harnesses" {
            let listed = coordinator.joined.harnesses(&coordinator)?;
            return Ok(Some(serde_json::to_value(listed)?));
        }
        if method == "harness_logo" {
            let logo: HarnessLogo = serde_json::from_value(params.clone())?;
            let worker = coordinator.joined.has_logo(&coordinator, &logo)?;
            let call = Direct::to(&worker, method, &params);
            return ask(&coordinator, &self.plugin, call).map(Some);
        }
        if method == "cancel_alert" && self.cancel_later(id, &params)? {
            return Ok(None);
        }
        if method == "service_call" {
            plugins::note_voice(&coordinator, &self.plugin, &params);
        }
        if let Some(answer) = self.plugin_routed(method, &params)? {
            return Ok(Some(answer));
        }
        if let Some(answer) = self.direct(method, &params)? {
            return Ok(Some(answer));
        }
        self.pass(id, method, params)
    }

    /// Routes `ui_contributions`, `ui_page`, `ui_call`, `ui_page_keys`,
    /// `services`, and `service_call` (without `at`) across all computers by
    /// the one fleet offer rule (`vendetta_base::link::offers`). Falls back to
    /// `Rest` only when older workers (`< OFFERS_PROTOCOL`) are linked and no
    /// newer worker offers the target.
    fn plugin_routed(&self, method: &str, params: &Value) -> Result<Option<Value>> {
        if !matches!(
            method,
            "ui_contributions"
                | "ui_page"
                | "ui_call"
                | "ui_page_keys"
                | "services"
                | "service_call"
        ) {
            return Ok(None);
        }
        if method == "service_call" && !params["at"].is_null() {
            return Ok(None);
        }
        let coordinator = &self.coordinator;
        let has_older = coordinator.router.all().iter().any(|(id, _, _)| {
            coordinator.registry.is_owner_worker(id)
                && coordinator.registry.current(id).is_ok()
                && !coordinator.registry.speaks(id, OFFERS_PROTOCOL)
        });
        let has_newer = coordinator.router.all().iter().any(|(id, _, _)| {
            coordinator.registry.is_owner_worker(id)
                && coordinator.registry.current(id).is_ok()
                && coordinator.registry.speaks(id, OFFERS_PROTOCOL)
        });
        let workers = coordinator.joined.plugin_offers(coordinator);
        let any_known = workers.iter().any(|w| !w.plugins.is_empty());
        if !has_newer && has_older && !any_known {
            return Ok(None);
        }
        match method {
            "ui_page_keys" => {
                let args: UiPageKeys = serde_json::from_value(params.clone())?;
                if coordinator
                    .page_letters
                    .lock()
                    .unwrap()
                    .set_taken(args.taken.into_iter().collect())
                {
                    coordinator.subscribers.publish(&Event::Ui {
                        plugin: vendetta_plugins::ui::WORKER.to_owned(),
                    });
                }
                Ok(Some(json!({})))
            }
            "ui_contributions" => {
                let mut list = offers::merge_contributions(&workers);
                coordinator.page_letters.lock().unwrap().give(&mut list);
                Ok(Some(serde_json::to_value(list)?))
            }
            "services" => {
                let list = offers::merge_services(&workers);
                Ok(Some(serde_json::to_value(list)?))
            }
            "ui_page" | "ui_call" => {
                let plugin = params["plugin"].as_str().unwrap_or_default();
                let mut forward = params.clone();
                let marked = forward["page"]
                    .as_str()
                    .and_then(offers::page_worker)
                    .map(|(w, inner)| (w.to_owned(), inner.to_owned()));
                let picked = if let Some((ref target_id, ref inner)) = marked {
                    forward["page"] = json!(inner);
                    offers::pick_ui_plugin_at(&workers, plugin, target_id)
                } else {
                    let chat_worker = offers::context_worker(&forward);
                    offers::pick_ui_plugin_for_chat(&workers, plugin, chat_worker)
                };
                match picked {
                    UiPick::Linked { worker_id, .. } => {
                        let mut answer = ask(
                            coordinator,
                            &self.plugin,
                            Direct::to(&worker_id, method, &forward),
                        )?;
                        let default_id = match offers::pick_ui_plugin(&workers, plugin) {
                            UiPick::Linked { worker_id, .. } => Some(worker_id),
                            _ => None,
                        };
                        if marked.is_some() || default_id.as_deref() != Some(worker_id.as_str()) {
                            offers::mark_page_links(&mut answer, plugin, &worker_id);
                        }
                        Ok(Some(answer))
                    }
                    UiPick::Away { message, .. } => bail!("worker_unreachable: {message}"),
                    UiPick::None if has_older && marked.is_none() => Ok(None),
                    UiPick::None if method == "ui_page" => {
                        let page = params["page"].as_str().unwrap_or_default();
                        bail!("ui_page_unknown: {plugin} has no page {page}")
                    }
                    UiPick::None => bail!("ui_unknown: no plugin {plugin} publishes UI"),
                }
            }
            "service_call" => {
                let args: CallService = serde_json::from_value(params.clone())?;
                let (service, call_method) = (args.service.as_str(), args.method.as_str());
                let call_args = if args.args.is_null() {
                    json!({})
                } else {
                    args.args.clone()
                };
                match offers::pick_service_with_session(
                    &workers,
                    &coordinator.sessions,
                    service,
                    call_method,
                    &call_args,
                ) {
                    SessionPick::Pinned(target) => ask(
                        coordinator,
                        &self.plugin,
                        Direct::to(&target.worker_id, "service_call", params),
                    )
                    .map(Some),
                    SessionPick::Away { message, .. } => bail!("worker_unreachable: {message}"),
                    SessionPick::Gone => bail!("service_gone: its plugin stopped"),
                    SessionPick::Normal(ServicePick::Linked(targets)) => {
                        if targets[0].method.fill && targets.len() > 1 {
                            let mut merged: Option<Value> = None;
                            let mut first_err: Option<anyhow::Error> = None;
                            for target in &targets {
                                match ask(
                                    coordinator,
                                    &self.plugin,
                                    Direct::to(&target.worker_id, "service_call", params),
                                ) {
                                    Ok(answer) => {
                                        merged = Some(match merged {
                                            Some(acc) => offers::fill(acc, answer),
                                            None => answer,
                                        });
                                    }
                                    Err(err) if first_err.is_none() => first_err = Some(err),
                                    Err(_) => {}
                                }
                            }
                            match merged {
                                Some(value) => Ok(Some(value)),
                                None => Err(first_err.unwrap_or_else(|| {
                                    anyhow::anyhow!("service_unknown: no service {service}")
                                })),
                            }
                        } else {
                            let target = &targets[0];
                            let answer = ask(
                                coordinator,
                                &self.plugin,
                                Direct::to(&target.worker_id, "service_call", params),
                            )?;
                            if let Some(id) =
                                offers::session_id(&target.method, &call_args, &answer)
                            {
                                coordinator.sessions.pin(service, id, &target.worker_id);
                            }
                            Ok(Some(answer))
                        }
                    }
                    SessionPick::Normal(ServicePick::Away { message, .. }) => {
                        bail!("worker_unreachable: {message}")
                    }
                    SessionPick::Normal(ServicePick::None) if has_older => Ok(None),
                    SessionPick::Normal(ServicePick::None) => {
                        bail!("service_unknown: no service {service}")
                    }
                }
            }
            _ => Ok(None),
        }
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
        if let Some(mut named) = self.handles.get(handle).cloned() {
            named.key = coordinator.homes.present(&named.key).unwrap_or(named.key);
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
        match method {
            "prompts" => return self.prompts(params),
            "list_history" => return self.history(params),
            "cancel_alert" => {
                let on = place_alert(&coordinator, params, Duration::ZERO).0?;
                let cancel = |on| cancel_on(&coordinator, &self.plugin, params, on);
                return on.map(cancel).transpose();
            }
            // Never waited for: the app reads one between a device's frames, and
            // devices ask again.
            "picture_read" => {
                let joined = &coordinator.joined;
                let Some(worker) = joined.drew(&coordinator, handle) else {
                    let all = |_: &str| true;
                    return match joined.wait(&coordinator, "pictures", Duration::ZERO, all) {
                        Some(silent) => Err(unsaid(silent)),
                        None => Ok(None),
                    };
                };
                return ask(Direct::to(&worker, method, params)).map(Some);
            }
            "cancel_prompt" | "edit_prompt" | "hear_prompt" | "queue_prompt" => {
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
        coordinator.homes.arrange(&mut rows);
        self.name(&mut rows, true);
        listing["entries"] = json!(rows);
        sort_history(&mut listing);
        Ok(Some(listing))
    }

    /// Cancels the alert `params` name on a thread of its own, once the lists that
    /// say whose it is have come, and answers request `id`: the calls after it on
    /// this connection go on. False when none is on its way.
    fn cancel_later(&self, id: u64, params: &Value) -> Result<bool> {
        if !place_alert(&self.coordinator, params, Duration::ZERO).1 {
            return Ok(false);
        }
        let (coordinator, plugin) = (self.coordinator.clone(), self.plugin.clone());
        let (conduit, params) = (self.conduit.clone(), params.clone());
        let under_way = self.under_way.clone();
        vendetta_instance::Builder::new()
            .name("coord-app-waits".into())
            .spawn(move || {
                let most = super::joined::longest_wait();
                let answer = (place_alert(&coordinator, &params, most).0)
                    .and_then(|on| match on {
                        Some(on) => Ok(on),
                        // As the rest goes: the Master's worker says what it knows of it.
                        None => super::joined::master(&coordinator)
                            .zip(params["id"].as_u64())
                            .context("worker_unreachable: the Master's worker is not known"),
                    })
                    .and_then(|on| cancel_on(&coordinator, &plugin, &params, on));
                let _ = respond(&conduit, &mut Reply::default(), id, answer);
                under_way.done(id, true);
            })?;
        Ok(true)
    }

    fn subscribe(&mut self, id: u64, params: Value) -> Result<Option<Value>> {
        let asked: Subscribe = serde_json::from_value(params)?;
        may_follow(&self.plugin, &asked.topics)?;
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
            let rest = Rest::open(
                coordinator,
                &self.plugin,
                &self.hello,
                &self.conduit,
                &self.under_way,
            )?;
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
        Event::Sandboxes | Event::Prompts | Event::Services => Some(event.clone()),
        Event::Ui { plugin } if coordinator.registry.is_owner_worker(id) => {
            let workers = coordinator.joined.plugin_offers(coordinator);
            let ours = if offers::is_every_plugin(&workers, plugin) {
                workers.iter().any(|w| {
                    w.id == id && w.linked && w.plugins.iter().any(|o| o.plugin == *plugin)
                })
            } else {
                match offers::pick_ui_plugin(&workers, plugin) {
                    UiPick::Linked { worker_id, .. } => worker_id == id,
                    _ => false,
                }
            };
            ours.then(|| event.clone())
        }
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
        "harnesses" => &[Event::Harnesses],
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

/// A worker's `plugin_offers` list changed: refresh services only when services
/// changed, and refresh UI only for the plugins whose offer changed.
pub(super) fn offers_told(
    coordinator: &Coordinator,
    services_changed: bool,
    ui_plugins: &[String],
) {
    if services_changed {
        coordinator.subscribers.publish(&Event::Services);
    }
    for plugin in ui_plugins {
        coordinator.subscribers.publish(&Event::Ui {
            plugin: plugin.clone(),
        });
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
        Event::Services,
    ] {
        coordinator.subscribers.publish(&event);
    }
    let mut plugins: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for worker in coordinator.joined.plugin_offers(coordinator) {
        for offer in worker.plugins {
            plugins.insert(offer.plugin);
        }
    }
    for plugin in plugins {
        coordinator.subscribers.publish(&Event::Ui { plugin });
    }
}

/// Page-letter assignments for the coordinator's app's merged contributions.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptLetters {
    #[serde(default)]
    letters: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    taken: Option<std::collections::BTreeSet<String>>,
}

#[derive(Default)]
pub struct PageLetters {
    path: Option<std::path::PathBuf>,
    kept: KeptLetters,
}

impl PageLetters {
    pub(super) fn open(path: std::path::PathBuf) -> Self {
        let kept = vendetta_protocol_rt::load_json(&path, 64 * 1024).unwrap_or_default();
        Self {
            path: Some(path),
            kept,
        }
    }

    fn save(&self) {
        if let Some(path) = &self.path
            && let Ok(bytes) = serde_json::to_vec(&self.kept)
        {
            let _ = vendetta_protocol_rt::write_private(path, &bytes);
        }
    }

    fn page_id(c: &PluginContribution) -> Option<String> {
        let item = &c.contribution;
        (item.slot == "nav" && !item.home && item.on["page"].is_string())
            .then(|| format!("nav:{}/{}", c.plugin, item.id))
    }

    pub(super) fn give(&mut self, list: &mut ContributionList) {
        use vendetta_kit::keymap::{NavEntry, Overrides, bound_letters, nav_letters};
        let entries: Vec<NavEntry> = list
            .contributions
            .iter()
            .filter_map(|c| {
                Some(NavEntry {
                    id: Self::page_id(c)?,
                    title: c.contribution.label.clone(),
                    key: c.contribution.key.clone(),
                })
            })
            .collect();
        let taken = self
            .kept
            .taken
            .clone()
            .unwrap_or_else(|| bound_letters(&Overrides::new(), false));
        let given = nav_letters(&entries, &taken, &self.kept.letters);
        let changed = given
            .iter()
            .any(|(id, l)| self.kept.letters.get(id) != Some(l));
        self.kept.letters.extend(given.clone());
        for c in &mut list.contributions {
            if let Some(id) = Self::page_id(c) {
                c.contribution.letter = given.get(&id).cloned();
            }
        }
        if changed {
            self.save();
        }
    }

    pub(super) fn set_taken(&mut self, taken: std::collections::BTreeSet<String>) -> bool {
        let taken: std::collections::BTreeSet<String> = taken
            .into_iter()
            .map(|l| l.to_lowercase())
            .filter(|l| l.len() == 1 && l.chars().all(|c| c.is_ascii_lowercase()))
            .collect();
        if self.kept.taken.as_ref() == Some(&taken) {
            return false;
        }
        self.kept.letters.retain(|_, l| !taken.contains(l));
        self.kept.taken = Some(taken);
        self.save();
        true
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_groups_the_app_alone_is_told() {
        let topics = [Topic::Agents, Topic::Groups];
        assert!(may_follow("app", &topics).is_ok());
        for plugin in ["ntfy", "telegram", "discord", "webhooks"] {
            let refused = may_follow(plugin, &topics).unwrap_err().to_string();
            assert!(refused.starts_with("owner_only: "), "{plugin}: {refused}");
            assert!(may_follow(plugin, &[Topic::Agents]).is_ok());
        }
    }
}
