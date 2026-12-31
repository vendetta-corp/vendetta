//! Tests for the owner's calls to their groups: who makes them, and what they are refused with.
//! `world::group_chats` runs a group on agents.

use super::*;
use std::time::{Duration, Instant};
use vendetta_agents::agents::{
    group_keeper::Here,
    message_log,
    owner::Owner,
    prompts::{Origin, OriginKind},
};
use vendetta_protocol::rpc::group_chats::*;

const GROUP: &str = "7c1f09ab52e6d344";
const WORDS: &str = "SECRET_WORDS";

/// A worker's state, with groups on once [`Self::keeps`].
struct Desk {
    directory: tempfile::TempDir,
    instance: Arc<vendetta_instance::Instance>,
}

impl Desk {
    fn new(name: &str) -> Self {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new(name);
        for (variable, folder) in [("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
            instance.set_var(variable, directory.path().join(folder));
        }
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
        Self {
            directory,
            instance,
        }
    }

    fn keeps(&self) {
        message_log::begin();
        message_log::start().unwrap();
        self.keeps_groups();
    }

    /// The same once the message log is open.
    fn keeps_groups(&self) {
        let here = Here {
            tmux_socket: self.directory.path().join("no-tmux"),
            scans: Default::default(),
            publish: Box::new(|_| ()),
            tell: Box::new(|_| ()),
            people: Box::new(|| Ok(Vec::new())),
        };
        group_keeper::start(here, || std::sync::mpsc::channel().1).unwrap();
    }

    fn owner(&self) -> Control {
        let socket = self.directory.path().join("no-tmux");
        Control::new(vendetta_agents::terminals::terminal::open(Some(socket)).unwrap())
            .owner(Owner::Always)
    }
}

/// Every call of the owner's, each with good parameters.
fn calls() -> Vec<(&'static str, Value)> {
    let member = json!({"group": GROUP, "row": 1, "no": 1});
    let calls = [
        json!({}),
        json!({"group": GROUP, "title": "Launch", "agents": [{"agent": "a"}]}),
        json!({"group": GROUP}),
        json!({"group": GROUP, "agent": "a"}),
        json!({"group": GROUP, "person": "ana"}),
        json!({"group": GROUP, "no": 1}),
        json!({"group": GROUP, "name": "Launch"}),
        json!({"group": GROUP, "muted": true}),
        json!({"file": {"id": "", "offset": 0, "size": 1, "data": "YQ==", "extension": "txt"}}),
        json!({"group": GROUP, "client_id": "one", "text": WORDS}),
        json!({"group": GROUP}),
        member.clone(),
        member,
    ];
    assert_eq!(calls.len(), OWNERS.len());
    OWNERS.into_iter().zip(calls).collect()
}

fn refused(control: &mut Control, method: &str, params: &Value) -> String {
    let error = control.call(method, params.clone()).expect_err(method);
    format!("{error:#}")
}

fn all_refused(who: &str, mut control: Control, code: &str) {
    for (method, params) in calls() {
        let error = refused(&mut control, method, &params);
        assert!(error.starts_with(code), "{who}, {method}: {error}");
        assert!(!error.contains(WORDS), "{who}, {method}: {error}");
    }
}

#[test]
fn only_the_owner_and_their_app_call_their_groups() {
    let desk = Desk::new("group-owner");
    let _entered = desk.instance.enter();
    desk.keeps();
    let mut agent = desk.owner();
    agent.set_for_agent(true);
    all_refused("an agent", agent, "owner_only");
    let mut person = desk.owner();
    person.speak_for(Some(Origin::of(
        OriginKind::Unconfirmed,
        Some("ana".into()),
    )));
    all_refused("another person", person, "owner_only");
    all_refused("a sandbox", desk.owner().sandbox_link(true), "owner_only");
    let coordinator = desk.owner().coordinator_link(true).linked_owner(true);
    all_refused("the coordinator", coordinator, "owner_only");
    all_refused("a share", desk.owner().sandboxes_only(), "owner_only");
    let listed = desk.owner().call("group_list", json!({})).unwrap();
    assert_eq!(listed, json!({"groups": []}));
}

#[test]
fn a_worker_that_keeps_no_groups_says_why() {
    let desk = Desk::new("group-off");
    let _entered = desk.instance.enter();
    all_refused("switched off", desk.owner(), "group_off");
    desk.keeps();
    let folder = vendetta_base::enrollment::directory();
    std::fs::create_dir_all(&folder).unwrap();
    let enrolled = json!({"worker_id": "one", "token": "t"}).to_string();
    std::fs::write(folder.join("enrollment.json"), enrolled).unwrap();
    all_refused("joined", desk.owner(), "group_away");
}

/// The socket answers before the keeper runs.
#[test]
fn a_worker_whose_keeper_does_not_run_yet_says_that_it_is_starting() {
    let desk = Desk::new("group-starting");
    let _entered = desk.instance.enter();
    group_keeper::begin();
    all_refused("starting", desk.owner(), "worker_starting: ");
    message_log::begin();
    message_log::start().unwrap();
    // Joined, it says already that the coordinator has a log which can't be read yet.
    let folder = vendetta_base::enrollment::directory();
    std::fs::create_dir_all(&folder).unwrap();
    let enrollment = folder.join("enrollment.json");
    let enrolled = json!({"worker_id": "one", "token": "t"}).to_string();
    std::fs::write(&enrollment, enrolled).unwrap();
    // The log opens on a thread of its own.
    let end = Instant::now() + Duration::from_secs(20);
    let logs = loop {
        match desk.owner().call("chat_log", json!({})) {
            Ok(logs) => break logs,
            Err(error) => assert!(Instant::now() < end, "{error:#}"),
        }
        std::thread::yield_now();
    };
    let logs = logs["computers"].as_array().unwrap();
    let its = logs.iter().find(|log| log["worker"] == "coordinator");
    assert_eq!(its.unwrap()["failed"], true);
    std::fs::remove_file(enrollment).unwrap();
    desk.keeps_groups();
    let listed = desk.owner().call("group_list", json!({})).unwrap();
    assert_eq!(listed, json!({"groups": []}));
}

#[test]
fn a_group_is_not_deleted_as_an_agent() {
    let desk = Desk::new("group-delete-agent");
    let _entered = desk.instance.enter();
    let key = vendetta_protocol::logged_key(HARNESS, GROUP);
    let elsewhere = vendetta_protocol::worker_key("0123456789abcdef", &key).unwrap();
    for agent in [key, elsewhere] {
        let answer = desk
            .owner()
            .call("delete_agent", json!({"agent": agent}))
            .unwrap();
        assert_eq!(answer["rejected"], true, "{answer}");
        assert_eq!(answer["deleted"], false, "{answer}");
        assert!(answer["reason"].as_str().unwrap().contains("group"));
    }
}

#[test]
fn a_message_sent_again_needs_its_files_no_more() {
    let desk = Desk::new("group-again");
    let _entered = desk.instance.enter();
    let groups = vendetta_protocol_rt::state_directory().join("groups");
    std::fs::create_dir_all(&groups).unwrap();
    let group = json!({
        "version": 1, "id": GROUP, "place": {"kind": "own"}, "title": "Launch", "created_ms": 1,
        "taken": 0, "agent_asks": 0, "members": [], "asks": [], "turns": [],
    });
    std::fs::write(groups.join(format!("{GROUP}.json")), group.to_string()).unwrap();
    desk.keeps();
    let mut owner = desk.owner();
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let listed = owner.call("group_list", json!({})).unwrap();
        if listed["groups"][0].get("out_of_use").is_none() {
            break;
        }
        assert!(Instant::now() < end, "{listed}");
        std::thread::yield_now();
    }

    let piece = json!({"id": "", "offset": 0, "size": 3, "data": "YWJj", "extension": "txt"});
    let staged = owner.call("group_attach", json!({"file": piece})).unwrap();
    let file = staged["path"].as_str().unwrap().to_owned();
    let send = json!({"group": GROUP, "client_id": "one", "text": "", "files": [file]});
    let sent = owner.call("group_send", send.clone()).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!(owner.call("group_send", send).unwrap(), sent);
    let other = json!({"group": GROUP, "client_id": "two", "text": "", "files": [file]});
    let error = refused(&mut owner, "group_send", &other);
    assert!(error.starts_with("group_files"), "{error}");
}

#[test]
fn what_a_call_is_refused_with_has_none_of_its_words() {
    let desk = Desk::new("group-words");
    let _entered = desk.instance.enter();
    desk.keeps();
    let mut owner = desk.owner();
    let gone = desk.directory.path().join(WORDS);
    for (params, code) in [
        (
            json!({"group": GROUP, "client_id": "one", "text": [WORDS]}),
            "group_invalid",
        ),
        (
            json!({"group": GROUP, "client_id": "one", "text": "", WORDS: 1}),
            "group_invalid",
        ),
        (
            json!({"group": GROUP, "client_id": "one", "text": WORDS}),
            "group_none",
        ),
        (
            json!({"group": GROUP, "client_id": "one", "text": WORDS, "files": [gone]}),
            "group_files",
        ),
        (
            json!({"group": GROUP, "client_id": "one", "text": WORDS, "files": vec!["/a"; 21]}),
            "group_invalid",
        ),
    ] {
        let error = refused(&mut owner, "group_send", &params);
        assert!(error.starts_with(code), "{code}: {error}");
        assert!(!error.contains(WORDS), "{error}");
    }
    // A file that nobody staged is not read, though it is there.
    let own = desk.directory.path().join("own.txt");
    std::fs::write(&own, WORDS).unwrap();
    let params = json!({"group": GROUP, "client_id": "one", "text": "", "files": [own]});
    let error = refused(&mut owner, "group_send", &params);
    assert!(error.starts_with("group_files"), "{error}");
}
