//! A tool call of another worker's chat, expanded through the coordinator:
//! its worker answers from its own transcript, and its keys come back wrapped.

use super::*;

#[test]
fn another_workers_tool_call_is_read_by_its_conversation() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let heard = Arc::new(Mutex::new(Vec::<Value>::new()));
    let answer: Answer = {
        let heard = heard.clone();
        Arc::new(move |method, params| {
            if method != "read_agent_tool" {
                bail!("The stand-in serves no {method}");
            }
            heard.lock().unwrap().push(params);
            Ok(
                json!({"detail": {"key": "kabc123", "name": "Bash", "status": "ok",
                "input": [{"label": "command", "text": "ls", "style": "code"}],
                "output": "files"}}),
            )
        })
    };
    let _linked = other.link(&coordinator, answer);

    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let wrapped = vendetta_protocol::worker_key(&other.id, &inner).unwrap();
    let read = wait(
        || "the call reaches the other worker".into(),
        || {
            a.try_owner(
                "read_agent_tool",
                json!({"conversation_key": wrapped, "key": "kabc123"}),
            )
            .ok()
        },
    );
    assert_eq!(read["detail"]["output"], "files", "{read}");
    assert_eq!(read["detail"]["key"], "kabc123", "{read}");
    // The other worker is asked by its own key, never the wrapped one.
    assert_eq!(
        heard.lock().unwrap()[0],
        json!({"conversation_key": inner, "key": "kabc123"})
    );

    // A conversation of this worker's own is answered here, not asked of the fleet.
    let before = heard.lock().unwrap().len();
    let local = a.owner(
        "read_agent_tool",
        json!({"conversation_key": inner, "key": "kabc123"}),
    );
    assert!(local["detail"].is_null(), "{local}");
    assert_eq!(heard.lock().unwrap().len(), before);

    // An agent of this worker's is refused: the output is the owner's.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let refused =
        a.0.as_agent(
            &caller,
            "read_agent_tool",
            json!({"conversation_key": wrapped, "key": "kabc123"}),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused:#}");
}
