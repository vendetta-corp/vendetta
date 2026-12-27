//! Kills a writer at random moments, over and over on the same log. Every call that had returned is
//! found, nothing is there twice, and a follower that kept its position has the same rows.

use std::{
    collections::{BTreeMap, HashMap},
    env,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use vendetta_message_log::*;

const FOLDER: &str = "VENDETTA_TEST_KILL_LOG";
const SEED: &str = "VENDETTA_TEST_KILL_SEED";
const ROUNDS: u64 = 12;
const ROOM: Room = Room {
    accept: 0,
    delete: 65_536,
};

/// Small and repeatable (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % end
    }
}

fn chat(id: &str) -> Chat {
    Chat {
        id: id.into(),
        home: "computer".into(),
        term: 1,
        harness: "echo".into(),
        conversation: None,
        project: None,
        title: None,
        created_ms: 0,
        read_n: 0,
        muted: false,
        moved_from: None,
    }
}

/// Line `n` of the pretended session file. Every fifth has a picture, some have much to say.
fn line(n: i64) -> Entry {
    let files = if n % 5 == 0 {
        vec![NewFile {
            bytes: format!("picture {n}").into_bytes(),
            media_type: "image/png".into(),
        }]
    } else {
        Vec::new()
    };
    Entry {
        source: Source {
            id: format!("line-{n}"),
            part: 0,
        },
        kind: Kind::Reply,
        request: None,
        content: Content {
            text: format!("line {n} ").repeat(if n % 7 == 0 { 2000 } else { 3 }),
            files,
            ..Content::default()
        },
    }
}

/// The writer the test kills: this test binary again, told so by its environment. It says each call
/// that returned on a line of its own.
#[test]
fn writer() {
    let Some(folder) = env::var_os(FOLDER) else {
        return;
    };
    let seed: u64 = env::var(SEED).unwrap().parse().unwrap();
    let mut random = Random(seed);
    let mut log = Log::open(Path::new(&folder), ROOM).unwrap();
    let mut out = std::io::stderr();
    let mut say = |what: String| out.write_all(format!("done {what}\n").as_bytes()).unwrap();
    log.put_chat(&chat("main")).unwrap();
    for step in 0..u32::MAX {
        let name = format!("{seed}-{step}");
        match random.below(10) {
            0..=3 => {
                let from = log.read_to("main", "session").unwrap().offset;
                let to = from + 1 + random.below(20).cast_signed();
                let lines: Vec<Entry> = (from..to).map(line).collect();
                log.append(
                    "main",
                    &lines,
                    Some((
                        "session",
                        ReadTo {
                            offset: to,
                            mark: 0,
                        },
                    )),
                )
                .unwrap();
                say(format!("read {to}"));
            }
            4..=8 => {
                let message = Message {
                    request: name.clone(),
                    why: None,
                    content: Content {
                        text: name.clone(),
                        ..Content::default()
                    },
                };
                let key = log.accept("main", &message).unwrap().key;
                say(format!("waiting {name}"));
                log.settle("main", key, State::Given, None).unwrap();
                say(format!("given {name}"));
                let mut stored = line(0);
                stored.source.id = format!("stored-{name}");
                stored.kind = Kind::Message;
                stored.request = Some(name.clone());
                log.append("main", &[stored], None).unwrap();
                say(format!("read-by-agent {name}"));
            }
            _ => {
                log.put_chat(&chat(&name)).unwrap();
                let lines: Vec<Entry> = (1..30).map(line).collect();
                log.append(&name, &lines, None).unwrap();
                say(format!("made {name}"));
                log.delete_chat(&name).unwrap();
                say(format!("deleted {name}"));
            }
        }
    }
}

/// Runs a writer, kills it a random moment after a random call, and gives what it had said.
fn killed(folder: &Path, seed: u64, random: &mut Random) -> Vec<String> {
    let mut writer = Command::new(env::current_exe().unwrap())
        .args(["--exact", "writer", "--nocapture"])
        .env(FOLDER, folder)
        .env(SEED, seed.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(writer.stderr.take().unwrap()).lines();
    let mut said = Vec::new();
    // Zero calls too: then it dies while it opens the log.
    for _ in 0..random.below(12) {
        said.push(lines.next().expect("the writer goes on").unwrap());
    }
    // sleep-ok: the random moment itself; nothing is waited for
    std::thread::sleep(Duration::from_micros(random.below(15_000)));
    writer.kill().unwrap();
    writer.wait().unwrap();
    said.extend(lines.map(|line| line.unwrap()));
    for line in &said {
        assert!(line.starts_with("done "), "the writer failed: {said:#?}");
    }
    said
}

/// What a follower keeps, from the changes alone.
#[derive(Default)]
struct Copy {
    at: Option<Position>,
    chats: BTreeMap<String, Chat>,
    rows: BTreeMap<(String, i64), Row>,
}

impl Copy {
    fn follow(&mut self, log: &Log, limit: usize) {
        loop {
            let step = log.changes(self.at.as_ref(), limit, usize::MAX).unwrap();
            for change in step.changes {
                match change {
                    Change::Chat { chat, .. } => {
                        self.chats.insert(chat.id.clone(), chat);
                    }
                    Change::Row(row) => {
                        self.rows.insert((row.chat.clone(), row.key), row);
                    }
                    Change::Gone(Gone { chat, .. }) => {
                        self.chats.remove(&chat);
                        self.rows.retain(|(of, _), _| *of != chat);
                    }
                }
            }
            self.at = Some(step.to);
            if !step.more {
                return;
            }
        }
    }
}

#[test]
fn killed_at_random_moments_it_keeps_every_acknowledged_row_once() {
    let folder = tempfile::tempdir().unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let seed = env::var(SEED).map_or(now.as_nanos() as u64 | 1, |seed| seed.parse().unwrap());
    println!("{SEED}={seed}");
    let mut random = Random(seed);
    let mut copy = Copy::default();
    // Message to its last state said; then how far the session was read; then chats deleted.
    let mut messages: HashMap<String, State> = HashMap::new();
    let (mut read_to, mut deleted) = (0, Vec::new());
    for round in 1..=ROUNDS {
        for line in killed(folder.path(), seed.wrapping_add(round), &mut random) {
            let (what, which) = line["done ".len()..].split_once(' ').unwrap();
            let which = which.to_owned();
            match what {
                "waiting" => drop(messages.insert(which, State::Waiting)),
                "given" => drop(messages.insert(which, State::Given)),
                "read-by-agent" => drop(messages.insert(which, State::Read)),
                "read" => read_to = which.parse().unwrap(),
                "deleted" => deleted.push(which),
                _ => {}
            }
        }
        // The killed process is gone, so its lock is too.
        let log = Log::open(folder.path(), ROOM).unwrap();
        log.check().unwrap();
        copy.follow(&log, 1 + random.below(40) as usize);
        let page = match log.page("main", None, usize::MAX) {
            Err(Error::NoChat) if messages.is_empty() && read_to == 0 => continue,
            page => page.unwrap(),
        };

        // Places without a hole, and each message there once, at least as far as was said.
        for (place, row) in (1..).zip(&page.rows) {
            assert_eq!(row.n, Some(place));
        }
        let rows = || page.rows.iter().chain(&page.waiting);
        let mut sent: HashMap<&str, State> = HashMap::new();
        for row in rows() {
            if let Some(request) = &row.request {
                assert_eq!(&row.text, request);
                assert_eq!(sent.insert(request, row.state.unwrap()), None);
            }
        }
        let order = [State::Waiting, State::Given, State::Read];
        let far = |state: &State| order.iter().position(|one| one == state);
        for (request, said) in &messages {
            assert!(far(&sent[request.as_str()]) >= far(said), "{request}");
        }

        // The session's lines are there up to exactly the saved offset: rows and offset are one.
        let offset = log.read_to("main", "session").unwrap().offset;
        assert!(offset >= read_to);
        let lines = rows().filter_map(|row| row.source.as_ref()?.id.strip_prefix("line-"));
        let lines: Vec<i64> = lines.map(|line| line.parse().unwrap()).collect();
        assert_eq!(lines, (0..offset).collect::<Vec<_>>());
        for file in rows().flat_map(|row| &row.files) {
            let bytes = log
                .file(&file.hash)
                .unwrap()
                .expect("a row's file is there");
            assert_eq!(bytes.len() as i64, file.size);
        }

        for chat in &deleted {
            assert!(matches!(log.chat(chat), Err(Error::Gone)));
        }

        // The follower holds what the log holds, and no more.
        let chats = log.chats().unwrap();
        let by_id = chats.iter().map(|chat| (chat.id.clone(), chat.clone()));
        assert_eq!(copy.chats, by_id.collect());
        let mut there = BTreeMap::new();
        for chat in &chats {
            let page = log.page(&chat.id, None, usize::MAX).unwrap();
            for row in page.rows.into_iter().chain(page.waiting) {
                there.insert((row.chat.clone(), row.key), row);
            }
        }
        assert!(copy.rows == there, "round {round}: the copy differs");
    }
    assert!(messages.len() > 5 && read_to > 0, "it wrote something");
}
