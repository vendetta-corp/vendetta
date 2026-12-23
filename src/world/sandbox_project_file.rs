//! A sandbox project's `vendetta.toml`, read on the host from the main of the
//! repository its clone was made from, runs in the sandbox once trusted:
//!
//! - untrusted it runs nothing, and lists under its record's name, renamed
//!   with it; the owner adopts a running agent as its lead first;
//! - trusting starts the rest inside, the member briefed and muted in the
//!   lead's team, one naming no harness on the image's;
//! - the sandbox's own agents cannot stop or delete a declared one; one that
//!   exits inside is resumed there; the owner's stop, cut off or not, pauses
//!   it and `start_declared` starts it again;
//! - its schedules prompt the lead inside, and a reusing one the
//!   conversation its first run started;
//! - untrusted again, its agents run on as ordinary ones.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "shop";

const FILE: &str = r#"
project = "Shop Company"

[agents.lead]
name = "Lead"
provider = "fixture"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
manager = "lead"
brief = "HELPER BRIEF"

[schedules.ping]
agent = "lead"
quiet = true
prompt = "PING THE LEAD"

[schedules.daily]
provider = "fixture"
reuse = true
prompt = "REUSED RUN"
"#;

struct Shop {
    host: Host,
    /// The owner at a terminal of their own.
    owner: super::Agent,
    /// The clone's folder, the file's.
    folder: String,
}

impl Shop {
    /// The owner calls `method` on the host.
    fn owner(&self, method: &str, params: Value) -> Value {
        self.host
            .worker
            .as_agent(&self.owner, method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    fn file(&self) -> Option<Value> {
        let files = self.host.worker.call("project_files", json!({})).unwrap();
        files["files"]
            .as_array()?
            .iter()
            .find(|file| file["folder"] == self.folder.as_str())
            .cloned()
    }

    fn states(&self) -> Vec<(String, String)> {
        let mut states: Vec<(String, String)> = self
            .file()
            .and_then(|file| file["agents"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|agent| agent["state"] != "superseded")
            .map(|agent| {
                (
                    agent["id"].as_str().unwrap().to_owned(),
                    agent["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        states.sort();
        states
    }

    fn state(&self, id: &str) -> String {
        self.states()
            .into_iter()
            .find(|(agent, _)| agent == id)
            .map(|(_, state)| state)
            .unwrap_or_default()
    }

    fn agents(&self) -> Vec<Value> {
        self.host.agents(NAME)
    }

    fn declared(&self, id: &str) -> Option<Value> {
        self.agents()
            .into_iter()
            .find(|agent| agent["declared"]["id"] == id)
    }

    /// What the sandbox's agent `pid` was given.
    fn typed(&self, pid: &Value) -> String {
        let log = self
            .host
            .home(NAME)
            .join(format!(".local/state/world/input-{pid}.log"));
        std::fs::read_to_string(log).unwrap_or_default()
    }

    /// `method` called on the sandbox's worker by its agent `pid`, as its
    /// own `vendetta agent` does.
    fn as_agent(&self, pid: &Value, method: &str, params: Value) -> Result<Value, String> {
        let dir = self.host.home(NAME).join(".local/state/world");
        let answer = dir.join(format!("called-{pid}"));
        let request = dir.join(format!("call-{pid}"));
        let _ = std::fs::remove_file(&answer);
        std::fs::write(
            request.with_extension("tmp"),
            json!({"method": method, "params": params}).to_string(),
        )
        .unwrap();
        std::fs::rename(request.with_extension("tmp"), &request).unwrap();
        wait(&format!("the agent calls {method}"), || answer.exists());
        let answered: Value = serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
        match answered["error"].as_str() {
            Some(error) => Err(error.to_owned()),
            None => Ok(answered["result"].clone()),
        }
    }

    fn schedule_ids(&self) -> Vec<(String, String)> {
        let listed = self.host.worker.call("list_schedules", json!({})).unwrap();
        let mut ids: Vec<(String, String)> = listed["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| &record["schedule"])
            .filter(|schedule| schedule["source"]["folder"] == self.folder.as_str())
            .map(|schedule| {
                (
                    schedule["source"]["id"].as_str().unwrap().to_owned(),
                    schedule["id"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        ids.sort();
        ids
    }
}

/// `key`, a host's wrapped one, as the sandbox's own worker names it.
fn inner_key(key: &Value) -> String {
    let key = key.as_str().unwrap();
    let rest = key.split_once(&format!(":{NAME}/")).unwrap().1;
    rest.split_once(':').unwrap().1.to_owned()
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn a_sandbox_projects_trusted_file_runs_its_team_and_schedules_inside() {
    let host = Host::start_with(
        "host",
        &[NAME],
        // A harness the sandbox lacks: an agent naming none takes the sandbox's.
        "[harnesses]\ndefault = \"opencode\"\n",
        &[
            ("VENDETTA_TEST_PROJECT_READ_MS", "100"),
            ("VENDETTA_TEST_FAST_RESTARTS", "1"),
            ("VENDETTA_TEST_AGENT_SCAN_MS", "100"),
            ("VENDETTA_TEST_LINK_REFRESH_MS", "100"),
            ("VENDETTA_TEST_SANDBOX_GONE_MS", "300"),
        ],
    );
    host.create(NAME);
    super::commit(&host.repos[NAME], "vendetta.toml", FILE);
    let folder = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let owner = host.worker.owner();
    let shop = Shop {
        host,
        owner,
        folder,
    };

    let mut found = Value::Null;
    wait("the sandbox's project file", || {
        found = shop.file().unwrap_or(Value::Null);
        found["agents"]
            .as_array()
            .is_some_and(|agents| !agents.is_empty())
    });
    assert_eq!(found["state"], "untrusted", "{found}");
    assert_eq!(found["project"], NAME, "{found}");
    assert!(
        found["note"]
            .as_str()
            .unwrap_or_default()
            .contains("\"Shop Company\" is ignored"),
        "{found}"
    );
    assert_eq!(
        shop.states(),
        pairs(&[("helper", "untrusted"), ("lead", "untrusted")])
    );
    assert!(!found.to_string().contains("LEAD BRIEF"), "{found}");

    // An agent already doing the lead's work, adopted before trusting.
    shop.host
        .worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": shop.host.repos[NAME]}),
        )
        .unwrap();
    let mut manual = Value::Null;
    wait("the agent to adopt", || {
        manual = shop
            .agents()
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !manual.is_null()
    });
    // Several of the file's reads later, nothing it declares started.
    std::thread::sleep(std::time::Duration::from_millis(800));
    assert!(
        shop.declared("lead").is_none()
            && shop.declared("helper").is_none()
            && shop.agents().len() == 1,
        "an untrusted file started agents: {:?}",
        shop.agents()
    );

    // Listed under its project's record, which a rename moves it with.
    for name in ["Renamed shop", NAME] {
        shop.owner("project_set", json!({"id": found["id"], "name": name}));
        wait("the file under its record's name", || {
            shop.file().is_some_and(|file| file["project"] == name)
        });
    }
    let adopted = shop.owner(
        "adopt_declared",
        json!({"folder": shop.folder, "id": "lead",
               "agent": manual["conversation_key"], "hash": found["hash"]}),
    );
    assert_eq!(adopted["conversation_key"], manual["conversation_key"]);
    assert_eq!(shop.state("lead"), "untrusted");
    shop.owner(
        "trust_project",
        json!({"folder": shop.folder, "trusted": true, "hash": found["hash"]}),
    );
    wait("the declared agents running", || {
        shop.states() == pairs(&[("helper", "running"), ("lead", "running")])
            && shop.declared("helper").is_some()
    });
    let lead = shop.declared("lead").unwrap();
    let mut helper = shop.declared("helper").unwrap();
    // The helper names no harness: it takes the sandbox's, not the host's.
    assert_eq!(helper["provider"], "fixture", "{helper}");
    assert_eq!(lead["conversation_key"], manual["conversation_key"]);
    assert_eq!(shop.agents().len(), 2, "{:?}", shop.agents());
    assert!(
        lead["process_key"]
            .as_str()
            .unwrap()
            .starts_with(&format!("vendetta:machine:v1/{}:{NAME}/", NAME.len())),
        "{lead}"
    );
    wait("the helper muted in the lead's team", || {
        helper = shop.declared("helper").unwrap_or(Value::Null);
        let teams = shop.host.worker.call("teams", json!({})).unwrap();
        helper["muted"] == true
            && teams["managers"][helper["conversation_key"].as_str().unwrap_or("")]
                .as_array()
                .is_some_and(|managers| managers.contains(&lead["conversation_key"]))
    });
    wait("the helper briefed", || {
        shop.typed(&helper["sandbox"]["pid"])
            .contains("HELPER BRIEF")
    });

    // The sandbox's own agents may not stop or delete a declared one.
    let pid = &lead["sandbox"]["pid"];
    let closed = shop.as_agent(
        pid,
        "close_agent",
        json!({"id": inner_key(&helper["conversation_key"])}),
    );
    let closed = closed.unwrap();
    assert!(
        closed["rejected"] == true
            && closed["reason"]
                .as_str()
                .is_some_and(|reason| reason.starts_with("declared")),
        "{closed}"
    );
    let deleted = shop.as_agent(
        pid,
        "delete_agent",
        json!({"agent": inner_key(&helper["conversation_key"])}),
    );
    assert!(
        deleted
            .as_ref()
            .is_err_and(|error| error.contains("declare"))
            || deleted
                .as_ref()
                .is_ok_and(|deleted| deleted.to_string().contains("declare")),
        "{deleted:?}"
    );
    let still = shop.declared("helper").unwrap();
    assert_eq!(still["process_key"], helper["process_key"]);
    assert_eq!(shop.state("helper"), "running");

    // An exit inside is resumed there, in the same conversation.
    super::project_file::kill(&json!({"pid": helper["sandbox"]["pid"]}));
    let mut again = Value::Null;
    wait("the helper resumed in the sandbox", || {
        again = shop.declared("helper").unwrap_or(Value::Null);
        !again.is_null() && again["process_key"] != helper["process_key"]
    });
    assert_eq!(again["conversation_key"], helper["conversation_key"]);

    // The owner's stop, cut off on its way, may have ended it: it stays
    // paused, and nothing starts it again.
    let container = format!("{}{NAME}", super::sandbox::PREFIX);
    let boxes = &shop.host.boxes;
    boxes.freeze_at(&container, "close_agent");
    let cut_off = std::thread::scope(|scope| {
        let stop = json!({"id": again["conversation_key"], "request_id": "stop-1"});
        let asked = scope.spawn(|| {
            let worker = &shop.host.worker;
            worker.as_agent(&shop.owner, "close_agent", stop)
        });
        wait("the stop on its way", || {
            boxes.reporter_count(&container).1 == 1
        });
        boxes.end_reporters(&container);
        asked.join().unwrap()
    });
    assert!(cut_off.is_err(), "{cut_off:?}");
    let mut still = Value::Null;
    wait("the helper listed", || {
        still = shop.declared("helper").unwrap_or(Value::Null);
        !still.is_null()
    });
    assert_eq!(still["declared"]["paused"], true, "{still}");

    // It runs on: the next stop, refused for its open question, says so, and
    // the pause the first one left goes too.
    let mark = |changes: Value| {
        let pid = &again["sandbox"]["pid"];
        let record = shop
            .host
            .inside(NAME)
            .run(vendetta_agents::agents::hooks::directory);
        super::write_status(&record.join(format!("{pid}.json")), changes);
    };
    mark(json!({"state": "input", "question_pending": true}));
    let guarded = json!({"id": again["conversation_key"], "guard_state": true});
    wait("the stop refused for the question", || {
        let stop = guarded.clone();
        let answer = shop.host.worker.as_agent(&shop.owner, "close_agent", stop);
        answer.is_ok_and(|answer| answer["rejected"] == true)
    });
    let running = shop.declared("helper").unwrap();
    assert_eq!(running["declared"]["paused"], false, "{running}");
    // Told later, it would take the quiet turn a schedule starts below.
    wait("the lead told of the question", || {
        shop.typed(pid).contains("asks a question")
    });
    mark(json!({"state": "idle", "question_pending": false}));

    // The owner's stop, once that is answered, leaves it paused.
    let mut closed = Value::Null;
    wait("the stop taken", || {
        let stop = json!({"id": again["conversation_key"]});
        let answer = shop.host.worker.as_agent(&shop.owner, "close_agent", stop);
        answer.is_ok_and(|answer| {
            closed = answer;
            true
        })
    });
    assert_eq!(closed["terminated"], true, "{closed}");
    wait("the helper paused and gone", || {
        shop.state("helper") == "paused" && shop.declared("helper").is_none()
    });

    // The file's schedule for the lead prompts it inside.
    let schedules = shop.schedule_ids();
    assert_eq!(
        schedules
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["daily", "ping"]
    );
    let id = |name: &str| {
        schedules
            .iter()
            .find(|(source, _)| source == name)
            .unwrap()
            .1
            .clone()
    };
    shop.owner("run_schedule", json!({"id": id("ping")}));
    wait("the schedule's prompt in the lead", || {
        shop.typed(pid).contains("PING THE LEAD")
    });
    // Quiet as its file says: the sandbox's own worker marks the turn, as a
    // schedule's, through the host.
    wait("the lead's turn quiet, a schedule's", || {
        shop.declared("lead")
            .is_some_and(|lead| lead["quiet"] == true && lead["quiet_schedule"] == true)
    });
    // Restarts are fast here: a paused one would have been started by now.
    assert!(
        shop.declared("helper").is_none() && shop.state("helper") == "paused",
        "a paused declared agent was started again: {:?}",
        shop.states()
    );
    shop.owner(
        "start_declared",
        json!({"folder": shop.folder, "id": "helper"}),
    );
    wait("the helper started again", || {
        shop.state("helper") == "running" && shop.declared("helper").is_some()
    });

    // A reusing schedule prompts the conversation its first run started.
    let reused = || -> Vec<Value> {
        shop.agents()
            .into_iter()
            .filter(|agent| agent["declared"].is_null())
            .collect()
    };
    assert!(reused().is_empty(), "{:?}", reused());
    shop.owner("run_schedule", json!({"id": id("daily")}));
    let mut first = Value::Null;
    wait("the reusing run's agent", || {
        first = reused()
            .into_iter()
            .find(|agent| agent["state"] == "idle")
            .unwrap_or(Value::Null);
        !first.is_null()
    });
    shop.owner("run_schedule", json!({"id": id("daily")}));
    wait("the second run in the same conversation", || {
        let listed = reused();
        listed.len() == 1
            && shop
                .typed(&listed[0]["sandbox"]["pid"])
                .matches("REUSED RUN")
                .count()
                == 2
    });
    assert_eq!(reused()[0]["conversation_key"], first["conversation_key"]);

    // Untrusted, its agents run on as ordinary ones.
    shop.owner(
        "trust_project",
        json!({"folder": shop.folder, "trusted": false}),
    );
    wait("the agents no longer declared", || {
        shop.declared("lead").is_none() && shop.declared("helper").is_none()
    });
    assert_eq!(shop.agents().len(), 3, "{:?}", shop.agents());
}
