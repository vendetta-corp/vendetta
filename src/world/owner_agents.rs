//! Agents in the owner's place (once `tests/owner_agents.py`): `[owner]
//! agents_may` applies nothing until the owner confirms it on a card an agent
//! asks for and cannot decide; once confirmed the named methods run for
//! agents and their chats are told; a name taken out stops at once, and one
//! put back or added waits for the owner again.

use super::*;
use vendetta_protocol::rpc::owner::OwnerAgentsState;

fn refused(result: anyhow::Result<Value>) -> String {
    let error = format!("{:#}", result.expect_err("refused"));
    assert!(error.contains("owner_only"), "{error}");
    error
}

#[test]
fn agents_act_in_the_owners_place_only_as_confirmed() {
    let world = World::new();
    let may = |names: &str| world.configure(&format!("[owner]\nagents_may = {names}\n"));
    may(r#"["workflow_install", "workflow_remove"]"#);
    let workflow = world.dir.path().join("careful");
    std::fs::create_dir_all(&workflow).unwrap();
    std::fs::write(
        workflow.join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"careful\"\nversion = \"1\"\n\
         description = \"Careful agents.\"\n[instructions]\nagent = \"agent.md\"\n",
    )
    .unwrap();
    std::fs::write(workflow.join("agent.md"), "Check twice.\n").unwrap();
    let agent = world.spawn(&world.project("owner-project"), "owner-agent");
    let key = agent.key();
    let install = || {
        world.call_as(
            &agent,
            "workflow_install",
            json!({"source": workflow, "live": true, "projects": []}),
        )
    };
    let installed = || -> Vec<String> {
        world.call("workflows", json!({})).unwrap()["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let state = || -> OwnerAgentsState {
        serde_json::from_value(world.call("owner_agents", json!({})).unwrap()).unwrap()
    };

    // Configured, not confirmed: nothing applies, and an agent cannot confirm.
    let shown = state();
    assert_eq!(shown.configured, ["workflow_install", "workflow_remove"]);
    assert!(shown.effective.is_empty());
    assert_eq!(shown.pending, shown.configured);
    refused(install());
    let error = world
        .call(
            "owner_agents_confirm",
            json!({"agents_may": ["workflow_install"]}),
        )
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("changed since it was shown"),
        "{error:#}"
    );
    refused(world.call_as(
        &agent,
        "owner_agents_confirm",
        json!({"agents_may": shown.configured}),
    ));
    let asked = world
        .secret(
            Some(&agent),
            "secret_confirm",
            json!({"subject": "owner_agents", "wait_ms": 0}),
        )
        .unwrap();
    assert_eq!(asked["state"], "pending", "{asked}");
    let requests = world.secret(None, "secret_requests", json!({})).unwrap();
    let cards: Vec<&Value> = requests["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|card| card["confirm"]["subject"] == "owner_agents")
        .collect();
    assert_eq!(cards.len(), 1, "{requests}");
    let card = cards[0];
    assert_eq!(card["id"], asked["request"], "{card}");
    assert_eq!(
        card["requester"]["conversation_key"],
        key.as_str(),
        "{card}"
    );
    let titles: Vec<&str> = card["confirm"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["workflow_install (new)", "workflow_remove (new)", "Never"]
    );
    let decide = json!({"request": card["id"], "allow": true});
    let error = world
        .secret(Some(&agent), "secret_decide", decide.clone())
        .unwrap_err();
    assert!(format!("{error:#}").contains("owner_only"), "{error:#}");
    assert!(state().effective.is_empty());
    assert!(!installed().contains(&"careful".to_owned()));

    // The owner confirms on the card; the agent picks the answer up.
    world.secret(None, "secret_decide", decide).unwrap();
    let confirmed = state();
    assert_eq!(confirmed.effective, shown.configured);
    assert!(confirmed.pending.is_empty());
    let answer = world
        .secret(
            Some(&agent),
            "secret_confirm",
            json!({"subject": "owner_agents", "wait_ms": 0, "request": card["id"]}),
        )
        .unwrap();
    assert_eq!(answer["state"], "granted", "{answer}");
    install().unwrap();
    assert!(installed().contains(&"careful".to_owned()));
    let notes = serde_json::to_value(vendetta_agents::agents::annotations::notes()).unwrap();
    assert!(
        notes["notes"].as_array().unwrap().iter().any(|note| {
            note["conversation_key"] == key.as_str()
                && note["text"].as_str().unwrap().contains("workflow_install")
        }),
        "{notes}"
    );

    // A method the list leaves out stays the owner's.
    refused(world.call_as(
        &agent,
        "workflow_set",
        json!({"name": "careful", "enabled": false}),
    ));
    world
        .call_as(&agent, "workflow_remove", json!({"name": "careful"}))
        .unwrap();
    assert!(!installed().contains(&"careful".to_owned()));

    // Taken out of the config: refused at once. Put back by anyone: waits for
    // the owner again, as does a name never confirmed.
    may(r#"["workflow_remove"]"#);
    refused(install());
    may(r#"["workflow_remove", "workflow_install", "trust_project"]"#);
    let now = state();
    assert_eq!(now.pending, ["workflow_install", "trust_project"]);
    assert_eq!(now.effective, ["workflow_remove"]);
    refused(install());
    let text = crate::control::delegated_cli::text(&now);
    assert!(
        text.contains("trust_project") && text.contains("new, waits for you"),
        "{text}"
    );
    assert!(text.contains("trust a project's vendetta.toml"), "{text}");
}
