//! `delete_agent {exited: true}`, the owner's `/delete` of a conversation another
//! worker runs: what `delete_history` does for one of this worker's own, whatever
//! its age, kept or leading a team, and for the owner alone.

use super::*;
use crate::world::worker_agents::scripted_plugin;

/// Agent `name` of `worker`, idle, and its conversation there.
fn agent(worker: &Worker, name: &str) -> (crate::world::Agent, String) {
    let folder = worker.0.dir.join(name);
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let agent = worker.0.start_agent(&folder, name);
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

/// `worker`'s history of `conversation`, asked for by its key.
fn history(worker: &Worker, conversation: &str) -> Vec<Value> {
    let listed = worker.call("list_history", json!({"conversation_key": conversation}));
    listed["entries"].as_array().unwrap().clone()
}

/// Ends `agent`, once `worker` records that.
fn end(worker: &Worker, agent: &crate::world::Agent, conversation: &str) {
    agent.kill();
    wait(
        || "its exit is recorded".into(),
        || {
            let entries = history(worker, conversation);
            entries
                .iter()
                .any(|entry| entry["exited"] == true)
                .then_some(())
        },
    );
}

/// Leaves the ended `conversation` of `worker` quiet for over a week.
fn long_ago(worker: &Worker, conversation: &str) {
    let journals = worker.0.run(vendetta_agents::agents::history::directory);
    let week = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
    for file in std::fs::read_dir(&journals).unwrap().flatten() {
        let file = std::fs::File::options()
            .write(true)
            .open(file.path())
            .unwrap();
        file.set_modified(week).unwrap();
    }
    // The folder changed, so no listing of it before is reused.
    let touched = journals.join("touched");
    std::fs::write(&touched, "").unwrap();
    std::fs::remove_file(&touched).unwrap();
    wait(
        || "no listing holds it".into(),
        || {
            let listed = worker.call("list_history", json!({}));
            let mut entries = listed["entries"].as_array()?.iter();
            (!entries.any(|entry| entry["conversation_key"] == conversation)).then_some(())
        },
    );
    assert_eq!(
        history(worker, conversation).len(),
        1,
        "it is still recorded"
    );
}

#[test]
fn an_old_kept_manager_is_deleted_on_another_worker_as_on_this_one() {
    let coordinator = Coordinator::start("");
    let (dir, instance) = crate::world::worker::folders("a");
    let path = dir.path().to_path_buf();
    // A plugin that does not relay the owner's decisions.
    let config = scripted_plugin(&instance, &path);
    let a =
        crate::world::worker::Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    let a = Worker(a, std::sync::OnceLock::new(), None);
    let b = Worker::start("b", "");
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let maker = StandIn::join(&coordinator, "maker");
    let link = maker.link(&coordinator, refuse_all());
    let made = super::contained::made(&coordinator, &maker, &link, "lab");
    let made = made.link(&coordinator, refuse_all());

    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    for worker in [&a, &b] {
        let (lead, conversation) = agent(worker, "lead");
        let (member, theirs) = agent(worker, "member");
        worker.owner(
            "assign_agents",
            json!({"manager": conversation, "members": [theirs]}),
        );
        worker.owner(
            "keep_agents",
            json!({"agents": [conversation], "kept": true}),
        );
        end(worker, &lead, &conversation);

        let elsewhere = std::ptr::eq(worker, &b);
        let on_a = |key: &str| match elsewhere {
            true => vendetta_protocol::worker_key(&b_id, key).unwrap(),
            false => key.to_owned(),
        };
        let known = on_a(&conversation);
        // By its process's key too it is kept from a plugin, on either worker, and
        // once no listing has it that key names nothing.
        let process = history(worker, &conversation)[0]["process_key"].clone();
        let by_process = json!({"agent": on_a(process.as_str().unwrap()), "exited": true});
        let by_plugin = || a.0.plugin_call(Some(("delete_agent", by_process.clone())));
        wait(
            || "A lists the ended conversation".into(),
            || {
                let listed = a.call("list_history", json!({"limit": 2000}));
                let mut entries = listed["entries"].as_array()?.iter();
                let listed = |entry: &Value| {
                    entry["conversation_key"] == known.as_str() && entry["exited"] == true
                };
                entries.any(listed).then_some(())
            },
        );
        let kept = by_plugin().unwrap();
        assert_eq!(kept["rejected"], true, "{kept}");
        assert!(kept["reason"].as_str().unwrap().contains("kept"), "{kept}");
        long_ago(worker, &conversation);
        let unknown = format!("{:#}", by_plugin().unwrap_err());
        assert!(unknown.contains("unknown_agent: "), "{unknown}");
        assert_eq!(history(worker, &conversation).len(), 1);

        let args = json!({"agent": known, "exited": true});
        // Only the owner's: not an agent's, nor a made host's, nor, while it is
        // kept, a plugin's of its own accord.
        let refused = a.0.as_agent(&caller, "delete_agent", args.clone());
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(refused.contains("owner_only: "), "{refused}");
        let kept =
            a.0.plugin_call(Some(("delete_agent", args.clone())))
                .unwrap();
        assert_eq!(kept["rejected"], true, "{kept}");
        assert!(kept["reason"].as_str().unwrap().contains("kept"), "{kept}");
        if elsewhere {
            let call = json!({"key": known, "history": false, "method": "delete_agent",
                "params": args});
            let refused = format!("{:#}", made.call("fleet_call", call).unwrap_err());
            assert!(refused.starts_with("provisioned_host: "), "{refused}");
        }
        assert_eq!(history(worker, &conversation).len(), 1);

        if elsewhere {
            let entry = &history(&a, &known)[0];
            assert_eq!(
                (&entry["exited"], &entry["kept"]),
                (&json!(true), &json!(true))
            );
            let done = a.owner("delete_agent", args);
            assert_eq!(done["deleted"], true, "{done}");
            assert_eq!(done["agent"], known.as_str(), "{done}");
            let unknown = json!({"agent": known.clone() + "x", "exited": true});
            let unknown = a.try_owner("delete_agent", unknown).unwrap_err();
            assert!(
                unknown.to_string().starts_with("unknown_agent: "),
                "{unknown:#}"
            );
        } else {
            // What this worker's own `/delete` does.
            let plan = a.owner("plan_history_deletion", json!({"id": conversation}));
            a.owner("delete_history", json!({"plan": plan["plan"]}));
        }
        assert!(history(worker, &conversation).is_empty());
        let teams = worker.call("teams", json!({}));
        assert!(!teams.to_string().contains(&conversation), "{teams}");
        let kept = worker.0.run(vendetta_agents::agents::kept::current);
        assert!(!kept.contains(&conversation), "it is still kept");
        assert!(member.alive(), "its member was stopped");
    }
}

#[test]
fn another_workers_answer_names_none_but_its_own_conversation() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let other = StandIn::join(&coordinator, "other");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let known = vendetta_protocol::worker_key(&other.id, &conversation).unwrap();
    let says = Arc::new(Mutex::new(conversation.clone()));
    let answer: Answer = {
        let says = says.clone();
        Arc::new(move |method, _| {
            Ok(match method {
                "delete_agent" => json!({"agent": *says.lock().unwrap(), "deleted": true}),
                "list_agents" => json!({"agents": []}),
                "list_history" => json!({"entries": []}),
                _ => json!({}),
            })
        })
    };
    let _linked = other.link(&coordinator, answer);
    let delete = || a.try_owner("delete_agent", json!({"agent": known}));
    let done = wait(|| "A reaches it".into(), || delete().ok());
    assert_eq!(done["agent"], known.as_str(), "{done}");
    // One of A's is that worker's own by its key; one of B's is refused.
    let (_agent, own) = agent(&a, "own");
    own.clone_into(&mut says.lock().unwrap());
    let done = delete().unwrap();
    let named = vendetta_protocol::worker_key(&other.id, &own).unwrap();
    assert_eq!(done["agent"], named.as_str(), "{done}");
    let (_agent, theirs) = agent(&b, "theirs");
    *says.lock().unwrap() = vendetta_protocol::worker_key(&b_id, &theirs).unwrap();
    let refused = delete().unwrap_err().to_string();
    assert!(
        refused.contains("did not say which conversation"),
        "{refused}"
    );
}
