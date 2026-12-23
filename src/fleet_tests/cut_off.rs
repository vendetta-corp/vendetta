//! A call on another worker's agent cut off on its way: its outcome is
//! unknown, never a refusal, and asked again under its request ID once the
//! worker is back it gets the first ask's result, running nothing twice. A
//! call that never left is refused, and may be asked anew.

use super::*;
use vendetta_protocol_rt::uncertain;

/// Worker B behind a link of the test's: every call the coordinator sends
/// goes to B's own socket, and while `lost`, a retried command's answer never
/// comes back though B ran it.
struct Behind {
    stand_in: StandIn,
    answer: Answer,
    lost: Arc<AtomicBool>,
    ran: Arc<AtomicBool>,
    /// A retried command came with a request ID.
    under_id: Arc<AtomicBool>,
}

impl Behind {
    fn new(coordinator: &Coordinator, b: &Arc<Worker>, name: &str) -> Self {
        let flag = || Arc::new(AtomicBool::new(false));
        let (lost, ran, under_id) = (flag(), flag(), flag());
        let answer: Answer = {
            let (b, lost, ran, under_id) = (b.clone(), lost.clone(), ran.clone(), under_id.clone());
            Arc::new(move |method, mut params| {
                if params.get("request_id").is_some() {
                    under_id.store(true, Ordering::Release);
                }
                // Decided by A, and taken on a coordinator's connection only.
                if let Some(params) = params.as_object_mut() {
                    params.remove("origin");
                }
                let answer = b.try_call(method, params);
                if vendetta_protocol_rt::RETRIED.contains(&method) && lost.load(Ordering::Acquire) {
                    ran.store(true, Ordering::Release);
                    while lost.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
                answer
            })
        };
        Self {
            stand_in: StandIn::join(coordinator, name),
            answer,
            lost,
            ran,
            under_id,
        }
    }

    /// `ask` of `a`, whose answer B's link ends before.
    fn cut_off(&self, linked: Linked, a: &Worker, method: &str, ask: &Value) -> anyhow::Error {
        self.ran.store(false, Ordering::Release);
        self.lost.store(true, Ordering::Release);
        let error = thread::scope(|scope| {
            let asked = scope.spawn(|| a.try_call(method, ask.clone()).unwrap_err());
            wait(
                || format!("B runs {method}"),
                || self.ran.load(Ordering::Acquire).then_some(()),
            );
            linked.close();
            asked.join().unwrap()
        });
        self.lost.store(false, Ordering::Release);
        error
    }

    fn link(&self, coordinator: &Coordinator) -> Linked {
        self.stand_in.link(coordinator, self.answer.clone())
    }

    /// Links B as a worker of the last link protocol that keeps no request IDs.
    fn link_older(&self, coordinator: &Coordinator) -> Linked {
        self.stand_in
            .link_as(coordinator, LINK_PROTOCOL_ASKED - 1, self.answer.clone())
    }
}

/// `worker`'s coordinator speaks `protocol` from now on, on the link it has.
fn coordinator_speaks(worker: &Worker, protocol: u32) {
    worker
        .0
        .run(|| vendetta_base::link::link().unwrap().set_protocol(protocol));
}

/// `agent` as `worker` lists it from another worker.
fn seen(worker: &Worker, agent: &crate::world::Agent) -> Value {
    wait(
        || "the other worker's agent is listed".into(),
        || {
            worker.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["worker"]["pid"] == agent.pid && listed["session_id"] != "")
                .cloned()
        },
    )
}

fn times(agent: &crate::world::Agent, text: &str) -> usize {
    agent.received().iter().filter(|got| *got == text).count()
}

#[test]
fn a_call_cut_off_after_it_was_written_is_uncertain_and_asked_again_gives_its_first_result() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Arc::new(Worker::start("b", "")));
    a.join(&coordinator, "a");
    let agent = b.0.start_agent(&b.0.dir, "cut-off");
    let behind = Behind::new(&coordinator, &b, "b");
    let linked = behind.link(&coordinator);
    let id = seen(&a, &agent)["id"].clone();
    let ask = json!({"id": id, "text": "once", "request_id": "turn-1"});

    // B runs it, and its link ends before the answer.
    let error = behind.cut_off(linked, &a, "send_message", &ask);
    assert!(uncertain(&error), "read as a refusal: {error:#}");
    assert_eq!(times(&agent, "once"), 1);

    // Asked again while B is away: still unknown, though this ask was refused.
    let error = a.try_call("send_message", ask.clone()).unwrap_err();
    assert!(uncertain(&error), "read as a refusal: {error:#}");

    // Once B is back: the first ask's result, also on another connection,
    // whose handles are its own. B's agent got the prompt once.
    let _linked = behind.link(&coordinator);
    let sent = wait(
        || "the first result".into(),
        || a.try_call("send_message", ask.clone()).ok(),
    );
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(sent["id"], id, "{sent}");
    let fresh = a.0.subscribed(&[]);
    let again = a.0.run(|| fresh.call("send_message", ask.clone())).unwrap();
    assert_eq!(again, sent);
    assert_eq!(times(&agent, "once"), 1);

    // Without a request ID a handle is its own connection's: refused there.
    let anew = json!({"id": id, "text": "anew"});
    let refused = a.0.run(|| fresh.call("send_message", anew)).unwrap();
    assert_eq!(refused["rejected"], true, "{refused}");
    assert_eq!(times(&agent, "anew"), 0);
}

/// An older worker, or coordinator, keeps no results for others: a command cut
/// off there stays uncertain, whatever they speak later, and never runs again.
#[test]
fn a_command_cut_off_with_an_older_end_stays_uncertain_and_never_runs_again() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Arc::new(Worker::start("b", "")));
    a.join(&coordinator, "a");
    let agent = b.0.start_agent(&b.0.dir, "older");
    let behind = Behind::new(&coordinator, &b, "b");
    let again = |ask: &Value, text: &str| {
        let error = a.try_call("send_message", ask.clone()).unwrap_err();
        assert!(uncertain(&error), "read as a refusal: {error:#}");
        assert_eq!(times(&agent, text), 1);
    };

    // B speaks 7: it is asked without the ID.
    let linked = behind.link_older(&coordinator);
    let id = seen(&a, &agent)["id"].clone();
    let ask = json!({"id": id, "text": "older worker", "request_id": "turn-1"});
    let error = behind.cut_off(linked, &a, "send_message", &ask);
    assert!(uncertain(&error), "read as a refusal: {error:#}");
    let linked = behind.link(&coordinator);
    seen(&a, &agent);
    again(&ask, "older worker");

    // An older coordinator.
    coordinator_speaks(&a, LINK_PROTOCOL_ASKED - 1);
    let ask = json!({"id": id, "text": "older coordinator", "request_id": "turn-2"});
    let error = behind.cut_off(linked, &a, "send_message", &ask);
    assert!(uncertain(&error), "read as a refusal: {error:#}");
    let linked = behind.link(&coordinator);
    seen(&a, &agent);
    again(&ask, "older coordinator");
    assert!(!behind.under_id.load(Ordering::Acquire), "an ID passed on");

    // First passed on, then the coordinator was rolled back.
    coordinator_speaks(&a, LINK_PROTOCOL);
    let ask = json!({"id": id, "text": "rolled back", "request_id": "turn-3"});
    let error = behind.cut_off(linked, &a, "send_message", &ask);
    assert!(uncertain(&error), "read as a refusal: {error:#}");
    let _linked = behind.link(&coordinator);
    seen(&a, &agent);
    coordinator_speaks(&a, LINK_PROTOCOL_ASKED - 1);
    again(&ask, "rolled back");
    // And back: its first result.
    coordinator_speaks(&a, LINK_PROTOCOL);
    let sent = a.call("send_message", ask);
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(times(&agent, "rolled back"), 1);
}

/// Its agent gone with the first ask, the second still learns that it ended it.
#[test]
fn a_stop_cut_off_after_it_ran_answers_stopped_when_asked_again() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Arc::new(Worker::start("b", "")));
    a.join(&coordinator, "a");
    let agent = b.0.start_agent(&b.0.dir, "stopped");
    let behind = Behind::new(&coordinator, &b, "b");
    let linked = behind.link(&coordinator);
    let id = seen(&a, &agent)["id"].clone();
    let ask = json!({"id": id, "request_id": "stop-1"});
    let error = behind.cut_off(linked, &a, "close_agent", &ask);
    assert!(uncertain(&error), "read as a refusal: {error:#}");
    let _linked = behind.link(&coordinator);
    wait(
        || "the agent's end listed".into(),
        || {
            let listed = a.try_call("list_agents", json!({})).ok()?;
            let agents = listed["agents"].as_array()?;
            (!agents
                .iter()
                .any(|listed| listed["worker"]["pid"] == agent.pid))
            .then_some(())
        },
    );
    let stopped = wait(
        || "the first result".into(),
        || a.try_call("close_agent", ask.clone()).ok(),
    );
    assert_eq!(stopped["terminated"], true, "{stopped}");
    assert_eq!(stopped["id"], id, "{stopped}");
}

#[test]
fn a_call_that_never_left_is_refused_and_runs_when_asked_anew() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Arc::new(Worker::start("b", "")));
    a.join(&coordinator, "a");
    let agent = b.0.start_agent(&b.0.dir, "away");
    let behind = Behind::new(&coordinator, &b, "b");
    let linked = behind.link(&coordinator);
    let id = seen(&a, &agent)["id"].clone();
    linked.close();
    let ask = json!({"id": id, "text": "later", "request_id": "turn-1"});
    let refused = wait(
        || "B reads as unreachable".into(),
        || {
            let error = a.try_call("send_message", ask.clone()).unwrap_err();
            error
                .to_string()
                .starts_with("worker_unreachable")
                .then_some(error)
        },
    );
    assert!(!uncertain(&refused), "{refused:#}");
    assert_eq!(times(&agent, "later"), 0);
    let _linked = behind.link(&coordinator);
    seen(&a, &agent);
    // The refusal stands under its ID: a new one runs.
    let error = a.try_call("send_message", ask.clone()).unwrap_err();
    assert_eq!(error.to_string(), refused.to_string());
    assert!(!uncertain(&error), "{error:#}");
    assert_eq!(times(&agent, "later"), 0);
    let anew = json!({"id": id, "text": "later", "request_id": "turn-2"});
    let sent = a.call("send_message", anew);
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(times(&agent, "later"), 1);
}

#[test]
fn two_workers_and_a_local_caller_using_one_request_id_each_run_their_own() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b, c) = (
        Worker::start("a", ""),
        Worker::start("b", ""),
        Worker::start("c", ""),
    );
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    c.join(&coordinator, "c");
    let agent = b.0.start_agent(&b.0.dir, "shared-id");
    let own = wait(
        || "B lists its agent".into(),
        || {
            b.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["pid"] == agent.pid && listed["session_id"] != "")
                .cloned()
        },
    );
    for (worker, id, text) in [
        (&a, seen(&a, &agent)["id"].clone(), "from a"),
        (&c, seen(&c, &agent)["id"].clone(), "from c"),
        (&b, own["id"].clone(), "from b"),
    ] {
        let ask = json!({"id": id, "text": text, "request_id": "turn-1"});
        let sent = worker.call("send_message", ask.clone());
        assert_eq!(sent["submitted"], true, "{sent}");
        assert_eq!(worker.call("send_message", ask), sent);
        assert_eq!(times(&agent, text), 1, "{:?}", agent.received());
    }
}
