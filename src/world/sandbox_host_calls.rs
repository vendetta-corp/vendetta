//! What a sandbox's worker asks of its host, across a restart of that worker
//! and while their link is down: an answer reaches the call it was given for or
//! none, one that reached none is there for who picks it up, and the audit says
//! `ok` only of one that arrived.

use super::sandbox::{Host, PREFIX};
use super::secrets::Vault;
use super::{Agent, wait};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_people::people::sandboxes::host_calls;

const NAME: &str = "demo";
/// As many as one sandbox's worker hands over at once, less the old one's card.
const NEW: usize = 12;

/// A secret call made in the sandbox's worker, as `vendetta secret` there makes it.
fn call(host: &Host, session: &str, method: &str, args: Value) -> Called {
    let key = vendetta_protocol::conversation_key("boot", "fixture", 7, "9", session);
    let payload = json!({"secret": method, "args": args,
        "caller": {"conversation_key": key}});
    host.inside(NAME).run(|| {
        vendetta_instance::spawn(move || {
            host_calls::ask(payload, Duration::from_secs(60)).map_err(|e| format!("{e:#}"))
        })
    })
}

type Called = std::thread::JoinHandle<Result<Value, String>>;

fn ask(host: &Host, session: &str, args: Value) -> Called {
    call(host, session, "secret_ask", args)
}

/// A host with its sandbox, and its owner at a terminal.
struct Owned {
    host: Host,
    owner: Agent,
}

impl Owned {
    fn start() -> Self {
        let host = Host::start("host", &[NAME], "");
        host.create(NAME);
        let owner = host.worker.owner();
        Self { host, owner }
    }

    fn call(&self, method: &str, args: Value) -> Value {
        self.host
            .worker
            .as_agent(&self.owner, method, args)
            .unwrap()
    }

    fn cards(&self) -> Vec<Value> {
        let listed = self.call("secret_requests", json!({}));
        listed["requests"].as_array().unwrap().clone()
    }

    fn card(&self) -> Value {
        wait("the card", || self.cards().len() == 1);
        self.cards().remove(0)
    }

    fn answer(&self, card: &Value, value: &str) {
        let args = json!({"request": card["id"], "allow": true, "value": value});
        self.call("secret_decide", args);
    }

    /// The outcomes of the reveals audited, oldest first.
    fn reveals(&self) -> Vec<Value> {
        let audit = self.call("secret_audit", json!({"limit": 50}));
        let entries = audit["entries"].as_array().unwrap().iter().rev();
        let reveals = entries.filter(|entry| entry["action"] == "reveal");
        reveals.map(|entry| entry["outcome"].clone()).collect()
    }

    fn cut(&self, cut: bool) {
        self.host.boxes.cut(&container(), cut);
        if cut {
            self.host.wait_state(NAME, "unreachable");
        }
    }
}

fn container() -> String {
    format!("{PREFIX}{NAME}")
}

/// Long enough for the host to try, and find, that nobody takes an answer.
fn a_moment() {
    // sleep-ok: nothing is to happen in this window
    std::thread::sleep(Duration::from_millis(700));
}

#[test]
fn host_calls_keep_apart_across_a_sandbox_workers_restart() {
    let owned = Owned::start();
    let host = &owned.host;
    let before = ask(
        host,
        "before",
        json!({"label": "before", "wait_ms": 50_000}),
    );
    let old = owned.card();
    host.boxes.restart_worker(&container()).unwrap();
    let ended = before.join().unwrap().unwrap_err();
    assert!(ended.starts_with("host_gone"), "{ended}");

    let label = |n: usize| format!("after {n}");
    let after: Vec<_> = (0..NEW)
        .map(|n| ask(host, "after", json!({"label": label(n), "wait_ms": 50_000})))
        .collect();
    wait("a card for each new call", || {
        owned.cards().len() == NEW + 1
    });
    // sleep-ok: the host's wait for the old call looks every 200 ms whether it ended, which shows nowhere
    std::thread::sleep(Duration::from_millis(500));
    owned.answer(&old, "before's");
    // sleep-ok: no call ends in this window
    std::thread::sleep(Duration::from_millis(500));
    let early = after.iter().position(|call| call.is_finished());
    assert_eq!(early, None, "a call ended before its own answer");
    // Nobody took it: it waits for who asked.
    let picked = json!({"label": "before", "wait_ms": 1000, "request": old["id"]});
    let picked = ask(host, "before", picked).join().unwrap();
    assert_eq!(picked, Ok(json!({"value": "before's"})));
    // Each new call has its own card still, and gets its own answer.
    let open = owned.cards();
    assert_eq!(open.len(), NEW, "{open:?}");
    for card in &open {
        owned.answer(card, card["ask"]["label"].as_str().unwrap());
    }
    for (n, call) in after.into_iter().enumerate() {
        assert_eq!(call.join().unwrap(), Ok(json!({"value": label(n)})));
    }
}

#[test]
fn an_answer_given_while_the_link_is_down_arrives_once_it_is_back() {
    let owned = Owned::start();
    let asked = ask(&owned.host, "a", json!({"label": "PIN", "wait_ms": 50_000}));
    let card = owned.card();
    owned.cut(true);
    owned.answer(&card, "1234");
    a_moment();
    assert_eq!(owned.reveals(), Vec::<Value>::new(), "nobody has it yet");
    owned.cut(false);
    assert_eq!(asked.join().unwrap(), Ok(json!({"value": "1234"})));
    wait("the audit", || owned.reveals() == ["sent", "ok"]);
    let again = json!({"label": "PIN", "wait_ms": 0, "request": card["id"]});
    let again = ask(&owned.host, "a", again).join().unwrap().unwrap_err();
    assert!(again.starts_with("secrets_expired"), "{again}");
}

#[test]
fn an_answer_whose_call_went_while_the_link_was_down_waits_for_its_request() {
    let owned = Owned::start();
    let asked = ask(&owned.host, "a", json!({"label": "PIN", "wait_ms": 50_000}));
    let card = owned.card();
    owned.cut(true);
    owned.answer(&card, "1234");
    owned.host.boxes.restart_worker(&container()).unwrap();
    asked.join().unwrap().unwrap_err();
    owned.cut(false);
    owned.host.wait_state(NAME, "running");
    a_moment();
    assert_eq!(owned.reveals(), Vec::<Value>::new());
    let again = json!({"label": "PIN", "wait_ms": 1000, "request": card["id"]});
    assert_eq!(
        ask(&owned.host, "a", again).join().unwrap(),
        Ok(json!({"value": "1234"}))
    );
    wait("the audit", || owned.reveals() == ["sent", "ok"]);
}

#[test]
fn a_read_allowed_once_while_the_link_is_down_is_read_once_it_is_back() {
    const ITEM: &str = "test://Agents/GitHub PAT";
    let owned = Owned::start();
    let vault = Vault::serve_in(&owned.host.worker);
    let mut pending = Value::Null;
    wait("the stand-in waits for confirmation", || {
        pending = owned.call("secret_policy", json!({}))["config_pending"].clone();
        !pending.is_null()
    });
    owned.call("secret_policy_confirm", json!({"hash": pending["hash"]}));
    let policy = json!({"policy": {"agent_vaults": ["test://Agents"]}});
    owned.call("secret_policy_set", policy);

    let read = |wait_ms: u64| {
        let args = json!({"references": [ITEM], "wait_ms": wait_ms});
        call(&owned.host, "a", "secret_reveal", args)
    };
    let asked = read(50_000);
    let card = owned.card();
    owned.cut(true);
    let once = json!({"request": card["id"], "allow": true, "scope": "once"});
    owned.call("secret_decide", once);
    a_moment();
    assert!(
        vault.calls("reveal").is_empty(),
        "nothing is read for nobody"
    );
    assert_eq!(owned.reveals(), Vec::<Value>::new());
    owned.cut(false);
    let answer = asked.join().unwrap().unwrap();
    assert_eq!(answer["values"][0]["value"], vault.value(ITEM));
    wait("the audit", || owned.reveals() == ["sent", "ok"]);
    // Once.
    let more = read(0).join().unwrap().unwrap_err();
    assert!(more.starts_with("secrets_pending"), "{more}");
}
