//! The connection the router's calls go on. A worker answers one connection's calls in turn, so
//! behind a call given up on every later one would wait: another connection takes its place. The
//! agent and history handles the router holds stay good, though each is its connection's own.

use crate::backend::Whom;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_protocol_rt::Client;

/// How long the worker has to take a new connection.
const CONNECT: Duration = Duration::from_secs(10);
/// Handles kept of earlier connections, at most: past it, the oldest listing's go.
const KEPT: usize = 4096;

/// What a handle names, on any connection.
#[derive(Clone, PartialEq, Eq)]
struct Named {
    conversation: String,
    process: String,
    /// An entry of the history, else a live agent.
    entry: bool,
}

/// The handles `reply`, the answer to `method`, gives.
fn handles(method: &str, reply: &Value) -> Vec<(String, Named)> {
    let (list, entry) = match method {
        "list_agents" => ("agents", false),
        "list_history" => ("entries", true),
        _ => return Vec::new(),
    };
    let text = |of: &Value, field: &str| of[field].as_str().map(str::to_owned);
    reply[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| {
            let named = Named {
                conversation: text(one, "conversation_key")?,
                process: text(one, "process_key")?,
                entry,
            };
            Some((text(one, "id")?, named))
        })
        .collect()
}

struct Now {
    client: Arc<Client>,
    /// The handles `client` gave in its last listings.
    given: HashMap<String, Named>,
    /// Those of the connections before it.
    before: HashMap<String, Named>,
    /// A call that runs on holds `client` up.
    left: bool,
}

impl Now {
    fn learn(&mut self, method: &str, args: &Value, reply: &Value) {
        let entry = match method {
            "list_agents" => false,
            // The whole history's are never called about here.
            "list_history" if args["conversation_key"].is_string() => true,
            _ => return,
        };
        self.given.retain(|_, named| named.entry != entry);
        self.given.extend(handles(method, reply));
    }
}

#[derive(Clone)]
pub(crate) struct Line {
    /// The router's subscription, which calls go on too until one holds it up.
    first: Arc<Client>,
    now: Arc<Mutex<Now>>,
}

impl Line {
    pub(crate) fn new(first: Arc<Client>) -> Self {
        let now = Now {
            client: first.clone(),
            given: HashMap::new(),
            before: HashMap::new(),
            left: false,
        };
        Self {
            first,
            now: Arc::new(Mutex::new(now)),
        }
    }

    pub(crate) fn first(&self) -> &Arc<Client> {
        &self.first
    }

    /// The connection for the next call, which no earlier one holds up.
    pub(crate) fn free(&self) -> Result<Arc<Client>> {
        let mut now = self.now.lock().unwrap();
        if (now.left || now.client.behind() || now.client.closed())
            && !self.first.closed()
            && let Some(fresh) = self.beside()?
        {
            now.client = Arc::new(fresh);
            now.left = false;
            let given = std::mem::take(&mut now.given);
            if now.before.len() + given.len() > KEPT {
                now.before.clear();
            }
            now.before.extend(given);
        }
        Ok(now.client.clone())
    }

    /// Leaves `client` to the call that runs on there: the next go on another.
    pub(crate) fn leave(&self, client: &Arc<Client>) {
        let mut now = self.now.lock().unwrap();
        now.left |= Arc::ptr_eq(&now.client, client);
    }

    /// A connection beside the router's; none where its socket is not known.
    pub(crate) fn beside(&self) -> Result<Option<Client>> {
        let opened =
            vendetta_protocol_rt::deadline::by(std::time::Instant::now() + CONNECT, || {
                self.first.open_sibling()
            });
        // Nothing was asked yet: never an uncertain outcome, nor an agent's silence.
        opened.map_err(|error| anyhow::anyhow!("The worker takes no new connection: {error:#}"))
    }

    /// Whom a call with `args` is about.
    pub(crate) fn about(&self, args: &Value) -> Option<Whom> {
        let now = self.now.lock().unwrap();
        let named = args["id"]
            .as_str()
            .and_then(|id| now.given.get(id).or_else(|| now.before.get(id)));
        let agent = || args["agent"].as_str().map(|key| Whom::from((key, key)));
        named
            .map(|named| Whom::from((named.conversation.as_str(), named.process.as_str())))
            .or_else(agent)
    }

    /// Calls `name` on `client`, a handle in `args` being the router's own.
    pub(crate) fn call(&self, client: &Arc<Client>, name: &str, args: Value) -> Result<Value> {
        let listing = matches!(name, "list_agents" | "list_history").then(|| args.clone());
        let reply = self.on(client, name, args)?;
        if let Some(args) = listing {
            let mut now = self.now.lock().unwrap();
            if Arc::ptr_eq(&now.client, client) {
                now.learn(name, &args, &reply);
            }
        }
        Ok(reply)
    }

    /// As [`Line::call`], on any connection to the worker.
    pub(crate) fn on(&self, client: &Client, name: &str, mut args: Value) -> Result<Value> {
        let asked = args["id"].clone();
        let here = match asked.as_str() {
            Some(id) => self.handle(client, id)?,
            None => None,
        };
        if let Some(here) = &here {
            args["id"] = json!(here);
        }
        let mut reply = if vendetta_protocol_rt::RETRIED.contains(&name) {
            client.call_once(name, args)?
        } else {
            client.call(name, args)?
        };
        if here.is_some_and(|here| reply["id"] == here.as_str()) {
            reply["id"] = asked;
        }
        Ok(reply)
    }

    /// `client`'s own handle for what the router's `id` names; none where `id` is it.
    fn handle(&self, client: &Client, id: &str) -> Result<Option<String>> {
        let (named, known) = {
            let now = self.now.lock().unwrap();
            let current = std::ptr::eq(Arc::as_ptr(&now.client), client);
            if current && now.given.contains_key(id) {
                return Ok(None);
            }
            let Some(named) = now.before.get(id).or_else(|| now.given.get(id)).cloned() else {
                return Ok(None);
            };
            let known = now
                .given
                .iter()
                .find(|(_, given)| current && **given == named)
                .map(|(id, _)| id.clone());
            (named, known)
        };
        if known.is_some() {
            return Ok(known);
        }
        let (method, args) = if named.entry {
            (
                "list_history",
                json!({"conversation_key": named.conversation}),
            )
        } else if vendetta_protocol::worker_identity(&named.process).is_none() {
            // Its worker's own: no other has to answer for it.
            ("list_agents", json!({"local": true}))
        } else {
            ("list_agents", json!({}))
        };
        let listed = handles(method, &client.call(method, args)?);
        let here = listed.iter().find(|(_, here)| *here == named);
        let here = here.map(|(id, _)| Some(id.clone()));
        let mut now = self.now.lock().unwrap();
        if std::ptr::eq(Arc::as_ptr(&now.client), client) {
            now.given.extend(listed);
        }
        here.context(if named.entry {
            "History entry no longer exists"
        } else {
            "Agent closed or restarted; refresh list_agents"
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::backend::Backend;
    use std::{
        io::BufReader,
        os::unix::net::{UnixListener, UnixStream},
        path::Path,
        sync::mpsc,
        time::Instant,
    };
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    /// What a worker answers to a call on its connection number `.0`.
    type Answer = dyn Fn(usize, &str, &Value) -> Result<Value, String> + Send + Sync;

    /// A worker that answers each connection's calls in turn.
    pub(crate) fn serve(socket: &Path, answer: Arc<Answer>) {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            for (number, stream) in listener.incoming().flatten().enumerate() {
                let answer = answer.clone();
                std::thread::spawn(move || serve_one(number, stream, &*answer));
            }
        });
    }

    fn serve_one(number: usize, stream: UnixStream, answer: &Answer) {
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader) {
            let reply = match method.as_str() {
                "hello" => Ok(json!({"protocol": PROTOCOL, "tmux_socket": "/tmp/tmux.sock"})),
                method => answer(number, method, &params),
            };
            let (result, error) = match reply {
                Ok(result) => (Some(result), None),
                Err(error) => (None, Some(error)),
            };
            if write_frame(&mut writer, &Frame::Response { id, result, error }).is_err() {
                return;
            }
        }
    }

    pub(crate) fn connected(socket: &Path) -> Backend {
        Backend::client(Arc::new(Client::connect(socket, "test").unwrap()))
    }

    /// The agents `one` and `two`, by the handles of connection `number`.
    pub(crate) fn listed(number: usize) -> Value {
        let agent = |name: &str| {
            json!({"id": format!("{name}-{number}"), "conversation_key": name,
                "process_key": format!("process-{name}")})
        };
        json!({"agents": [agent("one"), agent("two")]})
    }

    /// `free` told, or as long as nothing hangs in a test.
    pub(crate) fn wait(free: &std::sync::Mutex<mpsc::Receiver<()>>) {
        let _ = free.lock().unwrap().recv_timeout(Duration::from_secs(20));
    }

    /// Each call: its connection's number, method and arguments.
    type Seen = Vec<(usize, String, Value)>;

    #[test]
    fn a_call_given_up_on_holds_up_no_later_one_and_handles_stay_good() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("control.sock");
        let (free, held) = mpsc::channel();
        let held = std::sync::Mutex::new(held);
        let seen = Arc::new(Mutex::new(Seen::new()));
        let told = seen.clone();
        serve(
            &socket,
            Arc::new(move |number, method, args| {
                told.lock()
                    .unwrap()
                    .push((number, method.to_owned(), args.clone()));
                match method {
                    "list_agents" => Ok(listed(number)),
                    "set_pin" => {
                        wait(&held);
                        Ok(json!({}))
                    }
                    "read_agent" if args["id"] == format!("two-{number}") => {
                        Ok(json!({"id": args["id"], "text": "here"}))
                    }
                    _ => Err("Unknown handle".into()),
                }
            }),
        );
        let backend = connected(&socket);
        let agents = backend.call("list_agents", json!({})).unwrap();
        let two = agents["agents"][1]["id"].clone();
        assert_eq!(two, "two-0");
        let given_up = backend.call_within("set_pin", json!({}), Duration::from_millis(50));
        assert!(vendetta_protocol_rt::uncertain(&given_up.unwrap_err()));

        let asked = Instant::now();
        for _ in 0..2 {
            let read = backend.call("read_agent", json!({"id": two})).unwrap();
            assert_eq!(read, json!({"id": two, "text": "here"}));
        }
        assert!(asked.elapsed() < Duration::from_secs(10));
        let listings = |seen: &Seen| {
            seen.iter()
                .filter(|(_, name, _)| name == "list_agents")
                .count()
        };
        assert_eq!(listings(&seen.lock().unwrap()), 2);
        // One connection took the place of the held up one, which the events still come on.
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert_eq!(last, (1, "read_agent".into(), json!({"id": "two-1"})));
        assert!(!backend.closed());
        // Listed again, its handles are the new connection's own.
        let agents = backend.call("list_agents", json!({})).unwrap();
        assert_eq!(agents["agents"][1]["id"], "two-1");
        let read = backend.call("read_agent", json!({"id": "two-1"})).unwrap();
        assert_eq!(read["id"], "two-1");
        assert_eq!(
            backend.call("read_agent", json!({"id": two})).unwrap()["id"],
            two
        );
        let _ = free.send(());
    }

    /// So many answers, each asked for a wait after the last, take longer than a launch is
    /// waited for without any.
    const ANSWERS: usize = 2 * crate::backend::SILENT as usize;

    /// A worker whose launches never end by themselves, but for one whose place, asked by
    /// `question`, answered it [`ANSWERS`] times.
    fn launching(socket: &Path, entry: Value, question: Option<&'static str>) -> Arc<Mutex<Seen>> {
        let (free, held) = mpsc::channel();
        let held = std::sync::Mutex::new(held);
        let seen = Arc::new(Mutex::new(Seen::new()));
        let told = seen.clone();
        serve(
            socket,
            Arc::new(move |number, method, args| {
                let mut seen = told.lock().unwrap();
                seen.push((number, method.to_owned(), args.clone()));
                let asked = |name: &str| seen.iter().filter(|call| call.1 == name).count();
                let questions = asked(method);
                drop(seen);
                match method {
                    "list_history" => {
                        let mut entry = entry.clone();
                        entry["id"] = json!(format!("entry-{number}"));
                        Ok(json!({"entries": [entry]}))
                    }
                    "resume_agent" if args["id"] != format!("entry-{number}") => {
                        Err("Unknown handle".into())
                    }
                    "resume_agent" | "start_master" | "create_agent" => {
                        wait(&held);
                        Ok(json!({"id": args["id"], "target": "a:b.c"}))
                    }
                    "agent_info" | "process_gone" if question == Some(method) => {
                        if questions == ANSWERS {
                            free.send(()).unwrap();
                        }
                        Ok(json!({}))
                    }
                    // This worker's own word, of whichever person's it is.
                    "process_gone" if entry["process_key"].as_str().is_some_and(persons) => {
                        Ok(json!({"gone": false}))
                    }
                    "agent_info" | "process_gone" => {
                        wait(&held);
                        Ok(json!({}))
                    }
                    "read_agent" => Ok(json!({})),
                    _ => Err("Unknown method".into()),
                }
            }),
        );
        seen
    }

    fn persons(key: &str) -> bool {
        vendetta_protocol::peer_identity(vendetta_protocol::on_its_worker(key)).is_some()
    }

    /// Which launch, whose, and the question its place answers, if it does.
    type Case = (&'static str, Launch, String, Option<&'static str>);
    type Launch = fn(&Backend, Whom) -> Result<Value>;

    fn resume(backend: &Backend, whom: Whom) -> Result<Value> {
        let listed = json!({"conversation_key": whom.conversation});
        let history = backend.call("list_history", listed)?;
        backend.call("resume_agent", json!({"id": history["entries"][0]["id"]}))
    }

    fn master(backend: &Backend, whom: Whom) -> Result<Value> {
        backend.start_master(Some(whom))
    }

    /// An agent on another worker, and one another person shares.
    fn elsewhere() -> (String, String) {
        let saved = vendetta_protocol::conversation_key("boot", "claude", 7, "9", "saved");
        let shared = vendetta_protocol::sandbox_key("groceries", &saved).unwrap();
        (
            vendetta_protocol::worker_key("00112233aabbccdd", &saved).unwrap(),
            vendetta_protocol::peer_key("ana", &shared).unwrap(),
        )
    }

    fn launched((method, launch, key, question): Case) {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("control.sock");
        let entry = json!({"conversation_key": key, "process_key": key});
        let seen = launching(&socket, entry, question);
        let mut backend = connected(&socket);
        let heartbeat = Arc::new(vendetta_protocol_rt::Heartbeat::new(
            "router",
            Duration::from_secs(3600),
        ));
        backend.watch(heartbeat.clone());
        let began = Instant::now();
        let launched = launch(&backend, Whom::from((key.as_str(), key.as_str())));
        let what = format!("{method} of {key}, asked by {question:?}");
        assert!(heartbeat.quiet() < Duration::from_secs(5), "{what}");
        match launched {
            Ok(receipt) => {
                assert_eq!(receipt["target"], "a:b.c", "{what}");
                assert!(question.is_some(), "{what}");
            }
            Err(error) => {
                assert!(question.is_none(), "{what}: {error:#}");
                assert!(vendetta_protocol_rt::uncertain(&error), "{what}: {error:#}");
                assert!(began.elapsed() < Duration::from_secs(10), "{what}");
            }
        }
        // One given up on holds up none after it.
        backend.call("read_agent", json!({})).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last().unwrap().0 != 0, question.is_none(), "{what}");
        // It ran where its handle is known: nobody was asked for that first.
        let launches = seen.iter().filter(|call| call.1 == method);
        assert_eq!(
            launches.map(|call| call.0).collect::<Vec<_>>(),
            [0],
            "{what}"
        );
    }

    /// The wait is one a busy machine answers within too: a late answer is none.
    #[test]
    fn a_launch_is_waited_for_as_long_as_its_place_answers() {
        // SAFETY: each test runs in a process of its own, set before its threads.
        unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ALIVE_MS", "250") };
        let (workers, shared) = elsewhere();
        let cases: [Case; 3] = [
            (
                "resume_agent",
                resume,
                workers.clone(),
                Some("process_gone"),
            ),
            ("resume_agent", resume, shared, Some("agent_info")),
            ("start_master", master, workers, Some("process_gone")),
        ];
        std::thread::scope(|scope| {
            for case in cases {
                scope.spawn(|| launched(case));
            }
        });
    }

    #[test]
    fn a_launch_is_given_up_where_its_place_hangs_or_nobody_can_be_asked() {
        // SAFETY: each test runs in a process of its own, set before its threads.
        unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_ALIVE_MS", "20") };
        let (workers, shared) = elsewhere();
        let cases: [Case; 5] = [
            ("resume_agent", resume, workers.clone(), None),
            ("resume_agent", resume, shared, None),
            ("start_master", master, workers, None),
            // Nobody to ask.
            (
                "start_master",
                |backend, _| backend.start_master(None),
                String::new(),
                None,
            ),
            (
                "create_agent",
                |backend, _| backend.call("create_agent", json!({"project": "groceries"})),
                String::new(),
                None,
            ),
        ];
        cases.into_iter().for_each(launched);
    }
}
