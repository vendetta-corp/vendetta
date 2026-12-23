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
    time::{Duration, Instant},
};
use vendetta_media::Image;
use vendetta_protocol_rt::Client;

#[cfg(any(test, feature = "testing"))]
pub(crate) type ControlScript = dyn FnMut(&str, Value) -> Result<Value> + Send;

/// Asks the worker for one thing, all the calls it takes together, within what
/// the router may wait before its next beat (`run.rs`, `ROUTER_WATCH`). A
/// command to a sandbox may take the worker longer: it goes on there, and is
/// uncertain here.
pub(crate) fn bounded<T>(work: impl FnOnce() -> T) -> T {
    let limit = vendetta_protocol::deadline("ROUTER_CALL", Duration::from_secs(60));
    vendetta_protocol_rt::deadline::by(Instant::now() + limit, work)
}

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
    pub(crate) fn call_within(&self, name: &str, args: Value, timeout: Duration) -> Result<Value> {
        crate::trace::timed(name, || match self {
            Self::Client(client) => client.call_timeout(name, args, timeout),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) => (script.lock().unwrap())(name, args),
        })
    }

    fn call_untimed(&self, name: &str, args: Value) -> Result<Value> {
        let retried = vendetta_protocol_rt::RETRIED.contains(&name);
        match self {
            Self::Client(client) if retried => bounded(|| client.call_once(name, args)),
            Self::Client(client) => bounded(|| client.call(name, args)),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) if retried => {
                vendetta_protocol_rt::ask_once(args, |args, _| (script.lock().unwrap())(name, args))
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
        crate::trace::timed("send_message", || match self {
            Self::Client(client) => {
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
            Self::Script(_) => {
                self.call_untimed("send_message", json!({"id": expected_id, "text": text}))
            }
        })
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
        bounded(|| self.reach_within(id))
    }

    fn reach_within(&self, id: &str) -> Reach {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufReader, os::unix::net::UnixListener, sync::mpsc};
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    /// A worker that says hello and reads what it is asked, each on `asked`
    /// with its connection's number. A command it never answers, as one whose
    /// sandbox is out of reach; the first connection ends at one, when `cut`.
    fn silent_worker(path: &std::path::Path, cut: bool) -> mpsc::Receiver<(usize, Value)> {
        let listener = UnixListener::bind(path).unwrap();
        let (asked, taken) = mpsc::channel();
        vendetta_instance::spawn(move || {
            for (connection, stream) in listener.incoming().enumerate() {
                let (stream, asked) = (stream.unwrap(), asked.clone());
                vendetta_instance::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    while let Ok(Some(Frame::Request { id, method, params })) =
                        read_frame(&mut reader)
                    {
                        if method == "hello" {
                            let result = json!({"protocol":PROTOCOL,"tmux_socket":"/tmp/tmux"});
                            let result = Some(result);
                            let error = None;
                            write_frame(&mut writer, &Frame::Response { id, result, error })
                                .unwrap();
                            continue;
                        }
                        let _ = asked.send((connection, params));
                        if cut && connection == 0 {
                            return;
                        }
                    }
                });
            }
        });
        taken
    }

    /// The router's own watch ends the plugin, and every chat with it, when
    /// one call holds its thread longer.
    #[test]
    fn a_command_the_worker_does_not_answer_is_uncertain_within_the_routers_bound() {
        const BOUND: Duration = Duration::from_millis(400);
        let instance = vendetta_instance::Instance::new("router-call");
        instance.set_var("VENDETTA_TEST_ROUTER_CALL_MS", "400");
        let _entered = instance.enter();
        for cut in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("control.sock");
            let asked = silent_worker(&path, cut);
            let client = Arc::new(Client::connect(&path, "test").unwrap());
            let backend = Backend::Client(client);
            let (began, done) = (Instant::now(), mpsc::channel());
            let command = {
                let (backend, done) = (backend.clone(), done.0);
                vendetta_instance::spawn(move || {
                    let _ = done.send(backend.call("close_agent", json!({"id": "a"})));
                })
            };
            let error = done
                .1
                .recv_timeout(BOUND * 20)
                .expect("the call held the router's thread past its bound")
                .unwrap_err();
            command.join().unwrap();
            assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
            assert!(began.elapsed() >= BOUND, "it waits as long as it may");
            let first = asked.recv().unwrap();
            assert_eq!(first.0, 0);
            if cut {
                // Asked again under its ID, within what was left.
                let again = asked.recv().unwrap();
                assert_eq!((again.0, &again.1), (1, &first.1));
            }
        }
    }
}
