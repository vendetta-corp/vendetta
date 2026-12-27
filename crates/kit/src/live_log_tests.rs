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

/// One chat, drawn again and again.
struct Drawing {
    memory: Memory,
    stand: Stand,
    running: bool,
    now_ms: i64,
}

impl Drawing {
    fn new() -> Self {
        Self {
            memory: Memory::default(),
            stand: Stand {
                read: true,
                ..Stand::default()
            },
            running: true,
            now_ms: 1_000_000,
        }
    }

    fn compose(&mut self, rows: &[LogRow], live: &[Message]) -> Composed {
        let log = ChatInLog {
            worker: "w".into(),
            chat: "c".into(),
        };
        let mut rows: Vec<_> = rows.iter().collect();
        rows.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
        compose(
            &mut self.memory,
            &Source {
                log: &log,
                topic: "t",
                rows: &rows,
                stand: &self.stand,
                live,
                running: self.running,
                now_ms: self.now_ms,
            },
        )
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
    // It runs again: what it says from now on is waited for anew.
    chat.running = true;
    assert_eq!(chat.says(&[], &live), shown);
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
