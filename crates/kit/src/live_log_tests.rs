use super::*;
use crate::{
    rows::{RowsOptions, chat_rows},
    transcript::ViewMode,
};
use serde_json::{Value, json};

fn row(key: u64, kind: &str, source: &str) -> LogRow {
    LogRow {
        chat: "c".into(),
        key,
        n: Some(key),
        kind: kind.into(),
        ts: key as i64 * 1000,
        source: (!source.is_empty()).then(|| source.into()),
        ..LogRow::default()
    }
}

fn said(key: u64, kind: &str, source: &str, text: &str) -> LogRow {
    let from = match kind {
        "message" => wire::Sender::Owner,
        _ => wire::Sender::Agent,
    };
    let row = row(key, kind, source);
    let id = format!("c.{key}");
    let mut message = wire::Message::new(
        id,
        Some("c".into()),
        from,
        row.ts,
        wire::Kind::Text,
        text.into(),
    );
    match kind {
        "reply" => message.format = wire::TextFormat::Markdown,
        "interim" => {
            message.format = wire::TextFormat::Progress;
            message.responses = vec![std::mem::take(&mut message.text)];
        }
        _ => {}
    }
    LogRow {
        message: Some(message),
        kind: kind.replace("interim", "reply"),
        ..row
    }
}

fn call(key: u64, source: &str, line: &str) -> LogRow {
    LogRow {
        line: Some(line.into()),
        ..row(key, "tool", source)
    }
}

fn notice(key: u64, what: &str) -> LogRow {
    LogRow {
        name: Some(what.into()),
        ..row(key, "notice", "")
    }
}

fn live(value: Value) -> Message {
    let mut whole = json!({"topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": "",
        "format": "markdown", "log_chat": "c"});
    let fields = value.as_object().unwrap().clone();
    whole.as_object_mut().unwrap().extend(fields);
    Message::from_json(whole).expect("a message")
}

fn turn(id: &str, responses: Value, sources: Value, said: Value) -> Message {
    live(
        json!({"id": id, "format": "progress", "responses": responses, "sources": sources, "said": said}),
    )
}

thread_local! {
    /// How many rows were drawn.
    pub(super) static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One chat, drawn again and again.
struct Drawing {
    memory: Memory,
    drawn: Composed,
    /// As of the last drawing, each with a `rev` of its own.
    rows: BTreeMap<u64, LogRow>,
    rev: u64,
    answered: bool,
    stand: Stand,
    running: bool,
    now_ms: i64,
    /// A row that changes keeps its `rev`, as one the server adds a file to.
    keeps_revs: bool,
    /// Up to which message none names a row it has.
    unnamed: u64,
    /// What its agent writes: block, text, source.
    written: Vec<Written>,
}

impl Drawing {
    fn new() -> Self {
        Self {
            memory: Memory::default(),
            drawn: Composed::default(),
            rows: BTreeMap::new(),
            rev: 0,
            answered: true,
            stand: Stand {
                read: true,
                ..Stand::default()
            },
            running: true,
            now_ms: 1_000_000,
            keeps_revs: false,
            unnamed: 0,
            written: Vec::new(),
        }
    }

    /// Draws on from the last drawing, which gives what drawing all anew does.
    fn compose(&mut self, rows: &[LogRow], live: &[Message]) -> Composed {
        let log = ChatInLog {
            worker: "w".into(),
            chat: "c".into(),
        };
        let mut now = BTreeMap::new();
        for row in rows {
            let rev = self.rows.get(&row.key).map_or(0, |was| was.rev);
            let as_was = LogRow { rev, ..row.clone() };
            if self.rows.get(&row.key) != Some(&as_was) {
                self.rev += 1;
                let rev = if self.keeps_revs { rev } else { self.rev };
                now.insert(row.key, LogRow { rev, ..as_was });
            } else {
                now.insert(row.key, as_was);
            }
        }
        let stamp = match now == self.rows {
            true => self.rev,
            false => {
                self.rev += 1;
                self.rev
            }
        };
        self.rows = now;
        let source = Source {
            log: &log,
            topic: "t",
            rows: &self.rows,
            stamp,
            stand: &self.stand,
            answered: self.answered,
            live,
            unnamed: self.unnamed,
            written: &self.written,
            running: self.running,
            now_ms: self.now_ms,
        };
        let (mut memory, mut anew) = (self.memory.clone(), Composed::default());
        compose(&mut self.memory, &mut self.drawn, &source);
        compose(&mut memory, &mut anew, &source);
        assert_eq!(self.drawn.messages, anew.messages);
        assert_eq!(self.drawn.lines, anew.lines);
        assert_eq!(self.drawn.again_ms, anew.again_ms);
        // As the engine does.
        let drawn = &self.drawn;
        self.written.retain(|block| drawn.is_written(&block.block));
        self.drawn.clone()
    }

    fn writes(&mut self, block: &str, text: &str, source: Option<&str>) {
        self.written.retain(|held| held.block != block);
        self.written.push(Written {
            block: block.into(),
            text: text.into(),
            source: source.map(str::to_owned),
            settled: 0,
        });
    }

    /// Each message as `ID: text`, and each line under it as `- lead what`.
    fn says(&mut self, rows: &[LogRow], live: &[Message]) -> Vec<String> {
        let composed = self.compose(rows, live);
        let drawn = chat_rows(&composed.messages, &options(ViewMode::All));
        let lines = composed.lines(&drawn);
        let under = |after: Option<&str>| {
            let lines = lines
                .iter()
                .filter(move |line| line.after.as_deref() == after);
            lines
                .map(|line| {
                    format!("- {} {}", line.lead, line.what)
                        .trim_end()
                        .to_owned()
                })
                .collect::<Vec<_>>()
        };
        let mut says = under(None);
        for message in &drawn.shown {
            let text = message.text.replace("\n\n", " // ").replace('\n', " / ");
            let mark = if message.unlogged { " (no row)" } else { "" };
            says.push(format!("{}: {text}{mark}", message.id));
            says.extend(under(Some(&message.id)));
        }
        says
    }
}

fn options(mode: ViewMode) -> RowsOptions {
    RowsOptions {
        rows: usize::MAX,
        show_thinking: true,
        show_tool_calls: true,
        show_live_diffs: true,
        running: true,
        mode,
    }
}

const M: char = wire::EDIT_MARK;

#[test]
fn a_piece_goes_when_its_row_is_here_and_nothing_moves() {
    let mut chat = Drawing::new();
    let asked = said(1, "message", "u1", "Go");
    let running = turn(
        "40",
        json!([
            "Looking.",
            format!("⏺ Read(a){M}k1{M}\n⏺ Bash(b){M}k2{M}"),
            "Done looking."
        ]),
        json!(["a/0", "", "a/1"]),
        json!([2000, 2500, 3000]),
    );
    let expected = [
        "c.1: Go",
        "40~0: Looking. // ⏺ Read(a) / ⏺ Bash(b)",
        "40~2: Done looking.",
    ];
    let mut rows = vec![asked];
    let live = [running];
    assert_eq!(chat.says(&rows, &live), expected);
    // Each part's row by itself, also a call's before the words around it are passed.
    for row in [
        said(2, "interim", "a/0", "Looking."),
        call(3, "k1", "⏺ Read(a)"),
        call(4, "k2", "⏺ Bash(b)"),
        said(5, "interim", "a/1", "Done looking."),
    ] {
        rows.push(row);
        assert_eq!(chat.says(&rows, &live), expected);
    }
    // The next turn's message may take its place: the rows stay under the IDs they had.
    assert_eq!(chat.says(&rows, &[]).first().unwrap(), "c.1: Go");
    let kept = chat.compose(&rows, &live);
    assert_eq!(kept.messages[1].row.as_deref(), Some("c.2"));
    assert_eq!(kept.messages[1].topic.as_deref(), Some("t"));
}

#[test]
fn a_piece_is_never_matched_by_its_words() {
    let mut chat = Drawing::new();
    let rows = [said(1, "reply", "a/0", "Done.")];
    let live = [live(
        json!({"id": "50", "text": "Done.", "sources": ["b/0"], "said": [2000]}),
    )];
    assert_eq!(chat.says(&rows, &live), ["c.1: Done.", "50: Done."]);
}

#[test]
fn a_piece_whose_row_never_comes_is_passed_by_a_later_ones() {
    let mut chat = Drawing::new();
    let live = [
        turn(
            "40",
            json!(["Lost.", "Kept."]),
            json!(["a/0", "a/1"]),
            json!([1500, 2000]),
        ),
        live(json!({"id": "41", "text": "A lost reply.", "sources": ["a/2"], "said": [2500]})),
        turn("42", json!(["Next."]), json!(["b/0"]), json!([4000])),
    ];
    let first = said(1, "message", "u1", "Go");
    let mut rows = vec![first, said(2, "interim", "a/1", "Kept.")];
    assert_eq!(
        chat.says(&rows, &live),
        ["c.1: Go", "c.2: Kept.", "41: A lost reply.", "42~0: Next."]
    );
    rows.push(said(4, "interim", "b/0", "Next."));
    assert_eq!(
        chat.says(&rows, &live),
        [
            "c.1: Go",
            "c.2: Kept.",
            "41: A lost reply. (no row)",
            "42~0: Next."
        ]
    );
    // It came after all: its place is its row's.
    rows.push(said(3, "reply", "a/2", "A lost reply."));
    assert_eq!(
        chat.says(&rows, &live),
        ["c.1: Go", "c.2: Kept.", "41: A lost reply.", "42~0: Next."]
    );
}

#[test]
fn what_has_no_row_is_settled_once_the_chat_was_quiet_for_a_minute() {
    let mut chat = Drawing::new();
    chat.running = false;
    let live = [
        turn("40", json!(["Lost."]), json!(["a/0"]), json!([1500])),
        live(json!({"id": "41", "text": "Reply.", "sources": ["a/1"]})),
        live(
            json!({"id": "42", "from": "owner", "format": "plain", "text": "And?", "sources": ["u"]}),
        ),
    ];
    let shown = ["40~0: Lost.", "41: Reply.", "42: And?"];
    assert_eq!(chat.says(&[], &live), shown);
    chat.now_ms += 20_000;
    assert_eq!(chat.compose(&[], &live).again_ms, Some(40_000));
    // Not while its rows aren't read to the newest.
    chat.now_ms += 40_000;
    chat.stand.catching_up = true;
    assert_eq!(chat.says(&[], &live), shown);
    assert_eq!(chat.compose(&[], &live).again_ms, None);
    chat.stand.catching_up = false;
    let settled = ["41: Reply. (no row)", "42: And? (no row)"];
    assert_eq!(chat.says(&[], &live), settled);
    assert_eq!(chat.compose(&[], &live).again_ms, None);
    // Also when it runs again, and each for a minute from when it came.
    chat.running = true;
    let next = self::live(json!({"id": "43", "text": "Next.", "sources": ["a/2"]}));
    let live = [&live[..], &[next]].concat();
    chat.says(&[], &live[..3]);
    chat.running = false;
    chat.says(&[], &live[..3]);
    chat.now_ms += 60_000;
    assert_eq!(chat.says(&[], &live)[2], "43: Next.");
    chat.now_ms += 60_000;
    assert_eq!(chat.says(&[], &live)[2], "43: Next. (no row)");
}

#[test]
fn no_minute_passes_while_nothing_could_come() {
    let mut chat = Drawing::new();
    chat.running = false;
    let live = [live(
        json!({"id": "41", "text": "Reply.", "sources": ["a/1"]}),
    )];
    let shown = ["41: Reply."];
    assert_eq!(chat.says(&[], &live), shown);
    // The app slept: it was to draw after a minute.
    chat.now_ms += 3_600_000;
    assert_eq!(chat.says(&[], &live), shown);
    chat.now_ms += 59_000;
    // A new connection, whose changes are not read yet.
    chat.answered = false;
    assert_eq!(chat.says(&[], &live), shown);
    chat.now_ms += 60_000;
    assert_eq!(chat.says(&[], &live), shown);
    chat.answered = true;
    assert_eq!(chat.compose(&[], &live).again_ms, Some(60_000));
    chat.now_ms += 60_000;
    assert_eq!(chat.says(&[], &live), ["41: Reply. (no row)"]);
}

#[test]
fn a_reply_without_a_row_stays_above_the_next_question() {
    let first = said(1, "message", "u1", "First?");
    let second = said(3, "message", "u2", "Second?");
    let reply = live(json!({"id": "41", "text": "One.", "sources": ["a/0"], "said": [2000]}));
    let asked = live(
        json!({"id": "42", "from": "owner", "format": "plain", "text": "Second?",
        "sources": ["u2"], "said": [3000]}),
    );
    let after = ["c.1: First?", "41: One. (no row)", "42: Second?"];
    // Marked after a minute, then the next is asked.
    let mut chat = Drawing::new();
    chat.running = false;
    let rows = std::slice::from_ref(&first);
    chat.says(rows, std::slice::from_ref(&reply));
    chat.now_ms += 60_000;
    let marked = chat.says(rows, std::slice::from_ref(&reply));
    assert_eq!(marked, after[..2]);
    chat.running = true;
    let live = [reply, asked];
    assert_eq!(chat.says(rows, &live), after);
    let rows = [first, second];
    assert_eq!(chat.says(&rows, &live), after);
    // Asked at once: the question's row passes it, also before it came live.
    let mut chat = Drawing::new();
    chat.says(&rows[..1], &live);
    assert_eq!(chat.says(&rows, &live), after);
    let mut chat = Drawing::new();
    let early = ["c.1: First?", "41: One. (no row)", "c.3: Second?"];
    assert_eq!(chat.says(&rows, &live[..1]), early);
}

#[test]
fn a_word_more_draws_no_row_again() {
    let mut chat = Drawing::new();
    let mut rows: Vec<_> = (1..=500)
        .map(|n| match n % 10 {
            0 => said(n, "message", &format!("u{n}"), "Go on"),
            1 | 5 => said(n, "interim", &format!("a/{n}"), "Looking."),
            _ => call(n, &format!("k{n}"), "⏺ Bash(x)"),
        })
        .collect();
    let running = |words: &str| {
        let responses = json!(["Looking.", format!("⏺ Bash(x){M}k499{M}"), words]);
        let sources = json!(["a/495", "", "a/501"]);
        [turn("40", responses, sources, json!([1, 1, 501_000]))]
    };
    chat.compose(&rows, &running("One"));
    let drawn = |chat: &mut Drawing, rows: &[LogRow], words: &str| {
        DRAWN.set(0);
        chat.compose(rows, &running(words));
        // All of them once by the drawing it is compared to.
        DRAWN.get() - rows.len()
    };
    assert_eq!(drawn(&mut chat, &rows, "One more"), 0);
    rows.push(said(502, "reply", "a/9", "Done."));
    assert_eq!(drawn(&mut chat, &rows, "One more word"), 1);
    // A changed row, and those after it.
    rows[498].failed = Some(false);
    let some = drawn(&mut chat, &rows, "One more word");
    assert!((3..=20).contains(&some), "{some} rows");
}

#[test]
fn what_this_device_sent_goes_with_its_row() {
    let mut chat = Drawing::new();
    let mut sent = said(1, "message", "u1", "Mine");
    sent.request = Some("p".into());
    let own = [live(json!({"id": "local-p", "client_id": "p",
        "from": "owner", "format": "plain", "text": "Mine"}))];
    let mut waiting = sent.clone();
    (waiting.n, waiting.state) = (None, Some("waiting".into()));
    assert_eq!(chat.says(&[], &own), ["local-p: Mine"]);
    assert_eq!(chat.says(&[waiting], &own), ["c.1: Mine"]);
    assert_eq!(chat.says(&[sent], &own), ["c.1: Mine"]);
}

/// Numbers that look random, the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

/// A chat of turns, each part of which comes live, and as a row soon after, if ever, over
/// connections that end: `compose` compares each drawing with one made all anew.
#[test]
fn whatever_comes_or_never_does_all_stays_in_its_order() {
    for seed in 1..=60 {
        let mut dice = Dice(seed * 104_729);
        let mut chat = Drawing::new();
        let kinds: Vec<&str> = (0..3 + dice.below(3))
            .flat_map(|_| {
                let steps = (0..dice.below(5)).map(|_| ["tool", "interim"][dice.below(2) as usize]);
                let steps: Vec<_> = steps.collect();
                [&["message"], &steps[..], &["reply"]].concat()
            })
            .collect();
        let has_row: Vec<bool> = kinds
            .iter()
            .map(|kind| *kind == "message" || dice.below(100) >= 15)
            .collect();
        let source = |at: usize| format!("k{at}");
        let row = |at: usize| match kinds[at] {
            "tool" => call(at as u64 + 1, &source(at), &format!("⏺ T{at}")),
            kind => said(at as u64 + 1, kind, &source(at), &format!("T{at}")),
        };
        let (mut came, mut logged) = (0, 0);
        for _ in 0..90 {
            match dice.below(8) {
                0..=2 if came < kinds.len() => came += 1,
                3..=5 if chat.answered => logged = (logged + 1 + dice.below(3) as usize).min(came),
                6 => chat.now_ms += [1_000, 30_000, 70_000][dice.below(3) as usize],
                7 => chat.answered = !chat.answered,
                _ => continue,
            }
            chat.running = came > 0 && came < kinds.len() && kinds[came - 1] != "reply";
            chat.stand.catching_up = logged < came;
            let rows: Vec<_> = (0..logged).filter(|at| has_row[*at]).map(row).collect();
            let mut live: Vec<Message> = Vec::new();
            let mut at = 0;
            while at < came {
                let kind = kinds[at];
                let id = (100 + at).to_string();
                let ms = |at: usize| (at as i64 + 1) * 1000;
                if kind == "message" || kind == "reply" {
                    let from = if kind == "message" { "owner" } else { "agent" };
                    live.push(self::live(
                        json!({"id": id, "from": from, "text": format!("T{at}"),
                        "sources": [source(at)], "said": [ms(at)]}),
                    ));
                    at += 1;
                    continue;
                }
                let steps = (at..came).take_while(|at| ["tool", "interim"].contains(&kinds[*at]));
                let steps: Vec<usize> = steps.collect();
                let text = |at: &usize| match kinds[*at] {
                    "tool" => format!("⏺ T{at}{M}{}{M}", source(*at)),
                    _ => format!("T{at}"),
                };
                let named = |at: &usize| match kinds[*at] {
                    "tool" => String::new(),
                    _ => source(*at),
                };
                let texts: Vec<_> = steps.iter().map(text).collect();
                let sources: Vec<_> = steps.iter().map(named).collect();
                let said: Vec<_> = steps.iter().map(|at| ms(*at)).collect();
                live.push(turn(&id, json!(texts), json!(sources), json!(said)));
                at += steps.len();
            }
            let drawn = chat.compose(&rows, &live).messages;
            let words = drawn
                .iter()
                .flat_map(|message| message.text.split_whitespace());
            let shown: Vec<usize> = words
                .filter_map(|word| word.strip_prefix('T')?.parse().ok())
                .collect();
            assert!(
                shown.is_sorted_by(|one, next| one < next),
                "seed {seed}: {shown:?}"
            );
            let is_kept = |at: &usize| match *at < logged && has_row[*at] {
                true => true,
                false => *at < came && !["tool", "interim"].contains(&kinds[*at]),
            };
            let lost = (0..kinds.len()).find(|at| is_kept(at) && !shown.contains(at));
            assert_eq!(lost, None, "seed {seed}: {shown:?}");
            for message in drawn.iter().filter(|message| message.unlogged) {
                let at: usize = message.text[1..].parse().unwrap();
                assert!(!has_row[at], "seed {seed}: T{at} gets a row");
            }
        }
    }
}

#[test]
fn what_is_further_up_goes_by_when_it_was_said_alone() {
    let mut chat = Drawing::new();
    chat.stand.more = true;
    let rows = [said(5, "reply", "a/5", "Here.")];
    let live = [
        live(
            json!({"id": "30", "ts": 9_999_999, "text": "Further up.", "sources": ["a/1"], "said": [5000]}),
        ),
        live(json!({"id": "31", "ts": 1, "text": "Newer.", "sources": ["a/6"], "said": [5001]})),
        live(json!({"id": "32", "ts": 1, "text": "Unknown.", "sources": ["a/7"], "said": [0]})),
    ];
    assert_eq!(
        chat.says(&rows, &live),
        ["c.5: Here.", "31: Newer.", "32: Unknown."]
    );
}

#[test]
fn a_waiting_message_is_the_live_one_in_the_rows_place() {
    let mut chat = Drawing::new();
    let mut waiting = said(2, "message", "u2", "Then this");
    (waiting.n, waiting.state) = (None, Some("waiting".into()));
    let rows = [said(1, "message", "u1", "Go"), waiting.clone()];
    let live = [
        live(
            json!({"id": "50", "from": "owner", "format": "plain", "text": "Then this", "sources": ["u2"],
            "receipt": "waiting", "cancellable": true, "client_id": "p1"}),
        ),
        turn(
            "51",
            json!(["Still at the first."]),
            json!(["a/0"]),
            json!([3000]),
        ),
    ];
    let drawn = chat.compose(&rows, &live);
    let ids: Vec<_> = drawn.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["c.1", "51~0", "50", "51"]);
    assert!(drawn.messages[2].cancellable && drawn.messages[2].client_id.is_some());
    assert_eq!(drawn.messages[2].row.as_deref(), Some("c.2"));
    // Read: it has its place, and the same ID.
    waiting.n = Some(2);
    let read = [rows[0].clone(), waiting.clone()];
    assert_eq!(
        chat.says(&read, &live),
        ["c.1: Go", "50: Then this", "51~0: Still at the first."]
    );
    // Opened after the server forgot the live one, the row draws itself.
    waiting.n = None;
    assert_eq!(Drawing::new().says(&[waiting], &[]), ["c.2: Then this"]);
}

#[test]
fn a_message_its_agent_has_stands_above_what_came_after_with_no_place_for_its_row() {
    let row_of = |key: u64, source: &str, text: &str, state: &str| {
        let mut row = said(key, "message", source, text);
        (row.n, row.state) = (None, Some(state.into()));
        row
    };
    let sent = |id: &str, source: &str, text: &str, receipt: &str, ms: i64| {
        live(
            json!({"id": id, "from": "owner", "format": "plain", "text": text,
            "sources": [source], "said": [ms], "receipt": receipt}),
        )
    };
    let first = [row_of(1, "u1", "First?", "given")];
    let mut chat = Drawing::new();
    let asked = sent("50", "u1", "First?", "read", 1000);
    let one = turn("51", json!(["One."]), json!(["a/0"]), json!([2000]));
    let shown = ["50: First?", "51~0: One."];
    assert_eq!(chat.says(&first, &[asked.clone(), one.clone()]), shown);
    // The same opened anew, and with nothing known of when the reply was said.
    let anew = &mut Drawing::new();
    assert_eq!(anew.says(&first, &[asked.clone(), one.clone()]), shown);
    let unknown = turn("51", json!(["One."]), json!(["a/0"]), json!([0]));
    let anew = &mut Drawing::new();
    assert_eq!(anew.says(&first, &[asked.clone(), unknown]), shown);

    // One sent meanwhile stays last until its agent has it, and is then above what comes next.
    let rows = [first[0].clone(), row_of(2, "u2", "Second?", "waiting")];
    let waits = sent("52", "u2", "Second?", "waiting", 2500);
    let two = turn(
        "51",
        json!(["One.", "Two."]),
        json!(["a/0", "a/1"]),
        json!([2000, 3000]),
    );
    let shown = ["50: First?", "51~0: One.", "51~1: Two.", "52: Second?"];
    let live = [asked.clone(), two.clone(), waits];
    assert_eq!(chat.says(&rows, &live), shown);
    let read = sent("52", "u2", "Second?", "read", 2500);
    let live = [asked.clone(), two, read.clone()];
    assert_eq!(chat.says(&rows, &live), shown);
    let three = turn(
        "51",
        json!(["One.", "Two.", "Three."]),
        json!(["a/0", "a/1", "a/2"]),
        json!([2000, 3000, 4000]),
    );
    let live = [asked, three, read];
    let with = [&shown[..], &["51~2: Three."]].concat();
    assert_eq!(chat.says(&rows, &live), with);
    // Their rows come, and nothing moves.
    let rows = [
        said(1, "message", "u1", "First?"),
        said(3, "reply", "a/0", "One."),
        said(4, "reply", "a/1", "Two."),
        said(5, "message", "u2", "Second?"),
        said(6, "reply", "a/2", "Three."),
    ];
    assert_eq!(chat.says(&rows, &live), with);
}

#[test]
fn a_message_its_agent_has_stays_under_what_never_gets_a_row() {
    let picture = |id: &str| {
        live(json!({"id": id, "kind": "image", "ts": 1000,
            "blobs": [{"id": "b1", "mime": "image/png", "size": 5}]}))
    };
    let mut row = said(1, "message", "u1", "Nice");
    (row.n, row.state) = (None, Some("given".into()));
    let nice = live(
        json!({"id": "43", "from": "owner", "format": "plain", "text": "Nice",
        "sources": ["u1"], "said": [2000], "receipt": "read"}),
    );
    let mut chat = Drawing::new();
    let mut ids = |live: &[Message]| {
        let drawn = chat.compose(std::slice::from_ref(&row), live).messages;
        drawn.into_iter().map(|m| m.id).collect::<Vec<_>>()
    };
    let live = [picture("42"), nice.clone()];
    for drawing in 1..=3 {
        assert_eq!(ids(&live), ["42", "43"], "drawing {drawing}");
    }
    // One that came after it stands under it.
    let live = [picture("42"), nice, picture("44")];
    for drawing in 4..=5 {
        assert_eq!(ids(&live), ["42", "43", "44"], "drawing {drawing}");
    }
}

#[test]
fn a_row_takes_from_the_live_message_what_the_log_lacks() {
    let mut chat = Drawing::new();
    let rows = [
        said(1, "message", "u1", "words"),
        said(2, "reply", "a/0", "Reply."),
    ];
    let blob = json!({"id": "b1", "mime": "audio/ogg", "size": 5});
    let live = [
        live(
            json!({"id": "50", "from": "owner", "format": "plain", "kind": "voice", "sources": ["u1"],
            "transcript": "words", "blobs": [blob],
            "progress_item": {"plan": "p", "item": "i", "text": "Test"}}),
        ),
        live(json!({"id": "51", "text": "Reply.", "routine": true, "sources": ["a/0"]})),
    ];
    let drawn = chat.compose(&rows, &live).messages;
    assert_eq!((drawn[0].kind, drawn[0].text.as_str()), (Kind::Voice, ""));
    assert_eq!(drawn[0].transcript.as_deref(), Some("words"));
    assert_eq!(drawn[0].blobs[0].id, "b1");
    assert!(drawn[1].routine);
}

#[test]
fn a_replys_picture_is_drawn_once_wherever_it_is_known_first() {
    let picture = |key: &str| {
        live(
            json!({"id": "42", "kind": "image", "format": "plain", "ts": 3000, "same": [key],
            "blobs": [{"id": "b1", "mime": "image/png", "size": 5}]}),
        )
    };
    let shown = |chat: &mut Drawing, rows: &[LogRow], live: &[Message]| {
        let drawn = chat.compose(rows, live).messages;
        let blobs = |m: &Message| m.blobs.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
        let drawn = drawn.iter().map(|m| (m.id.clone(), blobs(m)));
        drawn.collect::<Vec<_>>()
    };
    let is = |of: &[(&str, &[&str])]| {
        let blobs = |all: &[&str]| all.iter().map(|b| (*b).to_owned()).collect::<Vec<_>>();
        let of = of.iter().map(|(id, all)| ((*id).to_owned(), blobs(all)));
        of.collect::<Vec<_>>()
    };
    let mut rows = [
        said(1, "message", "u1", "Draw"),
        said(2, "reply", "a/0", "Here"),
    ];
    let mut chat = Drawing::new();
    // The row does not have it yet: the live one shows it.
    let live = [picture("r1")];
    let once = is(&[("c.1", &[]), ("c.2", &[]), ("42", &["b1"])]);
    assert_eq!(shown(&mut chat, &rows, &live), once);
    // The row comes again with it, under the `rev` it had.
    let with = |row: &mut LogRow| {
        let message = row.message.as_mut().unwrap();
        message.blobs =
            serde_json::from_value(json!([{"id": "b1", "mime": "image/png", "size": 5}])).unwrap();
        message.same.push("r1".into());
    };
    with(&mut rows[1]);
    chat.keeps_revs = true;
    let once = is(&[("c.1", &[]), ("c.2", &["b1"])]);
    assert_eq!(shown(&mut chat, &rows, &live), once);
    assert_eq!(shown(&mut Drawing::new(), &rows, &live), once);
    // The same picture sent again is not of that reply.
    let again = is(&[("c.1", &[]), ("c.2", &["b1"]), ("42", &["b1"])]);
    assert_eq!(shown(&mut chat, &rows, &[picture("r2")]), again);
    // One from before rows were named may be of a reply further up: not until all are here.
    let mut before = Drawing::new();
    (before.unnamed, before.stand.more) = (42, true);
    assert_eq!(shown(&mut before, &rows, &[picture("r2")]), once);
    before.stand.more = false;
    assert_eq!(shown(&mut before, &rows, &[picture("r2")]), again);
    assert_eq!(shown(&mut before, &rows, &live), once);
}

#[test]
fn an_album_is_one_row_and_keeps_its_pictures() {
    let mut chat = Drawing::new();
    let picture = |id: &str, text: &str| {
        live(
            json!({"id": id, "from": "owner", "format": "plain", "kind": "image", "text": text,
            "sources": ["u1"], "blobs": [{"id": format!("b{id}"), "mime": "image/png", "size": 5}]}),
        )
    };
    let live = [picture("50", "Look"), picture("51", ""), picture("52", "")];
    let shown = ["50: Look", "51: ", "52: "];
    assert_eq!(chat.says(&[], &live), shown);
    assert_eq!(
        chat.says(&[said(1, "message", "u1", "Look")], &live),
        ["50: Look", "51: ", "52: "]
    );
}

#[test]
fn a_live_change_is_a_card_at_its_calls_line_row_or_not() {
    let mut chat = Drawing::new();
    let mut running = turn(
        "40",
        json!([format!("⏺ Read(a){M}k1{M}\n⏺ Edit(b){M}k2{M}")]),
        json!([""]),
        json!([2000]),
    );
    let edit = json!({"key": "k2", "status": "applied", "files": [{"path": "b", "added": 1, "removed": 0, "lines": []}]});
    running.edits = vec![serde_json::from_value(edit).expect("an edit")];
    let live = [running];
    let parts = |composed: Composed| {
        let drawn = chat_rows(&composed.messages, &options(ViewMode::All));
        let parts = drawn.shown[0].parts.iter();
        let of_run = |part: &wire::Part| match &part.run {
            Some(run) => run.parts.clone(),
            None => vec![part.clone()],
        };
        let parts: Vec<_> = parts.flat_map(of_run).collect();
        parts
            .iter()
            .map(|part| (part.kind, part.key.clone()))
            .collect::<Vec<_>>()
    };
    let as_live = parts(chat.compose(&[], &live));
    assert_eq!(as_live[1], (wire::PartKind::Edit, Some("k2".into())));
    let rows = [call(1, "k1", "⏺ Read(a)"), call(2, "k2", "⏺ Edit(b)")];
    assert_eq!(parts(chat.compose(&rows, &live)), as_live);
}

#[test]
fn a_card_stands_by_its_call_and_goes_with_its_answer() {
    let mut chat = Drawing::new();
    let open = live(json!({"id": "60", "text": "Allow?", "call": "k1",
        "buttons": [[{"text": "Allow", "data": "a"}]],
        "approval": {"tool": "Bash", "code": "x"}}));
    let mut closed = open.clone();
    closed.buttons.clear();
    closed.approval.as_mut().unwrap().decision = Some(wire::ApprovalDecision::Closed);
    let other = said(3, "interim", "a/2", "Meanwhile.");
    let (asks, mut ended) = (call(2, "k1", "⏺ Bash(x)"), call(2, "k1", "⏺ Bash(x)"));
    ended.failed = Some(false);
    let decided = LogRow {
        about: Some(2),
        decision: Some(wire::LogDecision {
            call: Some("k1".into()),
            allowed: true,
            by: "owner".into(),
        }),
        ..row(4, "decision", "")
    };
    let rows = |rows: &[&LogRow]| rows.iter().map(|row| (*row).clone()).collect::<Vec<_>>();
    let (open, closed) = ([open], [closed]);
    // Last while its call has no row, and at once in a chat not read yet.
    assert_eq!(
        chat.says(&rows(&[&other]), &open),
        ["c.3: Meanwhile.", "60: Allow?"]
    );
    chat.stand.read = false;
    assert_eq!(chat.says(&[], &open), ["60: Allow?"]);
    assert!(chat.says(&[], &closed).is_empty());
    chat.stand.read = true;
    let by_call = ["c.2: ⏺ Bash(x)", "60: Allow?", "c.3: Meanwhile."];
    assert_eq!(chat.says(&rows(&[&asks, &other]), &open), by_call);
    // Closed, until the log says how it went.
    assert_eq!(chat.says(&rows(&[&asks, &other]), &closed), by_call);
    assert_eq!(
        chat.says(&rows(&[&ended, &other]), &closed),
        ["c.2: ⏺ Bash(x)", "c.3: Meanwhile."]
    );
    assert_eq!(
        chat.says(&rows(&[&asks, &other, &decided]), &closed),
        ["c.2: ⏺ Bash(x)", "c.3: Meanwhile.", "- Allowed Bash(x)"]
    );
    // Its call may be further up.
    chat.stand.more = true;
    assert_eq!(chat.says(&rows(&[&other]), &closed), ["c.3: Meanwhile."]);
}

#[test]
fn a_question_is_its_card_while_that_shows_and_then_what_its_row_asks() {
    let mut chat = Drawing::new();
    let mut asks = said(2, "question", "k1", "Which color?");
    asks.name = Some("AskUserQuestion".into());
    let open = live(
        json!({"id": "60", "text": "Which color?", "format": "question", "call": "k1",
        "buttons": [[{"text": "Red", "data": "a"}]],
        "question": {"review": false, "prompt": "Which color?", "multi": false, "freeform": false,
            "options": [], "actions": [], "extras": [], "submits_on_pick": true}}),
    );
    let rows = |asks: &LogRow| [said(1, "message", "u1", "Paint it"), asks.clone()];
    let shown = chat.says(&rows(&asks), std::slice::from_ref(&open));
    assert_eq!(shown, ["c.1: Paint it", "60: Which color?"]);
    asks.failed = Some(false);
    let answered = live(json!({"id": "60", "text": "Red", "call": "k1",
        "answered": {"cancelled": false, "items": []}}));
    let shown = chat.says(&rows(&asks), &[answered]);
    assert_eq!(shown, ["c.1: Paint it", "c.2: Which color?"]);
}

#[test]
fn a_question_open_as_its_chat_got_another_log_is_its_row_once_answered() {
    let mut chat = Drawing::new();
    let open = live(
        json!({"id": "60", "text": "Which one?", "call": "k2", "log_chat": "old",
        "buttons": [[{"text": "A", "data": "a"}]], "approval": {"tool": "Ask", "code": "x"}}),
    );
    let mut closed = open.clone();
    closed.buttons.clear();
    closed.approval.as_mut().unwrap().decision = Some(wire::ApprovalDecision::Closed);
    let mut asks = said(2, "reply", "k2", "Which one?");
    asks.kind = "question".into();
    let mut rows = vec![said(1, "reply", "a/1", "Before."), asks];
    assert_eq!(
        chat.says(&rows, &[open]),
        ["c.1: Before.", "60: Which one?"]
    );
    let answered = ["c.1: Before.", "c.2: Which one?", "c.3: After."];
    assert_eq!(
        chat.says(&rows, std::slice::from_ref(&closed)),
        answered[..2]
    );
    rows.push(said(3, "reply", "a/3", "After."));
    assert_eq!(chat.says(&rows, &[closed]), answered);
}

#[test]
fn another_log_chats_messages_go_but_an_open_card() {
    let mut chat = Drawing::new();
    let live = [
        live(json!({"id": "50", "text": "Before /clear.", "sources": ["a/0"], "log_chat": "old"})),
        live(
            json!({"id": "51", "text": "Allow?", "call": "k9", "log_chat": "old",
            "buttons": [[{"text": "Allow", "data": "a"}]], "approval": {"tool": "Bash", "code": "x"}}),
        ),
        live(json!({"id": "52", "text": "Read from a transcript.", "history": true})),
    ];
    assert_eq!(chat.says(&[], &live), ["51: Allow?"]);
}

#[test]
fn interrupted_is_said_once_by_the_log_or_else_by_the_message() {
    let mut chat = Drawing::new();
    chat.running = false;
    let mut stopped = turn("40", json!(["Half"]), json!(["a/0"]), json!([1000]));
    stopped.interrupted = true;
    let live = [stopped];
    let marks =
        |composed: Composed| chat_rows(&composed.messages, &options(ViewMode::All)).interrupted;
    assert_eq!(marks(chat.compose(&[], &live)), ["40~0"]);
    let mut rows = vec![said(1, "interim", "a/0", "Half")];
    assert_eq!(marks(chat.compose(&rows, &live)), ["40~0"]);
    rows.push(notice(2, "interrupted"));
    rows.push(said(3, "message", "u1", "Go on"));
    assert_eq!(marks(chat.compose(&rows, &live)), ["40~0"]);
    // Stopped before it said a word: the message it was given says so.
    let rows = [said(1, "message", "u1", "Go"), notice(2, "interrupted")];
    assert_eq!(marks(chat.compose(&rows, &[])).len(), 1);
}

#[test]
fn a_note_from_before_the_rows_read_waits_for_those_around_it() {
    let mut chat = Drawing::new();
    let rows = [said(5, "reply", "a/0", "Five")];
    let note = json!({"id": "50", "ts": 1000, "from": "owner", "format": "plain", "text": "A note",
        "note": {"by": {"name": "ana", "display_name": "Ana"}, "mentions": []}});
    let live = [live(note)];
    chat.stand.more = true;
    assert_eq!(chat.says(&rows, &live).len(), 1);
    chat.stand.more = false;
    assert_eq!(chat.says(&rows, &live)[0], "50: A note");
}

#[test]
fn what_has_no_row_at_all_stands_by_its_time_and_own_sends_last() {
    let mut chat = Drawing::new();
    let rows = [
        said(1, "message", "u1", "One"),
        said(5, "reply", "a/0", "Five"),
    ];
    let live = [
        live(json!({"id": "50", "ts": 3000, "format": "plain", "text": "A notice"})),
        live(
            json!({"id": "52", "ts": 4000, "text": "May it?", "buttons": [[{"text": "Allow", "data": "a"}]],
            "secret": {"request": "r", "access": "read", "requester": {"name": "Me"}, "expires_ms": 9000, "choices": [], "deny": "d"}}),
        ),
        live(
            json!({"id": "local-p", "ts": 10, "from": "owner", "format": "plain", "text": "On its way"}),
        ),
        turn("51", json!(["Working"]), json!(["a/1"]), json!([6000])),
    ];
    assert_eq!(
        chat.says(&rows, &live),
        [
            "c.1: One",
            "50: A notice",
            "52: May it?",
            "c.5: Five",
            "51~0: Working",
            "local-p: On its way"
        ]
    );
}

#[test]
fn a_reply_names_what_it_replies_to_by_the_id_that_is_drawn() {
    let mut chat = Drawing::new();
    let first = live(json!({"id": "50", "text": "Which?", "sources": ["a/0"]}));
    chat.compose(&[], std::slice::from_ref(&first));
    let mut answer = said(2, "message", "u1", "This");
    answer.message.as_mut().unwrap().reply_to = Some("c.1".into());
    let rows = [said(1, "reply", "a/0", "Which?"), answer];
    let drawn = chat.compose(&rows, &[first]).messages;
    assert_eq!(drawn[0].id, "50");
    assert_eq!(drawn[1].reply_to.as_deref(), Some("50"));
}

#[test]
fn calls_between_words_fold_into_one_run_and_the_window_counts_it_as_one() {
    let mut chat = Drawing::new();
    chat.running = false;
    let mut rows = vec![said(1, "message", "u1", "Go")];
    rows.extend((2..60).map(|n| call(n, &format!("k{n}"), "⏺ Bash(x)")));
    rows.insert(30, notice(100, "follow_up"));
    rows.push(said(60, "reply", "a/0", "Done"));
    let composed = chat.compose(&rows, &[]);
    let options = RowsOptions {
        rows: 4,
        running: false,
        ..options(ViewMode::Normal)
    };
    let drawn = chat_rows(&composed.messages, &options);
    assert_eq!(drawn.start, 0);
    assert_eq!(drawn.shown.len(), 3);
    let run = drawn.shown[1].parts[0].run.as_ref().unwrap();
    assert_eq!(run.parts.len(), 58);
    // One row less, and what is above the window takes its lines with it.
    let fewer = RowsOptions { rows: 1, ..options };
    let drawn = chat_rows(&composed.messages, &fewer);
    assert!(drawn.earlier);
    let lines = composed.lines(&drawn);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].after.as_deref(), Some("c.60"));
}

#[test]
fn what_is_being_written_stands_last_and_its_row_takes_its_place() {
    let mut chat = Drawing::new();
    let mut rows = vec![said(1, "message", "o1", "Do it")];
    chat.writes("k.1", "Let me", None);
    assert_eq!(chat.says(&rows, &[]), ["c.1: Do it", "written~k.1: Let me"]);
    assert!(chat.drawn.messages[1].writing && chat.drawn.messages[1].step);
    // Whole now, and the next begins; the turn's own message says the first too.
    chat.writes("k.1", "Let me look", Some("s1"));
    chat.writes("k.2", "It is", None);
    let live = [turn(
        "40",
        json!(["Let me look"]),
        json!(["s1"]),
        json!([2_000]),
    )];
    let both = [
        "c.1: Do it",
        "written~k.1: Let me look",
        "written~k.2: It is",
    ];
    assert_eq!(chat.says(&rows, &live), both);
    // Its row, in the same drawing, under the same ID.
    rows.push(said(2, "interim", "s1", "Let me look"));
    assert_eq!(chat.says(&rows, &live), both);
    let writing: Vec<bool> = chat.drawn.messages.iter().map(|m| m.writing).collect();
    assert_eq!(&writing[..3], [false, false, true]);
    assert_eq!(chat.written.len(), 1);
    // The name and the row at once.
    chat.writes("k.2", "It is done", Some("s2"));
    rows.push(said(3, "reply", "s2", "It is done"));
    chat.running = false;
    let done = [both[0], both[1], "written~k.2: It is done"];
    assert_eq!(chat.says(&rows, &live), done);
    assert!(chat.written.is_empty() && !chat.drawn.messages[2].writing);
}

#[test]
fn a_row_that_comes_before_its_block_has_its_name_takes_its_place_all_the_same() {
    let mut chat = Drawing::new();
    let mut rows = vec![said(1, "message", "o1", "Do it")];
    chat.writes("k.1", "Let me", None);
    chat.says(&rows, &[]);
    // It says what the block does: never both, and under the ID the block had.
    rows.push(said(2, "interim", "s1", "Let me look"));
    let both = ["c.1: Do it", "written~k.1: Let me look"];
    assert_eq!(chat.says(&rows, &[]), both);
    assert!(chat.written.is_empty());
    // Not the row of a block that has its name.
    chat.writes("k.2", "It works", Some("s2"));
    chat.writes("k.3", "It", None);
    chat.says(&rows, &[]);
    rows.push(said(3, "interim", "s2", "It works"));
    let says = chat.says(&rows, &[]);
    assert_eq!(says[2..], ["written~k.2: It works", "written~k.3: It"]);
    // Nor one from before it, read as someone scrolls up.
    rows.insert(0, said(0, "reply", "s0", "It was"));
    let says = chat.says(&rows, &[]);
    assert_eq!(says.last().unwrap(), "written~k.3: It");
    // One that says it otherwise is drawn anew as the name comes, as drawing all anew does.
    rows.push(said(4, "reply", "s3", "Otherwise"));
    chat.says(&rows, &[]);
    chat.writes("k.3", "It is", Some("s3"));
    let says = chat.says(&rows, &[]);
    assert_eq!(says[4..], ["written~k.3: Otherwise"]);
}

#[test]
fn what_was_being_written_goes_though_no_row_comes() {
    // Taken back, or the reader starts over.
    let mut chat = Drawing::new();
    let mut rows = vec![said(1, "message", "o1", "Do it")];
    chat.writes("k.1", "Cut", None);
    chat.says(&rows, &[]);
    chat.written.clear();
    assert_eq!(chat.says(&rows, &[]), ["c.1: Do it"]);
    // The harness dropped its record: a later one's row is here.
    chat.writes("k.2", "Dropped", Some("s2"));
    chat.writes("k.3", "Kept", Some("s3"));
    chat.says(&rows, &[]);
    rows.push(said(2, "reply", "s3", "Kept"));
    assert_eq!(chat.says(&rows, &[]), ["c.1: Do it", "written~k.3: Kept"]);
    // Nothing comes after it, and its agent stopped.
    chat.writes("k.4", "Left", Some("s4"));
    chat.running = false;
    assert_eq!(chat.says(&rows, &[]).len(), 3);
    assert_eq!(chat.drawn.again_ms, Some(SETTLED_MS));
    chat.now_ms += SETTLED_MS;
    assert_eq!(chat.says(&rows, &[]).len(), 2);
    assert!(chat.written.is_empty());
}

#[test]
fn what_is_being_written_stands_above_what_waits_and_below_an_interruption() {
    let mut chat = Drawing::new();
    let rows = vec![said(1, "message", "o1", "Do it")];
    let own =
        live(json!({"id": "local-1", "from": "owner", "format": "plain", "text": "And this"}));
    chat.writes("k.1", "Going", None);
    let says = chat.says(&rows, std::slice::from_ref(&own));
    assert_eq!(
        says,
        ["c.1: Do it", "written~k.1: Going", "local-1: And this"]
    );
    // Nothing before the chat's rows are read.
    let mut unread = Drawing::new();
    unread.stand.read = false;
    unread.writes("k.1", "Going", None);
    assert!(unread.says(&[], &[]).is_empty());
}
