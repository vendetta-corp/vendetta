//! All chats, against a made-up log that answers what the view asks.
use super::super::session::{Incoming, Link};
use super::super::tests::{fixture, view as chats};
use super::super::{Changed, ChatView, Focus, Outcome};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use vendetta_protocol::Icons;
use vendetta_ui_common::icons::IconSet;

const DAY: i64 = 24 * 60 * 60 * 1000;

/// The log of two computers: `desk`'s answers, and `attic` can't be reached.
#[derive(Default)]
pub(in crate::chat) struct Server {
    desk: Vec<Value>,
    attic: Vec<Value>,
    /// The rows of `desk`'s chat `long`.
    pub rows: Vec<Value>,
    /// The chats of `desk` told of as described anew.
    changed: Vec<Value>,
    /// Every ask is refused with this.
    pub refuses: Option<&'static str>,
    pub asked: Vec<String>,
}

fn at(rev: u64) -> Value {
    json!({"epoch": "one", "rev": rev, "seen": rev})
}

fn chat(id: &str, title: &str, ts: i64) -> Value {
    json!({"id": id, "harness": "claude", "project": "shop", "title": title, "created": 1,
        "n": 1, "ts": ts, "read_n": 0})
}

pub(in crate::chat) fn said(n: u64, text: &str) -> Value {
    let from = if n % 2 == 1 { "owner" } else { "agent" };
    let kind = if n % 2 == 1 { "message" } else { "reply" };
    let id = format!("long.{n}");
    json!({"chat": "long", "key": n, "n": n, "rev": n, "kind": kind, "ts": 1000 * n,
        "message": {"id": id, "topic": "long", "from": from, "ts": 1000 * n, "kind": "text", "format": "plain",
            "text": text}})
}

impl Server {
    fn answer(&mut self, action: &str, args: &Value) -> Value {
        match action {
            "computers" => json!({"computers": [
                {"worker": "w1", "name": "desk", "at": at(1)},
                {"worker": "w2", "name": "attic", "at": at(1), "as_of": vendetta_protocol::now_ms_i64() - DAY},
            ]}),
            "chats" if args["worker"] == "w1" => json!({"chats": self.desk}),
            "chats" => json!({"chats": self.attic}),
            "page" => {
                let before = args["before"].as_u64().unwrap_or(u64::MAX);
                let limit = args["limit"].as_u64().unwrap() as usize;
                let held = self
                    .rows
                    .iter()
                    .filter(|row| row["n"].as_u64() < Some(before));
                let held: Vec<_> = held.collect();
                let from = held.len().saturating_sub(limit);
                json!({"rows": held[from..], "more": from > 0, "at": at(self.rows.len() as u64)})
            }
            "changes" => {
                let since = args["at"]["rev"].as_u64().unwrap();
                let open = args["open"]
                    .as_array()
                    .is_some_and(|open| open.contains(&json!("long")));
                let new = self
                    .rows
                    .iter()
                    .filter(|row| open && row["rev"].as_u64() > Some(since));
                let new: Vec<_> = new.collect();
                let rev = self.rows.len().max(1) + self.changed.len();
                json!({"rows": new, "chats": self.changed, "at": at(rev as u64)})
            }
            "file" if args["offset"] == 0 => json!({"data": "bm90ZXM="}),
            "file" => json!({"data": ""}),
            other => panic!("asked for {other}"),
        }
    }

    /// Answers until the view asks for nothing more.
    pub fn serve(&mut self, view: &mut ChatView) {
        loop {
            let sent = std::mem::take(&mut view.model.outbox).into_iter();
            let (asks, others): (Vec<Value>, _) = sent.partition(|frame| frame["type"] == "log");
            view.model.outbox = others;
            if asks.is_empty() {
                return;
            }
            for ask in asks {
                let action = ask["action"].as_str().unwrap();
                self.asked.push(action.to_owned());
                let mut frame =
                    json!({"type": "log_result", "request": ask["request"], "action": action});
                match self.refuses {
                    Some(why) => (frame["ok"], frame["message"]) = (json!(false), json!(why)),
                    None => {
                        frame["ok"] = json!(true);
                        frame["value"] = self.answer(action, &ask["args"]);
                    }
                }
                take(view, frame);
            }
        }
    }
}

fn apply(view: &mut ChatView, incoming: Incoming) {
    let mut changed = Changed::default();
    view.absorb(incoming, &mut changed);
    view.settle(changed);
}

pub(in crate::chat) fn take(view: &mut ChatView, frame: Value) {
    apply(view, Incoming::Frame(frame));
}

pub(in crate::chat) fn told(view: &mut ChatView) {
    take(
        view,
        json!({"type": "events", "seq": 9999, "events": [{"type": "log", "worker": "w1"}]}),
    );
}

pub(in crate::chat) fn press(view: &mut ChatView, code: KeyCode) -> Outcome {
    view.key(KeyEvent::new(code, KeyModifiers::empty()))
}

fn typed(view: &mut ChatView, text: &str) {
    for c in text.chars() {
        press(view, KeyCode::Char(c));
    }
}

pub(in crate::chat) fn screen(view: &mut ChatView, width: u16, height: u16) -> String {
    let icons = IconSet::detect(Icons::Text);
    let rows = crate::test_support::rows(width, height, |frame| {
        view.draw(frame, frame.area(), &icons, false, None)
    });
    rows.join("\n")
}

/// All chats open over `server`, answered.
fn all(server: &mut Server) -> ChatView {
    let mut view = chats(&fixture("sync.json")[..1]);
    press(&mut view, KeyCode::Char('A'));
    screen(&mut view, 120, 30);
    server.serve(&mut view);
    view
}

pub(in crate::chat) fn server() -> Server {
    Server {
        desk: vec![
            chat("long", "Fix the till", 5000),
            chat("b", "Old plans", 3000),
        ],
        attic: vec![chat("c", "Roof repair", 4000)],
        rows: (1..=120).map(|n| said(n, &format!("words {n}."))).collect(),
        ..Server::default()
    }
}

#[test]
fn one_key_lists_every_chat_and_the_same_goes_back() {
    let mut server = server();
    let mut view = chats(&fixture("sync.json")[..1]);
    let before = screen(&mut view, 120, 30);
    assert!(view.model.outbox.iter().all(|frame| frame["type"] != "log"));
    press(&mut view, KeyCode::Char('A'));
    assert!(screen(&mut view, 120, 30).contains("Loading chats…"));
    server.serve(&mut view);
    let shown = screen(&mut view, 120, 30);
    let place = |words: &str| {
        shown
            .find(words)
            .unwrap_or_else(|| panic!("{words}: {shown}"))
    };
    assert!(shown.starts_with("All chats"), "{shown}");
    assert!(
        place("Fix the till") < place("Roof repair") && place("Roof repair") < place("Old plans")
    );
    // The kit's own words, and when an unreachable computer's chats are from.
    place("as of yesterday");
    place("attic offlin");
    press(&mut view, KeyCode::Char('A'));
    assert_eq!(screen(&mut view, 120, 30), before);
    // Nobody looks at it: what is new is not asked for.
    server.asked.clear();
    told(&mut view);
    server.serve(&mut view);
    assert!(server.asked.is_empty(), "{:?}", server.asked);
}

#[test]
fn a_search_looks_at_title_project_and_computer_and_escape_clears_it_first() {
    let mut view = all(&mut server());
    press(&mut view, KeyCode::Char('/'));
    typed(&mut view, "attic");
    let shown = screen(&mut view, 120, 30);
    assert!(
        shown.contains("Roof repair") && !shown.contains("Old plans"),
        "{shown}"
    );
    typed(&mut view, "zz");
    assert!(screen(&mut view, 120, 30).contains("No matches"));
    press(&mut view, KeyCode::Enter);
    press(&mut view, KeyCode::Esc);
    assert!(view.model.log.shown);
    assert!(screen(&mut view, 120, 30).contains("Old plans"));
    press(&mut view, KeyCode::Esc);
    assert!(!view.model.log.shown);
}

#[test]
fn a_chat_opens_at_its_newest_page_and_older_ones_come_past_the_top() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Enter);
    assert!(screen(&mut view, 120, 30).contains("Loading the chat…"));
    server.serve(&mut view);
    let shown = screen(&mut view, 120, 30);
    assert!(
        shown.contains("words 120.") && !shown.contains("words 71."),
        "{shown}"
    );
    assert_eq!(view.model.log.messages.len(), 50);
    for _ in 0..20 {
        press(&mut view, KeyCode::PageUp);
        server.serve(&mut view);
        screen(&mut view, 120, 30);
    }
    assert_eq!(view.model.log.messages.len(), 120);
    press(&mut view, KeyCode::Home);
    assert!(screen(&mut view, 120, 30).contains("words 1."));
    // Nothing of it was sent anywhere, and no live chat was read.
    assert!(view.model.outbox.iter().all(|frame| frame["type"] == "log"));
}

#[test]
fn new_messages_below_move_nothing_that_is_read() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Enter);
    server.serve(&mut view);
    screen(&mut view, 120, 30);
    press(&mut view, KeyCode::PageUp);
    let read = |shown: &str| {
        shown
            .lines()
            .skip(3)
            .take(20)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let before = screen(&mut view, 120, 30);
    server.rows.push(said(121, "words 121."));
    told(&mut view);
    server.serve(&mut view);
    let after = screen(&mut view, 120, 30);
    assert_eq!(read(&before), read(&after));
    // The owner's own is not counted as new.
    assert!(before.contains("↓ Newest") && after.contains("↓ Newest"));
    server.rows.push(said(122, "words 122."));
    told(&mut view);
    server.serve(&mut view);
    assert!(screen(&mut view, 120, 30).contains("↓ 1 new"));
    // What a turn says between its steps is not drawn, and counts for nothing.
    let mut between = said(124, "");
    between["message"]["format"] = json!("progress");
    between["message"]["responses"] = json!(["Looking at the till."]);
    server.rows.push(between);
    told(&mut view);
    server.serve(&mut view);
    assert!(screen(&mut view, 120, 30).contains("↓ 1 new"));
    press(&mut view, KeyCode::End);
    assert!(screen(&mut view, 120, 30).contains("words 122."));
}

#[test]
fn the_chat_offline_says_as_of_when_it_is() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Char('2'));
    server.serve(&mut view);
    let shown = screen(&mut view, 160, 30);
    assert!(
        shown.contains("attic can't be reached. This is the chat as of yesterday"),
        "{shown}"
    );
    // Where that takes two lines, and in the list, the time still shows.
    let shown = screen(&mut view, 90, 30);
    let now = vendetta_protocol::now_ms_i64();
    // Answered this minute or the last.
    let times = [0, 60_000].map(|ago| super::moment(now - DAY - ago, now));
    let times = times.map(|moment| moment.rsplit(' ').next().unwrap().to_owned());
    let told = |time: &String| shown.matches(time).count() >= 2;
    assert!(times.iter().any(told), "{shown}");
}

#[test]
fn the_first_message_is_reached_below_notices_that_take_lines() {
    let mut server = server();
    server.rows.truncate(12);
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Char('2'));
    server.serve(&mut view);
    // The chat beside the list has no room for its notice in one line.
    let (width, height) = (40, 14);
    for _ in 0..12 {
        screen(&mut view, width, height);
        press(&mut view, KeyCode::PageUp);
    }
    let shown = screen(&mut view, width, height);
    assert!(shown.contains("1 January 1970"), "{shown}");
    // Down again it moves at once.
    press(&mut view, KeyCode::PageDown);
    assert!(!screen(&mut view, width, height).contains("words 1."));
    // In a window that shows it whole, it stands at its end, as reading it takes.
    let scrolled = |view: &ChatView| view.model.chats.values().any(|ui| ui.view.scroll > 0);
    assert!(scrolled(&view));
    screen(&mut view, 120, 200);
    assert!(!scrolled(&view));
}

#[test]
fn a_window_too_narrow_for_two_columns_is_drawn() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Char('2'));
    server.serve(&mut view);
    for width in 1..=24 {
        screen(&mut view, width, 14);
    }
}

#[test]
fn a_change_in_another_chat_builds_nothing_of_the_open_one_again() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Enter);
    server.serve(&mut view);
    // Followed from before the page: what that has already is told once more.
    told(&mut view);
    server.serve(&mut view);
    screen(&mut view, 120, 30);
    let built = view.generation;
    server.desk[1]["title"] = json!("Newer plans");
    server.desk[1]["ts"] = json!(9000);
    server.changed = vec![server.desk[1].clone()];
    told(&mut view);
    server.serve(&mut view);
    assert!(screen(&mut view, 120, 30).contains("Newer plans"));
    assert_eq!(view.generation, built);
}

#[test]
fn a_chat_opened_from_elsewhere_before_it_is_listed_does_not_wait_behind_all_chats() {
    let mut server = server();
    let mut view = all(&mut server);
    assert!(!view.open_conversation("not listed yet"));
    assert!(!view.model.log.shown && view.model.wanted.is_some());
}

#[test]
fn what_was_refused_says_so_and_ctrl_r_tries_again() {
    let mut server = Server {
        refuses: Some("The log is away"),
        ..server()
    };
    let mut view = all(&mut server);
    let shown = screen(&mut view, 120, 30);
    assert!(
        shown.contains("Chats unavailable") && shown.contains("Ctrl+R Retry"),
        "{shown}"
    );
    assert!(shown.contains("The log is away"), "{shown}");
    server.refuses = None;
    view.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    server.serve(&mut view);
    assert!(screen(&mut view, 120, 30).contains("Fix the till"));
}

#[test]
fn tool_calls_show_as_one_quiet_line_between_the_messages() {
    let mut server = server();
    server.rows = vec![said(1, "Count it."), said(4, "Forty two.")];
    for n in [2, 3] {
        let call = json!({"chat": "long", "key": n, "n": n, "rev": n, "kind": "tool", "ts": 1000, "name": "Bash"});
        server.rows.insert(n - 1, call);
    }
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Enter);
    server.serve(&mut view);
    let shown = screen(&mut view, 120, 30);
    let at = |words: &str| {
        shown
            .find(words)
            .unwrap_or_else(|| panic!("{words}: {shown}"))
    };
    assert!(at("Count it.") < at("2 tool calls") && at("Bash ×2") < at("Forty two."));
}

#[test]
fn enter_goes_to_the_live_chat_while_there_is_one() {
    let mut server = server();
    server.desk[0]["fleet_key"] = json!("conversation");
    let mut view = all(&mut server);
    let topics = &mut view.model.chat.state.topics;
    topics.get_mut("t1").unwrap().fleet_key = Some("conversation".into());
    press(&mut view, KeyCode::Char('1'));
    server.serve(&mut view);
    assert!(screen(&mut view, 120, 30).contains("Enter opens the chat, to write"));
    // Words pasted here go to no chat.
    view.paste("not for anyone");
    assert!(view.composer.text().is_empty() && view.focus == Focus::Chat);
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.open.as_deref(), Some("t1"));
    assert!(!view.model.log.shown);
    // One whose agent is gone stays to be read.
    press(&mut view, KeyCode::Char('A'));
    press(&mut view, KeyCode::Char('3'));
    press(&mut view, KeyCode::Enter);
    assert!(view.model.log.shown);
}

#[test]
fn a_message_is_found_copied_and_offers_no_reply() {
    let mut server = server();
    let mut view = all(&mut server);
    press(&mut view, KeyCode::Enter);
    server.serve(&mut view);
    screen(&mut view, 120, 30);
    press(&mut view, KeyCode::Char('f'));
    typed(&mut view, "words 80.");
    press(&mut view, KeyCode::Enter);
    assert!(screen(&mut view, 120, 30).contains("words 80."));
    press(&mut view, KeyCode::Char('C'));
    assert_eq!(view.copied, ["words 80."]);
    press(&mut view, KeyCode::Char('.'));
    let shown = screen(&mut view, 120, 30);
    assert!(
        shown.contains("Read in full") && !shown.contains("Reply"),
        "{shown}"
    );
}

#[test]
fn it_is_there_again_after_the_link_was_lost() {
    let mut server = server();
    let mut view = all(&mut server);
    apply(&mut view, Incoming::Link(Link::Waiting(3.0)));
    assert!(screen(&mut view, 120, 30).contains("Fix the till"));
    server.desk.push(chat("d", "Made meanwhile", 9000));
    server.asked.clear();
    apply(&mut view, Incoming::Link(Link::Online));
    server.serve(&mut view);
    assert!(
        server.asked.contains(&"computers".to_owned()),
        "{:?}",
        server.asked
    );
}

/// With 5000 chats, what a key or an answer costs before the next frame.
#[test]
fn thousands_of_chats_are_laid_out_only_where_they_show() {
    let mut server = Server {
        desk: (0..5000)
            .map(|n| chat(&format!("c{n}"), &format!("Chat {n}"), n))
            .collect(),
        ..Server::default()
    };
    let mut view = all(&mut server);
    let time = |view: &mut ChatView, what: &str, run: &dyn Fn(&mut ChatView)| {
        let start = std::time::Instant::now();
        run(view);
        let shown = screen(view, 120, 50);
        eprintln!("{what}: {:?}", start.elapsed());
        shown
    };
    time(&mut view, "open", &|view| {
        press(view, KeyCode::Char('A'));
        press(view, KeyCode::Char('A'));
    });
    time(&mut view, "one frame", &|_| {});
    let end = time(&mut view, "to the end", &|view| {
        press(view, KeyCode::End);
    });
    assert!(
        end.contains("Chat 0 ") && !end.contains("Chat 4999"),
        "{end}"
    );
    press(&mut view, KeyCode::Char('/'));
    let found = time(&mut view, "search", &|view| typed(view, "4321"));
    assert!(found.contains("Chat 4321"), "{found}");
}
