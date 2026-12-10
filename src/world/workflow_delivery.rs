//! Workflow delivery (once `tests/workflow_delivery.py`, which keeps Codex's
//! launch argument and omp's system channel): `agent_instructions` names a
//! listed agent's roles and text, to the owner and to the agent itself; a
//! harness with neither channel gets them once ahead of its first prompt or
//! brief; a named role picks its harness and effort and adds its text to its
//! base role's; `max_members` and `sub_managers` refuse a manager's create;
//! a project file's workflows apply once trusted, a name added later once
//! approved, an unknown one noted, none once untrusted.

use super::*;

const MANIFEST: &str = r#"vendetta_workflow = 1
name = "rules"
version = "1.0.0"

[instructions]
manager = "manager.md"
member = "member.md"
agent = "agent.md"

[manager]
max_members = 1
sub_managers = false

[roles.reviewer]
base = "member"
instructions = "reviewer.md"
harness = "fixture"
fixture = { effort = "high" }
"#;

fn workflow(folder: &Path, manifest: &str, files: &[(&str, &str)]) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("vendetta-workflow.toml"), manifest).unwrap();
    for (name, text) in files {
        std::fs::write(folder.join(name), text).unwrap();
    }
}

#[test]
fn workflows_reach_each_role_once_and_a_project_file_gates_its_own() {
    // SAFETY: set before the world starts any thread of this test process.
    unsafe { std::env::set_var("VENDETTA_TEST_PROJECT_READ_MS", "100") };
    let world = World::with_tmux();
    let root = world.dir.path();
    workflow(
        &root.join("rules"),
        MANIFEST,
        &[
            ("manager.md", "MANAGER RULES\n"),
            ("member.md", "MEMBER RULES\n"),
            ("reviewer.md", "REVIEWER RULES\n"),
            ("agent.md", "AGENT RULES\n"),
        ],
    );
    let mut config = format!(
        "[master.start]\n[workflows.rules]\npath = {:?}\n",
        root.join("rules")
    );
    for name in ["scoped", "later"] {
        let folder = root.join(name);
        workflow(
            &folder,
            &format!(
                "vendetta_workflow = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[instructions]\nall = \"all.md\"\n"
            ),
            &[("all.md", &format!("{} RULES\n", name.to_uppercase()))],
        );
        config += &format!("[workflows.{name}]\npath = {folder:?}\nprojects = [\"elsewhere\"]\n");
    }
    world.configure(&config);
    let work = world.repo("work");
    commit(
        &work,
        "vendetta.toml",
        "project = \"work\"\nworkflows = [\"scoped\", \"nobody\"]\n",
    );

    let a = world.start("work", "a", &work, "wd-a");
    let key = a.key();
    let text = || -> String {
        world
            .call("agent_instructions", json!({"key": key}))
            .unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mine = world
        .call("agent_instructions", json!({"key": key}))
        .unwrap();
    assert_eq!(mine["roles"], json!(["agent"]), "{mine}");
    assert_eq!(mine["project"], "work", "{mine}");
    assert!(
        mine["text"].as_str().unwrap().contains("AGENT RULES"),
        "{mine}"
    );
    assert!(
        !mine["text"].as_str().unwrap().contains("MANAGER RULES"),
        "{mine}"
    );
    let own = world.call_as(&a, "agent_instructions", json!({})).unwrap();
    assert_eq!(own["key"], key.as_str(), "{own}");
    assert_eq!(own["text"], mine["text"]);

    // No system channel and no launch argument: once, ahead of the first prompt.
    let create = |extra: Value| {
        let mut arguments = json!({"cwd": work, "project": "work"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        arguments
    };
    let plain = world.created(
        &world
            .call(
                "create_agent",
                create(json!({"provider": "fixture", "prompt": "First task"})),
            )
            .unwrap(),
    );
    wait("the first prompt", || plain.typed().contains("First task"));
    let first = plain.typed();
    assert_eq!(first.matches("AGENT RULES").count(), 1, "{first}");
    assert!(
        first.find("AGENT RULES") < first.find("First task"),
        "{first}"
    );

    // A manager: its text ahead of its brief; its member reads the member text.
    let receipt = world
        .call(
            "create_agent",
            create(
                json!({"provider": "fixture", "manager": true, "members": [key],
                          "task": "Ship the release"}),
            ),
        )
        .unwrap();
    let lead = world.created(&receipt);
    wait("the brief", || lead.typed().contains("Ship the release"));
    let brief = lead.typed();
    assert_eq!(brief.matches("MANAGER RULES").count(), 1, "{brief}");
    assert!(
        brief.find("MANAGER RULES") < brief.find("Ship the release"),
        "{brief}"
    );
    assert!(!brief.contains("AGENT RULES"), "{brief}");
    let roles = |key: &str| {
        world
            .call("agent_instructions", json!({"key": key}))
            .unwrap()["roles"]
            .clone()
    };
    assert_eq!(roles(&lead.key()), json!(["manager"]));
    assert_eq!(roles(&key), json!(["member"]));
    assert!(text().contains("MEMBER RULES"));

    // A named role: its harness and effort, its text after its base role's.
    let receipt = world
        .call(
            "create_agent",
            create(json!({"role": "reviewer", "prompt": "Review it"})),
        )
        .unwrap();
    assert_eq!(receipt["provider"], "fixture", "{receipt}");
    let reviewer = world.created(&receipt);
    wait("the reviewer's prompt", || {
        reviewer.typed().contains("Review it")
    });
    let review = reviewer.typed();
    assert!(
        review.contains("REVIEWER RULES") && review.contains("MEMBER RULES"),
        "{review}"
    );
    assert!(!review.contains("AGENT RULES"), "{review}");
    assert!(
        reviewer.args().iter().any(|arg| arg == "--thinking=high"),
        "{:?}",
        reviewer.args()
    );
    let own = world
        .call("agent_instructions", json!({"key": receipt["process_key"]}))
        .unwrap();
    assert_eq!(own["role"], "reviewer", "{own}");
    assert_eq!(own["roles"], json!(["member"]), "{own}");
    assert!(
        own["text"].as_str().unwrap().contains("REVIEWER RULES"),
        "{own}"
    );
    let unknown = world
        .call("create_agent", create(json!({"role": "nobody"})))
        .unwrap_err();
    assert!(
        format!("{unknown:#}").contains("declares the role nobody"),
        "{unknown:#}"
    );

    // The workflow's team limits.
    let full = world
        .call_as(
            &lead,
            "create_agent",
            create(json!({"provider": "fixture"})),
        )
        .unwrap_err();
    assert!(
        format!("{full:#}").contains("keeps a team to 1 members"),
        "{full:#}"
    );
    let sub = world
        .call_as(
            &lead,
            "create_agent",
            create(json!({"provider": "fixture", "manager": true})),
        )
        .unwrap_err();
    assert!(
        format!("{sub:#}").contains("starts no sub-managers"),
        "{sub:#}"
    );
    assert_eq!(
        world.call("teams", json!({})).unwrap()["teams"][0]["members"],
        json!([key])
    );

    // A project file's workflows: trust gates them, a later name waits for
    // approval, an unknown one is noted, untrusting takes them away.
    world.reconcile();
    let folder = work.to_str().unwrap().to_owned();
    let ours = || -> Value {
        world.call("project_files", json!({})).unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["folder"] == folder.as_str())
            .cloned()
            .unwrap_or(Value::Null)
    };
    wait("the project file", || ours()["state"] == "untrusted");
    let found = ours();
    assert_eq!(found["workflows"], json!(["scoped", "nobody"]), "{found}");
    assert!(
        found["note"]
            .as_str()
            .unwrap_or_default()
            .contains("nobody"),
        "{found}"
    );
    assert!(!text().contains("SCOPED RULES"));

    world
        .call(
            "trust_project",
            json!({"folder": folder, "trusted": true, "hash": found["hash"]}),
        )
        .unwrap();
    wait("the file's workflow applies", || {
        text().contains("SCOPED RULES")
    });
    assert!(
        text().find("MEMBER RULES") < text().find("SCOPED RULES"),
        "{}",
        text()
    );

    commit(
        &work,
        "vendetta.toml",
        "project = \"work\"\nworkflows = [\"scoped\", \"nobody\", \"later\"]\n",
    );
    let pending = |file: &Value| {
        file["pending"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|item| item["kind"] == "workflow" && item["id"] == "later")
        })
    };
    wait("the added workflow waits", || pending(&ours()));
    let waiting = ours();
    assert!(
        !text().contains("LATER RULES") && text().contains("SCOPED RULES"),
        "{}",
        text()
    );
    world
        .call(
            "approve_project_item",
            json!({"folder": folder, "kind": "workflow", "id": "later", "hash": waiting["hash"]}),
        )
        .unwrap();
    wait("the approved workflow applies", || {
        text().contains("LATER RULES")
    });
    assert!(
        text().find("SCOPED RULES") < text().find("LATER RULES"),
        "{}",
        text()
    );

    commit(
        &work,
        "vendetta.toml",
        "project = \"work\"\nworkflows = [\"later\"]\n",
    );
    wait("a workflow taken out stops", || {
        !text().contains("SCOPED RULES")
    });
    assert!(text().contains("LATER RULES"));
    world
        .call("trust_project", json!({"folder": folder, "trusted": false}))
        .unwrap();
    wait("an untrusted file's workflow stops", || {
        !text().contains("LATER RULES")
    });
}
