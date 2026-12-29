//! A reply shown as it is written, from a stand-in worker's `read_agent_live` to the devices.

use super::plugin::{Reply, Worker, key, wait_for};
use super::*;
use crate::app::BoundChat;
use std::sync::Condvar;

/// What the agent's worker has to say of its reply: answers, each given to one waiting read.
#[derive(Default)]
struct Said {
    answers: Mutex<VecDeque<Reply>>,
    came: Condvar,
    process: AtomicUsize,
}

impl Said {
    /// Waits as the worker does, but a moment only: then nothing is new.
    fn answer(&self, params: &Value) -> Reply {
        let id = &params["id"];
        let answers = self.answers.lock().unwrap();
        let (mut answers, _) = (self.came)
            .wait_timeout_while(answers, Duration::from_millis(200), |all| {
                all.is_empty() || id != "a"
            })
            .unwrap();
        let mine = answers.pop_front_if(|_| id == "a");
        mine.unwrap_or_else(|| {
            Reply::Ok(json!({"id": id, "supported": true, "cursor": params["after"]}))
        })
    }
}

/// The other agents that run, as many as are read along at once.
const OTHERS: usize = 16;

struct Desk {
    fixture: Fixture,
    worker: Arc<Worker>,
    said: Arc<Said>,
    topic: String,
}

impl Desk {
    fn new() -> Self {
        Self::with(false)
    }

    /// One that also follows which agents run, with `teams`.
    fn with(teams: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let said = Arc::new(Said::default());
        let says = said.clone();
        let worker = Worker::serve(path.clone(), move |method, params| match method {
            "list_agents" => {
                let mut agents = vec![
                    json!({"id": "a", "provider": "claude", "conversation_key": key("conversation", &["claude", "s"]),
                        "process_key": format!("p{}", says.process.load(Ordering::Relaxed))}),
                ];
                agents.extend((0..OTHERS).map(|n| {
                    json!({"id": format!("b{n}"), "provider": "claude",
                        "conversation_key": format!("other{n}"), "process_key": format!("q{n}")})
                }));
                Reply::Ok(json!({"agents": agents}))
            }
            "read_agent_live" => says.answer(params),
            _ => Reply::Ok(json!({})),
        });
        let fixture = fixture_in(Some(path.to_str().unwrap()), |options| Options {
            teams,
            ..options
        });
        let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
        let topic = app.create("✓ shop / One", None).unwrap().thread.unwrap();
        std::mem::forget(directory);
        let desk = Self {
            fixture,
            worker,
            said,
            topic,
        };
        desk.binds(&[]);
        desk
    }

    /// The chat has its conversation, and each of `others` that of another agent.
    fn binds(&self, others: &[String]) {
        let bound = |topic: &String, conversation_key| BoundChat {
            topic: topic.clone(),
            conversation_key,
            ..Default::default()
        };
        let mut chats = vec![bound(&self.topic, key("conversation", &["claude", "s"]))];
        let others = others.iter().enumerate();
        chats.extend(others.map(|(n, topic)| bound(topic, format!("other{n}"))));
        self.fixture.hub.lock().set_chats(chats);
    }

    /// Other chats, by their topics.
    fn others(&self, count: usize) -> Vec<String> {
        let (hub, stop) = (self.fixture.hub.clone(), self.fixture.stop.clone());
        let mut app = crate::app::App::with_hub(hub, stop);
        let new = |n| app.create(&format!("✓ shop / Other {n}"), None).unwrap();
        (0..count).map(new).map(|new| new.thread.unwrap()).collect()
    }

    /// `socket` shows these one after another, all told before the first is answered.
    fn clicks(&self, socket: &mut Client, topics: &[&String]) {
        let hub = self.fixture.hub.lock();
        for topic in topics {
            write(socket, json!({"type": "live_text", "topic": topic}));
        }
        drop(hub);
    }

    fn says(&self, answer: Reply) {
        self.said.answers.lock().unwrap().push_back(answer);
        self.said.came.notify_one();
    }

    fn writes(&self, cursor: &str, blocks: Value) {
        self.says(Reply::Ok(
            json!({"id": "a", "supported": true, "cursor": cursor, "blocks": blocks}),
        ));
    }

    fn shows(&self, socket: &mut Client) {
        write(socket, json!({"type": "live_text", "topic": self.topic}));
    }

    fn asked(&self) -> Vec<Value> {
        self.worker.called("read_agent_live")
    }

    /// Until no read comes any more.
    fn ends(&self) {
        wait_for("reads go on", || {
            let asked = self.asked().len();
            // Longer than a read waits here and rests after.
            thread::sleep(Duration::from_millis(700)); // sleep-ok: nothing comes in a window
            (self.asked().len() == asked).then_some(())
        });
    }
}

/// The chat's text as a device holds it, by the blocks told.
#[derive(Default)]
struct Held(Vec<(String, String, Option<String>)>);

impl Held {
    fn takes(&mut self, frame: &Value) {
        if frame["reset"] == true {
            self.0.retain(|(_, _, source)| source.is_some());
        }
        for new in frame["blocks"].as_array().unwrap() {
            let name = new["block"].as_str().unwrap();
            let at = new["at"].as_u64().unwrap() as usize;
            let held = self.0.iter().position(|(held, _, _)| held == name);
            if new["gone"] == true {
                self.0.retain(|(held, _, _)| held != name);
                continue;
            }
            let held = held.unwrap_or_else(|| {
                assert_eq!(at, 0, "{frame}");
                self.0.push((name.to_owned(), String::new(), None));
                self.0.len() - 1
            });
            let (_, text, source) = &mut self.0[held];
            text.truncate(at);
            assert_eq!(text.len(), at, "a gap before {frame}");
            text.push_str(new["text"].as_str().unwrap());
            *source = new["source"].as_str().map(str::to_owned);
        }
    }

    fn until(&mut self, socket: &mut Client, texts: &[(&str, Option<&str>)]) {
        loop {
            let held = self
                .0
                .iter()
                .map(|(_, text, source)| (text.as_str(), source.as_deref()));
            if held.eq(texts.iter().copied()) {
                return;
            }
            self.takes(&next_of(socket, "reply_text"));
        }
    }
}

#[test]
fn one_reader_tells_every_device_that_shows_the_chat_and_ends_with_the_last() {
    let desk = Desk::new();
    let (mut first, _, snapshot) = pair(&desk.fixture);
    assert_eq!(snapshot["features"]["live_text"], true);
    let (mut other, _, _) = pair(&desk.fixture);
    let (mut held, mut late) = (Held::default(), Held::default());
    desk.shows(&mut first);
    desk.writes("1", json!([{"block": "k.7", "at": 0, "text": "Héll"}]));
    held.until(&mut first, &[("Héll", None)]);
    // One who comes in the middle gets it whole, and both the rest.
    desk.shows(&mut other);
    late.until(&mut other, &[("Héll", None)]);
    desk.writes(
        "2",
        json!([
            {"block": "k.7", "at": 5, "text": "o", "source": "row"},
            {"block": "k.8", "at": 0, "text": "Next"},
            {"block": "k.6", "at": 3, "text": "of one never begun"},
        ]),
    );
    for (held, socket) in [(&mut held, &mut first), (&mut late, &mut other)] {
        held.until(socket, &[("Héllo", Some("row")), ("Next", None)]);
    }
    desk.writes(
        "3",
        json!([{"block": "k.8", "at": 0, "text": "", "gone": true}]),
    );
    held.until(&mut first, &[("Héllo", Some("row"))]);
    let asked = desk.asked();
    assert!(asked.iter().all(|asked| asked["id"] == "a"), "{asked:?}");
    assert_eq!(desk.worker.called("list_agents").len(), 1);

    // One leaves the chat, the other its connection.
    write(&mut first, json!({"type": "live_text"}));
    let over = next_of(&mut first, "reply_text");
    assert_eq!(
        (&over["reset"], &over["blocks"]),
        (&json!(true), &json!([]))
    );
    desk.writes("4", json!([{"block": "k.9", "at": 0, "text": "More"}]));
    late.until(&mut other, &[("Héllo", Some("row")), ("More", None)]);
    drop(other);
    desk.ends();
    // Nothing of it is among the events, which are replayed and saved.
    let snapshot = (desk.fixture.hub.lock()).snapshot_text("d", Default::default());
    assert!(!snapshot.contains("Héll") && !snapshot.contains("More"));
}

#[test]
fn a_chat_left_and_shown_again_at_once_goes_on_whole() {
    let desk = Desk::new();
    let other = desk.others(1).remove(0);
    let (mut socket, _, _) = pair(&desk.fixture);
    desk.shows(&mut socket);
    desk.writes("1", json!([{"block": "k.1", "at": 0, "text": "Still"}]));
    Held::default().until(&mut socket, &[("Still", None)]);
    desk.clicks(&mut socket, &[&other, &desk.topic]);
    desk.writes(
        "2",
        json!([{"block": "k.1", "at": 5, "text": " going", "source": "row"}]),
    );
    let mut held = Held::default();
    // It fails on what goes on from text the device was told to drop.
    while held.0.first().is_none_or(|(_, _, source)| source.is_none()) {
        let told = next_of(&mut socket, "reply_text");
        if told["topic"] == desk.topic {
            held.takes(&told);
        }
    }
    assert_eq!(held.0[0].1, "Still going");
}

#[test]
fn a_chat_that_found_no_free_reader_gets_one_as_another_ends() {
    let desk = Desk::new();
    let others = desk.others(OTHERS);
    desk.binds(&others);
    let (mut socket, _, _) = pair(&desk.fixture);
    let mut topics: Vec<&String> = others.iter().collect();
    topics.push(&desk.topic);
    desk.clicks(&mut socket, &topics);
    desk.writes("1", json!([{"block": "k.1", "at": 0, "text": "Here"}]));
    let is_told = |told: Value| told["topic"] == desk.topic && told["blocks"] != json!([]);
    while !is_told(next_of(&mut socket, "reply_text")) {}
}

#[test]
fn a_new_chat_is_read_once_it_has_its_conversation() {
    let desk = Desk::new();
    desk.fixture.hub.lock().set_chats(Vec::new());
    let (mut socket, _, _) = pair(&desk.fixture);
    desk.shows(&mut socket);
    next_of(&mut socket, "reply_text");
    assert!(desk.asked().is_empty());
    desk.binds(&[]);
    desk.writes("1", json!([{"block": "k.1", "at": 0, "text": "First"}]));
    Held::default().until(&mut socket, &[("First", None)]);
}

#[test]
fn an_agent_without_live_text_is_asked_once_until_another_process_runs_the_chat() {
    let desk = Desk::with(true);
    let none = || Reply::Ok(json!({"id": "a", "supported": false}));
    desk.says(none());
    let (mut socket, _, _) = pair(&desk.fixture);
    desk.shows(&mut socket);
    let first = next_of(&mut socket, "reply_text");
    assert_eq!(first["blocks"], json!([]));
    wait_for("not asked", || (desk.asked().len() == 1).then_some(()));
    desk.ends();
    // Listed again as it is.
    desk.worker.emit("agents");
    desk.ends();
    assert_eq!(desk.asked().len(), 1);
    desk.said.process.store(1, Ordering::Relaxed);
    desk.writes("1", json!([{"block": "k.1", "at": 0, "text": "Now"}]));
    desk.worker.emit("agents");
    Held::default().until(&mut socket, &[("Now", None)]);
}

#[test]
fn a_read_that_fails_leaves_no_text_behind_and_is_made_again() {
    // SAFETY: tests run one per process.
    unsafe { std::env::set_var("VENDETTA_TEST_LIVE_TEXT_AGAIN_MS", "100") };
    let desk = Desk::new();
    let (mut socket, _, _) = pair(&desk.fixture);
    let mut held = Held::default();
    desk.shows(&mut socket);
    desk.writes("1", json!([{"block": "k.1", "at": 0, "text": "Before"}]));
    held.until(&mut socket, &[("Before", None)]);
    // As after `/clear`, or with the computer away.
    desk.says(Reply::Err(
        "Agent closed or restarted; refresh list_agents".into(),
    ));
    held.until(&mut socket, &[]);
    desk.writes("2", json!([{"block": "k.1", "at": 0, "text": "After"}]));
    held.until(&mut socket, &[("After", None)]);
    // From a new listing, and not with the cursor of before.
    let asked = desk.asked();
    assert!(
        asked
            .iter()
            .filter(|asked| asked["after"].is_null())
            .count()
            >= 2
    );
    assert!(desk.worker.called("list_agents").len() >= 2);
    // The worker's helper is another one: what was open there starts over.
    desk.says(Reply::Ok(
        json!({"id": "a", "supported": true, "cursor": "n.1", "reset": true,
        "blocks": [{"block": "n.1", "at": 0, "text": "Anew"}]}),
    ));
    held.until(&mut socket, &[("Anew", None)]);
}

#[test]
fn a_device_that_does_not_ask_hears_nothing_and_a_slow_one_gets_what_is_there_then() {
    let desk = Desk::new();
    let (mut quiet, _, _) = pair(&desk.fixture);
    let (mut slow, _, _) = pair(&desk.fixture);
    desk.shows(&mut slow);
    let mut text = String::new();
    for n in 0..8 {
        let at = text.len();
        text.push_str(&format!("piece {n} "));
        desk.writes(
            &n.to_string(),
            json!([{"block": "k.1", "at": at, "text": &text[at..]}]),
        );
    }
    wait_for("not all read", || {
        desk.asked()
            .iter()
            .any(|asked| asked["after"] == "7")
            .then_some(())
    });
    // Nothing waits for it among what is queued for connections.
    assert!(desk.fixture.hub.lock().direct.is_empty());
    let mut held = Held::default();
    held.until(&mut slow, &[(&text, None)]);
    write(&mut quiet, json!({"type": "ping"}));
    loop {
        let told = next(&mut quiet);
        assert_ne!(told["type"], "reply_text");
        if told["type"] == "pong" {
            break;
        }
    }
}
