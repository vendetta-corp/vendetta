//! What the coordinator asks of a worker to read one of its agents.

use super::*;
use vendetta_protocol::process_key;

/// Reading another worker's agent asks that worker for the one agent, never
/// for its whole listing, which clients read several times a second.
#[test]
fn a_relayed_read_asks_for_one_agent_not_all() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "icons = \"text\"\n");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let key = process_key("boot", "codex", 4242, "77");
    // Protocol 7: a worker of a build from before `agent_known`.
    for (protocol, found_by) in [(LINK_PROTOCOL, "agent_known"), (7, "list_agents")] {
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let answer: Answer = {
            let (asked, key) = (asked.clone(), key.clone());
            Arc::new(move |method, params| {
                asked.lock().unwrap().push(method.to_owned());
                let agent = json!({"id": "theirs", "process_key": key, "conversation_key": key,
                    "provider": "codex", "pid": 4242, "state": "running"});
                match method {
                    "list_agents" => Ok(json!({"agents": [agent]})),
                    "agent_known" if params["key"] == key => Ok(json!({"agent": agent})),
                    "agent_known" => Ok(json!({})),
                    "read_agent_progress" => {
                        assert_eq!(params["id"], "theirs");
                        Ok(json!({"items": [], "protocol": protocol}))
                    }
                    _ => bail!("The stand-in serves no {method}"),
                }
            })
        };
        let link = b.link_speaking(protocol, &coordinator, answer);
        let read = wait(
            || format!("A reads B's agent over link protocol {protocol}"),
            || {
                let id = a.call("list_agents", json!({}))["agents"]
                    .as_array()?
                    .iter()
                    .find(|agent| agent["worker"]["id"] == b.id.as_str())?["id"]
                    .clone();
                asked.lock().unwrap().clear();
                let read =
                    a.0.call("read_agent_progress", json!({"id": id}))
                        .ok()
                        .filter(|read| read["protocol"] == protocol)?;
                // A's own clients may list at any time; only this counts here.
                let asked = asked.lock().unwrap().clone();
                Some((read, asked))
            },
        );
        let (_, asked) = read;
        let at = asked
            .iter()
            .position(|method| method == "read_agent_progress")
            .unwrap();
        assert!(
            asked[..at].iter().any(|method| method == found_by),
            "{asked:?}"
        );
        if protocol == LINK_PROTOCOL {
            assert!(
                !asked[..at].iter().any(|method| method == "list_agents"),
                "{asked:?}"
            );
        }
        link.close();
    }
}
