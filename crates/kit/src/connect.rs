//! What the server an app is connected to says of its workers
//! (docs/app-protocol.md, "Workers"): whether it is a coordinator or one of
//! them, and which are out of reach. An app stays on that server until its
//! owner chooses another; nothing here moves it.
//!
//! - An empty list keeps the workers known: a coordinator names none just
//!   after it restarts, while its app cannot read them.
//! - A server naming `self_worker` ([`Endpoints::serving`]) is a worker, which
//!   passes on what is sent to another worker's chat.
//! - Until a connection was answered or failed since the app started or was
//!   back ([`Endpoints::resumed`]), a list that reads every worker unlinked
//!   puts none out of reach: a worker cut off from the coordinator, or a
//!   coordinator just started, said it.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::WorkerState;

/// A worker of the coordinator, as `welcome`, `snapshot`, and `workers` name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worker {
    pub id: String,
    pub name: String,
    /// Its app endpoint; one without can't be chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the coordinator hears it.
    pub state: WorkerState,
    /// Its Vendetta is older than the coordinator's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_update: bool,
}

/// What an app keeps of its server's workers between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    /// The server that said it.
    #[serde(default)]
    coordinator: String,
    #[serde(default)]
    listed: Vec<Worker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paired_worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    coordinator_web: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoints {
    server: String,
    workers: Vec<Worker>,
    /// The server's `self_worker`, when it is a worker.
    paired_worker: Option<String>,
    /// The web app's address at that worker's coordinator.
    coordinator_web: Option<String>,
    /// A connection was answered or failed since the app started or was back.
    settled: bool,
}

impl Endpoints {
    /// What `server`, by its URL, says; nothing yet.
    pub fn new(server: &str) -> Self {
        Self {
            server: server.to_owned(),
            workers: Vec::new(),
            paired_worker: None,
            coordinator_web: None,
            settled: false,
        }
    }

    fn worker(&self, id: &str) -> Option<&Worker> {
        self.workers.iter().find(|worker| worker.id == id)
    }

    /// The workers a `welcome`, `snapshot`, or `workers` event named; an empty
    /// list keeps those known.
    pub fn workers(&mut self, workers: Vec<Worker>) {
        if !workers.is_empty() {
            self.workers = workers;
            self.settled = true;
        }
    }

    /// The `self_worker` and `coordinator_web` a `welcome` or `snapshot` named,
    /// absent for none. A worker that names none any more left its
    /// coordinator: its workers go.
    pub fn serving(&mut self, self_worker: Option<&str>, coordinator_web: Option<&str>) {
        if self_worker.is_none() && self.paired_worker.is_some() {
            self.workers.clear();
        }
        self.paired_worker = self_worker.map(str::to_owned);
        self.coordinator_web = coordinator_web.map(str::to_owned);
    }

    /// A connection was answered or failed: what the list says holds.
    pub fn tried(&mut self) {
        self.settled = true;
    }

    /// The app is back from away, as suspended in the background, or has a
    /// network again: what the list says may be old.
    pub fn resumed(&mut self) {
        self.settled = false;
    }

    fn unlinked(&self, worker: &str) -> bool {
        let linked = |known: &Worker| known.state == WorkerState::Linked;
        self.worker(worker).is_some_and(|known| !linked(known))
            && (self.settled || self.workers.iter().any(linked))
    }

    /// Whether a chat on `worker` (its `worker` id) is out of reach, and
    /// read-only (docs/app-protocol.md, "Workers"): its state reads
    /// unreachable, and it is not the worker the app is connected to.
    pub fn worker_unreachable(&self, worker: Option<&str>) -> bool {
        worker.is_some_and(|worker| self.paired_worker() != Some(worker) && self.unlinked(worker))
    }

    /// The note in an out-of-reach chat's composer's place, naming its worker,
    /// and the one the app is connected to while that has no link to the
    /// coordinator, by which it reaches every other.
    pub fn unreachable_note(&self, name: &str) -> String {
        let mut old = self.workers.iter().filter(|worker| worker.needs_update);
        if old.any(|worker| worker.name == name) {
            return format!(
                "{name} needs the update: its Vendetta is older than the coordinator's. What shows is the last it sent; send again once it's updated."
            );
        }
        let cut_off = self
            .paired_worker()
            .filter(|serving| self.unlinked(serving))
            .and_then(|serving| self.worker(serving));
        worker_unreachable_note(name, cut_off.map(|worker| worker.name.clone()))
    }

    /// What to say of a chat not listed while the server is a worker, which
    /// lists its own agents' chats alone: where the others are. True of a chat
    /// that was deleted too, as an app can't tell the two apart.
    pub fn elsewhere_note(&self) -> Option<String> {
        let paired = self.paired_worker()?;
        let name = (self.worker(paired)).map_or("this computer", |worker| &worker.name);
        let at = match &self.coordinator_web {
            Some(web) => format!(": {web}"),
            None => ".".to_owned(),
        };
        Some(format!(
            "This app is connected to {name} alone. Chats with agents on other computers are on the coordinator{at}"
        ))
    }

    /// Whether the server is a coordinator with workers.
    pub fn has_workers(&self) -> bool {
        !self.workers.is_empty() && self.paired_worker.is_none()
    }

    /// The worker the server is; none for a coordinator, or one without.
    pub fn paired_worker(&self) -> Option<&str> {
        self.paired_worker.as_deref()
    }

    /// What to keep between runs, in JSON.
    pub fn save(&self) -> String {
        serde_json::to_string(&Saved {
            coordinator: self.server.clone(),
            listed: self.workers.clone(),
            paired_worker: self.paired_worker.clone(),
            coordinator_web: self.coordinator_web.clone(),
        })
        .unwrap_or_default()
    }

    /// Restores what [`Self::save`] kept for this server; false when it was
    /// another's, or unreadable.
    pub fn load(&mut self, json: &str) -> bool {
        let Ok(saved) = serde_json::from_str::<Saved>(json) else {
            return false;
        };
        if saved.coordinator != self.server {
            return false;
        }
        self.workers = saved.listed;
        self.paired_worker = saved.paired_worker;
        self.coordinator_web = saved.coordinator_web;
        self.settled = false;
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
/// because `cut_off`, the worker the app is connected to, has no link to the
/// coordinator, whatever ended it; else, because the chat's own has none.
#[cfg_attr(feature = "ffi", uniffi::export(name = "worker_unreachable_note"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerUnreachableNote))]
pub fn worker_unreachable_note(name: &str, cut_off: Option<String>) -> String {
    match cut_off {
        Some(serving) => format!(
            "{name} can't be reached: {serving} isn't linked to the coordinator. What shows is the last {name} sent; send again once {serving} is linked."
        ),
        None => format!(
            "{name} isn't linked to the coordinator. What shows is the last it sent; send again once it's back."
        ),
    }
}

/// The same while its sandbox `name` is down: why it is, the chat's strip says.
#[cfg_attr(feature = "ffi", uniffi::export(name = "sandbox_down_note"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sandboxDownNote))]
pub fn sandbox_down_note(name: &str) -> String {
    format!("This chat is read-only until {name} runs again.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unreachable_note_names_the_worker_and_why() {
        assert_eq!(
            worker_unreachable_note("box", Some("desk".into())),
            "box can't be reached: desk isn't linked to the coordinator. What shows is the last box sent; send again once desk is linked."
        );
        assert_eq!(
            worker_unreachable_note("box", None),
            "box isn't linked to the coordinator. What shows is the last it sent; send again once it's back."
        );
        assert_eq!(
            sandbox_down_note("groceries"),
            "This chat is read-only until groceries runs again."
        );
    }

    #[test]
    fn a_workers_pairing_says_where_the_other_computers_chats_are() {
        let mut endpoints = Endpoints::new("wss://desk.example/v1");
        assert_eq!(endpoints.elsewhere_note(), None);
        endpoints.workers(vec![Worker {
            id: "w1".into(),
            name: "desk".into(),
            url: None,
            state: WorkerState::Linked,
            needs_update: false,
        }]);
        assert_eq!(endpoints.elsewhere_note(), None, "a coordinator shows all");
        endpoints.serving(Some("w1"), None);
        assert_eq!(
            endpoints.elsewhere_note().unwrap(),
            "This app is connected to desk alone. Chats with agents on other computers are on the coordinator."
        );
        endpoints.serving(Some("w1"), Some("https://web.example"));
        let said = "This app is connected to desk alone. Chats with agents on other computers are on the coordinator: https://web.example";
        assert_eq!(endpoints.elsewhere_note().unwrap(), said);
        // Known from the start of the next run, before the server answers.
        let mut next = Endpoints::new("wss://desk.example/v1");
        assert!(next.load(&endpoints.save()));
        assert_eq!(next.elsewhere_note().unwrap(), said);
        next.serving(None, None);
        assert_eq!(next.elsewhere_note(), None);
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
}

/// For the web client: `Endpoints` with JSON in and out.
#[cfg(feature = "wasm")]
mod web {
    use super::{Endpoints, Worker};
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(js_name = Endpoints)]
    pub struct WebEndpoints(Endpoints);

    #[wasm_bindgen(js_class = Endpoints)]
    impl WebEndpoints {
        #[wasm_bindgen(constructor)]
        pub fn new(server: &str) -> WebEndpoints {
            WebEndpoints(Endpoints::new(server))
        }

        /// `workers` as `welcome` and `snapshot` carry it, in JSON.
        pub fn workers(&mut self, json: &str) {
            let workers: Vec<Worker> = serde_json::from_str(json).unwrap_or_default();
            self.0.workers(workers);
        }

        /// A connection was answered or failed.
        pub fn tried(&mut self) {
            self.0.tried();
        }

        /// The app is back from away.
        pub fn resumed(&mut self) {
            self.0.resumed();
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

        /// `self_worker` and `coordinator_web` as `welcome` and `snapshot` carry them.
        pub fn serving(&mut self, self_worker: Option<String>, coordinator_web: Option<String>) {
            self.0
                .serving(self_worker.as_deref(), coordinator_web.as_deref());
        }

        /// What to say of a chat not listed on a worker's pairing.
        #[wasm_bindgen(js_name = elsewhereNote)]
        pub fn elsewhere_note(&self) -> Option<String> {
            self.0.elsewhere_note()
        }

        /// The note in an out-of-reach chat's composer's place.
        #[wasm_bindgen(js_name = unreachableNote)]
        pub fn unreachable_note(&self, name: &str) -> String {
            self.0.unreachable_note(name)
        }

        /// The worker the server is.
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
    use super::{Endpoints, Worker, WorkerState};
    use std::sync::{Arc, Mutex};

    #[derive(uniffi::Record)]
    pub struct KitWorker {
        pub id: String,
        pub name: String,
        /// Its app endpoint; nil for one that can't be chosen.
        pub url: Option<String>,
        /// Whether the coordinator hears it.
        pub linked: bool,
        /// Its Vendetta is older than the coordinator's.
        pub needs_update: bool,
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
        pub fn new(server: String) -> Arc<KitEndpoints> {
            Arc::new(KitEndpoints(Mutex::new(Endpoints::new(&server))))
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
                    needs_update: worker.needs_update,
                })
                .collect();
            self.with(|endpoints| endpoints.workers(workers));
        }

        /// A connection was answered or failed.
        pub fn tried(&self) {
            self.with(Endpoints::tried);
        }

        /// The app is back from away.
        pub fn resumed(&self) {
            self.with(Endpoints::resumed);
        }

        /// Whether the server is a coordinator with workers.
        pub fn has_workers(&self) -> bool {
            self.with(|endpoints| endpoints.has_workers())
        }

        /// Whether a chat on `worker` (its `worker` id) is out of reach.
        pub fn worker_unreachable(&self, worker: Option<String>) -> bool {
            self.with(|endpoints| endpoints.worker_unreachable(worker.as_deref()))
        }

        /// `self_worker` and `coordinator_web` as `welcome` and `snapshot` carry them.
        pub fn serving(&self, self_worker: Option<String>, coordinator_web: Option<String>) {
            self.with(|endpoints| {
                endpoints.serving(self_worker.as_deref(), coordinator_web.as_deref());
            });
        }

        /// What to say of a chat not listed on a worker's pairing.
        pub fn elsewhere_note(&self) -> Option<String> {
            self.with(|endpoints| endpoints.elsewhere_note())
        }

        /// The note in an out-of-reach chat's composer's place.
        pub fn unreachable_note(&self, name: String) -> String {
            self.with(|endpoints| endpoints.unreachable_note(&name))
        }

        /// The worker the server is.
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
