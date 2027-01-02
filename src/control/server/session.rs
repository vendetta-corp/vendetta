//! Per-connection session state, startup, cleanup (`finish`), core
//! dispatch, and shared RPC serialization helpers.

use super::auth::{Peer, hears_groups};
use super::connection::{Shared, Writer};
use super::dispatch;
use super::hub::{
    EVENTS_BEFORE_ANSWER, Hub, agent_key, alert, cancel_alert, dictation_state, hold_alerts,
    live_end, live_set, prompts, report_dictation, report_health, report_shown, set_actions,
    subscribe_events,
};
use super::{CONNECTIONS, GROUP, UnderWay};
use crate::control::methods::Control;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    ops::ControlFlow,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use vendetta_agents::agents::owner::Refusal;
use vendetta_base::conduit::{Reply, respond, respond_raw};
use vendetta_base::peer::while_connected;
use vendetta_protocol::{
    Event, Frame, Subscribe, Topic, WORKER_STARTING, rpc::plugins as rpc_plugins,
};

/// How long a connection waits with no request before it lets go of its
/// last scan ([`Control::release_idle`]): past the longest window a read
/// reuses one in, a terminal's kept panes' 30 s.
pub(super) const IDLE_RELEASE: Duration = Duration::from_secs(60);

/// Per-connection plugin and capability registration flags.
#[derive(Default)]
pub(super) struct Registrations {
    pub(super) proxy_reported: bool,
    pub(super) git_reported: bool,
    pub(super) shares_reported: bool,
    pub(super) tools_reported: bool,
    pub(super) declared_providers: bool,
    pub(super) published_ui: bool,
    pub(super) declared_services: bool,
    pub(super) declared_harness: bool,
    pub(super) tailnet_reported: bool,
    pub(super) exposed_public: bool,
    pub(super) annotated: bool,
}

/// One connection's state between its requests, once it said hello.
pub(super) struct Session {
    pub(super) control: Control,
    pub(super) peer: Peer,
    pub(super) coordinator: bool,
    /// The coordinator's own plugin, whose every call is one this worker runs.
    pub(super) whole: bool,
    /// Numbers the connection, so what it reported goes with it.
    pub(super) connection: u64,
    /// Who asks, for the load log: its plugin's name, else its program's.
    pub(super) caller: &'static str,
    pub(super) reply_buf: Reply,
    /// Its key among the hub's subscribers, once it subscribed.
    pub(super) subscription: Option<u64>,
    /// A relayed plugin's name, whose health goes with the connection.
    pub(super) forget: Option<String>,
    /// The sandbox's reporter: the host's link, acting for the owner.
    pub(super) reporter: bool,
    pub(super) registrations: Registrations,
}

impl Session {
    pub(super) fn new(
        peer: Peer,
        coordinator: bool,
        linked_owner: bool,
        people: bool,
        whole: bool,
        forget: Option<String>,
        context: &Shared,
    ) -> Result<Self> {
        // The kernel-recorded peer is checked on every privileged call, against the
        // worker's own registrations.
        // Inside a sandbox, the host's link acts for the owner, whose own rights
        // the host checked before forwarding.
        #[cfg(test)]
        let in_process = peer.reporter;
        #[cfg(not(test))]
        let in_process = false;
        let reporter = in_process
            || (peer.relayed.is_none()
                && vendetta_people::people::sandboxes::report::is_reporter(peer.pid));
        let (prompts, scans) = {
            let hub = context.hub.lock().unwrap();
            (hub.prompts.clone(), hub.scans.clone())
        };
        let control = Control::new(vendetta_agents::terminals::terminal::open(Some(
            context.tmux_socket.clone(),
        ))?)
        .supervised({
            let peer = peer.clone();
            move || reporter || peer.plugin().is_some()
        })
        .relays_owner({
            let peer = peer.clone();
            move || {
                reporter
                    || peer
                        .supervised()
                        .is_some_and(|(_, manifest)| manifest.approves_secrets)
            }
        })
        .owner(if reporter || coordinator {
            vendetta_agents::agents::owner::Owner::Always
        } else {
            vendetta_agents::agents::owner::Owner::Gate(Arc::new(
                vendetta_agents::agents::owner::Gate::new(peer.pid),
            ))
        })
        .peer(peer.pid)
        .sandbox_link(reporter)
        .coordinator_link(coordinator)
        .whole_calls(whole)
        .with_people(people)
        .linked_owner(linked_owner)
        .prompts(prompts)
        .sharing_scans(scans);
        let caller = crate::control::load::name(&peer.plugin().unwrap_or_else(|| {
            vendetta_protocol_rt::process::info(peer.pid)
                .map(|(_, name)| name)
                .unwrap_or_default()
        }));
        Ok(Self {
            control,
            peer,
            coordinator,
            whole,
            connection: CONNECTIONS.fetch_add(1, Ordering::Relaxed),
            caller,
            reply_buf: Reply::default(),
            subscription: None,
            forget,
            reporter,
            registrations: Registrations::default(),
        })
    }

    /// Answers one frame.
    pub(super) fn handle(&mut self, frame: Frame, writer: &Writer, context: &Shared) -> Result<()> {
        let Self {
            control,
            peer,
            coordinator,
            whole: plugins,
            connection,
            caller,
            reply_buf,
            subscription,
            forget: _,
            reporter,
            registrations,
        } = self;
        let (coordinator, connection, reporter) = (*coordinator, *connection, *reporter);
        // The coordinator asks for this worker's own alone, and the others itself.
        let (plugins, own) = (*plugins, coordinator || *plugins);
        let (tmux_socket, hub, supervision, stop) = (
            context.tmux_socket.as_path(),
            &context.hub,
            &context.supervision,
            &*context.stop,
        );
        let _ = tmux_socket;
        // The supervised plugin calling `method`, refused to any other caller.
        let supervised = |method: &str| {
            peer.plugin()
                .with_context(|| format!("{method} is only available to supervised plugins"))
        };
        let Frame::Request { id, method, params } = frame else {
            bail!("Control clients may only send requests");
        };
        control.set_own_alone(peer.plugin().as_deref() == Some("app"));
        // What is listed of this worker's own alone, for the coordinator or its own app.
        let listed_own = own || control.own_alone();
        let _under_way = UnderWay::begin(connection, &method, peer.pid);
        // The coordinator's proxies ask what this worker's own would,
        // answered as theirs (docs/dev/coordinator-proxies.md).
        let (method, params, as_proxy) = if method == "proxy_call" {
            match crate::worker::proxies::proxy_call(coordinator, params) {
                Ok((method, params, plugin)) => (method, params, Some(plugin)),
                Err(error) => {
                    respond(writer, &mut *reply_buf, id, Err(error))?;
                    return Ok(());
                }
            }
        } else {
            (method, params, None)
        };
        // Another worker's whole call is taken as the call it holds.
        control.set_for_agent(false);
        let (method, mut params, whole, fleet_caller) = if method == "fleet_call" {
            match crate::worker::one_call::arrived(own, params) {
                Ok(mut call) => {
                    let mut params = call.params.take();
                    let for_agent = crate::worker::one_call::for_agent(&mut params);
                    control.set_for_agent(for_agent && coordinator);
                    let fleet_caller = (coordinator && control.is_linked_owner())
                        .then(|| call.caller.take())
                        .flatten();
                    (call.method.clone(), params, Some(call), fleet_caller)
                }
                Err(error) => {
                    respond(writer, &mut *reply_buf, id, Err(error))?;
                    return Ok(());
                }
            }
        } else {
            (method, params, None, None)
        };
        let allowed = super::auth::refuse_linked(control, &method)
            .and_then(|()| super::auth::refuse_log(peer, &method, &params));
        if let Err(error) = allowed {
            respond(writer, &mut *reply_buf, id, Err(error))?;
            return Ok(());
        }
        crate::control::load::count(crate::control::load::Count::Served(
            crate::control::load::served(&method),
            caller,
        ));
        // A state-changing command under a request ID asked before is
        // answered with its first result, and runs nothing.
        let under = whole.as_ref().and_then(|call| call.request_id.clone());
        let ticket = match crate::control::requests::begin(&method, &mut params, under) {
            Ok(None) => None,
            Ok(Some(crate::control::requests::Begin::Run(ticket))) => Some(ticket),
            Ok(Some(crate::control::requests::Begin::Answer(answer))) => {
                respond(writer, &mut *reply_buf, id, answer)?;
                return Ok(());
            }
            Err(error) => {
                respond(writer, &mut *reply_buf, id, Err(error))?;
                return Ok(());
            }
        };
        // Found only now: a call asked before may have ended the agent it names.
        let mut found = Ok(());
        if let Some(mut call) = whole {
            call.params = params.take();
            let listed = |method: &str, args| control.read(|control| control.call(method, args));
            match crate::worker::one_call::taken(call, plugins, listed) {
                Ok(taken) => params = taken,
                Err(error) => found = Err(error),
            }
        }
        let result = match method.as_str() {
            _ if found.is_err() => found.map(|()| Value::Null),
            "hello" => Err(anyhow::anyhow!("hello was already sent")),
            "subscribe" if subscription.is_none() => {
                let subscribe: Subscribe = serde_json::from_value(params)?;
                if subscribe.topics.contains(&Topic::AgentLifecycle) && peer.plugin().is_none() {
                    Err(anyhow::anyhow!(
                        "agent_lifecycle is only for supervised plugins"
                    ))
                } else {
                    *subscription = Some(subscribe_events(hub, writer, peer.pid, subscribe));
                    done()
                }
            }
            "subscribe" => Err(anyhow::anyhow!("Already subscribed")),
            // Inside a sandbox, an agent's secret call: its host decides.
            method if vendetta_people::people::sandboxes::secrets::forwards(method) => {
                (|| -> Result<Value> {
                    let caller = control.call("caller_identity", json!({}))?;
                    let peer = writer.peer()?;
                    // The caller's end alone: a stop ends it by `host_calls::close`.
                    let never = AtomicBool::new(false);
                    while_connected(&peer, &never, |gone| {
                        vendetta_people::people::sandboxes::secrets::forward(
                            method,
                            params,
                            &caller,
                            gone,
                            |event| hub.lock().unwrap().publish(event),
                        )
                    })
                })()
            }
            // A subscriber (or a supervised plugin / process holding an
            // `agents` subscription) reads the worker's newest scan while it
            // is current: a listing right after an `agents` event is of the
            // scan that published it, and a launch or stop through the
            // worker, or a changed status record as the watcher publishes
            // its event, makes it stale. A connection that hears no events,
            // such as a CLI command right after an agent reported, reads
            // afresh. The coordinator's link relays other workers' owner
            // reads on a scan up to `RELAYED_READ` old unless a launch came.
            method
                if crate::control::methods::reads_recent_scan(method)
                    && (subscription.is_some()
                        || coordinator
                        || peer.plugin().is_some()
                        || hub.lock().unwrap().subscribed_agents(peer.pid)) =>
            {
                control.read_wire(method, params)
            }
            "send_image" => send_image(&mut *control, params),
            "report_health" => report_health(peer.plugin(), supervision, params),
            "report_dictation" => report_dictation(hub, peer.plugin(), connection, params),
            "dictation_state" => dictation_state(hub, params),
            "set_actions" => set_actions(hub, peer.plugin(), connection, params),
            "hold_alerts" => hold_alerts(hub, peer.plugin(), connection, params),
            "report_shown" => report_shown(hub, peer.plugin(), params),
            method => match dispatch::try_handle(
                method,
                params,
                dispatch::DispatchContext {
                    control,
                    peer,
                    connection,
                    reporter,
                    as_proxy,
                    fleet_caller,
                    hub,
                    supervision,
                    stop,
                    writer,
                },
                registrations,
            ) {
                ControlFlow::Break(handled) => handled,
                ControlFlow::Continue(params) => match method {
                    "notifications" => (|| -> Result<Value> {
                        let _: rpc_plugins::ListNotifications = arguments(params)?;
                        let hub = hub.lock().unwrap();
                        let mut notifications: Vec<_> = hub.notifications.iter().cloned().collect();
                        // The coordinator's ntfy sends none that was.
                        for notice in &mut notifications {
                            if coordinator && hub.sent.contains(&notice.id) {
                                notice.push = None;
                            }
                        }
                        let of_groups = hub.of_groups.clone();
                        drop(hub);
                        if !of_groups.is_empty() && !hears_groups(peer, control) {
                            notifications.retain(|notice| !of_groups.contains(&notice.id));
                        }
                        Ok(serde_json::to_value(rpc_plugins::Notifications {
                            notifications,
                        })?)
                    })(),
                    "alert" => alert(hub, &mut *control, peer, params),
                    "agent_key" => agent_key(&mut *control, params),
                    "cancel_alert" => (|| {
                        let elsewhere = match listed_own {
                            true => None,
                            false => crate::worker::fleet::cancel_alert(control, &params)?,
                        };
                        elsewhere.map_or_else(|| cancel_alert(hub, params), Ok)
                    })(),
                    "alerts" => (|| -> Result<Value> {
                        let _: vendetta_protocol::rpc::alerts::ListAlerts = arguments(params)?;
                        let alerts: Vec<_> = {
                            let hub = hub.lock().unwrap();
                            hub.alerts.list().into_iter().cloned().collect()
                        };
                        let mut listed =
                            serde_json::to_value(vendetta_protocol::rpc::alerts::Alerts {
                                alerts,
                            })?;
                        if !listed_own {
                            listed = crate::worker::fleet::alerts(listed);
                        }
                        let of_group = |alert: &Value| alert["origin"]["target"]["kind"] == GROUP;
                        // Other computers' are among them.
                        if let Some(alerts) = listed["alerts"].as_array_mut()
                            && alerts.iter().any(of_group)
                            && !hears_groups(peer, control)
                        {
                            alerts.retain(|alert| !of_group(alert));
                        }
                        Ok(listed)
                    })(),
                    "activity" => (|| -> Result<Value> {
                        // Inside a sandbox, its host's link reads it too, to route
                        // its agents' turns, questions, and exits there.
                        if !reporter {
                            supervised("activity")?;
                        }
                        let read: vendetta_protocol::rpc::activity::ActivityRead =
                            serde_json::from_value(params)?;
                        Ok(serde_json::to_value(
                            hub.lock().unwrap().activity.after(read.after),
                        )?)
                    })(),
                    "live_set" => live_set(hub, &mut *control, peer, params),
                    "live_end" => live_end(hub, &mut *control, peer, params),
                    "live" => (|| -> Result<Value> {
                        let _: vendetta_protocol::rpc::alerts::ListLive = arguments(params)?;
                        let local =
                            serde_json::to_value(vendetta_protocol::rpc::alerts::LiveActivities {
                                activities: hub
                                    .lock()
                                    .unwrap()
                                    .live
                                    .list()
                                    .into_iter()
                                    .cloned()
                                    .collect(),
                            })?;
                        Ok(if listed_own {
                            local
                        } else {
                            crate::worker::fleet::live(local)
                        })
                    })(),
                    "prompts" => (|| -> Result<Value> {
                        let args: rpc_plugins::ListPrompts = arguments(params)?;
                        answer(if listed_own {
                            prompts(hub, &args)
                        } else {
                            crate::worker::fleet::prompts(args, |args| prompts(hub, args))?
                        })
                    })(),
                    // Any caller: it says only where the caller itself shows.
                    "chooser_shown" => (|| {
                        let args: vendetta_protocol::rpc::desktop::ChooserShown =
                            serde_json::from_value(params)?;
                        crate::chooser::choosers::show(connection, peer.pid, args.client)?;
                        hub.lock().unwrap().publish(&Event::Choosers);
                        done()
                    })(),
                    // Any caller, as anyone may press the Master key: a chooser
                    // only selects its Master.
                    "chooser_focus_master" => (|| {
                        let args: vendetta_protocol::rpc::desktop::ChooserFocusMaster =
                            serde_json::from_value(params)?;
                        let chooser = crate::chooser::choosers::in_viewport(
                            control.terminals(),
                            &args.viewport,
                        )?;
                        if let Some(pid) = chooser {
                            hub.lock().unwrap().publish(&Event::FocusMaster { pid });
                        }
                        Ok(json!({"forwarded": chooser.is_some()}))
                    })(),
                    // The list order event it caused goes before the answer.
                    "set_pin" | "set_agent_order" => {
                        let result = control.call(method, params);
                        if result.is_ok() {
                            match control
                                .call("list_order", json!({}))
                                .and_then(|list| Ok(serde_json::from_value(list)?))
                            {
                                Ok(list) => hub.lock().unwrap().list_order(list),
                                Err(error) => eprintln!("List order after {method}: {error:#}"),
                            }
                            if subscription.is_some() {
                                writer.written.wait(EVENTS_BEFORE_ANSWER);
                            }
                        }
                        result
                    }
                    "canvas_color" => {
                        let result = control.call(method, params);
                        if result.is_ok() {
                            hub.lock().unwrap().publish(&Event::Canvas);
                        }
                        result
                    }
                    _ => control.call_wire(method, params),
                },
            },
        };
        let raw_reply = control.take_raw_reply();
        // Whatever words a method refuses in: it asked who calls, and did nothing.
        let starting = control.take_starting();
        let result = result.map_err(|error| {
            if starting && !vendetta_protocol_rt::uncertain(&error) {
                anyhow::anyhow!("{WORKER_STARTING}: {}", Refusal::Starting)
            } else {
                error
            }
        });
        if let Some(ticket) = ticket {
            ticket.finish(&result);
        }
        // An outcome the worker cannot know, such as a sandbox's link
        // ending after the call was written, is not answered: the client
        // sees the connection end, which it treats as uncertain.
        if let Err(error) = &result
            && vendetta_protocol_rt::uncertain(error)
        {
            bail!("{method} is uncertain: {error:#}");
        }
        if let Some(raw) = raw_reply
            && result.is_ok()
        {
            respond_raw(writer, &mut *reply_buf, id, &raw)?;
        } else {
            respond(writer, &mut *reply_buf, id, result)?;
        }
        Ok(())
    }

    /// The connection ended: what it reported goes with it.
    pub(super) fn finish(self, hub: &Mutex<Hub>) {
        if let Some(key) = self.subscription {
            hub.lock().unwrap().subscribers.remove(&key);
        }
        // A dictation outlives no plugin that reported it, nor do its keys, nor
        // does its hold on alerts, nor the proxy's status.
        let mut hub = hub.lock().unwrap();
        let connection = self.connection;
        // This worker's own Claude proxy ended: its report goes; the coordinator's stays.
        if self.registrations.proxy_reported {
            vendetta_people::claude_proxy::forget(connection);
        }
        // A plugin serving the fleet took its sockets with it.
        if let Some(plugin) = self.peer.plugin() {
            crate::worker::proxies::holder::ended(&plugin);
        }
        if self.registrations.git_reported {
            if !vendetta_base::proxies::joined() {
                vendetta_people::git_proxy::forget();
            }
        }
        if self.registrations.shares_reported
            && vendetta_people::people::sharing::reported::forget()
        {
            hub.publish(&Event::People);
        }
        if self.registrations.tools_reported {
            crate::tools::forget();
        }
        if self.registrations.tailnet_reported {
            vendetta_people::people::tailnet::forget();
        }
        if self.registrations.exposed_public
            && vendetta_people::people::tailnet::forget_public(connection)
        {
            hub.publish(&Event::ExposeTargets);
        }
        if self.registrations.annotated && vendetta_agents::agents::annotations::forget(connection)
        {
            hub.publish(&Event::Agents);
            hub.publish(&Event::History);
        }
        hub.shown.holders.remove(&connection);
        vendetta_agents::agents::command_feed::forget(connection);
        if crate::chooser::choosers::hide(connection) {
            hub.publish(&Event::Choosers);
        }
        if self.registrations.published_ui
            && let Some(plugin) = vendetta_plugins::ui::forget(connection)
        {
            hub.publish(&Event::Ui { plugin });
        }
        if self.registrations.declared_services && vendetta_plugins::services::forget(connection) {
            hub.publish(&Event::Services);
        }
        if self.registrations.declared_harness
            && vendetta_agents::agents::harness_plugins::disconnected(connection)
        {
            hub.publish(&Event::Harnesses);
        }
        hub.deliverers.remove(&connection);
        if self.registrations.declared_providers
            && vendetta_people::people::connections::forget(connection)
        {
            vendetta_people::people::connections::plumb(
                &vendetta_protocol_rt::state_directory(),
                &vendetta_people::people::connections::sandboxes(),
            );
        }
        if hub.actions.remove(&connection).is_some() {
            hub.publish(&Event::Actions);
        }
        if hub
            .dictation
            .as_ref()
            .is_some_and(|(owner, _, _)| *owner == connection)
        {
            hub.dictation = None;
            hub.publish(&Event::Dictation);
        }
    }
}

/// A method's arguments as its wire type; none given reads as `{}`.
pub(super) fn arguments<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
    let params = if params.is_null() { json!({}) } else { params };
    Ok(serde_json::from_value(params)?)
}

/// A method's answer as the control socket carries it.
pub(super) fn answer(answer: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(answer)?)
}

/// The answer of a method that only says it was done.
pub(super) fn done() -> Result<Value> {
    answer(rpc_plugins::Done {})
}

fn send_image(control: &mut Control, params: Value) -> Result<Value> {
    let request: rpc_plugins::SendImage = arguments(params)?;
    ensure!(
        (1..=10).contains(&request.images.len()),
        "Image batches hold one to ten images"
    );
    let images = request
        .images
        .iter()
        .map(|image| crate::control::methods::decode_image(&image.mime_type, &image.data))
        .collect::<Result<Vec<_>>>()?;
    // A sandbox's or another worker's agent takes the same validated batch
    // through its sandbox or the coordinator.
    if control.sandbox_handles().get(&request.id).is_some()
        || control.peer_handles().get(&request.id).is_some()
        || control.fleet_target(&request.id).is_some()
    {
        return control.call("send_image", serde_json::to_value(&request)?);
    }
    control.send_image(
        &request.id,
        &images,
        &request.text,
        request.request.as_deref(),
    )
}
