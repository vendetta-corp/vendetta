//! Messages the host has in its log, against a scripted sandbox: whose they are, whether the agent
//! they are for runs, and what goes over the link.

use super::*;
use crate::people::sandboxes::route::saved::{
    Runs, cancel, has_ended, is_gone, reach, runs, saves,
};
use vendetta_protocol::{conversation_key, process_key, sandbox_key};

const HARNESS: &str = vendetta_layers_testing::BRIDGED;

fn agent() -> Value {
    json!({"id": "agent-7", "conversation_key": conversation_key("", HARNESS, 7, "11", "chat"),
        "process_key": process_key("boot", HARNESS, 7, "11"), "state": "approval", "takes_given": true})
}

fn host(name: &str) -> (tempfile::TempDir, Arc<vendetta_instance::Instance>) {
    vendetta_layers_testing::serve();
    let folder = tempfile::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new(name);
    instance.set_var("XDG_STATE_HOME", folder.path().join("state"));
    (folder, instance)
}

/// The links of this host, with `linked` alone.
fn only(linked: &Linked) {
    supervisor::install(Arc::new(Links {
        links: Mutex::new([("m".to_owned(), linked.link.clone())].into()),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    }));
}

#[test]
fn a_message_goes_to_the_agent_of_its_conversation_under_the_hosts_id() {
    let (_folder, instance) = host("sandbox-saved");
    let _entered = instance.enter();
    let agent = agent();
    let mut past = agent.clone();
    past["exited"] = json!(false);
    let linked = linked(&[
        ("list_agents", Ok(json!({"agents": [agent]}))),
        ("list_history", Ok(json!({"entries": [past]}))),
        ("send_message", Ok(json!({"submitted": true}))),
        (
            "cancel_prompt",
            Ok(json!({"prompt": "one", "cancelled": true})),
        ),
    ]);
    running(&linked);
    only(&linked);
    let key = |inner: &Value| sandbox_key("m", inner.as_str().unwrap()).unwrap();
    let conversation = key(&agent["conversation_key"]);
    let Runs::Yes(process) = runs(&conversation) else {
        panic!("it runs");
    };
    assert_eq!((process.pid, process.start.as_str()), (7, "11"));
    assert!(process.takes_given && process.asks);
    assert!(!has_ended(&conversation, 7, "11") && !is_gone(&key(&agent["process_key"])));
    // Another process of it did: this one runs since.
    assert!(has_ended(&conversation, 6, "9"));

    let given = "0123456789abcdef0123456789abcdef";
    let line = reach(&conversation).expect("it is reached");
    let answer = line.send(json!({"text": "words", "given": given})).unwrap();
    assert_eq!(answer["submitted"], true);
    let sent = linked.sandbox.asked("send_message");
    assert_eq!(
        sent,
        [json!({"id": "agent-7", "text": "words", "given": given})]
    );
    assert!(cancel(&conversation, given).unwrap().cancelled);
    assert_eq!(
        linked.sandbox.asked("cancel_prompt"),
        [json!({"prompt": given})]
    );

    // It ended: told once the sandbox lists it so, and nothing is sent.
    let ended = json!({"entries": [{"conversation_key": agent["conversation_key"],
        "process_key": agent["process_key"], "exited": true}]});
    linked.sandbox.answer("list_history", Ok(ended));
    linked
        .sandbox
        .answer("list_agents", Ok(json!({"agents": []})));
    linked.sandbox.event(Event::Agents);
    linked.sandbox.event(Event::History);
    wait("its end", || has_ended(&conversation, 7, "11"));
    assert!(matches!(runs(&conversation), Runs::Ended));
    assert!(reach(&conversation).is_none());
    assert_eq!(linked.sandbox.asked("send_message").len(), 1);
}

#[test]
fn an_agent_no_list_names_yet_is_gone_only_when_its_sandbox_says_so() {
    let (_folder, instance) = host("sandbox-saved-starting");
    let _entered = instance.enter();
    let linked = linked(&[
        ("list_agents", Ok(json!({"agents": []}))),
        ("list_history", Ok(json!({"entries": []}))),
        ("process_gone", Ok(json!({"gone": false}))),
    ]);
    running(&linked);
    only(&linked);
    let inner = agent()["process_key"].as_str().unwrap().to_owned();
    let process = sandbox_key("m", &inner).unwrap();
    assert!(!is_gone(&process));
    assert_eq!(
        linked.sandbox.asked("process_gone"),
        [json!({"process_key": inner})]
    );
    linked
        .sandbox
        .answer("process_gone", Ok(json!({"gone": true})));
    assert!(is_gone(&process));
}

#[test]
fn a_sandbox_that_does_not_answer_has_no_agent_that_ended() {
    let (_folder, instance) = host("sandbox-saved-unknown");
    let _entered = instance.enter();
    let agent = agent();
    let linked = linked(&[("list_agents", Ok(json!({"agents": [agent]})))]);
    running(&linked);
    only(&linked);
    let conversation = sandbox_key("m", agent["conversation_key"].as_str().unwrap()).unwrap();
    linked
        .sandbox
        .up
        .lock()
        .unwrap()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    wait("the link's end", || linked.link.linked().is_none());
    assert!(matches!(runs(&conversation), Runs::Unknown));
    assert!(!has_ended(&conversation, 7, "11"));
    assert!(reach(&conversation).is_none());
}

/// An older sandbox, one of another host's, and a harness without a Mod go as they always did.
#[test]
fn only_an_agent_that_takes_the_hosts_ids_has_its_messages_saved_here() {
    let (_folder, instance) = host("sandbox-saves");
    let _entered = instance.enter();
    let own = Link::new(super::super::tests::sandbox("m"));
    let mut others = super::super::tests::sandbox("m");
    others.attached = true;
    let agent = agent();
    assert!(saves(&own, &agent));
    assert!(!saves(&Link::new(others), &agent));
    let mut older = agent.clone();
    older.as_object_mut().unwrap().remove("takes_given");
    assert!(!saves(&own, &older));
    let mut other = agent;
    other["conversation_key"] = json!(conversation_key(
        "",
        vendetta_layers_testing::STRICT,
        7,
        "11",
        "chat"
    ));
    assert!(!saves(&own, &other));
}
