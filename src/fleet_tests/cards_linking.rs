//! Open requests as a chat reads them, only once it hears of a change, while the
//! computers they are of join, leave and come back.

use super::*;
use vendetta_protocol::{Event, Topic, secrets::Changed};
use vendetta_protocol_rt::Client;

/// A chat of `worker`'s: what it read last, with a read only for a change it hears of.
struct Chat<'a> {
    worker: &'a Worker,
    events: Client,
    shows: Vec<String>,
}

impl<'a> Chat<'a> {
    fn open(worker: &'a Worker) -> Self {
        let events = worker.0.subscribed(&[Topic::Secrets]);
        let mut chat = Self {
            worker,
            events,
            shows: Vec::new(),
        };
        chat.read();
        chat
    }

    fn read(&mut self) {
        let listed = self.worker.owner("secret_requests", json!({}));
        let listed = listed["requests"].as_array().unwrap().iter();
        self.shows = listed
            .map(|card| card["id"].as_str().unwrap().to_owned())
            .collect();
    }

    /// Reads at each change until it shows `ids`.
    fn comes_to(&mut self, ids: &[&str]) {
        let deadline = Instant::now() + WAIT;
        while self.shows != ids {
            assert!(Instant::now() < deadline, "{:?}, not {ids:?}", self.shows);
            if let Some(Event::Secrets { changed }) =
                self.events.next_event(Duration::from_millis(200)).unwrap()
                && changed.contains(&Changed::Requests)
            {
                self.read();
            }
        }
    }
}

/// An agent of `worker` asks the owner for `label`: the request's id there.
fn asks(worker: &Worker, label: &str) -> String {
    let agent = worker.0.start_agent(&worker.0.dir, label);
    let pending = wait(
        || format!("{label} asks"),
        || {
            let ask = json!({"label": label, "wait_ms": 0});
            let pending = worker.0.as_agent(&agent, "secret_ask", ask).unwrap_err();
            Some(format!("{pending:#}")).filter(|pending| pending.contains("request "))
        },
    );
    pending.split("request ").nth(1).unwrap().to_owned()
}

/// Open before its computer joins, or asked after: the chat, there before that
/// computer, shows both.
#[test]
fn a_request_open_when_its_computer_joins_is_shown() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let before = asks(&b, "before");
    let mut chat = Chat::open(&a);
    assert!(chat.shows.is_empty());
    let b_id = b.join(&coordinator, "b");
    let before = vendetta_protocol::worker_prompt(&b_id, &before);
    chat.comes_to(&[&before]);
    let after = vendetta_protocol::worker_prompt(&b_id, &asks(&b, "after"));
    chat.comes_to(&[&before, &after]);
}

/// The other computer's request is told of before this worker's list of computers holds that
/// one, as when the coordinator did not answer for the list: shown once the list comes.
#[test]
fn a_request_read_before_its_computer_is_listed_is_shown_once_it_is() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let id = vendetta_protocol::worker_prompt(&b_id, &asks(&b, "code"));
    let mut chat = Chat::open(&a);
    chat.comes_to(&[&id]);
    a.0.run(|| {
        let kept = crate::worker::coordinator::directory().join("workers.json");
        std::fs::write(kept, r#"{"workers": []}"#).unwrap();
    });
    chat.read();
    assert!(chat.shows.is_empty());
    a.0.run(crate::worker::coordinator::want_workers);
    chat.comes_to(&[&id]);
}

/// The coordinator and the chat's computer start again, and the other computer links only
/// later: what is still open there is shown then, and what was decided meanwhile is not.
#[test]
fn requests_of_a_computer_that_links_after_a_restart_are_shown() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let (open, decided) = (asks(&b, "open"), asks(&b, "decided"));
    let shown = [&open, &decided].map(|id| vendetta_protocol::worker_prompt(&b_id, id));
    Chat::open(&a).comes_to(&[&shown[0], &shown[1]]);

    coordinator.cut();
    let a = a.restart();
    b.owner("secret_decide", json!({"request": decided, "allow": false}));
    let mut chat = Chat::open(&a);
    assert!(chat.shows.is_empty());
    coordinator.restore();
    chat.comes_to(&[&shown[0]]);
}
