//! Which endpoint an app connects to (docs/app-protocol.md, "Workers"): its
//! paired server, and, when that is a coordinator that stops answering, one
//! of its workers directly, with the same token. Both apps keep one
//! [`Endpoints`] and tell it what each connection did; it says where to
//! connect, when to try the coordinator again, and which endpoint serves now.
//!
//! - A pairing whose server never named `workers` (an ordinary worker) never
//!   leaves it; once named, an empty list keeps them.
//! - A server naming `self_worker` ([`Endpoints::serving`]) is a worker: the
//!   app never leaves it, and every other worker's chat is read-only there.
//!   Only the coordinator's list says which workers have an endpoint: one it
//!   lists without is not tried any more, and a worker's list neither takes
//!   the coordinator's endpoints away nor names any.
//! - Once the coordinator has not answered for [`Timers::fallback_ms`], the
//!   app connects to a worker: the one that served last, else each in the
//!   list's order until one answers. A move takes a fresh snapshot.
//! - While direct, the coordinator is tried every [`Timers::retry_ms`]; once
//!   it answers, the app moves back.
//! - Time the app spent away (suspended in the background, a hidden tab) is
//!   no silence: back, it tries the coordinator first ([`Endpoints::resumed`]).
//!
//! Every call takes the time as `now_ms`, so tests drive its timers.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::WorkerState;

/// A worker of the coordinator, as `welcome`, `snapshot`, and `workers` name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worker {
    pub id: String,
    pub name: String,
    /// Its app endpoint; one without is never fallen back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the coordinator hears it.
    pub state: WorkerState,
}

/// How long the coordinator may be silent before a worker serves, and how
/// often it is tried again while one does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timers {
    pub fallback_ms: i64,
    pub retry_ms: i64,
}

impl Default for Timers {
    fn default() -> Self {
        Self {
            fallback_ms: 10_000,
            retry_ms: 30_000,
        }
    }
}

/// Where the app connects now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    pub url: String,
    /// The worker connected directly; `None` for the paired server.
    pub worker: Option<Worker>,
    /// Another endpoint than the last connection's: take a fresh snapshot.
    pub fresh: bool,
}

/// What an app keeps of its endpoints between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    coordinator: String,
    /// The workers, each with its endpoint in the coordinator's last list.
    #[serde(default)]
    listed: Vec<Worker>,
    #[serde(default)]
    last_worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paired_worker: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Endpoints {
    coordinator: String,
    workers: Vec<Worker>,
    /// The paired server's `self_worker`: a worker's pairing, which never
    /// falls back.
    paired_worker: Option<String>,
    timers: Timers,
    /// The worker connected directly, by id; `None`: the coordinator.
    current: Option<String>,
    /// The worker that served last.
    last_worker: Option<String>,
    /// Since when the coordinator has not answered.
    down_since: Option<i64>,
    /// Workers that failed in this round of trying them.
    failed: Vec<String>,
    /// When the coordinator is tried again, while direct.
    retry_at: Option<i64>,
    /// The endpoint the last connection went to, to tell a move.
    connected_to: Option<Option<String>>,
}

impl Endpoints {
    /// The endpoints of a pairing with `coordinator`, the server's URL.
    pub fn new(coordinator: &str, timers: Timers) -> Self {
        Self {
            coordinator: coordinator.to_owned(),
            workers: Vec::new(),
            paired_worker: None,
            timers,
            current: None,
            last_worker: None,
            down_since: None,
            failed: Vec::new(),
            retry_at: None,
            connected_to: None,
        }
    }

    fn worker(&self, id: &str) -> Option<&Worker> {
        self.workers.iter().find(|worker| worker.id == id)
    }

    /// The workers a `welcome`, `snapshot`, or `workers` event named. An empty list keeps the
    /// one known: a worker names none, and a coordinator names none only while
    /// its app cannot read them, as just after it restarts, when it may also
    /// not answer at all and a worker must still serve. A pairing that never
    /// named any is an ordinary worker's.
    pub fn workers(&mut self, workers: Vec<Worker>) {
        if workers.is_empty() {
            return;
        }
        // By the connection it came on: a worker's list names no endpoints,
        // so those the coordinator gave stay, and no other is taken.
        let direct = matches!(self.connected_to, Some(Some(_)));
        let workers = workers
            .into_iter()
            .map(|mut worker| {
                if direct || self.paired_worker.is_some() {
                    worker.url = self.worker(&worker.id).and_then(|known| known.url.clone());
                }
                worker
            })
            .collect();
        self.workers = workers;
        if let Some(id) = &self.current
            && self.worker(id).is_none()
        {
            self.current = None;
        }
        if self
            .last_worker
            .as_ref()
            .is_some_and(|id| self.worker(id).is_none())
        {
            self.last_worker = None;
        }
    }

    /// The `self_worker` a `welcome` or `snapshot` named, absent for none. The
    /// paired server's makes the pairing a worker's; a direct worker's own is
    /// the one the app is direct to. A pairing whose worker names none any
    /// more left its coordinator: its workers go.
    pub fn serving(&mut self, self_worker: Option<&str>) {
        if self.current.is_some() {
            return;
        }
        match self_worker {
            Some(id) => self.paired_worker = Some(id.to_owned()),
            None if self.paired_worker.take().is_some() => {
                self.workers.clear();
                self.last_worker = None;
            }
            None => {}
        }
    }

    /// Where to connect now.
    pub fn target(&mut self, now_ms: i64) -> Target {
        if self.current.is_none()
            && self.paired_worker.is_none()
            && !self.workers.is_empty()
            && self
                .down_since
                .is_some_and(|since| now_ms - since >= self.timers.fallback_ms)
        {
            self.current = self.next_worker();
            if self.current.is_some() {
                self.retry_at = Some(now_ms + self.timers.retry_ms);
            }
        }
        let worker = self
            .current
            .as_ref()
            .and_then(|id| self.worker(id))
            .cloned();
        let url = worker
            .as_ref()
            .and_then(|worker| worker.url.clone())
            .unwrap_or_else(|| self.coordinator.clone());
        let to = self.current.clone();
        let fresh = self.connected_to.as_ref().is_some_and(|last| *last != to);
        self.connected_to = Some(to);
        Target { url, worker, fresh }
    }

    /// The worker to try next: the one that served last, else the first in
    /// the list's order not yet failed this round; only one with an app endpoint.
    fn next_worker(&self) -> Option<String> {
        let open = |id: &String| {
            !self.failed.contains(id) && self.worker(id).is_some_and(|worker| worker.url.is_some())
        };
        self.last_worker.clone().filter(open).or_else(|| {
            self.workers
                .iter()
                .map(|worker| worker.id.clone())
                .find(open)
        })
    }

    /// The current endpoint welcomed the app.
    pub fn answered(&mut self, now_ms: i64) {
        match &self.current {
            None => {
                self.down_since = None;
                self.failed.clear();
                self.retry_at = None;
            }
            Some(id) => {
                self.last_worker = Some(id.clone());
                self.failed.clear();
                self.retry_at.get_or_insert(now_ms + self.timers.retry_ms);
            }
        }
    }

    /// The current endpoint's connection failed or ended. A worker that
    /// fails makes way for the next; once each has, the coordinator is tried
    /// again, and then the workers anew.
    pub fn failed(&mut self, now_ms: i64) {
        match self.current.take() {
            None => {
                self.down_since.get_or_insert(now_ms);
                // A whole round failed: the next fallback tries them all again.
                if self.next_worker().is_none() {
                    self.failed.clear();
                }
            }
            Some(id) => {
                if !self.failed.contains(&id) {
                    self.failed.push(id);
                }
                self.current = self.next_worker();
                if self.current.is_none() {
                    self.retry_at = None;
                }
            }
        }
    }

    /// While direct, the coordinator's URL once it is due to be tried again.
    pub fn retry_due(&mut self, now_ms: i64) -> Option<String> {
        let due = self.current.is_some() && self.retry_at.is_some_and(|at| now_ms >= at);
        if !due {
            return None;
        }
        self.retry_at = Some(now_ms + self.timers.retry_ms);
        Some(self.coordinator.clone())
    }

    /// The app is back from away, as suspended in the background: the
    /// coordinator was not tried meanwhile, so its silence starts over, and,
    /// while direct, it is tried again at once.
    pub fn resumed(&mut self, now_ms: i64) {
        if self.current.is_some() {
            self.retry_at = Some(now_ms);
        } else {
            self.down_since = None;
            self.failed.clear();
        }
    }

    /// A retry found the coordinator answering: the app moves back to it.
    pub fn coordinator_answered(&mut self) {
        self.current = None;
        self.down_since = None;
        self.failed.clear();
        self.retry_at = None;
    }

    /// The worker serving directly, if any: what the app shows as "direct to NAME".
    pub fn direct(&self) -> Option<Worker> {
        self.current
            .as_ref()
            .and_then(|id| self.worker(id))
            .cloned()
    }

    pub fn coordinator(&self) -> &str {
        &self.coordinator
    }

    /// Whether a chat on `worker` (its `worker` id) is out of reach, and
    /// read-only (docs/app-protocol.md, "Workers"): while the app is on a
    /// worker, direct or paired with it, any other's, since only the
    /// coordinator relays to it; on the coordinator, one whose state reads
    /// unreachable.
    pub fn worker_unreachable(&self, worker: Option<&str>) -> bool {
        let Some(worker) = worker else {
            return false;
        };
        match self.current.as_ref().or(self.paired_worker.as_ref()) {
            Some(serving) => worker != serving,
            None => self
                .worker(worker)
                .is_some_and(|known| known.state == WorkerState::Unreachable),
        }
    }

    /// The note in an out-of-reach chat's composer's place, naming its worker.
    pub fn unreachable_note(&self, name: &str) -> String {
        if self.current.is_none() && self.paired_worker.is_some() {
            format!("{name} can't be reached from here, so this chat is read-only.")
        } else {
            worker_unreachable_note(name, self.current.is_some())
        }
    }

    /// Whether the paired server is a coordinator with workers to fall back to.
    pub fn has_workers(&self) -> bool {
        !self.workers.is_empty() && self.paired_worker.is_none()
    }

    /// The worker the app is paired with, when that is a worker's pairing.
    pub fn paired_worker(&self) -> Option<&str> {
        self.paired_worker.as_deref()
    }

    /// What to keep between runs, in JSON.
    pub fn save(&self) -> String {
        serde_json::to_string(&Saved {
            coordinator: self.coordinator.clone(),
            listed: self.workers.clone(),
            last_worker: self.last_worker.clone(),
            paired_worker: self.paired_worker.clone(),
        })
        .unwrap_or_default()
    }

    /// Restores what [`Self::save`] kept for this coordinator; false when
    /// it was another's, or unreadable.
    pub fn load(&mut self, json: &str) -> bool {
        let Ok(saved) = serde_json::from_str::<Saved>(json) else {
            return false;
        };
        if saved.coordinator != self.coordinator {
            return false;
        }
        self.workers = saved.listed;
        self.paired_worker = saved.paired_worker;
        self.last_worker = saved
            .last_worker
            .filter(|id| self.workers.iter().any(|worker| worker.id == *id));
        true
    }
}

/// How long an app waits before it connects again: 0.5 s, then 1, 2, 4, 8,
/// 15, and 30 s from then on, each times a jitter the app picks (0.8 to 1.2),
/// until a connection is welcomed and [`Backoff::reset`] starts it over.
#[derive(Clone, Debug, Default)]
pub struct Backoff {
    attempt: usize,
}

impl Backoff {
    pub const STEPS: [f64; 7] = [0.5, 1.0, 2.0, 4.0, 8.0, 15.0, 30.0];

    /// The next wait, in seconds.
    pub fn next(&mut self, jitter: f64) -> f64 {
        let step = Self::STEPS[self.attempt.min(Self::STEPS.len() - 1)];
        self.attempt += 1;
        step * jitter
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

/// The chat's note in the composer's place while its worker is out of reach:
/// `direct`, because the app is direct to another worker; else, because the
/// coordinator does not hear that worker.
#[cfg_attr(feature = "ffi", uniffi::export(name = "worker_unreachable_note"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerUnreachableNote))]
pub fn worker_unreachable_note(name: &str, direct: bool) -> String {
    if direct {
        format!(
            "{name} can't be reached while the coordinator is down. What shows is the last it sent; send again once it's back."
        )
    } else {
        format!(
            "{name} isn't linked to the coordinator. What shows is the last it sent; send again once it's back."
        )
    }
}

/// The same while its sandbox `name` is not running, which the chat's strip
/// says: the worker's `reason` in a sentence, then what that means here.
#[cfg_attr(feature = "ffi", uniffi::export(name = "sandbox_down_note"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sandboxDownNote))]
pub fn sandbox_down_note(name: &str, state: &str, reason: Option<String>) -> String {
    let why = reason.map(|reason| sentence(&reason)).unwrap_or_default();
    // One that doesn't answer may well be running.
    let back = match crate::place::sandbox_state(state) {
        vendetta_app_wire::SandboxState::Unreachable => "answers",
        _ => "runs",
    };
    format!("{why} This chat is read-only until {name} {back} again.")
        .trim_start()
        .to_owned()
}

/// The worker's `text` with a stop last. It begins as the worker wrote it: often
/// with a host's name.
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    let stopped = text.is_empty() || text.ends_with(['.', '!', '?', '\u{2026}']);
    format!("{text}{}", if stopped { "" } else { "." })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unreachable_note_names_the_worker_and_why() {
        assert_eq!(
            worker_unreachable_note("box", true),
            "box can't be reached while the coordinator is down. What shows is the last it sent; send again once it's back."
        );
        assert_eq!(
            worker_unreachable_note("box", false),
            "box isn't linked to the coordinator. What shows is the last it sent; send again once it's back."
        );
        assert_eq!(
            sandbox_down_note("groceries", "updating", None),
            "This chat is read-only until groceries runs again."
        );
        assert_eq!(
            sandbox_down_note(
                "groceries",
                "unavailable",
                Some("groceries ran out of its 8 GB of memory".into())
            ),
            "groceries ran out of its 8 GB of memory. This chat is read-only until groceries runs again."
        );
        assert_eq!(
            sandbox_down_note(
                "groceries",
                "unreachable",
                Some("lab doesn't answer".into())
            ),
            "lab doesn't answer. This chat is read-only until groceries answers again."
        );
    }

    #[test]
    fn backoff_doubles_to_half_a_minute_and_starts_over() {
        let mut backoff = Backoff::default();
        let waits: Vec<f64> = (0..9).map(|_| backoff.next(1.0)).collect();
        assert_eq!(waits, [0.5, 1.0, 2.0, 4.0, 8.0, 15.0, 30.0, 30.0, 30.0]);
        assert_eq!(backoff.next(0.8), 24.0);
        backoff.reset();
        assert_eq!(backoff.next(1.2), 0.6);
    }

    fn workers() -> Vec<Worker> {
        ["a", "b"]
            .iter()
            .map(|name| Worker {
                id: format!("{name}{name}"),
                name: (*name).into(),
                url: Some(format!("wss://{name}/v1")),
                state: WorkerState::Linked,
            })
            .collect()
    }

    #[test]
    fn a_coordinator_naming_no_workers_keeps_the_known_ones() {
        let mut endpoints = Endpoints::new("wss://c/v1", Timers::default());
        endpoints.workers(workers());
        endpoints.answered(0);
        // Just restarted, its app could not read them yet.
        endpoints.workers(Vec::new());
        assert!(endpoints.has_workers());
        endpoints.failed(1_000);
        assert_eq!(endpoints.target(11_000).url, "wss://a/v1");
    }

    #[test]
    fn endpoints_saved_as_workers_are_not_tried() {
        let mut endpoints = Endpoints::new("wss://c/v1", Timers::default());
        let saved = serde_json::json!({"coordinator": "wss://c/v1", "workers": workers()});
        assert!(endpoints.load(&saved.to_string()));
        endpoints.failed(0);
        assert_eq!(endpoints.target(11_000).url, "wss://c/v1");
    }

    #[test]
    fn a_worker_serves_once_the_coordinator_is_silent_long_enough() {
        let mut endpoints = Endpoints::new("wss://c/v1", Timers::default());
        endpoints.workers(workers());
        assert_eq!(endpoints.target(0).url, "wss://c/v1");
        endpoints.answered(0);
        endpoints.failed(1_000);
        assert_eq!(endpoints.target(5_000).url, "wss://c/v1");
        let target = endpoints.target(11_000);
        assert_eq!(target.url, "wss://a/v1");
        assert!(target.fresh);
        assert_eq!(endpoints.direct().unwrap().name, "a");
    }
}

/// For the web client: `Endpoints` with JSON in and out, times as JS numbers.
#[cfg(feature = "wasm")]
mod web {
    use super::{Endpoints, Timers, Worker};
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(js_name = Endpoints)]
    pub struct WebEndpoints(Endpoints);

    #[wasm_bindgen(js_class = Endpoints)]
    impl WebEndpoints {
        #[wasm_bindgen(constructor)]
        pub fn new(coordinator: &str, fallback_ms: f64, retry_ms: f64) -> WebEndpoints {
            WebEndpoints(Endpoints::new(
                coordinator,
                Timers {
                    fallback_ms: fallback_ms as i64,
                    retry_ms: retry_ms as i64,
                },
            ))
        }

        /// `workers` as `welcome` and `snapshot` carry it, in JSON.
        pub fn workers(&mut self, json: &str) {
            let workers: Vec<Worker> = serde_json::from_str(json).unwrap_or_default();
            self.0.workers(workers);
        }

        /// `{url, worker: {id, name, url?, state} | null, fresh}`.
        pub fn target(&mut self, now_ms: f64) -> String {
            serde_json::to_string(&self.0.target(now_ms as i64)).unwrap_or_default()
        }

        pub fn answered(&mut self, now_ms: f64) {
            self.0.answered(now_ms as i64);
        }

        pub fn failed(&mut self, now_ms: f64) {
            self.0.failed(now_ms as i64);
        }

        #[wasm_bindgen(js_name = retryDue)]
        pub fn retry_due(&mut self, now_ms: f64) -> Option<String> {
            self.0.retry_due(now_ms as i64)
        }

        #[wasm_bindgen(js_name = coordinatorAnswered)]
        pub fn coordinator_answered(&mut self) {
            self.0.coordinator_answered();
        }

        /// The app is back from away: the coordinator is tried first.
        pub fn resumed(&mut self, now_ms: f64) {
            self.0.resumed(now_ms as i64);
        }

        /// The worker serving directly, `{id, name, url?, state}` or `null`, in JSON.
        pub fn direct(&self) -> String {
            serde_json::to_string(&self.0.direct()).unwrap_or_default()
        }

        #[wasm_bindgen(js_name = hasWorkers)]
        pub fn has_workers(&self) -> bool {
            self.0.has_workers()
        }

        /// Whether a chat on `worker` (its `worker` id) is out of reach.
        #[wasm_bindgen(js_name = workerUnreachable)]
        pub fn worker_unreachable(&self, worker: Option<String>) -> bool {
            self.0.worker_unreachable(worker.as_deref())
        }

        /// `self_worker` as `welcome` and `snapshot` carry it.
        pub fn serving(&mut self, self_worker: Option<String>) {
            self.0.serving(self_worker.as_deref());
        }

        /// The note in an out-of-reach chat's composer's place.
        #[wasm_bindgen(js_name = unreachableNote)]
        pub fn unreachable_note(&self, name: &str) -> String {
            self.0.unreachable_note(name)
        }

        /// The worker the app is paired with, on a worker's pairing.
        #[wasm_bindgen(js_name = pairedWorker)]
        pub fn paired_worker(&self) -> Option<String> {
            self.0.paired_worker().map(str::to_owned)
        }

        pub fn save(&self) -> String {
            self.0.save()
        }

        pub fn load(&mut self, json: &str) -> bool {
            self.0.load(json)
        }
    }
}

/// For the iOS kit, through UniFFI: one `KitEndpoints` the app owns.
#[cfg(feature = "ffi")]
mod ffi {
    use super::{Endpoints, Timers, Worker, WorkerState};
    use std::sync::{Arc, Mutex};

    #[derive(uniffi::Record)]
    pub struct KitWorker {
        pub id: String,
        pub name: String,
        /// Its app endpoint; nil for one never fallen back to.
        pub url: Option<String>,
        /// Whether the coordinator hears it.
        pub linked: bool,
    }

    impl From<Worker> for KitWorker {
        fn from(worker: Worker) -> Self {
            Self {
                id: worker.id,
                name: worker.name,
                url: worker.url,
                linked: worker.state == WorkerState::Linked,
            }
        }
    }

    #[derive(uniffi::Record)]
    pub struct KitTarget {
        pub url: String,
        /// The worker connected directly; nil for the paired server.
        pub worker: Option<KitWorker>,
        /// Another endpoint than the last connection's: take a fresh snapshot.
        pub fresh: bool,
    }

    #[derive(uniffi::Object)]
    pub struct KitEndpoints(Mutex<Endpoints>);

    impl KitEndpoints {
        fn with<T>(&self, f: impl FnOnce(&mut Endpoints) -> T) -> T {
            f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }

    #[uniffi::export]
    impl KitEndpoints {
        #[uniffi::constructor]
        pub fn new(coordinator: String, fallback_ms: i64, retry_ms: i64) -> Arc<KitEndpoints> {
            Arc::new(KitEndpoints(Mutex::new(Endpoints::new(
                &coordinator,
                Timers {
                    fallback_ms,
                    retry_ms,
                },
            ))))
        }

        /// The workers a `welcome`, `snapshot`, or `workers` event named.
        pub fn workers(&self, workers: Vec<KitWorker>) {
            let workers = workers
                .into_iter()
                .map(|worker| Worker {
                    id: worker.id,
                    name: worker.name,
                    url: worker.url,
                    state: if worker.linked {
                        WorkerState::Linked
                    } else {
                        WorkerState::Unreachable
                    },
                })
                .collect();
            self.with(|endpoints| endpoints.workers(workers));
        }

        /// Where to connect now.
        pub fn target(&self, now_ms: i64) -> KitTarget {
            let target = self.with(|endpoints| endpoints.target(now_ms));
            KitTarget {
                url: target.url,
                worker: target.worker.map(Into::into),
                fresh: target.fresh,
            }
        }

        pub fn answered(&self, now_ms: i64) {
            self.with(|endpoints| endpoints.answered(now_ms));
        }

        pub fn failed(&self, now_ms: i64) {
            self.with(|endpoints| endpoints.failed(now_ms));
        }

        /// While direct, the coordinator's URL once it is due to be tried again.
        pub fn retry_due(&self, now_ms: i64) -> Option<String> {
            self.with(|endpoints| endpoints.retry_due(now_ms))
        }

        pub fn coordinator_answered(&self) {
            self.with(Endpoints::coordinator_answered);
        }

        /// The app is back from away: the coordinator is tried first.
        pub fn resumed(&self, now_ms: i64) {
            self.with(|endpoints| endpoints.resumed(now_ms));
        }

        /// The worker serving directly, for "direct to NAME".
        pub fn direct(&self) -> Option<KitWorker> {
            self.with(|endpoints| endpoints.direct()).map(Into::into)
        }

        /// Whether the paired server is a coordinator with workers to fall back to.
        pub fn has_workers(&self) -> bool {
            self.with(|endpoints| endpoints.has_workers())
        }

        /// Whether a chat on `worker` (its `worker` id) is out of reach.
        pub fn worker_unreachable(&self, worker: Option<String>) -> bool {
            self.with(|endpoints| endpoints.worker_unreachable(worker.as_deref()))
        }

        /// `self_worker` as `welcome` and `snapshot` carry it.
        pub fn serving(&self, self_worker: Option<String>) {
            self.with(|endpoints| endpoints.serving(self_worker.as_deref()));
        }

        /// The note in an out-of-reach chat's composer's place.
        pub fn unreachable_note(&self, name: String) -> String {
            self.with(|endpoints| endpoints.unreachable_note(&name))
        }

        /// The worker the app is paired with, on a worker's pairing.
        pub fn paired_worker(&self) -> Option<String> {
            self.with(|endpoints| endpoints.paired_worker().map(str::to_owned))
        }

        pub fn save(&self) -> String {
            self.with(|endpoints| endpoints.save())
        }

        pub fn load(&self, json: String) -> bool {
            self.with(|endpoints| endpoints.load(&json))
        }
    }
}
