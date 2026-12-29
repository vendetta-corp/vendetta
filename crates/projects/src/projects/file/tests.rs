//! Unit tests for `vendetta.toml` checking, workflow declarations, versions,
//! idle-stop defaults, and trust storage.

use super::check::{in_sandbox, inside_clone};
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use vendetta_agents::agents::bindings::{load, update_in};

fn folder() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(temp.path()).unwrap().join("shop");
    fs::create_dir_all(folder.join("backend")).unwrap();
    (temp, folder)
}

#[test]
fn a_file_without_a_project_takes_the_one_its_folder_is_known_as() {
    vendetta_layers_testing::serve();
    let (_temp, folder) = folder();
    let text = "[schedules.daily]\ncron = \"0 9 * * *\"\nprompt = \"Go\"\n";
    let known = check(&folder, text, None, Some("Shop Company")).unwrap();
    assert_eq!(known.project, "Shop Company");
    let unknown = check(&folder, text, None, None).unwrap();
    assert_eq!(
        unknown.project,
        folder.file_name().unwrap().to_str().unwrap()
    );
    let named = check(
        &folder,
        &format!("project = \"shop\"\n{text}"),
        None,
        Some("Shop Company"),
    );
    assert_eq!(named.unwrap().project, "shop");
    // Known as the Master's project, it declares nothing.
    assert!(check(&folder, text, Some("Shop Company"), Some("Shop Company")).is_err());
}

#[test]
fn a_file_checks_its_agents_teams_and_schedules() {
    vendetta_layers_testing::serve();
    let (_temp, folder) = folder();
    let checked = check(
        &folder,
        r#"
[agents.lead]
name = "Lead"
provider = "fixture"
brief = "Lead it"
[agents.backend]
provider = "fixture"
manager = "lead"
cwd = "backend"
[agents.db]
provider = "fixture"
manager = "backend"
[schedules.nightly]
cron = "0 3 * * *"
agent = "lead"
prompt = "Review"
[schedules.deps]
provider = "fixture"
reuse = true
prompt = "Deps"
"#,
        None,
        None,
    )
    .unwrap();
    assert_eq!(checked.project, "shop");
    let ids: Vec<_> = checked.agents.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["lead", "backend", "db"], "managers first");
    assert!(checked.agents[0].manager && checked.agents[1].manager);
    assert!(!checked.agents[2].manager);
    assert!(checked.agents[1].cwd.ends_with("shop/backend"));
    let nightly = checked
        .schedules
        .iter()
        .find(|s| s.id.ends_with("-nightly"))
        .unwrap();
    assert!(nightly.id.starts_with(vendetta_scheduler::SCHEDULE_PREFIX));
    assert_eq!(nightly.provider, "fixture");
    assert_eq!(nightly.tmux_session, "shop");
    assert_eq!(
        nightly.source.as_ref().unwrap().agent.as_deref(),
        Some("lead")
    );
    assert!(checked.schedules.iter().any(|s| s.reuse));
}

#[test]
fn a_file_names_workflows_and_trusting_approves_them() {
    let (_temp, folder) = folder();
    let text = "project = \"shop\"\nworkflows = [\"careful-teams\", \"nobody\"]\n";
    let checked = check(&folder, text, None, None).unwrap();
    assert_eq!(checked.workflows, ["careful-teams", "nobody"]);
    assert!(
        check(&folder, "project = \"shop\"\n", None, None)
            .unwrap()
            .workflows
            .is_empty()
    );
    assert_eq!(
        items_in(text),
        ["workflow:careful-teams", "workflow:nobody"]
            .map(str::to_owned)
            .into()
    );
    // Names have no version: only agents and schedules change in place.
    assert!(versions_in(text).is_empty());
    for (bad, why) in [
        ("workflows = [\"Careful\"]", "not a workflow name"),
        ("workflows = [\"a\", \"a\"]", "named twice"),
        ("workflows = \"a\"", "invalid type"),
    ] {
        let error = check(&folder, bad, None, Some("shop"))
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default();
        assert!(error.contains(why), "{bad}: {error}");
    }
    let many = (0..17)
        .map(|n| format!("\"w{n}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let error = check(
        &folder,
        &format!("workflows = [{many}]"),
        None,
        Some("shop"),
    )
    .err()
    .map(|error| format!("{error:#}"))
    .unwrap_or_default();
    assert!(error.contains("at most 16"), "{error}");
}

fn tables(text: &str) -> (Tables, Tables) {
    let mut table: toml::Table = toml::from_str(text).unwrap();
    let mut take = |key: &str| -> Tables {
        match table.remove(key) {
            Some(toml::Value::Table(by_id)) => by_id
                .into_iter()
                .map(|(id, value)| (id, value.as_table().unwrap().clone()))
                .collect(),
            _ => Tables::new(),
        }
    };
    (take("agents"), take("schedules"))
}

#[test]
fn a_workflows_agents_and_schedules_check_as_a_files_under_its_name() {
    vendetta_layers_testing::serve();
    let (_temp, folder) = folder();
    let (agents, schedules) = tables(
        r#"
[agents.general]
provider = "fixture"
manager = true
role = "lead"
[agents.helper]
provider = "fixture"
manager = "general"
cwd = "backend"
[schedules.review]
agent = "general"
prompt = "Review the pull request in the data."
"#,
    );
    check_declared(&agents, &schedules, &["lead"]).unwrap();
    let (agents_in, schedules_in) =
        check_workflow(&folder, "shop", None, "flow", &agents, &schedules).unwrap();
    let ids: Vec<_> = agents_in.iter().map(|agent| agent.id.as_str()).collect();
    assert_eq!(ids, ["flow.general", "flow.helper"]);
    assert_eq!(agents_in[0].role.as_deref(), Some("lead"));
    assert_eq!(agents_in[1].managed_by.as_deref(), Some("flow.general"));
    assert!(agents_in[1].cwd.ends_with("shop/backend"));
    let review = &schedules_in[0];
    let source = review.source.as_ref().unwrap();
    assert_eq!(source.id, "flow.review");
    assert_eq!(source.agent.as_deref(), Some("flow.general"));
    assert_eq!(
        review.id,
        vendetta_scheduler::schedule_id(folder.to_str().unwrap(), "flow.review")
    );
    // Neither cron nor at: only a trigger runs it.
    assert!(review.cron.is_none() && review.at.is_none());
    assert_eq!(review.tmux_session, "shop");
    // Its project's trust is all it needs; a file's own ids need approval.
    let init = vendetta_instance::command("git")
        .args(["init", "-q"])
        .current_dir(&folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let folder = folder.to_str().unwrap();
    let mut trust = Trust::default();
    trust.projects.insert(
        project_key(folder).unwrap(),
        Trusted {
            trusted_ms: 1,
            approved: BTreeSet::new(),
            versions: BTreeMap::new(),
        },
    );
    assert!(trust.approves(folder, "agent", "flow.general"));
    assert!(trust.approves(folder, "schedule", "flow.review"));
    assert!(!trust.approves(folder, "agent", "general"));
    assert!(!Trust::default().approves(folder, "agent", "flow.general"));
    for (text, roles, why) in [
        (
            "[agents.a]
role = \"nobody\"",
            vec![],
            "not one of the workflow's [roles]",
        ),
        (
            "[agents.a]
bogus = 1",
            vec![],
            "unknown field",
        ),
        (
            "[agents.a]
cwd = \"..\"",
            vec![],
            "leaves the project folder",
        ),
        (
            "[agents.a]
manager = \"b\"",
            vec![],
            "not another",
        ),
        (
            "[schedules.s]\nprompt = \"x\"\nagent = \"b\"",
            vec![],
            "not one of the workflow's agents",
        ),
        (
            "[schedules.s]\nprompt = \"x\"\ncron = \"nope\"",
            vec![],
            "schedules.s",
        ),
    ] {
        let (agents, schedules) = tables(text);
        let error = check_declared(&agents, &schedules, &roles)
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default();
        assert!(error.contains(why), "{text}: {error}");
    }
}

#[test]
fn bad_files_say_why() {
    vendetta_layers_testing::serve();
    let (_temp, folder) = folder();
    for (text, why) in [
        ("[agents.a]\nbogus = 1", "unknown field"),
        ("[agents.A]", "a-z"),
        ("[agents.a]\nprovider = \"absent\"", "cannot be declared"),
        ("[agents.a]\ncwd = \"..\"", "leaves the project folder"),
        ("[agents.a]\nmanager = \"b\"", "not an agent"),
        (
            "[agents.a]\nmanager = \"b\"\n[agents.b]\nmanager = \"a\"",
            "cycle",
        ),
        (
            "[schedules.s]\nprompt = \"x\"\nagent = \"nobody\"",
            "not an agent",
        ),
        (
            "[schedules.s]\nprompt = \"x\"\nnew = true\nreuse = true",
            "not both",
        ),
        (
            "[schedules.s]\nprompt = \"x\"\ncron = \"nope\"",
            "schedules.s",
        ),
    ] {
        let error = format!("{:#}", check(&folder, text, None, None).err().unwrap());
        assert!(error.contains(why), "{text}: {error}");
    }
    let error = format!(
        "{:#}",
        check(&folder, "", Some("shop"), None).err().unwrap()
    );
    assert!(error.contains("Vendetta's own project"), "{error}");
}

#[test]
fn a_sandboxes_folders_are_checked_by_path_alone() {
    let clone = Path::new("/state/sandboxes/shop/shop");
    assert_eq!(
        inside_clone(clone, None, "agents.a").unwrap(),
        "/state/sandboxes/shop/shop"
    );
    assert_eq!(
        inside_clone(clone, Some("./api/src"), "agents.a").unwrap(),
        "/state/sandboxes/shop/shop/api/src"
    );
    for bad in ["..", "api/../../x", "/etc"] {
        assert!(inside_clone(clone, Some(bad), "agents.a").is_err(), "{bad}");
    }
    let folder = "/state/sandboxes/shop/shop";
    inside_by_path(folder, folder).unwrap();
    inside_by_path(folder, "/state/sandboxes/shop/shop/api").unwrap();
    assert!(inside_by_path(folder, "/state/sandboxes/shop/shop/../x").is_err());
    assert!(inside_by_path(folder, "/state/sandboxes/shop/shopping").is_err());
}

#[test]
fn a_sandbox_projects_agents_run_in_its_sandbox() {
    assert_eq!(in_sandbox(None, "shop"), ("shop".into(), None));
    assert_eq!(in_sandbox(Some("shop"), "shop"), ("shop".into(), None));
    let (project, note) = in_sandbox(Some("Shop Company"), "shop");
    assert_eq!(project, "shop");
    assert!(note.unwrap().contains("\"Shop Company\" is ignored"));
}

#[test]
fn each_item_has_a_version_that_any_change_to_it_changes() {
    let text =
        "project = \"x\"\n[agents.a]\nbrief = \"one\"\n[agents.b]\n[schedules.s]\nprompt = \"p\"\n";
    let before = versions_in(text);
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        ["agent:a", "agent:b", "schedule:s"]
    );
    let after = versions_in(
        &text
            .replace("one", "two")
            .replace("project = \"x\"", "project = \"y\""),
    );
    assert_ne!(
        before["agent:a"], after["agent:a"],
        "a changed brief is a new version"
    );
    assert_eq!(before["agent:b"], after["agent:b"]);
    assert_eq!(before["schedule:s"], after["schedule:s"]);
    assert!(versions_in("not toml [").is_empty());
}

#[test]
fn idle_stop_is_off_unless_the_agent_or_the_files_defaults_turn_it_on() {
    vendetta_layers_testing::serve();
    let (_temp, folder) = folder();
    let stops = |text: &str| -> Vec<(String, Option<u64>)> {
        check(&folder, text, None, None)
            .unwrap()
            .agents
            .into_iter()
            .map(|agent| (agent.id, agent.idle_stop))
            .collect()
    };
    let six = Some(6 * 60 * 60);
    assert_eq!(
        stops(
            "[agents.a]\n[agents.b]\nidle_stop = true\n[agents.c]\nidle_timeout = \"2h\"\n[agents.d]\nidle_timeout = \"30s\"\n"
        ),
        [
            ("a".into(), None),
            ("b".into(), six),
            ("c".into(), Some(7200)),
            ("d".into(), Some(30)),
        ]
    );
    assert_eq!(
        stops(
            "[defaults]\nidle_stop = true\n[agents.a]\n[agents.b]\nidle_stop = false\n[agents.c]\nidle_timeout = \"1d12h\"\n"
        ),
        [
            ("a".into(), six),
            ("b".into(), None),
            ("c".into(), Some(36 * 60 * 60)),
        ]
    );
    assert_eq!(
        stops("[defaults]\nidle_timeout = \"90m\"\n[agents.a]\n[agents.b]\nidle_stop = true\n"),
        [("a".into(), Some(5400)), ("b".into(), Some(5400))]
    );
    for bad in [
        "[agents.a]\nidle_stop = false\nidle_timeout = \"1h\"\n",
        "[defaults]\nidle_stop = false\nidle_timeout = \"1h\"\n",
        "[agents.a]\nidle_timeout = \"soon\"\n",
        "[agents.a]\nidle_timeout = \"0s\"\n",
        "[defaults]\nmodel = \"opus\"\n",
    ] {
        assert!(check(&folder, bad, None, None).is_err(), "{bad}");
    }
}

#[test]
fn stores_are_private_and_trust_names_the_project_of_every_checkout() {
    let (temp, folder) = folder();
    let dir = temp.path().join("state");
    let git = |args: &[&str]| {
        let output = vendetta_instance::command("git")
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ])
            .args(args)
            .current_dir(&folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&["worktree", "add", "-q", "-b", "side", "../side"]);
    let name = folder.to_str().unwrap().to_owned();
    let side = folder.parent().unwrap().join("side");
    assert_eq!(
        root_of(&side.join(".")).unwrap(),
        folder,
        "a worktree's root is its repository's"
    );
    assert!(
        root_of(temp.path()).is_none(),
        "a folder in no repository has no project file"
    );
    update_in(&dir, TRUST, TRUST_LOCK, |trust: &mut Trust| {
        trust.projects.insert(
            project_key(&name).unwrap(),
            Trusted {
                trusted_ms: 1,
                approved: items_in("[agents.a]\n[schedules.s]\nprompt = \"x\"\n"),
                versions: Default::default(),
            },
        );
        Ok(())
    })
    .unwrap();
    let trust: Trust = load(&dir, TRUST).unwrap();
    assert!(trust.trusts(&name));
    assert!(
        trust.trusts(side.to_str().unwrap()),
        "every checkout of the project"
    );
    assert!(trust.approves(&name, "agent", "a") && trust.approves(&name, "schedule", "s"));
    assert!(!trust.approves(&name, "agent", "s"), "kinds stay apart");
    assert!(items_in("not toml [").is_empty());
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(dir.join(TRUST)).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
}

#[test]
fn adopting_leaves_whose_file_a_folder_means_to_the_worker_unless_named() {
    use serde_json::json;
    let sent = std::cell::RefCell::new(Vec::new());
    let ask = |method: &str, params: serde_json::Value| {
        if method == "project_files" {
            return Ok(json!({"files": [
                {"folder": "/p/shop", "worker": "arch", "hash": "of-arch"},
                {"folder": "/p/shop", "worker": "lab", "hash": "of-lab"},
            ]}));
        }
        sent.borrow_mut().push(params.clone());
        match params["folder"] == "/p/shop" {
            true => Ok(json!({"adopted": true})),
            false => anyhow::bail!("worker_unreachable: lab did not answer"),
        }
    };
    cli::adopt(&ask, "/p/shop", None, "lead", "k-1").unwrap();
    cli::adopt(&ask, "/p/shop", Some("lab"), "lead", "k-1").unwrap();
    assert_eq!(
        sent.take(),
        [
            json!({"folder": "/p/shop", "id": "lead", "agent": "k-1", "hash": "of-arch"}),
            json!({"folder": "/p/shop", "at": "lab", "id": "lead", "agent": "k-1",
                "hash": "of-lab"}),
        ]
    );
    // One no worker lists says why the asked worker could not tell.
    let unlisted = cli::adopt(&ask, "/p/blog", None, "lead", "k-1").unwrap_err();
    assert_eq!(
        format!("{unlisted:#}"),
        "Vendetta has found no vendetta.toml in /p/blog: worker_unreachable: lab did not answer"
    );
    let elsewhere = cli::adopt(&ask, "/p/blog", Some("lab"), "lead", "k-1").unwrap_err();
    assert!(
        format!("{elsewhere:#}")
            .starts_with("Vendetta has found no vendetta.toml in /p/blog on lab")
    );
}

#[test]
fn project_file_headless_parses_and_refuses_invalid_combinations() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();

    // [agents.ID] headless = false parses for any resumable provider.
    let parsed = check(
        &root,
        "[agents.worker]\nprovider = \"fixture\"\nheadless = false\n",
        None,
        Some("shop"),
    )
    .unwrap();
    assert_eq!(parsed.agents[0].headless, Some(false));

    // [team] belongs to workflows, not vendetta.toml.
    assert!(check(&root, "[team]\nheadless = true\n", None, Some("shop")).is_err());

    // A non-headless harness refuses headless = true on an agent and on a schedule.
    let err = check(
        &root,
        "[agents.worker]\nprovider = \"fixture\"\nheadless = true\n",
        None,
        Some("shop"),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("agents.worker.headless"), "{err}");

    let err = check(
        &root,
        "[schedules.daily]\ncron = \"0 9 * * *\"\nprovider = \"fixture\"\nheadless = true\nprompt = \"hi\"\n",
        None,
        Some("shop"),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("schedules.daily.headless"), "{err}");

    // A schedule targeting a declared agent refuses headless.
    let err = check(
        &root,
        "[agents.worker]\nprovider = \"fixture\"\n[schedules.daily]\ncron = \"0 9 * * *\"\nagent = \"worker\"\nheadless = false\nprompt = \"hi\"\n",
        None,
        Some("shop"),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        err.contains("leave out provider, cwd, new, reuse, and headless"),
        "{err}"
    );

    // Both vendetta.toml (subject to harness capability) and workflow declared agent checks accept a headless manager.
    let parsed = check(
        &root,
        "[agents.lead]\nprovider = \"fixture\"\nmanager = true\nheadless = false\n",
        None,
        Some("shop"),
    )
    .unwrap();
    assert!(parsed.agents[0].manager);
    assert_eq!(parsed.agents[0].headless, Some(false));
    let err = check(
        &root,
        "[agents.lead]\nprovider = \"fixture\"\nmanager = true\nheadless = true\n",
        None,
        Some("shop"),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("agents.lead.headless"), "{err}");
    assert!(!err.contains("manager"), "{err}");

    let agents: Tables = toml::from_str("[lead]\nmanager = true\nheadless = true\n").unwrap();
    check_declared(&agents, &Tables::new(), &[]).unwrap();
}
