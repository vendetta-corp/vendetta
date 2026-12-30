//! A stopped sandbox's conversations, from the host:
//!
//! - they read exited from the host's copy, and a send is refused with
//!   `sandbox_stopped`;
//! - `resume_agent` starts the sandbox and resumes one there, and says at once
//!   that one ended before a listing had it;
//! - `vendetta agent send` to one resumes it inside, then sends once;
//! - `delete_history` takes the plan as `plan_history_deletion` gave it,
//!   and the entry is never listed again;
//! - `delete_agent` of one still running is in the host's journal of deletions too;
//! - one kept there stays when a plugin asks of its own accord, the owner deletes it;
//! - launches a sandbox cannot take are refused with their reason.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};

const NAME: &str = "demo";

/// The sandbox's history entry of `conversation`, as the host lists it.
fn entry(host: &Host, conversation: &Value) -> Option<Value> {
    let history = host.worker.call("list_history", json!({})).unwrap();
    history["entries"]
        .as_array()?
        .iter()
        .find(|entry| !entry["sandbox"].is_null() && entry["conversation_key"] == *conversation)
        .cloned()
}

fn stop(host: &Host) {
    host.sandbox(Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    })
    .unwrap();
    host.wait_state(NAME, "stopped");
}

#[test]
fn a_stopped_sandboxs_conversations_read_exited_and_resume_inside() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    let typed = |pid: &Value| {
        std::fs::read_to_string(
            host.home(NAME)
                .join(format!(".local/state/world/input-{pid}.log")),
        )
        .unwrap_or_default()
    };
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });
    let conversation = agent["conversation_key"].clone();
    // Named by key, one the host's copy lacks may still be in the sandbox.
    let named = |key: &str| {
        let keys = json!({"conversation_keys": [key]});
        host.worker.call("list_history", keys).unwrap()
    };
    // Running, it says of one that its process left that it can resume.
    let (_, inner) = vendetta_protocol::sandbox_identity(conversation.as_str().unwrap()).unwrap();
    let left = host.inside(NAME).left_for(inner);
    let left = vendetta_protocol::sandbox_key(NAME, &left).unwrap();
    let answer = named(&left);
    let entry_left = &answer["entries"][0];
    assert_eq!(entry_left["conversation_key"], left.as_str(), "{answer}");
    assert_eq!(entry_left["exited"], true, "{answer}");
    assert_eq!(
        answer["recorded"],
        json!([{"conversation_key": left}]),
        "{answer}"
    );

    // What a message that waits is held by, until something starts the sandbox.
    let stopped_ms =
        || (host.worker).run(|| vendetta_people::people::sandboxes::cli::stopped_ms(NAME));
    assert_eq!(stopped_ms(), None);
    let before = vendetta_protocol::now_ms_i64();
    stop(&host);
    assert!(stopped_ms().is_some_and(|stopped| stopped >= before));
    assert!(host.agents(NAME).is_empty(), "{:?}", host.agents(NAME));
    let stats = host.worker.call("sandbox_stats", json!({})).unwrap();
    let stopped = &stats["sandboxes"][0];
    assert!(
        stopped["state"] == "stopped" && stopped.get("cpu").is_none(),
        "{stopped}"
    );
    let mut exited = Value::Null;
    wait("the stopped conversation in the history", || {
        exited = entry(&host, &conversation).unwrap_or(Value::Null);
        !exited.is_null()
    });
    assert!(
        exited["exited"] == true
            && exited["sandbox"]["state"] == "stopped"
            && exited["detail"] == "",
        "{exited}"
    );
    let known = named(conversation.as_str().unwrap());
    assert!(known["incomplete"].is_null(), "{known}");
    let inner = vendetta_protocol::conversation_key("b", "fixture", 1, "1", "elsewhere");
    // No sandbox of another name is there to have one.
    for (sandbox, unsure) in [(NAME, json!(true)), ("removed", Value::Null)] {
        let unknown = named(&vendetta_protocol::sandbox_key(sandbox, &inner).unwrap());
        assert_eq!(unknown["entries"], json!([]), "{unknown}");
        assert_eq!(unknown["incomplete"], unsure, "{sandbox}: {unknown}");
    }
    let refused = host
        .worker
        .call("send_message", json!({"id": agent["id"], "text": "x"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("sandbox_stopped"),
        "{refused:#}"
    );

    // Resuming it starts the sandbox.
    let resumed = host
        .worker
        .call("resume_agent", json!({"id": exited["id"]}))
        .unwrap();
    assert!(
        resumed["sandbox"]["name"] == NAME && resumed["process_key"].is_string(),
        "{resumed}"
    );
    assert_eq!(stopped_ms(), None);
    wait("the resumed agent idle", || {
        host.agents(NAME).iter().any(|listed| {
            listed["process_key"] == resumed["process_key"]
                && ["idle", "input"].contains(&listed["state"].as_str().unwrap_or(""))
        })
    });

    // `vendetta agent send` to it, stopped again, resumes it inside and sends once.
    stop(&host);
    wait("the conversation exited again", || {
        entry(&host, &conversation).is_some_and(|entry| entry["exited"] == true)
    });
    let key = conversation.as_str().unwrap().to_owned();
    let cli = <crate::Cli as clap::Parser>::try_parse_from([
        "vendetta",
        "agent",
        "send",
        &key,
        "cli resumed send",
    ])
    .unwrap();
    host.worker
        .run(|| match cli.command {
            Some(crate::Action::Agent { command }) => {
                vendetta_agents::agents::agent_cli::command(*command)
            }
            _ => unreachable!(),
        })
        .unwrap();
    let mut again = Value::Null;
    wait("the CLI prompt in the resumed conversation", || {
        again = host
            .agents(NAME)
            .into_iter()
            .find(|listed| listed["conversation_key"] == conversation)
            .unwrap_or(Value::Null);
        !again.is_null() && typed(&again["sandbox"]["pid"]).contains("cli resumed send")
    });
    assert_ne!(again["process_key"], resumed["process_key"]);
    assert_eq!(
        typed(&again["sandbox"]["pid"])
            .matches("cli resumed send")
            .count(),
        1
    );

    // Closed, its entry is deleted by the plan made for it, for good.
    host.worker
        .call("close_agent", json!({"id": again["id"]}))
        .unwrap();
    let mut closed = Value::Null;
    wait("the closed conversation", || {
        closed = entry(&host, &conversation)
            .filter(|entry| entry["exited"] == true)
            .unwrap_or(Value::Null);
        !closed.is_null()
    });
    let owner = host.worker.owner();
    let plan = host
        .worker
        .as_agent(
            &owner,
            "plan_history_deletion",
            json!({"id": closed["conversation_key"]}),
        )
        .unwrap();
    assert!(
        plan["plan"]["sandbox"] == NAME && plan["conversation_key"] == conversation,
        "{plan}"
    );
    // Asked for a second time, it is gone, as asked.
    for _ in 0..2 {
        host.worker
            .as_agent(&owner, "delete_history", json!({"plan": plan["plan"]}))
            .unwrap();
    }
    // A running sandbox's history is its own: deleted there, it never comes
    // back in the link's rereads, three of them at least.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(700);
    while std::time::Instant::now() < deadline {
        assert!(
            entry(&host, &conversation).is_none(),
            "the deleted entry is listed again"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // `delete_agent`, as the apps and a manager delete one: the host's journal
    // says so, where its chats and plugins read it.
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut next = Value::Null;
    wait("a second agent idle", || {
        next = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !next.is_null()
    });
    let deleted = host
        .worker
        .as_agent(
            &owner,
            "delete_agent",
            json!({"agent": next["conversation_key"]}),
        )
        .unwrap();
    assert_eq!(deleted["deleted"], true, "{deleted}");
    use vendetta_agents::agents::lifecycle;
    let journal = host
        .worker
        .run(|| lifecycle::list(&lifecycle::directory()))
        .unwrap();
    let request = journal
        .iter()
        .find(|request| next["conversation_key"] == request.conversation_key.as_str())
        .expect("a request for the sandbox agent");
    assert!(
        next["process_key"] == request.process_key.as_str()
            && request.state != lifecycle::State::Prepared,
        "{request:?}"
    );

    // Launches a sandbox cannot take.
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "placement": "terminal"}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("sandbox_unsupported"),
        "{refused:#}"
    );
    let clone = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": "elsewhere", "provider": "fixture", "cwd": clone}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("sandbox_unsupported"),
        "{refused:#}"
    );
}

/// The sandbox that has a conversation refuses to delete a kept one for a plugin
/// that does not relay the owner's decisions, by key or by plan; the owner deletes it.
#[test]
fn a_conversation_kept_in_a_sandbox_is_deleted_by_the_owner_alone() {
    let host = Host::start_from(
        "host",
        &[NAME],
        super::worker_agents::scripted_plugin,
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    let inside = host.inside(NAME);
    let boot = vendetta_ui_common::process::boot_id();
    let entries: Vec<Value> = ["one", "two"]
        .iter()
        .zip(4_190_000..)
        .map(|(name, pid)| {
            json!({"boot": boot, "server": "", "pane": "%9000", "tmux_session": "$90",
                "provider": "fixture", "pid": pid, "process_start": "100",
                "session_id": name, "state": "idle", "detail": "Session ended",
                "activity": "stopped", "updated_ms": chrono::Utc::now().timestamp_millis(),
                "title": name, "project": NAME, "tab": "", "cwd": "/", "session_file": ""})
        })
        .collect();
    let journals = inside.run(vendetta_agents::agents::history::directory);
    std::fs::create_dir_all(&journals).unwrap();
    std::fs::write(
        journals.join("fixture.json"),
        serde_json::to_vec(&entries).unwrap(),
    )
    .unwrap();
    let keys = ["one", "two"].map(|name| {
        let inner = vendetta_protocol::conversation_key("", "fixture", 0, "", name);
        vendetta_protocol::sandbox_key(NAME, &inner).unwrap()
    });
    let owner = host.worker.owner();
    let listed = |key: &str| entry(&host, &json!(key));
    wait("the host lists both", || {
        keys.iter().all(|key| listed(key).is_some())
    });
    host.worker
        .as_agent(&owner, "keep_agents", json!({"agents": keys, "kept": true}))
        .unwrap();

    // Declared by the host's list, which the sandbox was not told of: kept as it
    // is, it stays whichever refuses it.
    wait("the host refuses a declared one to a manager", || {
        use vendetta_agents::agents::bindings;
        let declared = json!([{"folder": "/shop", "id": "one", "provider": "fixture",
            "cwd": "/shop", "conversation_key": keys[0], "spec": {}}]);
        let declared = serde_json::from_value(declared).unwrap();
        let declare = |agents| {
            host.worker
                .run(|| {
                    bindings::update(|store| {
                        store.agents = agents;
                        Ok(())
                    })
                })
                .unwrap();
        };
        declare(declared);
        let args = json!({"agent": keys[0], "for_manager": true});
        let refused = host.worker.as_agent(&owner, "delete_agent", args).unwrap();
        declare(Vec::new());
        assert_eq!(refused["rejected"], true, "{refused}");
        refused["reason"].as_str().unwrap().contains("declares it")
    });

    let args = json!({"agent": keys[0], "exited": true});
    let refused = |call: (&str, Value)| {
        let error = host.worker.plugin_call(Some(call)).unwrap_err();
        assert!(error.to_string().starts_with("owner_only: "), "{error:#}");
    };
    refused(("delete_agent", args.clone()));
    let mut unless_kept = args.clone();
    unless_kept["unless_kept"] = json!(true);
    let kept = (host.worker).as_agent(&owner, "delete_agent", unless_kept);
    let kept = kept.unwrap();
    assert_eq!(kept["rejected"], true, "{kept}");
    assert!(kept["reason"].as_str().unwrap().contains("kept"), "{kept}");
    let done = host.worker.as_agent(&owner, "delete_agent", args).unwrap();
    assert_eq!(done["deleted"], true, "{done}");
    wait("the first is gone", || listed(&keys[0]).is_none());

    // A handle is its own connection's.
    let history = host.worker.plugin_call(Some(("list_history", json!({}))));
    let history = history.unwrap();
    let mut entries = history["entries"].as_array().unwrap().iter();
    let second = entries
        .find(|entry| entry["conversation_key"] == keys[1].as_str())
        .unwrap();
    refused(("plan_history_deletion", json!({"id": second["id"]})));
    let id = json!({"id": keys[1]});
    let plan = host.worker.as_agent(&owner, "plan_history_deletion", id);
    let plan = json!({"plan": plan.unwrap()["plan"]});
    refused(("delete_history", plan.clone()));
    assert!(listed(&keys[1]).is_some());
    host.worker
        .as_agent(&owner, "delete_history", plan)
        .unwrap();
    wait("the second is gone", || listed(&keys[1]).is_none());
}

/// A stopped sandbox, whose harnesses are known once it runs, is judged
/// before it starts: a create, or its check, that no harness made for
/// sandboxes may take there is refused and the sandbox stays stopped; a
/// malformed `login` is refused, never ignored.
#[test]
fn a_stopped_sandbox_is_judged_before_it_starts() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "[[placement]]\ndeny = \"*\"\non = { kind = \"sandbox\" }\nreason = \"no sandboxes\"\n",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    stop(&host);
    for check_only in [true, false] {
        let refused = host
            .worker
            .call(
                "create_agent",
                json!({"project": NAME, "cwd": host.repos[NAME], "check_only": check_only}),
            )
            .unwrap_err();
        let refused = format!("{refused:#}");
        assert!(
            refused.starts_with("harness_denied") && refused.ends_with("no sandboxes"),
            "{refused}"
        );
    }
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": NAME, "cwd": host.repos[NAME], "provider": "fixture",
                "login": {"provider": "nobody"}}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").starts_with("login"), "{refused:#}");
    let listed = host.worker.call("list_sandboxes", json!({})).unwrap();
    assert_eq!(listed["sandboxes"][0]["state"], "stopped", "{listed}");
}

/// While the list of sandbox projects cannot be read, none is linked: a
/// conversation of one is unknown, never gone.
#[test]
fn a_sandboxs_conversation_is_unsure_while_the_projects_cannot_be_read() {
    let (dir, instance) = super::worker::folders("damaged");
    let path = dir.path().to_path_buf();
    let sandboxes = instance.run(vendetta_protocol_rt::state_directory);
    let sandboxes = sandboxes.join("sandboxes");
    std::fs::create_dir_all(&sandboxes).unwrap();
    std::fs::write(sandboxes.join("projects.json"), "{").unwrap();
    let worker = super::worker::Worker::start_in(instance, &path, Some(dir), "", None).unwrap();
    let inner = vendetta_protocol::conversation_key("b", "fixture", 1, "1", "elsewhere");
    let key = vendetta_protocol::sandbox_key(NAME, &inner).unwrap();
    let named = || {
        let keys = json!({"conversation_keys": [key]});
        worker.call("list_history", keys).unwrap()
    };
    let unsure = named();
    assert_eq!(unsure["entries"], json!([]), "{unsure}");
    assert_eq!(unsure["incomplete"], true, "{unsure}");
    std::fs::remove_file(sandboxes.join("projects.json")).unwrap();
    let gone = named();
    assert!(gone["incomplete"].is_null(), "{gone}");
}

#[test]
fn a_resumed_agent_that_ends_at_once_is_not_waited_for() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });
    host.worker
        .call("close_agent", json!({"id": agent["id"]}))
        .unwrap();
    let mut exited = Value::Null;
    wait("its exit in the history", || {
        exited = entry(&host, &agent["conversation_key"]).unwrap_or(Value::Null);
        exited["exited"] == true
    });
    // The owner's check comes before the call goes on to the sandbox; this harness has no folder
    // to give.
    let caller = host.worker.start_agent(&host.worker.dir, "caller");
    let moved = json!({"id": agent["conversation_key"], "cwd": "/"});
    for (asks, said) in [
        (&caller, "owner_only"),
        (&host.worker.owner(), "unsupported: a fixture"),
    ] {
        let refused = (host.worker)
            .as_agent(asks, "resume_agent", moved.clone())
            .unwrap_err();
        assert!(format!("{refused:#}").contains(said), "{refused:#}");
    }
    // In its agents' folder: the resumed one reports and ends, never listed.
    std::fs::write(host.home(NAME).join(".local/state/world/ends"), "").unwrap();
    let began = std::time::Instant::now();
    let resumed = host
        .worker
        .call("resume_agent", json!({"id": exited["id"]}));
    let (resumed, took) = (resumed.unwrap_err().to_string(), began.elapsed());
    assert!(took.as_secs() < 10, "{took:?}");
    assert!(
        resumed.contains("It ended right after it was resumed"),
        "{resumed}"
    );
}
