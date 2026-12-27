//! The owner deletes a chat whose computer is off: it waits for that computer,
//! every app sees it wait and can take it back, and it goes, with both copies
//! of its history, once the computer confirmed it. One it keeps stays, with why.

use super::delete_elsewhere::end;
use super::message_logs::{Copies, agent, gone, holds};
use super::*;
use std::sync::mpsc;
use vendetta_protocol::worker_key;

/// The deletions `worker` shows, each `(conversation, state, reason)`.
fn waiting(worker: &Worker) -> Vec<(String, String, Option<String>)> {
    let listed = worker.call("waiting_deletions", json!({}));
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let mut waiting: Vec<_> = listed["deletions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            let key = text(&one["conversation_key"]).unwrap();
            (key, text(&one["state"]).unwrap(), text(&one["reason"]))
        })
        .collect();
    waiting.sort();
    waiting
}

/// Waits until `worker` shows `expected`: conversations, each with its state.
fn shows(worker: &Worker, expected: &[(&str, &str)]) {
    let mut expected: Vec<_> = expected.to_vec();
    expected.sort_unstable();
    wait(
        || format!("{expected:?} wait, not {:?}", waiting(worker)),
        || {
            let now = waiting(worker);
            let now: Vec<_> = now.iter().map(|one| (&*one.0, &*one.1)).collect();
            (now == expected).then_some(())
        },
    );
}

fn off(coordinator: &Coordinator, name: &str) {
    use vendetta_protocol::rpc::coordinator::WorkerState;
    wait(
        || format!("{name} is off"),
        || {
            let workers = coordinator.world.workers().unwrap();
            let worker = workers.iter().find(|worker| worker.name == name)?;
            (worker.state != WorkerState::Linked).then_some(())
        },
    );
}

/// Joins `worker` past the relay, so that its link stays when others' are cut.
fn join_directly(worker: &Worker, coordinator: &Coordinator, name: &str) {
    let code = coordinator.invite(name);
    (worker.0)
        .enroll(&coordinator.direct, &code, Some(name), &[])
        .unwrap();
    worker.0.linked_to(&coordinator.world, name);
}

/// How `listing` of `worker` shows conversation `key`'s deletion, once it lists it.
fn row(worker: &Worker, key: &str) -> Option<Value> {
    let listed = worker.call("list_agents", json!({}));
    let mut agents = listed["agents"].as_array()?.iter();
    let own = agents.find(|one| one["conversation_key"] == key)?;
    Some(own["deletion"].clone())
}

/// Workers A, whose apps the owner uses, and B, whose link alone can be cut.
struct Pair {
    coordinator: Coordinator,
    a: Worker,
    b: Worker,
    b_id: String,
}

impl Pair {
    fn start() -> Self {
        // What is deleted and still has its transcript is not read again.
        timers(&[
            ("MESSAGE_LOG_LIST", "300"),
            ("DELETION_AGAIN", "200"),
            ("DELETION_ALERT", "500"),
        ]);
        let coordinator = Coordinator::start("");
        let a = Worker::start("a", "");
        join_directly(&a, &coordinator, "a");
        let b = Worker::start("b", "");
        let b_id = b.join(&coordinator, "b");
        Self {
            coordinator,
            a,
            b,
            b_id,
        }
    }

    /// B's `conversation` as A names it.
    fn there(&self, conversation: &str) -> String {
        worker_key(&self.b_id, conversation).unwrap()
    }

    /// Waits until the coordinator has these words of B's too.
    fn copied(&self, words: &[&str]) {
        Copies(&self.coordinator).same(&self.b, &self.b_id, words);
    }

    fn cut(&self) {
        self.coordinator.cut();
        off(&self.coordinator, "b");
    }

    /// The owner deletes `key` on A while B is off: it waits.
    fn delete(&self, key: &str) -> Value {
        let answer = self.a.owner("delete_agent", json!({"agent": key}));
        assert_eq!(answer["deleted"], false, "{answer}");
        assert!(answer["rejected"].is_null(), "{answer}");
        assert_eq!(answer["deletion"]["state"], "waits", "{answer}");
        answer["deletion"].clone()
    }

    /// B is back and keeps `key`, its own `conversation`, for `reason`: the chat
    /// stays with all its words, and the owner is alerted once.
    fn kept(&self, key: &str, conversation: &str, reason: &str, words: &[&str]) {
        let Self { a, b, .. } = self;
        shows(a, &[(key, "refused")]);
        let why = waiting(a)[0].2.clone().unwrap();
        assert!(why.contains(reason), "{why}");
        for (worker, key) in [(a, key), (b, conversation)] {
            wait(
                || "its row says that it is not deleted".into(),
                || (row(worker, key)?["state"] == "refused").then_some(()),
            );
        }
        self.copied(words);
        let alert = wait(|| "the owner is alerted".into(), || alerts(b).pop());
        let said = alert["text"].as_str().unwrap();
        assert!(said.starts_with("Not deleted: it "), "{said}");
        assert!(said.contains(&reason[3..]), "{said}");
        assert_eq!(alert["conversation_key"], conversation, "{alert}");
        // Linked again, it is asked for nothing, and nobody hears of it again.
        self.cut();
        self.coordinator.restore();
        b.0.linked_to(&self.coordinator.world, "b");
        let (_other, other) = agent(b, "other", "words-of-another");
        self.copied(&["words-of-another"]);
        let other = self.there(&other);
        wait(
            || "A lists the other as any chat".into(),
            || row(a, &other).filter(Value::is_null),
        );
        shows(a, &[(key, "refused")]);
        assert_eq!(alerts(b).len(), 1);
    }
}

/// The alerts of `worker` that say a chat was not deleted.
fn alerts(worker: &Worker) -> Vec<Value> {
    let listed = worker.call("alerts", json!({}));
    let mut alerts = listed["alerts"].as_array().cloned().unwrap_or_default();
    alerts.retain(|alert| {
        let text = alert["text"].as_str().unwrap_or_default();
        text.starts_with("Not deleted: ")
    });
    alerts
}

#[test]
fn a_chat_at_rest_goes_once_its_computer_is_back() {
    let pair = Pair::start();
    let (_goes, goes) = agent(&pair.b, "goes", "words-that-go");
    let (_back, back) = agent(&pair.b, "back", "words-taken-back");
    let said = ["words-that-go", "words-taken-back"];
    pair.copied(&said);
    Copies(&pair.coordinator).transcripts(&pair.b, &pair.b_id, &said);
    let [there, back] = [&goes, &back].map(|key| pair.there(key));
    pair.cut();

    // An agent's word does not wait: only the owner's.
    let a = &pair.a;
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let by_agent = (a.0).as_agent(&caller, "delete_agent", json!({"agent": there}));
    let by_agent = by_agent.map_or_else(|error| format!("{error:#}"), |answer| answer.to_string());
    assert!(!by_agent.contains("asked_ms"), "{by_agent}");
    assert_eq!(waiting(a), []);

    // From another app too, it is the same one.
    let first = pair.delete(&there);
    assert_eq!(pair.delete(&there), first);
    pair.delete(&back);
    let both = [(there.as_str(), "waits"), (back.as_str(), "waits")];
    shows(a, &both);
    // It shows after a restart, and nothing is deleted anywhere.
    let Pair {
        coordinator,
        a,
        b,
        b_id,
    } = pair;
    let a = a.restart();
    shows(&a, &both);
    a.0.linked_to(&coordinator.world, "a");
    let copies = Copies(&coordinator);
    for words in said {
        assert!(
            copies.holds(words) && copies.session_says(&b_id, words),
            "{words}"
        );
    }
    let taken = wait(
        || "one is taken back".into(),
        || (a.try_owner("take_back_deletion", json!({"agent": back}))).ok(),
    );
    assert_eq!(taken, json!({"taken_back": true}));
    shows(&a, &both[..1]);

    coordinator.restore();
    let log = b.state().join("log");
    gone("the chat, on both", || {
        holds(&log, "words-that-go")
            || copies.holds("words-that-go")
            || copies.session_says(&b_id, "words-that-go")
    });
    shows(&a, &[]);
    assert!(row(&b, &goes).is_none());
    // The other is as before.
    wait(
        || "the one taken back stays".into(),
        || row(&a, &back).filter(Value::is_null),
    );
    copies.same(&b, &b_id, &["words-taken-back"]);
    copies.transcripts(&b, &b_id, &["words-taken-back"]);
    assert_eq!(alerts(&b).len(), 0);
}

/// It was at work as its computer went off, and goes on there as the same process.
#[test]
fn an_agent_at_work_when_its_computer_is_back_keeps_its_chat() {
    let pair = Pair::start();
    let (works, conversation) = agent(&pair.b, "works", "words-at-work");
    pair.copied(&["words-at-work"]);
    pair.b.0.status(&works, json!({"state": "running"}));
    let there = pair.there(&conversation);
    pair.cut();
    pair.delete(&there);
    pair.coordinator.restore();
    pair.kept(&there, &conversation, "It is working", &["words-at-work"]);
    assert!(works.alive());

    // Deleted again once it is done.
    pair.b.0.answer_record(&works, "done");
    pair.b.0.status(&works, json!({"state": "idle"}));
    let deleted = wait(
        || "it is deleted now".into(),
        || {
            let answer = pair.a.try_owner("delete_agent", json!({"agent": there}));
            answer.ok().filter(|answer| answer["deleted"] == true)
        },
    );
    assert!(deleted["deletion"].is_null(), "{deleted}");
    shows(&pair.a, &[]);
    shows(&pair.b, &[]);
}

/// Its computer's worker starts anew, and is asked before it knows its agents: that is no
/// answer yet. Nor has an agent ended that runs where the worker does not see it.
#[test]
fn a_chat_whose_agent_is_not_listed_yet_or_at_all_stays() {
    timers(&[("DELETION_AGAIN", "200"), ("DELETION_ALERT", "500")]);
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var("VENDETTA_TEST_WORKER_STARTING_MS", "120000") };
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    join_directly(&a, &coordinator, "a");
    let asker = StandIn::join(&coordinator, "asker");
    let asker = asker.link(&coordinator, refuse_all());
    let b = Worker::with_tmux("b", None, |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let folder = b.0.dir.join("works");
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let works = (b.0).start_agent_in_tmux(b.tmux_socket(), "Work", &folder, "works");
    b.0.reply(&works, "words-at-work");
    b.0.status(&works, json!({"state": "running"}));
    let conversation = wait(
        || "it is listed at work".into(),
        || {
            let listed = b.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let own = agents.find(|one| one["pid"] == works.pid && one["state"] == "running")?;
            own["conversation_key"].as_str().map(str::to_owned)
        },
    );
    let there = worker_key(&b_id, &conversation).unwrap();
    Copies(&coordinator).same(&b, &b_id, &["words-at-work"]);
    coordinator.cut();
    off(&coordinator, "b");
    let answer = a.owner("delete_agent", json!({"agent": there}));
    assert_eq!(answer["deletion"]["state"], "waits", "{answer}");

    // Back, its worker looks at another tmux server, and waits for a harness.
    b.0.stop_now().unwrap();
    let config = std::fs::read_to_string(b.0.config()).unwrap();
    let socket = b.tmux_socket().to_str().unwrap().to_owned();
    std::fs::write(b.0.config(), config.replace(&socket, "/nowhere/tmux.sock")).unwrap();
    let b = b.restart();
    use vendetta_agents::agents::harness_plugins::{await_declared, configure, undeclared};
    b.0.run(|| {
        let kept = vendetta_protocol_rt::state_directory().join("harnesses");
        configure(&kept, &["harness-late".to_owned()], &[]);
        await_declared(std::time::Instant::now() + Duration::from_secs(600));
        crate::control::server::begin_listing();
        assert!(undeclared());
    });
    coordinator.restore();
    b.0.linked_to(&coordinator.world, "b");
    let ask = json!({"key": there, "method": "delete_agent", "request_id": "once",
        "params": {"agent": there}});
    let starting = asker.call("fleet_call", ask.clone()).unwrap_err();
    let starting = format!("{starting:#}");
    assert!(starting.starts_with("worker_starting: "), "{starting}");
    let open = waiting(&a);
    assert!(open.len() == 1 && open[0].1 != "refused", "{open:?}");
    assert_eq!(alerts(&b).len(), 0);

    // It knows all it will ever see, and the coordinator asks again by itself.
    b.0.run(|| await_declared(std::time::Instant::now()));
    shows(&a, &[(&there, "refused")]);
    let why = waiting(&a)[0].2.clone().unwrap();
    assert!(why.starts_with("It still runs"), "{why}");
    wait(
        || "the owner is alerted".into(),
        || (alerts(&b).len() == 1).then_some(()),
    );
    let same = asker.call("fleet_call", ask).unwrap();
    assert_eq!(same["reason"], why, "{same}");
    assert!(works.alive());
    assert!(holds(&b.state().join("log"), "words-at-work"));
    assert!(Copies(&coordinator).holds("words-at-work"));
}

/// Somebody wrote to it there after the owner deleted it, and it rests again.
#[test]
fn a_chat_used_again_before_its_computer_is_back_stays() {
    let pair = Pair::start();
    let (used, conversation) = agent(&pair.b, "used", "words-of-the-used");
    pair.copied(&["words-of-the-used"]);
    let there = pair.there(&conversation);
    pair.cut();
    pair.delete(&there);
    pair.b.0.prompt_record(&used, "used-on-another-way");
    pair.b.0.answer_record(&used, "answered-there");
    pair.coordinator.restore();
    let said = ["words-of-the-used", "used-on-another-way"];
    pair.kept(&there, &conversation, "It was used after that", &said);
    assert!(used.alive());

    // The owner puts that away: it is a chat as any other.
    pair.a.owner("take_back_deletion", json!({"agent": there}));
    shows(&pair.a, &[]);
    shows(&pair.b, &[]);
    assert!(Copies(&pair.coordinator).holds("words-of-the-used"));
}

/// Somebody took up both again there without a word: one still runs, the other was
/// closed.
#[test]
fn a_chat_started_again_before_its_computer_is_back_stays() {
    let pair = Pair::start();
    let (runs, first) = agent(&pair.b, "runs", "words-of-the-running");
    let (closed, second) = agent(&pair.b, "closed", "words-of-the-closed");
    let said = ["words-of-the-running", "words-of-the-closed"];
    pair.copied(&said);
    end(&pair.b, &runs, &first);
    end(&pair.b, &closed, &second);
    let [there, ended] = [&first, &second].map(|key| pair.there(key));
    pair.cut();
    pair.delete(&there);
    pair.delete(&ended);
    let again = |name: &str| {
        let agent = pair.b.0.start_agent(&pair.b.0.dir.join(name), name);
        pair.b.0.status(&agent, json!({"state": "idle"}));
        agent
    };
    let (runs, closed) = (again("runs"), again("closed"));
    wait(
        || "both run again".into(),
        || {
            let listed = pair.b.call("list_agents", json!({}));
            let agents = listed["agents"].as_array()?;
            let run = |pid| agents.iter().any(|one| one["pid"] == pid);
            (run(runs.pid) && run(closed.pid)).then_some(())
        },
    );
    end(&pair.b, &closed, &second);
    pair.coordinator.restore();
    shows(&pair.a, &[(&there, "refused"), (&ended, "refused")]);
    for (key, _, why) in waiting(&pair.a) {
        assert_eq!(
            why.as_deref(),
            Some("It was started again after that"),
            "{key}"
        );
    }
    let alerts = wait(
        || "the owner is alerted of both".into(),
        || Some(alerts(&pair.b)).filter(|alerts| alerts.len() == 2),
    );
    let text = "Not deleted: it was started again after that.";
    assert!(alerts[0]["text"].as_str().unwrap().starts_with(text));
    pair.copied(&said);
    assert!(runs.alive());
}

/// The owner's deletion of an ended chat takes a kept one too, but not one they
/// keep on its computer after they asked, or may have.
#[test]
fn a_chat_kept_before_its_computer_is_back_stays() {
    let pair = Pair::start();
    let (ended, conversation) = agent(&pair.b, "kept", "words-kept");
    pair.copied(&["words-kept"]);
    end(&pair.b, &ended, &conversation);
    let there = pair.there(&conversation);
    pair.cut();
    let args = json!({"agent": there, "exited": true});
    let answer = pair.a.owner("delete_agent", args.clone());
    assert_eq!(answer["deletion"]["state"], "waits", "{answer}");
    let keep = |kept: bool| {
        let keep = json!({"agents": [conversation], "kept": kept});
        pair.b.owner("keep_agents", keep);
    };
    keep(true);
    pair.coordinator.restore();
    shows(&pair.a, &[(&there, "refused")]);
    let why = waiting(&pair.a)[0].2.clone().unwrap();
    assert!(why.contains("It is kept"), "{why}");
    let alert = wait(|| "the owner is alerted".into(), || alerts(&pair.b).pop());
    let said = alert["text"].as_str().unwrap();
    assert!(said.starts_with("Not deleted: it is kept"), "{said}");
    pair.copied(&["words-kept"]);

    // Kept no longer, it goes as they delete it again.
    keep(false);
    let answer = pair.a.owner("delete_agent", args);
    assert_eq!(answer["deleted"], true, "{answer}");
    shows(&pair.a, &[]);
    let copies = Copies(&pair.coordinator);
    gone("its copy", || copies.holds("words-kept"));
}

/// Removing the computer confirms what waited for it: the copy goes. What is on
/// the computer itself stays there.
#[test]
fn a_chat_goes_as_its_computer_is_removed_for_good() {
    let pair = Pair::start();
    let (_goes, goes) = agent(&pair.b, "goes", "words-that-go");
    let (_stays, _) = agent(&pair.b, "stays", "words-that-stay");
    let said = ["words-that-go", "words-that-stay"];
    pair.copied(&said);
    Copies(&pair.coordinator).transcripts(&pair.b, &pair.b_id, &said);
    let goes = pair.there(&goes);
    pair.cut();
    pair.delete(&goes);
    shows(&pair.a, &[(&goes, "waits")]);
    (pair.coordinator).call("coordinator_remove", json!({"id": pair.b_id}));
    shows(&pair.a, &[]);
    let copies = Copies(&pair.coordinator);
    gone("its copy", || {
        copies.holds("words-that-go") || copies.session_says(&pair.b_id, "words-that-go")
    });
    assert!(copies.holds("words-that-stay"));
    assert!(holds(&pair.b.state().join("log"), "words-that-go"));
    // Every app hears that it was deleted, and its row is gone.
    let listed = (pair.a).owner("list_history", json!({"conversation_keys": [goes]}));
    assert_eq!(listed["deleted"][0]["conversation_key"], goes.as_str());
    assert!(row(&pair.a, &goes).is_none());
    // No deletion waits for a computer that is not the owner's any more.
    let refused = (pair.a).try_owner("delete_agent", json!({"agent": goes}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(waiting(&pair.a), []);
}

/// The coordinator ended as it removed the computer, before it knew that this
/// confirmed the deletions: it settles that as it starts again.
#[test]
fn a_removal_cut_short_leaves_no_deletion_waiting() {
    let pair = Pair::start();
    let (_goes, goes) = agent(&pair.b, "goes", "words-that-go");
    pair.copied(&["words-that-go"]);
    pair.cut();
    pair.delete(&pair.there(&goes));
    let state = vendetta_coordinator::coordinator::state_directory;
    let state = pair.coordinator.world.run(state);
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        let done = std::process::Command::new("cp")
            .arg("-R")
            .args([from, to])
            .status();
        assert!(done.unwrap().success());
    };
    let before = tempfile::tempdir().unwrap();
    let before = before.path().join("state");
    copy(&state, &before);
    (pair.coordinator).call("coordinator_remove", json!({"id": pair.b_id}));

    // One that has the removal, and of the deletions what was before it.
    let settles = |removed: bool| {
        let world = crate::world::coordinator::Coordinator::start_on("again", "", &[], |to| {
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            assert!(!to.exists());
            copy(&before, to);
            if removed {
                copy(&state.join("workers.json"), &to.join("workers.json"));
            }
        });
        let state = world.run(vendetta_coordinator::coordinator::state_directory);
        let list = move || {
            let kept = std::fs::read(state.join("waiting-deletions.json")).unwrap();
            let kept: Value = serde_json::from_slice(&kept).unwrap();
            kept["value"].as_array().unwrap().len()
        };
        (Coordinator::of(world), list)
    };
    let (coordinator, waiting) = settles(true);
    wait(|| "none waits".into(), || (waiting() == 0).then_some(()));
    let copies = Copies(&coordinator);
    gone("its copy", || copies.holds("words-that-go"));
    // Without the removal it waits on.
    let (coordinator, waiting) = settles(false);
    assert_eq!(waiting(), 1);
    assert!(Copies(&coordinator).holds("words-that-go"));
}

/// A worker that deleted it goes off before its copy on the coordinator went: that
/// goes with the worker's own word, or with the worker.
#[test]
fn a_deletion_stays_until_the_copy_is_gone_too() {
    use vendetta_message_log::{Chat, Content, Entry, Kind, Log, Source};
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let folder = tempfile::tempdir().unwrap();
    let mut log = Log::open(folder.path(), super::message_logs::ROOM).unwrap();
    for (id, text) in [("one", "words-of-one"), ("two", "words-of-two")] {
        log.put_chat(&Chat {
            id: id.into(),
            home: b.id.clone(),
            term: 1,
            harness: "fixture".into(),
            conversation: Some(id.into()),
            project: None,
            title: None,
            created_ms: 1,
            read_n: 0,
            muted: false,
            moved_from: None,
        })
        .unwrap();
        let said = Entry {
            source: Source {
                id: id.into(),
                part: 0,
            },
            kind: Kind::Reply,
            request: None,
            content: Content {
                text: text.into(),
                ..Default::default()
            },
        };
        log.append(id, &[said], None).unwrap();
    }
    let deletes: Answer = Arc::new(|method, params| match method {
        "delete_agent" => Ok(json!({"agent": params["agent"], "deleted": true})),
        _ => bail!("The stand-in serves no {method}"),
    });
    let copies = Copies(&coordinator);
    let changes = log.changes(None, 99, usize::MAX).unwrap();
    let link = b.link(&coordinator, deletes.clone());
    link.call("log_copy", json!({"changes": changes})).unwrap();
    drop(link);
    off(&coordinator, "b");
    assert!(copies.holds("words-of-one") && copies.holds("words-of-two"));

    let [one, two] = ["one", "two"].map(|session| {
        let key = vendetta_protocol::conversation_key("", "fixture", 0, "", session);
        worker_key(&b.id, &key).unwrap()
    });
    for key in [&one, &two] {
        a.owner("delete_agent", json!({"agent": key}));
    }
    let deleted = || {
        let state = vendetta_coordinator::coordinator::state_directory;
        let kept = coordinator.world.run(state).join("waiting-deletions.json");
        let kept: Value = serde_json::from_slice(&std::fs::read(kept).unwrap()).unwrap();
        let kept = kept["value"].as_array().unwrap();
        kept.len() == 2 && kept.iter().all(|one| one["deleted"] == true)
    };
    let link = b.link(&coordinator, deletes);
    wait(
        || "both are deleted there".into(),
        || deleted().then_some(()),
    );
    shows(&a, &[(&one, "sent"), (&two, "sent")]);
    assert!(copies.holds("words-of-one") && copies.holds("words-of-two"));

    log.delete_chat("one").unwrap();
    let gone_there = log.gone(0, 99).unwrap();
    link.call("log_delete", json!({"gone": gone_there}))
        .unwrap();
    shows(&a, &[(&two, "sent")]);
    assert!(!copies.holds("words-of-one") && copies.holds("words-of-two"));
    drop(link);
    off(&coordinator, "b");
    shows(&a, &[(&two, "sent")]);
    coordinator.call("coordinator_remove", json!({"id": b.id}));
    shows(&a, &[]);
    gone("the copy", || copies.holds("words-of-two"));
}

/// The chat runs again there, and is copied here, before "deleted" is heard: that deletion is
/// over, and the owner's next one is another.
#[test]
fn a_deletion_ends_though_its_chat_runs_again_before_the_answer() {
    use vendetta_message_log::{Chat, Log};
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let folder = tempfile::tempdir().unwrap();
    let mut log = Log::open(folder.path(), super::message_logs::ROOM).unwrap();
    let chat = |id: &str| Chat {
        id: id.into(),
        home: b.id.clone(),
        term: 1,
        harness: "fixture".into(),
        conversation: Some("one".into()),
        project: None,
        title: None,
        created_ms: 1,
        read_n: 0,
        muted: false,
        moved_from: None,
    };
    log.put_chat(&chat("old")).unwrap();
    let first = log.changes(None, 99, usize::MAX).unwrap();
    let at = first.to.clone();
    let quiet: Answer = Arc::new(|method, _| bail!("The stand-in serves no {method}"));
    let link = b.link(&coordinator, quiet.clone());
    link.call("log_copy", json!({"changes": first})).unwrap();
    drop(link);
    off(&coordinator, "b");
    let key = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let there = worker_key(&b.id, &key).unwrap();
    a.owner("delete_agent", json!({"agent": there}));

    let (go, answers) = mpsc::channel::<()>();
    let answers = Mutex::new(answers);
    let held: Answer = Arc::new(move |method, params| match method {
        "delete_agent" => {
            let _ = answers.lock().unwrap().recv();
            Ok(json!({"agent": params["agent"], "deleted": true}))
        }
        _ => bail!("The stand-in serves no {method}"),
    });
    let link = b.link(&coordinator, held);
    shows(&a, &[(&there, "sent")]);
    log.delete_chat("old").unwrap();
    log.put_chat(&chat("new")).unwrap();
    let gone_there = log.gone(0, 99).unwrap();
    link.call("log_delete", json!({"gone": gone_there}))
        .unwrap();
    let next = log.changes(Some(&at), 99, usize::MAX).unwrap();
    link.call("log_copy", json!({"changes": next})).unwrap();
    shows(&a, &[(&there, "sent")]);
    go.send(()).unwrap();
    shows(&a, &[]);

    drop(link);
    off(&coordinator, "b");
    let again = a.owner("delete_agent", json!({"agent": there}));
    assert_eq!(again["deletion"]["state"], "waits", "{again}");
    shows(&a, &[(&there, "waits")]);
}

/// Another Delete of the chat has its turn there for longer than one waits: it is asked for
/// again, not said to be refused, and goes once.
#[test]
fn a_deletion_waits_for_another_that_goes_on_there() {
    use vendetta_agents::agents::deletion::Deleting;
    timers(&[("DELETE_TURN", "100")]);
    let pair = Pair::start();
    let (_goes, goes) = agent(&pair.b, "goes", "words-that-go");
    pair.copied(&["words-that-go"]);
    let there = pair.there(&goes);
    pair.cut();
    pair.delete(&there);
    let request = || {
        let state = vendetta_coordinator::coordinator::state_directory;
        let kept = pair.coordinator.world.run(state);
        let kept = std::fs::read(kept.join("waiting-deletions.json")).unwrap();
        let kept: Value = serde_json::from_slice(&kept).unwrap();
        kept["value"][0]["id"].clone()
    };
    let first = request();
    let turn = pair.b.0.run(|| Deleting::now(&goes)).unwrap();
    pair.coordinator.restore();
    wait(
        || "it is asked for anew".into(),
        || (request() != first).then_some(()),
    );
    shows(&pair.a, &[(&there, "sent")]);
    pair.b.0.run(|| drop(turn));
    shows(&pair.a, &[]);
    let copies = Copies(&pair.coordinator);
    gone("its copy", || copies.holds("words-that-go"));
    assert!(row(&pair.b, &goes).is_none());
    assert_eq!(alerts(&pair.b).len(), 0);
}

/// The owner deleted it on its computer too, while that was off: it is gone, and stays so.
#[test]
fn a_chat_deleted_there_meanwhile_is_gone_on_both() {
    let pair = Pair::start();
    let (_goes, goes) = agent(&pair.b, "goes", "words-that-go");
    pair.copied(&["words-that-go"]);
    let there = pair.there(&goes);
    pair.cut();
    pair.delete(&there);
    let answer = pair.b.owner("delete_agent", json!({"agent": goes}));
    assert_eq!(answer["deleted"], true, "{answer}");
    assert!(Copies(&pair.coordinator).holds("words-that-go"));
    pair.coordinator.restore();
    shows(&pair.a, &[]);
    let copies = Copies(&pair.coordinator);
    gone("its copy", || copies.holds("words-that-go"));
    let again = pair.a.owner("delete_agent", json!({"agent": there}));
    assert_eq!(again["deleted"], true, "{again}");
    assert_eq!(waiting(&pair.a), []);
    assert_eq!(alerts(&pair.b).len(), 0);
}

/// A chat of a sandbox there waits as any other. Its sandbox stopped, it stays, and the owner
/// reads what to do; its computer has it no more, the copy here goes.
#[test]
fn a_sandboxs_chat_waits_for_its_computer_too() {
    use vendetta_message_log::{Chat, Content, Entry, Kind, Log, Source};
    timers(&[("DELETION_ALERT", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let inner = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let key = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
    let there = worker_key(&b.id, &key).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut log = Log::open(folder.path(), super::message_logs::ROOM).unwrap();
    log.put_chat(&Chat {
        id: "chat".into(),
        home: b.id.clone(),
        term: 1,
        harness: "fixture".into(),
        conversation: Some(key),
        project: None,
        title: None,
        created_ms: 1,
        read_n: 0,
        muted: false,
        moved_from: None,
    })
    .unwrap();
    let said = Entry {
        source: Source {
            id: "said".into(),
            part: 0,
        },
        kind: Kind::Reply,
        request: None,
        content: Content {
            text: "words-of-a-sandbox".into(),
            ..Default::default()
        },
    };
    log.append("chat", &[said], None).unwrap();
    let changes = log.changes(None, 99, usize::MAX).unwrap();
    let answers = |refusal: &'static str| -> Answer {
        Arc::new(move |method, _| match method {
            "delete_agent" => bail!("{refusal}"),
            "alert" => Ok(json!({})),
            _ => bail!("The stand-in serves no {method}"),
        })
    };
    let stopped = "sandbox_stopped: demo is stopped, so its chat stays";
    let link = b.link(&coordinator, answers(stopped));
    link.call("log_copy", json!({"changes": changes})).unwrap();
    drop(link);
    off(&coordinator, "b");
    let delete = || {
        let answer = a.owner("delete_agent", json!({"agent": there}));
        assert_eq!(answer["deletion"]["state"], "waits", "{answer}");
    };
    delete();
    let link = b.link(&coordinator, answers(stopped));
    shows(&a, &[(&there, "refused")]);
    let why = waiting(&a)[0].2.clone();
    assert_eq!(why.as_deref(), Some("demo is stopped, so its chat stays"));
    let copies = Copies(&coordinator);
    assert!(copies.holds("words-of-a-sandbox"));
    drop(link);
    off(&coordinator, "b");

    delete();
    let _link = b.link(&coordinator, answers("unknown_agent: Unknown agent"));
    shows(&a, &[]);
    gone("its copy", || copies.holds("words-of-a-sandbox"));
}

/// A computer that comes back with an older Vendetta would delete a chat that was started
/// again: it is not asked before its update.
#[test]
fn a_deletion_waits_until_its_computer_has_its_update() {
    use vendetta_protocol::rpc::coordinator::DELETIONS_PROTOCOL;
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let [older, other] = ["b", "c"].map(|name| StandIn::join(&coordinator, name));
    let conversation = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let [there, elsewhere] = [&older, &other].map(|worker| {
        let key = worker_key(&worker.id, &conversation).unwrap();
        a.owner("delete_agent", json!({"agent": key}));
        key
    });
    let asked = Arc::new(Mutex::new(0));
    let answers = || -> Answer {
        let asked = asked.clone();
        Arc::new(move |method, params| match method {
            "delete_agent" => {
                *asked.lock().unwrap() += 1;
                Ok(json!({"agent": params["agent"], "deleted": true}))
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    };
    let link = older.link_speaking(&coordinator, DELETIONS_PROTOCOL - 1, answers());
    // The older one's is looked at first.
    let _other = other.link(&coordinator, answers());
    shows(&a, &[(&there, "waits")]);
    assert_eq!(*asked.lock().unwrap(), 1, "{elsewhere} alone");
    drop(link);
    off(&coordinator, "b");
    let _link = older.link(&coordinator, answers());
    shows(&a, &[]);
    assert_eq!(*asked.lock().unwrap(), 2);
}

/// What a stand-in's computer hears of a waiting deletion that it answers with `first`, one
/// after the other, and then with "deleted": the ID of each ask, and "alert" for each alert.
fn heard_until_gone(first: Vec<Result<Value, &'static str>>) -> Vec<Value> {
    timers(&[("DELETION_AGAIN", "100"), ("DELETION_ALERT", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let inner = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let key = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
    let there = worker_key(&b.id, &key).unwrap();
    a.owner("delete_agent", json!({"agent": there}));
    let heard = Arc::new(Mutex::new(Vec::new()));
    let state = vendetta_coordinator::coordinator::state_directory;
    let state = coordinator.world.run(state);
    let first = Mutex::new(first.into_iter());
    let _link = b.link(&coordinator, {
        let heard = heard.clone();
        Arc::new(move |method, params| match method {
            "delete_agent" => {
                let kept = std::fs::read(state.join("waiting-deletions.json"))?;
                let kept: Value = serde_json::from_slice(&kept)?;
                heard.lock().unwrap().push(kept["value"][0]["id"].clone());
                match first.lock().unwrap().next() {
                    Some(answer) => answer.map_err(anyhow::Error::msg),
                    None => Ok(json!({"agent": params["agent"], "deleted": true})),
                }
            }
            "alert" => {
                heard.lock().unwrap().push(json!("alert"));
                Ok(json!({}))
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    });
    shows(&a, &[]);
    let heard = heard.lock().unwrap().clone();
    assert!(heard.iter().all(|one| one != "alert"), "{heard:?}");
    heard
}

/// Its computer is back before the chat's sandbox is: that is no answer yet, so it is asked
/// again under the same ID, and nobody hears of it.
#[test]
fn a_deletion_waits_for_its_sandbox_to_be_ready() {
    let heard = heard_until_gone(vec![
        Err("sandbox_unreachable: demo's state is not read yet"),
        Err("sandbox_updating: demo is being updated"),
    ]);
    assert_eq!(heard, vec![heard[0].clone(); 3]);
}

/// The chat changed there as it was deleted: it is asked for anew, as its computer remembers
/// what it answered under the first ID.
#[test]
fn a_chat_that_changed_as_it_was_deleted_is_asked_for_anew() {
    use vendetta_protocol::rpc::deletions::STOPPED_NOT_DELETED;
    let changed = json!({"agent": "a", "deleted": false, "rejected": true,
        "reason": STOPPED_NOT_DELETED});
    let heard = heard_until_gone(vec![Ok(changed)]);
    assert!(heard.len() == 2 && heard[0] != heard[1], "{heard:?}");
}

/// Cut off while it deletes one, a worker is asked for it again under the same
/// ID; one whose restart left it unknown is asked anew, and says it is gone.
#[test]
fn a_deletion_cut_off_is_asked_again_until_it_is_known() {
    timers(&[("DELETION_AGAIN", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let conversation = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
    let there = worker_key(&b.id, &conversation).unwrap();
    let request = || {
        let state = vendetta_coordinator::coordinator::state_directory;
        let kept = coordinator.world.run(state).join("waiting-deletions.json");
        let kept: Value = serde_json::from_slice(&std::fs::read(kept).unwrap()).unwrap();
        kept["value"][0]["id"].as_str().unwrap().to_owned()
    };
    a.owner("delete_agent", json!({"agent": there}));
    shows(&a, &[(&there, "waits")]);
    let id = request();

    // The link ends under the call.
    let (asked, heard) = mpsc::channel();
    let (end, ended) = mpsc::channel::<()>();
    let ended = Mutex::new(ended);
    let asked = Mutex::new(asked);
    let link = b.link(
        &coordinator,
        Arc::new(move |method, params| match method {
            "delete_agent" => {
                asked.lock().unwrap().send(params).unwrap();
                let _ = ended.lock().unwrap().recv();
                bail!("nobody hears this")
            }
            _ => bail!("The stand-in serves no {method}"),
        }),
    );
    let params = heard.recv_timeout(WAIT).unwrap();
    assert_eq!(params["agent"], conversation);
    assert!(params["unused_since_ms"].is_i64() && params["asked_ms_ago"].is_i64());
    shows(&a, &[(&there, "sent")]);
    let late = a.owner("take_back_deletion", json!({"agent": there}));
    assert_eq!(late["taken_back"], false, "{late}");
    assert!(late["reason"].as_str().unwrap().contains("deleting it now"));
    drop(link);
    drop(end);
    off(&coordinator, "b");
    shows(&a, &[(&there, "sent")]);
    assert_eq!(request(), id);

    // It restarted while it deleted it: asked anew, it has none.
    let ids = Arc::new(Mutex::new(Vec::new()));
    let state = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory);
    let _link = b.link(&coordinator, {
        let ids = ids.clone();
        Arc::new(move |method, _| match method {
            "delete_agent" => {
                let kept = std::fs::read(state.join("waiting-deletions.json"))?;
                let kept: Value = serde_json::from_slice(&kept)?;
                let mut ids = ids.lock().unwrap();
                ids.push(kept["value"][0]["id"].as_str().unwrap().to_owned());
                match ids.len() {
                    1 => bail!("delete_agent is uncertain: it ran at most once"),
                    _ => bail!("unknown_agent: Unknown agent"),
                }
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    });
    shows(&a, &[]);
    let ids = ids.lock().unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids[0] == id && ids[1] != id, "{ids:?}");
}
