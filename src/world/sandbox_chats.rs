//! What is said in a sandbox is in its host's message log: read there while the sandbox is
//! stopped, deleted with the chat, and still there once the sandbox is removed.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};

const NAME: &str = "demo";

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
    let host = Host::start_with(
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
    );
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

    // Removed with all it had, what was said in it stays, until it is deleted here.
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
}
