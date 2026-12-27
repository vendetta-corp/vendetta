//! What an agent may ask of another agent is the same whether that runs on its
//! own worker or on another: every call the table says is an agent's
//! (`vendetta_protocol::reach`) is asked on both, in both directions.

use super::reopen_elsewhere::{agent, declared, writer};
use super::*;
use crate::world::Agent;
use vendetta_protocol::reach::of_agents;

/// How a call says that its caller may not make it, or that it did nothing: a
/// running agent is not resumed, declared or not.
const REFUSALS: &[&str] = &[
    "owner_only",
    "declared: ",
    "named_in_file",
    "is only available to",
    "for a sandbox",
    "already running",
    "Only the owner",
];
/// What ends the agent it names, or starts another in its place.
const ENDS: &[&str] = &["close_agent", "restart_agent", "kill_agent"];

/// What a call names an agent by.
struct Named {
    conversation: String,
    process: String,
}

impl Named {
    /// The one with `conversation`, as its own `worker` lists it.
    fn on(worker: &Worker, conversation: &str) -> Self {
        let process = wait(
            || format!("{conversation} is listed"),
            || {
                worker.call("list_agents", json!({}))["agents"]
                    .as_array()?
                    .iter()
                    .find(|agent| agent["conversation_key"] == conversation)?["process_key"]
                    .as_str()
                    .map(str::to_owned)
            },
        );
        Self {
            conversation: conversation.to_owned(),
            process,
        }
    }

    /// As the workers beside `worker` name it.
    fn elsewhere(&self, worker: &str) -> Self {
        let wrapped = |key| vendetta_protocol::worker_key(worker, key).unwrap();
        Self {
            conversation: wrapped(&self.conversation),
            process: wrapped(&self.process),
        }
    }

    /// `method`'s arguments, with this agent in `names`.
    fn args(&self, method: &str, names: &[&str]) -> Value {
        let mut args = match method {
            "answer_agent_approval" => json!({"allow": true, "approval_id": "1"}),
            "answer_agent_dialog" => json!({"dialog_id": "1", "option": 0}),
            "answer_agent_question" => json!({"question_id": "1", "cancel": true}),
            "close_idle_agent" => json!({"activity_key": "another"}),
            "deliver_first" => json!({"wait_ms": 10}),
            "ephemeral_agents" => json!({"ephemeral": false}),
            "keep_agents" => json!({"kept": false}),
            "read_agent_file" => json!({"anchor": "a", "path": "a.txt"}),
            "read_agent_file_image" => json!({"path": "a.png"}),
            "read_agent_page" => json!({"page": "a"}),
            "read_agent_tool" => json!({"key": "a"}),
            "rename_agent" => json!({"name": "Renamed"}),
            "send_image" => super::reach::naming(method, &[], ""),
            "send_message" => json!({"text": "Hello"}),
            "stage_agent_file" => {
                json!({"data": "", "extension": "txt", "offset": 0, "size": 1})
            }
            "wait_for_agent" => json!({"timeout_seconds": 0}),
            _ => json!({}),
        };
        // A handle, where it takes one: a conversation's key is resolved to it.
        let names = if names.contains(&"id") {
            &["id"]
        } else {
            names
        };
        for name in names {
            args[*name] = match *name {
                "agents" => json!([self.conversation]),
                "process_key" | "previous" | "current" => json!(self.process),
                _ => json!(self.conversation),
            };
        }
        args
    }
}

/// Whether `worker` lets `caller` make the call, and what it answered.
fn lets(worker: &Worker, caller: &Agent, method: &str, args: Value) -> (bool, String) {
    let said = match worker.0.as_agent(caller, method, args) {
        Ok(answer) => answer.to_string(),
        Err(error) => format!("{error:#}"),
    };
    for unread in ["missing field", "unknown field", "invalid type"] {
        assert!(!said.contains(unread), "{method}: {said}");
    }
    (!REFUSALS.iter().any(|why| said.contains(why)), said)
}

/// One worker of the two, an agent of its own that asks, and one that a
/// project file of its keeps running.
struct Side<'a> {
    worker: &'a Worker,
    id: String,
    caller: Agent,
    declared: Named,
    checkout: String,
}

/// Asks `args` of `there`'s agent `named`, by an agent beside it and by one of
/// `here`'s, and gives whether the first may; `differ` takes one that is not
/// answered alike.
fn asked(
    here: &Side,
    there: &Side,
    named: &Named,
    method: &str,
    args: &Asks,
    differ: &mut Vec<String>,
) -> bool {
    let (own, own_said) = lets(there.worker, &there.caller, method, args(named));
    let (far, far_said) = lets(
        here.worker,
        &here.caller,
        method,
        args(&named.elsewhere(&there.id)),
    );
    if own != far {
        differ.push(format!(
            "{method}: on its own worker {own_said}; from another {far_said}"
        ));
    }
    own
}

type Asks<'a> = dyn Fn(&Named) -> Value + 'a;

#[test]
#[ignore = "nightly: tests/map.toml runs it"]
fn an_agent_may_ask_the_same_on_each_worker() {
    timers(&[
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
    ]);
    let forge = Forge::new();
    let file = "[agents.writer]\nprovider = \"fixture\"\n";
    let coordinator = Coordinator::start("");
    let workers = ["a", "b"].map(|name| Worker::with_tmux(name, Some(&forge), |_| String::new()));
    let ids = [0, 1].map(|at| workers[at].join(&coordinator, ["a", "b"][at]));
    let sides = [0, 1].map(|at| {
        let worker = &workers[at];
        let project = ["shop", "depot"][at];
        let url = forge.repo(&format!("team/{project}"), &[("vendetta.toml", file)]);
        let checkout = worker.0.dir.join(project);
        forge.clone(&url, &checkout);
        let checkout = checkout.to_str().unwrap().to_owned();
        let key = declared(worker, &checkout);
        Side {
            worker,
            id: ids[at].clone(),
            caller: worker.0.start_agent(&worker.0.dir, "caller"),
            declared: Named::on(worker, &key),
            checkout,
        }
    });
    // Each ends once it is dropped.
    let running = std::cell::RefCell::new(Vec::new());
    let quit = |named: &Named| json!({"id": named.conversation, "text": "/exit"});
    let first_quit =
        |named: &Named| json!({"agent": named.conversation, "prompt": "/exit", "wait_ms": 10_000});
    let caption = |named: &Named| {
        let mut args = named.args("send_image", &["id"]);
        args["text"] = json!("/exit");
        args
    };
    let mut differ = Vec::new();

    for (here, there) in [(&sides[0], &sides[1]), (&sides[1], &sides[0])] {
        let fresh = |name: &str| {
            let (started, conversation) = agent(there.worker, name);
            running.borrow_mut().push(started);
            Named::on(there.worker, &conversation)
        };
        let plain = fresh("plain");
        // Both are listed on each worker before one is asked about them.
        for named in [&plain, &there.declared] {
            Named::on(here.worker, &named.elsewhere(&there.id).conversation);
        }
        for (method, names, _) in of_agents() {
            let args = |named: &Named| named.args(method, names);
            if ENDS.contains(&method) {
                continue;
            }
            asked(here, there, &plain, method, &args, &mut differ);
            asked(here, there, &there.declared, method, &args, &mut differ);
        }
        // Only the owner ends or starts a declared one.
        for method in ["close_agent", "restart_agent", "resume_agent"] {
            let args = |named: &Named| named.args(method, &["id"]);
            assert!(
                !asked(here, there, &there.declared, method, &args, &mut differ),
                "{method} of a declared agent"
            );
        }
        assert!(!asked(
            here,
            there,
            &there.declared,
            "send_message",
            &quit,
            &mut differ
        ));
        assert!(!asked(
            here,
            there,
            &there.declared,
            "deliver_first",
            &first_quit,
            &mut differ
        ));
        assert!(!asked(
            here,
            there,
            &there.declared,
            "send_image",
            &caption,
            &mut differ
        ));
        // Nor by the terminal it is in, under a key nothing has.
        let row = there.worker.call("list_agents", json!({}))["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["conversation_key"] == there.declared.conversation.as_str())
            .cloned()
            .unwrap();
        assert!(
            row["pane"].as_str().is_some_and(|pane| !pane.is_empty()),
            "{row}"
        );
        let nobody = vendetta_protocol::conversation_key("b", "fixture", 1, "1", "nobody");
        let far = vendetta_protocol::worker_key(&there.id, &nobody).unwrap();
        for (side, key) in [(there, nobody), (here, far)] {
            let quit = json!({"agent": key, "prompt": "/exit", "wait_ms": 1_000,
                "server_key": row["server_key"], "pane": row["pane"]});
            let quit = side.worker.0.as_agent(&side.caller, "deliver_first", quit);
            let quit = quit.unwrap();
            assert_eq!(quit["outcome"], "refused", "{quit}");
        }
        // One of its own for each worker that asks.
        let mut ends = |method: &str, args: &Asks| {
            let own = fresh(&format!("{method}-own"));
            let far = fresh(&format!("{method}-far"));
            let far = Named::on(here.worker, &far.elsewhere(&there.id).conversation);
            let (own, own_said) = lets(there.worker, &there.caller, method, args(&own));
            let (far, far_said) = lets(here.worker, &here.caller, method, args(&far));
            if own != far {
                differ.push(format!(
                    "{method}: on its own worker {own_said}; from another {far_said}"
                ));
            }
        };
        ends("send_message", &quit);
        ends("deliver_first", &first_quit);
        ends("send_image", &caption);
        for method in ENDS {
            ends(method, &|named: &Named| named.args(method, &["id"]));
        }
        writer(there.worker, &there.checkout, "running");
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

/// A member its manager closed on another worker is not one to remind it of.
#[test]
fn a_member_closed_from_another_worker_is_settled() {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("AGENT_SCAN", "100"),
        ("RELAY_WINDOW", "200"),
    ]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = Worker::with_tmux("b", None, |_| String::new());
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let lead = a.0.start_agent(&a.0.dir, "lead");
    // The fixture harness is served once per process: it finds B's transcripts.
    let home = b.0.agents_dir().join("fixture-home");
    a.0.instance.set_var("FIXTURE_AGENT_DIR", home);
    let (member, own) = agent(&b, "member");
    let manager = vendetta_protocol::worker_key(&a_id, &lead.key()).unwrap();
    Named::on(&b, &manager);
    let known = vendetta_protocol::worker_key(&b_id, &own).unwrap();
    Named::on(&a, &known);
    b.owner(
        "assign_agents",
        json!({"manager": manager, "members": [own]}),
    );
    b.owner("mute_agents", json!({"agents": [own], "muted": true}));
    b.0.status(&member, json!({"state": "running", "detail": "Working"}));
    b.0.seen_running(&member);
    b.0.reply(&member, "Its turn");
    b.0.status(&member, json!({"state": "idle", "detail": "Done"}));
    let waits = || {
        b.0.run(|| vendetta_agents::agents::relay::names(&manager, &own))
    };
    wait(
        || "its manager is told of the turn".into(),
        || waits().then_some(()),
    );
    let closed =
        a.0.as_agent(&lead, "close_agent", json!({"id": known}))
            .unwrap();
    assert_ne!(closed["rejected"], true, "{closed}");
    assert!(!waits(), "a closed member is still one to remind of");
}

/// An agent cancels the alert of its own chat on whichever worker set it, and
/// no other's.
#[test]
fn an_agent_cancels_only_its_own_alert_on_another_worker() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    let a_id = a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let agents = ["own", "other"].map(|name| a.0.start_agent(&a.0.dir, name));
    let at_ms = vendetta_protocol::now_ms() + 3_600_000;
    let set = |agent: &Agent| {
        let key = vendetta_protocol::worker_key(&a_id, &agent.key()).unwrap();
        Named::on(&b, &key);
        let text = format!("Of {}", agent.pid);
        let alert = json!({"text": text, "at_ms": at_ms, "agent": key});
        assert_eq!(b.owner("alert", alert)["conversation_key"], key.as_str());
        wait(
            || "A lists the alert".into(),
            || {
                a.owner("alerts", json!({}))["alerts"]
                    .as_array()?
                    .iter()
                    .find(|alert| alert["text"] == text.as_str())
                    .map(|alert| alert["id"].clone())
            },
        )
    };
    let [own, other] = [&agents[0], &agents[1]].map(set);
    let cancel = |id: &Value| a.0.as_agent(&agents[0], "cancel_alert", json!({"id": id}));
    let refused = format!("{:#}", cancel(&other).unwrap_err());
    assert!(refused.contains("owner_only"), "{refused}");
    cancel(&own).unwrap();
    let states = |id: &Value| {
        a.owner("alerts", json!({}))["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|alert| alert["id"] == *id)
            .map(|alert| alert["state"].clone())
    };
    assert_eq!(states(&own), Some(json!("cancelled")));
    assert_eq!(states(&other), Some(json!("pending")));
    a.owner("cancel_alert", json!({"id": other}));
}

/// What `[owner] agents_may` lets agents do in the owner's place holds for a
/// project file of another worker once both workers let them.
#[test]
fn an_agent_let_trust_a_project_does_so_where_both_workers_let_it() {
    timers(&[("PROJECT_READ", "250")]);
    let may = "[owner]\nagents_may = [\"trust_project\"]\n";
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", may), Worker::start("b", may));
    let shop = b.0.dir.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(
        shop.join("vendetta.toml"),
        "[agents.helper]\nprovider = \"fixture\"\n",
    )
    .unwrap();
    let forge = Forge::new();
    for args in [
        &["init", "-q"][..],
        &["add", "vendetta.toml"],
        &["commit", "-q", "-m", "shop"],
    ] {
        forge.git(&shop, args);
    }
    let _agent = b.0.start_agent(&shop, "agent");
    let caller = a.0.start_agent(&a.0.dir, "caller");
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let file = || {
        a.call("project_files", json!({}))["files"]
            .as_array()?
            .iter()
            .find(|file| file["worker"] == "b" && file["hash"].is_string())
            .cloned()
    };
    let hash = wait(
        || {
            let [a, b] = [&a, &b].map(|worker| worker.call("project_files", json!({})));
            format!("A lists B's file: {a}, B's own: {b}")
        },
        file,
    )["hash"]
        .clone();
    let trust = |hash: &Value| {
        let args = json!({"at": "b", "folder": shop, "trusted": true, "hash": hash});
        a.0.as_agent(&caller, "trust_project", args)
            .map_err(|error| format!("{error:#}"))
    };
    let confirm = |worker: &Worker| {
        worker.owner(
            "owner_agents_confirm",
            json!({"agents_may": ["trust_project"]}),
        )
    };
    let refused = trust(&hash).unwrap_err();
    assert!(refused.contains("owner_only"), "{refused}");
    confirm(&a);
    let refused = trust(&hash).unwrap_err();
    assert!(refused.contains("from another computer"), "{refused}");
    confirm(&b);
    trust(&hash).unwrap();
    wait(
        || "B runs its file".into(),
        || (file()?["trusted"] == true).then_some(()),
    );
}
