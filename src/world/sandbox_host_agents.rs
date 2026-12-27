//! A host agent and a sandbox's agents:
//!
//! - it is refused a sandbox agent's mute and any origin claim, and its
//!   prompt there is recorded as its own;
//! - an agent it starts in the sandbox is its muted member, listed beneath
//!   it, until it releases it.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "demo";

#[test]
fn a_host_agent_manages_its_sandbox_member_but_never_mutes_or_speaks_for_others() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "300")],
    );
    host.create(NAME);
    let repo = &host.repos[NAME];
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": repo}),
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
    let manager = host.worker.start_agent(repo, "host-manager");
    let mut manager_key = Value::Null;
    wait("the host agent listed", || {
        let listed = host.worker.call("list_agents", json!({})).unwrap();
        manager_key = listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            // Before it says its session, its process's key stands in.
            .find(|listed| listed["pid"] == manager.pid && listed["session_id"] != "")
            .map(|listed| listed["conversation_key"].clone())
            .unwrap_or(Value::Null);
        manager_key.is_string()
    });
    let call = |method: &str, params: Value| host.worker.as_agent(&manager, method, params);

    // It may not mute a sandbox's agent or claim an origin.
    let mute = call(
        "mute_agents",
        json!({"agents": [agent["process_key"]], "muted": true}),
    );
    assert!(
        format!("{:#}", mute.as_ref().unwrap_err()).contains("sandbox_unsupported"),
        "{mute:?}"
    );
    let claimed = call(
        "send_message",
        json!({"id": agent["conversation_key"], "text": "claimed", "origin": {"kind": "owner"}}),
    );
    assert!(
        format!("{:#}", claimed.as_ref().unwrap_err()).contains("origin"),
        "{claimed:?}"
    );
    let sent = call(
        "send_message",
        json!({"id": agent["conversation_key"], "text": "from a host agent"}),
    )
    .unwrap();
    assert_ne!(sent["submitted"], false, "{sent}");
    let owner = host.worker.owner();
    let prompts = |args: Value| host.worker.as_agent(&owner, "prompts", args).unwrap();
    let mut recorded = Value::Null;
    wait("the host agent's prompt recorded as its own", || {
        recorded = prompts(json!({}))["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|prompt| {
                prompt["origin"]["kind"] == "agent"
                    && prompt["conversation_key"] == agent["conversation_key"]
            })
            .cloned()
            .unwrap_or(Value::Null);
        !recorded.is_null()
    });
    // Asked by the id it lists, the sandbox answers for it; one the sandbox
    // never had is not there, and not waited for.
    let id = recorded["prompt"].as_str().unwrap();
    assert!(id.starts_with(&format!("{NAME}:")), "{recorded}");
    let named = prompts(json!({"prompts": [id, format!("{NAME}:none")]}));
    assert_eq!(named["prompts"].as_array().unwrap().len(), 1, "{named}");
    assert_eq!(named["prompts"][0]["prompt"], id, "{named}");
    assert!(named.get("unanswered").is_none(), "{named}");

    // An agent it starts in the sandbox is its muted member.
    let created = call(
        "create_agent",
        json!({"project": NAME, "provider": "fixture", "cwd": repo,
               "prompt": "hello from the host manager"}),
    )
    .unwrap();
    assert!(
        created["team"] == true && created["muted"] == true,
        "{created}"
    );
    assert!(
        created["process_key"]
            .as_str()
            .unwrap()
            .starts_with(&format!("vendetta:machine:v1/{}:{NAME}/", NAME.len())),
        "{created}"
    );
    let mut member = Value::Null;
    wait("the member listed beneath its manager", || {
        member = host
            .agents(NAME)
            .into_iter()
            .find(|listed| listed["process_key"] == created["process_key"])
            .unwrap_or(Value::Null);
        member["managers"]
            .as_array()
            .is_some_and(|managers| managers.contains(&manager_key))
    });
    assert_eq!(member["muted"], true, "{member}");
    let teams = host.worker.call("teams", json!({})).unwrap();
    assert!(
        teams["managers"]
            .get(member["conversation_key"].as_str().unwrap())
            .is_some(),
        "{teams}"
    );

    // Released by it, it is its member no more.
    let released = call(
        "release_agents",
        json!({"agents": [member["conversation_key"]]}),
    )
    .unwrap();
    assert!(
        released["released"]
            .as_array()
            .is_some_and(|released| !released.is_empty())
            || released["released"] == true,
        "{released}"
    );
    wait("the member released", || {
        !host.agents(NAME).iter().any(|listed| {
            listed["process_key"] == created["process_key"]
                && listed["managers"]
                    .as_array()
                    .is_some_and(|managers| managers.contains(&manager_key))
        })
    });
}
