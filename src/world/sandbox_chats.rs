//! What is said in a sandbox is in its host's message log: read there while the sandbox is
//! stopped, deleted with the chat, and still there once the sandbox is removed.

use super::sandbox::Host;
use super::{people, wait};
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};
use vendetta_protocol::{Event, Topic};

const NAME: &str = "demo";

/// A host that keeps its log at once.
fn started() -> Host {
    Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "200"),
            ("VENDETTA_TEST_SANDBOX_CHATS_GAP_MS", "50"),
            ("VENDETTA_TEST_SANDBOX_CHATS_LOOK_MS", "500"),
            ("VENDETTA_TEST_MESSAGE_LOG_FIRST_MS", "10"),
            ("VENDETTA_TEST_MESSAGE_LOG_LIST_MS", "300"),
            ("VENDETTA_TEST_LOG_ROOM", "none"),
        ],
    )
}

/// The texts the host's log has of `conversation`; none without a chat.
fn said(host: &Host, conversation: &Value) -> Option<Vec<String>> {
    let owner = host.worker.owner();
    let read = |method: &str, args: Value| host.worker.as_agent(&owner, method, args).unwrap();
    let logs = read("chat_log", json!({}));
    let worker = &logs["computers"][0]["worker"];
    let chats = read("chat_log_chats", json!({"worker": worker}));
    let mut chats = chats["chats"].as_array()?.iter();
    let chat = chats.find(|chat| chat["conversation"] == *conversation)?;
    let page = json!({"worker": worker, "chat": chat["id"]});
    let page = read("chat_log_page", page);
    let rows = page["rows"].as_array()?.iter();
    let texts = rows.filter_map(|row| row["text"].as_str().map(str::to_owned));
    Some(texts.collect())
}

/// An idle agent in the sandbox that said `text`, and its conversation.
fn agent(host: &Host, session: &str, text: &str) -> (super::Agent, Value) {
    let inside = host.inside(NAME);
    let clone = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let agent = inside.start_agent(std::path::Path::new(&clone), session);
    inside.status(&agent, json!({"state": "idle"}));
    let mut conversation = Value::Null;
    wait("the sandbox agent idle", || {
        let mut agents = host.agents(NAME).into_iter();
        let own =
            |listed: &Value| listed["session_id"] == *agent.session && listed["state"] == "idle";
        conversation = agents
            .find(own)
            .map_or(Value::Null, |agent| agent["conversation_key"].clone());
        !conversation.is_null()
    });
    // Nothing else of it changes.
    inside.reply(&agent, text);
    wait("the log has what was said", || {
        said(host, &conversation).is_some_and(|said| said == ["Go", text])
    });
    (agent, conversation)
}

fn delete(host: &Host, conversation: &Value) -> anyhow::Result<Value> {
    let owner = host.worker.owner();
    (host.worker).as_agent(&owner, "delete_agent", json!({"agent": conversation}))
}

#[test]
fn a_sandboxs_chats_are_in_the_hosts_log_until_they_are_deleted() {
    let host = started();
    host.create(NAME);
    let (one, kept) = agent(&host, "one", "buy the milk");
    let process = vendetta_protocol::process_key(
        vendetta_protocol_rt::process::boot_id(),
        "fixture",
        one.pid,
        &one.start,
    );
    let process = json!(vendetta_protocol::sandbox_key(NAME, &process).unwrap());
    let (_two, deleted) = agent(&host, "two", "buy the bread");

    // Stopped, it is read as before, and its chat is not deleted.
    let stop = Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    };
    host.sandbox(stop).unwrap();
    host.wait_state(NAME, "stopped");
    let before = said(&host, &kept);
    assert_eq!(before, Some(vec!["Go".into(), "buy the milk".into()]));
    let refused = delete(&host, &deleted).unwrap_err();
    assert_eq!(
        format!("{refused:#}"),
        "sandbox_stopped: demo is stopped, so its chat stays; start it, then delete the chat"
    );
    assert!(said(&host, &deleted).is_some());

    host.sandbox(Command::Start {
        name: NAME.into(),
        of: Of::default(),
    })
    .unwrap();
    host.wait_state(NAME, "running");
    let answer = delete(&host, &deleted).unwrap();
    assert_eq!(answer["deleted"], true, "{answer}");
    wait("its rows gone", || said(&host, &deleted).is_none());

    // Removed with all it had, what was said in it stays, until it is deleted here: at once,
    // though the host has yet to see that it is gone.
    host.sandbox(Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    })
    .unwrap();
    host.wait_state(NAME, "stopped");
    let unseen = host.boxes.hold_looks();
    host.sandbox(Command::Remove {
        name: NAME.into(),
        purge: true,
        force: true,
    })
    .unwrap();
    // As a project's removal ends its conversations: their topics go, not their log.
    host.worker.run(|| {
        use vendetta_agents::agents::{deletion, lifecycle};
        let terminals = vendetta_agents::terminals::terminal::open(None).unwrap();
        let entry = lifecycle::exited_entry(kept.as_str().unwrap(), process.as_str().unwrap());
        let plan = deletion::exited(&terminals.server_key().unwrap(), entry.unwrap()).unwrap();
        deletion::carry_out_removed(&plan, &terminals, std::process::id()).unwrap();
        // Told back by the coordinator, it goes no further.
        deletion::carry_out_told(&plan, &terminals, std::process::id(), false).unwrap();
    });
    // The log's keeper has nothing noted to delete.
    let notes = host
        .worker
        .run(vendetta_protocol_rt::state_directory)
        .join("log/deleting");
    assert_eq!(std::fs::read_dir(notes).unwrap().count(), 0);
    assert_eq!(said(&host, &kept), before);
    let answer = delete(&host, &kept).unwrap();
    assert_eq!(answer["deleted"], true, "{answer}");
    wait("its rows gone too", || said(&host, &kept).is_none());
    drop(unseen);
}

/// Shares the sandbox with ana, or no longer.
fn share(host: &Host, shared: bool) {
    let share = json!({"id": "s1", "project": NAME, "person": "ana", "created_ms": 1});
    let shares = if shared { vec![share] } else { Vec::new() };
    let path = host.worker.state().join("shares.json");
    let new = path.with_extension("new");
    std::fs::write(&new, json!({ "shares": shares }).to_string()).unwrap();
    std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    std::fs::rename(new, path).unwrap();
}

/// What a `chat_log` answer says of `worker`.
fn log_of(logs: &Value, worker: &str) -> Value {
    let mut logs = logs["computers"].as_array().unwrap().iter();
    let log = logs.find(|log| log["worker"] == worker);
    log.cloned().unwrap_or_default()
}

/// A shared chat is read from its sharer's log for as long as it is shared, by its own person
/// alone, and never one of an earlier sandbox of its name.
#[test]
fn a_shared_chat_is_read_from_its_sharers_log_while_it_is_shared() {
    const NOT_SHARED: &str = "share_none: this is not shared with you, or no longer";
    let host = started();
    people::registry(&host.worker.state(), &[("ana", "Ana"), ("bob", "Bob")]);
    share(&host, true);
    host.create(NAME);
    let (_one, conversation) = agent(&host, "one", "buy the milk");
    let ana = people::person(&host.worker, "ana", |_, _| String::new());
    let owner = ana.owner();
    let read = |method: &str, args: Value| ana.as_agent(&owner, method, args);

    let sharer = format!("person:{}", people::admin());
    let log = || log_of(&read("chat_log", json!({"people": true})).unwrap(), &sharer);
    wait("the sharer's log is listed", || log()["at"].is_object());
    // Her own list is as it was.
    let own = read("chat_log", json!({})).unwrap();
    assert_eq!(own["computers"].as_array().unwrap().len(), 1);
    assert_ne!(own["computers"][0]["worker"], sharer.as_str());

    let chats = read("chat_log_chats", json!({"worker": sharer})).unwrap();
    let [chat] = chats["chats"].as_array().unwrap().as_slice() else {
        panic!("not one chat");
    };
    let wrapped = vendetta_protocol::peer_key(&people::admin(), conversation.as_str().unwrap());
    assert_eq!(chat["conversation"].as_str(), wrapped.as_deref());
    let id = chat["id"].clone();
    let page = || read("chat_log_page", json!({"worker": sharer, "chat": id}));
    let first = page().unwrap();
    let said = |page: &Value| -> Vec<String> {
        let rows = page["rows"].as_array().unwrap().iter();
        rows.map(|row| row["text"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(said(&first), ["Go", "buy the milk"]);

    // What is said next is told of, and read on.
    let app = ana.run(|| {
        let socket = vendetta_protocol_rt::socket_path().unwrap();
        vendetta_protocol_rt::Client::connect(&socket, "world").unwrap()
    });
    app.subscribe(&[Topic::ChatLog]).unwrap();
    host.inside(NAME).reply(&_one, "buy the bread");
    let of_sharer = Event::ChatLog {
        worker: sharer.clone(),
    };
    let changes = json!({"worker": sharer, "after": first["at"], "open": [id]});
    wait("the new words", || {
        let _ = app.next_event(std::time::Duration::from_millis(100));
        let new = read("chat_log_changes", changes.clone()).unwrap();
        said(&new).contains(&"buy the bread".to_owned())
    });
    host.inside(NAME).reply(&_one, "buy the jam");
    wait("ana hears of it", || {
        let event = app.next_event(std::time::Duration::from_secs(1)).unwrap();
        event.as_ref() == Some(&of_sharer)
    });

    // Bob, with whom nothing is shared, gets no more than of a chat there is none of.
    let mut bob = people::Linked::to_admin(&host.worker, "bob", "bob");
    let none = bob.call("chat_log", json!({})).unwrap();
    assert_eq!(none["computers"], json!([]));
    for chat in [id.clone(), json!("none")] {
        let refused = bob.call("chat_log_page", json!({"chat": chat}));
        assert_eq!(refused.unwrap_err(), NOT_SHARED);
    }

    // The share ends between two calls: refused at the sharer's, by the next one.
    let mut raw = people::Linked::to_admin(&host.worker, "ana", "ana");
    let mut raw_page = || raw.call("chat_log_page", json!({"chat": id}));
    assert!(raw_page().is_ok());
    // Where she has read up to; and whether her chats are to be read anew from there.
    let place = || log()["at"].clone();
    let is_anew = |at: &Value| {
        let changes = json!({"worker": sharer, "after": at, "open": []});
        read("chat_log_changes", changes).unwrap()["anew"] == true
    };
    let shared = place();
    assert!(!is_anew(&shared));
    share(&host, false);
    assert_eq!(raw_page().unwrap_err(), NOT_SHARED);
    assert!(page().unwrap_err().to_string().contains(NOT_SHARED));
    assert!(is_anew(&shared), "a share that ended");
    share(&host, true);
    assert!(raw_page().is_ok());

    // One its sharer deletes is told of by its id, also where it is not open.
    let (_three, third) = agent(&host, "three", "buy the rice");
    let chats = read("chat_log_chats", json!({"worker": sharer})).unwrap();
    let key = vendetta_protocol::peer_key(&people::admin(), third.as_str().unwrap());
    let mut chats = chats["chats"].as_array().unwrap().iter();
    let chat = chats.find(|chat| chat["conversation"].as_str() == key.as_deref());
    let deleted = chat.unwrap()["id"].clone();
    let at = place();
    let answer = delete(&host, &third).unwrap();
    assert_eq!(answer["deleted"], true, "{answer}");
    let after = json!({"worker": sharer, "after": at, "open": []});
    wait("the deletion is told", || {
        let changes = read("chat_log_changes", after.clone()).unwrap();
        assert_ne!(changes["anew"], true);
        changes["gone"].as_array().unwrap().contains(&deleted)
    });
    let at = place();

    // Another sandbox of that name is shared now, not the first one's chats; its owner has both.
    host.sandbox(Command::Remove {
        name: NAME.into(),
        purge: true,
        force: true,
    })
    .unwrap();
    share(&host, true);
    host.create(NAME);
    let (_two, second) = agent(&host, "two", "buy the salt");
    assert_eq!(raw_page().unwrap_err(), NOT_SHARED);
    assert!(is_anew(&at), "another sandbox of its name");
    let listed = raw.call("chat_log_chats", json!({})).unwrap();
    let listed: Vec<_> = (listed["chats"].as_array().unwrap().iter())
        .map(|chat| chat["conversation"].clone())
        .collect();
    assert_eq!(listed, [second]);
    assert!(said_there(&host, &conversation));
}

/// A sharer whose worker is away is still named, also by a reader's worker that has not met them,
/// and read on once they are back.
#[test]
fn a_sharer_who_is_away_is_still_named_and_read_on_once_back() {
    let mut host = started();
    people::registry(&host.worker.state(), &[("ana", "Ana")]);
    share(&host, true);
    host.create(NAME);
    let (one, _) = agent(&host, "one", "buy the milk");
    let mut ana = people::person(&host.worker, "ana", |ana, _| {
        // Her link notices soon that its other end is gone.
        ana.set_var("VENDETTA_TEST_PEER_REFRESH_MS", "500");
        String::new()
    });
    let sharer = format!("person:{}", people::admin());
    let read = |ana: &super::worker::Worker, method: &str, args: Value| {
        ana.as_agent(&ana.owner(), method, args)
    };
    let listed = |ana: &super::worker::Worker| {
        let logs = read(ana, "chat_log", json!({"people": true})).unwrap();
        log_of(&logs, &sharer)
    };
    wait("the sharer's log is listed", || {
        listed(&ana)["at"].is_object()
    });
    let first = listed(&ana)["at"].clone();
    let chats = read(&ana, "chat_log_chats", json!({"worker": sharer})).unwrap();
    let id = chats["chats"][0]["id"].clone();

    // Only who asks for it is told of the log: an older reader takes the event for any change.
    let hears = |topics: Value| {
        let mut raw = people::Linked::to_admin(&host.worker, "ana", "ana");
        raw.call("subscribe", json!({ "topics": topics })).unwrap();
        raw
    };
    let mut older = hears(json!(["transcripts", "shares"]));
    let mut newer = hears(json!(["transcripts", "shares", "chat_log"]));
    host.inside(NAME).reply(&one, "buy the bread");
    newer.events_until("chat_log");
    newer.call("leave_share", json!({"id": "s1"})).unwrap();
    let heard = older.events_until("shares");
    assert!(!heard.contains(&"chat_log".to_owned()), "{heard:?}");
    share(&host, true);

    let carry = [
        "VENDETTA_TEST_LINK_REFRESH_MS",
        "VENDETTA_TEST_SANDBOX_CHATS_GAP_MS",
        "VENDETTA_TEST_SANDBOX_CHATS_LOOK_MS",
        "VENDETTA_TEST_MESSAGE_LOG_FIRST_MS",
        "VENDETTA_TEST_MESSAGE_LOG_LIST_MS",
        "VENDETTA_TEST_LOG_ROOM",
        "VENDETTA_TEST_SANDBOX_POLL_MS",
        "VENDETTA_TEST_RESUME_AGAIN_MS",
    ];
    let runtime = host.worker.instance.var_os("XDG_RUNTIME_DIR").unwrap();
    let runtime = std::path::PathBuf::from(runtime);
    let back = host.worker.leave(&carry).unwrap();
    people::links_end(&runtime, &people::admin());
    wait("the sharer is away", || listed(&ana)["as_of_ms"].is_u64());
    assert_eq!(listed(&ana)["failed"], true);
    // Nor is one this worker has not met since it started taken for one who shares nothing.
    let anew = ana
        .leave(&["XDG_CONFIG_HOME", "VENDETTA_TEST_PEER_REFRESH_MS"])
        .unwrap();
    people::links_end(&runtime, "ana");
    ana.come_back(anew).unwrap();
    let away = listed(&ana);
    assert_eq!(away["worker"], sharer.as_str(), "{away}");
    assert_eq!(away["failed"], true);
    let page = json!({"worker": sharer, "chat": id});
    assert!(read(&ana, "chat_log_page", page).is_err());

    host.worker.come_back(back).unwrap();
    wait("the sharer is back", || listed(&ana)["at"].is_object());
    host.inside(NAME).reply(&one, "buy the jam");
    let changes = json!({"worker": sharer, "after": first, "open": [id]});
    wait("what was said since", || {
        let new = read(&ana, "chat_log_changes", changes.clone());
        new.is_ok_and(|new| {
            let mut rows = new["rows"].as_array().unwrap().iter();
            rows.any(|row| row["text"] == "buy the jam")
        })
    });
}

fn said_there(host: &Host, conversation: &Value) -> bool {
    said(host, conversation).is_some_and(|said| said.contains(&"buy the milk".to_owned()))
}

/// What a group asks an agent of a shared project, and what the agent answers, is read by whom the
/// project is shared with: what came before the share too. The apps say so in the group.
#[test]
fn a_person_reads_a_groups_prompt_in_a_shared_agents_own_chat() {
    use vendetta_protocol::group_prompt::{self, Entry, From, Prompt};
    let host = started();
    people::registry(&host.worker.state(), &[("ana", "Ana")]);
    host.create(NAME);
    let (one, conversation) = agent(&host, "one", "buy the milk");
    let prompt = |turn: &str, text: &str| {
        group_prompt::write(&Prompt {
            harness: "omp".into(),
            turn: turn.into(),
            title: "Shop".into(),
            members: vec!["One".into()],
            entries: vec![Entry {
                from: From::Owner,
                to_you: true,
                at: "14:05".into(),
                reply_to: None,
                attached: 0,
                files: Vec::new(),
                cut: false,
                text: text.into(),
            }],
            ..Prompt::default()
        })
    };
    let turn = |id: &str, asks: &str, answer: &str| {
        let inside = host.inside(NAME);
        inside.prompt_record(&one, &prompt(id, asks));
        inside.answer_record(&one, answer);
        wait("the log has the turn", || {
            said(&host, &conversation).is_some_and(|said| said.iter().any(|it| it == answer))
        });
    };
    turn("00000000000000a1", "How much is it?", "Two each.");
    share(&host, true);
    let mut ana = people::Linked::to_admin(&host.worker, "ana", "ana");
    let mut read = || -> String {
        let chats = ana.call("chat_log_chats", json!({})).unwrap();
        let chat = chats["chats"][0]["id"].clone();
        ana.call("chat_log_page", json!({"chat": chat}))
            .unwrap()
            .to_string()
    };
    let before = read();
    assert!(before.contains("How much is it?") && before.contains("Two each."));
    turn("00000000000000a2", "And the bread?", "One.");
    let after = read();
    assert!(after.contains("And the bread?") && after.contains("One."));
}
