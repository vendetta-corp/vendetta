//! What is said in a sandbox is in its host's message log: read there while the sandbox is
//! stopped, deleted with the chat, and still there once the sandbox is removed.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};

const NAME: &str = "demo";

/// The texts of the replies and messages the host's log has of `conversation`; none without a chat.
fn said(host: &Host, conversation: &Value) -> Option<Vec<String>> {
    let owner = host.worker.owner();
    let read = |method: &str, args: Value| host.worker.as_agent(&owner, method, args).ok();
    let chats = read("chat_log_chats", json!({}))?;
    let mut chats = chats["chats"].as_array()?.iter();
    let chat = chats.find(|chat| chat["conversation"] == *conversation)?;
    let page = read("chat_log_page", json!({"chat": chat["id"]}))?;
    let rows = page["rows"].as_array()?.iter();
    Some(
        rows.filter_map(|row| row["text"].as_str().map(str::to_owned))
            .collect(),
    )
}

/// An idle agent in the sandbox that said `text`.
fn agent(host: &Host, text: &str) -> Value {
    let made = json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]});
    let made = host.worker.call("create_agent", made).unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        let mut agents = host.agents(NAME).into_iter();
        let own = |agent: &Value| {
            agent["process_key"] == made["process_key"]
                && agent["state"] == "idle"
                && agent["session_id"] != ""
        };
        agent = agents.find(own).unwrap_or(Value::Null);
        !agent.is_null()
    });
    let sent = json!({"id": agent["id"], "text": text});
    host.worker.call("send_message", sent).unwrap();
    wait("the log has what was said", || {
        said(host, &agent["conversation_key"])
            .is_some_and(|said| said.iter().any(|said| said.contains(text)))
    });
    agent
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
    let [kept, deleted] = ["buy the milk", "buy the bread"]
        .map(|text| agent(&host, text)["conversation_key"].clone());

    // Stopped, it is read as before, and its chat is not deleted.
    let stop = Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    };
    host.sandbox(stop).unwrap();
    host.wait_state(NAME, "stopped");
    let before = said(&host, &kept).unwrap();
    assert!(
        before.iter().any(|said| said.contains("buy the milk")),
        "{before:?}"
    );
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
    assert_eq!(said(&host, &kept), Some(before));
}
