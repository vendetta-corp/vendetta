//! Group chats in the Chats view, over a model fed what the app plugin sends of them.
use super::super::session::Incoming;
use super::super::tests::{fixture, view};
use super::super::{ChatView, Focus, Outcome};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use vendetta_ui_common::icons::IconSet;

const GROUP: &str = "group-7c1f09ab52e6d344";

fn member(no: u32, name: &str, topic: &str) -> Value {
    json!({"no": no, "name": name, "topic": topic, "harness": "claude"})
}

fn ask(row: u64, from: u32, member: u32, state: &str, more: Value) -> Value {
    let mut ask = json!({"row": row, "from": from, "member": member, "state": state});
    let more = more.as_object().unwrap().clone();
    ask.as_object_mut().unwrap().extend(more);
    ask
}

/// What `by` (0: the owner) wrote as the group's message `n`.
fn said(n: u64, by: u32, text: &str, to: &[u32]) -> Value {
    let from = if by == 0 { "owner" } else { "agent" };
    json!({"id": format!("g{n}"), "topic": GROUP, "from": from, "ts": super::now_ms() - 600_000 + n as i64 * 1000,
        "kind": "text", "text": text, "format": if by == 0 { "plain" } else { "markdown" },
        "in_group": {"n": n, "by": by, "to": to}})
}

/// A group's chat.
fn topic_of(id: &str, title: &str, state: &str, group: Value) -> Value {
    let mut topic = fixture("sync.json")[0]["topics"][2].clone();
    topic.as_object_mut().unwrap().remove("group");
    let own = json!({"id": id, "title": title, "state": state, "created_ms": super::now_ms(),
        "group_chat": group});
    let own = own.as_object().unwrap().clone();
    topic.as_object_mut().unwrap().extend(own);
    topic
}

/// The fixture's chats and one group, which has `members`, `asks` and `messages`.
fn snapshot(state: &str, group: Value, messages: Vec<Value>) -> Value {
    let mut frame = fixture("sync.json")[0].clone();
    frame["features"]["groups"] = json!(true);
    let topic = topic_of(GROUP, "Launch", state, group);
    let sections = frame["list"]["sections"].as_array_mut().unwrap();
    let row = json!({"band": "live", "depth": 0, "topic": GROUP});
    sections.push(json!({"id": "", "title": "Other", "rows": [row]}));
    frame["topics"].as_array_mut().unwrap().push(topic);
    frame["messages"].as_array_mut().unwrap().extend(messages);
    frame
}

fn opened(frame: Value) -> ChatView {
    let mut view = view(&[frame]);
    view.open_chat(GROUP);
    view.model.outbox.clear();
    view
}

/// Copy (t1) and Photos (t2), and what they and the owner said.
fn two(state: &str, asks: Value, more: Value) -> Value {
    let mut group = json!({"members": [member(1, "Copy", "t1"), member(2, "Photos", "t2")],
        "asks": asks});
    let more = more.as_object().unwrap().clone();
    group.as_object_mut().unwrap().extend(more);
    let messages = vec![
        said(1, 0, "@Copy write the text", &[1]),
        said(2, 1, "It is written. @Photos which picture?", &[2]),
    ];
    snapshot(state, group, messages)
}

fn drawn(view: &mut ChatView, width: u16, height: u16) -> Vec<String> {
    let icons = IconSet::detect(vendetta_protocol::Icons::Text);
    let rows = crate::test_support::trimmed(width, height, |frame| {
        view.draw(frame, frame.area(), &icons, false, None)
    });
    view.look(false);
    rows
}

fn screen(view: &mut ChatView) -> String {
    drawn(view, 120, 36).join("\n")
}

fn press(view: &mut ChatView, code: KeyCode) -> Outcome {
    view.key(KeyEvent::new(code, KeyModifiers::empty()))
}

fn chord(view: &mut ChatView, c: char, with: KeyModifiers) {
    view.key(KeyEvent::new(KeyCode::Char(c), with));
}

fn typed(view: &mut ChatView, text: &str) {
    for c in text.chars() {
        press(view, KeyCode::Char(c));
    }
}

/// The `agents` actions asked for, with their arguments, and forgets them.
fn acted(view: &mut ChatView) -> Vec<(String, Value)> {
    let sent = std::mem::take(&mut view.model.outbox);
    let acts = sent.into_iter().filter(|frame| frame["type"] == "agents");
    acts.map(|frame| {
        let action = frame["action"].as_str().unwrap().to_owned();
        (action, frame["args"].clone())
    })
    .collect()
}

fn answered(view: &mut ChatView, request: &Value, result: Result<Value, &str>) {
    let frame = match result {
        Ok(value) => {
            json!({"type": "agents_result", "request": request, "ok": true, "value": value})
        }
        Err(why) => {
            json!({"type": "agents_result", "request": request, "ok": false, "message": why})
        }
    };
    absorbed(view, frame);
}

fn absorbed(view: &mut ChatView, frame: Value) {
    let mut changed = super::super::model::Changed::default();
    view.absorb(Incoming::Frame(frame), &mut changed);
    view.settle(changed);
}

#[test]
fn a_group_names_its_writers_and_says_how_each_ask_stands() {
    let asks = json!([
        ask(1, 0, 1, "own_chat", json!({})),
        ask(2, 1, 2, "held", json!({}))
    ]);
    let mut view = opened(two("idle", asks, json!({})));
    let screen = screen(&mut view);
    for says in [
        "Copy",
        "Copy answered in its own chat",
        "Copy asks Photos  . Let it answer · Cancel",
        "Ctrl+X stop",
        "Copy, Photos",
    ] {
        assert!(screen.contains(says), "{says}:\n{screen}");
    }
    // It says nowhere that an agent works: the one that does is in the list.
    assert_eq!(screen.matches("Working").count(), 1, "{screen}");
}

#[test]
fn a_dot_lets_an_agent_answer_or_takes_its_ask_back() {
    let asks = json!([ask(2, 1, 2, "held", json!({}))]);
    let mut view = opened(two("idle", asks, json!({})));
    screen(&mut view);
    // None is selected: the newest with something to do.
    press(&mut view, KeyCode::Char('.'));
    let menu = screen(&mut view);
    assert!(menu.contains("Let it answer · Photos"), "{menu}");
    assert!(menu.contains("Open Copy's own chat"), "{menu}");
    press(&mut view, KeyCode::Enter);
    let args = json!({"topic": GROUP, "row": 2, "no": 2});
    let asked = acted(&mut view);
    assert_eq!(asked, [("group_ask_again".to_owned(), args.clone())]);
    // The same again while that is on its way is one.
    press(&mut view, KeyCode::Char('.'));
    press(&mut view, KeyCode::Enter);
    assert_eq!(acted(&mut view), []);
    press(&mut view, KeyCode::Char('.'));
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Enter);
    assert_eq!(acted(&mut view), [("group_cancel_ask".to_owned(), args)]);
}

/// Copy asks the owner what `card`, a message of its own chat, says.
fn asking(waits_for: &str, mut card: Value) -> Value {
    card["ts"] = json!(super::now_ms());
    let asks = json!([ask(1, 0, 1, "given", json!({}))]);
    let mut frame = two(waits_for, asks, json!({}));
    frame["topics"][1]["state"] = json!(waits_for);
    frame["topics"][4]["group_chat"]["members"][0]["waits_for"] = json!(waits_for);
    frame["messages"].as_array_mut().unwrap().push(card);
    frame
}

#[test]
fn a_members_question_is_answered_where_it_was_asked() {
    let mut view = opened(asking(
        "question",
        fixture("question.json")[2]["message"].clone(),
    ));
    let shown = screen(&mut view);
    let at = |words: &str| {
        shown
            .find(words)
            .unwrap_or_else(|| panic!("{words}:\n{shown}"))
    };
    // It needs the owner once.
    assert!(shown.contains("1 need you"), "{shown}");
    assert!(at("write the text") < at("Copy has a question for you"));
    assert!(at("Copy has a question for you") < at("Who hears about it?"));
    assert!(at("Who hears about it?") < at("It is written"), "{shown}");
    press(&mut view, KeyCode::Char('2'));
    let sent = &view.model.outbox;
    let press_of = sent.iter().find(|frame| frame["type"] == "press").unwrap();
    // To the member's own chat, whose card it is.
    assert_eq!(press_of["topic"], "t1", "{press_of}");
    assert_eq!(press_of["message"], "201", "{press_of}");
    assert_eq!(view.model.open.as_deref(), Some(GROUP));
}

/// The open approval `id` of the member whose chat is `topic`, which Always allow can answer.
fn approval(id: &str, topic: &str, ts: i64) -> Value {
    json!({"id": id, "topic": topic, "from": "agent", "ts": ts, "kind": "text", "format": "plain",
        "text": "Approval needed",
        "buttons": [[{"text": "Allow once", "data": format!("a:{id}:allow")},
            {"text": "Deny", "data": format!("a:{id}:deny"), "role": "cancel"}]],
        "always": {"data": format!("a:{id}:always"), "label": "Always allow", "says": "Bash(ls)"},
        "approval": {"tool": "Bash", "title": format!("Request {id}"), "code": "ls",
            "answerable": {"by": "now"}}})
}

/// What was pressed, by its chat and data, and forgets it.
fn pressed(view: &mut ChatView) -> Vec<(String, String)> {
    let sent = std::mem::take(&mut view.model.outbox);
    let presses = sent.into_iter().filter(|frame| frame["type"] == "press");
    let word = |value: &Value| value.as_str().unwrap().to_owned();
    presses
        .map(|frame| (word(&frame["topic"]), word(&frame["data"])))
        .collect()
}

#[test]
fn of_several_cards_a_key_answers_only_the_selected_one() {
    let asks = json!([
        ask(1, 0, 1, "given", json!({})),
        ask(2, 1, 2, "given", json!({}))
    ]);
    let mut frame = two("approval", asks, json!({}));
    let now = super::now_ms();
    for (at, topic) in [(0, 1), (1, 2)] {
        frame["topics"][topic]["state"] = json!("approval");
        frame["topics"][4]["group_chat"]["members"][at]["waits_for"] = json!("approval");
    }
    // Copy's, the newest, stands over that of Photos.
    let cards = [
        approval("901", "t2", now - 9000),
        approval("902", "t1", now),
    ];
    frame["messages"].as_array_mut().unwrap().extend(cards);
    let mut view = opened(frame);
    let shown = drawn(&mut view, 120, 60).join("\n");
    let at = |words: &str| {
        shown
            .find(words)
            .unwrap_or_else(|| panic!("{words}:\n{shown}"))
    };
    assert!(at("Request 902") < at("Request 901"), "{shown}");
    assert_eq!(shown.matches("[Allow once]").count(), 2, "{shown}");
    assert!(!shown.contains("1 [Allow once]") && !shown.contains("2 [Deny]"));
    assert_eq!(shown.matches("[Always allow…]").count(), 2, "{shown}");
    assert!(!shown.to_lowercase().contains("alt+a ["), "{shown}");
    view.focus = Focus::Chat;
    press(&mut view, KeyCode::Char('1'));
    assert!(
        drawn(&mut view, 120, 60)
            .join("\n")
            .contains("select one, then answer")
    );
    chord(&mut view, 'a', KeyModifiers::ALT);
    assert!(view.dialog.is_none() && pressed(&mut view).is_empty());
    assert_eq!(view.model.open.as_deref(), Some(GROUP));

    // Upwards: the lower card, then the upper one.
    for (topic, id, other) in [("t2", "901", "902"), ("t1", "902", "901")] {
        while view.model.ui(GROUP).view.selected.as_deref() != Some(id) {
            press(&mut view, KeyCode::Up);
            drawn(&mut view, 120, 60);
        }
        let shown = drawn(&mut view, 120, 60).join("\n");
        assert_eq!(shown.matches("1 [Allow once]").count(), 1, "{shown}");
        let after = |id: &str| {
            let card = &shown[shown.find(&format!("Request {id}")).unwrap()..];
            card.lines()
                .find(|line| line.contains("[Allow once]"))
                .unwrap()
        };
        assert!(after(id).contains("1 [Allow once]"), "{shown}");
        assert!(!after(other).contains("1 [Allow once]"), "{shown}");
        press(&mut view, KeyCode::Char('1'));
        let allows = (topic.to_owned(), format!("a:{id}:allow"));
        assert_eq!(pressed(&mut view), [allows]);
        chord(&mut view, 'a', KeyModifiers::ALT);
        let Some(super::super::Dialog::Press { message, .. }) = &view.dialog else {
            panic!("{:?}", view.dialog)
        };
        assert_eq!(message, id);
        press(&mut view, KeyCode::Esc);
        drawn(&mut view, 120, 60);
    }

    // Down past the last, none is selected again.
    while view.model.ui(GROUP).view.selected.is_some() {
        press(&mut view, KeyCode::Down);
    }
    let shown = drawn(&mut view, 120, 60).join("\n");
    assert!(!shown.contains("1 [Allow once]"), "{shown}");

    // One alone is answered as in any chat, once it stood there a moment.
    let gone = json!({"type": "buttons_cleared", "seq": 11, "topic": "t1", "id": "902",
        "answerable": {"by": "message", "reason": "exited"}});
    absorbed(&mut view, gone);
    let shown = drawn(&mut view, 120, 60).join("\n");
    assert_eq!(shown.matches("1 [Allow once]").count(), 1, "{shown}");
    press(&mut view, KeyCode::Char('1'));
    let allows = ("t2".to_owned(), "a:901:allow".to_owned());
    assert_eq!(pressed(&mut view), [allows]);
}

#[test]
fn an_at_offers_the_members_first_and_words_that_name_nobody_say_so() {
    let mut view = opened(two("idle", json!([]), json!({})));
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.focus, Focus::Composer);
    typed(&mut view, "well done");
    let nobody = "This asks nobody. Name an agent with @, or reply to one.";
    assert!(screen(&mut view).contains(nobody));
    typed(&mut view, " @");
    let menu = screen(&mut view);
    let at = |words: &str| {
        let row = menu.lines().position(|line| line.contains(words));
        row.unwrap_or_else(|| panic!("{words}:\n{menu}"))
    };
    let (copy, photos) = (at("Copy     In this group"), at("Photos   In this group"));
    assert!(copy < photos && photos < at("Resumed  vendetta"), "{menu}");
    // Their own chats are not offered beside them.
    assert!(!menu.contains("Fix it   vendetta") && !menu.contains("Review   vendetta"));
    assert!(!menu.contains(nobody), "{menu}");
    typed(&mut view, "ph");
    let menu = screen(&mut view);
    press(&mut view, KeyCode::Tab);
    let text = view.composer.text();
    assert!(text.starts_with("well done @Photos"), "{text}\n{menu}");
    assert!(!screen(&mut view).contains(nobody));
    press(&mut view, KeyCode::Enter);
    let sent = view.model.outbox.iter().find(|f| f["type"] == "send");
    let sent = sent.unwrap();
    assert_eq!(sent["topic"], GROUP);
    assert_eq!(sent["text"].as_str().unwrap().trim(), "well done @Photos");
    assert_eq!(sent.get("mentions"), None, "{sent}");
}

#[test]
fn a_group_takes_no_queue_and_ctrl_x_stops_it_without_asking() {
    let asks = json!([ask(1, 0, 1, "given", json!({}))]);
    let mut view = opened(two("running", asks, json!({})));
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "@Copy later");
    view.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
    assert!(view.model.outbox.iter().all(|f| f["type"] != "queue"));
    assert!(screen(&mut view).contains("A group has no queue"));
    assert_eq!(view.composer.text(), "@Copy later");
    chord(&mut view, 'x', KeyModifiers::CONTROL);
    let stopped = ("interrupt".to_owned(), json!({"topic": GROUP}));
    assert_eq!(acted(&mut view), [stopped]);
    // Nothing runs or waits: nothing to stop, and never the dialog that ends an agent.
    let mut view = opened(two("idle", json!([]), json!({})));
    chord(&mut view, 'x', KeyModifiers::CONTROL);
    assert!(view.model.outbox.is_empty() && view.dialog.is_none());
}

#[test]
fn a_group_that_cannot_be_reached_says_so_and_a_closed_one_takes_nothing() {
    let mut view = opened(two(
        "idle",
        json!([ask(2, 1, 2, "held", json!({}))]),
        json!({"away": true}),
    ));
    let away = screen(&mut view);
    assert!(away.contains("can't be reached"), "{away}");
    assert!(!away.contains("Let it answer"), "{away}");
    let closed = "Its sandbox was deleted. You can read it or delete it.";
    let mut view = opened(two("idle", json!([]), json!({"out_of_use": closed})));
    let shown = screen(&mut view);
    assert!(shown.contains(closed), "{shown}");
    press(&mut view, KeyCode::Enter);
    typed(&mut view, "@Copy go on");
    press(&mut view, KeyCode::Enter);
    assert!(view.model.outbox.iter().all(|f| f["type"] != "send"));
}

fn agents(view: &mut ChatView) {
    chord(view, '.', KeyModifiers::ALT);
    let menu = screen(view);
    let entries = &view.chat_menu.as_ref().unwrap().entries;
    let at = entries
        .iter()
        .position(|entry| entry.label == vendetta_kit::group::AGENTS);
    let at = at.unwrap_or_else(|| panic!("{menu}"));
    for _ in 0..at {
        press(view, KeyCode::Down);
    }
    press(view, KeyCode::Enter);
}

#[test]
fn the_agents_dialog_adds_names_stops_and_takes_out() {
    let mut frame = two(
        "running",
        json!([ask(2, 1, 2, "given", json!({}))]),
        json!({}),
    );
    frame["topics"][4]["group_chat"]["members"][1]["busy"] = json!(true);
    let mut view = opened(frame);
    agents(&mut view);
    let shown = screen(&mut view);
    assert!(
        shown.contains("Copy") && shown.contains("a add agent"),
        "{shown}"
    );
    assert!(!shown.contains("s stop it"), "{shown}");
    press(&mut view, KeyCode::Down);
    assert!(screen(&mut view).contains("s stop it"));
    press(&mut view, KeyCode::Char('s'));
    let of = |more: Value| {
        let mut args = json!({"topic": GROUP});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        args
    };
    assert_eq!(
        acted(&mut view),
        [("interrupt".into(), of(json!({"no": 2})))]
    );
    press(&mut view, KeyCode::F(2));
    for _ in 0.."Photos".len() {
        press(&mut view, KeyCode::Backspace);
    }
    typed(&mut view, "Pictures");
    press(&mut view, KeyCode::Enter);
    let named = of(json!({"no": 2, "name": "Pictures"}));
    assert_eq!(acted(&mut view), [("group_rename_member".into(), named)]);
    press(&mut view, KeyCode::Char('a'));
    let picks = screen(&mut view);
    assert!(picks.contains("Resumed"), "{picks}");
    typed(&mut view, "resu");
    press(&mut view, KeyCode::Enter);
    let added = of(json!({"agent": "t3"}));
    assert_eq!(acted(&mut view), [("group_add".into(), added)]);
    press(&mut view, KeyCode::Delete);
    assert!(screen(&mut view).contains("Remove Photos?"));
    press(&mut view, KeyCode::Enter);
    assert_eq!(
        acted(&mut view),
        [("group_remove".into(), of(json!({"no": 2})))]
    );
    // Enter goes to the member's own chat.
    press(&mut view, KeyCode::Up);
    press(&mut view, KeyCode::Enter);
    assert_eq!(view.model.open.as_deref(), Some("t1"));
}

#[test]
fn a_group_is_made_of_picked_agents_and_opens() {
    let mut view = opened(two("idle", json!([]), json!({})));
    assert!(view.has_groups());
    view.new_group();
    typed(&mut view, "rev");
    press(&mut view, KeyCode::Char(' '));
    press(&mut view, KeyCode::F(2));
    typed(&mut view, "er");
    press(&mut view, KeyCode::Enter);
    let shown = screen(&mut view);
    assert!(
        shown.contains("[x] Review") && shown.contains("here: Reviewer"),
        "{shown}"
    );
    press(&mut view, KeyCode::Enter);
    let request = view.model.outbox.last().unwrap()["request"].clone();
    let made = acted(&mut view);
    assert_eq!(made.len(), 1);
    let (action, args) = &made[0];
    assert_eq!(action, "group_create");
    assert_eq!(args["title"], "Reviewer");
    assert_eq!(args["agents"], json!([{"topic": "t2", "name": "Reviewer"}]));
    let id = args["group"].as_str().unwrap().to_owned();
    assert!(id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    // Refused, it says why and keeps all; the same content again is the same group.
    answered(
        &mut view,
        &request,
        Err("Review can't join: it is another person's"),
    );
    assert!(screen(&mut view).contains("Review can't join"));
    press(&mut view, KeyCode::Enter);
    let request = view.model.outbox.last().unwrap()["request"].clone();
    assert_eq!(acted(&mut view)[0].1["group"], json!(id));
    // It is in the list before its answer comes, or after.
    let topic = format!("group-{id}");
    answered(&mut view, &request, Ok(json!({"topic": topic})));
    assert!(view.dialog.is_none());
    let group = json!({"members": [member(1, "Reviewer", "t2")]});
    let made = topic_of(&topic, "Reviewer", "idle", group);
    let made = json!({"type": "topic", "seq": 11, "topic": made});
    absorbed(&mut view, made);
    assert_eq!(view.model.open.as_deref(), Some(topic.as_str()));
}

/// Asks for a group of Review, called Reviews, and gives the request and the id.
fn makes_reviews(view: &mut ChatView) -> (Value, String) {
    view.new_group();
    typed(view, "rev");
    press(view, KeyCode::Char(' '));
    press(view, KeyCode::Tab);
    typed(view, "Reviews");
    press(view, KeyCode::Enter);
    let request = view.model.outbox.last().unwrap()["request"].clone();
    let made = acted(view);
    assert_eq!(made[0].0, "group_create");
    (request, made[0].1["group"].as_str().unwrap().to_owned())
}

fn reviews() -> Value {
    let group = json!({"members": [member(1, "Review", "t2")]});
    topic_of("group-reviews", "Reviews", "idle", group)
}

#[test]
fn a_new_group_whose_answer_was_lost_is_the_same_one_when_made_again() {
    let mut view = opened(two("idle", json!([]), json!({})));
    let (request, id) = makes_reviews(&mut view);
    answered(&mut view, &request, Err("No answer came"));
    press(&mut view, KeyCode::Esc);
    assert!(view.dialog.is_none());
    let (request, again) = makes_reviews(&mut view);
    assert_eq!(again, id);
    // Known to be made, the next of the same choices is another.
    answered(&mut view, &request, Ok(json!({"topic": "group-reviews"})));
    let (request, next) = makes_reviews(&mut view);
    assert_ne!(next, id);
    // One deleted meanwhile can't be made again by its id.
    answered(&mut view, &request, Err("No answer came"));
    press(&mut view, KeyCode::Esc);
    absorbed(
        &mut view,
        json!({"type": "topic", "seq": 11, "topic": reviews()}),
    );
    absorbed(
        &mut view,
        json!({"type": "topic_deleted", "seq": 12, "topic": "group-reviews"}),
    );
    assert_ne!(makes_reviews(&mut view).1, next);
}

#[test]
fn a_new_group_listed_late_opens_over_nothing() {
    for late in [false, true] {
        let mut view = opened(two("idle", json!([]), json!({})));
        let (request, _) = makes_reviews(&mut view);
        answered(&mut view, &request, Ok(json!({"topic": "group-reviews"})));
        let (_, since) = view.model.wanted_topic.as_mut().unwrap();
        if late {
            *since -= std::time::Duration::from_secs(31);
        }
        absorbed(
            &mut view,
            json!({"type": "topic", "seq": 11, "topic": reviews()}),
        );
        let open = if late { GROUP } else { "group-reviews" };
        assert_eq!(view.model.open.as_deref(), Some(open));
        assert!(view.model.wanted_topic.is_none());
    }
}

#[test]
fn without_groups_nothing_of_them_shows() {
    let mut view = view(&fixture("sync.json")[..1]);
    assert!(!view.has_groups());
    view.open_chat("t2");
    let mut shown = screen(&mut view);
    chord(&mut view, '.', KeyModifiers::ALT);
    shown += &screen(&mut view);
    press(&mut view, KeyCode::Esc);
    press(&mut view, KeyCode::Char('?'));
    shown += &drawn(&mut view, 160, 120).join("\n");
    assert!(shown.contains("Rename"), "{shown}");
    assert!(!shown.to_lowercase().contains("group"), "{shown}");
}

#[test]
fn a_groups_row_says_who_is_in_it_or_who_asks() {
    let row = |frame: Value| {
        let mut view = view(&[frame]);
        let lines = drawn(&mut view, 160, 30);
        let is_it = |line: &&String| line.contains("Launch");
        lines.iter().find(is_it).unwrap().clone()
    };
    let idle = row(two("idle", json!([]), json!({})));
    assert!(idle.contains("Copy, Photos"), "{idle}");
    let mut asks = two(
        "approval",
        json!([ask(1, 0, 1, "given", json!({}))]),
        json!({}),
    );
    asks["topics"][4]["group_chat"]["members"][0]["waits_for"] = json!("approval");
    let asks = row(asks);
    assert!(asks.contains("Copy needs your approval"), "{asks}");
}

#[test]
fn renaming_and_deleting_speak_of_the_group() {
    let mut view = opened(two("idle", json!([]), json!({})));
    press(&mut view, KeyCode::F(2));
    assert!(screen(&mut view).contains("Rename group"));
    press(&mut view, KeyCode::Esc);
    press(&mut view, KeyCode::Delete);
    let shown = drawn(&mut view, 200, 36).join("\n");
    assert!(
        shown.contains("Its messages go for good. The agents and their"),
        "{shown}"
    );
    assert!(!shown.contains("Its agent stops"), "{shown}");
}

/// Ana (3) and Bo (4) in it, as `you` reads it.
fn with_people(you: u32) -> Value {
    let person = |no: u32, name: &str| match you {
        0 => json!({"no": no, "name": name, "person": name.to_lowercase()}),
        _ => json!({"no": no, "name": name}),
    };
    let agents = match you {
        0 => json!([member(1, "Copy", "t1")]),
        _ => json!([{"no": 1, "name": "Copy"}]),
    };
    let group = json!({"you": you, "members": agents, "asks": [],
        "people": [person(3, "Ana"), person(4, "Bo")]});
    let from = |mut row: Value, name: &str| {
        row["from"] = json!("owner");
        row["origin"] = json!({"kind": "person", "name": name});
        row
    };
    let mut last = from(said(3, 4, "Saturday is fine", &[]), "bo");
    last["in_group"]["re_earlier"] = json!(true);
    let mut reply = said(2, 1, "It is written", &[]);
    reply["in_group"]["withheld"] = json!([{"mime": "image/png", "size": 48_000}]);
    let mut first = said(1, 0, "@Copy write the text", &[1]);
    if you != 0 {
        first = from(first, "The owner");
        first["in_group"]["to"] = json!([]);
    }
    let messages = vec![first, reply, last];
    snapshot("idle", group, messages)
}

#[test]
fn a_person_is_told_by_the_groups_name_and_what_is_withheld_is_said() {
    let shown = screen(&mut opened(with_people(0)));
    assert!(shown.contains("From Bo"), "{shown}");
    assert!(shown.contains("An earlier message"), "{shown}");
    let mut view = opened(with_people(3));
    let shown = screen(&mut view);
    for says in [
        "From the owner",
        "From Bo",
        "A file (48 KB) only the owner can open.",
    ] {
        assert!(shown.contains(says), "{says}: {shown}");
    }
    assert!(!shown.contains("You ·"), "{shown}");
}

#[test]
fn the_owner_adds_a_person_with_what_they_read_chosen_and_takes_them_out() {
    let mut view = opened(with_people(0));
    agents(&mut view);
    let shown = screen(&mut view);
    assert!(
        shown.contains("Ana") && shown.contains("p add person"),
        "{shown}"
    );
    press(&mut view, KeyCode::Char('p'));
    assert!(screen(&mut view).contains("Reading who there is"));
    let people =
        json!({"people": [{"person": "ana", "name": "Ana"}, {"person": "chris", "name": "Chris"}]});
    let asked = view.model.outbox.pop().unwrap();
    assert_eq!(asked["action"], "group_people");
    answered(&mut view, &asked["request"], Ok(people));
    let shown = screen(&mut view);
    assert!(shown.contains("In the group already"), "{shown}");
    press(&mut view, KeyCode::Enter);
    let shown = screen(&mut view);
    assert!(
        shown.contains("Chris can read what is said here from now on"),
        "{shown}"
    );
    press(&mut view, KeyCode::Down);
    let shown = screen(&mut view);
    assert!(
        shown.contains("Chris can read all that was said here"),
        "{shown}"
    );
    press(&mut view, KeyCode::Enter);
    let args = json!({"topic": GROUP, "person": "chris", "all": true});
    assert_eq!(acted(&mut view), [("group_add_person".into(), args)]);
    // Below the one agent comes Ana.
    press(&mut view, KeyCode::Down);
    press(&mut view, KeyCode::Delete);
    let shown = screen(&mut view);
    assert!(
        shown.contains("Remove Ana?") && shown.contains("no longer read"),
        "{shown}"
    );
    press(&mut view, KeyCode::Enter);
    let args = json!({"topic": GROUP, "no": 3});
    assert_eq!(acted(&mut view), [("group_remove".into(), args)]);
}

#[test]
fn a_person_changes_nothing_of_anothers_group_and_may_leave_it() {
    let mut view = opened(with_people(3));
    agents(&mut view);
    let shown = screen(&mut view);
    assert!(
        shown.contains("The owner") && shown.contains("You"),
        "{shown}"
    );
    for says in [
        "add agent",
        "add person",
        "rename",
        "remove",
        "Its chat is gone",
        "open its chat",
    ] {
        assert!(!shown.contains(says), "{says}: {shown}");
    }
    for key in [
        KeyCode::Char('a'),
        KeyCode::Char('p'),
        KeyCode::F(2),
        KeyCode::Delete,
    ] {
        press(&mut view, key);
    }
    assert_eq!(acted(&mut view), []);
    press(&mut view, KeyCode::Esc);
    chord(&mut view, '.', KeyModifiers::ALT);
    let entries = &view.chat_menu.as_ref().unwrap().entries;
    let labels: Vec<_> = entries.iter().map(|entry| entry.label.clone()).collect();
    assert!(
        !labels
            .iter()
            .any(|it| it.starts_with("Delete") || it.starts_with("Rename")),
        "{labels:?}"
    );
    let at = labels.iter().position(|it| it == "Leave group…");
    for _ in 0..at.unwrap_or_else(|| panic!("{labels:?}")) {
        press(&mut view, KeyCode::Down);
    }
    press(&mut view, KeyCode::Enter);
    assert!(screen(&mut view).contains("Only the owner can add you again"));
    press(&mut view, KeyCode::Char('y'));
    assert_eq!(
        acted(&mut view),
        [("group_leave".into(), json!({"topic": GROUP}))]
    );
}

#[test]
fn a_group_says_over_its_box_who_else_reads_what_it_asks() {
    let says = "Ana can read these agents' own chats, and what is asked of them here.";
    let mut view = opened(two("idle", json!([]), json!({"read_by": ["Ana"]})));
    assert!(screen(&mut view).contains(says));
    let mut view = opened(two("idle", json!([]), json!({})));
    assert!(!screen(&mut view).contains("can read"));
}
