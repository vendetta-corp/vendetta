//! The chooser's connection to the worker's control socket. Agent, schedule,
//! task, and history actions use the same core methods as the app and
//! messaging; tmux stays local for the pane tree and navigation.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use vendetta_protocol_rt::Client;

pub(crate) struct Server(Client);

impl Server {
    fn connect(tmux_socket: &Path) -> Result<Self> {
        #[cfg(test)]
        if let Some(worker) = fake::serving(tmux_socket) {
            return Ok(Self(Client::over(worker.connect(), "chooser")?));
        }
        let client = vendetta_protocol_rt::worker("chooser")?;
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let served = &client.welcome().tmux_socket;
        ensure!(
            canonical(served) == canonical(tmux_socket),
            "The Vendetta worker serves tmux {}, not this chooser's {}",
            served.display(),
            tmux_socket.display()
        );
        Ok(Self(client))
    }

    /// Call a core method. A lost connection after the request was written is
    /// uncertain and is never retried here. Its error is as the owner reads it.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        let answer = self.0.call(method, params);
        // The Secrets page words that one itself, by its code.
        if method == "secret_decide" {
            return answer;
        }
        answer.map_err(in_words)
    }

    /// Call a typed core method ([`vendetta_protocol::rpc`]), never retried here.
    pub(crate) fn request<R: vendetta_protocol::rpc::Request>(
        &self,
        request: &R,
    ) -> Result<R::Reply> {
        self.0.request(request).map_err(in_words)
    }

    pub(crate) fn closed(&self) -> bool {
        self.0.closed()
    }

    /// Wait up to `timeout` for a change event; an error means the connection ended.
    pub(crate) fn next_event(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Option<vendetta_protocol::Event>> {
        self.0.next_event(timeout)
    }
}

/// `error` without the code of another worker's cut link.
fn in_words(error: anyhow::Error) -> anyhow::Error {
    let text = format!("{error:#}");
    let words = vendetta_kit::agent_toasts::without_cut_code(&text);
    if words == text {
        error
    } else {
        anyhow::anyhow!(words)
    }
}

/// A separate connection subscribed to change events, for one listener that
/// rereads what changed. It reconnects by calling this again.
pub(crate) fn watch(tmux_socket: &Path, topics: &[vendetta_protocol::Topic]) -> Result<Server> {
    let server = Server::connect(tmux_socket)?;
    server.0.subscribe(topics)?;
    Ok(server)
}

/// A connection of its own for one call that can take a while, such as
/// starting a manager, which waits for it to take its brief: the worker
/// serves a connection's calls in turn, so the shared one never waits.
pub(crate) fn dedicated(tmux_socket: &Path) -> Result<Server> {
    Server::connect(tmux_socket)
}

/// The chooser's one connection, reopened after the worker restarts. Handles
/// such as agent IDs belong to a connection, so each action lists and acts on
/// the same one.
pub(crate) fn shared(tmux_socket: &Path) -> Result<Arc<Server>> {
    // Tests share the process, each with its own tmux socket and worker.
    #[cfg(test)]
    if let Some(worker) = fake::serving(tmux_socket) {
        return worker.shared();
    }
    static SHARED: Mutex<Option<Arc<Server>>> = Mutex::new(None);
    let mut shared = SHARED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(server) = shared.as_ref().filter(|server| !server.0.closed()) {
        return Ok(server.clone());
    }
    let server = Arc::new(Server::connect(tmux_socket)?);
    *shared = Some(server.clone());
    Ok(server)
}

#[test]
fn a_cut_links_code_reaches_only_the_secrets_page() {
    let folder = tempfile::tempdir().unwrap();
    let worker = fake::Worker::serve(folder.path());
    let cut = "worker_uncertain: desk's link ended; it may have run";
    for method in ["service_call", "secret_decide"] {
        worker.answer(method, move |_| Err(cut.to_owned()));
    }
    let server = shared(folder.path()).unwrap();
    let said = |method| format!("{:#}", server.call(method, Value::Null).unwrap_err());
    assert_eq!(said("service_call"), "desk's link ended; it may have run");
    assert_eq!(said("secret_decide"), cut);
}

/// A scripted worker for the chooser's tests: [`fake::Worker::serve`] makes
/// every connection to the worker of a tmux socket reach it over a socket
/// pair, speaking the real wire. It answers methods from its script, records
/// each call, and takes subscriptions without sending events.
#[cfg(test)]
pub(crate) mod fake {
    use super::Server;
    use anyhow::Result;
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        io::BufReader,
        os::unix::net::UnixStream,
        path::{Path, PathBuf},
        sync::{Arc, Mutex, Weak},
    };
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    type Writer = Arc<Mutex<UnixStream>>;
    type Reply = Arc<Mutex<dyn FnMut(&Value) -> Result<Value, String> + Send>>;

    static SERVING: Mutex<Vec<(PathBuf, Weak<Worker>)>> = Mutex::new(Vec::new());

    pub(super) fn serving(tmux_socket: &Path) -> Option<Arc<Worker>> {
        let mut serving = SERVING.lock().unwrap_or_else(|p| p.into_inner());
        serving.retain(|(_, worker)| worker.strong_count() > 0);
        serving
            .iter()
            .find(|(path, _)| path == tmux_socket)
            .and_then(|(_, worker)| worker.upgrade())
    }

    #[derive(Default)]
    pub(crate) struct Worker {
        tmux_socket: PathBuf,
        replies: Mutex<HashMap<String, Reply>>,
        calls: Mutex<Vec<(String, Value)>>,
        shared: Mutex<Option<Arc<Server>>>,
    }

    impl Worker {
        /// A worker serving `tmux_socket` until the last handle drops. Methods
        /// it has no reply for answer `{}`.
        pub(crate) fn serve(tmux_socket: &Path) -> Arc<Self> {
            let worker = Arc::new(Self {
                tmux_socket: tmux_socket.to_owned(),
                ..Self::default()
            });
            SERVING
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((tmux_socket.to_owned(), Arc::downgrade(&worker)));
            worker
        }

        /// Answer `method` with `reply`, each time.
        pub(crate) fn reply(&self, method: &str, reply: Value) -> &Self {
            self.answer(method, move |_| Ok(reply.clone()))
        }

        /// Answer `method` with what `script` makes of its params.
        pub(crate) fn answer(
            &self,
            method: &str,
            script: impl FnMut(&Value) -> Result<Value, String> + Send + 'static,
        ) -> &Self {
            self.replies
                .lock()
                .unwrap()
                .insert(method.to_owned(), Arc::new(Mutex::new(script)));
            self
        }

        /// Every call so far, in order, but the handshake's.
        pub(crate) fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }

        /// The params of each call of `method` so far.
        pub(crate) fn calls_of(&self, method: &str) -> Vec<Value> {
            self.calls()
                .into_iter()
                .filter(|(called, _)| called == method)
                .map(|(_, params)| params)
                .collect()
        }

        pub(super) fn shared(self: &Arc<Self>) -> Result<Arc<Server>> {
            let mut shared = self.shared.lock().unwrap();
            if let Some(server) = shared.as_ref().filter(|server| !server.closed()) {
                return Ok(server.clone());
            }
            let server = Arc::new(Server(vendetta_protocol_rt::Client::over(
                self.connect(),
                "chooser",
            )?));
            *shared = Some(server.clone());
            Ok(server)
        }

        pub(crate) fn connect(self: &Arc<Self>) -> UnixStream {
            let (client, served) = UnixStream::pair().unwrap();
            let worker = Arc::downgrade(self);
            std::thread::spawn(move || {
                let writer: Writer = Arc::new(Mutex::new(served.try_clone().unwrap()));
                let mut reader = BufReader::new(served);
                while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader)
                {
                    let Some(worker) = worker.upgrade() else {
                        return;
                    };
                    let result = worker.handle(&method, &params);
                    let frame = Frame::response(id, result.map_err(anyhow::Error::msg), "");
                    if write_frame(&mut *writer.lock().unwrap(), &frame).is_err() {
                        return;
                    }
                }
            });
            client
        }

        fn handle(&self, method: &str, params: &Value) -> Result<Value, String> {
            match method {
                "hello" => {
                    return Ok(json!({"protocol": PROTOCOL, "tmux_socket": self.tmux_socket}));
                }
                "subscribe" => return Ok(json!({})),
                _ => {}
            }
            self.calls
                .lock()
                .unwrap()
                .push((method.to_owned(), params.clone()));
            // Let go of before it answers: one that takes a while holds up no other.
            let reply = self.replies.lock().unwrap().get(method).cloned();
            match reply {
                Some(reply) => (*reply.lock().unwrap())(params),
                None => Ok(json!({})),
            }
        }
    }
}
