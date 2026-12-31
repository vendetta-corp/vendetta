//! Tests for a harness that writes its transcripts anew with old records cut short, as omp does to
//! save context, and that begins another conversation in the same process.

use super::*;
use crate::agents::message_log::part;
use vendetta_layers_testing::fixture::Fixture;

struct Omp {
    desk: Desk,
    harness: Served,
}

fn named(session: &str) -> Key {
    ("fixture".into(), session.into())
}

fn message(id: &str, role: &str, stop: &str, content: Value) -> Value {
    json!({"type": "message", "id": id, "timestamp": "2026-12-14T14:00:00.000Z",
        "message": {"role": role, "stopReason": stop, "content": content}})
}

/// A turn whose thinking, words and call are whole.
fn turn(name: &str) -> Vec<Value> {
    let id = |part: &str| format!("{name}-{part}");
    let text = |text: String| json!({"type": "text", "text": text});
    vec![
        message(
            &id("prompt"),
            "user",
            "",
            json!([text(format!("{MARK} do {name}"))]),
        ),
        message(
            &id("step"),
            "assistant",
            "toolUse",
            json!([{"type": "thinking", "thinking": format!("{MARK} think {name}")},
                text(format!("{MARK} on it {name}")),
                {"type": "toolCall", "id": id("tool"), "name": "bash", "arguments": {}}]),
        ),
        json!({"type": "message", "id": id("result"), "timestamp": "2026-12-14T14:00:01.000Z",
            "message": {"role": "toolResult", "toolCallId": id("tool"), "toolName": "bash",
                "isError": false, "content": [text("long".into())]}}),
        message(
            &id("reply"),
            "assistant",
            "stop",
            json!([text(format!("{MARK} done {name}"))]),
        ),
    ]
}

/// The same records as omp leaves them: without their thinking, and with a word for the rest.
fn cut(records: &[Value]) -> Vec<Value> {
    let mut records = records.to_vec();
    for record in &mut records {
        let blocks = record["message"]["content"].as_array_mut().unwrap();
        blocks.retain(|block| block["type"] != "thinking");
        for block in blocks.iter_mut().filter(|block| block["type"] == "text") {
            block["text"] = json!("[cut]");
        }
    }
    records
}

impl Omp {
    fn new(name: &str) -> Self {
        vendetta_layers_testing::serve();
        Self {
            desk: Desk::new(name),
            harness: Served::unguarded(&Fixture),
        }
    }

    fn path(&self, session: &str) -> PathBuf {
        self.desk.folder.path().join(format!("1_{session}.jsonl"))
    }

    /// The whole transcript, under a new inode.
    fn write(&self, session: &str, records: &[Value]) {
        let header = json!({"type": "session", "id": session, "cwd": self.desk.folder.path()});
        let lines = std::iter::once(&header).chain(records);
        let lines: String = lines.map(|line| format!("{line}\n")).collect();
        let staged = self.path(session).with_extension("tmp");
        fs::write(&staged, lines).unwrap();
        fs::rename(staged, self.path(session)).unwrap();
    }

    /// A worker's keeper, just started, that finds these there.
    fn keeper(&self, sessions: &[(&str, bool)]) -> Keeper {
        let mut keeper = self.desk.keeper();
        let target = keeper.targets.remove(&key()).unwrap();
        for (session, live) in sessions {
            let target = Target {
                path: Some(self.path(session)),
                live: *live,
                ..target.clone()
            };
            keeper.targets.insert(named(session), target);
        }
        keeper
    }

    fn read(&self, keeper: &mut Keeper, session: &str) {
        while keeper.read_on(&self.harness, &named(session)).unwrap() {}
    }
}

fn of(keeper: &Keeper, session: &str) -> Vec<Row> {
    let chat = &keeper.chats[&named(session)].id;
    keeper.log().page(chat, None, 1000).unwrap().rows
}

fn texts(rows: &[Row]) -> Vec<(Kind, String)> {
    rows.iter()
        .map(|row| (row.kind, row.text.clone()))
        .collect()
}

#[test]
fn a_record_cut_short_later_stays_whole_in_its_place_and_is_no_difference() {
    let omp = Omp::new("log-cut");
    let _entered = omp.desk.instance.enter();
    let (one, two) = (turn("one"), turn("two"));
    omp.write("s", &one);
    let mut keeper = omp.keeper(&[("s", true)]);
    omp.read(&mut keeper, "s");
    let whole = texts(&of(&keeper, "s"));
    let kinds: Vec<Kind> = whole.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Message,
            Kind::Thinking,
            Kind::Reply,
            Kind::Tool,
            Kind::Reply
        ]
    );

    // Cut, compacted, and gone on with: also for a worker that starts only then.
    let compaction = json!({"type": "compaction", "id": "c", "summary": "short",
        "timestamp": "2026-12-14T14:00:02.000Z"});
    let mut records = cut(&one);
    records.push(compaction);
    records.extend(two.clone());
    omp.write("s", &records);
    for restarted in [false, true] {
        if restarted {
            drop(keeper);
            keeper = omp.keeper(&[("s", true)]);
        }
        omp.read(&mut keeper, "s");
        let now = texts(&of(&keeper, "s"));
        assert_eq!(now[..5], whole);
        assert_eq!(now.len(), 10);
        assert!(now[5].1.ends_with("do two") && now[9].1.ends_with("done two"));
        // The history has the cut words. That is no loss, whoever looks first.
        let (harness, key) = (&omp.harness, named("s"));
        keeper.check(harness, &key).unwrap();
        assert!(found::of(findings::Kind::History).is_empty());
    }

    // A record the log does not have is one.
    let lost = message("lost", "user", "", json!([{"type": "text", "text": MARK}]));
    records.insert(0, lost);
    omp.write("s", &records);
    keeper.cut.clear();
    let stamp = stamp(&omp.path("s")).unwrap();
    keeper.read.insert(named("s"), None, stamp);
    keeper.check(&omp.harness, &named("s")).unwrap();
    assert_eq!(found::of(findings::Kind::History).len(), 1);
}

#[test]
fn a_call_still_gets_its_end_and_any_number_of_senders_their_names() {
    let omp = Omp::new("log-cut-ends");
    let _entered = omp.desk.instance.enter();
    let one = turn("one");
    omp.write("s", &one[..2]);
    let mut keeper = omp.keeper(&[("s", true)]);
    omp.read(&mut keeper, "s");
    let ended = |keeper: &Keeper| {
        let rows = of(keeper, "s");
        let call = rows.iter().find(|row| row.kind == Kind::Tool).unwrap();
        let data: Value = serde_json::from_str(call.data.as_deref().unwrap()).unwrap();
        data["failed"].as_bool()
    };
    assert_eq!(ended(&keeper), None);
    omp.write("s", &cut(&one));
    omp.read(&mut keeper, "s");
    assert_eq!(ended(&keeper), Some(false));

    // More than a sandbox's transcript is looked through for.
    let chat = keeper.chats[&named("s")].id.clone();
    let prompts = (0..40).map(|at| LogRecord {
        source: format!("sent-{at}"),
        part: 0,
        ts_ms: 1_000_000 * at,
        said: LogSaid::Prompt {
            text: format!("words {at}"),
            images: Vec::new(),
            command: false,
            unshown: false,
            given: false,
            name: None,
        },
    });
    let told = part::Told {
        senders: &|_, at_ms| {
            let sender = json!({"kind": "agent", "name": "other"});
            vec![(serde_json::from_value(sender).unwrap(), at_ms)]
        },
        once: true,
        ..part::Told::default()
    };
    part::keep(&mut keeper.log(), &chat, prompts.collect(), &told, None).unwrap();
    let rows = of(&keeper, "s");
    let sent = rows
        .iter()
        .filter(|row| row.sender.as_deref() == Some("agent"));
    assert_eq!(sent.count(), 40);
}

/// After `/new` the process goes on with another conversation: both are chats of their own.
#[test]
fn a_conversation_left_by_new_stays_and_each_deleted_one_stays_deleted() {
    let omp = Omp::new("log-new");
    let _entered = omp.desk.instance.enter();
    omp.write("old", &turn("one"));
    omp.write("new", &turn("two"));
    let both = [("old", false), ("new", true)];
    let mut keeper = omp.keeper(&both);
    for session in ["old", "new"] {
        omp.read(&mut keeper, session);
        assert_eq!(of(&keeper, session).len(), 5);
    }
    let delete = |session: &str| {
        let conversation = vendetta_protocol::conversation_key("", "fixture", 1, "", session);
        forget(&[conversation]).unwrap();
        let mut keeper = omp.keeper(&[("old", false), ("new", false)]);
        keeper.delete_noted().unwrap();
        drop(keeper);
        // Its transcript is still there, and written anew since.
        for (session, name) in [("old", "one"), ("new", "two")] {
            omp.write(session, &cut(&turn(name)));
        }
        let mut keeper = omp.keeper(&[("old", false), ("new", false)]);
        for session in ["old", "new"] {
            omp.read(&mut keeper, session);
        }
        let mut kept: Vec<String> = keeper.chats.keys().map(|(_, id)| id.clone()).collect();
        kept.sort();
        kept
    };
    drop(keeper);
    assert_eq!(delete("new"), ["old"]);
    assert!(delete("old").is_empty());
}
