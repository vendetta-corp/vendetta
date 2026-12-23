//! A project's `vendetta.toml` through the worker (once `tests/project_file.py`,
//! which keeps the CLI and a probe from a detached tmux window): nothing
//! runs until the owner trusts the folder, and an agent cannot trust it;
//! declared agents start with their briefs, names, and team; what a trusted
//! file adds waits for approval; a killed one is resumed in its own
//! conversation, through an invalid or missing file too; closing pauses it
//! and starting it resumes it; deleting its conversation makes its next start
//! fresh; quick exits back off and a crash loop fails it, with the owner told;
//! file schedules follow the file, refuse edits, and still pause and run now.

use super::*;
use std::collections::HashMap;

const TREE: &str = r#"
[agents.lead]
name = "Lead"
provider = "fixture"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
provider = "fixture"
manager = "lead"
brief = "HELPER BRIEF"

[agents.deep]
name = "Deep"
provider = "fixture"
manager = "helper"
brief = "DEEP BRIEF"

[schedules.ping]
agent = "lead"
prompt = "PING FROM FILE"

[schedules.later]
cron = "0 3 * * *"
provider = "fixture"
prompt = "LATER"
"#;

const HELPER: &str = r#"
[agents.helper]
name = "Helper"
provider = "fixture"
brief = "HELPER BRIEF"

[schedules.ping]
agent = "helper"
prompt = "PING FROM FILE"
"#;

pub(super) struct Shop {
    pub(super) world: World,
    pub(super) repo: PathBuf,
    pub(super) folder: String,
    pub(super) bystander: Agent,
}

impl Shop {
    /// A world whose `shop` repository holds `file`, shown under its tmux
    /// session, a bystander agent elsewhere, and the reconciler running.
    pub(super) fn new(file: &str) -> Self {
        Self::starting_within(file, "8000")
    }

    /// As [`Self::new`], a start given up on after `startup_ms`.
    pub(super) fn starting_within(file: &str, startup_ms: &str) -> Self {
        // SAFETY: set before the world starts any thread of this test process.
        unsafe {
            std::env::set_var("VENDETTA_TEST_FAST_RESTARTS", "1");
            std::env::set_var("VENDETTA_TEST_PROJECT_STARTUP_MS", startup_ms);
            std::env::set_var("VENDETTA_TEST_PROJECT_READ_MS", "200");
            std::env::set_var("VENDETTA_TEST_AGENT_SCAN_MS", "200");
        }
        let world = World::with_tmux();
        let home = world.dir.path().join("fixture-home");
        std::fs::create_dir_all(home.join("sessions/fixture")).unwrap();
        // Its agents outlast any one test.
        std::fs::write(world.dir.path().join("lifetime"), "300").unwrap();
        // SAFETY: as above; the world has started no thread yet.
        unsafe { std::env::set_var("FIXTURE_AGENT_DIR", &home) };
        world.configure("[master.start]\n[harnesses]\ndefault = \"fixture\"\n");
        let repo = world.repo("shop");
        commit(&repo, "vendetta.toml", file);
        let folder = repo.to_str().unwrap().to_owned();
        world
            .tmux_command(&[
                "new-session",
                "-d",
                "-s",
                "shop",
                "-c",
                &folder,
                "sleep 600",
            ])
            .unwrap();
        let other = world.dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        let bystander = world.start("other", "by", &other, "bystander");
        world.reconcile();
        Self {
            world,
            repo,
            folder,
            bystander,
        }
    }

    pub(super) fn files(&self) -> HashMap<String, Value> {
        self.world.call("project_files", json!({})).unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| (file["folder"].as_str().unwrap().to_owned(), file.clone()))
            .collect()
    }

    pub(super) fn ours(&self) -> Value {
        self.files().remove(&self.folder).unwrap_or(Value::Null)
    }

    /// Each id's row, a managed one over an old superseded one.
    pub(super) fn states(&self) -> HashMap<String, Value> {
        let mut states: HashMap<String, Value> = HashMap::new();
        for agent in self.ours()["agents"].as_array().into_iter().flatten() {
            let id = agent["id"].as_str().unwrap().to_owned();
            if agent["state"] != "superseded" || !states.contains_key(&id) {
                states.insert(id, agent.clone());
            }
        }
        states
    }

    pub(super) fn state(&self, id: &str) -> String {
        self.states()
            .get(id)
            .and_then(|agent| agent["state"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    pub(super) fn agents(&self) -> Vec<Value> {
        self.world.call("list_agents", json!({})).unwrap()["agents"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The live agent declared as `id`, once it reports.
    pub(super) fn declared(&self, id: &str) -> Option<Value> {
        self.agents()
            .into_iter()
            .find(|agent| agent["declared"]["id"] == id && agent["session_id"] != "")
    }

    pub(super) fn wait_declared(&self, id: &str, what: &str, other_than: Option<u64>) -> Value {
        let mut found = None;
        wait(what, || {
            found = self
                .declared(id)
                .filter(|agent| Some(agent["pid"].as_u64().unwrap()) != other_than);
            found.is_some()
        });
        found.unwrap()
    }

    /// Every fixture start but the bystander's: its pid and arguments.
    pub(super) fn starts(&self) -> HashMap<u32, Vec<String>> {
        std::fs::read_dir(self.world.dir.path())
            .unwrap()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_owned();
                let pid: u32 = name.strip_prefix("args-")?.parse().ok()?;
                let args = std::fs::read_to_string(entry.path()).ok()?;
                Some((pid, args.lines().map(str::to_owned).collect()))
            })
            .filter(|(pid, _)| *pid != self.bystander.pid)
            .collect()
    }

    /// What the agent of process `pid` was typed.
    pub(super) fn typed(&self, pid: &Value) -> String {
        std::fs::read_to_string(
            self.world
                .dir
                .path()
                .join(format!("input-{}.log", pid.as_u64().unwrap())),
        )
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<String>(line).ok())
        .collect::<Vec<_>>()
        .join("\n")
    }

    pub(super) fn file_schedules(&self) -> HashMap<String, Value> {
        self.world.call("list_schedules", json!({})).unwrap()["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|record| record["schedule"]["source"].is_object())
            .map(|record| {
                let id = record["schedule"]["source"]["id"].as_str().unwrap();
                (id.to_owned(), record.clone())
            })
            .collect()
    }

    pub(super) fn write(&self, text: &str) {
        commit(&self.repo, "vendetta.toml", text);
    }

    pub(super) fn text(&self) -> String {
        std::fs::read_to_string(self.repo.join("vendetta.toml")).unwrap()
    }

    /// Returns once the reconciler has read the file in two more passes, so
    /// whatever a pass would have started or synced, it has. With `backoff`,
    /// both begin that long after now: past the restart pacing.
    pub(super) fn passes(&self, backoff: Option<std::time::Duration>) {
        if let Some(backoff) = backoff {
            // sleep-ok: past the restart pacing, so a restart a pass makes is not held back.
            std::thread::sleep(backoff);
        }
        use sha2::Digest;
        let read = |text: &str| {
            let hash = format!("{:x}", sha2::Sha256::digest(text.as_bytes()));
            move |shop: &Self| shop.ours()["hash"] == hash.as_str()
        };
        let text = self.text();
        let later = format!("{text}\n# a later pass\n");
        self.write(&later);
        let again = read(&later);
        wait("the reconciler reads the file again", || again(self));
        self.write(&text);
        let back = read(&text);
        wait("the reconciler reads the file back", || back(self));
    }

    pub(super) fn trust(&self) {
        let hash = self.ours()["hash"].clone();
        self.world
            .call(
                "trust_project",
                json!({"folder": self.folder, "trusted": true, "hash": hash}),
            )
            .unwrap();
    }

    pub(super) fn approve(&self, kind: &str, id: &str) -> anyhow::Result<Value> {
        self.world.call(
            "approve_project_item",
            json!({"folder": self.folder, "kind": kind, "id": id, "hash": self.ours()["hash"]}),
        )
    }

    /// The bystander calls `method` with the listing id of conversation `key`.
    pub(super) fn as_bystander(
        &self,
        method: &str,
        mut arguments: Value,
        key: &str,
    ) -> anyhow::Result<Value> {
        let (listing, entries) = if method == "resume_agent" {
            ("list_history", "entries")
        } else {
            ("list_agents", "agents")
        };
        let listed = self
            .world
            .call_as(&self.bystander, listing, json!({}))
            .unwrap();
        let id = listed[entries]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["conversation_key"] == key)
            .map(|entry| entry["id"].clone())
            .unwrap();
        arguments["id"] = id;
        self.world.call_as(&self.bystander, method, arguments)
    }

    /// A shop whose one declared agent, `helper`, the owner trusted, running.
    pub(super) fn helper() -> (Self, Value) {
        Self::helper_within("8000")
    }

    pub(super) fn helper_within(startup_ms: &str) -> (Self, Value) {
        let shop = Self::starting_within(HELPER, startup_ms);
        wait("the project file", || shop.ours()["state"] == "untrusted");
        shop.trust();
        let helper = shop.wait_declared("helper", "the helper starts", None);
        wait("the helper's brief", || {
            shop.typed(&helper["pid"]).contains("HELPER BRIEF")
        });
        wait("the helper runs", || shop.state("helper") == "running");
        (shop, helper)
    }
}

fn error(result: anyhow::Result<Value>) -> String {
    format!("{:#}", result.expect_err("refused"))
}

/// Longer than the reconciler's restart pacing (`FAST_RESTARTS`' second,
/// scaled by the world's time scale) several times over.
pub(super) const PACING: std::time::Duration = std::time::Duration::from_millis(300);

pub(super) fn kill(agent: &Value) {
    let pid = agent["pid"].as_u64().unwrap() as i32;
    // SAFETY: the pid is a fixture agent this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

#[test]
fn an_untrusted_file_runs_nothing_and_only_the_owner_trusts_it() {
    let shop = Shop::new(TREE);
    let studio = shop.world.repo("studio");
    commit(
        &studio,
        "vendetta.toml",
        "[schedules.weekly]\ncron = \"0 9 * * 1\"\nprompt = \"Go\"\n",
    );
    let studio = studio.to_str().unwrap().to_owned();
    shop.world
        .tmux_command(&[
            "new-session",
            "-d",
            "-s",
            "Studio Company",
            "-c",
            &studio,
            "sleep 600",
        ])
        .unwrap();
    wait("the project file", || {
        shop.ours()["agents"]
            .as_array()
            .is_some_and(|agents| !agents.is_empty())
    });
    let found = shop.ours();
    assert_eq!(found["state"], "untrusted", "{found}");
    assert_eq!(found["project"], "shop", "{found}");
    let states: HashMap<String, Value> = shop
        .states()
        .into_iter()
        .map(|(id, agent)| (id, agent["state"].clone()))
        .collect();
    assert_eq!(
        states,
        HashMap::from([
            ("lead".into(), json!("untrusted")),
            ("helper".into(), json!("untrusted")),
            ("deep".into(), json!("untrusted")),
        ])
    );
    shop.passes(None);
    assert!(shop.starts().is_empty(), "an untrusted file started agents");
    assert!(
        shop.file_schedules().is_empty(),
        "an untrusted file synced schedules"
    );

    // A file naming no project takes the one its folder shows under.
    wait("the studio file", || shop.files().contains_key(&studio));
    let shown = &shop.files()[&studio];
    assert_eq!(shown["project"], "Studio Company", "{shown}");
    assert_eq!(shown["state"], "untrusted", "{shown}");

    // What trusting starts, with no prompt or brief.
    for (id, manager, manages) in [
        ("lead", Value::Null, true),
        ("helper", json!("lead"), true),
        ("deep", json!("helper"), false),
    ] {
        let agent = &shop.states()[id];
        assert_eq!(
            agent.get("manager").cloned().unwrap_or(Value::Null),
            manager,
            "{agent}"
        );
        assert_eq!(agent["provider"], "fixture", "{agent}");
        assert_eq!(agent["manages"], manages, "{agent}");
    }
    let ours = shop.ours();
    let schedules: HashMap<String, Value> = ours["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|schedule| {
            (
                schedule["id"].as_str().unwrap().to_owned(),
                schedule.clone(),
            )
        })
        .collect();
    assert_eq!(
        schedules["ping"],
        json!({"id": "ping", "agent": "lead", "provider": "fixture", "reuse": false})
    );
    assert_eq!(schedules["later"]["cron"], "0 3 * * *");
    assert!(schedules["later"].get("agent").is_none());
    assert_eq!(schedules["later"]["cwd"], ours["folder"]);
    assert_eq!(schedules["later"]["reuse"], false);
    let text = ours.to_string();
    assert!(
        !text.contains("PING FROM FILE") && !text.contains("LEAD BRIEF"),
        "{text}"
    );

    // An agent may not trust it; the owner's trust takes the file as shown.
    let refused = shop.world.call_as(
        &shop.bystander,
        "trust_project",
        json!({"folder": shop.folder, "trusted": true}),
    );
    assert!(error(refused).contains("owner_only"));
    shop.passes(None);
    assert_eq!(shop.ours()["state"], "untrusted");
    let shown = shop.ours()["hash"].clone();
    shop.write(&format!("{TREE}\n# edited after it was shown\n"));
    wait("the edit is read", || shop.ours()["hash"] != shown);
    let changed = shop.world.call(
        "trust_project",
        json!({"folder": shop.folder, "trusted": true, "hash": shown}),
    );
    assert!(error(changed).contains("changed"));
    assert!(shop.starts().is_empty());

    // A folder in no repository cannot be trusted; a project with no
    // checkout left is untrusted by its id.
    let plain = shop.world.dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let refused = shop.world.call(
        "trust_project",
        json!({"folder": plain, "trusted": true, "hash": ""}),
    );
    assert!(error(refused).contains("in no git repository"));
    let gone = shop.world.repo("gone");
    let trusted = shop
        .world
        .call(
            "trust_project",
            json!({"folder": gone, "trusted": true, "hash": ""}),
        )
        .unwrap();
    assert_eq!(trusted["trusted"], true, "{trusted}");
    assert!(
        trusted["id"].as_str().unwrap().starts_with("local:host:"),
        "{trusted}"
    );
    std::fs::remove_dir_all(&gone).unwrap();
    assert_eq!(
        shop.world
            .call(
                "trust_project",
                json!({"project_id": trusted["id"], "trusted": false}),
            )
            .unwrap(),
        json!({"id": trusted["id"], "trusted": false})
    );
}

#[test]
fn trusting_starts_the_declared_team_whose_schedules_follow_the_file() {
    let shop = Shop::new(TREE);
    wait("the project file", || shop.ours()["state"] == "untrusted");
    shop.trust();
    wait("the declared agents run", || {
        let states = shop.states();
        states.len() == 3 && states.values().all(|agent| agent["state"] == "running")
    });
    let lead = shop.wait_declared("lead", "the lead is listed", None);
    let helper = shop.wait_declared("helper", "the helper is listed", None);
    assert_eq!(lead["title"], "Lead");
    assert_eq!(helper["title"], "Helper");
    wait("the manager's brief", || {
        shop.typed(&lead["pid"]).contains("LEAD BRIEF")
    });
    wait("the member's brief", || {
        shop.typed(&helper["pid"]).contains("HELPER BRIEF")
    });
    let lead_key = lead["conversation_key"].clone();
    wait("the member is in its manager's team", || {
        shop.declared("helper")
            .is_some_and(|helper| helper["managers"] == json!([lead_key]))
    });
    let helper = shop.declared("helper").unwrap();
    assert_eq!(helper["muted"], true, "{helper}");
    assert_eq!(shop.declared("lead").unwrap()["manager"], true);
    let helper_key = helper["conversation_key"].clone();
    wait("the third level is in the sub-manager's team", || {
        shop.declared("deep")
            .is_some_and(|deep| deep["managers"] == json!([helper_key]))
    });
    let deep = shop.declared("deep").unwrap();
    assert_eq!(shop.declared("helper").unwrap()["manager"], true);
    assert_eq!(deep["muted"], true);
    assert_eq!(deep["title"], "Deep");
    wait("the third level's brief", || {
        shop.typed(&deep["pid"]).contains("DEEP BRIEF")
    });
    let brief = shop.typed(&helper["pid"]);
    assert!(
        brief.contains("Your manager's request") && brief.contains("HELPER BRIEF"),
        "{brief}"
    );
    let teams: HashMap<String, Value> = shop.world.call("teams", json!({})).unwrap()["teams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|team| {
            (
                team["manager"].as_str().unwrap().to_owned(),
                team["members"].clone(),
            )
        })
        .collect();
    assert_eq!(teams[lead_key.as_str().unwrap()], json!([helper_key]));
    assert_eq!(
        teams[helper_key.as_str().unwrap()],
        json!([deep["conversation_key"]])
    );

    // Neither an agent nor a schedule quits a declared agent.
    let quit = shop
        .as_bystander(
            "send_message",
            json!({"text": "/exit"}),
            lead_key.as_str().unwrap(),
        )
        .unwrap();
    assert_eq!(quit["rejected"], true, "{quit}");
    assert!(
        quit["reason"].as_str().unwrap().contains("declared"),
        "{quit}"
    );
    shop.world
        .call(
            "create_schedule",
            json!({"id": "quitter", "on_demand": true, "provider": "fixture",
                   "session_id": lead["session_id"], "cwd": shop.folder, "tmux_session": "shop",
                   "prompt": "/exit"}),
        )
        .unwrap();
    shop.world
        .call("run_schedule", json!({"id": "quitter"}))
        .unwrap();
    assert_eq!(shop.declared("lead").unwrap()["pid"], lead["pid"]);
    assert!(
        !shop.typed(&lead["pid"]).contains("/exit"),
        "a schedule quit it"
    );
    shop.world
        .call("delete_schedule", json!({"id": "quitter"}))
        .unwrap();

    // File schedules are read-only, but pause and run now.
    wait("file schedules sync", || shop.file_schedules().len() == 2);
    let ping = shop.file_schedules()["ping"]["schedule"].clone();
    let id = ping["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("file-"), "{ping}");
    assert_eq!(ping["source"]["agent"], "lead", "{ping}");
    for (method, arguments) in [
        ("delete_schedule", json!({"id": id})),
        (
            "update_schedule",
            json!({"id": id, "cron": "* * * * *", "new": true, "cwd": shop.folder,
                   "tmux_session": "shop", "prompt": "x"}),
        ),
    ] {
        assert!(
            error(shop.world.call(method, arguments)).contains("read_only"),
            "{method}"
        );
    }
    shop.world
        .call("disable_schedule", json!({"id": id}))
        .unwrap();
    assert_eq!(shop.file_schedules()["ping"]["schedule"]["enabled"], false);
    shop.world.call("run_schedule", json!({"id": id})).unwrap();
    wait("run now prompts the declared agent", || {
        shop.typed(&lead["pid"]).contains("PING FROM FILE")
    });

    // The file changes them; the owner's pause stays.
    let changed = TREE.replace("PING FROM FILE", "PING CHANGED");
    shop.write(changed.split("[schedules.later]").next().unwrap());
    wait("file schedules follow the file", || {
        let schedules = shop.file_schedules();
        schedules.len() == 1
            && schedules
                .get("ping")
                .is_some_and(|ping| ping["schedule"]["prompt"] == "PING CHANGED")
    });
    assert_eq!(
        shop.file_schedules()["ping"]["schedule"]["enabled"],
        false,
        "the pause was lost"
    );

    // Untrusting leaves the agents running, unmanaged, and removes the schedules.
    shop.world
        .call(
            "trust_project",
            json!({"folder": shop.folder, "trusted": false}),
        )
        .unwrap();
    wait("untrusting removes the file schedules", || {
        shop.file_schedules().is_empty()
    });
    wait("untrusting stops managing the agents", || {
        shop.declared("helper").is_none()
    });
    assert!(
        shop.agents()
            .iter()
            .any(|agent| agent["pid"] == helper["pid"])
    );
}

#[test]
fn what_a_trusted_file_adds_waits_for_the_owner_and_main_alone_is_read() {
    let (shop, _) = Shop::helper();
    let approved = shop.text();
    let before = shop.starts().len();
    shop.write(&format!(
        "{approved}\n[agents.newbie]\nname = \"Newbie\"\nprovider = \"fixture\"\nbrief = \"NEWBIE BRIEF\"\n\n\
         [schedules.extra]\ncron = \"0 4 * * *\"\nagent = \"newbie\"\nprompt = \"EXTRA\"\n"
    ));
    wait("an added agent waits for approval", || {
        shop.state("newbie") == "awaiting_approval"
    });
    let pending: HashMap<(String, String), Value> = shop.ours()["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let kind = item["kind"].as_str().unwrap().to_owned();
            (
                (kind, item["id"].as_str().unwrap().to_owned()),
                item.clone(),
            )
        })
        .collect();
    assert_eq!(pending.len(), 2, "{pending:?}");
    assert_eq!(
        pending[&("agent".into(), "newbie".into())]["agent"]["provider"],
        "fixture"
    );
    assert_eq!(
        pending[&("schedule".into(), "extra".into())]["schedule"],
        json!({"id": "extra", "cron": "0 4 * * *", "agent": "newbie", "provider": "fixture",
               "reuse": false})
    );
    let overview = shop.world.call("overview", json!({})).unwrap();
    assert!(
        overview["project_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| {
                file["folder"] == shop.folder.as_str()
                    && file["pending"]
                        .as_array()
                        .is_some_and(|pending| !pending.is_empty())
            }),
        "{}",
        overview["project_files"]
    );
    shop.passes(None);
    assert_eq!(shop.starts().len(), before, "an unapproved agent ran");
    assert!(!shop.file_schedules().contains_key("extra"));
    let refused = shop.world.call_as(
        &shop.bystander,
        "approve_project_item",
        json!({"folder": shop.folder, "kind": "agent", "id": "newbie"}),
    );
    assert!(error(refused).contains("owner_only"));
    shop.approve("agent", "newbie").unwrap();
    shop.approve("schedule", "extra").unwrap();
    let newbie = shop.wait_declared("newbie", "the approved agent starts", None);
    wait("the approved agent's brief", || {
        shop.typed(&newbie["pid"]).contains("NEWBIE BRIEF")
    });
    wait("the approved schedule syncs", || {
        shop.file_schedules().contains_key("extra")
    });
    wait("nothing is pending", || {
        shop.ours()["pending"].as_array().is_some_and(Vec::is_empty)
    });

    // Removed and added back, it needs approval again, then takes back its conversation.
    shop.write(&approved);
    wait("the removed agent is superseded", || {
        let state = shop.state("newbie");
        state.is_empty() || state == "superseded"
    });
    wait("the removed schedule goes", || {
        !shop.file_schedules().contains_key("extra")
    });
    shop.write(&format!(
        "{approved}\n[agents.newbie]\nname = \"Newbie\"\nprovider = \"fixture\"\nbrief = \"NEWBIE BRIEF\"\n"
    ));
    wait("the re-added agent waits for approval", || {
        shop.state("newbie") == "awaiting_approval"
    });
    assert!(shop.declared("newbie").is_none());
    shop.approve("agent", "newbie").unwrap();
    let again = shop.wait_declared("newbie", "the re-approved agent is bound", None);
    assert_eq!(again["conversation_key"], newbie["conversation_key"]);
    shop.write(&approved);
    wait("removing it again supersedes it", || {
        shop.declared("newbie").is_none()
    });

    // Read from main only: an uncommitted edit and another branch change nothing.
    shop.passes(None);
    let shown = shop.ours();
    assert_eq!(shown["branch"], "main", "{shown}");
    assert!(
        shown["id"].as_str().unwrap().starts_with("local:host:"),
        "{shown}"
    );
    let hash = shown["hash"].clone();
    std::fs::write(
        shop.repo.join("vendetta.toml"),
        format!("{approved}\n[agents.uncommitted]\nprovider = \"fixture\"\n"),
    )
    .unwrap();
    git(&shop.repo, &["switch", "-q", "-c", "feature"]);
    git(&shop.repo, &["commit", "-q", "-am", "on a branch"]);
    // Two reads of another file: the reconciler read this one meanwhile.
    let aside = shop.world.repo("aside");
    commit(&aside, "vendetta.toml", "project = \"aside\"\n");
    let aside_folder = aside.to_str().unwrap().to_owned();
    shop.world
        .tmux_command(&[
            "new-session",
            "-d",
            "-s",
            "aside",
            "-c",
            &aside_folder,
            "sleep 600",
        ])
        .unwrap();
    for round in 0..2 {
        let before = shop
            .files()
            .get(&aside_folder)
            .map(|file| file["hash"].clone());
        commit(
            &aside,
            "vendetta.toml",
            &format!("project = \"aside\"\n# {round}\n"),
        );
        wait("another file is read", || {
            shop.files()
                .get(&aside_folder)
                .map(|file| file["hash"].clone())
                != before
        });
    }
    let now = shop.ours();
    assert_eq!(now["hash"], hash, "{now}");
    assert!(!shop.states().contains_key("uncommitted"), "{now}");
    git(&shop.repo, &["switch", "-q", "main"]);
}

#[test]
fn a_declared_agent_is_resumed_in_its_conversation_whatever_the_file() {
    let (shop, helper) = Shop::helper();
    let key = helper["conversation_key"].clone();
    let resumed = |before: &Value, what: &str| -> Value {
        kill(before);
        let after = shop.wait_declared("helper", what, before["pid"].as_u64());
        assert_eq!(after["conversation_key"], key, "{what}");
        let args = &shop.starts()[&(after["pid"].as_u64().unwrap() as u32)];
        assert!(args.contains(&"--resume".to_owned()), "{what}: {args:?}");
        after
    };
    let after = resumed(&helper, "the killed agent is resumed");
    wait("the resumed agent runs", || {
        shop.state("helper") == "running"
    });
    assert!(
        !shop.typed(&after["pid"]).contains("HELPER BRIEF"),
        "a resume sent the brief again"
    );

    // An invalid file changes nothing.
    let valid = shop.text();
    shop.write(&format!("{valid}\n[agents.broken]\nbogus = 1\n"));
    wait("the invalid file is shown", || {
        let ours = shop.ours();
        ours["state"] == "invalid" && ours["error"].as_str().unwrap_or_default().contains("bogus")
    });
    assert_eq!(shop.file_schedules().len(), 1);
    let after = resumed(&after, "an invalid file still resumes");
    let invalid = shop.ours();
    assert!(
        invalid["pending"].as_array().is_none_or(Vec::is_empty),
        "{invalid}"
    );
    assert!(!shop.states().contains_key("broken"), "{invalid}");
    assert!(error(shop.approve("agent", "broken")).contains("does not check"));
    shop.write(&valid);
    wait("the fixed file is taken", || {
        shop.ours()["state"] == "trusted"
    });

    // A missing or empty file, as a branch switch leaves it, changes nothing.
    let mut after = after;
    for gone in ["delete", "empty"] {
        let before: std::collections::HashSet<u32> = shop.starts().into_keys().collect();
        if gone == "delete" {
            git(&shop.repo, &["rm", "-q", "vendetta.toml"]);
            git(&shop.repo, &["commit", "-q", "-m", "gone"]);
        } else {
            shop.write("");
        }
        wait("the file shows missing", || {
            shop.ours()["state"] == "missing"
        });
        assert!(shop.states().contains_key("helper"), "{gone}");
        assert_eq!(shop.file_schedules().len(), 1, "{gone}");
        after = resumed(&after, "a missing file still resumes");
        shop.write(&valid);
        wait("the file coming back is taken", || {
            shop.ours()["state"] == "trusted"
        });
        shop.passes(None);
        let new: Vec<Vec<String>> = shop
            .starts()
            .into_iter()
            .filter(|(pid, _)| !before.contains(pid))
            .map(|(_, args)| args)
            .collect();
        assert_eq!(new.len(), 1, "{gone}: {new:?}");
        assert!(new[0].contains(&"--resume".to_owned()), "{gone}: {new:?}");
        assert_eq!(
            shop.declared("helper").unwrap()["conversation_key"],
            key,
            "{gone}"
        );
    }

    // An id leaving the file is superseded; back, it takes its conversation again.
    let before = shop.starts().len();
    shop.write("[agents.other]\nprovider = \"fixture\"\n");
    wait("removing an id supersedes it", || {
        shop.state("helper") == "superseded"
    });
    assert!(shop.declared("helper").is_none());
    assert!(
        shop.agents()
            .iter()
            .any(|agent| agent["conversation_key"] == key)
    );
    shop.write(&valid);
    wait("the id back waits for approval", || {
        shop.state("helper") == "awaiting_approval"
    });
    shop.approve("agent", "helper").unwrap();
    let back = shop.wait_declared("helper", "the id back is bound", None);
    assert_eq!(back["conversation_key"], key);
    shop.passes(None);
    assert_eq!(shop.starts().len(), before, "taking it back started one");
}

/// The same over the coordinator's link: `fleet_tests::group_members`.
#[test]
fn a_groups_ask_starts_a_paused_agent_by_the_owners_word_alone() {
    use super::group_members::{prompt, turn};
    let (shop, helper) = Shop::helper();
    shop.world.history();
    let key = helper["conversation_key"].as_str().unwrap();
    let member = json!({"group": "g1", "no": 1, "place": {"kind": "own"}});
    let joined = shop
        .world
        .call("group_member", json!({"agent": key, "join": member}))
        .unwrap();
    assert_eq!(joined["ok"], true, "{joined}");
    shop.world
        .call("close_agent", json!({"id": helper["id"]}))
        .unwrap();
    wait("closing pauses it", || {
        shop.state("helper") == "paused" && shop.declared("helper").is_none()
    });
    let ask = |n: u64, resume: Value| {
        let asked = json!({"agent": key, "member": member, "turn": turn(n), "conversation": key,
            "text": prompt(n, "How far?"), "resume": resume});
        shop.world.call("group_turn_start", asked).unwrap()
    };
    for (n, resume) in [(1, Value::Null), (2, json!("person"))] {
        let answer = ask(n, resume);
        assert_eq!(answer["reason"], "paused", "{answer}");
    }
    assert!(shop.declared("helper").is_none());
    assert_eq!(shop.state("helper"), "paused");
    let answer = ask(3, json!("owner"));
    assert!(answer["reason"].is_null(), "{answer}");
    let again = shop.wait_declared("helper", "the owner's ask starts it", None);
    assert_eq!(again["conversation_key"], key);
    wait("it takes the turn", || {
        shop.typed(&again["pid"]).contains(&turn(3))
    });
    wait("it is no longer paused", || {
        shop.state("helper") == "running"
    });
}

#[test]
fn closing_pauses_a_declared_agent_and_deleting_its_conversation_starts_it_fresh() {
    let (shop, helper) = Shop::helper();
    // The history records an exit it saw the agent before.
    shop.world.history();
    let closed = shop
        .world
        .call("close_agent", json!({"id": helper["id"]}))
        .unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    wait("closing pauses it", || shop.state("helper") == "paused");
    shop.passes(Some(PACING));
    assert!(
        shop.declared("helper").is_none(),
        "a paused agent was restarted"
    );
    let key = helper["conversation_key"].as_str().unwrap();
    let mut entry = Value::Null;
    wait("the paused conversation is in the history", || {
        entry = shop.world.call("list_history", json!({})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["exited"] == true && entry["conversation_key"] == key)
            .cloned()
            .unwrap_or(Value::Null);
        !entry.is_null()
    });
    let refused = shop.as_bystander("resume_agent", json!({}), key);
    assert!(error(refused).contains("declared"));
    assert!(
        shop.declared("helper").is_none(),
        "an agent resumed a paused declared agent"
    );
    shop.world
        .call("resume_agent", json!({"id": entry["id"]}))
        .unwrap();
    let again = shop.wait_declared("helper", "the owner's resume", None);
    wait("the owner's resume runs it", || {
        shop.state("helper") == "running"
    });
    assert_eq!(again["conversation_key"], key);

    // Deleting its conversation pauses it; its next start is fresh.
    shop.world.history();
    shop.world
        .call("close_agent", json!({"id": again["id"]}))
        .unwrap();
    wait("the closed conversation is recorded", || {
        entry = shop.world.call("list_history", json!({})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["exited"] == true && entry["conversation_key"] == key)
            .cloned()
            .unwrap_or(Value::Null);
        !entry.is_null()
    });
    let plan = shop
        .world
        .call("plan_history_deletion", json!({"id": entry["id"]}))
        .unwrap();
    shop.world
        .call("delete_history", json!({"plan": plan["plan"]}))
        .unwrap();
    wait("deleting pauses it", || {
        let helper = &shop.states()["helper"];
        helper["state"] == "paused" && helper.get("conversation_key").is_none_or(Value::is_null)
    });
    shop.world
        .call(
            "start_declared",
            json!({"folder": shop.folder, "id": "helper"}),
        )
        .unwrap();
    let fresh = shop.wait_declared("helper", "the deleted agent starts fresh", None);
    assert_ne!(fresh["conversation_key"], key);
    let args = &shop.starts()[&(fresh["pid"].as_u64().unwrap() as u32)];
    assert!(!args.contains(&"--resume".to_owned()), "{args:?}");
    wait("the fresh start's brief", || {
        shop.typed(&fresh["pid"]).contains("HELPER BRIEF")
    });
}

#[test]
fn crash_loops_and_uncertain_starts_fail_and_an_unmatched_place_waits() {
    // An uncertain start fails once its agent has not shown in 3 s.
    let (shop, helper) = Shop::helper_within("3000");
    let events = shop
        .world
        .events(&[vendetta_protocol::Topic::Notifications]);
    std::fs::write(shop.world.dir.path().join("crash"), "").unwrap();
    let before = shop.starts().len();
    kill(&helper);
    let slow = std::time::Instant::now();
    while shop.state("helper") != "failed" {
        assert!(
            slow.elapsed().as_secs() < 60,
            "a crash loop did not fail it: {:?}, {} starts",
            shop.states()["helper"],
            shop.starts().len() - before
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let failed = &shop.states()["helper"];
    assert!(
        failed["reason"].as_str().unwrap().starts_with("crash_loop"),
        "{failed}"
    );
    // The kill was the first quick exit; four quick resumes make five.
    assert_eq!(shop.starts().len() - before, 4);
    let alerts = events.call("alerts", json!({})).unwrap();
    assert!(alerts.to_string().contains("keeps exiting"), "{alerts}");
    let notices = events.call("notifications", json!({})).unwrap();
    assert!(notices.to_string().contains("keeps exiting"), "{notices}");
    shop.passes(Some(PACING));
    assert_eq!(
        shop.starts().len() - before,
        4,
        "a failed agent was started again"
    );
    std::fs::remove_file(shop.world.dir.path().join("crash")).unwrap();

    // A fresh start that may have launched is never repeated on its own.
    let vanished = shop.world.dir.path().join("vanished");
    std::fs::write(shop.world.dir.path().join("vanish"), "").unwrap();
    let file = shop.text();
    shop.write(&format!("{file}\n[agents.flaky]\nprovider = \"fixture\"\n"));
    wait("flaky is seen", || {
        shop.state("flaky") == "awaiting_approval"
    });
    shop.approve("agent", "flaky").unwrap();
    let mut slow = std::time::Instant::now();
    while shop.state("flaky") != "failed" {
        assert!(
            slow.elapsed().as_secs() < 30,
            "an uncertain start did not fail"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let reason = shop.states()["flaky"]["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.starts_with("start_uncertain") && reason.contains("may have started"),
        "{reason}"
    );
    shop.passes(Some(PACING));
    assert_eq!(
        std::fs::read_to_string(&vanished).unwrap(),
        "x",
        "the start was repeated"
    );
    std::fs::remove_file(shop.world.dir.path().join("vanish")).unwrap();
    shop.write(&file);

    // An `on` no place matches waits, the owner told once; one this host
    // matches runs here, and stays.
    let picky = "\n[agents.picky]\nprovider = \"fixture\"\non = { place = \"nowhere\" }\n";
    shop.write(&format!("{file}{picky}"));
    wait("picky is seen", || {
        shop.state("picky") == "awaiting_approval"
    });
    shop.approve("agent", "picky").unwrap();
    wait("an unmatched on waits for a place", || {
        shop.state("picky") == "waiting_place"
    });
    let waiting = &shop.states()["picky"];
    assert!(
        waiting["reason"]
            .as_str()
            .unwrap()
            .contains("place = \"nowhere\""),
        "{waiting}"
    );
    assert!(waiting.get("place").is_none(), "{waiting}");
    shop.passes(Some(PACING));
    let alerts = events.call("alerts", json!({})).unwrap()["alerts"].clone();
    let told: Vec<&Value> = alerts
        .as_array()
        .unwrap()
        .iter()
        .filter(|alert| {
            alert["text"]
                .as_str()
                .unwrap()
                .contains("waits for a place")
        })
        .collect();
    assert_eq!(told.len(), 1, "{alerts}");
    assert!(told[0]["text"].as_str().unwrap().contains("picky"));
    assert!(shop.declared("picky").is_none());
    let here = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    shop.write(&format!(
        "{file}{}",
        picky.replace("place = \"nowhere\"", &format!("os = \"{here}\""))
    ));
    slow = std::time::Instant::now();
    while shop.state("picky") != "running" {
        assert!(
            slow.elapsed().as_secs() < 30,
            "a matching on did not run it"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(shop.states()["picky"]["place"], "host");
    let placed = shop.wait_declared("picky", "picky is listed", None)["conversation_key"].clone();
    shop.passes(Some(PACING));
    assert_eq!(
        shop.declared("picky").unwrap()["conversation_key"],
        placed,
        "a placed agent moved"
    );
}
