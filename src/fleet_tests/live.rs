//! The reply of an agent on another worker read as it is written: its worker answers, waiting, and
//! one of a release before is told as having none, not as an error.

use super::app_delete::{BRIDGE, connect};
use super::*;

#[test]
fn another_workers_reply_is_read_as_it_is_written_and_an_older_worker_has_none() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "master_worker = \"a\"\n[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let process = vendetta_protocol::process_key("boot", "claude", 7, "11");
    let heard = Arc::new(Mutex::new(Vec::<Value>::new()));
    let old = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answer: Answer = {
        let (heard, old) = (heard.clone(), old.clone());
        Arc::new(move |method, params| match method {
            "list_agents" => Ok(json!({"agents": [{
                "id": "b-1", "provider": "claude", "pid": 7, "session_id": "session",
                "state": "running", "name": "far", "cwd": "/work", "updated_ms": 1,
                "process_key": process, "conversation_key": conversation}]})),
            "list_history" => Ok(json!({"entries": []})),
            "read_agent_live" if old.load(std::sync::atomic::Ordering::Relaxed) => {
                bail!("Unknown tool: read_agent_live")
            }
            "read_agent_live" => {
                heard.lock().unwrap().push(params);
                Ok(
                    json!({"id": "b-1", "supported": true, "cursor": "k.0.2.1.5",
                    "blocks": [{"block": "k.1", "at": 3, "text": "lo", "source": "row"}]}),
                )
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    };
    let _linked = other.link(&coordinator, answer);
    let id = wait(
        || "the other worker's agent is listed".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            Some(agents.find(|agent| agent["name"] == "far")?["id"].clone())
        },
    );
    let read = || {
        a.call(
            "read_agent_live",
            json!({"id": id, "after": "k.0.1.1.3", "wait_ms": 5000}),
        )
    };
    let live = read();
    assert_eq!(live["id"], id, "{live}");
    assert_eq!(live["cursor"], "k.0.2.1.5", "{live}");
    assert_eq!(live["blocks"][0]["text"], "lo", "{live}");
    let asked = heard.lock().unwrap()[0].clone();
    assert_eq!(asked["after"], "k.0.1.1.3", "{asked}");
    assert_eq!(asked["wait_ms"], 5000, "{asked}");
    old.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(read(), json!({"id": id, "supported": false}));
    // The coordinator's own app asks that worker itself.
    let app = connect(&socket);
    let id = wait(
        || "the coordinator's app lists the agent".into(),
        || {
            let listed = app.call("list_agents", json!({})).ok()?;
            let mut agents = listed["agents"].as_array()?.iter();
            Some(agents.find(|agent| agent["name"] == "far")?["id"].clone())
        },
    );
    let read = || app.call("read_agent_live", json!({"id": id})).unwrap();
    assert_eq!(read(), json!({"id": id, "supported": false}));
    old.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(read()["blocks"][0]["text"], "lo");
}
