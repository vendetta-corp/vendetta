//! Deletions of one conversation at once, whichever ways they are asked for: the
//! second waits for the first, finds it gone, and says so. Another that comes once
//! all is gone says the same, and none of them asks for its chats' deletion again.
//! Two Deletes by `delete_agent`: `app_delete`.

use super::app_delete::{
    Chats, answer, answer_calls, asked, deletions_of, exited_with_a_chat, with_chats,
};
use super::*;
use crate::world::Agent;
use vendetta_agents::agents::deletion::Deleting;
use vendetta_protocol_rt::Client;

/// A deletion the owner confirmed, as it is sent.
type Call = (&'static str, Value);

#[derive(Clone, Copy, Debug)]
enum Way {
    Agent,
    History,
    Selection,
}

struct Chatty {
    worker: Worker,
    service: Client,
    chats: Chats,
    terminals: [Agent; 2],
    _scratch: tempfile::TempDir,
}

impl Chatty {
    fn start() -> Self {
        let (worker, service, scratch) = with_chats();
        let terminals = [worker.0.owner(), worker.0.owner()];
        Self {
            worker,
            service,
            chats: Chats::default(),
            terminals,
            _scratch: scratch,
        }
    }

    fn exited(&self, name: &str) -> String {
        exited_with_a_chat(&self.worker, &self.chats, name)
    }

    fn sent(&self, terminal: usize, (method, params): &Call) -> Result<Value> {
        let terminal = &self.terminals[terminal];
        self.worker.0.as_agent(terminal, method, params.clone())
    }

    /// What `ask` says, and how often it asked the plugin which chats are bound.
    fn answering<R: Send>(&self, ask: impl FnOnce() -> R + Send) -> (R, usize) {
        thread::scope(|scope| {
            let asking = scope.spawn(ask);
            let mut questions = 0;
            while !asking.is_finished() {
                if let Some(question) = asked(&self.service, "chats", Duration::from_millis(50)) {
                    questions += 1;
                    answer(&self.service, question, &self.chats);
                }
            }
            (asking.join().unwrap(), questions)
        })
    }

    /// The deletion of `keys` this way, planned now where it has a plan.
    fn planned(&self, way: Way, keys: &[&str]) -> Call {
        let owner = |method, params| self.sent(0, &(method, params)).unwrap();
        let plan = |key: &str| owner("plan_history_deletion", json!({"id": key}))["plan"].take();
        self.answering(|| match way {
            Way::Agent => ("delete_agent", json!({"agent": keys[0]})),
            Way::History => ("delete_history", json!({"plan": plan(keys[0])})),
            Way::Selection => {
                let entries = keys.iter().map(|key| plan(key)["entries"][0][0].take());
                let entries: Vec<Value> = entries.collect();
                let asked = json!({"targets": [], "entries": entries, "scopes": []});
                let planned = owner("plan_selection", asked);
                ("delete_selection", json!({"plan": planned["plan"]}))
            }
        })
        .0
    }

    /// Runs `first` up to its last question, right before it deletes, after
    /// `questions` in all; then `meanwhile`; then lets it end.
    fn held(&self, first: &Call, questions: usize, meanwhile: impl FnOnce(&dyn Fn())) {
        thread::scope(|scope| {
            let first = scope.spawn(|| self.sent(0, first));
            let mut last = None;
            for _ in 0..questions {
                if let Some(question) = last.take() {
                    answer(&self.service, question, &self.chats);
                }
                last = asked(&self.service, "chats", WAIT);
                assert!(last.is_some(), "it asks less than the one before");
            }
            let last = std::cell::Cell::new(last);
            let go_on = || {
                if let Some(question) = last.take() {
                    answer(&self.service, question, &self.chats);
                }
            };
            meanwhile(&go_on);
            go_on();
            while !first.is_finished() {
                answer_calls(&self.service, "chats", &self.chats);
            }
            succeeded(&first.join().unwrap());
        });
    }

    /// `second` while `first` is held: it waits, then both succeed.
    fn meet(&self, first: &Call, questions: usize, second: &Call) {
        self.held(first, questions, |go_on| {
            thread::scope(|scope| {
                let second = scope.spawn(|| self.sent(1, second));
                // Its own questions, if any, come before its turn.
                while !second.is_finished()
                    && let Some(question) = asked(&self.service, "chats", Duration::from_secs(1))
                {
                    answer(&self.service, question, &self.chats);
                }
                let waits = !second.is_finished();
                go_on();
                while !second.is_finished() {
                    answer_calls(&self.service, "chats", &self.chats);
                }
                assert!(waits, "both deleted at once: {second:?}");
                succeeded(&second.join().unwrap());
            });
        });
    }

    /// The one deletion of `key`'s chat, still for its plugin to carry out.
    fn one_ready(&self, key: &str) -> Value {
        let requests = deletions_of(&self.service, key);
        let [request] = &requests[..] else {
            panic!("{requests:?}")
        };
        assert_eq!(request["state"], "ready", "{request}");
        request.clone()
    }

    /// The plugin deletes the chat of `key`.
    fn chat_goes(&self, key: &str) {
        let request = self.one_ready(key);
        for (expected, next) in [("ready", "uncertain"), ("uncertain", "deleted")] {
            let step = json!({"id": request["id"], "expected": expected, "next": next});
            self.service.call("deletions_transition", step).unwrap();
        }
        self.chats.lock().unwrap().retain(|(chat, ..)| chat != key);
    }
}

fn succeeded(deleted: &Result<Value>) {
    match deleted {
        Ok(deleted) => assert_ne!(deleted["deleted"], false, "{deleted}"),
        Err(error) => panic!("{error:#}"),
    }
}

/// `first` against every way, at once and once all is gone.
fn meets_every_way(first: Way) {
    let all = Chatty::start();
    let alone = all.planned(first, &[&all.exited("alone")]);
    let (deleted, questions) = all.answering(|| all.sent(0, &alone));
    succeeded(&deleted);
    assert!(questions > 0);
    for second in [Way::Agent, Way::History, Way::Selection] {
        let key = all.exited(&format!("twice-{second:?}"));
        let calls = [first, second].map(|way| all.planned(way, &[&key]));
        all.meet(&calls[0], questions, &calls[1]);
        all.chat_goes(&key);
        let (again, _) = all.answering(|| all.sent(1, &calls[1]));
        succeeded(&again);
        let requests = deletions_of(&all.service, &key);
        assert_eq!(requests.len(), 1, "{first:?}, {second:?}: {requests:?}");
    }
}

#[test]
fn a_delete_of_an_agent_meets_every_other() {
    meets_every_way(Way::Agent);
}

#[test]
fn a_delete_from_the_history_meets_every_other() {
    meets_every_way(Way::History);
}

#[test]
fn a_delete_of_a_selection_meets_every_other() {
    meets_every_way(Way::Selection);
}

#[test]
fn two_selections_that_share_a_conversation_each_delete_the_rest() {
    let all = Chatty::start();
    let [x, y, a, b, c] = ["x", "y", "a", "b", "c"].map(|name| all.exited(name));
    let alone = all.planned(Way::Selection, &[&x, &y]);
    let (deleted, questions) = all.answering(|| all.sent(0, &alone));
    succeeded(&deleted);
    let first = all.planned(Way::Selection, &[&a, &b]);
    let second = all.planned(Way::Selection, &[&c, &b]);
    all.meet(&first, questions, &second);
    for key in [&a, &b, &c] {
        all.one_ready(key);
    }
}

/// Auto-delete leaves one whose turn another Delete has, and takes it at a later
/// pass; the others that are due go meanwhile.
#[test]
fn auto_delete_leaves_what_is_being_deleted() {
    // The worker's own passes never come: the test runs them.
    let never = "3600000";
    timers(&[("AUTO_DELETE_FIRST", never), ("AUTO_DELETE_CHECK", never)]);
    let all = Chatty::start();
    let [held, other] = ["held", "other"].map(|name| all.exited(name));
    let due = json!({"agents": [held, other], "ephemeral": true});
    all.sent(0, &("ephemeral_agents", due)).unwrap();
    // Some hours ago, as the history has it.
    let journals = all.worker.state().join("history");
    for file in std::fs::read_dir(&journals).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|end| end != "json") || path.ends_with("deleted.json") {
            continue;
        }
        let mut entries: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for entry in entries.as_array_mut().unwrap() {
            entry["updated_ms"] = json!(entry["updated_ms"].as_i64().unwrap() - 5 * 60 * 60_000);
        }
        std::fs::write(&path, entries.to_string()).unwrap();
    }
    // The folder changed, so no listing of it before is reused.
    let touched = journals.join("touched");
    std::fs::write(&touched, "").unwrap();
    std::fs::remove_file(&touched).unwrap();
    let pass = || {
        all.worker.0.run(|| {
            use vendetta_agents::{agents, terminals::terminal};
            let nowhere = all.worker.state().join("no-tmux");
            let open = agents::handle::Open {
                local_only: true,
                ..Default::default()
            };
            let mut control = agents::handle::open(terminal::open(Some(nowhere)).unwrap(), open);
            let beat = vendetta_protocol_rt::Heartbeat::new("Test", Duration::from_secs(600));
            agents::auto_delete::tick(&mut *control, &beat, false).unwrap()
        })
    };
    // Before that a pass deletes nothing.
    let listed = || all.worker.0.run(crate::control::server::ensure_listed);
    wait(|| "the worker knows its agents".into(), || listed().ok());
    let turn = all.worker.0.run(|| Deleting::now(&held)).unwrap();
    assert_eq!(all.answering(pass).0, std::slice::from_ref(&other));
    assert!(deletions_of(&all.service, &held).is_empty());
    all.worker.0.run(|| drop(turn));
    assert_eq!(all.answering(pass).0, std::slice::from_ref(&held));
    all.one_ready(&held);
    all.one_ready(&other);
}
