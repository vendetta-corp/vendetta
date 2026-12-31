//! Tests for reading the copies of sandboxes' transcripts: whatever a sandbox says, what the log
//! has stays.

use super::*;
use crate::agents::message_log::sandboxes::{self as copies, Found, KEEPS_LOG, Took};
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_protocol::rpc::ui::TranscriptBytes;

const EDGE: usize = 1024;

/// A sandbox with one conversation, whose transcript `bytes` is.
struct Inside {
    bytes: Vec<u8>,
    updated_ms: i64,
    live: bool,
    /// Which sandbox of its name.
    made: &'static str,
}

impl Inside {
    fn new(bytes: Vec<u8>) -> Self {
        let mut keeps = KEEPS_LOG.lock().unwrap();
        keeps.insert("claude".into(), true);
        Self {
            bytes,
            updated_ms: 1,
            live: true,
            made: "",
        }
    }

    fn found(&self) -> Found {
        let inner = vendetta_protocol::conversation_key("", "claude", 1, "", SESSION);
        let project = "groceries".to_owned();
        Found::new(
            ("box", self.made),
            &inner,
            project,
            "Ti\ntle",
            self.updated_ms,
            self.live,
        )
        .unwrap()
    }

    /// What it answers when asked from `from` on, `piece` bytes at most.
    fn part(&self, from: u64, piece: usize) -> TranscriptBytes {
        let size = self.bytes.len();
        let from = from as usize;
        let cut = |from: usize, to: usize| {
            STANDARD.encode(&self.bytes[from.min(size)..to.min(size).max(from.min(size))])
        };
        TranscriptBytes {
            size: size as u64,
            created_ms: Some(5),
            head: cut(0, EDGE),
            before: cut(from.saturating_sub(EDGE), from),
            data: cut(from, from + piece),
        }
    }

    /// Its transcript copied to its end, in pieces of `piece`; how many it took.
    fn copied(&self, piece: usize) -> usize {
        let found = self.found();
        copies::changed(&found);
        assert!(copies::is_due(&found));
        for count in 1..100 {
            let asked = copies::ask(&found).unwrap().unwrap();
            let part = self.part(asked.part.from, piece);
            if copies::take(&found, &asked, &part).unwrap() == Took::All {
                assert!(!copies::is_due(&found));
                return count;
            }
        }
        panic!("it never ends");
    }
}

fn lines(records: &[Value]) -> Vec<u8> {
    let lines = records.iter().map(|record| format!("{record}\n"));
    lines.collect::<String>().into_bytes()
}

fn boxed() -> Key {
    let inner = vendetta_protocol::conversation_key("", "claude", 1, "", SESSION);
    let key = vendetta_protocol::sandbox_key("box", &inner).unwrap();
    ("claude".into(), key)
}

/// Reads every copy into the log.
fn read(desk: &Desk, keeper: &mut Keeper) {
    for _ in 0..200 {
        for kept in copies::kept(Some(&boxed())).unwrap() {
            keeper.aim(kept).unwrap();
        }
        let path = |keeper: &Keeper| keeper.targets.get(&boxed()).and_then(|at| at.path.clone());
        let before = path(keeper);
        while keeper.read_on(&desk.claude, &boxed()).unwrap() {}
        if path(keeper) == before {
            return;
        }
    }
    panic!("it never comes to the last copy");
}

fn said_in(keeper: &Keeper, key: &Key) -> Vec<Row> {
    let chat = &keeper.chats[key].id;
    keeper.log().page(chat, None, 1000).unwrap().rows
}

/// Every file under `folder`.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).unwrap().flatten();
    let files = entries.flat_map(|entry| match entry.path() {
        path if path.is_dir() => files_in(&path),
        path => vec![path],
    });
    files.collect()
}

#[test]
fn a_sandboxes_chat_is_copied_in_parts_and_apart_from_one_here_of_the_same_id() {
    let desk = Desk::new("log-sandbox");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("here"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let here = rows(&keeper);

    let mut inside = Inside::new(lines(&desk.turn("inside")));
    assert!(inside.copied(300) > 3);
    read(&desk, &mut keeper);
    let first = said_in(&keeper, &boxed());
    assert_eq!(kinds(&first), TURN);
    assert_eq!(first[0].text, format!("{MARK} do inside"));
    let chat = &keeper.chats[&boxed()];
    assert_eq!(chat.title.as_deref(), Some("Title"));
    assert_eq!(chat.project.as_deref(), Some("groceries"));
    assert_eq!(chat.created_ms, 5);

    // Only what is new is asked for, and one part brings it.
    inside.bytes.extend(lines(&desk.turn("more")));
    assert_eq!(inside.copied(1 << 18), 1);
    read(&desk, &mut keeper);
    let both = said_in(&keeper, &boxed());
    assert_eq!(both[..4], first[..]);
    assert_eq!(kinds(&both[4..]), TURN);
    assert_eq!(rows(&keeper), here);
    // Its one copy is, byte for byte, what the sandbox has.
    let sent = copies::session_files(&boxed()).unwrap().files;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].name, format!("sandboxes/box/1/{SESSION}.jsonl"));
    assert_eq!(fs::read(&sent[0].path).unwrap(), inside.bytes);
}

#[test]
fn a_sandbox_that_rewrites_its_transcript_changes_no_old_row() {
    let desk = Desk::new("log-sandbox-rewrite");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let mut open = desk.turn("one");
    // Its tool has not ended yet, and a line is only begun.
    let result = open.remove(3);
    let mut inside = Inside::new([lines(&open), b"{\"type\":".to_vec()].concat());
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    let first = said_in(&keeper, &boxed());
    assert_eq!(kinds(&first), TURN);
    let old = fs::read(
        copies::session_files(&boxed()).unwrap().files[0]
            .path
            .clone(),
    )
    .unwrap();

    // Rewritten: other words under the same ids, then the call's end, and something new.
    let mut forged = desk.turn("one");
    forged[0]["message"]["content"] = json!("forged words");
    forged[4]["message"]["content"][0]["text"] = json!("forged reply");
    forged[3] = result;
    forged.extend(desk.turn("two"));
    inside.bytes = lines(&forged);
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    let after = said_in(&keeper, &boxed());
    assert_eq!(kinds(&after[4..]), TURN, "what is new comes after");
    for (row, was) in after.iter().zip(&first) {
        assert_eq!((row.key, row.n, &row.text), (was.key, was.n, &was.text));
        if row.kind == Kind::Tool {
            let data: Value = serde_json::from_str(row.data.as_deref().unwrap()).unwrap();
            assert_eq!(data["failed"], true, "a call gets its end");
        } else {
            assert_eq!(row, was);
        }
    }
    let files = copies::session_files(&boxed()).unwrap().files;
    assert_eq!(files.len(), 2);
    // The first copy stays as it was, without the line that was only begun.
    assert!(old.starts_with(&fs::read(&files[0].path).unwrap()));

    // An end once given stays, also when an old record is only appended again.
    let mut ended = desk.turn("one");
    ended[3]["message"]["content"][0]["is_error"] = json!(false);
    ended[0]["message"]["content"] = json!("forged again");
    inside.bytes.extend(lines(&ended));
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    assert_eq!(said_in(&keeper, &boxed()), after);

    // Cut short, and gone: no row goes with it.
    inside.bytes = lines(&desk.turn("three")[..1]);
    inside.copied(1 << 18);
    inside.bytes.clear();
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    let last = said_in(&keeper, &boxed());
    assert_eq!(last[..8], after[..]);
    assert_eq!(last.len(), 9);
    // The next worker reads none of it again.
    drop(keeper);
    let mut keeper = desk.keeper();
    read(&desk, &mut keeper);
    assert_eq!(said_in(&keeper, &boxed()), last);
}

#[test]
fn a_deleted_chat_of_a_sandbox_leaves_no_copy_and_comes_back_only_once_it_runs_again() {
    let desk = Desk::new("log-sandbox-delete");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let mut inside = Inside::new(lines(&desk.turn("one")));
    inside.live = false;
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    assert!(keeps_copy());

    forget(&[boxed().1]).unwrap();
    assert!(!keeps_copy());
    keeper.delete_noted().unwrap();
    assert!(!keeper.chats.contains_key(&boxed()));
    let words = |path: &PathBuf| {
        let bytes = fs::read(path).unwrap();
        bytes
            .windows(MARK.len())
            .any(|part| part == MARK.as_bytes())
    };
    assert!(!files_in(&directory()).iter().any(words));
    // Its sandbox still lists it.
    copies::changed(&inside.found());
    assert!(!copies::is_due(&inside.found()));
    inside.live = true;
    assert!(!copies::is_due(&inside.found()), "it was said before");
    let deleted = chrono::Utc::now().timestamp_millis();
    while inside.updated_ms <= deleted {
        std::thread::yield_now();
        inside.updated_ms = chrono::Utc::now().timestamp_millis();
    }
    assert!(copies::is_due(&inside.found()));
}

/// Once its sandbox is removed with all it had, another of that name adds nothing to its chat,
/// though it names the same conversation, runs, and goes on from the very same words.
#[test]
fn a_new_sandbox_of_a_removed_ones_name_adds_nothing_to_its_chats() {
    let desk = Desk::new("log-sandbox-again");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let mut inside = Inside::new(lines(&desk.turn("one")));
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    let (rows, files) = (said_in(&keeper, &boxed()), files_in(&directory()));
    let asked = copies::ask(&inside.found()).unwrap().unwrap();

    let first = inside.bytes.clone();
    for (made, start) in [("2", first.clone()), ("2", Vec::new()), ("3", first)] {
        inside.made = made;
        inside.updated_ms += 1;
        inside.bytes = start;
        inside.bytes.extend(lines(&desk.turn("two")));
        let found = inside.found();
        copies::changed(&found);
        assert!(!copies::is_due(&found));
        assert!(copies::ask(&found).unwrap().is_none());
        read(&desk, &mut keeper);
        assert_eq!(said_in(&keeper, &boxed()), rows);
        assert_eq!(files_in(&directory()), files);
    }
    // The first one's own goes on.
    inside.made = "";
    let part = inside.part(asked.part.from, 1 << 18);
    assert_eq!(
        copies::take(&inside.found(), &asked, &part).unwrap(),
        Took::All
    );
    read(&desk, &mut keeper);
    assert!(said_in(&keeper, &boxed()).len() > rows.len());

    // Deleted here, nothing of the old one is left to add to.
    forget(&[boxed().1]).unwrap();
    keeper.delete_noted().unwrap();
    inside.made = "2";
    let deleted = chrono::Utc::now().timestamp_millis();
    while inside.updated_ms <= deleted {
        std::thread::yield_now();
        inside.updated_ms = chrono::Utc::now().timestamp_millis();
    }
    assert!(inside.copied(1 << 18) > 0);
}

#[test]
fn what_a_sandbox_says_that_cannot_be_read_is_nothing_missing_here() {
    let desk = Desk::new("log-sandbox-checked");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    Inside::new(lines(&desk.turn("one"))).copied(1 << 18);
    keeper
        .aim(copies::kept(Some(&boxed())).unwrap().remove(0))
        .unwrap();
    constant::look(&mut keeper, Instant::now());
    let not_kept = findings::Kind::NotKept;
    let known = constant::found(|found| (found.of(not_kept), found.missed_of(not_kept)));
    assert!(known.0.is_empty() && known.1.is_empty());
}

#[test]
fn a_part_on_its_way_when_its_chat_is_deleted_brings_nothing_back() {
    let desk = Desk::new("log-sandbox-late");
    let _entered = desk.instance.enter();
    let mut inside = Inside::new(lines(&desk.turn("one")));
    inside.live = false;
    let found = inside.found();
    let asked = copies::ask(&found).unwrap().unwrap();
    fs::create_dir_all(directory()).unwrap();
    forget(&[boxed().1]).unwrap();
    copies::take(&found, &asked, &inside.part(0, 1 << 18)).unwrap();
    assert!(!keeps_copy());
    // Nor one asked for by a listing from before.
    assert!(copies::ask(&found).unwrap().is_none());
    assert!(!copies::is_due(&found));
}

#[test]
fn a_line_of_very_many_blocks_never_keeps_the_log_from_others_for_long() {
    let desk = Desk::new("log-sandbox-long");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let blocks = vec![json!({"type": "thinking", "thinking": "x"}); 470_000];
    let line = desk.record("long", "assistant", "end_turn", json!(blocks));
    let mut records = desk.turn("one");
    records.push(line);
    let inside = Inside::new(lines(&records));
    assert!(inside.bytes.len() > 16_000_000);
    inside.copied(1 << 18);
    let log = Arc::downgrade(&keeper.log);
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waits = {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut longest = Duration::ZERO;
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                let Some(log) = log.upgrade() else { break };
                let began = Instant::now();
                drop(copier::lock(&log));
                longest = longest.max(began.elapsed());
                // sleep-ok: it asks for the log now and then, as the copier does.
                std::thread::sleep(Duration::from_millis(1));
            }
            longest
        })
    };
    read(&desk, &mut keeper);
    done.store(true, std::sync::atomic::Ordering::Release);
    let longest = waits.join().unwrap();

    assert!(longest < Duration::from_secs(5), "{longest:?}");
    let chat = &keeper.chats[&boxed()].id;
    let last = keeper.log().page(chat, None, 1).unwrap().rows[0].n;
    assert!(last > Some(470_000), "{last:?}");
}

fn keeps_copy() -> bool {
    !copies::kept(Some(&boxed())).unwrap().is_empty()
}

#[test]
fn what_a_sandbox_answers_names_no_path_and_is_bounded() {
    let desk = Desk::new("log-sandbox-bounds");
    let _entered = desk.instance.enter();
    let inside = Inside::new(lines(&desk.turn("one")));
    let long = "a".repeat(129);
    for session in [
        "../../x",
        "/etc/passwd",
        ".",
        "..",
        "a/b",
        "a.b",
        "-x",
        "é",
        &long,
    ] {
        let inner = vendetta_protocol::conversation_key("", "claude", 1, "", session);
        let found = Found::new(("box", ""), &inner, String::new(), "", 1, true);
        assert!(found.is_none(), "{session}");
    }
    let found = inside.found();
    let asked = copies::ask(&found).unwrap().unwrap();
    let good = inside.part(0, 1 << 18);
    let long = STANDARD.encode(vec![b'x'; vendetta_message_log::PIECE + 1]);
    for part in [
        TranscriptBytes {
            data: long.clone(),
            ..good.clone()
        },
        TranscriptBytes {
            data: "?".into(),
            ..good.clone()
        },
        TranscriptBytes {
            head: long.clone(),
            ..good.clone()
        },
        TranscriptBytes {
            before: long,
            ..good.clone()
        },
    ] {
        assert!(copies::take(&found, &asked, &part).is_err());
    }
    assert!(!keeps_copy());
    // Whatever size it says, it is copied only as far as it answers.
    let boast = TranscriptBytes {
        size: u64::MAX,
        data: String::new(),
        ..good
    };
    assert_eq!(copies::take(&found, &asked, &boast).unwrap(), Took::All);
    // One always written anew ends after so many copies.
    let mut inside = inside;
    let mut full = false;
    for turn in 0..200 {
        inside.bytes = lines(&desk.turn(&format!("turn-{turn}")));
        let found = inside.found();
        copies::changed(&found);
        if !copies::is_due(&found) {
            full = true;
            break;
        }
        while let Some(asked) = copies::ask(&found).unwrap() {
            let part = inside.part(asked.part.from, 1 << 18);
            if copies::take(&found, &asked, &part).unwrap() == Took::All {
                break;
            }
        }
    }
    assert!(full);
    assert_eq!(copies::session_files(&boxed()).unwrap().files.len(), 100);
}

#[test]
fn a_chat_over_a_bound_says_up_to_where_it_is_saved_until_it_goes_on() {
    let desk = Desk::new("log-sandbox-limit");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let mut inside = Inside::new(lines(&desk.turn("0")));
    inside.copied(1 << 18);
    for turn in 1..=100 {
        inside.bytes = lines(&desk.turn(&turn.to_string()));
        let found = inside.found();
        copies::changed(&found);
        while let Some(asked) = copies::ask(&found).unwrap() {
            let part = inside.part(asked.part.from, 1 << 18);
            if copies::take(&found, &asked, &part).unwrap() == Took::All {
                break;
            }
        }
    }
    // Copies written at once have one time, and here one length.
    let at = std::time::SystemTime::now();
    for file in copies::session_files(&boxed()).unwrap().files {
        let file = fs::File::options().append(true).open(file.path).unwrap();
        file.set_modified(at).unwrap();
    }
    read(&desk, &mut keeper);
    // Nothing new brings it here: the next look at the copies does.
    read(&desk, &mut keeper);
    let what = |row: &Row| {
        let data = row.data.as_deref().unwrap_or("{}");
        let data: Value = serde_json::from_str(data).unwrap();
        data["what"].as_str().map(str::to_owned)
    };
    let rows = said_in(&keeper, &boxed());
    let (last, said) = rows.split_last().unwrap();
    assert_eq!(what(last).as_deref(), Some("saved_up_to"));
    assert_eq!(last.at_ms, said.last().unwrap().at_ms);
    assert!(said.iter().all(|row| what(row).is_none()));
    read(&desk, &mut keeper);
    assert_eq!(said_in(&keeper, &boxed()), rows, "once");

    // There is room again.
    let files = copies::session_files(&boxed()).unwrap().files;
    let newest = files.last().unwrap().path.parent().unwrap().to_owned();
    fs::remove_dir_all(newest).unwrap();
    *copies::STORE.lock().unwrap() = None;
    inside.copied(1 << 18);
    read(&desk, &mut keeper);
    read(&desk, &mut keeper);
    let rows = said_in(&keeper, &boxed());
    let notices: Vec<_> = rows.iter().filter_map(what).collect();
    assert_eq!(notices, ["saved_on"]);
}

#[test]
fn in_the_sandbox_a_part_is_read_at_any_place_and_none_of_what_is_not_there() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("transcript");
    let bytes: Vec<u8> = (0..300 * 1024_u32).map(|at| at as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let read = |from: u64| copies::read(&fs::File::open(&path).unwrap(), from).unwrap();
    let is = |text: &str, from: usize, to: usize| {
        assert_eq!(STANDARD.decode(text).unwrap(), bytes[from..to]);
    };
    let first = read(0);
    assert_eq!(first.size, bytes.len() as u64);
    is(&first.head, 0, EDGE);
    assert_eq!(first.before, "");
    is(&first.data, 0, 256 * 1024);
    let next = read(256 * 1024);
    is(&next.before, 255 * 1024, 256 * 1024);
    is(&next.data, 256 * 1024, bytes.len());
    is(&read(10).before, 0, 10);
    let past = read(u64::MAX);
    assert_eq!((past.before.as_str(), past.data.as_str()), ("", ""));
}

/// Else the owner's own turn, not copied yet, passes for the group's before it and alerts nobody.
#[test]
fn a_member_in_a_sandbox_is_quiet_only_once_the_copy_has_the_turn_that_ended() {
    use crate::agents::group_members::{self, Membership};
    use crate::agents::message_log::turns::was_quiet;
    use vendetta_protocol::{group_prompt, rpc::groups::Place};
    let desk = Desk::new("sandbox-quiet");
    let _entered = desk.instance.enter();
    (desk.instance).set_var("VENDETTA_TEST_GROUP_QUIET_READS_MS", "0");
    let mut keeper = desk.keeper();
    inbox::opened(&keeper.log);
    let at = |second: i64| format!("2026-12-31T10:00:{second:02}.000Z");
    let ms = |second: i64| {
        let at = chrono::DateTime::parse_from_rfc3339(&at(second)).unwrap();
        at.timestamp_millis()
    };
    let record = |id: &str, role: &str, text: &str, second: i64| {
        let said = json!([{"type": "text", "text": text}]);
        let mut record = desk.record(id, role, "end_turn", said);
        record["timestamp"] = at(second).into();
        record
    };
    let prompt = group_prompt::write(&group_prompt::Prompt {
        harness: "claude".into(),
        turn: "7c1f09ab52e6d344".into(),
        members: vec!["Api".into()],
        ..group_prompt::Prompt::default()
    });
    let mut records = vec![
        record("u1", "user", &prompt, 1),
        record("a1", "assistant", "To the group", 2),
    ];
    let mut inside = Inside::new(lines(&records));
    inside.updated_ms = ms(3);
    inside.copied(1 << 20);
    read(&desk, &mut keeper);
    let (harness, session) = boxed();
    let key = vendetta_protocol::logged_key(&harness, &session);
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: key.clone(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    assert!(was_quiet(&key, ms(3)));

    // The owner's own turn ended, and its copy comes behind.
    records.push(record("u2", "user", "Mine", 11));
    records.push(record("a2", "assistant", "To the owner", 12));
    assert!(!was_quiet(&key, ms(13)));
    assert!(was_quiet(&key, ms(3)), "the turn before stays quiet");
    inside.bytes = lines(&records);
    inside.updated_ms = ms(13);
    inside.copied(1 << 20);
    read(&desk, &mut keeper);
    assert!(!was_quiet(&key, ms(13)));
}
