//! The open chat drawn from a made-up message log. What is drawn when is the kit's
//! (`crates/kit/src/live_log_tests.rs`); here, that the chooser follows, asks, draws and reads.
use super::super::ChatView;
use super::super::saved::tests::{Server, press, said, screen, server, take, told};
use super::super::session::{Incoming, Link};
use super::super::tests::{fixture, view as chats};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};

/// The app's chats, `t1` with `log`; it held "hello" and "Looking" before.
fn snapshot(logged: bool, unread: u32) -> Value {
    let mut frame = fixture("sync.json")[0].clone();
    if logged {
        frame["topics"][1]["log"] = json!({"worker": "w1", "chat": "long"});
        frame["lines"] = json!([line(unread, 120)]);
        for message in frame["messages"].as_array_mut().unwrap() {
            message["history"] = json!(true);
        }
    }
    frame["topics"][1]["state"] = json!("idle");
    frame
}

fn line(unread: u32, newest: u64) -> Value {
    json!({"topic": "t1", "preview": "The last row", "active_ms": 5000, "unread": unread,
        "read_n": 0, "newest_n": newest, "log_chat": "long"})
}

fn event(view: &mut ChatView, kind: &str, mut fields: Value) {
    let seq = view.model.chat.state.seq + 1;
    (fields["type"], fields["seq"]) = (json!(kind), json!(seq));
    take(view, fields);
}

/// The agent says `text`, whose row is to have `source`.
fn says(view: &mut ChatView, id: &str, text: &str, source: &str) {
    let message = json!({"id": id, "topic": "t1", "from": "agent", "ts": 200_000, "kind": "text",
        "format": "markdown", "text": text, "sources": [source], "said": [200_000], "log_chat": "long"});
    event(view, "message", json!({"message": message}));
}

fn row(n: u64, text: &str, source: &str) -> Value {
    let mut row = said(n, text);
    (row["kind"], row["source"]) = (json!("reply"), json!(source));
    row["message"]["from"] = json!("agent");
    row
}

/// `t1` open and its newest page read.
fn open(server: &mut Server) -> ChatView {
    let mut view = chats(&[snapshot(true, 3)]);
    view.open_chat("t1");
    draw(&mut view);
    server.serve(&mut view);
    draw(&mut view);
    view
}

/// A frame as the event loop draws one.
fn draw(view: &mut ChatView) -> String {
    draw_in(view, 30)
}

fn draw_in(view: &mut ChatView, height: u16) -> String {
    let shown = screen(view, 120, height);
    match view.look(false) {
        true => screen(view, 120, height),
        false => shown,
    }
}

/// All the chat's lines, on screen or not.
fn lines(view: &ChatView) -> Vec<String> {
    let drawn = view.drawn.as_ref().unwrap();
    let lines = drawn.transcript.lines.iter();
    lines.map(ToString::to_string).collect()
}

fn frames<'a>(view: &'a ChatView, kind: &str) -> Vec<&'a Value> {
    let sent = view.model.outbox.iter();
    sent.filter(|frame| frame["type"] == kind).collect()
}

#[test]
fn it_draws_its_rows_and_asks_for_them_only_once_it_shows() {
    let mut server = server();
    let mut view = chats(&[snapshot(true, 3)]);
    view.open_chat("t1");
    // Behind another screen.
    view.off_screen();
    told(&mut view);
    assert!(frames(&view, "log").is_empty());
    let shown = draw(&mut view);
    assert!(shown.contains("Loading the chat…"), "{shown}");
    // What it held of before has rows: none of it shows.
    assert!(!shown.contains("Looking"), "{shown}");
    server.serve(&mut view);
    let shown = draw(&mut view);
    assert!(
        shown.contains("words 120.") && !shown.contains("Loading the chat"),
        "{shown}"
    );
    assert!(frames(&view, "older").is_empty());
    // Something new is asked for while it shows alone.
    view.off_screen();
    server.asked.clear();
    server.rows.push(row(121, "words 121.", "a/1"));
    told(&mut view);
    server.serve(&mut view);
    assert!(server.asked.is_empty());
    draw(&mut view);
    server.serve(&mut view);
    assert_eq!(server.asked, ["changes"]);
    assert!(draw(&mut view).contains("words 121."));
}

#[test]
fn a_chat_with_no_log_asks_the_log_nothing() {
    let mut view = chats(&[snapshot(false, 0)]);
    view.open_chat("t1");
    let shown = draw(&mut view);
    assert!(
        shown.contains("Looking") && !shown.contains("Loading"),
        "{shown}"
    );
    told(&mut view);
    says(&mut view, "200", "One more thing.", "");
    draw(&mut view);
    let said = lines(&view).into_iter();
    assert_eq!(
        said.filter(|line| line.contains("One more thing.")).count(),
        1
    );
    assert!(frames(&view, "log").is_empty());
    let reads = frames(&view, "read");
    let last = reads.last().unwrap();
    assert!(
        last["upto"] == "200" && last["n"].is_null() && last["log_chat"].is_null(),
        "{last}"
    );
}

#[test]
fn what_is_said_live_shows_once_until_and_after_its_row_comes() {
    let mut server = server();
    let mut view = open(&mut server);
    let words = |view: &mut ChatView, text: &str| draw(view).matches(text).count();
    for (at, text) in ["First thing.", "Second thing.", "Third thing."]
        .into_iter()
        .enumerate()
    {
        let (n, source) = (121 + at as u64, format!("a/{at}"));
        says(&mut view, &(200 + at).to_string(), text, &source);
        assert_eq!(words(&mut view, text), 1);
        let place = |view: &ChatView| view.drawn.as_ref().unwrap().transcript.spans.clone();
        let before = place(&view);
        server.rows.push(row(n, text, &source));
        told(&mut view);
        assert_eq!(words(&mut view, text), 1);
        server.serve(&mut view);
        assert_eq!(words(&mut view, text), 1);
        // The row stands where the words did, under their ID.
        assert_eq!(place(&view), before);
    }
    let shown = draw(&mut view);
    let at = |text: &str| shown.find(text).unwrap();
    assert!(
        at("words 120.") < at("First thing.") && at("First thing.") < at("Third thing."),
        "{shown}"
    );
}

#[test]
fn a_row_that_takes_the_place_of_live_words_moves_nothing_that_is_read() {
    let mut server = server();
    let mut view = open(&mut server);
    says(&mut view, "200", "One more thing.", "a/1");
    draw(&mut view);
    press(&mut view, KeyCode::PageUp);
    let read = |shown: String| {
        shown
            .lines()
            .take(24)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let before = read(draw(&mut view));
    server
        .rows
        .push(row(121, "One more thing.\n\nAnd a line.", "a/1"));
    server.rows.push(row(122, "And another.", "a/2"));
    told(&mut view);
    server.serve(&mut view);
    assert_eq!(read(draw(&mut view)), before);
    press(&mut view, KeyCode::End);
    assert!(draw(&mut view).contains("And another."));
}

#[test]
fn a_chat_that_gets_its_log_keeps_its_messages_until_its_rows_are_read() {
    let mut server = server();
    let mut view = chats(&[snapshot(false, 0)]);
    view.open_chat("t1");
    assert!(draw(&mut view).contains("Looking"));
    let mut topic = snapshot(true, 0)["topics"][1].clone();
    event(&mut view, "topic", json!({"topic": topic}));
    let shown = draw(&mut view);
    assert!(
        shown.contains("Looking") && !shown.contains("Loading"),
        "{shown}"
    );
    server.serve(&mut view);
    let shown = draw(&mut view);
    assert!(shown.contains("words 120."), "{shown}");
    // And without it again from its messages.
    topic.as_object_mut().unwrap().remove("log");
    event(&mut view, "topic", json!({"topic": topic}));
    let shown = draw(&mut view);
    assert!(
        shown.contains("Looking") && !shown.contains("words 120."),
        "{shown}"
    );
    server.asked.clear();
    told(&mut view);
    server.serve(&mut view);
    assert!(server.asked.is_empty(), "no longer followed");
}

#[test]
fn it_is_read_up_to_its_newest_row() {
    let mut server = server();
    let mut view = open(&mut server);
    let reads = frames(&view, "read");
    let last = reads.last().expect("read as it opened");
    assert_eq!(
        (&last["topic"], &last["n"], &last["log_chat"]),
        (&json!("t1"), &json!(120), &json!("long"))
    );
    assert_eq!(view.model.unread("t1"), 0);
    // Its line comes first: read once its row shows, and not while scrolled up.
    view.model.outbox.clear();
    event(&mut view, "chat_line", line(1, 121));
    draw(&mut view);
    assert_eq!(view.model.unread("t1"), 1);
    press(&mut view, KeyCode::PageUp);
    server.rows.push(row(121, "words 121.", "a/1"));
    told(&mut view);
    server.serve(&mut view);
    draw(&mut view);
    assert!(frames(&view, "read").iter().all(|read| read["n"] != 121));
    press(&mut view, KeyCode::End);
    assert!(frames(&view, "read").iter().any(|read| read["n"] == 121));
}

#[test]
fn a_chat_whose_rows_do_not_show_stays_unread() {
    let mut server = server();
    server.refuses = Some("Not now");
    let mut view = chats(&[snapshot(true, 3)]);
    view.open_chat("t1");
    says(&mut view, "200", "One more thing.", "a/1");
    assert!(draw(&mut view).contains("Loading the chat…"));
    assert!(frames(&view, "read").is_empty());
    server.serve(&mut view);
    assert!(draw(&mut view).contains("This chat couldn't be read"));
    assert!(frames(&view, "read").is_empty());
    assert_eq!(view.model.unread("t1"), 3);
    server.refuses = None;
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    server.serve(&mut view);
    assert!(draw(&mut view).contains("One more thing."));
    let reads = frames(&view, "read");
    let last = reads.last().expect("read as it shows");
    assert_eq!((&last["upto"], &last["n"]), (&json!("200"), &json!(120)));
    assert_eq!(view.model.unread("t1"), 0);
}

#[test]
fn mark_as_read_covers_a_chat_never_opened() {
    let mut view = chats(&[snapshot(true, 3)]);
    view.mark_all_read();
    let reads = &frames(&view, "read")[0]["reads"];
    let mut reads = reads.as_array().unwrap().iter();
    let read = reads.find(|read| read["topic"] == "t1").unwrap();
    assert_eq!(
        (&read["n"], &read["log_chat"]),
        (&json!(120), &json!("long"))
    );
}

#[test]
fn older_rows_come_past_the_top_and_a_refusal_is_said_there() {
    let mut server = server();
    let mut view = open(&mut server);
    press(&mut view, KeyCode::Home);
    assert!(draw(&mut view).contains("Loading earlier messages…"));
    server.refuses = Some("Not now");
    server.serve(&mut view);
    let shown = draw(&mut view);
    assert!(
        shown.contains("Earlier messages couldn't be read. PgUp tries again")
            && !shown.contains("Not now"),
        "{shown}"
    );
    server.refuses = None;
    for _ in 0..20 {
        press(&mut view, KeyCode::PageUp);
        draw(&mut view);
        server.serve(&mut view);
    }
    press(&mut view, KeyCode::Home);
    let shown = draw(&mut view);
    assert!(
        shown.contains("words 1.") && !shown.contains("earlier messages"),
        "{shown}"
    );
    assert!(frames(&view, "older").is_empty());
}

#[test]
fn rows_that_cannot_be_read_say_so_and_ctrl_r_tries_again() {
    let mut server = server();
    server.refuses = Some("Not now");
    let mut view = open(&mut server);
    let shown = draw(&mut view);
    assert!(
        shown.contains("This chat couldn't be read") && !shown.contains("No messages yet"),
        "{shown}"
    );
    server.refuses = None;
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    server.serve(&mut view);
    assert!(draw(&mut view).contains("words 120."));
}

#[test]
fn a_page_with_no_message_brings_those_above_it() {
    let mut server = server();
    let notices = (121..=200).map(|n| {
        json!({"chat": "long", "key": n, "n": n, "rev": n, "kind": "notice", "name": "follow_up",
            "ts": 1000 * n})
    });
    server.rows.extend(notices);
    let mut view = open(&mut server);
    server.serve(&mut view);
    draw(&mut view);
    let shown = lines(&view).join("\n");
    assert!(
        shown.contains("words 120.") && shown.contains("Background work ended"),
        "{shown}"
    );
}

#[test]
fn it_is_there_again_after_the_link_was_lost_and_all_chats_shown() {
    let mut server = server();
    let mut view = open(&mut server);
    take_link(&mut view, Link::Connecting);
    assert!(draw(&mut view).contains("words 120."));
    server.rows.push(row(121, "words 121.", "a/1"));
    take_link(&mut view, Link::Online);
    draw(&mut view);
    server.serve(&mut view);
    assert!(draw(&mut view).contains("words 121."));
    // All chats reads the same one, and lets go of it.
    press(&mut view, KeyCode::Char('A'));
    draw(&mut view);
    server.serve(&mut view);
    press(&mut view, KeyCode::Enter);
    server.serve(&mut view);
    draw(&mut view);
    press(&mut view, KeyCode::Char('A'));
    assert!(draw(&mut view).contains("words 121."));
    server.rows.push(row(122, "words 122.", "a/2"));
    told(&mut view);
    server.serve(&mut view);
    assert!(draw(&mut view).contains("words 122."));
}

fn take_link(view: &mut ChatView, link: Link) {
    let mut changed = Default::default();
    view.absorb(Incoming::Link(link), &mut changed);
    view.settle(changed);
}

#[test]
fn a_reply_names_the_row_and_its_file_opens() {
    let mut server = server();
    let mut with_file = row(121, "The notes.", "a/1");
    with_file["files"] = json!([{"hash": "abcdef0123456789", "size": 5, "mime": "text/plain"}]);
    server.rows.push(with_file);
    let mut view = open(&mut server);
    let folder = tempfile::tempdir().unwrap();
    view.model.open_folder = folder.path().join("open");
    press(&mut view, KeyCode::Up);
    assert!(view.open_attachments());
    // Once more while it is read: it is read once.
    assert!(view.open_attachments());
    server.serve(&mut view);
    let [crate::chat::model::Arrived::Open(path)] = &view.model.arrived[..] else {
        panic!("{:?}", view.model.toast);
    };
    assert_eq!(std::fs::read(path).unwrap(), b"notes");
    view.reply();
    let (named, quote) = view.composer.reply_to.clone().unwrap();
    assert_eq!((named.as_str(), quote.as_str()), ("long.121", "The notes."));
}

#[test]
fn it_is_drawn_anew_when_due_though_nothing_came() {
    let mut server = server();
    let mut view = open(&mut server);
    says(&mut view, "200", "Lost.", "a/1");
    draw(&mut view);
    let before = view.generation;
    view.poll();
    assert_eq!(view.generation, before, "not due for a minute");
    view.model.log.live.due = Some(std::time::Instant::now());
    assert!(view.poll());
    assert!(view.generation > before);
}

/// The kit places it: above what came after its agent had it, before the log has its place.
#[test]
fn a_message_whose_row_has_no_place_yet_stands_above_its_reply() {
    let mut server = server();
    let mut view = open(&mut server);
    let sent = json!({"id": "200", "topic": "t1", "from": "owner", "ts": 200_000, "kind": "text",
        "format": "plain", "text": "A question?", "receipt": "read", "sources": ["u/1"],
        "said": [199_000], "log_chat": "long"});
    event(&mut view, "message", json!({"message": sent}));
    let mut waits = said(121, "A question?");
    (waits["source"], waits["state"]) = (json!("u/1"), json!("given"));
    waits.as_object_mut().unwrap().remove("n");
    server.rows.push(waits);
    told(&mut view);
    server.serve(&mut view);
    says(&mut view, "201", "An answer.", "a/1");
    draw(&mut view);
    let shown = lines(&view).join("\n");
    let at = |text: &str| shown.find(text).unwrap();
    assert!(at("A question?") < at("An answer."), "{shown}");
    assert_eq!(shown.matches("A question?").count(), 1, "{shown}");
}

#[test]
fn a_picture_of_a_reply_is_drawn_once() {
    let mut server = server();
    let mut view = open(&mut server);
    let blobs = json!([{"id": "b1", "mime": "image/png", "size": 5}]);
    let picture = json!({"id": "200", "topic": "t1", "from": "agent", "ts": 200_000,
        "kind": "image", "format": "plain", "text": "", "same": ["r1"], "blobs": blobs});
    event(&mut view, "message", json!({"message": picture}));
    let photos = |view: &mut ChatView| {
        draw(view);
        let lines = lines(view);
        lines.iter().filter(|line| line.contains("Photo")).count()
    };
    assert_eq!(photos(&mut view), 1);
    let mut reply = row(121, "Here it is.", "a/1");
    (reply["message"]["blobs"], reply["message"]["same"]) = (blobs, json!(["r1"]));
    server.rows.push(reply);
    told(&mut view);
    server.serve(&mut view);
    assert_eq!(photos(&mut view), 1);
}

/// Unread as the window grows until all of it shows: read then, with or without a log.
#[test]
fn a_window_enlarged_to_the_end_reads_what_was_below() {
    for logged in [true, false] {
        let mut server = server();
        server.rows.truncate(6);
        let mut view = chats(&[snapshot(logged, 0)]);
        view.open_chat("t1");
        draw_in(&mut view, 12);
        server.serve(&mut view);
        draw_in(&mut view, 12);
        for id in 200..206 {
            says(
                &mut view,
                &id.to_string(),
                "Some words.",
                &format!("a/{id}"),
            );
        }
        draw_in(&mut view, 12);
        press(&mut view, KeyCode::PageUp);
        says(&mut view, "210", "The last.", "a/9");
        let unread = |view: &ChatView| {
            let mut sent = frames(view, "read").into_iter();
            sent.all(|read| read["upto"] != "210")
        };
        draw_in(&mut view, 12);
        assert!(unread(&view), "scrolled up, logged {logged}");
        let shown = draw_in(&mut view, 90);
        assert!(shown.contains("The last."), "{shown}");
        assert!(!unread(&view), "logged {logged}");
        assert_eq!(view.model.unread("t1"), 0);
    }
}

/// What a word more, a letter typed and a scroll cost, drawn from messages and from the log:
/// `cargo test --release -p vendetta-tui a_live_chat_costs -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark"]
fn a_live_chat_costs() {
    use std::time::Instant;
    for count in [500_u64, 5000] {
        for logged in [false, true] {
            let mut first = snapshot(logged, 0);
            let mut server = server();
            server.rows = (1..=count)
                .map(|n| said(n, &format!("Words of message {n}, with **some** more.")))
                .collect();
            if !logged {
                let messages = server.rows.iter().map(|row| {
                    let mut message = row["message"].clone();
                    (message["id"], message["topic"]) = (json!(row["n"].to_string()), json!("t1"));
                    message
                });
                first["messages"] = messages.collect();
            }
            let mut view = chats(&[first]);
            view.open_chat("t1");
            draw(&mut view);
            server.serve(&mut view);
            while view.model.has_older("t1") {
                view.model.load_older("t1");
                server.serve(&mut view);
            }
            draw(&mut view);
            // One without a log keeps only its newest.
            let held = view.model.chat.drawn("t1").len();
            assert!(!logged || held as u64 == count);
            let mut times = [Vec::new(), Vec::new(), Vec::new()];
            let mut each = |at: usize, view: &mut ChatView, act: &mut dyn FnMut(&mut ChatView)| {
                let start = Instant::now();
                act(view);
                draw(view);
                times[at].push(start.elapsed().as_secs_f64() * 1e3);
            };
            // After the newest row, as what an agent says now is.
            let word = |n: u64| {
                let text = "A word more. ".repeat(n as usize % 40 + 1);
                json!({"message": {"id": "99999", "topic": "t1", "from": "agent", "ts": 9_000_000,
                    "kind": "text", "format": "markdown", "text": text, "sources": ["a/1"],
                    "said": [9_000_000], "log_chat": "long"}})
            };
            event(&mut view, "message", word(0));
            for n in 1..=200 {
                each(0, &mut view, &mut |view| event(view, "edit", word(n)));
            }
            view.focus = super::super::Focus::Composer;
            for _ in 0..200 {
                each(1, &mut view, &mut |view| {
                    press(view, KeyCode::Char('a'));
                });
            }
            view.focus = super::super::Focus::Chat;
            for n in 0..200 {
                let key = if n % 20 < 10 {
                    KeyCode::PageUp
                } else {
                    KeyCode::PageDown
                };
                each(2, &mut view, &mut |view| {
                    press(view, key);
                });
            }
            let [word, letter, scroll] = times.map(|mut times| {
                times.sort_by(f64::total_cmp);
                times[times.len() / 2]
            });
            println!(
                "benchmark {count} messages, {held} held, log {logged}: word {word:.3} letter {letter:.3} scroll {scroll:.3} ms"
            );
        }
    }
}

#[test]
fn live_text_draws_above_working_and_clears_on_unlink() {
    let mut first = snapshot(true, 0);
    first["features"]["live_text"] = json!(true);
    first["topics"][1]["state"] = json!("running");
    let mut server = server();
    let mut view = chats(&[first]);
    view.open_chat("t1");
    draw(&mut view);
    server.serve(&mut view);
    draw(&mut view);
    view.sync_live_text();

    assert_eq!(
        frames(&view, "live_text").last().copied(),
        Some(&json!({"type": "live_text", "topic": "t1"}))
    );

    // A reply begins writing: drawn above the Working line, not selectable, not searchable.
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "reset": true, "blocks": [
            {"block": "k.1", "at": 0, "text": "Looking at"}
        ]}),
    );
    let shown = draw(&mut view);
    assert!(shown.contains("Looking at"), "{shown}");
    let all_lines = lines(&view);
    let writing_at = all_lines
        .iter()
        .position(|l| l.contains("Looking at"))
        .unwrap();
    let working_at = all_lines
        .iter()
        .position(|l| l.contains("Working"))
        .unwrap();
    assert!(
        writing_at < working_at,
        "Working stays under the writing reply"
    );
    let spans = &view.drawn.as_ref().unwrap().transcript.spans;
    assert!(
        !spans.iter().any(|(id, _)| id == "written~k.1"),
        "writing block is not selectable"
    );

    // Growing text updates in place.
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "blocks": [
            {"block": "k.1", "at": 10, "text": " the limiter."}
        ]}),
    );
    assert!(draw(&mut view).contains("Looking at the limiter."));

    // In-chat find skips writing messages.
    let mut find = super::super::find::Find::new();
    find.query = "limiter".into();
    find.search(view.model.chat.drawn("t1"));
    assert!(find.matches.is_empty());

    // Its row takes its place under the same ID and becomes selectable and searchable.
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "blocks": [
            {"block": "k.1", "at": 23, "text": "", "source": "s1"}
        ]}),
    );
    server.rows.push(row(121, "Looking at the limiter.", "s1"));
    told(&mut view);
    server.serve(&mut view);
    let shown = draw(&mut view);
    assert!(shown.contains("Looking at the limiter."), "{shown}");
    let spans = &view.drawn.as_ref().unwrap().transcript.spans;
    assert!(
        spans.iter().any(|(id, _)| id == "written~k.1"),
        "real row is selectable under the same ID"
    );
    find.search(view.model.chat.drawn("t1"));
    assert_eq!(find.matches, ["written~k.1"]);

    // Another block starts writing; link drop clears it via unlinked(), reconnect asks again.
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "blocks": [
            {"block": "k.2", "at": 0, "text": "Second part"}
        ]}),
    );
    assert!(draw(&mut view).contains("Second part"));
    view.model.apply(Incoming::Link(Link::Waiting(1.0)));
    view.generation += 1;
    assert!(!draw(&mut view).contains("Second part"));
    let before = frames(&view, "live_text").len();
    view.model.apply(Incoming::Link(Link::Online));
    draw(&mut view);
    view.sync_live_text();
    assert!(frames(&view, "live_text").len() > before);
    assert_eq!(
        frames(&view, "live_text").last().copied(),
        Some(&json!({"type": "live_text", "topic": "t1"}))
    );
}

#[test]
fn rows_below_and_tool_details_above_writing_text_stay_interactive() {
    let mut first = snapshot(true, 0);
    first["features"]["live_text"] = json!(true);
    first["topics"][1]["state"] = json!("running");
    let mut server = server();
    server.rows.push(json!({
        "chat": "long", "key": 121, "rev": 121, "n": 121, "kind": "tool",
        "ts": 121_000, "source": "toolu_1", "name": "Bash", "line": "⏺ Bash(cargo test)"
    }));
    let mut view = chats(&[first]);
    view.open_chat("t1");
    draw(&mut view);
    server.serve(&mut view);
    draw(&mut view);

    // A reply begins writing.
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "reset": true, "blocks": [
            {"block": "k.1", "at": 0, "text": "Running tests"}
        ]}),
    );
    // An approval card and a waiting prompt stand below the writing text.
    event(
        &mut view,
        "message",
        json!({"message": {
            "id": "500", "topic": "t1", "from": "agent", "ts": 300_000, "kind": "text",
            "format": "plain", "text": "Allow Bash?", "log_chat": "long",
            "approval": {"tool": "Bash", "title": "cargo test"},
            "buttons": [[{"text": "Allow once", "data": "a:once"}, {"text": "Deny", "data": "a:deny"}]]
        }}),
    );
    let client_id = view
        .model
        .send("t1", "Wait for me", None, &[], &[])
        .unwrap();
    let local_id = format!("local-{client_id}");
    draw(&mut view);

    let drawn = &view.drawn.as_ref().unwrap().transcript;
    assert!(
        drawn.cards.iter().any(|c| c.message == "500"),
        "approval card under writing text is answerable"
    );
    assert!(
        drawn.spans.iter().any(|(id, _)| id == &local_id),
        "waiting prompt under writing text is selectable"
    );
    assert!(
        !drawn.spans.iter().any(|(id, _)| id == "written~k.1"),
        "writing row itself has no selectable span"
    );

    // A tool row above the writing text gets its detail while the text grows, and shows it.
    let ui = view.model.ui("t1");
    let tool_id = super::super::transcript::tool_part_id("long.121", "toolu_1");
    ui.view.unfolded.insert(tool_id);
    ui.view.tool_details.insert(
        "toolu_1".into(),
        super::super::transcript::ToolDetailState::Loaded(vendetta_app_wire::ToolDetail {
            key: "toolu_1".into(),
            name: "Bash".into(),
            status: vendetta_app_wire::ToolStatus::Ok,
            input: Vec::new(),
            input_truncated: false,
            output: Some("all 42 tests passed".into()),
            output_truncated: false,
        }),
    );
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "blocks": [
            {"block": "k.1", "at": 13, "text": " now..."}
        ]}),
    );
    let shown = draw(&mut view);
    let all_text = lines(&view).join("\n");
    assert!(
        all_text.contains("Running tests now..."),
        "writing text grew:\n{shown}"
    );
    assert!(
        all_text.contains("all 42 tests passed"),
        "tool detail above writing text is shown:\n{shown}"
    );
}

#[test]
#[ignore]
fn benchmark_writing_text_in_200_long_rows() {
    use std::time::Instant;
    let mut first = snapshot(true, 0);
    first["features"]["live_text"] = json!(true);
    first["topics"][1]["state"] = json!("running");
    let mut server = server();
    let long_body = "Here is a detailed analysis of the module.\n\n\
        | Metric | Before | After |\n| --- | ---: | ---: |\n| Latency | 12.4 ms | 1.8 ms |\n| Memory | 48 MB | 31 MB |\n\n\
        ```rust\nfn handle(input: &[u8]) -> usize {\n    input.iter().filter(|&&b| b != 0).count()\n}\n```\n\n\
        Everything checks out across all callers.";
    server.rows = (1..=200)
        .map(|n| {
            row(
                n,
                &format!("### Step {n}\n\n{long_body}"),
                &format!("s/{n}"),
            )
        })
        .collect();
    let mut view = chats(&[first]);
    view.open_chat("t1");
    draw(&mut view);
    server.serve(&mut view);
    while view.model.has_older("t1") {
        view.model.load_older("t1");
        server.serve(&mut view);
    }
    draw(&mut view);
    take(
        &mut view,
        json!({"type": "reply_text", "topic": "t1", "reset": true, "blocks": [
            {"block": "k.1", "at": 0, "text": "Start"}
        ]}),
    );
    draw(&mut view);
    let mut times = Vec::new();
    let mut offset = 5usize;
    for i in 0..40 {
        let chunk = format!(" word{i}");
        take(
            &mut view,
            json!({"type": "reply_text", "topic": "t1", "blocks": [
                {"block": "k.1", "at": offset, "text": chunk}
            ]}),
        );
        offset += chunk.len();
        let t0 = Instant::now();
        draw(&mut view);
        times.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "200 long rows growing live_text: median {:.3} ms, p95 {:.3} ms",
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    );
}
