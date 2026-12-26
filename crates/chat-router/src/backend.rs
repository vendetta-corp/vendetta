//! The router's only way to reach agents: the core's control socket. Every
//! safety rule (identity, guards, uncertainty) is enforced by the core; an
//! error after a mutation was written is uncertain and never replayed, but
//! for one re-ask under its request ID after a lost link, which the core
//! answers with the first result, having run it at most once.
use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;
use std::{
    sync::Arc,
    thread::ThreadId,
    time::{Duration, Instant},
};
use vendetta_media::Image;
use vendetta_protocol::rpc::agents::Gone;
use vendetta_protocol_rt::{Client, Heartbeat, deadline};

/// The longest a call holds the thread that makes it. The router's is one for
/// every chat and is watched ([`crate::run::ROUTER_WATCH`]), and a worker that
/// hangs would hold it for as long as each hop there waits.
pub(crate) const CALL: Duration = Duration::from_secs(60);
/// A read's: past what the worker gives another to answer it
/// (`vendetta_people::people::remote::READ`), so this one's reason is heard,
/// and the connection is free again for the next call.
pub(crate) const READ: Duration = Duration::from_secs(45);

#[cfg(any(test, feature = "testing"))]
pub(crate) type ControlScript = dyn FnMut(&str, Value) -> Result<Value> + Send;

#[derive(Clone)]
pub struct Backend {
    worker: Worker,
    /// The router's thread and its watch, beaten before each call it makes.
    watch: Option<(ThreadId, Arc<Heartbeat>)>,
}

#[derive(Clone)]
enum Worker {
    Client(Arc<Client>),
    #[cfg(any(test, feature = "testing"))]
    Script(Arc<Mutex<Box<ControlScript>>>),
}

impl Backend {
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn script(
        script: impl FnMut(&str, Value) -> Result<Value> + Send + 'static,
    ) -> Self {
        Self {
            worker: Worker::Script(Arc::new(Mutex::new(Box::new(script)))),
            watch: None,
        }
    }

    pub fn client(client: Arc<Client>) -> Self {
        Self {
            worker: Worker::Client(client),
            watch: None,
        }
    }

    /// Beats `heartbeat` before each call this thread makes from now on.
    pub(crate) fn watch(&mut self, heartbeat: Arc<Heartbeat>) {
        self.watch = Some((std::thread::current().id(), heartbeat));
    }

    /// Asks the worker, for as long as `name` may take ([`READ`], [`CALL`]):
    /// uncertain if no answer comes by then.
    pub(crate) fn call(&self, name: &str, args: Value) -> Result<Value> {
        let most = match super::router::is_observation(name) {
            true => READ,
            false => CALL,
        };
        self.call_within(name, args, most)
    }

    /// As [`Backend::call`], for `timeout` at most.
    pub(crate) fn call_within(&self, name: &str, args: Value, timeout: Duration) -> Result<Value> {
        if let Some((thread, heartbeat)) = &self.watch
            && *thread == std::thread::current().id()
        {
            heartbeat.beat();
        }
        crate::trace::timed(name, || {
            deadline::by(Instant::now() + timeout.min(CALL), || self.ask(name, args))
        })
    }

    fn ask(&self, name: &str, args: Value) -> Result<Value> {
        // Sent now, it would only keep the connection busy.
        anyhow::ensure!(
            deadline::left().is_none_or(|left| !left.is_zero()),
            "No time is left to ask for {name}"
        );
        let retried = vendetta_protocol_rt::RETRIED.contains(&name);
        match &self.worker {
            Worker::Client(client) if retried => client.call_once(name, args),
            Worker::Client(client) => client.call(name, args),
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(script) if retried => {
                vendetta_protocol_rt::ask_once(args, |args, _| (script.lock().unwrap())(name, args))
            }
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(script) => (script.lock().unwrap())(name, args),
        }
    }

    pub(crate) fn send_image(&self, id: &str, images: &[Image], text: &str) -> Result<Value> {
        self.call(
            "send_image",
            json!({
                "id":id,"text":text,"images":images.iter().map(|image|
                    json!({"mime_type":image.mime(),"data":STANDARD.encode(image.bytes())})
                ).collect::<Vec<_>>(),
            }),
        )
    }

    /// Runs `send_message` on a fresh control connection within `timeout`, so
    /// slow screen confirmation or a pane typing lock never blocks the router's
    /// main control connection, and a hung worker settles as uncertain.
    pub(crate) fn send_message(
        &self,
        expected_id: &str,
        conversation_key: &str,
        process_key: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<Value> {
        crate::trace::timed("send_message", || match &self.worker {
            Worker::Client(client) => {
                let Some(fresh) = client.open_sibling()? else {
                    let params = vendetta_protocol_rt::with_request_id(
                        json!({"id": expected_id, "text": text}),
                    )?;
                    return client.call_timeout("send_message", params, timeout);
                };
                let listed = fresh.call_timeout("list_agents", json!({}), timeout)?;
                let fresh_id = listed["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|agent| {
                        agent["conversation_key"] == conversation_key
                            && agent["process_key"] == process_key
                    })
                    .and_then(|agent| agent["id"].as_str())
                    .map(str::to_owned);
                let Some(fresh_id) = fresh_id else {
                    return Ok(json!({
                        "id": expected_id,
                        "submitted": false,
                        "rejected": true,
                        "reason": "unavailable",
                    }));
                };
                let params =
                    vendetta_protocol_rt::with_request_id(json!({"id": fresh_id, "text": text}))?;
                let mut receipt = fresh.call_timeout("send_message", params, timeout)?;
                if receipt["id"] == fresh_id {
                    receipt["id"] = json!(expected_id);
                }
                Ok(receipt)
            }
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(_) => {
                self.call("send_message", json!({"id": expected_id, "text": text}))
            }
        })
    }

    /// The control connection is gone; nothing more can be sent on it.
    pub(crate) fn closed(&self) -> bool {
        match &self.worker {
            Worker::Client(client) => client.closed(),
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(_) => false,
        }
    }

    /// Whether the core proves this exact process exited, and whether because
    /// its project was removed, and how its worker ended it. Any failure is
    /// "no proof".
    pub(crate) fn process_gone(&self, process_key: &str) -> Gone {
        self.call("process_gone", json!({"process_key": process_key}))
            .and_then(|reply| Ok(serde_json::from_value(reply)?))
            .unwrap_or_default()
    }

    /// Whether worker `id`'s conversations are in this side's listings now:
    /// the coordinator says, where it answers (its own app); else this
    /// worker's link does.
    pub(crate) fn reach(&self, id: &str) -> Reach {
        if let Ok(listed) = self.call("list_workers", json!({})) {
            let worker = listed["workers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|worker| worker["id"] == id);
            return match worker {
                Some(worker) if worker["state"] == "linked" => Reach::Linked,
                Some(worker) => Reach::Down(worker["name"].as_str().unwrap_or(id).to_owned()),
                None => Reach::Linked,
            };
        }
        match self.call("coordinator_status", json!({})) {
            Ok(reply) if reply["state"] == "linked" => Reach::Unknown,
            _ => Reach::CoordinatorDown,
        }
    }

    /// Whether the core proves nothing was ever saved of this conversation;
    /// none where it could not be asked.
    pub(crate) fn conversation_unsaved(&self, key: &str, process: &str) -> Option<bool> {
        self.call(
            "conversation_unsaved",
            json!({"conversation_key": key, "process_key": process}),
        )
        .ok()
        .and_then(|reply| reply["unsaved"].as_bool())
    }

    /// Whether the core proves the earlier process exited and the later one is
    /// its live replacement. Any failure is "no proof".
    pub(crate) fn process_replaced(&self, previous: &str, current: &str) -> bool {
        self.call(
            "process_replaced",
            json!({"previous":previous,"current":current}),
        )
        .ok()
        .and_then(|reply| reply["replaced"].as_bool())
        .unwrap_or(false)
    }
}

/// A call to the `tasks` service.
pub fn tasks_call(method: &str, args: Value) -> Value {
    json!({"service": vendetta_protocol::tasks::SERVICE, "method": method, "args": args})
}

/// Whether another worker's conversations reach this side now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// They do: what its listings lack is gone.
    Linked,
    /// That worker, by name, is not linked to the coordinator.
    Down(String),
    /// This worker is not linked: no other worker's reach it.
    CoordinatorDown,
    /// This worker is linked, but can't tell whether that one is.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However long the worker would take: the router's thread is watched, and
    /// several calls in a row each begin its watch anew.
    #[test]
    fn each_call_beats_the_routers_watch_and_ends_well_within_it() {
        let heartbeat = Arc::new(Heartbeat::new("router", Duration::from_secs(3600)));
        let watch = heartbeat.clone();
        let quiet = Duration::from_millis(20);
        let waited = move || {
            while watch.quiet() < quiet {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (told, beaten) = (heard.clone(), heartbeat.clone());
        let mut backend = Backend::script(move |name, _| {
            let left = deadline::left().expect("no limit");
            told.lock()
                .unwrap()
                .push((name.to_owned(), left, beaten.quiet() < quiet));
            Ok(json!({}))
        });
        backend.watch(heartbeat);
        waited();
        let _ = backend.call("read_agent_messages", json!({}));
        waited();
        let _ = backend.call("create_agent", json!({}));
        waited();
        let _ = backend.process_gone("process");
        waited();
        let _ = backend.call_within("agent_info", json!({}), Duration::from_secs(5));
        // With no time left, nothing is asked.
        let late = deadline::by(Instant::now(), || backend.call("overview", json!({})));
        assert!(late.is_err());
        // Another thread's call says nothing of the router's.
        waited();
        let elsewhere = backend.clone();
        std::thread::spawn(move || elsewhere.call("prompts", json!({})).map(drop))
            .join()
            .unwrap()
            .unwrap();
        let heard = heard.lock().unwrap();
        let limits = [
            ("read_agent_messages", READ, true),
            ("create_agent", CALL, true),
            ("process_gone", READ, true),
            ("agent_info", Duration::from_secs(5), true),
            ("prompts", READ, false),
        ];
        assert_eq!(heard.len(), limits.len());
        for ((name, left, beat), (called, limit, beats)) in heard.iter().zip(limits) {
            assert_eq!((name.as_str(), *beat), (called, beats));
            assert!(
                *left <= limit && *left + quiet * 50 > limit,
                "{name}: {left:?}"
            );
        }
        assert!(CALL + Duration::from_secs(30) <= crate::run::ROUTER_WATCH);
    }
}
