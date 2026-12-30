//! A conversation another worker has is resumed from this one by whoever may
//! resume it there: a member by its manager, and by `vendetta agent send` to
//! it. A declared one stays the owner's.

use super::*;

const TEXT: &str = "sent to the ended member";

/// Its own live agent of `conversation`.
pub(super) fn live(worker: &Worker, conversation: &str) -> Option<Value> {
    worker.call("list_agents", json!({}))["agents"]
        .as_array()?
        .iter()
        .find(|agent| agent["worker"].is_null() && agent["conversation_key"] == conversation)
        .cloned()
}

/// Agent `name` of `worker` in its tmux session, idle after a reply, and its conversation.
pub(super) fn agent(worker: &Worker, name: &str) -> (crate::world::Agent, String) {
    let folder = worker.0.dir.join(name);
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let agent = worker
        .0
        .start_agent_in_tmux(worker.tmux_socket(), "Work", &folder, name);
    worker.0.reply(&agent, "Done.");
    worker.0.status(&agent, json!({"state": "idle"}));
    let conversation = wait(
        || format!("{name} listed idle"),
        || {
            worker.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["worker"].is_null() && listed["pid"] == agent.pid)
                .filter(|listed| listed["state"] == "idle")?["conversation_key"]
                .as_str()
                .map(str::to_owned)
        },
    );
    (agent, conversation)
}

/// Ends the agent of `conversation`, until each of `workers` lists it exited
/// by the key it has there.
fn end(agent: &crate::world::Agent, workers: &[(&Worker, &str)]) {
    agent.kill();
    gone(workers);
}

/// Waits until each of `workers` lists the conversation exited.
pub(super) fn gone(workers: &[(&Worker, &str)]) {
    for (worker, key) in workers {
        wait(
            || format!("{key} listed exited"),
            || {
                let agents = worker.call("list_agents", json!({}));
                let running = |agent: &Value| agent["conversation_key"] == *key;
                if agents["agents"].as_array()?.iter().any(running) {
                    return None;
                }
                worker.call("list_history", json!({"conversation_key": key}))["entries"]
                    .as_array()?
                    .iter()
                    .any(|entry| entry["exited"] == true)
                    .then_some(())
            },
        );
    }
}

/// `vendetta agent ARGS` on `worker`, by a program that is not its owner.
pub(super) fn cli(worker: &Worker, args: &[&str]) -> Result<()> {
    let words = ["vendetta", "agent"].iter().chain(args);
    let cli = <crate::Cli as clap::Parser>::try_parse_from(words).unwrap();
    let Some(crate::Action::Agent { command }) = cli.command else {
        unreachable!()
    };
    worker
        .0
        .run(|| vendetta_agents::agents::agent_cli::command(*command))
}

/// The agent `writer` a trusted `vendetta.toml` of `worker`'s declares, as
/// its project's listing has it once in `state`.
pub(super) fn writer(worker: &Worker, folder: &str, state: &str) -> Value {
    let listed = || {
        worker.call("project_files", json!({}))["files"]
            .as_array()?
            .iter()
            .find(|file| file["folder"] == folder)?["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["id"] == "writer")
            .cloned()
    };
    wait(
        || {
            let [files, projects] =
                ["project_files", "list_projects"].map(|of| worker.call(of, json!({})));
            format!("the declared agent {state} in {folder}: {files}, of {projects}")
        },
        || listed().filter(|agent| agent["state"] == state),
    )
}

/// Trusts the `vendetta.toml` in `checkout` on `worker`: the conversation of
/// its agent `writer`, once that runs.
pub(super) fn declared(worker: &Worker, checkout: &str) -> String {
    // An agent in the checkout files its project.
    worker.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": checkout}),
    );
    let hash = wait(
        || "it reads the project file".into(),
        || {
            worker.call("project_files", json!({}))["files"]
                .as_array()?
                .iter()
                .find(|file| file["folder"] == checkout)?["hash"]
                .as_str()
                .map(str::to_owned)
        },
    );
    worker.trust_project(checkout, &hash);
    wait(
        || "the declared agent's conversation is known".into(),
        || {
            writer(worker, checkout, "running")["conversation_key"]
                .as_str()
                .map(str::to_owned)
        },
    )
}

#[test]
fn an_ended_member_on_another_worker_is_resumed_as_one_here() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = Worker::with_tmux("b", None, |_| String::new());
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let lead = a.0.start_agent(&a.0.dir, "a-lead");
    let bystander = a.0.start_agent(&a.0.dir, "a-bystander");
    let theirs = b.0.start_agent(&b.0.dir, "b-bystander");
    let (first, member) = agent(&b, "member");
    let known = vendetta_protocol::worker_key(&b_id, &member).unwrap();
    wait(
        || "A lists both".into(),
        || {
            let listed = a.call("list_agents", json!({}));
            let lead = listed["agents"]
                .as_array()?
                .iter()
                .find(|agent| agent["pid"] == lead.pid)?["conversation_key"]
                .clone();
            let args = json!({"manager": lead, "members": [known]});
            a.try_owner("assign_agents", args).ok()
        },
    );
    let mut process = live(&b, &member).unwrap()["process_key"].clone();
    // Its new process on B, once it takes input.
    let mut resumed = |by: &str| {
        let agent = wait(
            || format!("{by} resumes it on B"),
            || {
                live(&b, &member)
                    .filter(|agent| agent["process_key"] != process && agent["state"] == "idle")
            },
        );
        process = agent["process_key"].clone();
        b.0.agent_at(agent["pid"].as_u64().unwrap() as u32)
    };
    let everywhere = [(&b, member.as_str()), (&a, known.as_str())];

    end(&first, &everywhere);
    let args = json!({"id": known});
    let receipt = a.0.as_agent(&lead, "resume_agent", args.clone()).unwrap();
    assert!(receipt["target"].is_string(), "{receipt}");
    let again = resumed("its manager");

    // One that does not manage it is answered as one of B's own is.
    end(&again, &everywhere);
    b.0.as_agent(&theirs, "resume_agent", json!({"id": member}))
        .unwrap();
    let again = resumed("an agent of B's");
    end(&again, &everywhere);
    a.0.as_agent(&bystander, "resume_agent", args.clone())
        .unwrap();
    let again = resumed("an agent of A's");

    // Another folder is the owner's to give, asked before the call goes on to another computer.
    end(&again, &everywhere);
    let folder = b.0.dir.join("elsewhere");
    std::fs::create_dir(&folder).unwrap();
    let moved = |id: &str| json!({"id": id, "cwd": folder});
    for said in [
        a.0.as_agent(&bystander, "resume_agent", moved(&known)),
        a.0.as_agent(&lead, "resume_agent", moved(&known)),
        b.0.as_agent(&theirs, "resume_agent", moved(&member)),
    ] {
        let said = said.unwrap_err().to_string();
        assert!(said.contains("owner_only"), "{said}");
    }
    // The owner's reaches it: this harness has no folder to give.
    for (worker, id) in [(&a, &known), (&b, &member)] {
        let said = worker.try_owner("resume_agent", moved(id)).unwrap_err();
        assert!(
            format!("{said:#}").contains("unsupported: a fixture"),
            "{said:#}"
        );
    }
    a.0.as_agent(&bystander, "resume_agent", args.clone())
        .unwrap();
    let again = resumed("an agent of A's again");

    // `send` resumes it first, and sends once.
    end(&again, &everywhere);
    cli(&a, &["send", &known, TEXT]).unwrap();
    let again = resumed("a send");
    wait(
        || "the prompt reaches it".into(),
        || {
            let received = again.received();
            let sent = received.iter().filter(|text| text.contains(TEXT)).count();
            assert!(sent < 2, "{received:?}");
            (sent == 1).then_some(())
        },
    );
}

/// After a `/clear` the process runs the next conversation: a message to the one
/// it left starts that one again beside it, and the owner can delete it alone.
#[test]
fn a_message_to_a_chat_its_agent_left_by_a_clear_goes_on_with_it() {
    let worker = Worker::with_tmux("cleared", None, |_| String::new());
    let (first, left) = agent(&worker, "member");
    worker.0.status(&first, json!({"session_id": "next"}));
    let next = wait(
        || "its next conversation listed".into(),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let next = agents.find(|agent| agent["session_id"] == "next")?;
            next["conversation_key"].as_str().map(str::to_owned)
        },
    );
    let history = || worker.call("list_history", json!({"conversation_key": left}));
    let listing = history();
    let entry = &listing["entries"][0];
    assert_eq!(entry["conversation_key"], left.as_str(), "{listing}");
    assert_eq!(entry["exited"], true, "{listing}");
    // Its process is another's.
    let recorded = json!([{"conversation_key": left}]);
    assert_eq!(listing["recorded"], recorded, "{listing}");
    // Its history entry names the process that runs the next one.
    let id = json!({"id": left});
    let refused = worker.try_owner("plan_history_deletion", id).unwrap_err();
    assert!(refused.to_string().contains("went on"), "{refused:#}");

    cli(&worker, &["send", &left, TEXT]).unwrap();
    let again = wait(
        || "the message starts the chat it was sent to".into(),
        || live(&worker, &left),
    );
    assert_ne!(again["pid"], first.pid);
    let again = (worker.0).agent_at(again["pid"].as_u64().unwrap() as u32);
    wait(
        || "the message reaches it".into(),
        || (again.received().iter().any(|text| text.contains(TEXT))).then_some(()),
    );
    let running = live(&worker, &next).unwrap();
    assert_eq!(running["pid"], first.pid, "{running}");
    assert!(first.received().iter().all(|text| !text.contains(TEXT)));
}

/// Deleted, the chat a `/clear` left takes no message any more, and the process it
/// left it for keeps running the next one.
#[test]
fn a_deleted_chat_its_agent_left_by_a_clear_stays_deleted() {
    let worker = Worker::with_tmux("cleared-deleted", None, |_| String::new());
    let (first, left) = agent(&worker, "member");
    worker.0.status(&first, json!({"session_id": "next"}));
    let next = wait(
        || "its next conversation listed".into(),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let next = agents.find(|agent| agent["session_id"] == "next")?;
            next["conversation_key"].as_str().map(str::to_owned)
        },
    );
    let deleted = worker.owner("delete_agent", json!({"agent": left}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let listing = worker.call("list_history", json!({"conversation_key": left}));
    assert_eq!(listing["entries"], json!([]), "{listing}");
    let gone = json!([{"conversation_key": left}]);
    assert_eq!(listing["deleted"], gone, "{listing}");
    cli(&worker, &["send", &left, TEXT]).unwrap_err();
    assert!(live(&worker, &left).is_none());

    let running = live(&worker, &next).unwrap();
    assert_eq!(running["pid"], first.pid, "{running}");
    // Ended, the next one is still the history's.
    end(&first, &[(&worker, &next)]);
    let listing = worker.call("list_history", json!({"conversation_key": next}));
    assert_eq!(listing["entries"][0]["exited"], true, "{listing}");
}

/// An agent stops one, which pauses it, resumes and restarts it, from the worker
/// that has it and from another.
#[test]
fn any_agent_stops_resumes_and_restarts_a_declared_agent_on_each_worker() {
    timers(&[
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("PROJECT_FETCH", "500"),
    ]);
    let forge = Forge::new();
    let file = "[agents.writer]\nprovider = \"fixture\"\n";
    let url = forge.repo("team/shop", &[("vendetta.toml", file)]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let b = Worker::with_tmux("b", Some(&forge), |_| String::new());
    let shop = b.0.dir.join("shop");
    forge.clone(&url, &shop);
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let lead = a.0.start_agent(&a.0.dir, "a-lead");
    let theirs = b.0.start_agent(&b.0.dir, "b-bystander");
    let folder = shop.to_str().unwrap();
    let key = declared(&b, folder);
    let known = vendetta_protocol::worker_key(&b_id, &key).unwrap();
    for (worker, asks, id) in [(&b, &theirs, &key), (&a, &lead, &known)] {
        let ask = |method: &str| {
            wait(
                || format!("{id} is listed"),
                || {
                    worker.call("list_agents", json!({}))["agents"]
                        .as_array()?
                        .iter()
                        .any(|agent| agent["conversation_key"] == id.as_str())
                        .then_some(())
                },
            );
            worker.0.as_agent(asks, method, json!({"id": id})).unwrap()
        };
        let restarted = ask("restart_agent");
        assert_eq!(restarted["restarted"], true, "{restarted}");
        writer(&b, folder, "running");
        let closed = ask("close_agent");
        assert_eq!(closed["terminated"], true, "{closed}");
        writer(&b, folder, "paused");
        gone(&[(&b, &key), (&a, &known)]);
        worker
            .0
            .as_agent(asks, "resume_agent", json!({"id": id}))
            .unwrap();
        writer(&b, folder, "running");
    }
}
