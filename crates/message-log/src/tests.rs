//! The log's behaviour, call by call. `tests/kill.rs` kills it.

use super::*;
use std::fs::metadata;

pub(crate) const SMALL: Room = Room {
    accept: 0,
    delete: 0,
};
/// Stands for what somebody wrote; it must turn up nowhere but in the rows.
pub(crate) const WORDS: &str = "purple-walrus-words";

fn log() -> (tempfile::TempDir, Log) {
    let folder = tempfile::tempdir().unwrap();
    let mut log = Log::open(folder.path(), SMALL).unwrap();
    log.put_chat(&chat("a")).unwrap();
    (folder, log)
}

pub(crate) fn chat(id: &str) -> Chat {
    Chat {
        id: id.into(),
        home: "computer".into(),
        term: 1,
        harness: "echo".into(),
        conversation: None,
        project: None,
        title: Some(format!("title {WORDS}")),
        created_ms: 1,
        read_n: 0,
        muted: false,
        moved_from: None,
    }
}

fn content(text: &str) -> Content {
    Content {
        text: text.into(),
        ..Content::default()
    }
}

pub(crate) fn message(request: &str) -> Message {
    Message {
        request: request.into(),
        why: Some("starting".into()),
        content: content(request),
    }
}

pub(crate) fn entry(id: &str, kind: Kind) -> Entry {
    Entry {
        source: Source {
            id: id.into(),
            part: 0,
        },
        kind,
        request: None,
        content: content(id),
    }
}

fn to(offset: i64) -> ReadTo {
    ReadTo {
        offset,
        mark: offset * 7,
    }
}

pub(crate) fn picture(bytes: &[u8]) -> NewFile {
    NewFile {
        bytes: bytes.into(),
        media_type: "image/png".into(),
    }
}

fn drawn(log: &Log, chat: &str) -> Vec<(i64, String)> {
    let page = log.page(chat, None, 1000).unwrap();
    let rows = page.rows.into_iter();
    rows.map(|row| (row.n.unwrap(), row.text)).collect()
}

fn text(pairs: &[(i64, &str)]) -> Vec<(i64, String)> {
    pairs.iter().map(|(n, text)| (*n, (*text).into())).collect()
}

#[test]
fn a_message_takes_its_place_when_the_agent_has_read_it() {
    let (_folder, mut log) = log();
    let first = log.accept("a", &message("one")).unwrap();
    log.accept("a", &message("two")).unwrap();
    assert_eq!((first.n, first.state), (None, Some(State::Waiting)));
    log.append("a", &[entry("typed in the terminal", Kind::Message)], None)
        .unwrap();

    let given = log.settle("a", first.key, State::Given, None).unwrap();
    assert_eq!((given.n, given.why), (None, None));
    let mut read = entry("stored", Kind::Message);
    read.request = Some("one".into());
    read.content.text = "the harness's wrapping of one".into();
    log.append("a", &[read.clone(), entry("answer", Kind::Reply)], None)
        .unwrap();
    // Read again after a crash, with and without the tie: nothing is added or changed.
    let at = log.position().unwrap();
    log.append("a", std::slice::from_ref(&read), None).unwrap();
    read.request = None;
    log.append("a", &[read], None).unwrap();
    assert_eq!(log.position().unwrap(), at);

    assert_eq!(
        drawn(&log, "a"),
        text(&[(1, "typed in the terminal"), (2, "one"), (3, "answer")])
    );
    let page = log.page("a", None, 10).unwrap();
    assert_eq!(page.rows[1].key, first.key);
    assert_eq!(page.rows[1].state, Some(State::Read));
    assert_eq!(page.waiting.len(), 1);
    assert_eq!(page.waiting[0].text, "two");
}

#[test]
fn a_message_read_as_a_row_of_its_own_is_one_with_it() {
    let (_folder, mut log) = log();
    log.append("a", &[entry("one", Kind::Message)], None)
        .unwrap();
    let mut sent = message("one");
    sent.content.at_ms += 1;
    sent.content.data = Some("{}".into());
    let sent = log.accept("a", &sent).unwrap();
    // It waits; and what was read before it was sent is another.
    assert!(
        log.join("a", sent.key, Read::Since(sent.at_ms))
            .unwrap()
            .is_none()
    );
    log.give("a", sent.key, None).unwrap();
    assert!(
        log.join("a", sent.key, Read::Since(sent.at_ms))
            .unwrap()
            .is_none()
    );
    let mut read = entry("stored", Kind::Message);
    read.content.text = "one".into();
    read.content.at_ms = sent.at_ms + 1;
    log.append("a", &[read.clone(), entry("answer", Kind::Reply)], None)
        .unwrap();
    let at = log.position().unwrap();
    let one = log
        .join("a", sent.key, Read::Since(sent.at_ms))
        .unwrap()
        .unwrap();
    assert_eq!((one.n, one.state), (Some(2), Some(State::Read)));
    assert_eq!((one.at_ms, one.data.as_deref()), (sent.at_ms, Some("{}")));
    assert_eq!(log.sent("one").unwrap().unwrap().key, one.key);
    let page = log.page("a", None, 10).unwrap();
    assert!(page.waiting.is_empty());
    let shown = page.rows.iter().filter(|row| !row.erased);
    let shown: Vec<_> = shown
        .map(|row| (row.n.unwrap(), row.text.clone()))
        .collect();
    assert_eq!(shown, text(&[(1, "one"), (2, "one"), (3, "answer")]));
    // A copy hears of the emptied row first, which has the request no more.
    let changes = log.changes(Some(&at), 9, usize::MAX).unwrap().changes;
    let rows = changes.iter().map(|change| match change {
        Change::Row(row) => (row.key, row.request.clone()),
        _ => panic!("only rows changed"),
    });
    let rows: Vec<_> = rows.collect();
    assert_eq!(rows, [(sent.key, None), (one.key, Some("one".into()))]);
    // The session read again changes nothing.
    let at = log.position().unwrap();
    log.append("a", &[read], None).unwrap();
    assert!(
        log.join("a", one.key, Read::Since(one.at_ms))
            .unwrap()
            .is_none()
    );
    assert_eq!(log.position().unwrap(), at);
}

#[test]
fn sending_twice_adds_nothing() {
    let (_folder, mut log) = log();
    let first = log.accept("a", &message("one")).unwrap();
    assert_eq!(log.accept("a", &message("one")).unwrap(), first);
    let cancelled = log.settle("a", first.key, State::Cancelled, None).unwrap();
    assert_eq!(log.accept("a", &message("one")).unwrap(), cancelled);
}

#[test]
fn a_cancelled_message_can_be_taken_again_under_its_request() {
    let (_folder, mut log) = log();
    let first = log.accept("a", &message("one")).unwrap();
    assert!(log.accept_again("a", first.key, &message("one")).is_err());
    log.settle("a", first.key, State::Cancelled, Some("why"))
        .unwrap();
    let again = log.accept_again("a", first.key, &message("one")).unwrap();
    assert_ne!(again.key, first.key);
    assert_eq!(again.state, Some(State::Waiting));
    assert_eq!(log.sent("one").unwrap(), Some(again.clone()));
    assert_eq!(log.unsettled().unwrap(), [again]);
}

#[test]
fn states_go_one_way_but_the_session_has_the_last_word() {
    use State::*;
    let (_folder, mut log) = log();
    let allowed = |from: State| -> Vec<State> {
        let next = State::ALL.iter().copied();
        next.filter(|next| from.may_become(*next)).collect()
    };
    assert_eq!(allowed(Waiting), [Waiting, Given, Cancelled, Refused]);
    assert_eq!(
        allowed(Given),
        [Waiting, Cancelled, Refused, MayHaveArrived]
    );
    for ended in [Read, Cancelled, Refused, MayHaveArrived] {
        assert!(allowed(ended).is_empty());
    }

    let key = log.accept("a", &message("one")).unwrap().key;
    log.settle("a", key, Waiting, Some("busy")).unwrap();
    log.give("a", key, None).unwrap();
    let given = log.give("a", key, Some("{}")).unwrap();
    assert_eq!(
        (given.state, given.why, given.data.as_deref()),
        (Some(Given), None, Some("{}"))
    );
    let lost = log.settle("a", key, MayHaveArrived, None).unwrap();
    assert_eq!(lost.n, Some(1));
    // Written and read as the app's protocol spells it.
    let stored = log
        .db
        .query_row("SELECT state FROM row WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        });
    assert_eq!(stored.unwrap(), "may_have_arrived");
    assert_eq!(log.settle("a", key, MayHaveArrived, None).unwrap(), lost);
    let late = log.settle("a", key, Cancelled, None);
    assert!(matches!(late, Err(Error::Settled(MayHaveArrived))));
    let late = log.give("a", key, None);
    assert!(matches!(late, Err(Error::Settled(MayHaveArrived))));
    log.append("a", &[entry("later", Kind::Reply)], None)
        .unwrap();
    let mut found = entry("stored", Kind::Message);
    found.request = Some("one".into());
    log.append("a", &[found], None).unwrap();
    let row = &log.page("a", None, 10).unwrap().rows[0];
    assert_eq!((row.n, row.state), (Some(1), Some(Read)));

    let reply = log.settle("a", 2, Cancelled, None);
    assert!(matches!(reply, Err(Error::NoRow)));
}

#[test]
fn a_message_is_edited_while_it_waits_and_given_until_its_fate() {
    let (_folder, mut log) = log();
    let of = Chat {
        conversation: Some("session".into()),
        ..chat("a")
    };
    log.put_chat(&of).unwrap();
    let key = log.accept("a", &message("r1")).unwrap().key;
    log.settle("a", key, State::Waiting, Some("busy")).unwrap();
    let edited = log.edit("a", key, "other words").unwrap();
    assert_eq!(
        (edited.state, &*edited.text),
        (Some(State::Waiting), "other words")
    );
    let given = log.give("a", key, Some("{}")).unwrap();
    assert_eq!(
        (given.state, &*given.text, given.why, given.data.as_deref()),
        (Some(State::Given), "other words", None, Some("{}"))
    );
    let settled = |done| matches!(done, Err(Error::Settled(State::Given)));
    assert!(settled(log.edit("a", key, "too late")));
    // Given again, another way.
    log.give("a", key, None).unwrap();
    let sent = log.sent("r1").unwrap().unwrap();
    assert_eq!(sent, log.page("a", None, 0).unwrap().waiting.remove(0));
    let later = log.accept("a", &message("r2")).unwrap();
    assert_eq!(log.unsettled().unwrap(), [sent, later]);
    log.settle("a", key, State::Refused, None).unwrap();
    assert_eq!(log.unsettled().unwrap().len(), 1);
    assert!(matches!(
        log.give("a", key, None),
        Err(Error::Settled(State::Refused))
    ));
    assert!(log.sent("r3").unwrap().is_none());
    let found = log.chat_of(&of.harness, "session");
    assert_eq!(found.unwrap(), Some(of));
}

#[test]
fn a_wrong_tie_is_refused_and_writes_nothing() {
    let (_folder, mut log) = log();
    log.accept("a", &message("one")).unwrap();
    log.append("a", &[entry("stored", Kind::Message)], None)
        .unwrap();
    let at = log.position().unwrap();
    let mut tied = entry("stored", Kind::Message);
    tied.request = Some("one".into());
    let wrong = log.append("a", &[entry("new", Kind::Reply), tied], Some(("s", to(9))));
    assert!(matches!(wrong, Err(Error::Tied)));
    assert_eq!(log.position().unwrap(), at);
    assert_eq!(log.read_to("a", "s").unwrap(), to(0));
}

#[test]
fn a_row_that_says_more_keeps_its_place() {
    let (_folder, mut log) = log();
    let mut tool = entry("tool", Kind::Tool);
    log.append("a", &[tool.clone(), entry("reply", Kind::Reply)], None)
        .unwrap();
    let before = log.find("a", &tool.source).unwrap().unwrap();
    tool.content.data = Some(r#"{"ok":true}"#.into());
    tool.content.files = vec![picture(b"1"), picture(b"2")];
    log.append("a", std::slice::from_ref(&tool), None).unwrap();
    let after = log.find("a", &tool.source).unwrap().unwrap();
    assert_eq!((after.key, after.n), (before.key, before.n));
    assert!(after.rev > before.rev);
    assert_eq!(after.files.len(), 2);
    assert_eq!(log.file(&after.files[1].hash).unwrap().unwrap(), b"2");

    // The same bytes under another type are another row's own business.
    let mut other = entry("other", Kind::File);
    other.content.files = vec![picture(b"1")];
    other.content.files[0].media_type = "text/plain".into();
    log.append("a", std::slice::from_ref(&other), None).unwrap();
    let at = log.position().unwrap();
    log.append("a", &[tool, other], None).unwrap();
    assert_eq!(log.position().unwrap(), at);
}

#[test]
fn pages_go_back_to_the_beginning() {
    let (_folder, mut log) = log();
    let entries: Vec<Entry> = (1..=7)
        .map(|n| entry(&n.to_string(), Kind::Reply))
        .collect();
    log.append("a", &entries, Some(("session", to(70))))
        .unwrap();
    assert_eq!(log.read_to("a", "session").unwrap(), to(70));
    log.accept("a", &message("waits")).unwrap();
    let numbers = |page: &Page| -> Vec<i64> { page.rows.iter().filter_map(|row| row.n).collect() };
    let newest = log.page("a", None, 3).unwrap();
    assert_eq!((numbers(&newest), newest.more), (vec![5, 6, 7], true));
    assert_eq!(newest.waiting.len(), 1);
    let older = log.page("a", Some(5), 4).unwrap();
    assert_eq!((numbers(&older), older.more), (vec![1, 2, 3, 4], false));
    assert!(older.waiting.is_empty());
    assert!(matches!(log.page("b", None, 1), Err(Error::NoChat)));
}

#[test]
fn a_follower_gets_every_change_once_and_whole() {
    let (_folder, mut log) = log();
    log.put_chat(&chat("b")).unwrap();
    log.append("b", &[entry("b1", Kind::Reply)], None).unwrap();
    let key = log.accept("a", &message("one")).unwrap().key;
    let (mut at, mut seen) = (None, Vec::new());
    loop {
        let step = log.changes(at.as_ref(), 1, usize::MAX).unwrap();
        seen.extend(step.changes);
        at = Some(step.to);
        if !step.more {
            break;
        }
    }
    assert_eq!(
        seen.iter().map(Change::rev).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    let at = at.unwrap();
    assert!(
        log.changes(Some(&at), 9, usize::MAX)
            .unwrap()
            .changes
            .is_empty()
    );

    // Changed twice since: told once, as it is now. The same description again is no change.
    log.settle("a", key, State::Given, None).unwrap();
    log.settle("a", key, State::Cancelled, None).unwrap();
    log.put_chat(&chat("a")).unwrap();
    log.delete_chat("b").unwrap();
    let step = log.changes(Some(&at), 9, usize::MAX).unwrap();
    assert_eq!(step.changes.len(), 2);
    assert!(matches!(&step.changes[0], Change::Row(row) if row.state == Some(State::Cancelled)));
    assert!(matches!(&step.changes[1], Change::Gone(gone) if gone.chat == "b"));

    let ahead = Position {
        rev: step.to.rev + 1,
        ..step.to.clone()
    };
    let other = Position {
        epoch: "other".into(),
        rev: 1,
        seen: 1,
        ..at.clone()
    };
    for wrong in [ahead, other] {
        let refused = log.changes(Some(&wrong), 9, usize::MAX);
        assert!(matches!(refused, Err(Error::Elsewhere(at)) if at == step.to));
    }
}

/// Every file of the log that holds `words`.
pub(crate) fn holding(folder: &Path, words: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for file in fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.is_dir() {
            found.extend(holding(&path, words));
        } else {
            let bytes = fs::read(&path).unwrap();
            let words = words.as_bytes();
            if bytes.windows(words.len()).any(|part| part == words) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn a_deleted_chat_leaves_only_its_id() {
    let (folder, mut log) = log();
    log.put_chat(&chat("kept")).unwrap();
    let mut entries: Vec<Entry> = (0..2500)
        .map(|n| {
            let mut row = entry(&n.to_string(), Kind::Reply);
            row.content.text = format!("{WORDS} {n} ").repeat(20);
            row
        })
        .collect();
    entries[0].content.files = vec![picture(WORDS.as_bytes()), picture(b"shared")];
    log.append("a", &entries, Some(("session", to(1)))).unwrap();
    let mut shares = entry("shares", Kind::File);
    shares.content.files = vec![picture(b"shared")];
    log.append("kept", &[shares], None).unwrap();
    let mut kept = chat("kept");
    kept.title = None;
    log.put_chat(&kept).unwrap();
    let database = folder.path().join("log.db");
    assert!(!holding(folder.path(), WORDS).is_empty());

    log.delete_chat("a").unwrap();
    log.delete_chat("a").unwrap();
    assert_eq!(holding(folder.path(), WORDS), Vec::<PathBuf>::new());
    assert!(
        metadata(&database).unwrap().len() < 200_000,
        "its room is given back"
    );
    assert_eq!(
        fs::read_dir(folder.path().join("files")).unwrap().count(),
        1
    );
    assert!(matches!(log.page("a", None, 1), Err(Error::Gone)));
    assert!(matches!(log.put_chat(&chat("a")), Err(Error::Gone)));
    assert!(matches!(log.accept("a", &message("one")), Err(Error::Gone)));
    assert_eq!(drawn(&log, "kept").len(), 1);
    log.check().unwrap();

    // Also one this log never had: a copy that comes later stays out.
    log.delete_chat("never here").unwrap();
    assert!(matches!(
        log.put_chat(&chat("never here")),
        Err(Error::Gone)
    ));
}

#[test]
fn an_erased_row_is_empty_and_keeps_its_place() {
    let (folder, mut log) = log();
    let mut row = entry("said", Kind::Reply);
    row.content.text = "green-badger-words".into();
    row.content.files = vec![picture(b"green-badger-words")];
    log.append("a", &[row.clone(), entry("next", Kind::Reply)], None)
        .unwrap();
    log.erase("a", 1).unwrap();
    // Reading the session again does not bring it back.
    log.append("a", &[row], None).unwrap();
    assert_eq!(drawn(&log, "a"), text(&[(1, ""), (2, "next")]));
    assert_eq!(
        holding(folder.path(), "green-badger-words"),
        Vec::<PathBuf>::new()
    );

    let waiting = log.accept("a", &message("one")).unwrap().key;
    let early = log.erase("a", waiting);
    assert!(matches!(early, Err(Error::Settled(State::Waiting))));
}

#[test]
fn a_nearly_full_disk_turns_messages_away_and_nothing_else() {
    let folder = tempfile::tempdir().unwrap();
    let mut log = Log::open(folder.path(), SMALL).unwrap();
    log.put_chat(&chat("a")).unwrap();
    let sent = log.accept("a", &message("before")).unwrap();
    drop(log);
    let full = Room {
        accept: u64::MAX,
        delete: 4096,
    };
    let mut log = Log::open(folder.path(), full).unwrap();
    assert!(!folder.path().join("room-for-deleting").exists());
    let refused = log.accept("a", &message("one"));
    assert!(matches!(refused, Err(Error::DiskFull)));
    assert_eq!(log.accept("a", &message("before")).unwrap(), sent);
    log.append("a", &[entry("reply", Kind::Reply)], None)
        .unwrap();
    log.settle("a", sent.key, State::Cancelled, None).unwrap();
    log.delete_chat("a").unwrap();
}

#[test]
fn a_write_that_finds_the_disk_full_leaves_nothing() {
    let (_folder, mut log) = log();
    let pages: i64 = log
        .db
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .unwrap();
    log.db.pragma_update(None, "max_page_count", pages).unwrap();
    let mut large = entry("large", Kind::Reply);
    large.content.text = "x".repeat(100_000);
    let entries = [entry("small", Kind::Reply), large];
    let refused = log.append("a", &entries, Some(("session", to(5))));
    assert!(matches!(refused, Err(Error::DiskFull)));
    assert_eq!(log.read_to("a", "session").unwrap(), to(0));
    assert!(drawn(&log, "a").is_empty());
    log.db
        .pragma_update(None, "max_page_count", 1_000_000)
        .unwrap();
    log.append("a", &entries, Some(("session", to(5)))).unwrap();
    assert_eq!(drawn(&log, "a").len(), 2);
}

/// Fills a small disk to its last byte, then deletes. Run by hand, with a disk of about 50 MB:
/// `VENDETTA_TEST_SMALL_DISK=/its/mount cargo test -p vendetta-message-log -- --ignored`
#[test]
#[ignore = "needs a small disk of its own"]
fn deleting_works_on_a_full_disk() {
    let disk = PathBuf::from(std::env::var_os("VENDETTA_TEST_SMALL_DISK").unwrap());
    let folder = disk.join("log");
    let room = Room {
        accept: 0,
        delete: 8_000_000,
    };
    let mut log = Log::open(&folder, room).unwrap();
    log.put_chat(&chat("a")).unwrap();
    assert!(folder.join("room-for-deleting").exists());
    let mut rest = fs::File::create(disk.join("rest")).unwrap();
    let mut stored = 0;
    let full = loop {
        let mut row = entry(&stored.to_string(), Kind::Reply);
        row.content.text = "x".repeat(400_000);
        match log.append("a", &[row], None) {
            Ok(()) => stored += 1,
            Err(error) => break error,
        }
    };
    assert!(matches!(full, Error::DiskFull), "{full:?}");
    assert_eq!(drawn(&log, "a").len(), stored);
    while io::Write::write_all(&mut rest, &[1; 512]).is_ok() {}
    log.delete_chat("a").unwrap();
    assert!(metadata(folder.join("log.db")).unwrap().len() < 200_000);
    assert!(folder.join("room-for-deleting").exists());
    log.check().unwrap();
    drop(log);

    // Restarted on the full disk: closed, killed, and killed in the middle of a delete.
    for how in ["closed", "killed", "deleting"] {
        fs::remove_file(disk.join("rest")).unwrap();
        let mut log = Log::open(&folder, room).unwrap();
        log.put_chat(&chat(how)).unwrap();
        for row in 0..20 {
            let mut row = entry(&row.to_string(), Kind::Reply);
            row.content.text = "x".repeat(400_000);
            log.append(how, &[row], None).unwrap();
        }
        assert!(folder.join("room-for-deleting").exists(), "{how}");
        if how == "deleting" {
            log.mark_gone(how).unwrap();
        }
        // A killed process closes no database: its files are put back as they were before.
        let left = tempfile::tempdir().unwrap();
        for name in ["log.db", "log.db-wal"] {
            fs::copy(folder.join(name), left.path().join(name)).unwrap();
        }
        drop(log);
        if how != "closed" {
            for name in ["log.db", "log.db-wal"] {
                fs::copy(left.path().join(name), folder.join(name)).unwrap();
            }
        }
        let mut rest = fs::File::create(disk.join("rest")).unwrap();
        for size in [1_000_000, 512, 1] {
            while io::Write::write_all(&mut rest, &vec![1; size]).is_ok() {}
        }
        let mut log = Log::open(&folder, room).unwrap_or_else(|error| panic!("{how}: {error:?}"));
        if how == "deleting" {
            assert!(matches!(log.chat(how), Err(Error::Gone)));
        } else {
            assert_eq!(drawn(&log, how).len(), 20);
        }
        log.delete_chat(how).unwrap();
        assert!(metadata(folder.join("log.db")).unwrap().len() < 200_000);
        log.check().unwrap();
    }
}

#[test]
fn a_deleted_conversation_is_known_and_may_be_resumed() {
    let (_folder, mut log) = log();
    let mut first = chat("first");
    first.conversation = Some("conversation".into());
    log.put_chat(&first).unwrap();
    assert!(!log.was_deleted("echo", "conversation").unwrap());
    log.delete_chat("first").unwrap();
    assert!(log.was_deleted("echo", "conversation").unwrap());
    assert!(!log.was_deleted("other", "conversation").unwrap());
    assert!(matches!(log.put_chat(&first), Err(Error::Gone)));
    first.id = "resumed".into();
    log.put_chat(&first).unwrap();
    assert!(log.was_deleted("echo", "conversation").unwrap());
}

#[test]
fn an_older_copy_put_back_is_noticed_once_it_has_gone_past() {
    let (folder, mut log) = log();
    let path = folder.path().join("log.db");
    let write = |log: &mut Log, name: &str| {
        log.append("a", &[entry(name, Kind::Reply)], None).unwrap();
        log.position().unwrap()
    };
    let shared = write(&mut log, "one");
    drop(log);
    let old = fs::read(&path).unwrap();

    let mut log = Log::open(folder.path(), SMALL).unwrap();
    // Opened again it stands where it stood, and an earlier opening's position still holds.
    assert_eq!(log.position().unwrap(), shared);
    let ahead = write(&mut log, "two");
    assert_ne!(ahead.epoch, shared.epoch);
    assert_eq!(
        log.changes(Some(&shared), 9, usize::MAX)
            .unwrap()
            .changes
            .len(),
        1
    );
    drop(log);

    fs::write(&path, old).unwrap();
    let mut log = Log::open(folder.path(), SMALL).unwrap();
    for name in ["other", "and another"] {
        let elsewhere = log.changes(Some(&ahead), 9, usize::MAX);
        assert!(matches!(elsewhere, Err(Error::Elsewhere(_))));
        write(&mut log, name);
    }
    assert!(log.position().unwrap().rev > ahead.rev);
    let elsewhere = log.changes(Some(&ahead), 9, usize::MAX);
    assert!(matches!(elsewhere, Err(Error::Elsewhere(_))));
    assert_eq!(
        log.changes(Some(&shared), 9, usize::MAX)
            .unwrap()
            .changes
            .len(),
        2
    );
    // The epoch it was copied in, further than the copy came.
    let mut further = shared;
    further.rev += 1;
    let elsewhere = log.changes(Some(&further), 9, usize::MAX);
    assert!(matches!(elsewhere, Err(Error::Elsewhere(_))));
}

#[test]
fn a_new_database_keeps_the_files_it_finds() {
    let (folder, mut log) = log();
    let mut row = entry("file", Kind::File);
    row.content.files = vec![picture(b"1"), picture(b"2")];
    log.append("a", &[row.clone()], None).unwrap();
    drop(log);
    fs::remove_file(folder.path().join("log.db")).unwrap();
    let files = || fs::read_dir(folder.path().join("files")).unwrap().count();
    drop(Log::open(folder.path(), SMALL).unwrap());
    let mut log = Log::open(folder.path(), SMALL).unwrap();
    assert_eq!(files(), 2);
    // One a row names again goes with that row.
    log.put_chat(&chat("a")).unwrap();
    row.content.files.pop();
    log.append("a", &[row], None).unwrap();
    log.delete_chat("a").unwrap();
    assert_eq!(files(), 1);
    log.drop_found_files().unwrap();
    assert_eq!(files(), 0);
}

#[test]
fn only_the_owner_can_read_it() {
    let outer = tempfile::tempdir().unwrap();
    let folder = outer.path().join("state/log");
    let room = Room {
        accept: 0,
        delete: 4096,
    };
    let mut log = Log::open(&folder, room).unwrap();
    log.put_chat(&chat("a")).unwrap();
    let mut row = entry("file", Kind::File);
    row.content.files = vec![picture(b"1")];
    log.append("a", &[row], None).unwrap();
    let mode = |path: &Path| metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&outer.path().join("state")), 0o700);
    assert_eq!(mode(&folder), 0o700);
    let mut names = Vec::new();
    for entry in fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let private = if path.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(mode(&path), private, "{}", path.display());
        names.push(path.file_name().unwrap().to_str().unwrap().to_owned());
    }
    names.sort();
    assert_eq!(
        names,
        ["files", "log.db", "log.db-wal", "room-for-deleting"]
    );
    for entry in fs::read_dir(folder.join("files")).unwrap() {
        assert_eq!(mode(&entry.unwrap().path()), 0o600);
    }
}

#[test]
fn one_opens_it_at_a_time_and_a_later_format_is_left_alone() {
    let (folder, log) = log();
    assert!(matches!(Log::open(folder.path(), SMALL), Err(Error::InUse)));
    log.db
        .pragma_update(None, "user_version", FORMAT + 1)
        .unwrap();
    drop(log);
    let later = Log::open(folder.path(), SMALL);
    assert!(matches!(later, Err(Error::Newer(_))));
}

#[test]
fn what_was_written_is_in_no_error_and_no_debug_line() {
    let (_folder, mut log) = log();
    let mut said = message(WORDS);
    said.request = "one".into();
    said.why = Some(WORDS.into());
    said.content.data = Some(WORDS.into());
    said.content.sender = Some(WORDS.into());
    let row = log.accept("a", &said).unwrap();
    let mut lines = vec![
        format!("{row:?}"),
        format!("{:?}", log.chat("a").unwrap()),
        format!("{:?}", log.page("a", None, 9).unwrap()),
        format!("{:?}", log.changes(None, 9, usize::MAX).unwrap()),
    ];
    let twice = log.db.execute(
        "INSERT INTO row (chat, key, rev, kind, at_ms, text) VALUES (1, 1, 99, 'reply', 0, ?1)",
        [WORDS],
    );
    let twice = Error::from(twice.unwrap_err());
    lines.push(format!("{twice} {twice:?}"));
    for line in lines {
        assert!(!line.contains(WORDS), "{line}");
    }
}

#[test]
fn an_older_description_of_a_chat_takes_nothing_back() {
    let (_folder, mut log) = log();
    let mut newer = chat("a");
    (newer.term, newer.read_n) = (2, 9);
    log.put_chat(&newer).unwrap();
    let at = log.position().unwrap();
    log.put_chat(&chat("a")).unwrap();
    assert_eq!(log.position().unwrap(), at);
    newer.read_n = 3;
    newer.muted = true;
    log.put_chat(&newer).unwrap();
    let now = log.chat("a").unwrap();
    assert_eq!((now.term, now.read_n, now.muted), (2, 9, true));
}

#[test]
fn a_message_given_with_pictures_has_them_once_its_record_is_read() {
    let (_folder, mut log) = log();
    let key = log.accept("a", &message("one")).unwrap().key;
    log.give("a", key, None).unwrap();
    let mut record = entry("record", Kind::Message);
    record.request = Some("one".into());
    record.content.files = vec![picture(b"1")];
    // Read again, also cut short since, it stays as it is.
    for files in [vec![picture(b"1")], Vec::new()] {
        record.content.files = files;
        log.append("a", std::slice::from_ref(&record), None)
            .unwrap();
        let row = log.find("a", &record.source).unwrap().unwrap();
        assert_eq!((row.key, row.state), (key, Some(State::Read)));
        assert_ne!(row.text, record.content.text);
        assert_eq!(log.file(&row.files[0].hash).unwrap().unwrap(), b"1");
    }
}

#[test]
fn a_chats_messages_are_found_by_their_words_and_its_rows_by_their_place() {
    let (_folder, mut log) = log();
    log.put_chat(&chat("b")).unwrap();
    let kinds = [
        ("one", Kind::Message),
        ("one said", Kind::Reply),
        ("two and one", Kind::Message),
        ("noted", Kind::Notice),
        ("thought", Kind::Thinking),
    ];
    let entries = kinds.map(|(id, kind)| entry(id, kind));
    log.append("b", &[entry("other one", Kind::Message)], None)
        .unwrap();
    // One that waits is nowhere in the chat yet.
    log.accept("a", &message("one that waits")).unwrap();
    log.append("a", &entries, None).unwrap();
    let place = |words: &str| log.first_with("a", words, None).unwrap().map(|row| row.n);
    assert_eq!(place("one"), Some(Some(1)));
    let first = log.first_with("a", "one", None).unwrap().unwrap().key;
    let other = log.first_with("a", "one", Some(first)).unwrap();
    assert_eq!(other.unwrap().n, Some(3));
    assert_eq!(place("two"), Some(Some(3)));
    // Not a reply's, nor one that only looks alike.
    assert_eq!(place("said"), None);
    assert_eq!(place("t%o"), None);

    let last = |limit| {
        let rows = log.last_messages("a", limit).unwrap();
        rows.iter().map(|row| row.n).collect::<Vec<_>>()
    };
    assert_eq!(last(1), [Some(3)]);
    assert_eq!(last(9), [Some(3), Some(1)]);

    let between = |places, limit| {
        let kinds = [Kind::Reply, Kind::Notice];
        let rows = log.between("a", &kinds, places, limit).unwrap();
        rows.iter().map(|row| row.n).collect::<Vec<_>>()
    };
    assert_eq!(between((1, i64::MAX), 9), [Some(2), Some(4)]);
    assert_eq!(between((1, i64::MAX), 1), [Some(2)]);
    assert_eq!(between((2, 4), 9), []);
}
