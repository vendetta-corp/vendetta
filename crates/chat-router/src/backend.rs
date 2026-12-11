//! The router's only way to reach agents: the core's control socket. Every
//! safety rule (identity, guards, uncertainty) is enforced by the core; an
//! error after a mutation was written is uncertain and never replayed, but
//! for one re-ask under its request ID after a lost link, which the core
//! answers with the first result, having run it at most once.
use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::sync::Arc;
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;
use vendetta_media::Image;
use vendetta_protocol::Client;

#[cfg(any(test, feature = "testing"))]
pub(crate) type ControlScript = dyn FnMut(&str, Value) -> Result<Value> + Send;

#[derive(Clone)]
pub enum Backend {
    Client(Arc<Client>),
    #[cfg(any(test, feature = "testing"))]
    Script(Arc<Mutex<Box<ControlScript>>>),
}

impl Backend {
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn script(
        script: impl FnMut(&str, Value) -> Result<Value> + Send + 'static,
    ) -> Self {
        Self::Script(Arc::new(Mutex::new(Box::new(script))))
    }

    pub(crate) fn call(&self, name: &str, args: Value) -> Result<Value> {
        crate::trace::timed(name, || self.call_untimed(name, args))
    }

    /// As [`Backend::call`], uncertain if no reply comes within `timeout`.
    pub(crate) fn call_within(
        &self,
        name: &str,
        args: Value,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        crate::trace::timed(name, || match self {
            Self::Client(client) => client.call_timeout(name, args, timeout),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) => (script.lock().unwrap())(name, args),
        })
    }

    fn call_untimed(&self, name: &str, args: Value) -> Result<Value> {
        let retried = vendetta_protocol::RETRIED.contains(&name);
        match self {
            Self::Client(client) if retried => client.call_once(name, args),
            Self::Client(client) => client.call(name, args),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) if retried => {
                vendetta_protocol::ask_once(args, |args, _| (script.lock().unwrap())(name, args))
            }
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) => (script.lock().unwrap())(name, args),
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

    /// The control connection is gone; nothing more can be sent on it.
    pub(crate) fn closed(&self) -> bool {
        match self {
            Self::Client(client) => client.closed(),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(_) => false,
        }
    }

    /// Whether the core proves this exact process exited, and whether because
    /// its project was removed. Any failure is "no proof".
    pub(crate) fn process_gone(&self, process_key: &str) -> (bool, bool) {
        self.call("process_gone", json!({"process_key": process_key}))
            .map(|reply| {
                (
                    reply["gone"].as_bool().unwrap_or(false),
                    reply["project_removed"].as_bool().unwrap_or(false),
                )
            })
            .unwrap_or((false, false))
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
