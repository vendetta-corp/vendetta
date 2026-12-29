//! Services for people through the admin (docs/protocol.md, "Services for
//! people"): a method whose declaration has `people` may be called by people
//! the admin gives its services, over their instance link, so the admin's
//! credentials never leave the admin. The admin's worker names the person by
//! the socket their link came on, bounds their calls by the declaration, and
//! calls the plugin on their behalf; a person's worker routes its plugins'
//! calls there for what its own plugins do not serve, and fills in what its
//! own leave out where the method says so. The core names no service here.
//! Neither side keeps or logs what a call carries, and nothing is retried.

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::services::{MAX_DEADLINE, MAX_PEOPLE_ARGS};

/// How long a person's worker waits for the admin's listing.
const LISTING_REPLY: Duration = Duration::from_secs(5);
/// A listing from the admin is asked again after this; a failed one at once.
const LISTING_FRESH: Duration = Duration::from_secs(5);
/// Room for the link beyond a call's own deadline.
const LINK_SLACK: Duration = Duration::from_secs(30);

// The admin's side.

/// Whether the admin serves `person` its services: someone in its registry
/// the sharing resolver gives Voice now, as the socket their link came on
/// names them.
fn serves(person: &crate::people::peers::identity::Person) -> Result<()> {
    ensure!(
        !person.admin,
        "service_refused: the admin uses their own services"
    );
    let registry =
        crate::people::members::registry::Store::peek(&vendetta_protocol_rt::state_directory())?;
    let ready = registry.instances.iter().any(|instance| {
        instance.name == person.name
            && instance.state == crate::people::members::registry::State::Ready
    });
    let taken = ready
        && crate::people::sharing::gets(
            &crate::people::sharing::To::Person(person.name.clone()),
            &crate::people::sharing::What::Voice,
        );
    ensure!(
        taken,
        "service_refused: the admin has not shared its services with {}",
        person.name
    );
    Ok(())
}

/// Calls in flight, by service, method, and person, within a limit for each
/// person and one for everyone.
#[derive(Default)]
pub(super) struct Counts(Mutex<HashMap<(String, String), HashMap<String, usize>>>);

pub(super) struct Counted<'a> {
    counts: &'a Counts,
    method: (String, String),
    person: String,
}

impl Counts {
    pub(super) fn take(
        &self,
        service: &str,
        method: &str,
        person: &str,
        each: usize,
        all: usize,
    ) -> Option<Counted<'_>> {
        let key = (service.to_owned(), method.to_owned());
        let mut counts = self.0.lock().unwrap();
        let people = counts.entry(key.clone()).or_default();
        let total: usize = people.values().sum();
        let theirs = people.get(person).copied().unwrap_or(0);
        if theirs >= each || total >= all {
            if people.is_empty() {
                counts.remove(&key);
            }
            return None;
        }
        *people.entry(person.to_owned()).or_default() += 1;
        Some(Counted {
            counts: self,
            method: key,
            person: person.to_owned(),
        })
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        let mut counts = self.counts.0.lock().unwrap();
        if let Some(people) = counts.get_mut(&self.method) {
            if let Some(count) = people.get_mut(&self.person) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    people.remove(&self.person);
                }
            }
            if people.is_empty() {
                counts.remove(&self.method);
            }
        }
    }
}

vendetta_instance::instance_local! {
    static CALLS: LazyLock<Counts> = LazyLock::new(Counts::default);
}

/// Fleet-wide service listing hook installed by the worker so the admin offers
/// people services running on any of the owner's linked computers.
type FleetListing = Arc<dyn Fn() -> vendetta_protocol::rpc::plugins::ServiceList + Send + Sync>;
/// Fleet-wide service call hook installed by the worker so the admin routes a
/// person's call by the one fleet rule while keeping `serves` and `Counts` here.
type FleetCall = Arc<
    dyn Fn(&str, &str, Value, Option<&str>, Option<Duration>, &AtomicBool) -> Result<Value>
        + Send
        + Sync,
>;

fn fleet_hooks() -> &'static Mutex<Option<(FleetListing, FleetCall)>> {
    vendetta_instance::instance_local! {
        static HOOKS: OnceLock<Mutex<Option<(FleetListing, FleetCall)>>> = OnceLock::new();
    }
    HOOKS.get_or_init(Mutex::default)
}

/// Installs the worker's fleet listing and call hooks for people's services.
pub fn install_fleet(
    listing: impl Fn() -> vendetta_protocol::rpc::plugins::ServiceList + Send + Sync + 'static,
    call: impl Fn(&str, &str, Value, Option<&str>, Option<Duration>, &AtomicBool) -> Result<Value>
    + Send
    + Sync
    + 'static,
) {
    *fleet_hooks().lock().unwrap() = Some((Arc::new(listing), Arc::new(call)));
}

fn available_services() -> vendetta_protocol::rpc::plugins::ServiceList {
    let listing = fleet_hooks()
        .lock()
        .unwrap()
        .as_ref()
        .map(|(listing, _)| listing.clone());
    if let Some(listing) = listing {
        return listing();
    }
    vendetta_plugins::services::listing()
}

fn shared_listing() -> Value {
    let mut services: Vec<Value> = available_services()
        .services
        .into_iter()
        .filter_map(|service| {
            let methods: Vec<Value> = service
                .methods
                .into_iter()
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

fn shared_people(service: &str, method: &str) -> Option<vendetta_protocol::PeopleDeclaration> {
    available_services()
        .services
        .into_iter()
        .find(|s| s.name == service)?
        .methods
        .into_iter()
        .find(|m| m.name == method)?
        .people
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonCall {
    service: String,
    method: String,
    #[serde(default)]
    args: Value,
    #[serde(default)]
    deadline_ms: Option<u64>,
}

/// The admin's link methods for people's services; `None` for any other.
pub(super) fn serve(
    person: &crate::people::peers::identity::Person,
    method: &str,
    params: Value,
    stop: &AtomicBool,
) -> Option<Result<Value>> {
    let result = match method {
        "admin_services" => serves(person).map(|()| shared_listing()),
        "admin_service_call" => serves(person).and_then(|()| call_for(person, params, stop)),
        _ => return None,
    };
    Some(result)
}

fn call_for(
    person: &crate::people::peers::identity::Person,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let call: PersonCall = serde_json::from_value(params)?;
    let (service, method) = (call.service.as_str(), call.method.as_str());
    let people = shared_people(service, method)
        .with_context(|| format!("service_unknown: the admin shares no {service} {method}"))?;
    let limit = people.max_args.unwrap_or(MAX_PEOPLE_ARGS);
    ensure!(
        serde_json::to_vec(&call.args)?.len() <= limit,
        "service_too_large: {service} {method} takes at most {limit} bytes of args from a person"
    );
    let _slot = CALLS
        .take(service, method, &person.name, people.each, people.all)
        .with_context(|| {
            format!(
                "service_busy: {service} {method} has {} of your calls, or {} of everyone's, under way",
                people.each, people.all
            )
        })?;
    let deadline = call.deadline_ms.map(Duration::from_millis);
    let fleet_call = fleet_hooks()
        .lock()
        .unwrap()
        .as_ref()
        .map(|(_, call)| call.clone());
    if let Some(fleet_call) = fleet_call {
        return fleet_call(
            service,
            method,
            call.args,
            Some(&person.name),
            deadline,
            stop,
        );
    }
    vendetta_plugins::services::call_as_worker(
        service,
        method,
        call.args,
        Some(&person.name),
        deadline,
        stop,
    )
}

// A person's side.

/// Whether this worker asks the admin for services: a person's always does;
/// the admin answers only those it gives Voice (`service_refused`, which is
/// none here).
pub(super) fn takes() -> bool {
    vendetta_base::settings::person::is_person()
}

/// The admin's link, if it is linked now: a person's calls never wait for it.
pub(super) fn admin_link() -> Option<(
    Arc<crate::people::peers::Peers>,
    Arc<crate::people::peers::link::Link>,
)> {
    let peers = crate::people::peers::peers()?;
    let link = peers
        .links
        .all()
        .into_iter()
        .find(|link| link.person.lock().unwrap().admin)
        .filter(|link| link.state() == crate::people::peers::link::State::Linked)?;
    Some((peers, link))
}

fn cached_listing() -> &'static Mutex<Option<(Instant, Value)>> {
    vendetta_instance::instance_local! {
        static LISTING: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    }
    LISTING.get_or_init(Mutex::default)
}

/// What the admin shares with this person, as `admin_services` answers;
/// none when this person takes none, or while the admin cannot be reached.
pub(super) fn admin_listing() -> Option<Value> {
    if !takes() {
        return None;
    }
    if let Some((at, listing)) = cached_listing().lock().unwrap().as_ref()
        && at.elapsed() < LISTING_FRESH
    {
        return Some(listing.clone());
    }
    let (peers, link) = admin_link()?;
    let listing = link
        .call(&peers, "admin_services", json!({}), LISTING_REPLY)
        .inspect_err(|error| {
            let text = format!("{error:#}");
            if !text.contains("service_refused") {
                eprintln!("The admin's services: {text}");
            }
        })
        .ok()?;
    *cached_listing().lock().unwrap() = Some((Instant::now(), listing.clone()));
    Some(listing)
}

/// Whether a listing of what people may call (`services::shared`) gives them
/// something: a method beyond one that only says what is offered (`fill`).
pub fn gives(listing: &Value) -> bool {
    listing["services"].as_array().is_some_and(|services| {
        services.iter().any(|service| {
            service["methods"].as_array().is_some_and(|methods| {
                methods
                    .iter()
                    .any(|method| method["people"]["fill"] != true)
            })
        })
    })
}

/// Whether the admin's copy of the method fills in what a person's own leaves.
fn admin_fills(service: &str, method: &str) -> bool {
    admin_listing().is_some_and(|listing| {
        listing["services"].as_array().is_some_and(|services| {
            services.iter().any(|shared| {
                shared["name"] == service
                    && shared["methods"].as_array().is_some_and(|methods| {
                        methods
                            .iter()
                            .any(|m| m["name"] == method && m["people"]["fill"] == true)
                    })
            })
        })
    })
}

/// Where a supervised plugin's service call on a person's worker goes.
pub enum Route {
    /// The admin's copy alone: their own plugins do not serve it.
    Admin,
    /// Both: their own answers, and the admin's fills in what it leaves.
    Fill,
}

/// Whether the admin's copy answers a person's plugin's call; `None` when it
/// is their own worker's alone.
pub fn route(service: &str, method: &str) -> Option<Route> {
    if !takes() {
        None
    } else if !vendetta_plugins::services::declares(service, method) {
        Some(Route::Admin)
    } else if admin_fills(service, method) {
        Some(Route::Fill)
    } else {
        None
    }
}

/// A supervised plugin's call, as [`route`] says; `own` calls their own
/// worker's copy.
pub fn call(
    route: Route,
    service: &str,
    method: &str,
    args: Value,
    deadline: Option<Duration>,
    stop: &AtomicBool,
    own: impl FnOnce(Value, &AtomicBool) -> Result<Value>,
) -> Result<Value> {
    if let Route::Admin = route {
        return via_admin(service, method, args, deadline, stop);
    }
    let own = own(args.clone(), stop);
    let admin = via_admin(service, method, args, deadline, stop);
    match (own, admin) {
        (Ok(own), Ok(admin)) => Ok(fill(own, admin)),
        (Ok(own), Err(_)) => Ok(own),
        (Err(_), Ok(admin)) => Ok(admin),
        (Err(error), Err(_)) => Err(error),
    }
}

/// A person's own answer, with the admin's for each top-level field it
/// leaves null, false, or out: the same rule fleet routing uses.
fn fill(own: Value, admin: Value) -> Value {
    vendetta_base::link::offers::fill(own, admin)
}

/// The error a caller reads when neither this worker nor the admin serves a
/// call: `service_unknown`, as for a service no plugin serves.
fn unserved(service: &str, method: &str, why: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("service_unknown: no {service} {method} here, and {why}")
}

/// A call answered by the admin's copy, on a link connection of its own that
/// a stop closes, which cancels the call there too.
fn via_admin(
    service: &str,
    method: &str,
    args: Value,
    deadline: Option<Duration>,
    stop: &AtomicBool,
) -> Result<Value> {
    ensure!(
        serde_json::to_vec(&args)?.len() <= MAX_PEOPLE_ARGS,
        "service_too_large: {service} {method} takes at most {MAX_PEOPLE_ARGS} bytes of args through the admin"
    );
    let (peers, link) =
        admin_link().ok_or_else(|| unserved(service, method, "the admin cannot be reached"))?;
    let client = Arc::new(
        link.connect_fresh(&peers)
            .map_err(|error| unserved(service, method, error))?,
    );
    let mut params = json!({"service": service, "method": method, "args": args});
    if let Some(deadline) = deadline {
        params["deadline_ms"] = json!(deadline.as_millis() as u64);
    }
    let wait = deadline.unwrap_or(MAX_DEADLINE).saturating_add(LINK_SLACK);
    let (sender, reply) = mpsc::channel();
    {
        let client = client.clone();
        vendetta_instance::Builder::new()
            .name("admin service call".into())
            .spawn(move || {
                let _ = sender.send(client.call_timeout("admin_service_call", params, wait));
            })?;
    }
    let result = loop {
        match reply.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Acquire) => {
                break Err(anyhow!(
                    "service_cancelled: the caller went; nothing was resent"
                ));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                break Err(anyhow!("service_gone: the admin's answer never came"));
            }
        }
    };
    client.close();
    result.map_err(|error| {
        let text = error.to_string();
        if text.starts_with("service_unknown") || text.starts_with("service_refused") {
            unserved(service, method, format!("the admin's says {text}"))
        } else {
            error
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bound_each_person_and_everyone_per_method() {
        let counts = Counts::default();
        let first = counts.take("speech", "transcribe", "ana", 1, 2).unwrap();
        assert!(
            counts.take("speech", "transcribe", "ana", 1, 2).is_none(),
            "ana ran two"
        );
        let other = counts.take("speech", "offer", "ana", 1, 2).unwrap();
        let bo = counts.take("speech", "transcribe", "bo", 1, 2).unwrap();
        assert!(
            counts.take("speech", "transcribe", "cy", 1, 2).is_none(),
            "more than all"
        );
        drop(first);
        assert!(counts.take("speech", "transcribe", "ana", 1, 2).is_some());
        drop((bo, other));
        assert!(counts.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_persons_own_answer_wins_and_the_admins_fills_in() {
        let admin = json!({"transcription": "command", "narration": true, "rewrite": {"provider": "fixture"}});
        let own = json!({"transcription": "chatgpt", "narration": false, "rewrite": null});
        assert_eq!(
            fill(own, admin.clone()),
            json!({"transcription": "chatgpt", "narration": true, "rewrite": {"provider": "fixture"}})
        );
        assert_eq!(
            fill(json!({"transcription": null}), admin.clone()),
            admin,
            "fields left out are filled too"
        );
        assert_eq!(fill(json!("own"), admin), json!("own"));
        let unknown = unserved("speech", "offer", "the admin cannot be reached");
        assert!(
            unknown.to_string().starts_with("service_unknown"),
            "{unknown}"
        );
    }
}
