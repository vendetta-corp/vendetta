//! Random walks of a chat as its log, its live messages and the connection change: drawn on from
//! the last drawing, it is what it is drawn from nothing. Replies are left out: a row drawn before
//! what it replies to was named by a live message keeps naming that by its row.

use super::*;
use crate::log::LogBook;
use serde_json::{Value, json};

const WALKS: u64 = 60;
const STEPS: usize = 150;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 11) % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// One chat's log as its server has it.
struct Log {
    chat: &'static str,
    rows: BTreeMap<u64, Value>,
    key: u64,
    rev: u64,
    epoch: u64,
    before: Vec<Value>,
}
impl Log {
    fn new(chat: &'static str) -> Self {
        Self {
            chat,
            rows: BTreeMap::new(),
            key: 0,
            rev: 0,
            epoch: 1,
            before: vec![],
        }
    }
    fn at(&self) -> Value {
        json!({"epoch": format!("e{}", self.epoch), "rev": self.rev, "seen": self.rev, "before": self.before})
    }
    fn placed(&self) -> Vec<u64> {
        let mut all: Vec<(u64, u64)> = self
            .rows
            .values()
            .filter_map(|r| Some((r["n"].as_u64()?, r["key"].as_u64()?)))
            .collect();
        all.sort();
        all.into_iter().map(|(_, k)| k).collect()
    }
    fn content(&self, r: &mut Rng, key: u64, text: &str) -> Value {
        let ts = key * 1000;
        let kind = r.below(20);
        let msg = |from: &str, format: &str, text: &str| json!({"id": format!("{}.{key}", self.chat), "topic": self.chat, "from": from, "ts": ts, "kind": "text", "text": text, "format": format});
        let mut row = json!({"chat": self.chat, "key": key, "ts": ts, "source": format!("s{key}")});
        let other = |r: &mut Rng| 1 + r.below(key.max(2) - 1);
        match kind {
            0..=2 => {
                row["kind"] = json!("message");
                row["message"] = msg("owner", "plain", text);
                if r.chance(30) {
                    row["request"] = json!(format!("p{key}"));
                }
            }
            3..=4 => {
                row["kind"] = json!("reply");
                row["message"] = msg("agent", "markdown", text);
            }
            5..=6 => {
                row["kind"] = json!("reply");
                let mut m = msg("agent", "progress", "");
                m["responses"] = json!([text]);
                row["message"] = m;
            }
            7 => {
                row["kind"] = json!("thinking");
                let mut m = msg("agent", "progress", "");
                m["responses"] = json!([text]);
                m["thinking"] = json!([0]);
                row["message"] = m;
            }
            8..=12 => {
                row["kind"] = json!("tool");
                row["name"] = json!("Bash");
                if r.chance(80) {
                    row["line"] = json!(format!("⏺ Bash({text})"));
                }
                row["source"] = json!(format!("k{key}"));
                if r.chance(50) {
                    row["failed"] = json!(r.chance(50));
                }
            }
            13 => {
                row["kind"] = json!("question");
                row["name"] = json!("Which?");
                row["source"] = json!(format!("k{key}"));
                if r.chance(60) {
                    row["message"] = msg("agent", "markdown", text);
                }
            }
            14 => {
                let o = other(r);
                row["kind"] = json!("decision");
                if r.chance(80) {
                    row["about"] = json!(o);
                }
                row["decision"] = json!({"call": format!("k{o}"), "allowed": r.chance(50), "by": if r.chance(50) { "owner" } else { "rule" }});
            }
            15 => {
                row["kind"] = json!("notice");
                row["name"] = json!("interrupted");
            }
            16 => {
                row["kind"] = json!("notice");
                row["name"] = json!("woken");
            }
            17 => {
                row["kind"] = json!("notice");
                row["name"] = json!("compacted");
            }
            18 => {
                row["kind"] = json!("file");
                row["files"] = json!([{"hash": format!("h{key}"), "size": 4, "mime": "image/png"}]);
            }
            _ => {
                row["kind"] = json!("message");
                row["erased"] = json!(true);
            }
        }
        if r.chance(8) {
            row.as_object_mut().unwrap().remove("source");
        }
        row
    }
    fn put(&mut self, mut row: Value) {
        self.rev += 1;
        row["rev"] = json!(self.rev);
        self.rows.insert(row["key"].as_u64().unwrap(), row);
    }
    fn change(&mut self, r: &mut Rng) -> String {
        let placed = self.placed();
        let next = placed.len() as u64 + 1;
        match r.below(20) {
            0..=9 => {
                self.key += 1;
                let mut row = self.content(r, self.key, &format!("w{}", self.key));
                row["n"] = json!(next);
                self.put(row);
                format!("row {}", self.key)
            }
            10..=11 => {
                self.key += 1;
                let k = self.key;
                let mut row = self.content(r, k, &format!("q{k}"));
                row["kind"] = json!("message");
                row["state"] = json!("waiting");
                row["request"] = json!(format!("p{k}"));
                row["message"] = json!({"id": format!("{}.{k}", self.chat), "topic": self.chat, "from": "owner", "ts": k * 1000, "kind": "text", "text": format!("q{k}"), "format": "plain"});
                self.put(row);
                format!("waiting {k}")
            }
            12..=14 => {
                let waits: Vec<Value> = self
                    .rows
                    .values()
                    .filter(|r| r.get("n").is_none())
                    .cloned()
                    .collect();
                if waits.is_empty() {
                    return "-".into();
                }
                let mut row = waits[r.below(waits.len() as u64) as usize].clone();
                row["n"] = json!(next);
                row["state"] = json!("read");
                let k = row["key"].clone();
                self.put(row);
                format!("{k} placed")
            }
            15..=17 if !placed.is_empty() => {
                // near the end mostly
                let back = if r.chance(50) {
                    r.below(4.min(placed.len() as u64))
                } else {
                    r.below(placed.len() as u64)
                };
                let k = placed[placed.len() - 1 - back as usize];
                let n = self.rows[&k]["n"].clone();
                let was = self.rows[&k].clone();
                let mut row = if r.chance(50) {
                    let mut w = was;
                    if w["message"]["text"].as_str().is_some_and(|t| !t.is_empty()) {
                        w["message"]["text"] = json!(format!("changed{}", self.rev));
                    } else if w.get("line").is_some() {
                        w["line"] = json!(format!("⏺ Bash(changed{})", self.rev));
                    }
                    w
                } else if r.chance(50) {
                    let mut w = was;
                    w["erased"] = json!(true);
                    w.as_object_mut().unwrap().remove("message");
                    w
                } else {
                    let mut w = was;
                    w["failed"] = json!(true);
                    w
                };
                row["n"] = n;
                self.put(row);
                format!("{k} changed")
            }
            19 if placed.len() > 1 => {
                // one put in between
                let a = r.below(placed.len() as u64) as usize;
                for k in &placed[a..] {
                    let mut row = self.rows[k].clone();
                    row["n"] = json!(row["n"].as_u64().unwrap() + 1);
                    self.put(row);
                }
                self.key += 1;
                let mut row = self.content(r, self.key, &format!("between{}", self.key));
                row["n"] = json!(a + 1);
                self.put(row);
                format!("{} put in at {}", self.key, a + 1)
            }
            _ => "-".into(),
        }
    }
}
fn message(r: &mut Rng, log: &Log, id: u64) -> Value {
    let near = |r: &mut Rng| log.key.saturating_sub(r.below(12)) + r.below(5);
    let o = near(r);
    let ts = (o + r.below(3)) as i64 * 1000;
    let chat = if r.chance(93) { log.chat } else { "zz" };
    let said = |r: &mut Rng, o: u64| if r.chance(15) { 0 } else { o as i64 * 1000 };
    let mut m = json!({"id": id.to_string(), "topic": "t", "from": "agent", "ts": ts, "kind": "text", "text": format!("live{id}.{}", r.below(1000)), "format": "markdown", "log_chat": chat});
    match r.below(12) {
        0..=4 => {
            let k = 1 + r.below(4);
            let (mut res, mut src, mut sd, mut th) = (vec![], vec![], vec![], vec![]);
            for i in 0..k {
                let p = o + i;
                match r.below(3) {
                    0 => {
                        let line =
                            format!("⏺ Bash(w{p}){}k{p}{}", wire::EDIT_MARK, wire::EDIT_MARK);
                        res.push(line);
                        src.push(String::new());
                    }
                    x => {
                        if x == 1 && r.chance(40) {
                            th.push(i);
                        }
                        res.push(format!("w{p}"));
                        src.push(format!("s{p}"));
                    }
                }
                sd.push(said(r, p));
            }
            m["format"] = json!("progress");
            m["text"] = json!(if r.chance(50) { "" } else { "Working" });
            m["responses"] = json!(res);
            m["sources"] = json!(src);
            m["said"] = json!(sd);
            if !th.is_empty() {
                m["thinking"] = json!(th);
            }
            if r.chance(20) {
                m["interrupted"] = json!(true);
            }
        }
        5 => {
            m["sources"] = json!([format!("s{o}")]);
            m["said"] = json!([said(r, o)]);
            if r.chance(20) {
                m["interrupted"] = json!(true);
            }
        }
        6..=7 => {
            m["from"] = json!("owner");
            m["format"] = json!("plain");
            m["sources"] = json!([format!("s{o}")]);
            m["said"] = json!([said(r, o)]);
            if r.chance(30) {
                m["kind"] = json!("image");
                m["blobs"] = json!([{"id": format!("b{id}"), "mime": "image/png", "size": 5}]);
            }
            if r.chance(40) {
                m["receipt"] = json!(if r.chance(50) { "waiting" } else { "read" });
            }
            // Sent by an app, and maybe not named yet.
            if r.chance(50) {
                m["client_id"] = json!(format!("p{o}"));
                if r.chance(50) {
                    m.as_object_mut().unwrap().remove("sources");
                    m.as_object_mut().unwrap().remove("log_chat");
                }
            }
        }
        8 => {
            m["call"] = json!(format!("k{o}"));
            m["approval"] = json!({"tool": "Bash", "code": "x", "decision": "closed"});
        }
        9 => {
            m["call"] = json!(format!("k{o}"));
            m["approval"] = json!({"tool": "Bash", "code": "x"});
            if r.chance(80) {
                m["buttons"] = json!([[{"text": "Yes", "data": "y"}]]);
            }
        }
        10 => {} // a notice with no row
        _ => {
            m["id"] = json!(format!("local-{o}"));
            m["from"] = json!("owner");
            m["format"] = json!("plain");
            m["client_id"] = json!(format!("p{o}"));
            m.as_object_mut().unwrap().remove("log_chat");
        }
    }
    m
}
/// A live message changes as a server changes it: it gets more, or is closed.
fn grown(r: &mut Rng, mut m: Value) -> Value {
    if m["format"] == "progress" {
        let last = m["said"]
            .as_array()
            .and_then(|a| a.last().cloned())
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            / 1000;
        let p = if last == 0 { return m } else { last as u64 + 1 };
        let tool = r.chance(50);
        m["responses"].as_array_mut().unwrap().push(json!(if tool {
            format!("⏺ Bash(w{p}){}k{p}{}", wire::EDIT_MARK, wire::EDIT_MARK)
        } else {
            format!("w{p}")
        }));
        m["sources"].as_array_mut().unwrap().push(json!(if tool {
            String::new()
        } else {
            format!("s{p}")
        }));
        m["said"].as_array_mut().unwrap().push(json!(p * 1000));
        if r.chance(20) {
            m["interrupted"] = json!(true);
        }
    } else if m.get("approval").is_some() {
        m.as_object_mut().unwrap().remove("buttons");
        m["approval"]["decision"] = json!("closed");
    } else if m["from"] == "owner" {
        m.as_object_mut().unwrap().remove("receipt");
        m["delivery"] = json!("read");
    } else {
        m["text"] = json!(format!("edited{}", r.below(1000)));
    }
    m
}
fn answer(logs: &[Log; 2], ask: &crate::log::Ask, page: usize) -> Option<Value> {
    // One log per chat here; both computers are named after their chat.
    let args = serde_json::to_value(&ask.args).unwrap();
    let of = |worker: &Value| {
        logs.iter()
            .find(|l| Some(format!("w{}", l.chat).as_str()) == worker.as_str())
    };
    Some(match ask.action {
        "computers" => {
            json!({"computers": logs.iter().map(|l| json!({"worker": format!("w{}", l.chat), "name": l.chat, "at": l.at()})).collect::<Vec<_>>()})
        }
        "chats" => json!({"chats": []}),
        "page" => {
            let log = of(&args["worker"])?;
            let placed = log.placed();
            let before = args["before"].as_u64().unwrap_or(u64::MAX);
            let up: Vec<&Value> = placed
                .iter()
                .map(|k| &log.rows[k])
                .filter(|r| r["n"].as_u64().unwrap() < before)
                .collect();
            let from = up.len().saturating_sub(page);
            let mut rows: Vec<Value> = up[from..].iter().map(|r| (*r).clone()).collect();
            if args.get("before").is_none_or(Value::is_null) {
                rows.extend(log.rows.values().filter(|r| r.get("n").is_none()).cloned());
            }
            json!({"rows": rows, "more": from > 0, "at": log.at()})
        }
        "changes" => {
            let log = of(&args["worker"])?;
            if args["at"]["epoch"] != json!(format!("e{}", log.epoch)) {
                return Some(json!({"anew": true, "at": log.at()}));
            }
            let since = args["at"]["rev"].as_u64().unwrap();
            let open = args["open"]
                .as_array()
                .is_some_and(|o| o.contains(&json!(log.chat)));
            let mut rows: Vec<Value> = log
                .rows
                .values()
                .filter(|r| open && r["rev"].as_u64().unwrap() > since)
                .cloned()
                .collect();
            rows.sort_by_key(|r| r["rev"].as_u64());
            json!({"at": log.at(), "rows": rows})
        }
        _ => return None,
    })
}
#[test]
fn drawn_on_is_drawn_anew() {
    let mut drawn_on = 0;
    for seed in 1..=WALKS {
        let mut r = Rng(seed * 104_729 + 7);
        let mut logs = [Log::new("c"), Log::new("d")];
        let grow = 10 + r.below(60);
        for _ in 0..grow {
            logs[0].change(&mut r);
        }
        for _ in 0..5 {
            logs[1].change(&mut r);
        }
        let mut books = [LogBook::default(), LogBook::default()];
        let mut kept = Composed::default();
        let mut asks: Vec<crate::log::Ask> = vec![];
        let mut live: Vec<Value> = vec![];
        let (mut now, mut next_id, mut at, mut running) = (1_000_000i64, 100u64, 0usize, false);
        let page = [4, 9, 20, 50][r.below(4) as usize];
        for b in &mut books {
            b.connected();
            b.open("wc", "c");
            b.open("wd", "d");
        }
        let mut told: Vec<String> = vec![];
        for _ in 0..STEPS {
            let what = match r.below(24) {
                0..=6 => {
                    let i = if r.chance(85) { at } else { 1 - at };
                    let s = logs[i].change(&mut r);
                    let w = format!("w{}", logs[i].chat);
                    if r.chance(80) {
                        for b in &mut books {
                            b.told(Some(&w));
                        }
                    }
                    s
                }
                7..=9 => {
                    next_id += 1;
                    live.push(message(&mut r, &logs[at], next_id));
                    if live.len() > 9 {
                        live.remove(0);
                    }
                    "says".into()
                }
                10..=11 if !live.is_empty() => {
                    let i = r.below(live.len() as u64) as usize;
                    let id = live[i]["id"].clone();
                    let mut m = grown(&mut r, live[i].clone());
                    if !id.as_str().unwrap().starts_with("local")
                        && !m["id"].as_str().unwrap().starts_with("local")
                    {
                        m["id"] = id.clone();
                        if r.chance(40) {
                            m["edits"] = json!([{"key": format!("k{}", logs[at].key.saturating_sub(r.below(8))), "status": "applied", "files": [{"path": "b", "added": r.below(9), "removed": 0, "lines": []}]}]);
                            m["edits_link"] = json!(format!("l{}", r.below(3)));
                        }
                        live[i] = m;
                    }
                    format!("live {id} changed")
                }
                12 if !live.is_empty() => {
                    let i = r.below(live.len() as u64) as usize;
                    live.remove(i);
                    "live one goes".into()
                }
                13 if r.chance(30) => {
                    live.clear();
                    "live anew".into()
                }
                14 if r.chance(50) => {
                    for b in &mut books {
                        b.connected();
                    }
                    asks.clear();
                    "reconnect".into()
                }
                15 => {
                    for b in &mut books {
                        b.older("wc", "c");
                    }
                    "older".into()
                }
                16 if r.chance(25) => {
                    let l = &mut logs[at];
                    let was = l.epoch;
                    let rev = l.rev;
                    l.before
                        .push(json!({"epoch": format!("e{was}"), "until": rev}));
                    l.epoch += 1;
                    for b in &mut books {
                        b.told(None);
                    }
                    "new log".into()
                }
                17 if r.chance(25) => {
                    let l = logs[at].chat;
                    for b in &mut books {
                        b.close(&format!("w{l}"), l);
                        b.open(&format!("w{l}"), l);
                    }
                    "closed and opened".into()
                }
                18 if r.chance(20) => {
                    at = 1 - at;
                    "another chat".into()
                }
                19 => {
                    now += [500, 4000, 30_000, 70_000][r.below(4) as usize];
                    "time".into()
                }
                20 => {
                    running = !running;
                    "running".into()
                }
                _ => {
                    // answers
                    let mine = books[0].asks();
                    let other = books[1].asks();
                    assert_eq!(mine.len(), other.len());
                    asks.extend(mine);
                    while !asks.is_empty() && r.chance(75) {
                        let ask = asks.remove(r.below(asks.len() as u64) as usize);
                        if r.chance(6) {
                            for b in &mut books {
                                b.failed(&ask.id, Some("no"));
                                b.again();
                            }
                            continue;
                        }
                        if let Some(a) = answer(&logs, &ask, page) {
                            let a = a.to_string();
                            for b in &mut books {
                                b.answered(&ask.id, &a);
                            }
                        }
                        let mine = books[0].asks();
                        books[1].asks();
                        asks.extend(mine);
                    }
                    "answers".into()
                }
            };
            told.push(what);
            now += 100;
            if r.chance(25) {
                continue;
            }
            let messages: Vec<Message> = live
                .iter()
                .filter_map(|m| Message::from_json(m.clone()))
                .collect();
            let log = ChatInLog {
                worker: format!("w{}", logs[at].chat),
                chat: logs[at].chat.into(),
            };
            let mut anew = Composed::default();
            tests::DRAWN.with(|d| d.set(0));
            books[0].live(&log, "t", (&messages, 0, &[]), running, now, &mut kept);
            let on = tests::DRAWN.with(|d| d.replace(0));
            books[1].live(&log, "t", (&messages, 0, &[]), running, now, &mut anew);
            let whole = tests::DRAWN.with(|d| d.get());
            drawn_on += usize::from(on < whole);
            let last = &told[told.len().saturating_sub(8)..];
            let says =
                |drawn: &Composed| (drawn.messages.clone(), drawn.lines.clone(), drawn.again_ms);
            assert_eq!(says(&kept), says(&anew), "walk {seed}, after {last:?}");
        }
    }
    assert!(drawn_on > 1000, "most are drawn on: {drawn_on}");
}
