use super::*;
use vendetta_protocol::State;

const SETTLED: Duration = Duration::from_secs(5);

/// The record an omp of this process's pid leaves as its turn ends with
/// `background`, by id, kind, and commands.
fn ended(background: &[(&str, BackgroundKind, &[u32])]) -> HookRecord {
    let background: Vec<_> = background
        .iter()
        .map(|(id, kind, commands)| serde_json::json!({"id": id, "kind": kind, "commands": commands}))
        .collect();
    serde_json::from_value(serde_json::json!({
        "provider": "omp", "pid": std::process::id(), "session_id": "s",
        "process_start": vendetta_protocol_rt::process::process_start(std::process::id()),
        "state": "input", "detail": "Turn complete · ready for you", "updated_ms": 1,
        "background": background,
    }))
    .unwrap()
}

fn serving(record: &HookRecord) -> Vec<bool> {
    record.background.iter().map(|work| work.serving).collect()
}

#[test]
fn a_shell_whose_command_listens_leaves_the_ended_turn_ready_and_others_keep_it_working() {
    let own = [std::process::id()];
    let _listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut plain = vendetta_instance::command("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut known = Judged::default();
    let mut judge = |record: &HookRecord, at: Duration| {
        let mut record = record.clone();
        known.judge(&mut record, start + at);
        record
    };
    let server = ended(&[("dev", BackgroundKind::Shell, &own)]);
    let fresh = judge(&server, Duration::ZERO);
    let served = judge(&server, SETTLED);
    // Its processes only make a shell a server, and only a shell with processes
    // is one: the rest is work as ever.
    let others = ended(&[
        ("dev", BackgroundKind::Shell, &own),
        ("task", BackgroundKind::Task, &own),
        ("unnamed", BackgroundKind::Shell, &[]),
        ("job", BackgroundKind::Shell, &[plain.id()]),
    ]);
    judge(&others, SETTLED * 2);
    let others = judge(&others, SETTLED * 3);
    // Gone from the record, it is forgotten: its id again is another shell's.
    judge(&ended(&[]), SETTLED * 3);
    let again = judge(&server, SETTLED * 3);
    let _ = plain.kill();
    let _ = plain.wait();
    assert_eq!(fresh.background_shown().state, State::Running);
    assert_eq!(served.background_shown().state, State::Input);
    assert_eq!(serving(&others), [true, false, false, false]);
    assert_eq!(others.background_jobs(), 3);
    assert_eq!(others.background_shown().state, State::Running);
    assert_eq!(serving(&again), [false]);
}

#[test]
fn the_next_worker_knows_a_server_at_once_and_one_that_stopped_listening_is_work_again() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let start = Instant::now();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = ended(&[("dev", BackgroundKind::Shell, &[std::process::id()])]);
    let mut first = Judged::load(dir.path());
    first.judge(&mut server.clone(), start);
    first.save(dir.path());
    assert!(!dir.path().join(FILE).exists(), "nothing serves yet");
    first.judge(&mut server.clone(), start + SETTLED);
    first.save(dir.path());
    // Kept as it was, no write.
    let written = std::fs::metadata(dir.path().join(FILE)).unwrap();
    first.judge(&mut server.clone(), start + SETTLED * 2);
    first.save(dir.path());
    use std::os::unix::fs::MetadataExt;
    let after = std::fs::metadata(dir.path().join(FILE)).unwrap();
    assert_eq!(written.ino(), after.ino());

    let mut next = Judged::load(dir.path());
    let mut read = server.clone();
    next.judge(&mut read, start);
    assert_eq!(serving(&read), [true]);
    // Its id, made of its command, is in no file.
    let saved = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
    assert!(!saved.contains("dev"), "{saved}");
    // One whose agent exited goes, though no other server's verdict changed.
    let gone = (u32::MAX, "1".to_owned(), "s".to_owned(), "dev".to_owned());
    next.shells.insert(gone, (Judge::server(), None));
    next.save(dir.path());
    assert_eq!(Judged::load(dir.path()).shells.len(), 2);
    next.prune();
    next.save(dir.path());
    assert_eq!(Judged::load(dir.path()).shells.len(), 1);

    drop(listener);
    // Asked again within a second it is not read again.
    let mut read = server.clone();
    next.judge(&mut read, start + EVERY / 2);
    assert_eq!(serving(&read), [true]);
    for (after, serves) in [(1, true), (5, true), (6, false)] {
        let mut read = server.clone();
        next.judge(&mut read, start + Duration::from_secs(after));
        assert_eq!(serving(&read), [serves], "after {after} s");
    }
    next.save(dir.path());
    assert!(Judged::load(dir.path()).shells.is_empty());
}

#[test]
fn what_an_ended_turn_left_counts_no_server() {
    let _instance = vendetta_instance::Instance::new("servers-left").enter();
    let record = ended(&[("dev", BackgroundKind::Shell, &[std::process::id()])]);
    let entry: Entry = serde_json::from_value(serde_json::json!({
        "boot": "b", "server": "", "pane": "", "tmux_session": "", "provider": "omp",
        "pid": record.pid, "process_start": record.process_start, "session_id": "s",
        "state": "input", "updated_ms": 1, "title": "", "project": "", "tab": "",
        "background": [{"id": "dev", "kind": "shell"}, {"id": "own", "kind": "shell", "serving": true},
                       {"id": "job", "kind": "shell"}],
    }))
    .unwrap();
    assert_eq!(work_left(&entry), 2);
    let key = (
        record.pid,
        record.process_start,
        "s".into(),
        hashed("s", "dev"),
    );
    let mut known = Judged::default();
    known.shells.insert(key, (Judge::server(), None));
    *JUDGED.lock().unwrap() = Some(known);
    assert_eq!(work_left(&entry), 1);
}
