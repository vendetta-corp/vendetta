//! A person's sidebar from an app file an older build left: Chats keyed by
//! their Chats sandbox's record with a saved name (`chats-2`), two Master
//! chats, and starts in a shared project opened in a group of its own. The
//! list the snapshot carries is what the apps draw; `web/mock/fixtures/
//! person-sidebar.json` holds it for the web's e2e (`UPDATE_WIRE=1`).
use super::*;
use crate::app::{BoundChat, Live};

const CHATS: &str = "g1797110220786000";
const SHARED: &str = "g1797110225718000";
const STRAY: &str = "g1797242753544000";
const OLD_MASTER: &str = "t1797110220787000";
const MASTER: &str = "t1797245149779000";
const STARTS: [&str; 3] = [
    "t1797242753544001",
    "t1797242755877000",
    "t1797242756996000",
];

/// The app file as the person's worker kept it, messages aside.
fn person_file() -> Value {
    let start = |id: &str, created: i64| {
        json!({"id": id, "name": "Agent", "group": STRAY, "created_ms": created, "read": 0,
            "start": {"phase": "failed", "reason": "It did not take input in 90 seconds. The agent has not started yet",
                "since_ms": created + 96_000, "retry": true, "manager": false,
                "choices": {"person": "ana", "project": "atlas-sandbox"}},
            "launch": {"provider": "codex", "project": "atlas-sandbox", "in_flight": false}})
    };
    let mut topics = serde_json::Map::new();
    topics.insert(
        OLD_MASTER.into(),
        json!({"id": OLD_MASTER, "name": "■ Master", "group": CHATS,
        "created_ms": 1_797_110_220_787_i64, "read": 0}),
    );
    topics.insert(
        MASTER.into(),
        json!({"id": MASTER, "name": "■ Master", "group": CHATS,
        "created_ms": 1_797_245_148_460_i64, "read": 0}),
    );
    for (id, created) in
        STARTS
            .iter()
            .zip([1_797_242_753_544_i64, 1_797_242_755_877, 1_797_242_756_996])
    {
        topics.insert((*id).into(), start(id, created));
    }
    json!({
        "groups": {
            CHATS: "local:chats:d2b94d552f7afc78",
            SHARED: crate::shared_project("ana", "atlas-sandbox"),
            STRAY: "atlas-sandbox",
        },
        "group_names": {CHATS: "chats-2"},
        "topics": topics,
        "root_read": 0,
        "last_id": 1_797_245_149_779_000_u64,
    })
}

/// The person's app opened on `file`, as their worker starts it: the router's
/// run arranges Chats first, and the share names its sharer.
fn opened(file: &Value) -> (tempfile::TempDir, Arc<Hub>) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = directory.path().join("app-topics.json");
    fs::write(&path, serde_json::to_vec(file).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    hub.lock().has_master = true;
    let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    Transport::arrange_group(&mut app, CHATS, vendetta_protocol::CHATS, false, true).unwrap();
    let shared = crate::shared_project("ana", "atlas-sandbox");
    hub.lock()
        .received_group(
            &shared,
            wire::SharedFrom {
                by: "Ana".into(),
                state: wire::PeerState::Linked,
            },
        )
        .unwrap();
    (directory, hub)
}

fn master(topic: &str) -> BoundChat {
    BoundChat {
        topic: topic.into(),
        conversation_key: format!("conversation-{topic}"),
        master: true,
        ..Default::default()
    }
}

fn running(state: &mut State, topic: &str) {
    let live = HashMap::from([(
        format!("conversation-{topic}"),
        Live {
            state: TopicState::Idle,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            running_jobs: 0,
            team_member: None,
        },
    )]);
    state.set_live_states(&live);
}

/// Each section by title, with its rows' topics, and the Master above them.
fn drawn(list: &Value) -> (Value, Vec<(String, Vec<String>)>) {
    let sections = list["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| {
            let rows = section["rows"].as_array().unwrap();
            (
                section["title"].as_str().unwrap().to_owned(),
                rows.iter()
                    .map(|row| row["topic"].as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect();
    (list["master"].clone(), sections)
}

/// Its Master, running, above the sections, the one that ran before it in
/// none; Chats as Chats; the starts in the shared project's group, where
/// its agents list; no group of the project's name.
#[test]
fn a_person_s_sidebar_lists_one_master_chats_and_the_shared_project() {
    let (directory, hub) = opened(&person_file());
    let mut state = hub.lock();
    // The older Master ran and was listed, then exited before its first
    // message: the history lists nothing of it.
    state.set_chats(vec![master(OLD_MASTER)]);
    state.set_chats(vec![master(MASTER)]);
    running(&mut state, MASTER);
    state.flush_list();
    let snapshot = state.snapshot_json();
    let (top, sections) = drawn(&snapshot["list"]);
    assert_eq!(top, MASTER, "{snapshot}");
    // Newest first.
    let starts: Vec<String> = STARTS.iter().rev().map(|id| (*id).to_owned()).collect();
    assert_eq!(
        sections,
        [
            (vendetta_protocol::CHATS.to_owned(), Vec::new()),
            ("atlas-sandbox · Ana".to_owned(), starts),
        ],
        "{snapshot}"
    );
    let groups = snapshot["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2, "{snapshot}");
    assert_eq!(groups[0]["name"], vendetta_protocol::CHATS);
    assert_eq!(groups[1]["shared_by"], "Ana");
    // No chat of its own says whether Ana answers: the share does.
    assert_eq!(groups[1]["shared_state"], "linked");
    // The marks and groups are kept: opened again, nothing comes back.
    drop(state);
    let saved: Value =
        serde_json::from_slice(&fs::read(directory.path().join("app-topics.json")).unwrap())
            .unwrap();
    assert_eq!(saved["groups"][CHATS], vendetta_protocol::CHATS);
    assert!(saved["groups"].get(STRAY).is_none(), "{saved}");
    assert!(saved.get("group_names").is_none(), "{saved}");
    assert_eq!(saved["topics"][OLD_MASTER]["master"], true);

    let fixture = json!({
        "groups": snapshot["groups"],
        "topics": snapshot["topics"],
        "list": snapshot["list"],
    });
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../web/mock/fixtures/person-sidebar.json");
    let expected = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
    if std::env::var_os("UPDATE_WIRE").is_some() {
        fs::write(&path, &expected).unwrap();
    } else {
        assert!(
            fs::read_to_string(&path).unwrap_or_default() == expected,
            "{} is stale; run UPDATE_WIRE=1 cargo test -p vendetta-app person_sidebar",
            path.display()
        );
    }
}

/// The file as it is, no Master listed: Chats holds both Master chats, as
/// nothing ever marked them, and nothing else is out of place.
#[test]
fn a_person_s_file_from_before_lists_chats_as_chats() {
    let (_directory, hub) = opened(&person_file());
    let mut state = hub.lock();
    state.set_chats(Vec::new());
    state.flush_list();
    let (top, sections) = drawn(&state.snapshot_json()["list"]);
    assert_eq!(top, Value::Null);
    let titles: Vec<&str> = sections.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(titles, [vendetta_protocol::CHATS, "atlas-sandbox · Ana"]);
    assert_eq!(sections[0].1.len(), 2);
}

/// The owner lists a person's failed starts and deletes them from the
/// worker's side (the service's `starts` and `delete_start`, #530): each
/// leaves the list, the rest stay.
#[test]
fn the_owner_deletes_a_person_s_failed_starts() {
    let (_directory, hub) = opened(&person_file());
    let mut state = hub.lock();
    let listed = state.starts();
    let mut topics: Vec<&str> = listed
        .iter()
        .map(|s| s["topic"].as_str().unwrap())
        .collect();
    topics.sort();
    assert_eq!(topics, STARTS);
    assert!(listed.iter().all(|s| s["phase"] == "failed"));
    state.delete_starting(STARTS[0]).unwrap();
    assert_eq!(state.starts().len(), 2);
    assert!(state.delete_starting(STARTS[0]).is_err(), "gone once");
    assert!(
        state.delete_starting(MASTER).is_err(),
        "a chat with an agent is not a start"
    );
    for topic in &STARTS[1..] {
        state.delete_starting(topic).unwrap();
    }
    state.set_chats(Vec::new());
    state.flush_list();
    let (_, sections) = drawn(&state.snapshot_json()["list"]);
    assert!(
        sections
            .iter()
            .all(|(_, rows)| rows.iter().all(|row| !STARTS.contains(&row.as_str())))
    );
}

/// A received project with no chat yet follows its share: its sharer out of
/// reach, its group says so, and each device hears it.
#[test]
fn a_received_project_with_no_chat_follows_its_share_s_state() {
    let (_directory, hub) = opened(&person_file());
    let shared = crate::shared_project("ana", "atlas-sandbox");
    let mut state = hub.lock();
    let group = |state: &State| {
        let snapshot = state.snapshot_json();
        snapshot["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["shared_by"] == "Ana")
            .cloned()
            .unwrap()
    };
    assert_eq!(group(&state)["shared_state"], "linked");
    state
        .received_group(
            &shared,
            wire::SharedFrom {
                by: "Ana".into(),
                state: wire::PeerState::Unreachable,
            },
        )
        .unwrap();
    assert_eq!(group(&state)["shared_state"], "unreachable");
}
