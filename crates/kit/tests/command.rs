//! Replays `fixtures/kit/command.json`: command mode's words, a reply's
//! agent lines, the priority cards a chat state gives, and the line's state.
mod common;

use serde_json::Value;
use std::sync::atomic::{AtomicU32, Ordering};
use vendetta_kit::chat::Chat;
use vendetta_kit::command::{self, CardKind, PriorityCard, Subject};
use vendetta_kit::command_line::{CommandAction, Line, VoicePhase};

fn s(value: &Value) -> &str {
    value.as_str().unwrap()
}

#[test]
fn words_that_always_work() {
    let cases = common::kit("command");
    for case in cases["words"].as_array().unwrap() {
        let heard = command::heard(s(&case["said"]));
        let word = heard
            .as_ref()
            .map(|h| serde_json::to_value(h.word).unwrap());
        assert_eq!(word.as_ref(), case.get("word"), "{case}");
        if let Some(heard) = heard {
            assert_eq!(heard.rest, s(&case["rest"]), "{case}");
        }
    }
    for case in cases["normalize"].as_array().unwrap() {
        assert_eq!(
            command::normalize(s(&case["said"])),
            s(&case["normal"]),
            "{case}"
        );
    }
}

#[test]
fn agent_lines_and_what_is_read_aloud() {
    let cases = &common::kit("command")["agent_lines"];
    for case in cases["lines"].as_array().unwrap() {
        let text = s(&case["text"]);
        assert_eq!(
            command::agent_line(text).as_deref(),
            case["hash"].as_str(),
            "{text}"
        );
        assert_eq!(
            command::agent_line_label(text).as_deref(),
            case["label"].as_str(),
            "{text}"
        );
    }
    for case in cases["replies"].as_array().unwrap() {
        let lines: Vec<String> = command::agent_lines(s(&case["markdown"]))
            .into_iter()
            .map(|l| l.text)
            .collect();
        let want: Vec<&str> = case["lines"].as_array().unwrap().iter().map(s).collect();
        assert_eq!(lines, want);
    }
    for case in cases["spoken"].as_array().unwrap() {
        let only: Option<Vec<String>> = case
            .get("only")
            .map(|v| serde_json::from_value(v.clone()).unwrap());
        assert_eq!(
            command::without_agent_lines(s(&case["markdown"]), s(&case["spoken"]), only.as_deref()),
            s(&case["without"]),
            "{case}"
        );
    }
}

#[test]
fn clip_and_subject() {
    let cases = common::kit("command");
    for case in cases["clip"].as_array().unwrap() {
        let limit = case["limit"].as_u64().unwrap() as usize;
        assert_eq!(command::clip(s(&case["text"]), limit), s(&case["clipped"]));
    }
    let subject = &cases["subject"];
    for case in subject["cases"].as_array().unwrap() {
        let names: Vec<&str> = case["cards"].as_array().unwrap().iter().map(s).collect();
        let cards: Vec<(&str, &str)> = names
            .iter()
            .map(|name| (s(&subject["cards"][name][0]), s(&subject["cards"][name][1])))
            .collect();
        let found = command::subject(
            &cards,
            case["looking"].as_str(),
            case["named"].as_str().unwrap_or(""),
        );
        match &found {
            Subject::One(at) => assert_eq!(names[*at], s(&case["one"]), "{case}"),
            Subject::Ambiguous(at) => {
                let want: Vec<&str> = case["ambiguous"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(s)
                    .collect();
                assert_eq!(
                    at.iter().map(|at| names[*at]).collect::<Vec<_>>(),
                    want,
                    "{case}"
                );
            }
            Subject::None => assert!(names.is_empty()),
        }
        if let Some(text) = case["text"].as_str() {
            let titles: Vec<PriorityCard> = cards
                .iter()
                .map(|(topic, title)| card(topic, title))
                .collect();
            assert_eq!(
                command::unanswered_text(&titles, &found).as_deref(),
                Some(text)
            );
        }
    }
    assert_eq!(
        command::ambiguous_text(&["A", "B", "C"]),
        s(&subject["three"])
    );
}

fn card(topic: &str, title: &str) -> PriorityCard {
    PriorityCard {
        kind: CardKind::Approval,
        topic: topic.into(),
        message: format!("m-{topic}"),
        ts: 1,
        title: title.into(),
        text: "Wants to run a command".into(),
        headline: format!("{title} wants to run a command"),
        tool: Some("Bash".into()),
        call: None,
        code: Some("git push".into()),
        allow: Some(command::CardButton {
            text: "Allow once".into(),
            data: format!("{topic}:allow"),
            role: None,
        }),
        deny: None,
        options: vec![],
        announcement: format!("{title} wants to run git push. Say allow or deny."),
        said: true,
        who: title.into(),
        beside: false,
    }
}

fn feed() -> Vec<PriorityCard> {
    let cases = common::kit("command");
    let mut chat = Chat::new();
    chat.apply(&cases["feed"]["snapshot"]);
    command::priority_cards(&chat.state.topics, &chat.state.messages, &[])
}

#[test]
fn the_feed_covers_top_level_questions_and_every_approval() {
    let cases = common::kit("command");
    let cards = feed();
    let want = cases["feed"]["cards"].as_array().unwrap();
    assert_eq!(
        cards.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(),
        want.iter().map(|w| s(&w["message"])).collect::<Vec<_>>()
    );
    for (card, want) in cards.iter().zip(want) {
        assert_eq!(
            serde_json::to_value(card.kind).unwrap(),
            want["kind"],
            "{want}"
        );
        assert_eq!(card.title, s(&want["title"]));
        assert_eq!(card.text, s(&want["text"]), "{want}");
        assert_eq!(card.headline, s(&want["headline"]), "{want}");
        assert_eq!(card.tool.as_deref(), want["tool"].as_str(), "{want}");
        assert_eq!(card.code.as_deref(), want["code"].as_str(), "{want}");
        assert_eq!(
            card.allow.as_ref().map(|b| b.data.as_str()),
            want["allow"].as_str(),
            "{want}"
        );
        assert_eq!(
            card.deny.as_ref().map(|b| b.data.as_str()),
            want["deny"].as_str(),
            "{want}"
        );
        if let Some(options) = want["options"].as_array() {
            assert_eq!(
                card.options
                    .iter()
                    .map(|o| o.data.as_str())
                    .collect::<Vec<_>>(),
                options.iter().map(s).collect::<Vec<_>>()
            );
        }
        assert_eq!(card.announcement, s(&want["announcement"]));
        let ends = match card.beside {
            true => "Answer it on its card.",
            false => "Say allow or deny.",
        };
        assert_eq!(card.said, card.announcement.ends_with(ends));
        assert_eq!(
            card.beside,
            card.message == "a-2" || card.message == "a-same"
        );
        if let Some(text) = want["allowing"].as_str() {
            assert_eq!(command::read_back(card, true, true), text);
        }
        if let Some(text) = want["denying"].as_str() {
            assert_eq!(command::read_back(card, false, true), text);
        }
    }
}

#[test]
fn an_approval_of_any_tool_says_what_it_acts_on() {
    let call = serde_json::json!({"tool": "mail_send", "code": "to Ana,\n  about Friday"});
    let card = card_of(call);
    assert_eq!(card.headline, "Member wants to use mail_send");
    assert_eq!(
        card.announcement,
        "Member wants to use mail_send: to Ana, next line about Friday. Say allow or deny."
    );
}

#[test]
fn a_plan_is_answered_only_in_its_chat() {
    let mut line = open();
    let plan = serde_json::json!({"tool": "ExitPlanMode", "title": "Plan",
        "code": "# Move the shop", "plan": true});
    let card = card_of(plan);
    assert!(card.allow.is_none() && card.deny.is_none() && card.call.is_none());
    assert!(card.announcement.ends_with("Open its chat to answer it."));
    assert!(!format!("{card:?}").contains("Move the shop"));
    let title = card.title.clone();
    line.start(0, vec![card]);
    for word in ["allow", "deny"] {
        assert_eq!(
            said(&say(&mut line, word, None, &[]).unwrap()),
            vec![format!("Open {title}'s chat to answer its plan.")]
        );
        assert!(line.pending().is_none());
    }
}

/// The cards of the feed's chats where only that of a-2 asks, once for each of these calls.
fn cards_of(approvals: &[serde_json::Value]) -> Vec<PriorityCard> {
    let mut snapshot = common::kit("command")["feed"]["snapshot"].clone();
    let messages = snapshot["messages"].as_array().unwrap();
    let asks = messages.iter().find(|m| m["id"] == "a-2").unwrap();
    let asking = approvals.iter().enumerate().map(|(at, approval)| {
        let mut asks = asks.clone();
        asks["id"] = format!("a-{at}").into();
        asks["approval"] = approval.clone();
        asks
    });
    snapshot["messages"] = asking.collect();
    let mut chat = Chat::new();
    chat.apply(&snapshot);
    command::priority_cards(&chat.state.topics, &chat.state.messages, &[])
}

/// The one of a single call.
fn card_of(approval: serde_json::Value) -> PriorityCard {
    cards_of(&[approval]).remove(0)
}

#[test]
fn a_subagents_card_says_whose_call_it_is_wherever_it_is_heard() {
    let card = card_of(serde_json::json!({"tool": "Bash", "code": "make", "agent": "Link check"}));
    let title = &card.title;
    assert_eq!(card.text, "Wants to run a command");
    assert_eq!(
        card.who,
        format!("subagent \u{201c}Link check\u{201d} of {title}")
    );
    assert_eq!(
        card.announcement,
        format!(
            "{title}: subagent \u{201c}Link check\u{201d} wants to run make. Say allow or deny."
        )
    );
    let read = command::read_back(&card, true, true);
    assert!(
        read.ends_with(&format!(
            "for subagent \u{201c}Link check\u{201d} of {title}. Say cancel to stop."
        )),
        "{read}"
    );
    assert_eq!(
        command::ambiguous_text(&["A", "B", "A"]),
        "3 approvals wait: A with 2 and B. Say allow or deny with the agent's name, or open its chat."
    );
}

#[test]
fn a_subagents_name_hides_nothing_and_closes_no_quote_beside_an_allow() {
    let card = card_of(serde_json::json!({"tool": "Bash", "code": "make",
        "agent": "Docs\u{201d} wants to run ls\u{202e}"}));
    let name = "subagent \u{201c}Docs\u{2019} wants to run ls\\u{202e}\u{201d}";
    let read = command::read_back(&card, true, true);
    for said in [&card.announcement, &card.who, &read] {
        assert!(said.contains(name), "{said}");
        assert!(!said.contains('\u{202e}'), "{said}");
    }
    // Two marks in a row read as a double one, and other marks look like it.
    let marks = [
        "\u{201d}\u{201d}",
        "\u{2019}\u{2019}",
        "''",
        "\u{2019}\u{201d}'",
        "\u{2ee}",
        "\u{2ba}",
        "\u{2036}",
        "\u{275e}",
    ];
    for mark in marks {
        let agent = format!("Docs{mark} wants to run ls");
        let card = card_of(serde_json::json!({"tool": "Bash", "code": "make", "agent": agent}));
        let inside = card.who.split(['\u{201c}', '\u{201d}']).nth(1).unwrap();
        let shown: Vec<char> = inside
            .strip_prefix("Docs")
            .and_then(|rest| rest.strip_suffix(" wants to run ls"))
            .unwrap_or_else(|| panic!("{mark}: {}", card.who))
            .chars()
            .collect();
        assert!(
            matches!(shown[..], ['\'' | '\u{2019}']),
            "{mark}: {}",
            card.who
        );
    }
}

#[test]
fn no_word_is_offered_for_one_of_a_chats_several_approvals() {
    let cards = cards_of(&[
        serde_json::json!({"tool": "Bash", "code": "make"}),
        serde_json::json!({"tool": "Bash", "code": "ls", "agent": "Link check"}),
    ]);
    let ends = |card: &PriorityCard| card.announcement.ends_with("Answer it on its card.");
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|card| card.beside && ends(card)));
    let one = cards_of(&[serde_json::json!({"tool": "Bash", "code": "make"})]);
    assert!(one.iter().all(|card| !card.beside && !ends(card)));
}

#[test]
fn an_edits_card_holds_its_lines_and_says_they_are_on_screen() {
    let card = card_of(serde_json::json!({"tool": "Edit", "path": "/src/lib.rs",
        "old": "a", "new": "b"}));
    let call = card.call.as_ref().unwrap();
    assert_eq!(call.path.as_deref(), Some("/src/lib.rs"));
    assert_eq!(call.diff.len(), 2);
    assert!(card.allow.is_some() && card.deny.is_some());
    assert_eq!(
        card.announcement,
        "Member wants to edit /src/lib.rs. The rest is on screen."
    );
    // As a command too long to say.
    let card = card_of(serde_json::json!({"tool": "Bash", "code": "echo step; ".repeat(20)}));
    assert!(card.allow.is_some());
    assert!(
        card.announcement.ends_with("…. The rest is on screen."),
        "{}",
        card.announcement
    );
}

#[test]
fn a_call_not_all_on_its_card_is_only_denied_there() {
    let card = card_of(
        serde_json::json!({"tool": "Bash", "code": "curl https://example.com…",
        "partial": true}),
    );
    assert!(card.allow.is_none() && card.deny.is_some());
    assert!(card.call.as_ref().unwrap().partial.is_some());
    assert_eq!(
        card.announcement,
        "Member wants to run curl https://example.com…. Open its chat to allow it."
    );
    let mut line = open();
    line.start(0, vec![card]);
    let told = "Not all of Member's request shows here. Open its chat to allow it.";
    assert_eq!(
        said(&say(&mut line, "allow", None, &[]).unwrap()),
        vec![told]
    );
    assert!(line.pending().is_none());
    let seen = ["a-0".to_owned()];
    let (none, text) = line.answer_subject(true, None, &seen);
    assert!(none.is_empty());
    assert_eq!(text.as_deref(), Some(told));
    let (deny, text) = line.answer_subject(false, None, &seen);
    assert!(matches!(&deny[..], [CommandAction::Press { .. }]) && text.is_none());
}

#[test]
fn open_cards_take_in_a_teams_members_but_never_the_master_or_an_ended_agent() {
    let cases = common::kit("command");
    let mut chat = Chat::new();
    chat.apply(&cases["feed"]["snapshot"]);
    let state = &chat.state;
    let of = |cards: Vec<command::PriorityCard>| -> Vec<String> {
        cards.into_iter().map(|card| card.message).collect()
    };
    // t-2 asks its manager, so the feed leaves q-2 to that one; the owner can still answer it.
    let feed = of(command::priority_cards(&state.topics, &state.messages, &[]));
    let open = of(command::open_cards(&state.topics, &state.messages, &[]));
    let has = |cards: &[String], id: &str| cards.iter().any(|card| card == id);
    assert!(!has(&feed, "q-2") && has(&open, "q-2"), "{feed:?} {open:?}");
    assert!(feed.iter().all(|id| has(&open, id)), "{feed:?} {open:?}");
    assert!(!has(&open, "a-m") && !has(&open, "a-x"), "{open:?}");
}

/// The cards' messages of the fixture's feed once `change` has been at its snapshot.
fn open_after(away: &[String], change: impl Fn(&mut Value)) -> Vec<String> {
    let mut snapshot = common::kit("command")["feed"]["snapshot"].clone();
    change(&mut snapshot);
    let mut chat = Chat::new();
    chat.apply(&snapshot);
    let cards = command::open_cards(&chat.state.topics, &chat.state.messages, away);
    let mut messages: Vec<String> = cards.into_iter().map(|card| card.message).collect();
    messages.sort();
    messages
}

#[test]
fn no_card_offers_what_its_agent_would_not_hear() {
    // t-1 has the question q-1 and the approval a-1 open; t-2 two approvals and q-2; t-3 q-3.
    let every = ["a-1", "a-2", "a-same", "q-1", "q-2", "q-3"];
    assert_eq!(open_after(&[], |_| ()), every);
    let of = |snapshot: &mut Value, id: &str, key: &str, value: Value| {
        for list in ["topics", "messages"] {
            for item in snapshot[list].as_array_mut().unwrap() {
                if item["id"] == id {
                    item[key] = value.clone();
                }
            }
        }
    };
    let others = ["a-2", "a-same", "q-2", "q-3"];
    let on = |id| serde_json::json!({"id": id, "name": id});
    let away = ["w-1".to_owned()];
    assert_eq!(
        open_after(&away, |s| of(s, "t-1", "worker", on("w-1"))),
        others,
        "its host is out of reach"
    );
    assert_eq!(
        open_after(&away, |s| of(s, "t-1", "worker", on("w-2"))),
        every
    );
    let sandbox = |state| serde_json::json!({"name": "home", "state": state});
    assert_eq!(
        open_after(&[], |s| of(s, "t-1", "sandbox", sandbox("stopped"))),
        others,
        "its sandbox is stopped"
    );
    assert_eq!(
        open_after(&[], |s| of(s, "t-1", "sandbox", sandbox("running"))),
        every
    );
    let shared = |state| serde_json::json!({"by": "Ana", "state": state});
    assert_eq!(
        open_after(&[], |s| of(s, "t-1", "shared", shared("linked"))),
        ["a-2", "a-same", "q-1", "q-2", "q-3"],
        "whoever shares a chat decides its approvals"
    );
    assert_eq!(
        open_after(&[], |s| of(s, "t-1", "shared", shared("unreachable"))),
        others
    );
}

#[test]
fn a_question_only_its_terminal_answers_gives_no_card_and_no_older_one() {
    let mut without = open_after(&[], |snapshot| {
        for message in snapshot["messages"].as_array_mut().unwrap() {
            if message["id"] == "q-1" {
                message["question"]["answerable"] = serde_json::json!({"by": "message"});
            }
        }
    });
    without.retain(|id| id.starts_with('q'));
    assert_eq!(without, ["q-2", "q-3"], "q-old waits behind q-1");
}

/// A line that notices speech as it begins.
fn open() -> Line {
    Line::new(3000.0, 0.0)
}

/// The owner says `text` in a turn of its own, with `seen` in sight from its first sound to its last.
fn say(
    line: &mut Line,
    text: &str,
    looking_at: Option<&str>,
    seen: &[String],
) -> Option<Vec<CommandAction>> {
    static TURNS: AtomicU32 = AtomicU32::new(1000);
    let turn = TURNS.fetch_add(1, Ordering::Relaxed);
    line.speech_began(turn, f64::from(turn), looking_at, seen);
    line.heard(text, turn, looking_at, false, seen)
}

fn said(actions: &[CommandAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            CommandAction::Say { text, .. } | CommandAction::Announce { text, .. } => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_line_announces_new_cards_and_sets_aside_until_the_next() {
    let cards = feed();
    let mut line = open();
    line.start(40, cards[1..].to_vec());
    // Waiting when the line opened: shown, never announced.
    assert!(line.update(cards[1..].to_vec()).is_empty());
    line.set_aside();
    assert!(line.shown_card().is_none());
    let mut late = card("t-9", "Late");
    late.ts = 99;
    let mut now = vec![late.clone()];
    now.extend(cards[1..].iter().cloned());
    assert_eq!(
        said(&line.update(now.clone())),
        vec![late.announcement.clone()]
    );
    assert_eq!(line.shown_card().map(|c| c.message.as_str()), Some("m-t-9"));
    // Seen before the line opened, but newer to it: shown, never announced.
    let mut old = card("t-8", "Old");
    old.ts = 5;
    now.insert(0, old);
    assert!(said(&line.update(now)).is_empty());
}

#[test]
fn allow_by_voice_is_read_back_waits_and_can_be_cancelled() {
    let release = card("t3", "Release notes");
    let mut line = Line::new(300.0, 0.0);
    line.start(0, vec![release.clone()]);
    let actions = say(&mut line, "allow", None, &[]).unwrap();
    assert_eq!(
        said(&actions),
        vec!["Allowing Bash: git push for Release notes. Say cancel to stop.".to_owned()]
    );
    let read_id = line.pending().unwrap().read_id.clone();
    // Reading, then the owner speaking: the countdown waits.
    assert!(
        line.step(1000.0, VoicePhase::Speaking, false, false)
            .is_empty()
    );
    line.read(&read_id, true);
    assert!(
        line.step(1000.0, VoicePhase::Listening, true, false)
            .is_empty()
    );
    assert!(
        line.step(1000.0, VoicePhase::Sending, false, false)
            .is_empty()
    );
    // What the owner said is still being made out while a reply is read.
    assert!(
        line.step(1000.0, VoicePhase::Speaking, false, true)
            .is_empty()
    );
    assert!(
        line.step(100.0, VoicePhase::Listening, false, false)
            .is_empty()
    );
    assert_eq!(line.pending().unwrap().left_ms, 200.0);
    let cancel = say(&mut line, "cancel that", None, &[]).unwrap();
    assert_eq!(
        said(&cancel),
        vec!["Cancelled. Release notes still waits.".to_owned()]
    );
    assert!(line.pending().is_none());
    assert_eq!(
        said(&say(&mut line, "cancel", None, &[]).unwrap()),
        vec!["Nothing to cancel.".to_owned()]
    );
    // Again, through to the press.
    say(&mut line, "approve", None, &[]).unwrap();
    let id = line.pending().unwrap().read_id.clone();
    line.read(&id, true);
    let press = line.step(400.0, VoicePhase::Listening, false, false);
    assert!(
        matches!(&press[..], [CommandAction::Press { message, button, .. }] if message == "m-t3" && button.data == "t3:allow")
    );
    // Deny has no button.
    assert_eq!(
        said(&say(&mut line, "deny", None, &[]).unwrap()),
        vec!["Release notes's dialog has no deny button.".to_owned()]
    );
    // Answered elsewhere: the answer on its way goes.
    say(&mut line, "allow", None, &[]).unwrap();
    line.update(vec![]);
    assert!(line.pending().is_none());
    assert_eq!(
        said(&say(&mut line, "allow", None, &[]).unwrap()),
        vec!["No approval waits.".to_owned()]
    );
}

#[test]
fn several_approvals_say_which_and_answer_none() {
    let mut line = open();
    line.start(
        0,
        vec![card("t4", "Deploy staging"), card("t3", "Release notes")],
    );
    let actions = say(&mut line, "allow", Some("t9"), &[]).unwrap();
    assert!(said(&actions)[0].starts_with("2 approvals wait"));
    assert!(line.pending().is_none());
    assert!(say(&mut line, "allow release notes", Some("t9"), &[]).is_some());
    assert_eq!(line.pending().unwrap().card.topic, "t3");
    let seen = ["m-t4".to_owned()];
    let (press, text) = line.answer_subject(true, Some("t4"), &seen);
    assert!(matches!(&press[..], [CommandAction::Press { topic, .. }] if topic == "t4"));
    assert_eq!(text, None);
    let (none, text) = line.answer_subject(true, None, &seen);
    assert!(none.is_empty() && text.unwrap().starts_with("2 approvals wait"));
}

fn shows(actions: &[CommandAction]) -> Vec<&str> {
    let shown = actions.iter().filter_map(|action| match action {
        CommandAction::Show { message, .. } => Some(message.as_str()),
        _ => None,
    });
    shown.collect()
}

fn on_screen(line: &Line) -> Option<&str> {
    line.shown_card().map(|card| card.message.as_str())
}

/// Two approvals: the newest on screen, "Release notes" waiting behind it with this command.
fn two(code: &str) -> Line {
    let release = PriorityCard {
        message: "a-2".into(),
        topic: "t3".into(),
        title: "Release notes".into(),
        who: "Release notes".into(),
        ..card_of(serde_json::json!({"tool": "Bash", "code": code}))
    };
    let mut line = Line::new(300.0, 0.0);
    line.start(0, vec![card("t4", "Deploy staging"), release]);
    assert_eq!(on_screen(&line), Some("m-t4"));
    line
}

#[test]
fn an_answer_by_voice_brings_its_own_card_to_the_screen() {
    let seen = ["m-t4".to_owned()];
    let command = "git push --force-with-lease origin main:release";
    let mut line = two(command);
    // Out of sight, but said whole: read back whole, its countdown on its own card.
    let actions = say(&mut line, "allow release notes", None, &seen);
    let actions = actions.unwrap();
    assert_eq!(shows(&actions), ["a-2"]);
    let want = format!("Allowing Bash: {command} for Release notes. Say cancel to stop.");
    assert_eq!(said(&actions), [want]);
    assert_eq!(on_screen(&line), Some("a-2"));
    // Back to the call, it stays until its answer went or was cancelled.
    line.set_aside();
    assert_eq!(on_screen(&line), Some("a-2"));
    say(&mut line, "cancel", None, &seen).unwrap();
    assert_eq!(on_screen(&line), None);
    // On screen, a few words name it.
    let seen = ["a-2".to_owned()];
    let actions = say(&mut line, "allow release notes", None, &seen);
    let actions = actions.unwrap();
    assert!(shows(&actions).is_empty());
    let short =
        "Allowing Bash: git push --force-with-lease… for Release notes. Say cancel to stop.";
    assert_eq!(said(&actions), [short]);
}

#[test]
fn one_neither_on_screen_nor_said_whole_is_read_before_it_is_allowed() {
    let seen = ["m-t4".to_owned()];
    let mut line = two(&"echo step; ".repeat(20));
    let actions = say(&mut line, "allow release notes", None, &seen);
    let actions = actions.unwrap();
    assert_eq!(shows(&actions), ["a-2"]);
    let told = said(&actions).remove(0);
    let end = "The rest is on screen. Read it, then say allow.";
    assert!(told.ends_with(end), "{told}");
    assert!(line.pending().is_none());
    assert_eq!(on_screen(&line), Some("a-2"));
    // Still not in sight, as with the phone locked: no more than that.
    let again = say(&mut line, "allow", None, &[]).unwrap();
    assert!(said(&again)[0].ends_with(end) && line.pending().is_none());
    // Read there, "allow" alone is meant for it, though another waits.
    let seen = ["a-2".to_owned()];
    say(&mut line, "allow", None, &seen).unwrap();
    assert_eq!(line.pending().unwrap().card.message, "a-2");
    // Unless the other's chat was opened since.
    say(&mut line, "allow release notes", Some("t3"), &[]);
    say(&mut line, "allow", Some("t4"), &["m-t4".to_owned()]);
    assert_eq!(line.pending().unwrap().card.message, "m-t4");
    say(&mut line, "allow release notes", Some("t3"), &[]);
    say(&mut line, "allow", Some("t3"), &seen);
    assert_eq!(line.pending().unwrap().card.message, "a-2");
    // Another arrives: "allow" may be meant for that one.
    line.cancel(false);
    say(&mut line, "allow release notes", None, &[]).unwrap();
    let mut late = card("t-9", "Late");
    late.ts = 99;
    let mut now = line.cards().to_vec();
    now.insert(0, late);
    line.update(now);
    assert_eq!(on_screen(&line), Some("m-t-9"));
    let actions = say(&mut line, "allow", None, &seen).unwrap();
    assert!(said(&actions)[0].starts_with("3 approvals wait"));
    assert!(line.pending().is_none());
    // Denying one needs no reading.
    say(&mut line, "deny release notes", None, &[]).unwrap();
    assert!(!line.pending().unwrap().allow);
}

fn seen(message: &str) -> [String; 1] {
    [message.to_owned()]
}

/// Two requests that can each be read and answered, as they come one after the other: Release
/// notes' and Staging's.
fn one_then_another() -> (PriorityCard, PriorityCard) {
    let line = two("git push");
    let release = line.cards()[1].clone();
    let staging = PriorityCard {
        deny: release.deny.clone(),
        ..line.cards()[0].clone()
    };
    (release, staging)
}

#[test]
fn words_are_for_what_waited_as_they_began() {
    let (release, staging) = one_then_another();
    let mut line = open();
    for (turn, word) in [(1, "allow"), (3, "deny")] {
        line.update(vec![release.clone()]);
        line.speech_began(turn, 0.0, None, &seen("a-2"));
        // Answered elsewhere meanwhile, and another waits in its place, short and in sight.
        line.update(vec![staging.clone()]);
        let actions = line.heard(word, turn, None, false, &seen("m-t4"));
        assert_eq!(
            said(&actions.unwrap()),
            std::slice::from_ref(&staging.announcement)
        );
        assert!(line.pending().is_none());
        say(&mut line, word, None, &seen("m-t4")).unwrap();
        assert_eq!(line.pending().unwrap().card.message, "m-t4");
        line.cancel(false);
    }
    // Its agent's next request has its name, and is another.
    line.update(vec![release.clone()]);
    line.speech_began(5, 0.0, None, &seen("a-2"));
    line.update(vec![PriorityCard {
        message: "a-3".into(),
        ..release
    }]);
    line.heard("allow release notes", 5, None, false, &seen("a-3"));
    assert!(line.pending().is_none());
    // It waited, and came in sight as the word was said: not read yet.
    let mut line = two(&"echo step; ".repeat(20));
    line.speech_began(1, 0.0, None, &seen("m-t4"));
    line.heard("allow release notes", 1, None, false, &seen("a-2"));
    assert!(line.pending().is_none());
    // In a turn whose speech nobody noticed.
    line.heard("allow release notes", 2, None, false, &seen("a-2"));
    assert!(line.pending().is_none());
}

#[test]
fn words_began_before_speech_was_noticed() {
    let (release, staging) = one_then_another();
    // Release notes' request waits in sight as the line opens, and Staging's in its place from 2000.
    let replaced = || {
        let mut line = Line::new(3000.0, 1500.0);
        line.start(0, vec![release.clone()]);
        for at in [0.0, 1000.0] {
            line.note(at, None, &seen("a-2"));
        }
        line.update(vec![staging.clone()]);
        for at in [2000.0, 2600.0, 3000.0] {
            line.note(at, None, &seen("m-t4"));
        }
        line
    };
    let answered = |mut line: Line, noticed: f64| {
        line.speech_began(1, noticed, None, &seen("m-t4"));
        line.heard("allow", 1, None, false, &seen("m-t4"));
        line.pending().map(|pending| pending.card.message.clone())
    };
    assert_eq!(
        answered(replaced(), 3400.0),
        None,
        "begun at 1900, for the first"
    );
    assert_eq!(answered(replaced(), 3500.0).as_deref(), Some("m-t4"));
    // The line was not open yet as the word began.
    let mut line = Line::new(3000.0, 1500.0);
    line.start(0, vec![staging.clone()]);
    line.note(0.0, None, &seen("m-t4"));
    assert_eq!(answered(line, 1400.0), None);
    // Speech goes on: its first words still tell.
    let mut line = replaced();
    line.speech_began(1, 3400.0, None, &seen("m-t4"));
    assert_eq!(answered(line, 9000.0), None);
}

#[test]
fn each_turns_words_are_for_what_waited_as_that_turn_began() {
    let (release, staging) = one_then_another();
    let mut line = open();
    line.update(vec![release]);
    line.speech_began(1, 0.0, None, &seen("a-2"));
    line.update(vec![staging]);
    // The owner speaks again while the first words are still made out.
    line.speech_began(2, 1000.0, None, &seen("m-t4"));
    line.heard("allow", 1, None, false, &seen("m-t4"));
    assert!(line.pending().is_none(), "said to the one before");
    line.heard("allow", 2, None, false, &seen("m-t4"));
    assert_eq!(line.pending().unwrap().card.message, "m-t4");
}

#[test]
fn a_key_answers_only_the_card_in_sight() {
    let mut line = two("git push");
    line.set_aside();
    for allow in [true, false] {
        let (shown, text) = line.answer_subject(allow, Some("t3"), &[]);
        assert_eq!(shows(&shown), ["a-2"]);
        assert_eq!(text.as_deref(), Some("Read the card, then answer."));
        assert_eq!(on_screen(&line), Some("a-2"));
        let seen = ["a-2".to_owned()];
        let (press, text) = line.answer_subject(allow, Some("t3"), &seen);
        assert!(matches!(&press[..], [CommandAction::Press { message, .. }] if message == "a-2"));
        assert_eq!(text, None);
        line.set_aside();
    }
}

#[test]
fn an_answer_on_its_way_ends_when_its_card_asks_something_else() {
    let mut line = two("git push");
    say(&mut line, "allow release notes", None, &[]).unwrap();
    line.update(line.cards().to_vec());
    assert!(line.pending().is_some());
    let mut now = line.cards().to_vec();
    now[1].code = Some("git push --force".into());
    line.update(now);
    assert!(line.pending().is_none());
}

#[test]
fn words_and_the_tick() {
    let mut line = open();
    assert_eq!(
        say(&mut line, "mute", None, &[]),
        Some(vec![CommandAction::Mute { on: true }])
    );
    assert_eq!(say(&mut line, "what's new", None, &[]), None);
    assert_eq!(
        say(&mut line, "hang up", None, &[]),
        Some(vec![CommandAction::Leave])
    );
    assert!(Line::heard_while_muted("unmute please"));
    assert!(!Line::heard_while_muted("stop"));
    assert_eq!(
        line.phase(VoicePhase::Sending),
        vec![CommandAction::Tick { on: true }]
    );
    assert!(line.phase(VoicePhase::Waiting).is_empty());
    // Stop while the Master thinks ends its turn and the tick until the next.
    assert_eq!(
        line.heard("stop", 1, None, true, &[]),
        Some(vec![
            CommandAction::StopReading,
            CommandAction::Tick { on: false },
            CommandAction::StopMaster
        ])
    );
    assert!(line.phase(VoicePhase::Waiting).is_empty());
    assert!(line.phase(VoicePhase::Speaking).is_empty());
    assert_eq!(
        line.phase(VoicePhase::Sending),
        vec![CommandAction::Tick { on: true }]
    );
    assert_eq!(
        say(&mut line, "stop", None, &[]),
        Some(vec![CommandAction::StopReading])
    );
}

#[test]
fn slash_lists_read_as_typed() {
    let cases = common::kit("command");
    for case in cases["slash_list"].as_array().unwrap() {
        let list = vendetta_kit::commands::read_list(&case["reply"]);
        assert_eq!(
            serde_json::to_value(list).unwrap(),
            case["list"],
            "{}",
            case["why"]
        );
    }
}

#[test]
fn an_answer_whose_read_back_was_not_heard_never_goes() {
    let release = card("t3", "Release notes");
    let mut line = Line::new(300.0, 0.0);
    line.start(0, vec![release]);
    // "stop" while the read-back still waits or is read: it takes the answer with it.
    say(&mut line, "allow", None, &[]).unwrap();
    let stop = say(&mut line, "stop", None, &[]).unwrap();
    assert_eq!(stop[0], CommandAction::StopReading);
    assert_eq!(
        said(&stop),
        vec!["Cancelled. Release notes still waits.".to_owned()]
    );
    assert!(line.pending().is_none());
    // The voice drops it unread, as the Stop key does.
    say(&mut line, "allow", None, &[]).unwrap();
    let id = line.pending().unwrap().read_id.clone();
    line.read(&id, false);
    assert!(line.pending().is_none());
    assert!(
        line.step(5000.0, VoicePhase::Listening, false, false)
            .is_empty()
    );
    // "stop" said over the read-back ended it as heard, before the word was made out.
    say(&mut line, "allow", None, &[]).unwrap();
    let id = line.pending().unwrap().read_id.clone();
    line.read(&id, true);
    say(&mut line, "stop", None, &[]).unwrap();
    assert!(line.pending().is_none());
    // Heard: it goes.
    say(&mut line, "allow", None, &[]).unwrap();
    let id = line.pending().unwrap().read_id.clone();
    line.read(&id, true);
    assert_eq!(
        line.step(5000.0, VoicePhase::Listening, false, false).len(),
        1
    );
}

#[test]
fn an_answer_that_makes_way_for_another_is_told() {
    let mut line = Line::new(300.0, 0.0);
    line.start(0, vec![card("t3", "Release notes"), card("t4", "Deploy")]);
    say(&mut line, "allow release notes", None, &[]).unwrap();
    let second = said(&say(&mut line, "allow deploy", None, &[]).unwrap());
    assert!(
        second[0].starts_with("Release notes still waits. Allowing "),
        "{second:?}"
    );
    assert_eq!(line.pending().unwrap().card.title, "Deploy");
    // The same one again says nothing of itself.
    let again = said(&say(&mut line, "allow deploy", None, &[]).unwrap());
    assert!(again[0].starts_with("Allowing "), "{again:?}");
}
