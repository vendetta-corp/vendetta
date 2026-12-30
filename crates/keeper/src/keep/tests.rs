//! The keeper with a tiny speaker of its own, over a program that is only `sleep`.

use super::*;
use std::io::Read;

/// A process with pipes of its own, held as a started program is.
fn held(folder: &std::path::Path, seconds: &str) -> Held {
    use std::os::unix::process::CommandExt;
    let program = std::process::Command::new("sleep")
        .arg(seconds)
        .process_group(0)
        .spawn()
        .unwrap();
    let pipes = Pipes::make(folder, &nonce().unwrap()).unwrap();
    Held::started(program, pipes)
}

#[test]
fn a_program_nobody_was_told_of_ends_and_a_known_one_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let pipes = || std::fs::read_dir(&folder).unwrap().count();
    // SAFETY: signal 0 only asks.
    let runs = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    let untold = held(&folder, "60");
    let pid = untold.pid;
    assert_eq!(pipes(), 3);
    drop(untold);
    assert!(!runs(pid) && pipes() == 0);

    let mut known = held(&folder, "60");
    let pid = known.pid;
    known.told = true;
    drop(known);
    assert!(runs(pid) && pipes() == 3);
    // SAFETY: the process this test started, which nothing else reaps.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
        libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), 0);
    }

    let mut ended = held(&folder, "0");
    ended.told = true;
    ended.child.as_mut().unwrap().wait().unwrap();
    drop(ended);
    assert_eq!(
        pipes(),
        6,
        "the worker reads what is noted of both, and clears them away"
    );
}

#[test]
fn a_flood_is_read_in_parts_and_a_line_too_long_is_passed_over() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let mut pipes = Pipes::make(&folder, "flood").unwrap();
    let (_input, mut output) = pipes.ends().unwrap();
    let writes = std::thread::spawn(move || {
        let line = format!("{}\n", json!({"text": "x".repeat(1000)}));
        for _ in 0..4000 {
            output.write_all(line.as_bytes()).unwrap();
        }
        let long = vec![b'x'; 1024 * 1024];
        for _ in 0..65 {
            output.write_all(&long).unwrap();
        }
        output.write_all(b"\n{\"last\":true}\n").unwrap();
        output
    });
    let (mut lines, mut last) = (0, false);
    while !last {
        let read = pipes.read().unwrap();
        assert!(read.len() <= 1100, "{} lines at once", read.len());
        last = read.last().is_some_and(|line| line["last"] == true);
        lines += read.len();
        std::thread::yield_now();
    }
    assert_eq!(lines, 4001);
    writes.join().unwrap();
}

#[test]
fn a_line_longer_than_the_pipe_arrives_whole_and_in_order() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let mut pipes = Pipes::make(&folder.join("keep"), "long").unwrap();
    let (mut input, _output) = pipes.ends().unwrap();
    let long = json!({"text": "x".repeat(300_000)});
    pipes.say(&long).unwrap();
    pipes.say(&json!({"text": "after"})).unwrap();
    let mut read = Vec::new();
    let mut chunk = [0; 32 * 1024];
    while read.iter().filter(|byte| **byte == b'\n').count() < 2 {
        pipes.flush().unwrap();
        let more = input.read(&mut chunk).unwrap();
        read.extend_from_slice(&chunk[..more]);
    }
    let lines: Vec<Value> = read
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines, [long, json!({"text": "after"})]);
}

/// A harness whose program names its conversation only once it runs: `{"session": ID}`. It takes a
/// prompt as `{"say": ID}`, and tells `{"read": ID}`.
#[derive(Default)]
struct Plain;

impl Harness for Plain {
    fn command_time(_: &Value, _: bool) -> Duration {
        Duration::from_secs(5)
    }
}

struct PlainLaunch(String);

impl Launch for PlainLaunch {
    fn read(program: &str, arguments: &[String]) -> Result<Self> {
        ensure!(arguments.is_empty(), "{program} takes nothing");
        Ok(Self(program.to_owned()))
    }
    fn check(&self) -> Result<()> {
        Ok(())
    }
    fn session(&self) -> &str {
        ""
    }
    fn resumed(&self) -> bool {
        false
    }
    fn command(&self) -> Command {
        Command::new(&self.0)
    }
}

struct Talker {
    desk: Desk<Plain>,
    joining: bool,
    unread: Vec<String>,
}

impl Speaker for Talker {
    type Harness = Plain;
    type Launch = PlainLaunch;
    type Before = ();
    const ID: &str = "plain";
    const NAME: &str = "Plain";

    fn is_program(name: &str, _: &[u8]) -> bool {
        name == "plain"
    }
    fn alone(_: &str) -> Result<()> {
        Ok(())
    }
    fn before(_: &str) {}
    fn started(host: Host<Plain>, _: (), _: &PlainLaunch, _: &str) -> Result<Self> {
        let mut desk = Desk::new(host);
        desk.out.push(json!({"new": true}));
        Ok(Self {
            desk,
            joining: false,
            unread: Vec::new(),
        })
    }
    fn taken_over(host: Host<Plain>, _: (), noted: &Value) -> Result<Self> {
        Ok(Self {
            desk: Desk::new(host),
            joining: true,
            unread: serde_json::from_value(noted["unread"].clone())?,
        })
    }
    fn desk(&self) -> &Desk<Plain> {
        &self.desk
    }
    fn desk_mut(&mut self) -> &mut Desk<Plain> {
        &mut self.desk
    }
    fn opened(&self) -> bool {
        !self.desk.host.identity.session_id.is_empty()
    }
    fn joining(&self) -> bool {
        self.joining
    }
    fn unfit(&mut self) -> Option<String> {
        None
    }
    fn heard(&mut self, line: &Value) -> bool {
        if let Some(session) = line["session"].as_str() {
            self.desk.host.named(session);
            self.desk.snapshot().can_submit = true;
            self.desk.snapshot().state = vendetta_protocol::State::Idle;
        }
        if let Some(read) = line["read"].as_str() {
            self.unread.retain(|id| id != read);
            self.desk.host.finish(Settlement::Accepted, None, None);
        }
        true
    }
    fn asked(&mut self, command: &Value) {
        match command["op"].as_str() {
            Some("submit") => {
                let id = command["id"].as_str().unwrap_or_default().to_owned();
                self.desk.out.push(json!({"say": id}));
                self.unread.push(id);
            }
            _ => self.desk.refuse("Plain can't do this."),
        }
    }
    fn noted(&self) -> Value {
        json!({"unread": self.unread})
    }
    fn unread(&self) -> Vec<String> {
        self.unread.clone()
    }
    fn settle(&mut self) {}
}

fn host(folder: &std::path::Path, session: &str) -> Host<Plain> {
    let identity = Identity {
        provider: Talker::ID.to_owned(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: session.to_owned(),
    };
    let mut host = Host::new(identity, folder.join("record.json"), &[]).unwrap();
    host.headless = true;
    host.healthy = Some(Instant::now());
    host
}

fn talker(folder: &std::path::Path) -> Talker {
    let launch = launch::<Talker>(&["--".into(), "plain".into()]).unwrap();
    Talker::started(host(folder, ""), (), &launch, "").unwrap()
}

/// `op` over the socket, as the worker sends it, and its answer once `then` was done.
fn ask(talker: &mut Talker, socket: &Socket, op: Value, then: impl FnOnce(&mut Talker)) -> Value {
    let mut worker = std::os::unix::net::UnixStream::connect(&socket.path).unwrap();
    let identity = &talker.desk.host.identity;
    let mut request = op;
    request["v"] = json!(1);
    request["identity"] = json!({"provider": identity.provider, "pid": identity.pid,
        "process_start": identity.process_start, "session_id": identity.session_id});
    worker
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(worker, "{request}").unwrap();
    serve(talker, socket).unwrap();
    then(talker);
    let mut said = String::new();
    worker.read_to_string(&mut said).unwrap();
    serde_json::from_str(&said).unwrap()
}

#[test]
fn a_launch_is_the_program_after_its_environment() {
    let words = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let read = launch::<Talker>(&words(&["--", "env", "--", "plain"])).unwrap();
    assert_eq!(read.0, "plain");
    let why = launch::<Talker>(&words(&["env"])).err().unwrap();
    assert_eq!(why.to_string(), "keep takes Plain's command");
    assert!(launch::<Talker>(&words(&["plain", "more"])).is_err());
}

#[test]
fn a_conversation_named_after_the_start_is_in_the_record_and_the_notes() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap();
    let mut held = held(&folder.join("keep"), "60");
    let mut talker = talker(&folder);
    assert!(!talker.opened());
    let noted = |held: &Held| -> native::Kept {
        serde_json::from_slice(&std::fs::read(held.pipes.notes()).unwrap()).unwrap()
    };
    assert!(talker.heard(&json!({"session": "given"})));
    assert!(talker.opened());
    held.note(&talker).unwrap();
    let kept = noted(&held);
    assert_eq!(
        (kept.provider.as_str(), kept.session.as_str()),
        ("plain", "given")
    );
    talker.desk.host.persist().unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(folder.join("record.json")).unwrap()).unwrap();
    assert_eq!(record["session_id"], "given");
    assert_eq!(record["first_session"], "given", "{record}");

    // Nothing new to note writes no file.
    use std::os::unix::fs::MetadataExt;
    let inode = |held: &Held| std::fs::metadata(held.pipes.notes()).unwrap().ino();
    let was = inode(&held);
    held.note(&talker).unwrap();
    assert_eq!(inode(&held), was);
}

#[test]
fn a_command_goes_to_the_speaker_and_the_next_one_knows_what_is_unread() {
    let folder = tempfile::tempdir().unwrap();
    let start = vendetta_protocol_rt::process::process_start(std::process::id());
    let private = folder.path().join("sockets");
    private_dir(&private).unwrap();
    let socket = Socket::bind(private.join("s.sock"), 42, "77", &start).unwrap();
    let mut talker = talker(folder.path());
    talker.heard(&json!({"session": "given"}));
    talker.desk.out.clear();

    const PROMPT: &str = "2b6cf5a6c0e447d4982e1d7e64ad2116";
    let prompt = json!({"op": "submit", "request": PROMPT, "text": "hello", "require_idle": false});
    let mut noted = Value::Null;
    let said = ask(&mut talker, &socket, prompt, |talker| {
        assert_eq!(talker.desk.out, [json!({"say": PROMPT})]);
        assert!(!talker.desk.rests());
        noted = talker.noted();
        talker.heard(&json!({"read": PROMPT}));
    });
    assert_eq!(said["ok"], true, "{said}");
    assert!(!noted.to_string().contains("hello"), "{noted}");
    assert!(talker.unread().is_empty());

    // Its successor says nothing to a program that runs, but what its harness chooses.
    let next = Talker::taken_over(host(folder.path(), "given"), (), &noted).unwrap();
    assert!(next.joining() && next.desk.out.is_empty());
    assert_eq!(next.unread(), [PROMPT]);
}

#[test]
fn the_rows_of_messages_are_noted_and_the_next_keeper_goes_on_with_them() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap();
    let mut held = held(&folder.join("keep"), "60");
    let mut talker = talker(&folder);
    let rows = [native::StoredRow {
        id: "one".into(),
        row: "u1".into(),
        part: 0,
    }];
    talker.desk.host.rows.extend(rows.clone());
    held.note(&talker).unwrap();
    let noted = std::fs::read(held.pipes.notes()).unwrap();
    let noted: native::Kept = serde_json::from_slice(&noted).unwrap();
    assert_eq!(noted.rows, rows);
    let next = next::<Talker>(host(&folder, "given"), (), noted).unwrap();
    assert_eq!(next.desk.host.rows, rows);
}
