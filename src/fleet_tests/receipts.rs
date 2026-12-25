//! What became of a prompt sent to another worker's agent, and what the owner
//! may still do about it: `prompts`, `cancel_prompt` and Send now ask the
//! worker that took it, by that worker's own id, as `cancel_alert` does for its
//! alerts. While that worker does not answer its prompts are still waited for,
//! never read as gone.

use super::*;
use vendetta_protocol::{Event, Topic};

const PROMPT: &str = "5f-1";
/// A prompt of a sandbox on that worker, as it names it.
const INNER: &str = "shop:5f-2";

type Heard = Arc<Mutex<Vec<(String, Value)>>>;

/// A stand-in with one agent, two prompts that wait, and an alert.
fn remote(process: String, conversation: String, heard: Heard) -> Answer {
    Arc::new(move |method, params| {
        heard
            .lock()
            .unwrap()
            .push((method.to_owned(), params.clone()));
        let prompt = |id: &str| {
            json!({"prompt": id, "conversation_key": conversation, "delivery": "waiting",
                "cancellable": true, "changed_ms": 1, "origin": {"kind": "owner"},
                "text_hash": "h"})
        };
        Ok(match method {
            "list_agents" => json!({"agents": [{
                "id": "theirs", "process_key": process, "conversation_key": conversation,
                "provider": "claude", "project": "p", "cwd": "/p", "state": "running",
                "pid": 7, "pane": "", "sessions": []
            }]}),
            "list_history" => json!({"entries": []}),
            "list_projects" => json!({"projects": []}),
            "agent_notes" => json!({"notes": []}),
            "alerts" => json!({"alerts": [{"id": 3, "text": "Tea", "sound": "default",
                "origin": "owner", "set_ms": 1, "at_ms": 9_000_000_000_000_i64,
                "state": "pending"}]}),
            "send_message" => json!({"id": params["id"], "submitted": true, "completed": false,
                "prompt": PROMPT, "delivery": "waiting"}),
            "interrupt_agent" => json!({"id": params["id"], "interrupt_sent": true}),
            "prompts" => json!({"prompts": [prompt(PROMPT)], "unanswered": [INNER]}),
            "cancel_prompt" => json!({"prompt": params["prompt"], "cancelled": true}),
            "cancel_alert" => json!({"id": params["id"]}),
            _ => json!({}),
        })
    })
}

#[test]
fn a_prompt_sent_to_another_workers_agent_is_followed_and_withdrawn_there() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let process = vendetta_protocol::process_key("boot", "claude", 7, "11");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let heard = Heard::default();
    let last = |method: &str| {
        let heard = heard.lock().unwrap();
        let found = heard.iter().rev().find(|(name, _)| name == method);
        found.map(|(_, params)| params.clone())
    };
    let linked = other.link(
        &coordinator,
        remote(process, conversation.clone(), heard.clone()),
    );
    let wrapped = vendetta_protocol::worker_key(&other.id, &conversation).unwrap();
    wait(
        || "A lists the other worker's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == wrapped.as_str())
                .then_some(())
        },
    );

    let sent = a.owner("send_message", json!({"id": wrapped, "text": "hello"}));
    let prompt = vendetta_protocol::worker_prompt(&other.id, PROMPT);
    let inner = vendetta_protocol::worker_prompt(&other.id, INNER);
    assert_eq!(sent["prompt"], prompt.as_str(), "{sent}");

    // Followed there by its own id; one this worker never had is not there.
    let listed = a.owner("prompts", json!({"prompts": [prompt, inner, "5f-9"]}));
    assert_eq!(
        last("prompts").unwrap(),
        json!({"prompts": [PROMPT, INNER]})
    );
    let states = listed["prompts"].as_array().unwrap();
    assert_eq!(states.len(), 1, "{listed}");
    assert_eq!(states[0]["prompt"], prompt.as_str(), "{listed}");
    assert_eq!(states[0]["conversation_key"], wrapped.as_str(), "{listed}");
    assert_eq!(states[0]["delivery"], "waiting", "{listed}");
    // A sandbox of that worker's did not answer it.
    assert_eq!(listed["unanswered"], json!([inner]), "{listed}");
    // This worker's own alone asks no one.
    let asked = heard.lock().unwrap().len();
    a.owner("prompts", json!({"prompts": ["5f-9"]}));
    a.owner("prompts", json!({}));
    let heard_since = heard.lock().unwrap()[asked..].to_vec();
    assert!(
        !heard_since.iter().any(|(method, _)| method == "prompts"),
        "{heard_since:?}"
    );
    // One conversation's, for who sent each.
    a.owner("prompts", json!({"conversation_key": wrapped}));
    assert_eq!(
        last("prompts").unwrap(),
        json!({"conversation_key": conversation})
    );

    // Send now names the prompt it is for.
    a.owner("interrupt_agent", json!({"id": wrapped, "held": prompt}));
    assert_eq!(last("interrupt_agent").unwrap()["held"], PROMPT);

    // Withdrawn there, for the owner alone.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let listed = a.owner("alerts", json!({}));
    let alert = listed["alerts"][0]["id"].clone();
    assert_ne!(alert, json!(3), "{listed}");
    for (method, args) in [
        ("cancel_prompt", json!({"prompt": prompt})),
        ("cancel_alert", json!({"id": alert})),
    ] {
        let refused = a.0.as_agent(&caller, method, args.clone()).unwrap_err();
        assert!(
            refused.to_string().contains("owner_only"),
            "{method}: {refused:#}"
        );
        assert_eq!(last(method), None, "{method} was asked for an agent");
        let done = a.owner(method, args.clone());
        for (name, value) in args.as_object().unwrap() {
            assert_eq!(done[name], *value, "{method}: {done}");
        }
    }
    assert_eq!(last("cancel_prompt").unwrap(), json!({"prompt": PROMPT}));
    assert_eq!(last("cancel_alert").unwrap(), json!({"id": 3}));

    // Its change is heard here.
    let router = a.0.subscribed(&[Topic::Prompts]);
    linked.link.event(&Event::Prompts);
    let heard_event = || {
        wait(
            || "A hears of the other worker's prompts".into(),
            || {
                let event = router.next_event(Duration::from_millis(200)).unwrap();
                (event == Some(Event::Prompts)).then_some(())
            },
        )
    };
    heard_event();

    // Not linked: nothing is known of it, and nothing was withdrawn.
    drop(linked);
    let unknown = || a.owner("prompts", json!({"prompts": [prompt]}));
    wait(
        || format!("the prompt is unanswered: {}", unknown()),
        || (unknown() == json!({"prompts": [], "unanswered": [prompt]})).then_some(()),
    );
    let refused =
        |method: &str, args: Value| format!("{:#}", a.try_owner(method, args).unwrap_err());
    for (method, args) in [
        ("cancel_prompt", json!({"prompt": prompt})),
        ("cancel_alert", json!({"id": alert})),
    ] {
        let error = refused(method, args);
        assert!(
            error.contains("other is not linked to the coordinator now"),
            "{method}: {error}"
        );
    }
    // Nor while this worker is not.
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    assert_eq!(unknown(), json!({"prompts": [], "unanswered": [prompt]}));
    for (method, args) in [
        ("cancel_prompt", json!({"prompt": prompt})),
        ("cancel_alert", json!({"id": alert})),
    ] {
        let error = refused(method, args);
        assert!(
            error.contains("this host is not linked to it"),
            "{method}: {error}"
        );
    }
    // Back, whoever follows a prompt asks again.
    while router.next_event(Duration::ZERO).unwrap().is_some() {}
    coordinator.restore();
    heard_event();
}
