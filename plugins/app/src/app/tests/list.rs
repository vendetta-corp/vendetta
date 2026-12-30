//! The chat list devices show as given (docs/app-protocol.md, Chat list):
//! carried by the snapshot, sent again only when it changed, and in a batch
//! replacing only an earlier list.
use super::*;

fn lists(state: &State, from: u64) -> Vec<Value> {
    state
        .events_after(&state.epoch, from)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "list")
        .collect()
}

fn rows(list: &Value) -> Vec<(String, String)> {
    list["sections"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|section| section["rows"].as_array().unwrap().clone())
        .map(|row| {
            (
                row["topic"].as_str().unwrap().to_owned(),
                row["band"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn the_list_comes_in_the_snapshot_and_again_only_when_it_changed() {
    let (_directory, hub, mut app) = hub();
    let older = topic(&mut app).thread.unwrap();
    let newer = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    state.flush_list();
    let snapshot = state.snapshot_json();
    assert_eq!(
        snapshot["list"]["sections"][0]["title"], "Chats",
        "{snapshot}"
    );
    let section = &snapshot["list"]["sections"][1];
    assert_eq!(section["title"], "vendetta");
    assert_eq!(section["rows"].as_array().unwrap().len(), 2);

    let keys = [(&older, "conv-old"), (&newer, "conv-new")];
    for (chat, key) in keys {
        state.conversation_keys.insert(chat.clone(), key.into());
    }
    let live = |states: &[(&str, TopicState)]| -> HashMap<String, crate::app::Live> {
        states
            .iter()
            .map(|(key, state)| {
                (
                    (*key).to_owned(),
                    crate::app::Live {
                        state: *state,
                        turn_started_ms: None,
                        permission_mode: None,
                        choice_ms: None,
                        compacting_ms: None,
                        headless: false,
                        running_jobs: 0,
                        team_member: None,
                    },
                )
            })
            .collect()
    };
    state.set_live_states(&live(&[
        ("conv-old", TopicState::Idle),
        ("conv-new", TopicState::Idle),
    ]));
    let start = state.seq;
    // Working, asking, and idling again keep every row where it is.
    state.set_live_states(&live(&[
        ("conv-old", TopicState::Running),
        ("conv-new", TopicState::Question),
    ]));
    state.set_live_states(&live(&[
        ("conv-old", TopicState::Idle),
        ("conv-new", TopicState::Idle),
    ]));
    assert!(lists(&state, start).is_empty());

    // The manual order moves rows; the same order again sends nothing.
    state.set_order(vec!["conv-old".into(), "conv-new".into()]);
    let from = state.seq;
    state.set_order(vec!["conv-new".into(), "conv-old".into()]);
    state.set_order(vec!["conv-new".into(), "conv-old".into()]);
    let sent = lists(&state, from);
    assert_eq!(sent.len(), 1);
    assert_eq!(rows(&sent[0])[0].0, newer);
    let start = state.seq;

    // Exiting crosses into the exited band: the list comes once.
    state.set_live_states(&live(&[
        ("conv-old", TopicState::Exited),
        ("conv-new", TopicState::Idle),
    ]));
    let sent = lists(&state, start);
    assert_eq!(sent.len(), 1);
    assert!(rows(&sent[0]).contains(&(older.clone(), "exited".into())));
    assert_eq!(
        state.snapshot_json()["list"]["sections"],
        sent[0]["sections"]
    );

    // A pin comes before the list it moves.
    let from = state.seq;
    state.set_owner_pins(vendetta_protocol::rpc::teams::Pins {
        agents: vec!["conv-old".into()],
        projects: vec![],
    });
    let kinds: Vec<String> = state
        .events_after(&state.epoch, from)
        .unwrap()
        .iter()
        .map(|event| {
            serde_json::from_str::<Value>(event).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(kinds, ["pinned", "list"]);
    assert_eq!(
        rows(&lists(&state, from)[0])[0],
        (older.clone(), "pinned".into())
    );
}

#[test]
fn projects_without_chats_follow_those_with_chats() {
    let (_directory, hub, mut app) = hub();
    topic(&mut app);
    let mut state = hub.lock();
    let from = state.seq;
    state.set_known_projects(crate::app::list::KnownProjects {
        sandboxes: vec!["garden".into()],
        history: vec!["vendetta".into(), "old".into()],
        files: vec!["declared".into()],
    });
    let titles: Vec<String> = lists(&state, from)[0]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(titles, ["Chats", "vendetta", "garden", "old", "declared"]);
    let ids: Vec<Value> = lists(&state, from)[0]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["id"].clone())
        .collect();
    assert_eq!(ids[2], "project:garden");
    // Read again unchanged: nothing more.
    let again = state.seq;
    let known = state.known_projects();
    state.set_known_projects(known);
    assert!(lists(&state, again).is_empty());
}

/// A person's Chats sandbox is their one Chats row, not a "chats" project too.
#[test]
fn a_persons_chats_sandbox_lists_only_as_chats() {
    let (_directory, hub, mut app) = hub();
    topic(&mut app);
    let mut state = hub.lock();
    let from = state.seq;
    let listed: vendetta_protocol::rpc::people::SandboxProjectList = serde_json::from_value(
        json!({"projects": [{"name": "chats", "chats": true}, {"name": "garden"}], "hosts": []}),
    )
    .unwrap();
    state.set_known_projects(crate::app::list::KnownProjects {
        sandboxes: crate::app::list::KnownProjects::sandboxes_of(listed),
        ..Default::default()
    });
    let titles: Vec<String> = lists(&state, from)[0]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(titles, ["Chats", "vendetta", "garden"]);
}

/// In a batch, a list replaces only an earlier list, in its place, and
/// nothing else replaces a list.
#[test]
fn a_batch_keeps_the_last_list_in_the_first_ones_place() {
    let events: Vec<Arc<String>> = [
        json!({"type": "list", "seq": 1, "sections": [{"id": "g", "title": "a", "rows": []}]}),
        json!({"type": "topic", "seq": 2, "topic": {"id": "t1", "state": "running"}}),
        json!({"type": "pinned", "seq": 3, "agents": ["t1"], "projects": []}),
        json!({"type": "list", "seq": 4, "sections": [{"id": "g", "title": "a",
            "rows": [{"topic": "t1", "depth": 0, "band": "pinned"}]}]}),
        json!({"type": "projects", "seq": 5}),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    assert_eq!(
        batch(&events, 5, &HashMap::new()),
        json!({"type": "events", "seq": 5, "events": [
            {"type": "list", "seq": 1, "sections": [{"id": "g", "title": "a",
                "rows": [{"topic": "t1", "depth": 0, "band": "pinned"}]}]},
            {"type": "topic", "seq": 2, "topic": {"id": "t1", "state": "running"}},
            {"type": "pinned", "seq": 3, "agents": ["t1"], "projects": []},
            {"type": "projects", "seq": 5},
        ]})
    );
}

#[test]
fn ended_chats_are_the_exited_ones_the_list_holds() {
    let (_directory, hub, mut app) = hub();
    let ended = topic(&mut app).thread.unwrap();
    let running = topic(&mut app).thread.unwrap();
    let unbound = topic(&mut app).thread.unwrap();
    // A Chats agent's team member in another project, and that member's own.
    let chats = app.create_group("Chats", "Chats").unwrap();
    let lead = app.create("▶ Chats / lead", Some(&chats)).unwrap();
    let lead = lead.thread.unwrap();
    let group = hub.lock().topic(&ended).unwrap().group.clone();
    let [member, under] = ["member", "under"].map(|name| {
        let name = format!("▶ vendetta / {name}");
        app.create(&name, group.as_deref()).unwrap().thread.unwrap()
    });
    let mut state = hub.lock();
    let managed = |manager: &String| Placement {
        managers: vec![manager.clone()],
        ..Default::default()
    };
    state.set_teams(HashMap::from([
        (member.clone(), managed(&lead)),
        (under.clone(), managed(&member)),
    ]));
    for (chat, key) in [(&member, "conv-member"), (&under, "conv-under")] {
        state.conversation_keys.insert(chat.clone(), key.into());
    }
    for (chat, key) in [(&ended, "conv-ended"), (&running, "conv-running")] {
        state.conversation_keys.insert(chat.clone(), key.into());
    }
    let live = |state| crate::app::Live {
        state,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
        running_jobs: 0,
        team_member: None,
    };
    state.set_live_states(&HashMap::from([
        ("conv-ended".to_owned(), live(TopicState::Exited)),
        ("conv-running".to_owned(), live(TopicState::Running)),
        ("conv-member".to_owned(), live(TopicState::Exited)),
        ("conv-under".to_owned(), live(TopicState::Exited)),
    ]));
    // One that never got a conversation has no key to name it by.
    state.persisted.topics.get_mut(&unbound).unwrap().name = "× vendetta / tests".into();
    let listed = state.ended_chats();
    let mut places: Vec<(&str, &str, &str)> = listed
        .iter()
        .map(|chat| {
            (
                chat.conversation_key.as_str(),
                chat.project.as_str(),
                chat.title.as_str(),
            )
        })
        .collect();
    places.sort_unstable();
    // Each once, in its own project, though Chats nests the team first.
    assert_eq!(
        places,
        [
            ("conv-ended", "vendetta", "tests"),
            ("conv-member", "vendetta", "member"),
            ("conv-under", "vendetta", "under"),
        ]
    );
}
