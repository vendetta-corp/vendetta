//! The router's only way to reach agents: the core's control socket. Every
//! safety rule (identity, guards, uncertainty) is enforced by the core; an
//! error after a mutation was written is uncertain and never replayed, but
//! for one re-ask under its request ID after a lost link, which the core
//! answers with the first result, having run it at most once.
use anyhow::Result;
use serde_json::{Value, json};
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::agents::Gone;
use vendetta_protocol_rt::{Client, deadline};

#[cfg(any(test, feature = "testing"))]
pub(crate) type ControlScript = dyn FnMut(&str, Value) -> Result<Value> + Send;

/// The router's calls that may wait for a sandbox's next link.
const MAY_WAIT: [&str; 4] = ["send_message", "send_image", "create_agent", "start_master"];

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

    /// A call answered at once. A message or a launch is a [`Backend::command`].
    pub(crate) fn call(&self, name: &str, args: Value) -> Result<Value> {
        debug_assert!(!MAY_WAIT.contains(&name), "{name} holds up the router");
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
            Self::Client(client) if retried => client.call_once(name, args),
            Self::Client(client) => client.call(name, args),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) if retried => {
                vendetta_protocol_rt::ask_once(args, |args, _| (script.lock().unwrap())(name, args))
            }
            #[cfg(any(test, feature = "testing"))]
            Self::Script(script) => (script.lock().unwrap())(name, args),
        }
    }

    /// Runs `name`, which may wait for a sandbox's next link or a slow screen,
    /// on a control connection of its own within `limit`: it never holds up the
    /// router's main one, whose other calls the worker answers after it, and a
    /// hung worker settles as uncertain. `about` is the agent of its `id`, by
    /// its conversation and process key: a handle is good only on the
    /// connection that listed it, so it is found again there.
    pub(crate) fn command(
        &self,
        name: &str,
        args: Value,
        about: Option<(&str, &str)>,
        limit: Duration,
    ) -> Result<Value> {
        crate::trace::timed(name, || match self {
            Self::Client(client) => deadline::by(Instant::now() + limit, || {
                let Some(fresh) = client.open_sibling()? else {
                    return self.call_untimed(name, args);
                };
                command_on(&Self::Client(Arc::new(fresh)), name, args, about)
            }),
            #[cfg(any(test, feature = "testing"))]
            Self::Script(_) => self.call_untimed(name, args),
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

/// [`Backend::command`] on `fresh`, its own connection.
fn command_on(
    fresh: &Backend,
    name: &str,
    mut args: Value,
    about: Option<(&str, &str)>,
) -> Result<Value> {
    let asked = args["id"].clone();
    if let Some((conversation, process)) = about {
        let listed = fresh.call_untimed("list_agents", json!({}))?;
        let found = listed["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|one| one["conversation_key"] == conversation && one["process_key"] == process);
        let Some(found) = found else {
            return Ok(json!({
                "id": asked,
                "submitted": false,
                "rejected": true,
                "reason": "unavailable",
            }));
        };
        args["id"] = found["id"].clone();
    }
    let here = args["id"].clone();
    let mut receipt = fresh.call_untimed(name, args)?;
    if about.is_some() && receipt["id"] == here {
        receipt["id"] = asked;
    }
    Ok(receipt)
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
    use std::{
        io::BufReader,
        os::unix::net::UnixListener,
        path::Path,
        sync::mpsc::{Receiver, channel},
    };
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    /// A worker that answers each connection's calls in turn, and so nothing
    /// more on the one that asks `held`: what it was asked, by connection.
    fn worker(path: &Path, held: &'static str) -> Receiver<(usize, String, Value)> {
        let listener = UnixListener::bind(path).unwrap();
        let (asked, taken) = channel();
        vendetta_instance::spawn(move || {
            for (connection, stream) in listener.incoming().flatten().enumerate() {
                let asked = asked.clone();
                vendetta_instance::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    while let Ok(Some(Frame::Request { id, method, params })) =
                        read_frame(&mut reader)
                    {
                        // Each connection's handles are its own.
                        let one = json!({"id": format!("{connection}-a"),
                            "conversation_key": "c1", "process_key": "p1"});
                        let result = match method.as_str() {
                            "hello" => json!({"protocol": PROTOCOL, "tmux_socket": "/tmp/tmux"}),
                            "list_agents" => json!({"agents": [one]}),
                            _ => json!({"id": params["id"], "submitted": true}),
                        };
                        let _ = asked.send((connection, method.clone(), params));
                        if method == held {
                            while let Ok(Some(_)) = read_frame(&mut reader) {}
                            return;
                        }
                        let result = Some(result);
                        let error = None;
                        write_frame(&mut writer, &Frame::Response { id, result, error }).unwrap();
                    }
                });
            }
        });
        taken
    }

    fn backend(path: &Path) -> Backend {
        Backend::Client(Arc::new(Client::connect(path, "test").unwrap()))
    }

    /// The worker holds a command for a sandbox's next link: the router asks it
    /// other things meanwhile, and goes on before its watch would end it. A
    /// Master's start, no retried command, takes no request ID.
    #[test]
    fn a_command_the_worker_holds_keeps_no_other_call_waiting() {
        let limit = Duration::from_millis(500);
        for (method, about) in [("send_image", Some(("c1", "p1"))), ("start_master", None)] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("control.sock");
            let asked = worker(&path, method);
            let backend = backend(&path);
            let answer = {
                let backend = backend.clone();
                vendetta_instance::spawn(move || backend.command(method, json!({}), about, limit))
            };
            let held = asked.iter().find(|asked| asked.1 == method).unwrap();
            assert_eq!(held.0, 1, "{method} is on the router's main connection");
            assert_eq!(held.2["id"] == "1-a", about.is_some());
            assert_eq!(held.2["request_id"].is_string(), about.is_some());
            backend
                .call_within("list_agents", json!({}), limit * 10)
                .unwrap();
            let error = answer.join().unwrap().unwrap_err();
            assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
        }
    }

    #[test]
    fn a_command_finds_what_it_is_about_again_on_its_own_connection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let asked = worker(&path, "");
        let backend = backend(&path);
        let limit = Duration::from_secs(10);
        for (connection, method) in [(1, "send_image"), (2, "send_message")] {
            let about = Some(("c1", "p1"));
            let receipt = backend
                .command(method, json!({"id": "0-a"}), about, limit)
                .unwrap();
            // The caller knows it by its own handle.
            assert_eq!(receipt, json!({"id": "0-a", "submitted": true}));
            let sent = asked.iter().find(|asked| asked.1 == method).unwrap();
            assert_eq!(sent.0, connection);
            assert_eq!(sent.2["id"], format!("{connection}-a"));
        }
        // Another process of the same conversation is not the one meant.
        let gone = backend
            .command(
                "send_image",
                json!({"id": "0-a"}),
                Some(("c1", "p0")),
                limit,
            )
            .unwrap();
        assert_eq!(
            (&gone["id"], &gone["rejected"]),
            (&json!("0-a"), &json!(true))
        );
        assert!(asked.try_iter().all(|asked| asked.1 != "send_image"));
    }
}
