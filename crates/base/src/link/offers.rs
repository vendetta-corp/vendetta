//! One routing rule for fleet plugin offers (issue #1620): services, methods,
//! UI contributions, and pages across linked computers.
//!
//! Both the coordinator and every worker read this rule, and `shared_services`
//! uses [`fill`] for method-level merging. Nothing here names any plugin,
//! service, or method.

use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::Mutex,
};
use vendetta_protocol::rpc::{
    plugins::{AwayService, PluginOffer, ServiceEntry, ServiceList, ServiceMethod},
    ui::{ContributionList, PluginContribution},
};

/// Maximum pinned stateful sessions kept per router.
const MAX_SESSIONS: usize = 512;

/// One computer's known plugin offers.
#[derive(Clone, Debug, Default)]
pub struct WorkerOffers {
    /// Worker id (`""` for the caller's own local worker).
    pub id: String,
    /// Human-readable computer name.
    pub name: String,
    /// Whether this computer is currently linked and reachable (always `true` for local).
    pub linked: bool,
    /// Whether this is the caller's own computer.
    pub caller: bool,
    /// Whether this is the coordinator's own computer's worker.
    pub coordinator_host: bool,
    /// Whether this is the Master's worker.
    pub master: bool,
    /// Enrollment time in ms (for join-order tie-breaking).
    pub enrolled_ms: i64,
    /// Live offers when `linked`, or last-known offers when offline.
    pub plugins: Vec<PluginOffer>,
}

/// Sorts computers into the one fleet routing priority order:
/// 1. The caller's own computer
/// 2. The coordinator's own computer's worker
/// 3. The Master's worker
/// 4. Other computers in the order they joined (`enrolled_ms`, then `id`).
pub fn order(workers: &mut [WorkerOffers]) {
    workers.sort_by(|a, b| {
        (
            !a.caller,
            !a.coordinator_host,
            !a.master,
            a.enrolled_ms,
            a.id.as_str(),
        )
            .cmp(&(
                !b.caller,
                !b.coordinator_host,
                !b.master,
                b.enrolled_ms,
                b.id.as_str(),
            ))
    });
}

/// Priority key for sorting [`WorkerOffers`]:
/// - `runs = "once"`: caller → coordinator host → Master → join order
/// - `runs = "every"`: caller → Master → coordinator host → join order
fn priority(w: &WorkerOffers, every: bool) -> (bool, bool, bool, i64, &str) {
    if every {
        (
            !w.caller,
            !w.master,
            !w.coordinator_host,
            w.enrolled_ms,
            w.id.as_str(),
        )
    } else {
        (
            !w.caller,
            !w.coordinator_host,
            !w.master,
            w.enrolled_ms,
            w.id.as_str(),
        )
    }
}

/// Returns references to `workers` ordered by [`priority`] for `every` vs `once`.
fn ordered(workers: &[WorkerOffers], every: bool) -> Vec<&WorkerOffers> {
    let mut list: Vec<&WorkerOffers> = workers.iter().collect();
    list.sort_by(|a, b| priority(a, every).cmp(&priority(b, every)));
    list
}

/// Whether `plugin` declares `runs = "every"` on any computer.
pub fn is_every_plugin(workers: &[WorkerOffers], plugin: &str) -> bool {
    workers
        .iter()
        .flat_map(|w| &w.plugins)
        .any(|offer| offer.plugin == plugin && offer.runs == "every")
}

/// Whether `service` is offered by a `runs = "every"` plugin on any computer.
fn is_every_service(workers: &[WorkerOffers], service: &str) -> bool {
    workers
        .iter()
        .flat_map(|w| &w.plugins)
        .any(|offer| offer.runs == "every" && offer.services.iter().any(|s| s.name == service))
}

/// Marks a plugin page name with the worker id that owns it (`w-<16-hex>-<page>`).
/// Already-marked names or non-worker ids are returned unchanged.
pub fn mark_page(worker_id: &str, page: &str) -> String {
    if page_worker(page).is_some()
        || !vendetta_protocol::rpc::coordinator::valid_worker_id(worker_id)
    {
        return page.to_owned();
    }
    format!("w-{worker_id}-{page}")
}

/// Splits a marked page name `w-<16-hex>-<inner>` into `Some((worker_id, inner))`.
pub fn page_worker(page: &str) -> Option<(&str, &str)> {
    let rest = page.strip_prefix("w-")?;
    let (worker_id, inner) = rest.split_once('-')?;
    if vendetta_protocol::rpc::coordinator::valid_worker_id(worker_id) && !inner.is_empty() {
        Some((worker_id, inner))
    } else {
        None
    }
}

/// Rewrites same-plugin page links inside a `ui_call` answer or `ui_page`
/// payload so pages opened from a non-default computer stay on `worker_id`.
pub fn mark_page_links(value: &mut Value, plugin: &str, worker_id: &str) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(on)) = map.get_mut("on") {
                if let Some(Value::String(page)) = on.get_mut("page") {
                    *page = mark_page(worker_id, page);
                }
                if let Some(Value::Object(nav)) = on.get_mut("navigate")
                    && let Some(Value::Object(pp)) = nav.get_mut("plugin_page")
                    && pp.get("plugin").and_then(Value::as_str) == Some(plugin)
                    && let Some(Value::String(page)) = pp.get_mut("page")
                {
                    *page = mark_page(worker_id, page);
                }
            }
            for (k, v) in map.iter_mut() {
                if k != "on" {
                    mark_page_links(v, plugin, worker_id);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                mark_page_links(item, plugin, worker_id);
            }
        }
        _ => {}
    }
}

/// Standard message when a plugin or service's computer is offline.
pub fn away_message(label: &str, worker_name: &str) -> String {
    format!("{label} runs on {worker_name}, which is off")
}

/// Human-readable label for a plugin offer, never hardcoding plugin names:
/// manifest `label`, else its first contribution's `label`, else capitalized plugin name.
pub fn display_label(offer: &PluginOffer) -> String {
    if let Some(label) = offer.label.as_deref().filter(|label| !label.is_empty()) {
        return label.to_owned();
    }
    if let Some(label) = offer
        .contributions
        .first()
        .map(|c| c.label.as_str())
        .filter(|label| !label.is_empty())
    {
        return label.to_owned();
    }
    let mut chars = offer.plugin.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// One linked computer that serves a service method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceTarget {
    pub worker_id: String,
    pub worker_name: String,
    pub plugin: String,
    pub method: ServiceMethod,
}

/// Result of picking where a `(service, method)` call runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServicePick {
    /// Linked computers serving `(service, method)` in priority order.
    /// When `targets[0].method.fill` is true, call them in order and merge
    /// with [`fill`]; otherwise call `targets[0]` alone.
    Linked(Vec<ServiceTarget>),
    /// No linked computer serves it, but an offline computer's last-known offer did.
    Away {
        worker_id: String,
        worker_name: String,
        label: String,
        message: String,
    },
    /// No computer (linked or offline) offers it.
    None,
}

/// Result of picking where a UI plugin's page or action runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiPick {
    Linked {
        worker_id: String,
        worker_name: String,
    },
    Away {
        worker_id: String,
        worker_name: String,
        label: String,
        message: String,
    },
    None,
}

fn find_service_method<'a>(
    worker: &'a WorkerOffers,
    service: &str,
    method: &str,
) -> Option<(&'a PluginOffer, &'a ServiceMethod)> {
    worker.plugins.iter().find_map(|offer| {
        if offer.runs == "local" {
            return None;
        }
        let found = offer
            .services
            .iter()
            .find(|s| s.name == service)?
            .methods
            .iter()
            .find(|m| m.name == method)?;
        Some((offer, found))
    })
}

/// Picks where `(service, method)` runs among `workers`.
/// `once` services use caller → coordinator host → Master → join order;
/// `every` services use caller → Master → coordinator host → join order.
pub fn pick_service(workers: &[WorkerOffers], service: &str, method: &str) -> ServicePick {
    let every = is_every_service(workers, service);
    let ordered = ordered(workers, every);
    let mut linked = Vec::new();
    for worker in ordered.iter().copied().filter(|w| w.linked) {
        if let Some((offer, found)) = find_service_method(worker, service, method) {
            linked.push(ServiceTarget {
                worker_id: worker.id.clone(),
                worker_name: worker.name.clone(),
                plugin: offer.plugin.clone(),
                method: found.clone(),
            });
        }
    }
    if !linked.is_empty() {
        return ServicePick::Linked(linked);
    }
    for worker in ordered.into_iter().filter(|w| !w.linked) {
        if let Some((offer, _)) = find_service_method(worker, service, method) {
            let label = display_label(offer);
            let message = away_message(&label, &worker.name);
            return ServicePick::Away {
                worker_id: worker.id.clone(),
                worker_name: worker.name.clone(),
                label,
                message,
            };
        }
    }
    ServicePick::None
}

/// Result of resolving a call that may belong to an already-pinned session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPick {
    /// Route to this exact pinned worker (never fail over).
    Pinned(ServiceTarget),
    /// The pinned worker is offline (never fail over).
    Away {
        worker_id: String,
        worker_name: String,
        label: String,
        message: String,
    },
    /// The pinned worker is online but no longer serves this method (plugin stopped).
    Gone,
    /// Not a follow-up to a pinned session; use [`ServicePick`] normally.
    Normal(ServicePick),
}

/// Picks where `(service, method)` with `args` runs, honoring any method-declared
/// `session_key` pin in `sessions` so stateful calls stay on the computer that
/// started them and never fail over mid-session.
pub fn pick_service_with_session(
    workers: &[WorkerOffers],
    sessions: &Sessions,
    service: &str,
    method: &str,
    args: &Value,
) -> SessionPick {
    // Find any declaration of this method across linked or offline workers to read `session_key`.
    let decl = workers
        .iter()
        .find_map(|w| find_service_method(w, service, method).map(|(_, m)| m));
    if let Some(decl) = decl
        && let Some(session_id) = session_arg(decl, args)
    {
        let pinned = if decl.session_end {
            sessions.remove(service, session_id)
        } else {
            sessions.get(service, session_id)
        };
        if let Some(worker_id) = pinned {
            if let Some(worker) = workers.iter().find(|w| w.id == worker_id) {
                if !worker.linked {
                    let label = find_service_method(worker, service, method)
                        .map(|(offer, _)| display_label(offer))
                        .unwrap_or_else(|| capitalize(service));
                    let message = away_message(&label, &worker.name);
                    return SessionPick::Away {
                        worker_id: worker.id.clone(),
                        worker_name: worker.name.clone(),
                        label,
                        message,
                    };
                }
                return match find_service_method(worker, service, method) {
                    Some((offer, found)) => SessionPick::Pinned(ServiceTarget {
                        worker_id: worker.id.clone(),
                        worker_name: worker.name.clone(),
                        plugin: offer.plugin.clone(),
                        method: found.clone(),
                    }),
                    None => SessionPick::Gone,
                };
            }
            return SessionPick::Gone;
        }
    }
    SessionPick::Normal(pick_service(workers, service, method))
}

fn has_ui(offer: &PluginOffer) -> bool {
    offer.runs != "local"
        && (!offer.contributions.is_empty()
            || !offer.pages.is_empty()
            || !offer.on_demand.is_empty())
}

/// Extracts the worker id named by a wrapped `conversation_key` or `process_key`
/// inside `params["context"]`, if any.
pub fn context_worker(params: &Value) -> Option<&str> {
    let ctx = params.get("context")?.as_object()?;
    for field in ["conversation_key", "process_key"] {
        if let Some(key) = ctx.get(field).and_then(Value::as_str)
            && let Some((worker, _)) = vendetta_protocol::worker_identity(key)
        {
            return Some(worker);
        }
    }
    None
}

/// Picks which computer runs UI plugin `plugin`, preferring `chat_worker` when
/// the call's context names a chat whose computer runs `plugin`.
pub fn pick_ui_plugin_for_chat(
    workers: &[WorkerOffers],
    plugin: &str,
    chat_worker: Option<&str>,
) -> UiPick {
    if let Some(target_id) = chat_worker
        && let Some(worker) = workers.iter().find(|w| w.id == target_id)
        && let Some(offer) = worker
            .plugins
            .iter()
            .find(|offer| offer.plugin == plugin && has_ui(offer))
    {
        if worker.linked {
            return UiPick::Linked {
                worker_id: worker.id.clone(),
                worker_name: worker.name.clone(),
            };
        }
        let label = display_label(offer);
        let message = away_message(&label, &worker.name);
        return UiPick::Away {
            worker_id: worker.id.clone(),
            worker_name: worker.name.clone(),
            label,
            message,
        };
    }
    pick_ui_plugin(workers, plugin)
}

/// Picks UI plugin `plugin` strictly on `target_id` (for a marked page that
/// belongs to that computer and must never silently fall back to another).
pub fn pick_ui_plugin_at(workers: &[WorkerOffers], plugin: &str, target_id: &str) -> UiPick {
    let Some(worker) = workers.iter().find(|w| w.id == target_id) else {
        return UiPick::None;
    };
    let Some(offer) = worker
        .plugins
        .iter()
        .find(|offer| offer.plugin == plugin && has_ui(offer))
    else {
        return UiPick::None;
    };
    if worker.linked {
        UiPick::Linked {
            worker_id: worker.id.clone(),
            worker_name: worker.name.clone(),
        }
    } else {
        let label = display_label(offer);
        let message = away_message(&label, &worker.name);
        UiPick::Away {
            worker_id: worker.id.clone(),
            worker_name: worker.name.clone(),
            label,
            message,
        }
    }
}

/// Picks which computer runs UI plugin `plugin` among `workers`.
/// `once` plugins use caller → coordinator host → Master → join order;
/// `every` plugins use caller → Master → coordinator host → join order.
pub fn pick_ui_plugin(workers: &[WorkerOffers], plugin: &str) -> UiPick {
    let every = is_every_plugin(workers, plugin);
    let ordered = ordered(workers, every);
    for worker in ordered.iter().copied().filter(|w| w.linked) {
        if worker
            .plugins
            .iter()
            .any(|offer| offer.plugin == plugin && has_ui(offer))
        {
            return UiPick::Linked {
                worker_id: worker.id.clone(),
                worker_name: worker.name.clone(),
            };
        }
    }
    for worker in ordered.into_iter().filter(|w| !w.linked) {
        if let Some(offer) = worker
            .plugins
            .iter()
            .find(|offer| offer.plugin == plugin && has_ui(offer))
        {
            let label = display_label(offer);
            let message = away_message(&label, &worker.name);
            return UiPick::Away {
                worker_id: worker.id.clone(),
                worker_name: worker.name.clone(),
                label,
                message,
            };
        }
    }
    UiPick::None
}

/// Merges `ui_contributions` across `workers`: union over computers, each
/// plugin once from its picked linked computer (respecting `once` vs `every`
/// priority), or with `away` set from the first offline computer whose
/// last-known offer had it.
pub fn merge_contributions(workers: &[WorkerOffers]) -> ContributionList {
    let mut plugins: BTreeSet<&str> = BTreeSet::new();
    for worker in workers {
        for offer in &worker.plugins {
            if offer.runs != "local" && !offer.contributions.is_empty() {
                plugins.insert(offer.plugin.as_str());
            }
        }
    }
    let mut all: Vec<PluginContribution> = Vec::new();
    for plugin in plugins {
        let every = is_every_plugin(workers, plugin);
        let ordered = ordered(workers, every);
        let picked_linked = ordered.iter().copied().filter(|w| w.linked).find_map(|w| {
            w.plugins
                .iter()
                .find(|o| o.plugin == plugin && o.runs != "local" && !o.contributions.is_empty())
        });
        if let Some(offer) = picked_linked {
            for contribution in &offer.contributions {
                let mut contribution = contribution.clone();
                contribution.away = None;
                all.push(PluginContribution {
                    contribution,
                    plugin: offer.plugin.clone(),
                });
            }
        } else if let Some((worker, offer)) =
            ordered.into_iter().filter(|w| !w.linked).find_map(|w| {
                w.plugins
                    .iter()
                    .find(|o| {
                        o.plugin == plugin && o.runs != "local" && !o.contributions.is_empty()
                    })
                    .map(|o| (w, o))
            })
        {
            for contribution in &offer.contributions {
                let mut contribution = contribution.clone();
                contribution.away = Some(away_message(&contribution.label, &worker.name));
                all.push(PluginContribution {
                    contribution,
                    plugin: offer.plugin.clone(),
                });
            }
        }
    }
    all.sort_by(|a, b| {
        fn key(c: &PluginContribution) -> (&str, i64, &str, &str) {
            (
                c.contribution.slot.as_str(),
                c.contribution.order.unwrap_or(0),
                c.plugin.as_str(),
                c.contribution.id.as_str(),
            )
        }
        key(a).cmp(&key(b))
    });
    ContributionList {
        version: 1,
        contributions: all,
    }
}

/// Merges `services` across linked `workers`: union of services and methods,
/// each method taken from its highest-priority linked worker (`once` vs `every`).
pub fn merge_services(workers: &[WorkerOffers]) -> ServiceList {
    let mut service_names: BTreeSet<&str> = BTreeSet::new();
    for worker in workers {
        for offer in &worker.plugins {
            if offer.runs != "local" {
                for service in &offer.services {
                    service_names.insert(service.name.as_str());
                }
            }
        }
    }
    let mut by_service: BTreeMap<String, ServiceEntry> = BTreeMap::new();
    let mut away: Vec<AwayService> = Vec::new();
    let mut away_seen: BTreeSet<(String, String)> = BTreeSet::new();
    for service_name in service_names {
        let every = is_every_service(workers, service_name);
        let ordered = ordered(workers, every);
        for worker in ordered.iter().copied().filter(|w| w.linked) {
            for offer in &worker.plugins {
                if offer.runs == "local" {
                    continue;
                }
                for service in offer.services.iter().filter(|s| s.name == service_name) {
                    let entry =
                        by_service
                            .entry(service.name.clone())
                            .or_insert_with(|| ServiceEntry {
                                name: service.name.clone(),
                                plugin: service.plugin.clone(),
                                events: Vec::new(),
                                methods: Vec::new(),
                            });
                    for event in &service.events {
                        if !entry.events.contains(event) {
                            entry.events.push(event.clone());
                        }
                    }
                    for method in &service.methods {
                        if !entry.methods.iter().any(|m| m.name == method.name) {
                            entry.methods.push(method.clone());
                        }
                    }
                }
            }
        }
        for worker in ordered.into_iter().filter(|w| !w.linked) {
            for offer in &worker.plugins {
                if offer.runs == "local" {
                    continue;
                }
                for service in offer.services.iter().filter(|s| s.name == service_name) {
                    let mut missing = Vec::new();
                    for method in &service.methods {
                        let served_online = by_service
                            .get(&service.name)
                            .is_some_and(|s| s.methods.iter().any(|m| m.name == method.name));
                        if !served_online
                            && away_seen.insert((service.name.clone(), method.name.clone()))
                        {
                            missing.push(method.name.clone());
                        }
                    }
                    if !missing.is_empty() {
                        let label = display_label(offer);
                        away.push(AwayService {
                            service: service.name.clone(),
                            plugin: offer.plugin.clone(),
                            methods: missing,
                            message: away_message(&label, &worker.name),
                        });
                    }
                }
            }
        }
    }
    for entry in by_service.values_mut() {
        entry.events.sort();
    }
    ServiceList {
        services: by_service.into_values().collect(),
        away,
    }
}

/// `primary`'s answer, with `secondary`'s for each top-level field `primary`
/// leaves null, false, or out. One rule for both fleet routing and `shared_services`.
pub fn fill(primary: Value, secondary: Value) -> Value {
    let (Value::Object(mut primary), Value::Object(secondary)) = (primary.clone(), secondary)
    else {
        return primary;
    };
    for (key, theirs) in secondary {
        let missing = primary
            .get(&key)
            .is_none_or(|value| value.is_null() || *value == Value::Bool(false));
        if missing {
            primary.insert(key, theirs);
        }
    }
    Value::Object(primary)
}

/// Extracts a method's declared `session_key` value from `args` (non-empty string).
pub fn session_arg<'a>(method: &ServiceMethod, args: &'a Value) -> Option<&'a str> {
    let key = method.session_key.as_deref()?;
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Extracts the session id to pin after a successful call: prefers `result`
/// (server-generated ids like `narrate_start`), else `args` (caller-generated
/// ids like `voice-brain` `open`); never pins on `session_end`.
pub fn session_id<'a>(
    method: &ServiceMethod,
    args: &'a Value,
    result: &'a Value,
) -> Option<&'a str> {
    if method.session_end {
        return None;
    }
    session_result(method, result).or_else(|| session_arg(method, args))
}

/// Extracts a method's declared `session_key` value from `result` (non-empty string).
pub fn session_result<'a>(method: &ServiceMethod, result: &'a Value) -> Option<&'a str> {
    let key = method.session_key.as_deref()?;
    result
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Pins stateful service sessions to the worker that started them, keyed by
/// `(service, session_id)` as declared by `ServiceMethod::session_key`.
#[derive(Default)]
pub struct Sessions(Mutex<SessionsInner>);

#[derive(Default)]
struct SessionsInner {
    map: HashMap<(String, String), String>,
    order: VecDeque<(String, String)>,
}

impl Sessions {
    pub fn pin(&self, service: &str, id: &str, worker_id: &str) {
        let mut inner = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let key = (service.to_owned(), id.to_owned());
        if inner
            .map
            .insert(key.clone(), worker_id.to_owned())
            .is_none()
        {
            inner.order.push_back(key);
            while inner.order.len() > MAX_SESSIONS {
                if let Some(old) = inner.order.pop_front() {
                    inner.map.remove(&old);
                }
            }
        }
    }

    pub fn get(&self, service: &str, id: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .map
            .get(&(service.to_owned(), id.to_owned()))
            .cloned()
    }

    pub fn remove(&self, service: &str, id: &str) -> Option<String> {
        let mut inner = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let key = (service.to_owned(), id.to_owned());
        let removed = inner.map.remove(&key);
        if removed.is_some() {
            inner.order.retain(|k| k != &key);
        }
        removed
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_protocol::rpc::ui::Contribution;

    fn method(
        name: &str,
        fill: bool,
        session_key: Option<&str>,
        session_end: bool,
    ) -> ServiceMethod {
        ServiceMethod {
            name: name.into(),
            fill,
            session_key: session_key.map(str::to_owned),
            session_end,
            ..Default::default()
        }
    }

    fn worker(
        id: &str,
        name: &str,
        linked: bool,
        enrolled_ms: i64,
        plugins: Vec<PluginOffer>,
    ) -> WorkerOffers {
        WorkerOffers {
            id: id.into(),
            name: name.into(),
            linked,
            enrolled_ms,
            plugins,
            ..Default::default()
        }
    }

    #[test]
    fn order_prefers_caller_then_coordinator_host_then_master_then_join_order() {
        let mut workers = vec![
            worker("w3", "third", true, 300, vec![]),
            WorkerOffers {
                master: true,
                ..worker("w2", "master", true, 200, vec![])
            },
            WorkerOffers {
                coordinator_host: true,
                ..worker("w4", "coord", true, 400, vec![])
            },
            worker("w1", "first", true, 100, vec![]),
            WorkerOffers {
                caller: true,
                ..worker("", "me", true, 999, vec![])
            },
        ];
        order(&mut workers);
        let names: Vec<&str> = workers.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["me", "coord", "master", "first", "third"]);
    }

    #[test]
    fn pick_service_handles_split_services_and_away_workers() {
        let a = worker(
            "a",
            "studio",
            true,
            100,
            vec![PluginOffer {
                plugin: "speech".into(),
                runs: "once".into(),
                label: Some("Voice".into()),
                services: vec![ServiceEntry {
                    name: "speech".into(),
                    plugin: "speech".into(),
                    events: vec![],
                    methods: vec![
                        method("offer", true, None, false),
                        method("narrate_start", false, Some("reading"), false),
                    ],
                }],
                ..Default::default()
            }],
        );
        let b = worker(
            "b",
            "laptop",
            true,
            200,
            vec![PluginOffer {
                plugin: "speech".into(),
                runs: "once".into(),
                label: Some("Voice".into()),
                services: vec![ServiceEntry {
                    name: "speech".into(),
                    plugin: "speech".into(),
                    events: vec![],
                    methods: vec![
                        method("offer", true, None, false),
                        method("transcribe", false, None, false),
                    ],
                }],
                ..Default::default()
            }],
        );
        let mut workers = vec![a.clone(), b.clone()];
        order(&mut workers);

        // Both serve `offer` with fill=true; both returned in priority order.
        match pick_service(&workers, "speech", "offer") {
            ServicePick::Linked(targets) => {
                assert_eq!(targets.len(), 2);
                assert_eq!(targets[0].worker_id, "a");
                assert_eq!(targets[1].worker_id, "b");
                assert!(targets[0].method.fill);
            }
            other => panic!("{other:?}"),
        }
        // `transcribe` only on b.
        match pick_service(&workers, "speech", "transcribe") {
            ServicePick::Linked(targets) => {
                assert_eq!(targets.len(), 1);
                assert_eq!(targets[0].worker_id, "b");
            }
            other => panic!("{other:?}"),
        }
        // Merged services has all three methods.
        let merged = merge_services(&workers);
        assert_eq!(merged.services.len(), 1);
        let names: Vec<&str> = merged.services[0]
            .methods
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(names, ["offer", "narrate_start", "transcribe"]);

        // Now `a` goes offline: `narrate_start` reports away by name; `transcribe` still works on `b`.
        workers[0].linked = false;
        assert_eq!(
            pick_service(&workers, "speech", "narrate_start"),
            ServicePick::Away {
                worker_id: "a".into(),
                worker_name: "studio".into(),
                label: "Voice".into(),
                message: "Voice runs on studio, which is off".into(),
            }
        );
        assert!(matches!(
            pick_service(&workers, "speech", "transcribe"),
            ServicePick::Linked(_)
        ));
    }

    #[test]
    fn pinned_session_stays_on_its_worker_and_never_fails_over() {
        let speech_offer = || PluginOffer {
            plugin: "speech".into(),
            runs: "once".into(),
            label: Some("Voice".into()),
            services: vec![ServiceEntry {
                name: "speech".into(),
                plugin: "speech".into(),
                events: vec![],
                methods: vec![
                    method("narrate_start", false, Some("reading"), false),
                    method("narrate_piece", false, Some("reading"), false),
                    method("narrate_end", false, Some("reading"), true),
                ],
            }],
            ..Default::default()
        };
        let mut workers = vec![
            worker("a", "studio", true, 100, vec![speech_offer()]),
            worker("b", "laptop", true, 200, vec![speech_offer()]),
        ];
        order(&mut workers);
        let sessions = Sessions::default();
        sessions.pin("speech", "r1", "a");

        // Follow-up goes to `a`.
        assert!(matches!(
            pick_service_with_session(
                &workers,
                &sessions,
                "speech",
                "narrate_piece",
                &json!({"reading": "r1"})
            ),
            SessionPick::Pinned(t) if t.worker_id == "a"
        ));

        // `a` goes offline while `b` is still online: MUST NOT fail over to `b`!
        workers[0].linked = false;
        assert_eq!(
            pick_service_with_session(
                &workers,
                &sessions,
                "speech",
                "narrate_piece",
                &json!({"reading": "r1"})
            ),
            SessionPick::Away {
                worker_id: "a".into(),
                worker_name: "studio".into(),
                label: "Voice".into(),
                message: "Voice runs on studio, which is off".into(),
            }
        );

        // `narrate_end` removes the pin.
        workers[0].linked = true;
        assert!(matches!(
            pick_service_with_session(
                &workers,
                &sessions,
                "speech",
                "narrate_end",
                &json!({"reading": "r1"})
            ),
            SessionPick::Pinned(t) if t.worker_id == "a"
        ));
        assert!(sessions.get("speech", "r1").is_none());
    }

    #[test]
    fn merge_contributions_dedups_and_marks_away_plugins() {
        let nav = |id: &str, label: &str| Contribution {
            id: id.into(),
            slot: "nav".into(),
            label: label.into(),
            on: json!({"page": id}),
            ..Default::default()
        };
        let workers = vec![
            worker(
                "a",
                "studio",
                false,
                100,
                vec![
                    PluginOffer {
                        plugin: "forges".into(),
                        runs: "once".into(),
                        contributions: vec![nav("forges", "Issues")],
                        ..Default::default()
                    },
                    PluginOffer {
                        plugin: "hud".into(),
                        runs: "local".into(),
                        contributions: vec![nav("hud", "HUD")],
                        ..Default::default()
                    },
                ],
            ),
            worker(
                "b",
                "laptop",
                true,
                200,
                vec![PluginOffer {
                    plugin: "usage".into(),
                    runs: "every".into(),
                    contributions: vec![nav("usage", "Usage")],
                    ..Default::default()
                }],
            ),
        ];
        let merged = merge_contributions(&workers);
        assert_eq!(merged.contributions.len(), 2);
        let forges = merged
            .contributions
            .iter()
            .find(|c| c.plugin == "forges")
            .unwrap();
        assert_eq!(
            forges.contribution.away.as_deref(),
            Some("Issues runs on studio, which is off")
        );
        let usage = merged
            .contributions
            .iter()
            .find(|c| c.plugin == "usage")
            .unwrap();
        assert_eq!(usage.contribution.away, None);
    }

    #[test]
    fn fill_keeps_primary_and_fills_missing_null_and_false() {
        assert_eq!(
            fill(
                json!({"transcription": "chatgpt", "narration": false, "piece_chars": null}),
                json!({"transcription": "whisper", "narration": true, "piece_chars": 500, "extra": 1})
            ),
            json!({"transcription": "chatgpt", "narration": true, "piece_chars": 500, "extra": 1})
        );
    }

    #[test]
    fn once_prefers_coordinator_host_while_every_prefers_master() {
        let nav = |id: &str, label: &str| Contribution {
            id: id.into(),
            slot: "nav".into(),
            label: label.into(),
            on: json!({"page": id}),
            ..Default::default()
        };
        let mut edge = worker(
            "0123456789abcdef",
            "edge",
            true,
            100,
            vec![
                PluginOffer {
                    plugin: "forges".into(),
                    runs: "once".into(),
                    contributions: vec![nav("issues", "Issues")],
                    ..Default::default()
                },
                PluginOffer {
                    plugin: "diff".into(),
                    runs: "every".into(),
                    contributions: vec![nav("changes", "Changes")],
                    ..Default::default()
                },
            ],
        );
        edge.coordinator_host = true;
        let mut master = worker(
            "fedcba9876543210",
            "studio",
            true,
            200,
            vec![
                PluginOffer {
                    plugin: "forges".into(),
                    runs: "once".into(),
                    contributions: vec![nav("issues", "Issues")],
                    ..Default::default()
                },
                PluginOffer {
                    plugin: "diff".into(),
                    runs: "every".into(),
                    contributions: vec![nav("changes", "Changes")],
                    ..Default::default()
                },
            ],
        );
        master.master = true;
        let mut workers = vec![master, edge];
        order(&mut workers);

        assert_eq!(
            pick_ui_plugin(&workers, "forges"),
            UiPick::Linked {
                worker_id: "0123456789abcdef".into(),
                worker_name: "edge".into(),
            }
        );
        assert_eq!(
            pick_ui_plugin(&workers, "diff"),
            UiPick::Linked {
                worker_id: "fedcba9876543210".into(),
                worker_name: "studio".into(),
            }
        );
    }

    #[test]
    fn marked_pages_round_trip_and_rewrite_same_plugin_links_only() {
        let id = "0123456789abcdef";
        let marked = mark_page(id, "agent-1a2b3c");
        assert_eq!(marked, "w-0123456789abcdef-agent-1a2b3c");
        assert_eq!(page_worker(&marked), Some((id, "agent-1a2b3c")));
        assert_eq!(mark_page(id, &marked), marked);
        assert_eq!(page_worker("agent-1a2b3c"), None);

        let mut payload = json!({
            "on": {"page": "agent-1a2b3c"},
            "nodes": {
                "row": {
                    "kind": "row",
                    "on": {"page": "change-99"},
                    "actions": [
                        {"on": {"navigate": {"plugin_page": {"plugin": "diff", "page": "team-1"}}}},
                        {"on": {"navigate": {"plugin_page": {"plugin": "forges", "page": "issues"}}}},
                    ]
                }
            }
        });
        mark_page_links(&mut payload, "diff", id);
        assert_eq!(payload["on"]["page"], "w-0123456789abcdef-agent-1a2b3c");
        assert_eq!(
            payload["nodes"]["row"]["on"]["page"],
            "w-0123456789abcdef-change-99"
        );
        assert_eq!(
            payload["nodes"]["row"]["actions"][0]["on"]["navigate"]["plugin_page"]["page"],
            "w-0123456789abcdef-team-1"
        );
        assert_eq!(
            payload["nodes"]["row"]["actions"][1]["on"]["navigate"]["plugin_page"]["page"],
            "issues"
        );
    }
}
