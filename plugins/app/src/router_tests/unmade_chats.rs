//! Chats and groups the plugin was killed over as it made them: each shows after
//! the next start, once.

use super::*;
use crate::app::{App, Hub};
use crate::router::Agent;
use vendetta_chat_router::{Transport, inbox::Inbox};

/// The directory a killed plugin leaves, with the agents that run.
struct Killed {
    directory: TempDir,
    harness: Arc<Mutex<Harness>>,
}

fn second() -> Value {
    let mut second = agent("idle");
    for (field, value) in [
        ("id", "live-b"),
        ("conversation_key", "conversation-b"),
        ("process_key", "process-b"),
        ("session_id", "session-b"),
        ("pane", "%2"),
        ("title", "Second"),
    ] {
        second[field] = json!(value);
    }
    second
}

/// The history's entry of conversation `name`, over since `ago` milliseconds.
fn ended(name: &str, ago: i64) -> Value {
    let mut ended = second();
    for (field, value) in [
        ("id", json!(format!("history-{name}"))),
        ("conversation_key", json!(format!("conversation-{name}"))),
        ("process_key", json!(format!("process-{name}"))),
        ("session_id", json!(format!("session-{name}"))),
        ("pane", json!("")),
        ("window", json!("")),
        ("tmux_session_id", json!("")),
        ("exited", json!(true)),
        ("observed", json!(true)),
        ("resumed", json!(false)),
        (
            "updated_ms",
            json!(chrono::Utc::now().timestamp_millis() - ago),
        ),
    ] {
        ended[field] = value;
    }
    ended
}

/// The plugin with a chat for each of `before`, killed as it makes `new`'s:
/// what it was to make is noted, and no more is on disk.
fn killed(before: Vec<Value>, new: Value) -> Killed {
    let (directory, harness, hub, router) = failed(before, new);
    drop(router);
    drop(hub);
    Killed { directory, harness }
}

/// The plugin with a chat for each of `before`, whose making of `new`'s failed.
fn failed(before: Vec<Value>, new: Value) -> (TempDir, Arc<Mutex<Harness>>, Arc<Hub>, Router) {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let inbox = Arc::new(Inbox::default());
    router.set_inbox(inbox.clone());
    harness.lock().agents = before;
    harness.lock().history = vec![ended("before", 5000)];
    for _ in 0..3 {
        router.tick().unwrap();
    }
    // The app's file can't be written for this one.
    let file = directory.path().join("app-topics.json");
    let kept = fs::read(&file).ok();
    let _ = fs::remove_file(&file);
    fs::create_dir(&file).unwrap();
    harness.lock().agents.push(new);
    inbox.push(vendetta_protocol::Event::Agents);
    router.tick().unwrap();
    fs::remove_dir(&file).unwrap();
    if let Some(kept) = kept {
        fs::write(&file, kept).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    (directory, harness, hub, router)
}

impl Killed {
    fn hub(&self) -> Arc<Hub> {
        Arc::new(Hub::open(self.directory.path().to_path_buf()).unwrap())
    }

    /// The router's topics on disk.
    fn noted(&self) -> Value {
        let raw = fs::read(self.directory.path().join(ROUTER_STATE)).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    /// The app's chat for `agent`, which the router was killed before it noted.
    fn made(&self, agent: &Value) -> String {
        let hub = self.hub();
        let group = self.noted()["projects"][0]["id"].clone();
        let agent: Agent = serde_json::from_value(agent.clone()).unwrap();
        let mut app = App::with_hub(hub, Arc::new(AtomicBool::new(false)));
        let made = app.create_for("✓ project / Second", group.as_str(), &agent);
        made.unwrap().thread.unwrap()
    }

    /// The chats every app shows, and those the router has bound, once it runs again.
    fn started(&self) -> (Vec<String>, Vec<String>) {
        let hub = self.hub();
        let mut router = app_router(self.directory.path(), &self.harness, &hub);
        router.set_inbox(Arc::new(Inbox::default()));
        for _ in 0..7 {
            router.tick().unwrap();
        }
        let snapshot = hub.lock().snapshot_json();
        let shown = snapshot["topics"].as_array().unwrap().iter();
        let shown = shown.map(|topic| topic["id"].as_str().unwrap().to_owned());
        let topics = router.state.topics.iter();
        let bound = topics.filter_map(|topic| topic.destination.as_ref()?.thread.clone());
        let mut found = (shown.collect::<Vec<_>>(), bound.collect::<Vec<_>>());
        found.0.sort();
        found.1.sort();
        assert!(
            router
                .state
                .topics
                .iter()
                .all(|topic| topic.pending.is_none())
        );
        found
    }

    /// Both chats show, bound, after this start and the next.
    fn shows(&self, chats: usize) -> Vec<String> {
        let (shown, bound) = self.started();
        assert_eq!(shown.len(), chats, "{shown:?}");
        assert_eq!(shown, bound);
        assert_eq!(self.started().0, shown, "the same after another start");
        shown
    }
}

#[test]
fn a_chat_that_was_never_made_is_made_at_the_next_start() {
    let killed = killed(vec![agent("idle")], second());
    assert_eq!(killed.noted()["topics"][1]["pending"]["kind"], "create");
    killed.shows(2);
}

#[test]
fn a_project_whose_group_was_never_made_shows_its_chats_at_the_next_start() {
    let mut elsewhere = agent("idle");
    elsewhere["project"] = json!("elsewhere");
    let killed = killed(vec![elsewhere], second());
    assert!(killed.noted()["projects"][1]["id"].is_null());
    killed.shows(2);
}

#[test]
fn a_chat_that_was_made_and_not_noted_is_found_and_no_second_made() {
    let killed = killed(vec![agent("idle")], second());
    let made = killed.made(&second());
    assert!(killed.shows(2).contains(&made));
}

#[test]
fn a_chat_made_before_its_agent_had_a_session_is_found_by_its_early_key() {
    let mut early = second();
    early["session_id"] = json!("");
    early["conversation_key"] = json!("process-b");
    // Its harness reads no transcripts, so it gets a chat this early.
    early["provider"] = json!("opencode");
    let killed = killed(vec![agent("idle")], early.clone());
    assert_eq!(killed.noted()["topics"][1]["conversation_key"], "process-b");
    let made = killed.made(&early);
    let mut now = second();
    now["provider"] = json!("opencode");
    now["early_keys"] = json!(["process-b"]);
    killed.harness.lock().agents[1] = now;
    assert!(killed.shows(2).contains(&made));
}

#[test]
fn a_chat_given_up_as_uncertain_before_is_made_good() {
    let killed = killed(vec![agent("idle")], second());
    let mut state = killed.noted();
    let topic = &mut state["topics"][1];
    topic["pending"] = Value::Null;
    topic["superseded"] = json!(true);
    topic["retired_operations"] = json!([{"pending": {"kind": "create"}, "provider": "omp",
        "conversation_key": "conversation-b", "process_key": "process-b", "destination": null,
        "consumed_offset": null, "retired_at_ms": 1, "disposition": "expired"}]);
    let file = killed.directory.path().join(ROUTER_STATE);
    fs::write(file, serde_json::to_vec(&state).unwrap()).unwrap();
    killed.shows(2);
}

#[test]
fn an_agent_that_ended_before_the_next_start_still_shows() {
    let killed = killed(vec![agent("idle")], second());
    {
        let mut harness = killed.harness.lock();
        harness.agents.truncate(1);
        harness.history.push(ended("b", 0));
    }
    killed.shows(2);
}

/// A deletion is confirmed before its agent exits, and may be before its event is here.
#[test]
fn a_chat_is_not_made_good_for_an_agent_deleted_meanwhile() {
    let (_directory, harness, _hub, mut router) = failed(vec![agent("idle")], second());
    let mut request = local_request(&mut router, &harness, DeletionState::Ready);
    request.conversation_key = "conversation-b".into();
    request.process_key = "process-b".into();
    request.topics.clear();
    harness.lock().deletions = vec![request];
    router.tick().unwrap();
    assert_eq!(router.state.topics[1].conversation_key, "conversation-b");
    assert!(router.state.topics[1].destination.is_none());
}
