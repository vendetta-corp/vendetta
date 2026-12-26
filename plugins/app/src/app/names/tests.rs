//! The repair on made-up chats, in the shapes and numbers the owner's were
//! found in on 2026-12-26.
use super::*;
use serde_json::json;
use std::path::PathBuf;
use vendetta_protocol::{reference::place_hash, serialized_key, worker_key};

const ARCH: &str = "aaaaaaaaaaaaaaaa";
const MINI: &str = "bbbbbbbbbbbbbbbb";
const LEFT: &str = "cccccccccccccccc";

fn worker(id: &str) -> wire::TopicWorker {
    let name = match id {
        ARCH => "one",
        MINI => "two",
        _ => "left",
    };
    wire::TopicWorker {
        id: id.into(),
        name: name.into(),
    }
}

fn enrolled() -> Option<Vec<wire::TopicWorker>> {
    Some(vec![worker(ARCH), worker(MINI)])
}

struct Saved {
    folder: PathBuf,
    _scratch: tempfile::TempDir,
    router: Vec<Value>,
    held: Vec<Value>,
    app: serde_json::Map<String, Value>,
}

/// What the router and the app hold of chat `n`, whose agent is on `at`.
struct Chat<'a> {
    n: u64,
    at: &'a str,
    /// The app was relayed to `at` as it was bound: by plain keys.
    plain: bool,
    /// The worker the router recorded with plain keys.
    recorded: Option<&'a str>,
    label: Option<&'a str>,
}

fn keys(n: u64) -> (String, String) {
    (
        serialized_key("conversation", &["claude", &format!("s{n}")]),
        serialized_key("process", &["boot", "claude", &(n + 1).to_string(), "11"]),
    )
}

fn thread(n: u64) -> String {
    format!("t{}", 1_000_000 + n)
}

impl Saved {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        // A Mac's temporary folder is behind a link, which no state may be.
        let folder = scratch.path().canonicalize().unwrap();
        vendetta_protocol_rt::private_state_directory(&folder).unwrap();
        Self {
            folder,
            _scratch: scratch,
            router: Vec::new(),
            held: Vec::new(),
            app: Default::default(),
        }
    }

    fn router_chat(&mut self, chat: &Chat, deleted: bool) {
        let (conversation, process) = keys(chat.n);
        let key = |own: &str| match chat.plain {
            true => own.to_owned(),
            false => worker_key(chat.at, own).unwrap(),
        };
        let mut topic = json!({
            "provider": "claude", "conversation_key": key(&conversation),
            "process_key": key(&process), "session_known": true,
            "destination": {"channel": "owner", "thread": thread(chat.n), "group": "g1"},
            "name": format!("Chat {}", chat.n), "closed": deleted, "deleted": deleted,
            "state": null, "cursor": null, "supported": null, "pending": null,
        });
        if let Some(worker) = chat.recorded {
            topic["worker"] = worker.into();
        }
        self.router.push(topic);
    }

    /// A bound chat, its shared name as if on `MINI` when plain, as the app read it.
    fn chat(&mut self, chat: &Chat) -> &mut Value {
        self.router_chat(chat, false);
        let own = keys(chat.n).0;
        let fleet_key = match chat.plain {
            true => place_hash(&own, Some(MINI)),
            false => place_hash(&worker_key(chat.at, &own).unwrap(), None),
        };
        let meta = self.app_chat(chat.n);
        meta["fleet_key"] = fleet_key.into();
        if let Some(label) = chat.label {
            meta["worker"] = serde_json::to_value(worker(label)).unwrap();
        }
        meta
    }

    fn app_chat(&mut self, n: u64) -> &mut Value {
        let id = thread(n);
        let meta = json!({"id": id, "name": format!("Chat {n}"), "created_ms": 1000 + n});
        self.app.entry(id).or_insert(meta)
    }

    fn write(&self) {
        let state = json!({
            "version": 1, "platform": "app", "account": ACCOUNT, "owner": OWNER,
            "offset": 100, "update": null, "notices": [],
            "projects": [{"project": "p", "name": "p", "id": "g1"}],
            "topics": self.router, "held_inputs": self.held,
        });
        let app = json!({"groups": {"g1": "p"}, "topics": self.app, "last_id": 900_000,
            "page_chats": self.app.get("t2000900").map(|_| json!({"page": "plan", "topic": "t2000900"}))
                .into_iter().collect::<Vec<_>>()});
        for (file, value) in [
            ("messaging-app-native-owner.json", state),
            (TOPICS_FILE, app),
        ] {
            let raw = serde_json::to_vec(&value).unwrap();
            vendetta_protocol_rt::write_private(&self.folder.join(file), &raw).unwrap();
        }
    }

    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(&self.folder)
            .unwrap()
            .map(|file| file.unwrap())
            .filter(|file| file.file_type().unwrap().is_file())
            .map(|file| {
                let name = file.file_name().to_string_lossy().into_owned();
                (name, std::fs::read(file.path()).unwrap())
            })
            .collect()
    }

    fn bound(&self) -> HashMap<String, String> {
        let path = self.folder.join("messaging-app-native-owner.json");
        let names = Names::open(&path).unwrap().unwrap();
        let bound = names.bound().into_iter();
        bound.map(|chat| (chat.thread, chat.conversation)).collect()
    }

    fn chats(&self) -> BTreeMap<String, TopicMeta> {
        read_persisted(&self.folder).unwrap().topics
    }
}

fn nobody(_: &[String]) -> Holders {
    HashMap::new()
}

/// 804 bound chats: 757 with a shared name computed for the wrong worker, 53
/// labelled with it, 2 of a worker that left, 227 read; the doubled chat; 22
/// deleted ones never bound. Nothing is lost, and a second start writes nothing.
#[test]
fn every_chat_names_its_worker_and_none_is_lost() {
    let mut saved = Saved::new();
    for n in 0..804 {
        let plain = n < 757;
        let at = match n {
            0..757 => ARCH,
            757..759 => LEFT,
            _ => MINI,
        };
        let label = if n < 53 || at == MINI { MINI } else { ARCH };
        let meta = saved.chat(&Chat {
            n,
            at,
            plain,
            recorded: plain.then_some(at),
            label: Some(label),
        });
        if n % 4 == 0 || n < 35 {
            meta["read"] = (100 + n).into();
            meta["unread"] = json!([200_000 + n, 300_000 + n]);
            meta["pins"] = json!(["plan"]);
            meta["muted"] = true.into();
        }
    }
    // Deleted ones, of the router's and never bound.
    for n in 804..830 {
        saved.router_chat(
            &Chat {
                n,
                at: ARCH,
                plain: true,
                recorded: Some(ARCH),
                label: None,
            },
            true,
        );
        saved.app_chat(n)["deleted"] = true.into();
    }
    for n in 1_000_100..1_000_122 {
        let meta = saved.app_chat(n);
        meta["deleted"] = true.into();
        meta["launch"] = json!({"provider": "claude", "project": "p"});
    }
    // The doubled chat: opened by Create, its agent bound to chat 300.
    let (conversation, process) = keys(300);
    let doubled = saved.app_chat(1_000_900);
    doubled["launch"] = json!({"provider": "claude", "project": "p",
        "conversation_key": conversation, "process_key": process});
    doubled["pins"] = json!(["notes"]);
    doubled["unread"] = json!([50]);
    doubled["created_ms"] = 5.into();
    saved.app.get_mut(&thread(301)).unwrap()["place"] =
        json!({"manager": false, "managers": ["t2000900"], "team_updates": null});
    // What waits for the agent of chat 3.
    saved
        .held
        .push(json!({"conversation_key": keys(3).0, "sequences": [7],
        "destination": {"channel": "owner", "thread": thread(3), "group": "g1"},
        "recovery_notified": false}));
    saved.write();
    let (files, before) = (saved.files(), saved.chats());

    repair_with(&saved.folder, enrolled(), &mut nobody).unwrap();

    let (bound, chats) = (saved.bound(), saved.chats());
    assert_eq!(bound.len(), 830);
    assert_eq!(chats.len(), before.len());
    let gone: Vec<&String> = chats
        .values()
        .filter(|meta| meta.deleted && !before[&meta.id].deleted)
        .map(|meta| &meta.id)
        .collect();
    assert_eq!(gone, ["t2000900"]);
    for n in 0..804 {
        let (id, own) = (thread(n), keys(n).0);
        let at = match n {
            0..757 => ARCH,
            757..759 => LEFT,
            _ => MINI,
        };
        let key = worker_key(at, &own).unwrap();
        assert_eq!(bound[&id], key);
        let (is, was) = (&chats[&id], &before[&id]);
        assert_eq!(
            is.fleet_key.as_deref(),
            Some(place_hash(&key, None).as_str())
        );
        // One that left is named by nobody now: not as another.
        assert_eq!(is.worker, (at != LEFT).then(|| worker(at)), "{n}");
        // The rest of it is as it was.
        if n != 300 {
            let rest = |meta: &TopicMeta| TopicMeta {
                fleet_key: None,
                worker: None,
                place: None,
                ..meta.clone()
            };
            assert_eq!(rest(is), rest(was), "{n}");
        }
    }
    // The doubled one gave all it had, and what named it names the other.
    let (kept, was) = (&chats[&thread(300)], &before[&thread(300)]);
    assert_eq!(kept.pins, ["plan", "notes"]);
    assert_eq!(kept.unread, [&[50][..], &was.unread].concat());
    assert_eq!((kept.read, kept.created_ms), (49, 5));
    assert_eq!(
        chats[&thread(301)].place.as_ref().unwrap().managers,
        [thread(300)]
    );
    let persisted = read_persisted(&saved.folder).unwrap();
    assert_eq!(persisted.page_chats[0].topic, Some(thread(300)));
    let now = saved.files();
    let router: Value = serde_json::from_slice(&now["messaging-app-native-owner.json"]).unwrap();
    assert_eq!(
        router["held_inputs"][0]["conversation_key"],
        bound[&thread(3)]
    );
    assert!(!String::from_utf8_lossy(&now[TOPICS_FILE]).contains("\"vendetta:conversation"));

    // The files as they were are kept, and a second start changes nothing.
    for (file, raw) in &files {
        assert_eq!(now[&format!("{file}{COPY}")], *raw, "{file}");
    }
    repair_with(&saved.folder, enrolled(), &mut nobody).unwrap();
    assert_eq!(saved.files(), now);
    // Nor one while no worker can be reached.
    repair_with(&saved.folder, None, &mut nobody).unwrap();
    assert_eq!(saved.files(), now);
}

#[test]
fn a_chat_that_names_no_worker_is_asked_after_and_left_as_it_is_when_unsure() {
    let mut saved = Saved::new();
    for (n, at, plain, recorded) in [
        (0, ARCH, true, None),
        (1, ARCH, true, None),
        (2, ARCH, true, None),
        (3, ARCH, true, Some(LEFT)),
        (4, LEFT, false, None),
    ] {
        saved.chat(&Chat {
            n,
            at,
            plain,
            recorded,
            label: Some(MINI),
        });
    }
    saved.write();
    let before = saved.chats();
    let files = saved.files();
    // Not known which workers there are: nothing is touched, and it is tried again.
    assert!(repair_with(&saved.folder, None, &mut nobody).is_err());
    assert_eq!(saved.files(), files);

    let mut asked = Vec::new();
    repair_with(&saved.folder, enrolled(), &mut |keys: &[String]| {
        asked = keys.to_vec();
        [
            (0, vec![ARCH]),
            (1, vec![ARCH, MINI]),
            (3, vec![MINI]),
            (4, vec![ARCH, LEFT]),
        ]
        .into_iter()
        .map(|(n, at)| (keys_of(n), at.into_iter().map(str::to_owned).collect()))
        .collect()
    })
    .unwrap();
    assert_eq!(asked.len(), 5);
    let (bound, chats) = (saved.bound(), saved.chats());
    let key = |n: u64| bound[&thread(n)].as_str();
    assert_eq!(key(0), worker_key(ARCH, &keys_of(0)).unwrap());
    // Two have it, or none: as it was.
    for n in [1, 2] {
        assert_eq!(key(n), keys_of(n));
        assert_eq!(chats[&thread(n)], before[&thread(n)]);
    }
    // One whose worker left goes on where its conversation is now.
    assert_eq!(key(3), worker_key(MINI, &keys_of(3)).unwrap());
    assert_eq!(key(4), worker_key(ARCH, &keys_of(4)).unwrap());
    assert_eq!(chats[&thread(4)].worker, Some(worker(ARCH)));
}

/// The chat is `ARCH`'s, which is off as the app starts, and `MINI` has a copy
/// of the conversation: it is no one's until `ARCH` answers too.
#[test]
fn a_copy_elsewhere_never_takes_a_chat_while_a_worker_is_off() {
    let mut saved = Saved::new();
    saved.chat(&Chat {
        n: 0,
        at: ARCH,
        plain: true,
        recorded: None,
        label: Some(MINI),
    });
    saved.write();
    let files = saved.files();
    let on = |worker: &str| json!({"conversation_key": worker_key(worker, &keys_of(0)).unwrap()});
    let copy = json!({"entries": [on(MINI)], "incomplete": true});
    let start = |history: Result<Value, &'static str>, agents: Result<Value, &'static str>| {
        repair_with(&saved.folder, enrolled(), &mut |keys: &[String]| {
            let mut ask = |method: &str, _: Value| match method {
                "list_agents" => agents.clone().map_err(anyhow::Error::msg),
                _ => history.clone().map_err(anyhow::Error::msg),
            };
            holders(&mut ask, keys).unwrap_or_default()
        })
        .unwrap();
    };
    let nobody = json!({"agents": []});
    start(Ok(copy.clone()), Ok(nobody.clone()));
    start(
        Err("worker_unreachable: one"),
        Ok(json!({"agents": [on(MINI)]})),
    );
    start(Ok(json!({"entries": [on(MINI)]})), Err("Timed out"));
    assert_eq!(saved.files(), files, "nothing is written");
    // Back, ARCH says it runs there; the copy went with its machine's cleanup.
    start(Ok(json!({"entries": [on(ARCH)]})), Ok(nobody));
    assert_eq!(
        saved.bound()[&thread(0)],
        worker_key(ARCH, &keys_of(0)).unwrap()
    );
    assert_eq!(saved.chats()[&thread(0)].worker, Some(worker(ARCH)));
}

/// A start its agent was not yet tied to as the app stopped, saved with plain
/// keys: its launch names the computer the agent runs on.
#[test]
fn a_launch_without_a_chat_gets_its_computer() {
    let mut saved = Saved::new();
    let (conversation, process) = keys(0);
    let meta = saved.app_chat(0);
    meta["chat"] = "0b1f".into();
    meta["launch"] = json!({"provider": "claude",
        "conversation_key": conversation, "process_key": process});
    saved.write();
    repair_with(&saved.folder, enrolled(), &mut |asked: &[String]| {
        assert_eq!(asked, [keys_of(0)]);
        let on = HashSet::from([ARCH.to_owned()]);
        [(conversation.clone(), on.clone()), (process.clone(), on)].into()
    })
    .unwrap();
    let launch = saved.chats()[&thread(0)].launch.clone().unwrap();
    assert_eq!(launch.conversation_key, worker_key(ARCH, &conversation));
    assert_eq!(launch.process_key, worker_key(ARCH, &process));
}

/// While the app runs: the held chat's pins and unread messages go into its
/// conversation's other chat, and every device drops it.
#[test]
fn a_chat_joined_while_the_app_runs_leaves_what_it_had() {
    let mut saved = Saved::new();
    for n in [0, 1] {
        let meta = saved.chat(&Chat {
            n,
            at: ARCH,
            plain: n == 0,
            recorded: None,
            label: Some(ARCH),
        });
        if n == 0 {
            meta["pins"] = json!(["plan"]);
            meta["unread"] = json!([200_000]);
        }
    }
    saved.write();
    let hub = super::super::Hub::open(saved.folder.clone()).unwrap();
    let mut state = hub.lock();
    let (conversation, process) = keys(1);
    let bound = Bound {
        thread: thread(1),
        conversation: worker_key(ARCH, &conversation).unwrap(),
        process: worker_key(ARCH, &process).unwrap(),
        deleted: false,
    };
    let joined = Joined {
        gone: thread(0),
        into: thread(1),
    };
    let seq = state.seq;
    state.chats_named(&[bound], vec![joined]).unwrap();
    assert!(state.topic(&thread(0)).is_none());
    let kept = state.topic(&thread(1)).unwrap();
    assert_eq!(
        (kept.pins.clone(), kept.unread.clone()),
        (vec!["plan".into()], vec![200_000])
    );
    assert!(state.seq > seq + 1, "both chats' events went");
}

fn keys_of(n: u64) -> String {
    keys(n).0
}
