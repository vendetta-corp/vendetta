//! The owner's app reads every chat kept, on a computer from its log and on the coordinator from
//! the copies, whichever computers are on; and nobody else does.

use super::{
    app_delete::{BRIDGE, connect},
    message_logs::{Copies, agent, clear, gone, holds},
    *,
};
use vendetta_protocol::{
    Event, Topic,
    rpc::chat_log::{LogChanges, LogChats, LogPage, LogRow, OneLogRow},
};
use vendetta_protocol_rt::Client;

fn ask<T: serde::de::DeserializeOwned>(app: &Client, method: &str, params: Value) -> T {
    serde_json::from_value(app.call(method, params).unwrap()).unwrap()
}

fn texts(page: &LogPage) -> Vec<&str> {
    page.rows.iter().map(|row| row.text.as_str()).collect()
}

/// What a list says is the newest in the chat `id`.
fn said(chats: &LogChats, id: &str) -> Option<String> {
    let chat = chats.chats.iter().find(|chat| chat.id == id)?;
    chat.said.as_ref().map(|row| row.text.clone())
}

#[test]
fn the_app_reads_and_deletes_every_chat_kept_whether_its_computer_is_on_or_off() {
    // What is deleted and still has its transcript is not read again.
    timers(&[("MESSAGE_LOG_LIST", "300")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "[app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let copies = Copies(&coordinator);
    let b = Worker::start("b", "");
    let id = b.join(&coordinator, "b");
    let (mut one, before) = agent(&b, "before", "said-before-clear");
    copies.same(&b, &id, &["said-before-clear"]);
    let after = clear(&b, &mut one, "after", "said-after-clear");
    copies.same(&b, &id, &["said-before-clear", "said-after-clear"]);
    // Named though nobody asks for the history.
    wait(
        || "both chats have their project and title".into(),
        || {
            let listed = b.owner("chat_log_chats", json!({"worker": id}));
            let listed: LogChats = serde_json::from_value(listed).unwrap();
            let named = |chat: &vendetta_protocol::rpc::chat_log::LogChat| {
                chat.project.is_some() && chat.title.is_some()
            };
            (listed.chats.len() == 2 && listed.chats.iter().all(named)).then_some(())
        },
    );
    let relayed = connect(&socket);

    let app = Client::connect(&socket, "message-log").unwrap();
    app.subscribe(&[Topic::ChatLog]).unwrap();
    let listed = |app: &Client| app.call("chat_log", json!({})).unwrap()["computers"].clone();
    let computer = listed(&app)[0].clone();
    assert_eq!(computer["worker"], id);
    assert!(computer["as_of_ms"].is_null(), "{computer}");
    let chats: LogChats = ask(&app, "chat_log_chats", json!({"worker": id}));
    let chat = |conversation: &str| {
        let mut chats = chats.chats.iter();
        let chat = chats.find(|chat| chat.conversation.as_deref() == Some(conversation));
        chat.unwrap().id.clone()
    };
    assert_eq!(chats.chats.len(), 2);
    let page = json!({"worker": id, "chat": chat(&before)});
    let copied: LogPage = ask(&app, "chat_log_page", page.clone());
    assert_eq!(texts(&copied), ["Go", "said-before-clear"]);
    // The computer itself says the same, but for where it stands.
    let own: LogPage = serde_json::from_value(b.owner("chat_log_page", page.clone())).unwrap();
    assert_eq!(own.rows, copied.rows);
    let own: LogChats = serde_json::from_value(b.owner("chat_log_chats", json!({}))).unwrap();
    for (conversation, text) in [(&before, "said-before-clear"), (&after, "said-after-clear")] {
        for listed in [&chats, &own] {
            assert_eq!(said(listed, &chat(conversation)).as_deref(), Some(text));
        }
    }

    // One row, by its key or as the last said by a time, from the copy and from the computer.
    let one_row = |by: Value| {
        let mut asked = json!({"worker": id, "chat": chat(&before)});
        asked
            .as_object_mut()
            .unwrap()
            .extend(by.as_object().unwrap().clone());
        asked
    };
    let row = |by: Value| -> Option<LogRow> {
        let there: OneLogRow = ask(&app, "chat_log_row", one_row(by.clone()));
        let own: OneLogRow = serde_json::from_value(b.owner("chat_log_row", one_row(by))).unwrap();
        assert_eq!(own, there);
        there.row
    };
    let (first, last) = (&copied.rows[0], &copied.rows[1]);
    for kept in [first, last] {
        assert_eq!(row(json!({"key": kept.key})).as_ref(), Some(kept));
    }
    assert_eq!(row(json!({"key": last.key + 1000})), None);
    assert_eq!(row(json!({"until_ms": last.at_ms})).as_ref(), Some(last));
    assert_eq!(row(json!({"until_ms": first.at_ms - 1})), None);
    let by_key = one_row(json!({"key": last.key}));

    // What is said next is told, and read on from there.
    b.0.reply(&one, "said-while-reading");
    let mut at = copied.at;
    let row = wait(
        || "the next reply".into(),
        || {
            let event = app.next_event(Duration::from_millis(100)).unwrap()?;
            let of_b = Event::ChatLog { worker: id.clone() };
            assert!([Event::Resync, of_b].contains(&event), "{event:?}");
            let asked = json!({"worker": id, "after": at, "open": [chat(&after)]});
            let news: LogChanges = ask(&app, "chat_log_changes", asked);
            at = news.at?;
            news.rows
                .into_iter()
                .find(|row| row.text == "said-while-reading")
        },
    );
    assert_eq!(row.n, Some(4));

    // Nobody else reads any of it.
    let refused = |who: &str, result: anyhow::Result<Value>| {
        // Not with the answer: it has a chat's words.
        assert!(result.is_err(), "{who} read a chat");
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains("owner_only"), "{error}");
    };
    refused(
        "the relayed app",
        relayed.call("chat_log_page", page.clone()),
    );
    refused(
        "an agent",
        b.0.as_agent(&one, "chat_log_page", page.clone()),
    );
    refused(
        "the relayed app",
        relayed.call("chat_log_row", by_key.clone()),
    );
    refused("the relayed app", relayed.call("chat_log", json!({})));
    // What people share with this one it reads here: nobody shares anything.
    let people = relayed.call("chat_log", json!({"people": true})).unwrap();
    assert_eq!(people["computers"], json!([]));
    let of_ana = json!({"worker": "person:ana", "chat": "c"});
    let none = relayed.call("chat_log_page", of_ana).unwrap_err();
    assert!(none.to_string().contains("share_none"), "{none:#}");
    refused(
        "an agent",
        b.0.as_agent(&one, "chat_log_row", by_key.clone()),
    );

    // The newer one goes alone: the one its process left by `/clear` is still listed and read.
    let there = |key: &str| vendetta_protocol::worker_key(&id, key).unwrap();
    let deleted = app.call("delete_agent", json!({"agent": there(&after)}));
    assert_eq!(deleted.unwrap()["deleted"], true);
    let log = b.state().join("log");
    gone("the chat after /clear", || {
        holds(&log, "said-after-clear") || copies.holds("said-after-clear")
    });
    copies.same(&b, &id, &["said-before-clear"]);
    let page = json!({"worker": id, "chat": chat(&after)});
    assert!(app.call("chat_log_page", page).is_err());

    // Off, its copy is there still and stays until the computer, which alone can say whether it is
    // at work, is back and deletes it.
    coordinator.cut();
    wait(
        || "B is off".into(),
        || listed(&app)[0]["as_of_ms"].as_i64().map(drop),
    );
    let waits = app.call("delete_agent", json!({"agent": there(&before)}));
    let waits = waits.unwrap();
    assert_eq!(waits["deleted"], false, "{waits}");
    assert_eq!(waits["deletion"]["state"], "waits", "{waits}");
    let chat = chat(&before);
    let page = json!({"worker": id, "chat": chat});
    let copied: LogPage = ask(&app, "chat_log_page", page);
    assert_eq!(texts(&copied), ["Go", "said-before-clear"]);
    let chats: LogChats = ask(&app, "chat_log_chats", json!({"worker": id}));
    assert_eq!(said(&chats, &chat).as_deref(), Some("said-before-clear"));
    let kept: OneLogRow = ask(&app, "chat_log_row", by_key);
    assert_eq!(kept.row.unwrap().text, "said-before-clear");

    coordinator.restore();
    gone("the chat before /clear", || {
        holds(&log, "said-before-clear") || copies.holds("said-before-clear")
    });
    let chats: LogChats = ask(&app, "chat_log_chats", json!({"worker": id}));
    assert_eq!(chats.chats, []);
}

#[test]
fn the_app_starts_and_reads_the_chats_with_no_computer_linked() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (_coordinator, socket) = super::served::bridged(scratch.path(), "app");
    let app = wait(
        || "the coordinator serves its app".into(),
        || Client::connect(&socket, "message-log").ok(),
    );
    let listed = app.call("chat_log", json!({})).unwrap();
    assert_eq!(listed["computers"][0]["worker"], "coordinator", "{listed}");
}
