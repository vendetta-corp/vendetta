//! Another worker's note for its agent's chat, listed here under the agent's
//! wrapped key: a turn that failed there says so in the chat here too.

use super::*;

/// The notes `worker` lists, as `(conversation_key, text)`.
fn notes(worker: &Worker) -> Vec<(String, String)> {
    worker.call("agent_notes", json!({}))["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| {
            let field = |name: &str| note[name].as_str().unwrap().to_owned();
            (field("conversation_key"), field("text"))
        })
        .collect()
}

#[test]
fn another_workers_new_notes_are_listed_once_under_its_wrapped_keys() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let coordinator = Coordinator::start("");
    let (a, b) = std::thread::scope(|scope| {
        let start = |name: &'static str| scope.spawn(move || Worker::start(name, ""));
        let (a, b) = (start("a"), start("b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let write = |worker: &Worker, text: &str| {
        worker
            .0
            .run(|| vendetta_agents::agents::annotations::worker_note(&inner, text));
    };
    write(&b, "before the link");
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let wrapped = |id: &str| vendetta_protocol::worker_key(id, &inner).unwrap();

    // Each hears the other once linked, from its first read on.
    for (here, there, id) in [(&a, &b, &b_id), (&b, &a, &a_id)] {
        let mut tried = 0;
        wait(
            || format!("notes of the other worker: {:?}", notes(here)),
            || {
                tried += 1;
                write(there, &format!("try {tried}"));
                let from = wrapped(id);
                notes(here)
                    .iter()
                    .any(|(key, _)| *key == from)
                    .then_some(())
            },
        );
    }

    // What reads them, a messaging plugin, hears of the new one here.
    let plugin = a.0.subscribed(&[vendetta_protocol::Topic::Notes]);
    write(&b, "failed there");
    wait(
        || "the note's event reaches the other worker".into(),
        || {
            let event = plugin.next_event(Duration::from_millis(200)).unwrap();
            (event == Some(vendetta_protocol::Event::Notes)).then_some(())
        },
    );
    let listed = notes(&a);
    let failed: Vec<_> = listed
        .iter()
        .filter(|(_, text)| text == "failed there")
        .collect();
    assert_eq!(failed, [&(wrapped(&b_id), "failed there".to_owned())]);
    // Read again, it is the same one; what came before the link is no news.
    assert_eq!(notes(&a), listed);
    assert!(!listed.iter().any(|(_, text)| text == "before the link"));
    // Each keeps its own unwrapped, and gets none of them back from the other.
    for (worker, id) in [(&a, &a_id), (&b, &b_id)] {
        let own = wrapped(id);
        let listed = notes(worker);
        assert!(listed.iter().any(|(key, _)| *key == inner), "{listed:?}");
        assert!(!listed.iter().any(|(key, _)| *key == own), "{listed:?}");
    }

    // One written as this worker restarts is listed by the next one, and
    // nothing this one listed before.
    write(&b, "failed meanwhile");
    let a = a.restart();
    let theirs = || -> Vec<String> {
        notes(&a)
            .into_iter()
            .filter(|(key, _)| *key == wrapped(&b_id))
            .map(|(_, text)| text)
            .collect()
    };
    wait(
        || format!("the note from meanwhile: {:?}", theirs()),
        || (!theirs().is_empty()).then_some(()),
    );
    assert_eq!(theirs(), ["failed meanwhile"]);

    // The other worker restarts: what it says first is new, and heard of.
    let plugin = a.0.subscribed(&[vendetta_protocol::Topic::Notes]);
    let b = b.restart();
    write(&b, "said at its start");
    wait(
        || format!("the note of the restarted worker: {:?}", theirs()),
        || {
            let _ = plugin.next_event(Duration::from_millis(200)).unwrap();
            theirs()
                .contains(&"said at its start".to_owned())
                .then_some(())
        },
    );
    assert_eq!(theirs(), ["failed meanwhile", "said at its start"]);
}
