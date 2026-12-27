//! A worker that starts anew lists its agents only once it found their terminals and
//! harnesses. Until then an agent it does not list is not known yet, to nobody gone: its
//! project's file leaves it, and what is asked of it waits and goes through.

use super::reopen_elsewhere::{agent, cli, live};
use super::*;
use vendetta_protocol::{worker_identity, worker_key};

const FILE: &str = "[agents.writer]\nprovider = \"fixture\"\non = { place = \"b\" }\n";

/// Worker A, and B, whose link alone can be cut, with a tmux server each.
struct Pair {
    coordinator: Coordinator,
    a: Worker,
    b: Worker,
    b_id: String,
}

impl Pair {
    fn start(forge: Option<&Forge>) -> Self {
        // Longer than the test takes: only `Self::whole` ends the start.
        // SAFETY: as in `timers`.
        unsafe { std::env::set_var("VENDETTA_TEST_WORKER_STARTING_MS", "120000") };
        let coordinator = Coordinator::start("");
        let [a, b] = ["a", "b"].map(|name| Worker::with_tmux(name, forge, |_| String::new()));
        a.0.enroll(
            &coordinator.direct,
            &coordinator.invite("a"),
            Some("a"),
            &[],
        )
        .unwrap();
        a.0.linked_to(&coordinator.world, "a");
        let b_id = b.join(&coordinator, "b");
        Self {
            coordinator,
            a,
            b,
            b_id,
        }
    }

    /// Where B's tmux socket is while B does not reach it.
    fn away(&self) -> PathBuf {
        self.b.tmux_socket().with_extension("away")
    }

    /// B restarts, linked again before it finds its agents: it lists none in tmux.
    fn starts_again(mut self) -> Self {
        self.coordinator.cut();
        self.b.0.stop_now().unwrap();
        std::fs::rename(self.b.tmux_socket(), self.away()).unwrap();
        self.b = self.b.restart();
        self.b.still_starts();
        self.coordinator.restore();
        self.b.0.linked_to(&self.coordinator.world, "b");
        self
    }

    /// `is` holds for `ms`, in which A looks at B's agents more than once.
    fn meanwhile(&self, ms: u64, mut is: impl FnMut()) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            is();
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// B finds the agent of `conversation`, and all it will ever find.
    fn whole(&self, conversation: &str) {
        std::fs::rename(self.away(), self.b.tmux_socket()).unwrap();
        wait(|| "B lists it again".into(), || live(&self.b, conversation));
        self.b.started();
    }

    /// The agent of B's `conversation` as A lists it.
    fn listed_on_a(&self, conversation: &str) -> Option<Value> {
        let key = worker_key(&self.b_id, conversation).unwrap();
        let listed = self.a.call("list_agents", json!({}));
        let mut agents = listed["agents"].as_array()?.iter();
        agents.find(|one| one["conversation_key"] == key).cloned()
    }
}

#[test]
fn a_declared_agent_is_left_while_its_computer_starts() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
        ("SANDBOX_GONE", "300"),
    ]);
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var("VENDETTA_TEST_FAST_RESTARTS", "1") };
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("vendetta.toml", FILE)]);
    let pair = Pair::start(Some(&forge));
    for worker in [&pair.a, &pair.b] {
        let checkout = worker.0.dir.join("shop");
        forge.clone(&url, &checkout);
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": checkout}),
        );
    }
    wait(
        || "A offers place b".into(),
        || {
            let listed = pair.a.call("list_projects", json!({}));
            let mut projects = listed["projects"].as_array()?.iter();
            let places = |project: &Value| project["places"].as_array().cloned();
            projects
                .any(|project| {
                    let places = places(project).unwrap_or_default();
                    places.iter().any(|place| place["place"] == "b")
                })
                .then_some(())
        },
    );
    let folder = pair.a.0.dir.join("shop");
    let folder = folder.to_str().unwrap();
    let known = super::reopen_elsewhere::declared(&pair.a, folder);
    let own = worker_identity(&known).unwrap().1.to_owned();
    let before = wait(|| "it runs on B".into(), || live(&pair.b, &own));

    let pair = pair.starts_again();
    let state = || {
        let files = pair.a.call("project_files", json!({}));
        let mut files = files["files"].as_array().unwrap().clone().into_iter();
        let file = files.find(|file| file["folder"] == folder).unwrap();
        let mut agents = file["agents"].as_array().unwrap().clone().into_iter();
        agents.find(|agent| agent["id"] == "writer").unwrap()
    };
    let alerts = || pair.a.call("alerts", json!({}))["alerts"].clone();
    let alerted = alerts();
    // Long enough for the starts it would fail with.
    pair.meanwhile(3000, || {
        let now = state();
        assert_ne!(now["state"], "failed", "{now}, with {}", alerts());
        assert_eq!(alerts(), alerted);
    });
    pair.whole(&own);
    // Listed again, it runs on, and nothing says any more that it was waited for.
    let mut told = Value::Null;
    pair.meanwhile(5000, || {
        told = state();
        assert_ne!(told["state"], "failed", "{told}, with {}", alerts());
    });
    assert_eq!(told["state"], "running", "{told}");
    assert!(told["reason"].is_null(), "{told}");
    let after = live(&pair.b, &own).unwrap();
    assert_eq!(after["process_key"], before["process_key"]);
    assert_eq!(alerts(), alerted);
}

/// Each asked on A while B starts.
#[test]
fn what_is_asked_of_an_agent_waits_while_its_computer_starts() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let mut pair = Pair::start(None);
    let (works, own) = agent(&pair.b, "works");
    let key = worker_key(&pair.b_id, &own).unwrap();
    let texts = ["by-its-handle", "by-the-command"];
    for asks in ["message", "send", "resume", "stop"] {
        // As an app has it, on the connection it keeps, listed before B restarts.
        let handle = wait(
            || "A lists it idle".into(),
            || {
                let listed = pair.a.call("list_agents", json!({}));
                let mut agents = listed["agents"].as_array()?.iter();
                let its = agents.find(|one| one["conversation_key"] == key)?;
                (its["state"] == "idle").then(|| its["id"].clone())
            },
        );
        pair = pair.starts_again();
        let ask = || match asks {
            "message" => pair
                .a
                .try_call("send_message", json!({"id": handle, "text": texts[0]})),
            "send" => cli(&pair.a, &["send", &key, texts[1]]).map(|()| json!({})),
            "resume" => pair.a.try_owner("resume_agent", json!({"id": key})),
            _ => pair.a.try_call("close_agent", json!({"id": handle})),
        };
        let answer = thread::scope(|scope| {
            let asked = scope.spawn(ask);
            pair.meanwhile(1000, || assert!(works.alive()));
            assert!(!asked.is_finished(), "{asks}: {:?}", asked.join().unwrap());
            pair.whole(&own);
            asked.join().unwrap()
        });
        match asks {
            "resume" => {
                let said = format!("{:#}", answer.unwrap_err());
                assert!(said.contains("already running"), "{said}");
            }
            "stop" => assert_eq!(answer.unwrap()["terminated"], true),
            _ => {
                answer.unwrap();
                let text = texts[usize::from(asks == "send")];
                let times = || {
                    let received = works.received();
                    received.iter().filter(|one| one.contains(text)).count()
                };
                wait(|| format!("{asks} arrives"), || (times() > 0).then_some(()));
                pair.b.0.status(&works, json!({"state": "idle"}));
            }
        }
    }
    let received = works.received();
    for text in texts {
        let times = received.iter().filter(|one| one.contains(text)).count();
        assert_eq!(times, 1, "{received:?}");
    }
    assert!(!works.alive());
}

/// The chats of a deleted conversation that runs again there go only once B lists its agents.
#[test]
fn what_a_computer_runs_is_not_known_while_it_starts() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let pair = Pair::start(None);
    let (_works, own) = agent(&pair.b, "works");
    wait(|| "A lists it".into(), || pair.listed_on_a(&own));
    let runs = |pair: &Pair| {
        let others = pair.a.0.run(crate::worker::fleet::others_running);
        let its = others.of(&pair.b_id)?;
        Some(its.iter().any(|(conversation, _)| *conversation == own))
    };
    assert_eq!(runs(&pair), Some(true));
    let pair = pair.starts_again();
    pair.meanwhile(1500, || assert_ne!(runs(&pair), Some(false)));
    pair.whole(&own);
    wait(
        || "B's list is whole".into(),
        || (runs(&pair) == Some(true)).then_some(()),
    );
}

/// One in a terminal its worker never reaches: who asks for it by its key, as a chat's
/// `/delete` once the process it knew ended, hears that it runs.
#[test]
fn a_conversation_that_runs_unlisted_is_not_gone() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let pair = Pair::start(None);
    let (works, own) = agent(&pair.b, "works");
    let key = worker_key(&pair.b_id, &own).unwrap();
    let before = live(&pair.b, &own).unwrap()["process_key"].clone();
    let pair = pair.starts_again();
    pair.b.started();
    wait(
        || "A hears that B does not list it".into(),
        || pair.listed_on_a(&own).is_none().then_some(()),
    );
    for (worker, key) in [(&pair.b, &own), (&pair.a, &key)] {
        let history = worker.call("list_history", json!({"conversation_key": key}));
        let entries = history["entries"].as_array().unwrap();
        let runs = |entry: &&Value| entry["conversation_key"] == *key && entry["exited"] == false;
        let entry = entries.iter().find(runs);
        assert!(entry.is_some(), "{history}");
    }
    let history = pair
        .b
        .call("list_history", json!({"conversation_key": own}));
    assert_eq!(history["entries"][0]["process_key"], before);
    let resumed = pair.a.try_owner("resume_agent", json!({"id": key}));
    let said = format!("{:#}", resumed.unwrap_err());
    assert!(said.contains("running"), "{said}");
    assert!(works.alive());
}
