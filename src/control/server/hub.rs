//! Event hub, subscriber delivery, notifications, alerts, Live
//! Activities, dictation, and desktop actions.

use super::GROUP;
use super::auth::Peer;
use super::connection::Writer;
use super::list_order;
use super::scan::agent_lifecycle;
use super::session::{answer, arguments, done};
use crate::control::methods::Control;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Sender, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::handle::Listing;
use vendetta_base::conduit::Conduit;
use vendetta_plugins::Supervision;
use vendetta_protocol::{Dictation, Event, Subscribe, Topic, rpc::plugins as rpc_plugins};
/// How many notifications the HUD can show.
pub(super) const NOTIFICATIONS: usize = 100;
/// The longest an answer waits for the events its call caused to be written first.
pub(super) const EVENTS_BEFORE_ANSWER: Duration = Duration::from_secs(2);
pub(super) struct Subscriber {
    pub(super) pid: Option<u32>,
    pub(super) topics: HashSet<Topic>,
    pub(super) sink: Sink,
}

/// Where a subscriber's events go.
pub(super) enum Sink {
    /// A connection's, written by the events writer; it counts what is
    /// written, for an answer that must follow the events its call caused.
    Conduit(Arc<Conduit>),
    /// Read in this process, as a person's link does.
    Channel {
        queue: SyncSender<Event>,
        overflowed: Arc<AtomicBool>,
    },
}

#[derive(Default)]
pub(super) struct Hub {
    pub(super) next: u64,
    pub(super) subscribers: HashMap<u64, Subscriber>,
    pub(super) watchers: Vec<Sender<Listing>>,
    /// The latest dictation, the connection that reported it, and when.
    pub(super) dictation: Option<(u64, Dictation, Instant)>,
    /// The newest notifications, newest first, kept in memory only while they
    /// are wanted.
    pub(super) notifications: std::collections::VecDeque<rpc_plugins::Notification>,
    pub(super) notified: u64,
    /// The connections of plugins that deliver alerts, such as ntfy, by plugin name.
    pub(super) deliverers: HashMap<u64, String>,
    /// The coordinator's ntfy delivers for this worker: notifications are kept
    /// for it while the coordinator is away too.
    pub(super) fleet_delivers: bool,
    /// The notifications ntfy sent, this worker's or the coordinator's: the
    /// coordinator's, started anew, sends none of them again.
    pub(super) sent: HashSet<u64>,
    /// The notifications that tell of a group chat.
    pub(super) of_groups: HashSet<u64>,
    /// Each test notification's deliveries: by plugin, whether it reported delivery.
    pub(super) tests: HashMap<u64, std::collections::BTreeMap<String, Option<bool>>>,
    /// Agents' alerts, pending and recently fired, kept in memory only.
    pub(super) alerts: crate::worker::alerts::Alerts,
    /// Agents' and plugins' Live Activities, kept in memory only.
    pub(super) live: crate::worker::live::Live,
    /// The actions for desktop-wide keys each plugin's connection offers, with
    /// its name; the worker's own under [`OWN_ACTIONS`].
    pub(super) actions: std::collections::BTreeMap<u64, (String, Vec<vendetta_protocol::Action>)>,
    /// What plugins that show agents' replies have shown, so alerts follow it.
    pub(super) shown: Shown,
    /// What became of the prompts each connection's `send_message` accepted.
    pub(super) prompts: Arc<Mutex<vendetta_agents::agents::prompts::Prompts>>,
    /// The newest scan of any connection, which other connections' reads reuse.
    pub(super) scans: vendetta_agents::agents::handle::SharedScan,
    /// What agents did, kept in memory only while a connection subscribes to it.
    pub(super) activity: crate::worker::activity::Ring,
    /// This worker's own listing events, for its coordinator's link to pass on.
    pub(super) fleet_tap: Option<SyncSender<Event>>,
    /// The agent processes running here as the last listing found them, by
    /// process key: what `agent_started` and `agent_exited` tell of.
    pub(super) running: std::collections::BTreeMap<String, vendetta_protocol::AgentLifecycle>,
    /// The list order last published, and what changed since.
    pub(super) list: list_order::ListState,
    /// Another worker's agents changed since the scan last read them.
    pub(super) fleet_agents: bool,
}

/// The connections of plugins that show agents' replies, holding alerts until
/// they report each chat shown, and the newest listing they showed by
/// conversation key.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) holders: HashSet<u64>,
    pub(super) listings: HashMap<String, i64>,
}

/// How many conversations' shown listings are remembered.
pub(super) const MAX_SHOWN: usize = 1024;

vendetta_instance::instance_local! {
    /// How many events the worker has published, of any topic: what a reader
    /// remembers a result by, to tell whether anything changed since.
    static PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

/// The events published so far: unchanged, nothing the worker reports
/// changed.
pub(crate) fn published() -> u64 {
    PUBLISHED.load(Ordering::Acquire)
}

vendetta_instance::instance_local! {
    /// How many `tasks` events the worker has published.
    static TASKS_PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    /// How many listing-relevant events the worker has published.
    static LISTING_PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    /// How many overview-relevant events the worker has published.
    static OVERVIEW_PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

/// The `tasks` events published so far: unchanged, the tasks plugin has
/// announced no change.
pub(crate) fn tasks_published() -> u64 {
    TASKS_PUBLISHED.load(Ordering::Acquire)
}

/// Events published so far that can change `list_agents`, `list_history`, or `list_projects`.
pub(crate) fn listing_published() -> u64 {
    LISTING_PUBLISHED.load(Ordering::Acquire)
}

/// Events published so far that can change `overview`.
pub(crate) fn overview_published() -> u64 {
    OVERVIEW_PUBLISHED.load(Ordering::Acquire)
}

impl Hub {
    /// An event of this worker's own: its subscribers hear it, and so does
    /// its coordinator's link.
    pub(super) fn publish(&mut self, event: &Event) {
        if let Some(tap) = &self.fleet_tap
            && (vendetta_base::link::wire::passed_on(event)
                || vendetta_base::link::lists::changes(event))
            && matches!(
                tap.try_send(event.clone()),
                Err(TrySendError::Disconnected(_))
            )
        {
            self.fleet_tap = None;
        }
        self.deliver_to(event, false);
    }

    /// Delivers an event to this worker's subscribers only: another
    /// worker's, from the coordinator, which never goes back up.
    pub(super) fn deliver_event(&mut self, event: &Event) {
        self.deliver_to(event, true);
    }

    /// Delivers an event to this worker's subscribers: of another worker's
    /// with `fleet`.
    pub(super) fn deliver_to(&mut self, event: &Event, fleet: bool) {
        PUBLISHED.fetch_add(1, Ordering::AcqRel);
        if matches!(event, Event::Tasks) {
            TASKS_PUBLISHED.fetch_add(1, Ordering::AcqRel);
        }
        let listing_event = matches!(
            event,
            Event::Agents
                | Event::History
                | Event::Projects
                | Event::Teams
                | Event::Order
                | Event::Pins
                | Event::Sandboxes
                | Event::Shares
                | Event::People
                | Event::Sharing
                | Event::Canvas
                | Event::Notes
                | Event::PersonNotes { .. }
                | Event::ProjectFiles
        );
        if listing_event {
            LISTING_PUBLISHED.fetch_add(1, Ordering::AcqRel);
        }
        if listing_event || matches!(event, Event::Schedules | Event::Tasks) {
            OVERVIEW_PUBLISHED.fetch_add(1, Ordering::AcqRel);
        }
        self.list.heard(event, fleet);
        if fleet && matches!(event, Event::Agents) {
            self.fleet_agents = true;
        }
        let topic = event.topic();
        self.subscribers.retain(|_, subscriber| {
            if !subscriber.topics.contains(&topic) {
                return true;
            }
            match &subscriber.sink {
                Sink::Conduit(conduit) => conduit.queue(event),
                Sink::Channel { queue, overflowed } => match queue.try_send(event.clone()) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_)) => {
                        overflowed.store(true, Ordering::Release);
                        true
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                },
            }
        });
    }

    /// Whether any connection subscribes to `notifications`.
    pub(super) fn notifications_wanted(&self) -> bool {
        self.fleet_delivers
            || (self.subscribers.values())
                .any(|subscriber| subscriber.topics.contains(&Topic::Notifications))
    }

    /// Keep `notice`, numbered and timed: the newest of the last
    /// [`NOTIFICATIONS`]. Kept only while a connection subscribes to them, or
    /// for the coordinator's ntfy.
    pub(super) fn notify(&mut self, mut notice: rpc_plugins::Notification) -> Option<u64> {
        if !self.notifications_wanted() {
            return None;
        }
        self.notified += 1;
        notice.id = self.notified;
        notice.at_ms = chrono::Utc::now().timestamp_millis();
        self.notifications.push_front(notice);
        self.notifications.truncate(NOTIFICATIONS);
        self.publish(&Event::Notifications);
        Some(self.notified)
    }

    /// [`Self::notify`], of something that is told of a group chat: `text`, after the group's `title`.
    pub(super) fn notify_of_group(&mut self, title: &str, text: &str) {
        let notice = self.notify(rpc_plugins::Notification {
            agent: title.to_owned(),
            event: "error".into(),
            text: text.to_owned(),
            ..rpc_plugins::Notification::default()
        });
        if let Some(id) = notice {
            self.of_groups.insert(id);
            let kept = &self.notifications;
            (self.of_groups).retain(|id| kept.iter().any(|notice| notice.id == *id));
        }
    }

    /// Whether any connection subscribes to `activity`.
    pub(super) fn activity_wanted(&self) -> bool {
        self.subscribers
            .values()
            .any(|subscriber| subscriber.topics.contains(&Topic::Activity))
    }

    /// Tells plugins of the agent processes that started and exited since
    /// the last listing. Only this host's processes, proven by pid and
    /// start time; one missing from a listing while it still runs stays.
    pub(super) fn lifecycle(&mut self, listing: &Listing) {
        let listed: std::collections::BTreeMap<_, _> = listing
            .iter()
            .filter_map(agent_lifecycle)
            .map(|agent| (agent.process_key.clone(), agent))
            .collect();
        let exited: Vec<_> = self
            .running
            .iter()
            .filter(|(key, agent)| {
                !listed.contains_key(*key)
                    && vendetta_protocol_rt::process::process_start(agent.pid) != agent.start_time
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in exited {
            if let Some(agent) = self.running.remove(&key) {
                self.publish(&Event::AgentExited(agent));
            }
        }
        for (key, agent) in listed {
            if let std::collections::btree_map::Entry::Vacant(slot) = self.running.entry(key) {
                slot.insert(agent.clone());
                self.publish(&Event::AgentStarted(agent));
            }
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.subscribers.is_empty() || !self.watchers.is_empty()
    }

    /// Whether a peer process has an active subscription to agent changes
    /// on another connection, so its read-only requests reuse recent scans.
    pub(super) fn subscribed_agents(&self, pid: u32) -> bool {
        self.subscribers.values().any(|subscriber| {
            subscriber.pid == Some(pid) && subscriber.topics.contains(&Topic::Agents)
        })
    }

    /// A watcher gets every listing, however far behind it is: a turn that began and ended
    /// in ones it missed would never be told.
    pub(super) fn deliver(&mut self, listing: &Listing) {
        self.lifecycle(listing);
        if self
            .live
            .sweep(chrono::Utc::now().timestamp_millis(), Some(listing))
        {
            self.publish(&Event::Live);
        }
        self.watchers
            .retain(|watcher| watcher.send(listing.clone()).is_ok());
    }
}

/// Only the supervised process itself can describe its health; the name comes
/// from the worker's own registration, never from the request.
pub(super) fn report_health(
    plugin: Option<String>,
    supervision: &Supervision,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("report_health is only available to supervised plugins")?;
    let health: rpc_plugins::ReportHealth = arguments(params)?;
    supervision.report(&plugin, &health.state)?;
    done()
}

/// Only a supervised plugin reports a dictation, which its connection owns
/// until it reports another or ends. An ending stays until then, so a display
/// that reads late still sees it; `null` says there is none.
pub(super) fn report_dictation(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    plugin.context("report_dictation is only available to supervised plugins")?;
    let report: rpc_plugins::ReportDictation = arguments(params)?;
    ensure!(
        report.state.as_ref().is_none_or(Dictation::valid),
        "The dictation report is out of bounds"
    );
    let mut hub = hub.lock().unwrap();
    hub.dictation = report
        .state
        .map(|state| (connection, state, Instant::now()));
    hub.publish(&Event::Dictation);
    done()
}

/// Where the worker's own actions live among the connections'.
pub(super) const OWN_ACTIONS: u64 = u64::MAX;

/// A supervised plugin's actions for desktop-wide keys, replacing those it
/// offered before; its connection owns them until it ends.
pub(super) fn set_actions(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("set_actions is only available to supervised plugins")?;
    let request: rpc_plugins::SetActions = arguments(params)?;
    ensure!(
        request.actions.len() <= vendetta_protocol::MAX_ACTIONS
            && request.actions.iter().all(vendetta_protocol::Action::valid),
        "Name each action as namespace:action, with a command to run"
    );
    let mut hub = hub.lock().unwrap();
    if request.actions.is_empty() {
        hub.actions.remove(&connection);
    } else {
        hub.actions.insert(connection, (plugin, request.actions));
    }
    hub.publish(&Event::Actions);
    done()
}

/// A supervised plugin that shows agents' replies, such as the app, holds
/// their alerts while its connection lasts, so a push never arrives before
/// what it announces.
pub(super) fn hold_alerts(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    plugin.context("hold_alerts is only available to supervised plugins")?;
    let _: rpc_plugins::HoldAlerts = arguments(params)?;
    hub.lock().unwrap().shown.holders.insert(connection);
    done()
}

/// A supervised plugin showed this conversation as listed at `updated_ms`:
/// its replies, question, or approval as of that listing.
pub(super) fn report_shown(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    params: Value,
) -> Result<Value> {
    plugin.context("report_shown is only available to supervised plugins")?;
    let report: rpc_plugins::ReportShown = arguments(params)?;
    ensure!(
        !report.conversation_key.is_empty() && report.conversation_key.len() <= 1024,
        "Name the conversation by its key"
    );
    let mut hub = hub.lock().unwrap();
    let listings = &mut hub.shown.listings;
    if listings.len() >= MAX_SHOWN && !listings.contains_key(&report.conversation_key) {
        // The oldest listings belong to turns whose alerts have long gone out.
        let mut ages: Vec<i64> = listings.values().copied().collect();
        ages.sort_unstable();
        let cutoff = ages[ages.len() / 2];
        listings.retain(|_, shown| *shown > cutoff);
    }
    let shown = listings.entry(report.conversation_key).or_insert(i64::MIN);
    *shown = (*shown).max(report.updated_ms);
    done()
}

/// Every action offered, the worker's first, for the plugin that binds keys
/// to them.
pub(super) fn actions(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let _: rpc_plugins::ListActions = arguments(params)?;
    let hub = hub.lock().unwrap();
    let own = hub.actions.get(&OWN_ACTIONS).into_iter();
    let actions = own
        .chain(hub.actions.range(..OWN_ACTIONS).map(|(_, offered)| offered))
        .flat_map(|(plugin, actions)| {
            actions
                .iter()
                .map(move |action| rpc_plugins::OfferedAction {
                    plugin: plugin.clone(),
                    name: action.name.clone(),
                    run: action.run.clone(),
                    description: action.description.clone(),
                })
        })
        .collect();
    answer(rpc_plugins::Actions { actions })
}

/// A test alert, `vendetta notify test`'s: shown in the HUD, pushed by every
/// plugin that delivers alerts, waiting up to [`crate::worker::notifications::TEST_WAIT`]
/// for each to say whether it delivered it. One that never says failed.
pub(super) fn test_notification(hub: &Mutex<Hub>, stop: &AtomicBool) -> rpc_plugins::Deliveries {
    let wait = crate::worker::notifications::TEST_WAIT;
    let deadline = Instant::now() + wait;
    // Plugins give up first, so their answer arrives within the wait.
    let expires_ms = chrono::Utc::now().timestamp_millis()
        + i64::try_from(wait.saturating_sub(Duration::from_secs(5)).as_millis()).unwrap_or(0);
    let id = {
        let mut hub = hub.lock().unwrap();
        let deliverers: std::collections::BTreeMap<String, Option<bool>> = hub
            .deliverers
            .values()
            .map(|plugin| (plugin.clone(), None))
            .collect();
        let id = hub.notify(rpc_plugins::Notification {
            agent: "Vendetta".into(),
            event: "test".into(),
            text: "Notification delivery is working.".into(),
            push: Some(rpc_plugins::Push {
                title: "Vendetta · Test notification".into(),
                body: "Notification delivery is working.".into(),
                chat: None,
                expires_ms,
                test: true,
            }),
            ..rpc_plugins::Notification::default()
        });
        if let Some(id) = id {
            hub.tests.insert(id, deliverers);
        }
        id
    };
    let Some(id) = id else {
        return rpc_plugins::Deliveries::default();
    };
    loop {
        let mut locked = hub.lock().unwrap();
        let answered = locked
            .tests
            .get(&id)
            .is_none_or(|deliveries| deliveries.values().all(Option::is_some));
        if answered || Instant::now() >= deadline || stop.load(Ordering::Acquire) {
            let deliveries = locked.tests.remove(&id).unwrap_or_default();
            return rpc_plugins::Deliveries {
                deliveries: deliveries
                    .into_iter()
                    .map(|(plugin, delivered)| rpc_plugins::TestDelivery {
                        plugin,
                        delivered: delivered == Some(true),
                    })
                    .collect(),
            };
        }
        drop(locked);
        thread::sleep(Duration::from_millis(50));
    }
}

/// The coordinator's ntfy, as this worker names it.
const COORDINATORS: &str = "coordinator-ntfy";

/// A supervised plugin delivers alerts, such as ntfy: each test waits for
/// its answer while its connection lasts.
pub(super) fn deliver_notifications(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("deliver_notifications is only available to supervised plugins")?;
    let _: rpc_plugins::DeliverNotifications = arguments(params)?;
    let mut hub = hub.lock().unwrap();
    hub.fleet_delivers |= plugin == COORDINATORS;
    hub.deliverers.insert(connection, plugin);
    done()
}

/// A plugin that delivers alerts says whether notification `id` reached its
/// service; a waiting test reads it, and any other is only acknowledged.
pub(super) fn notification_delivered(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    params: Value,
) -> Result<Value> {
    let plugin =
        plugin.context("notification_delivered is only available to supervised plugins")?;
    let report: rpc_plugins::NotificationDelivered = arguments(params)?;
    let mut hub = hub.lock().unwrap();
    // The coordinator's tried all it does; this worker's own did while there was no link.
    let sent = plugin == COORDINATORS || (plugin == "ntfy" && report.delivered);
    if sent && (hub.notifications.iter()).any(|notice| notice.id == report.id) {
        let Hub {
            sent,
            notifications,
            ..
        } = &mut *hub;
        sent.retain(|id| notifications.iter().any(|notice| notice.id == *id));
        sent.insert(report.id);
        hub.publish(&Event::Notifications);
    }
    if let Some(delivered) = hub
        .tests
        .get_mut(&report.id)
        .and_then(|deliveries| deliveries.get_mut(&plugin))
    {
        *delivered = Some(report.delivered);
    }
    done()
}

/// Who an alert or a Live Activity belongs to (docs/protocol.md, "Alerts"):
/// the agent among the peer and its ancestors, matched to a listed agent by
/// pid and start time; else the agent `agent` names (a live one alone when
/// `live_only`); else the supervised plugin; else the peer's process.
pub(super) fn credit(
    control: &mut Control,
    peer: &Peer,
    agent: Option<&str>,
    live_only: bool,
) -> Result<vendetta_protocol::rpc::alerts::Origin> {
    let listing = control.call("list_agents", json!({}))?;
    let agents = listing["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(crate::worker::origin::credit(
        crate::worker::origin::Caller {
            peer: peer.pid,
            plugin: peer.plugin(),
            agent,
        },
        agents,
        &crate::control::methods::ancestors(peer.pid),
        vendetta_agents::agents::discovery::process_start,
        || {
            control
                .call("list_history", json!({"limit": 2000}))
                .ok()
                .and_then(|history| history["entries"].as_array().cloned())
                .unwrap_or_default()
        },
        live_only,
    ))
}

/// Sets an alert for whom [`credit`] finds: an agent's lands in its chat,
/// any other in the root chat. One due now fires at once. Subscribers hear
/// of it either way.
pub(super) fn alert(
    hub: &Mutex<Hub>,
    control: &mut Control,
    peer: &Peer,
    params: Value,
) -> Result<Value> {
    let request: vendetta_protocol::rpc::alerts::SetAlert = arguments(params)?;
    let text = crate::worker::alerts::text(&request.text)?;
    let now = chrono::Utc::now().timestamp_millis();
    let at_ms = crate::worker::alerts::time(request.at_ms, now)?;
    let mut origin = credit(control, peer, request.agent.as_deref(), false)?;
    if origin.kind != vendetta_protocol::rpc::alerts::OriginKind::Agent {
        let bounded = |text: &str, max: usize| {
            let clean: String = text
                .chars()
                .filter(|c| !vendetta_kit::secret_card::hidden(*c))
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
            let cut: String = line.chars().take(max).collect();
            (!cut.is_empty()).then_some(cut)
        };
        // Only the coordinator's link may name another computer (such as "Coordinator").
        let own = crate::worker::coordinator::own_name()
            .unwrap_or_else(vendetta_protocol_rt::programs::host_name);
        origin.computer = request
            .computer
            .filter(|_| control.is_coordinator_link())
            .and_then(|name| bounded(&name, 64))
            .or_else(|| bounded(&own, 64));
        origin.target = request.target.and_then(|target| {
            let kind = bounded(&target.kind, 32)?;
            Some(vendetta_protocol::rpc::alerts::Target {
                kind,
                name: target.name.and_then(|name| bounded(&name, 128)),
            })
        });
    }
    // The coordinator's, of a group it keeps: told as a worker tells of its own.
    let target = origin.target.as_ref();
    let of_group =
        target.is_some_and(|target| target.kind == GROUP) && control.is_coordinator_link();
    let mut hub = hub.lock().unwrap();
    if of_group {
        let title = text.split_once(": ").map_or("Vendetta", |(title, _)| title);
        hub.notify_of_group(title, &text);
    }
    let alert = hub.alerts.add(text, request.sound, at_ms, origin, now)?;
    hub.alerts.fire(now);
    hub.publish(&Event::Alerts);
    answer(vendetta_protocol::rpc::alerts::AlertSet {
        id: alert.id,
        at_ms: alert.at_ms,
        conversation_key: alert.conversation_key,
        origin: alert.origin,
    })
}

/// The conversation of the agent among the peer and its ancestors.
pub(crate) fn agent_key(control: &mut Control, params: Value) -> Result<Value> {
    let _: vendetta_protocol::rpc::alerts::AgentKey = serde_json::from_value(params)?;
    // A listing that fails is no sign that no agent calls.
    control.call("list_agents", json!({}))?;
    let conversation_key = control
        .calling_agent()
        .and_then(|agent| agent["conversation_key"].as_str().map(str::to_owned))
        .filter(|key| !key.is_empty())
        .context("No agent runs this command; `vendetta agent key` works only inside an agent")?;
    Ok(serde_json::to_value(
        vendetta_protocol::rpc::alerts::AgentKeyReply { conversation_key },
    )?)
}

/// Cancels a pending alert by its ID, so it never sounds.
pub(super) fn cancel_alert(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let request: vendetta_protocol::rpc::alerts::CancelAlert = arguments(params)?;
    let mut hub = hub.lock().unwrap();
    let alert = hub
        .alerts
        .cancel(request.id, chrono::Utc::now().timestamp_millis())?;
    hub.publish(&Event::Alerts);
    answer(vendetta_protocol::rpc::alerts::AlertCancelled { id: alert.id })
}

/// This worker's prompts and its sandboxes', as `args` ask.
pub(super) fn prompts(hub: &Mutex<Hub>, args: &rpc_plugins::ListPrompts) -> rpc_plugins::Prompts {
    use vendetta_agents::agents::message_log::inbox;
    use vendetta_people::people::sandboxes::route::{prompts_by_id, sandbox_prompts};
    let own = hub.lock().unwrap().prompts.clone();
    let conversation = args.conversation_key.as_deref();
    let mut prompts = match conversation.filter(|_| args.prompts.is_none()) {
        Some(key) => own.lock().unwrap().list_for(key),
        None => own.lock().unwrap().list(),
    };
    let mut unanswered = Vec::new();
    if let Some(ids) = &args.prompts {
        prompts.retain(|prompt| ids.contains(&prompt.prompt));
        let (theirs, silent) = prompts_by_id(ids);
        prompts.extend(theirs);
        unanswered = silent;
        // One forgotten here is as the log has it.
        for id in ids {
            if prompts.iter().any(|prompt| prompt.prompt == *id) || unanswered.contains(id) {
                continue;
            }
            match inbox::peek(id) {
                Ok(message) => {
                    prompts.extend(
                        message
                            .as_ref()
                            .and_then(vendetta_agents::agents::prompts::of_row),
                    );
                }
                // It may be there: said once the log opens.
                Err(inbox::Error::InUse | inbox::Error::DiskFull) if inbox::hidden() => {
                    unanswered.push(id.clone());
                }
                Err(_) => {}
            }
        }
    } else {
        prompts.extend(sandbox_prompts());
        // Those of its log are missing.
        unanswered.extend(args.conversation_key.clone().filter(|_| inbox::hidden()));
    }
    // Named by id, one is told of whatever became of its conversation.
    if args.prompts.is_none() {
        prompts.retain(|prompt| conversation.is_none_or(|key| prompt.conversation_key == key));
    }
    rpc_plugins::Prompts {
        prompts,
        disk_full: !unanswered.is_empty() && inbox::is_full(),
        unanswered,
    }
}

pub(super) fn dictation_state(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let _: rpc_plugins::ReadDictation = arguments(params)?;
    answer(match &hub.lock().unwrap().dictation {
        Some((_, state, at)) => rpc_plugins::DictationState {
            state: Some(state.clone()),
            age_ms: u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX),
        },
        None => rpc_plugins::DictationState::default(),
    })
}

/// Adds `writer`'s connection to the hub's subscribers: its key there.
pub(super) fn subscribe_events(
    hub: &Mutex<Hub>,
    writer: &Writer,
    pid: u32,
    subscribe: Subscribe,
) -> u64 {
    let mut hub = hub.lock().unwrap();
    hub.next += 1;
    let key = hub.next;
    // A plugin hears of every agent already running as it subscribes.
    if subscribe.topics.contains(&Topic::AgentLifecycle) {
        for agent in hub.running.values() {
            writer.queue(&Event::AgentStarted(agent.clone()));
        }
    }
    hub.subscribers.insert(
        key,
        Subscriber {
            pid: Some(pid),
            topics: subscribe
                .topics
                .into_iter()
                .chain([Topic::Resync])
                .collect(),
            sink: Sink::Conduit(writer.clone()),
        },
    );
    list_order::stir();
    key
}

/// Fires the alerts that came due, ends Live Activities past their age, and
/// tells subscribers.
pub(super) fn fire_alerts(hub: &Mutex<Hub>) {
    let mut hub = hub.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    if hub.alerts.fire(now) {
        hub.publish(&Event::Alerts);
    }
    if hub.live.sweep(now, None) {
        hub.publish(&Event::Live);
    }
}

/// Who a Live Activity request comes from, as [`credit`] finds it, a live
/// agent alone by `agent`: an activity ends with its agent.
pub(super) fn live_caller(
    control: &mut Control,
    peer: &Peer,
    agent: Option<&str>,
) -> Result<crate::worker::live::Caller> {
    Ok(crate::worker::live::Caller(credit(
        control, peer, agent, true,
    )?))
}

pub(super) fn live_set(
    hub: &Mutex<Hub>,
    control: &mut Control,
    peer: &Peer,
    params: Value,
) -> Result<Value> {
    let set: vendetta_protocol::rpc::alerts::LiveSet = arguments(params)?;
    let caller = live_caller(control, peer, set.agent.as_deref())?;
    let mut hub = hub.lock().unwrap();
    let activity = answer(
        hub.live
            .set(&caller, set, chrono::Utc::now().timestamp_millis())?,
    )?;
    hub.publish(&Event::Live);
    Ok(activity)
}

pub(super) fn live_end(
    hub: &Mutex<Hub>,
    control: &mut Control,
    peer: &Peer,
    params: Value,
) -> Result<Value> {
    let end: vendetta_protocol::rpc::alerts::LiveEnd = arguments(params)?;
    let caller = live_caller(control, peer, end.agent.as_deref())?;
    let mut hub = hub.lock().unwrap();
    let activity = hub
        .live
        .end(&caller, end, chrono::Utc::now().timestamp_millis())?;
    hub.publish(&Event::Live);
    answer(activity)
}
