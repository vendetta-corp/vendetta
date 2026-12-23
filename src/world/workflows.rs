//! Workflows by method (once `tests/workflows.py`, which keeps the CLI: its
//! review text, `--yes`, an unknown param, `update --check`'s diff, a hand
//! edit's reload, and `config check`): review shows a workflow whole and installs nothing;
//! install pins the commit reviewed and is refused when the source moved or
//! to a caller that is not the owner; a local folder installs live and is
//! read as it changes; workflows stack global first, then those scoped to a
//! project, by order, the owner's text after each workflow's, params filled
//! in, with a line to ask on conflicts; team settings carry their origin;
//! scope, roles, enable and disable; an update keeps the owner's settings and
//! removes the old commit's files; remove takes the files and the table; the
//! Workflows page does the same from the apps.

use super::*;

const MANIFEST: &str = r#"vendetta_workflow = 1
name = "careful"
version = "1.0.0"
description = "Reviewed changes."

[instructions]
all = "all.md"
manager = "manager.md"
member = "member.md"

[params]
review_rounds = 10

[roles.reviewer]
description = "Reviews each change on its own"
instructions = "reviewer.md"
harness = "codex"

[team]
harness = "omp"
omp = { model = "fixture-model", effort = "low" }

[manager]
max_members = 4
"#;

const LOCAL: &str = r#"vendetta_workflow = 1
name = "shop-rules"
version = "0.1.0"

[instructions]
manager = "manager.md"

[team]
omp = { effort = "high" }
"#;

fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"]).trim().to_owned()
}

#[test]
fn workflows_review_install_stack_update_and_remove() {
    let root = vendetta_layers_testing::tempdir().unwrap();
    let repo = root.path().join("repo");
    let folder = repo.join("workflows/careful");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("vendetta-workflow.toml"), MANIFEST).unwrap();
    for (name, text) in [
        ("all.md", "Commit as you go.\n"),
        (
            "manager.md",
            "Merge after at most {{review_rounds}} review rounds.\n",
        ),
        ("member.md", "Report with the result first.\n"),
        ("reviewer.md", "Approve or list fixes.\n"),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let plain = repo.join("workflows/plain");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(
        plain.join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"plain\"\nversion = \"0.1.0\"\n\n[instructions]\nagent = \"agent.md\"\n",
    )
    .unwrap();
    std::fs::write(plain.join("agent.md"), "Say what you changed.\n").unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let first = head(&repo);
    let source = format!("{}//workflows/careful", repo.display());
    let index = root.path().join("index.json");
    std::fs::write(
        &index,
        json!({"plugins": [], "workflows": [{"name": "plain", "description": "Plain rules",
               "source": format!("{}//workflows/plain", repo.display())}]})
        .to_string(),
    )
    .unwrap();
    // SAFETY: set before the world starts any thread of this test process.
    unsafe { std::env::set_var(vendetta_base::install::index::ENV, &index) };

    let world = World::new();
    // Vendetta's own default workflow is off, so only the installed ones stack.
    world.configure("# the owner's\n[master]\n\n[workflows.default]\nenabled = false\n");
    let config = vendetta_base::config::default_path();
    let data = vendetta_projects::workflows::store::root();
    let table = |name: &str| -> Value {
        let text = std::fs::read_to_string(&config).unwrap();
        let parsed: toml::Table = toml::from_str(&text).unwrap();
        serde_json::to_value(parsed.get("workflows").and_then(|all| all.get(name))).unwrap()
    };
    let effective = |project: &str, role: &str| {
        world
            .call(
                "workflow_effective",
                json!({"project": project, "roles": [role]}),
            )
            .unwrap()
    };
    let text = |project: &str, role: &str| {
        effective(project, role)["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let set = |arguments: Value| world.call("workflow_set", arguments).unwrap();

    // Review: the whole text and settings; nothing written.
    let review = world
        .call("workflow_review", json!({"source": source}))
        .unwrap();
    assert_eq!(review["name"], "careful", "{review}");
    assert_eq!(review["commit"], first.as_str(), "{review}");
    assert_eq!(
        review["instructions"]["manager"], "Merge after at most {{review_rounds}} review rounds.",
        "{review}"
    );
    assert_eq!(
        review["roles"]["reviewer"]["instructions"], "Approve or list fixes.",
        "{review}"
    );
    assert_eq!(review["params"], json!({"review_rounds": 10}), "{review}");
    assert_eq!(
        review["team"],
        json!({"harness": "omp", "omp": {"model": "fixture-model", "effort": "low"}}),
        "{review}"
    );
    assert!(table("careful").is_null() && !data.join("careful").exists());

    // Install: refused to an agent and for a moved source; pinned to the commit seen.
    let agent = world.spawn(&world.project("elsewhere"), "not-owner");
    let refused = world
        .call_as(
            &agent,
            "workflow_install",
            json!({"source": source, "commit": first}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").contains("owner"), "{refused:#}");
    let stale = world
        .call(
            "workflow_install",
            json!({"source": source, "commit": "0".repeat(40)}),
        )
        .unwrap_err();
    assert!(format!("{stale:#}").contains("changed"), "{stale:#}");
    assert!(table("careful").is_null());
    world
        .call(
            "workflow_install",
            json!({"source": source, "commit": first}),
        )
        .unwrap();
    assert_eq!(table("careful"), json!({"source": source}));
    let written = std::fs::read_to_string(&config).unwrap();
    assert!(
        written.starts_with("# the owner's\n[master]\n"),
        "{written}"
    );
    assert!(
        written.contains("[workflows.default]\nenabled = false"),
        "{written}"
    );
    let record = |name: &str| -> Value {
        serde_json::from_slice(&std::fs::read(data.join(name).join("install.json")).unwrap())
            .unwrap()
    };
    assert_eq!(record("careful")["commit"], first.as_str());
    assert_eq!(
        std::fs::read_to_string(data.join("careful").join(&first[..12]).join("reviewer.md"))
            .unwrap(),
        "Approve or list fixes.\n"
    );
    let listed = world.call("workflows", json!({})).unwrap()["workflows"].clone();
    let rows: Vec<(Value, Value, Value)> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["name"].clone(),
                entry["enabled"].clone(),
                entry["builtin"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows[..2],
        [
            (json!("default"), json!(false), json!(true)),
            (json!("careful"), json!(true), rows[1].2.clone()),
        ],
        "{listed}"
    );
    assert_eq!(listed[1]["commit"], first.as_str(), "{listed}");

    // Applied: params filled in, the role's text, the team's settings.
    let manager = effective("shop", "manager");
    let shown = manager["text"].as_str().unwrap();
    assert!(
        shown.contains("Merge after at most 10 review rounds."),
        "{shown}"
    );
    assert!(
        shown.contains("Commit as you go.") && !shown.contains("Report with"),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("## careful ({source} at {})", &first[..12])),
        "{shown}"
    );
    assert!(!shown.contains("conflict"), "{shown}");
    let settings = &manager["settings"];
    assert_eq!(
        settings["harness"],
        json!({"value": "omp", "from": "careful"})
    );
    assert_eq!(
        settings["efforts"]["omp"],
        json!({"value": "low", "from": "careful"})
    );
    assert_eq!(
        settings["max_members"],
        json!({"value": 4, "from": "careful"})
    );
    let plain_agent = text("shop", "agent");
    assert_eq!(
        plain_agent.matches("Commit as you go.").count(),
        1,
        "{plain_agent}"
    );
    assert!(!plain_agent.contains("Merge"), "{plain_agent}");

    // A local folder, live, for one project, after the global one.
    let local = root.path().join("mine");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("vendetta-workflow.toml"), LOCAL).unwrap();
    std::fs::write(local.join("manager.md"), "Ship the shop on Fridays.\n").unwrap();
    world
        .call(
            "workflow_install",
            json!({"source": local, "live": true, "projects": ["shop"]}),
        )
        .unwrap();
    assert_eq!(
        table("shop-rules"),
        json!({"path": local, "projects": ["shop"]})
    );
    let shop = text("shop", "manager");
    assert!(
        shop.find("## careful") < shop.find("## shop-rules"),
        "{shop}"
    );
    assert!(shop.contains("ask the owner which holds"), "{shop}");
    let other = text("other", "manager");
    assert!(
        !other.contains("shop-rules") && other.contains("careful"),
        "{other}"
    );
    let settings = effective("shop", "manager")["settings"].clone();
    assert_eq!(
        settings["efforts"]["omp"],
        json!({"value": "high", "from": "shop-rules"})
    );
    assert_eq!(
        settings["models"]["omp"],
        json!({"value": "fixture-model", "from": "careful"})
    );
    // Read live: an edit shows with no reload.
    std::fs::write(local.join("manager.md"), "Ship the shop on Mondays.\n").unwrap();
    wait("the live edit", || {
        text("shop", "manager").contains("Mondays")
    });

    // The owner's own text, params, scope, roles, order, and switch.
    set(
        json!({"name": "careful", "add": {"manager": "Ask before force-pushing.\n"},
               "params": {"review_rounds": 3}}),
    );
    let careful = table("careful");
    assert_eq!(
        careful["add"],
        json!({"manager": "Ask before force-pushing.\n"})
    );
    assert_eq!(careful["params"], json!({"review_rounds": 3}));
    let shop = text("shop", "manager");
    assert!(
        shop.contains("at most 3 review rounds.\n\nAsk before force-pushing."),
        "{shop}"
    );
    set(json!({"name": "careful", "scope": {"roles": ["member"]}}));
    let shop = text("shop", "manager");
    assert!(
        !shop.contains("careful") && shop.contains("Mondays"),
        "{shop}"
    );
    set(json!({"name": "careful", "scope": {"roles": ["manager", "member"]}, "order": -1}));
    set(json!({"name": "shop-rules", "scope": {}, "order": -5}));
    let other = text("other", "manager");
    assert!(
        other.find("## shop-rules") < other.find("## careful"),
        "{other}"
    );
    set(json!({"name": "shop-rules", "enabled": false}));
    assert_eq!(table("shop-rules")["enabled"], false);
    assert!(!text("shop", "manager").contains("shop-rules"));
    set(json!({"name": "shop-rules", "enabled": true}));
    assert!(
        table("shop-rules")["enabled"].is_null(),
        "{}",
        table("shop-rules")
    );

    // An update: refused for a commit that moved, then the owner's settings kept
    // and the old files gone.
    std::fs::write(
        folder.join("member.md"),
        "Report with the result first, then the risk.\n",
    )
    .unwrap();
    git(&repo, &["commit", "-q", "-am", "second"]);
    let second = head(&repo);
    let stale = world
        .call(
            "workflow_update",
            json!({"name": "careful", "commit": first}),
        )
        .unwrap_err();
    assert!(format!("{stale:#}").contains("changed"), "{stale:#}");
    assert_eq!(record("careful")["commit"], first.as_str());
    world
        .call(
            "workflow_update",
            json!({"name": "careful", "commit": second}),
        )
        .unwrap();
    assert_eq!(record("careful")["commit"], second.as_str());
    assert!(!data.join("careful").join(&first[..12]).exists());
    assert!(data.join("careful").join(&second[..12]).exists());
    let careful = table("careful");
    assert!(!careful["add"].is_null(), "{careful}");
    assert_eq!(careful["params"], json!({"review_rounds": 3}), "{careful}");
    assert_eq!(careful["roles"], json!(["manager", "member"]), "{careful}");
    assert_eq!(careful["order"], -1, "{careful}");
    assert!(text("x", "member").contains("then the risk"));

    // Remove: files and table; a live folder is the owner's and stays.
    world
        .call("workflow_remove", json!({"name": "careful"}))
        .unwrap();
    assert!(table("careful").is_null() && !data.join("careful").exists());
    let names: Vec<Value> = world.call("workflows", json!({})).unwrap()["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].clone())
        .collect();
    assert_eq!(names, [json!("default"), json!("shop-rules")]);
    world
        .call("workflow_remove", json!({"name": "shop-rules"}))
        .unwrap();
    assert!(local.exists());
}

/// A source with user info: fetched with it, listed and told to agents
/// without, and still reviewed and updated by what the listing shows.
#[test]
fn a_workflows_source_is_shown_without_its_user_info() {
    let root = vendetta_layers_testing::tempdir().unwrap();
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        repo.join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"plain\"\nversion = \"0.1.0\"\n\n[instructions]\nagent = \"agent.md\"\n",
    )
    .unwrap();
    std::fs::write(repo.join("agent.md"), "Say what you changed.\n").unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let source = "https://me:invented-pw@git.example.test/o/plain.git";
    let shown = "https://git.example.test/o/plain.git";
    let other = root.path().join("other");
    let status = std::process::Command::new("cp")
        .arg("-r")
        .arg(&repo)
        .arg(&other)
        .status()
        .unwrap();
    assert!(status.success());
    git(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "another's"],
    );
    // Git finds the repository here by that URL alone, its user info too.
    let gitconfig = root.path().join("gitconfig");
    std::fs::write(
        &gitconfig,
        format!(
            "[url \"file://{}\"]\n\tinsteadOf = {source}\n\
             [url \"file://{}\"]\n\tinsteadOf = https://me:invented-pw@git.example.test/o/other.git\n",
            repo.display(),
            other.display()
        ),
    )
    .unwrap();
    // SAFETY: set before the world starts any thread of this test process.
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", &gitconfig) };
    let world = World::new();
    let config = vendetta_base::config::default_path();
    let review = |source: &str| {
        let review = world
            .call("workflow_review", json!({"source": source}))
            .unwrap();
        assert!(!review.to_string().contains("invented-pw"), "{review}");
        review["commit"].as_str().unwrap().to_owned()
    };
    let install = |source: &str, commit: &str| {
        world.call(
            "workflow_install",
            json!({"source": source, "commit": commit}),
        )
    };
    let first = review(source);
    let entry = install(source, &first).unwrap();
    assert_eq!(entry["source"], shown, "{entry}");
    let effective = world
        .call(
            "workflow_effective",
            json!({"project": "shop", "roles": ["agent"]}),
        )
        .unwrap();
    let text = effective.to_string();
    assert!(text.contains(shown), "{text}");
    assert!(!text.contains("invented-pw"), "{text}");

    std::fs::write(repo.join("agent.md"), "Say why too.\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "second"]);
    let second = review(shown);
    assert_ne!(first, second);
    let entry = world
        .call(
            "workflow_update",
            json!({"name": "plain", "commit": second}),
        )
        .unwrap();
    assert_eq!(entry["commit"], second.as_str(), "{entry}");
    // Installed again as listed: the config keeps the login the owner wrote.
    install(shown, &second).unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains(source), "{text}");

    // Pointed at another repository by hand: the listing's is what a review
    // fetches, and an update, which would replace this one, says so.
    let listed = "https://git.example.test/o/other.git";
    world.configure(&format!(
        "[workflows.plain]\nsource = \"{}\"\n",
        source.replace("/plain.git", "/other.git")
    ));
    assert_eq!(
        world.call("workflows", json!({})).unwrap()["workflows"][1]["source"],
        listed
    );
    let others = review(listed);
    assert_eq!(others, head(&other));
    let refused = world
        .call(
            "workflow_update",
            json!({"name": "plain", "commit": others}),
        )
        .unwrap_err();
    let refused = format!("{refused:#}");
    assert!(
        refused.contains(&format!("installed from {shown}: remove it first")),
        "{refused}"
    );
    assert!(!refused.contains("invented-pw"), "{refused}");

    // Another folder of the repository, given without a login, has none, here
    // where git finds the repository without one alone, and in the config.
    let extra = repo.join("extra");
    std::fs::create_dir(&extra).unwrap();
    std::fs::write(
        extra.join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"extra\"\nversion = \"0.1.0\"\n\n[instructions]\nagent = \"agent.md\"\n",
    )
    .unwrap();
    std::fs::write(extra.join("agent.md"), "Say less.\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "extra"]);
    let found = format!(
        "[url \"file://{}\"]\n\tinsteadOf = {shown}\n",
        repo.display()
    );
    std::fs::write(&gitconfig, found).unwrap();
    let folder = format!("{shown}//extra");
    install(&folder, &review(&folder)).unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    let written: toml::Table = text.parse().unwrap();
    assert_eq!(
        written["workflows"]["extra"]["source"].as_str(),
        Some(folder.as_str())
    );
}
