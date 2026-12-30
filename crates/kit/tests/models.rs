//! Replays `fixtures/kit/models.json`: wire messages and chats as the iOS kit
//! read them, with what it derived from each.
mod common;

use serde_json::{Value, json};
use vendetta_kit::models::{self, AgentState, Message, Topic};

fn fixture() -> Value {
    common::kit("models")
}

fn name<T: serde::Serialize>(value: T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn opt<T: serde::Serialize>(value: Option<T>) -> Value {
    value.map_or(Value::Null, name)
}

/// The fields the fixture records of a message.
fn view(m: &Message) -> Value {
    let count = |n: Option<usize>| n.map_or(Value::Null, |n| json!(n));
    let flag = |on: bool| if on { json!(true) } else { Value::Null };
    let origin = m.origin.as_ref().map_or(Value::Null, |origin| {
        let models::KitOriginLabel { lead, name: label } = models::origin_label(origin);
        json!({
            "kind": name(origin.kind), "name": origin.name, "topic": origin.topic,
            "lead": lead, "label": label, "title": models::origin_title(origin),
        })
    });
    json!({
        "id": m.id, "from": name(m.from), "kind": name(m.kind), "format": name(m.format),
        "text": m.text, "delivery": opt(m.delivery), "receipt": opt(m.receipt), "reason": m.reason,
        "history": flag(m.history), "interrupted": flag(m.interrupted), "isThinking": flag(m.is_thinking),
        "step": flag(m.step), "buttonRows": m.buttons.len(), "blobs": m.blobs.len(),
        "thinking": m.thinking, "responses": m.responses, "page": m.page, "anchor": m.anchor,
        "transcript": m.transcript, "alert": opt(m.alert), "timer": opt(m.timer.as_ref().map(|t| t.state)),
        "marks": count(m.marks.as_ref().map(Vec::len)), "marked": count(m.marked.as_ref().map(Vec::len)),
        "spoken": count(m.spoken.as_ref().map(Vec::len)), "origin": origin,
    })
}

/// Swift kept `history`, `interrupted`, `isThinking`, and `step` as nil or true.
fn swift(mut value: Value) -> Value {
    for key in ["history", "interrupted", "isThinking", "step"] {
        if value[key] == json!(false) {
            value[key] = Value::Null;
        }
    }
    value
}

#[test]
fn messages_read_and_derive_as_on_ios() {
    let fixture = fixture();
    let now_ms = 1_700_000_030_000;
    for case in fixture["messages"].as_array().unwrap() {
        let id = &case["wire"]["id"];
        // A message the kit can't read, such as one with an alert sound it
        // doesn't know, is dropped: the fixture records it without a message.
        let Some(message) = Message::from_json(case["wire"].clone()) else {
            assert_eq!(case["message"], Value::Null, "{id} is read");
            continue;
        };
        assert_ne!(case["message"], Value::Null, "{id} is dropped");
        assert_eq!(view(&message), swift(case["message"].clone()), "{id}");
        let rows: serde_json::Map<String, Value> = AgentState::ALL
            .iter()
            .map(|state| (state.name().to_owned(), json!(message.row_preview(*state))))
            .collect();
        let derived = json!({
            "preview": message.preview(), "rowPreview": rows, "onlyThought": message.only_thought(),
            "latestLine": models::latest_line(message.responses.as_ref().and_then(|list| list.last()).unwrap_or(&message.text)), "isBlank": message.is_blank(),
            "imagesOnly": message.is_images_only(), "inBetween": message.is_in_between(),
            "final": message.is_final(), "status": message.is_status(), "resendText": message.resend_text(),
            "offersSendAgain": message.offers_send_again(), "mayBeSpoken": message.may_be_spoken(),
            "spokenText": message.spoken_text(), "liveAlert": opt(models::live_alert(message.from, message.history, message.alert, message.ts, message.timer.as_ref().map(|t| t.ends_ms), now_ms)),
            "isOwn": message.is_own(),
            "displayed": message.displayed().iter().map(view).collect::<Vec<_>>(),
            "media": message.media().map(|b| b.id.clone()).collect::<Vec<_>>(),
            "blobs": message.blobs.iter().map(|b| json!({
                "id": b.id, "aspect": models::aspect_ratio(b.width, b.height).map(|a| if a.fract() == 0.0 { json!(a as i64) } else { json!(a) }),
                "markable": models::is_markable(&b.mime, &b.id), "gone": models::is_gone(b.size), "page": models::page_name(b),
                "tracks": models::tracks(b).iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        for (key, value) in derived.as_object().unwrap() {
            let expected = if key == "displayed" {
                Value::from(
                    case[key]
                        .as_array()
                        .unwrap()
                        .iter()
                        .cloned()
                        .map(swift)
                        .collect::<Vec<_>>(),
                )
            } else if key == "blobs" {
                // `audioFile` is the iOS app's own, not the kit's.
                let mut blobs = case[key].clone();
                for blob in blobs.as_array_mut().into_iter().flatten() {
                    blob.as_object_mut().unwrap().remove("audioFile");
                }
                blobs
            } else {
                case[key].clone()
            };
            assert_eq!(value, &expected, "{key} of {id}");
        }
    }
}

#[test]
fn an_unknown_alert_sound_drops_its_message() {
    let fixture = fixture();
    let case = fixture["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["wire"]["alert"] == "klaxon")
        .expect("a case with an unknown alert sound");
    assert!(Message::from_json(case["wire"].clone()).is_none());
}

#[test]
fn lists_time_turns_as_on_ios() {
    let fixture = fixture();
    let all: Vec<Message> = fixture["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|case| Message::from_json(case["wire"].clone()))
        .collect();
    for case in fixture["lists"].as_array().unwrap() {
        let ids: Vec<&str> = case["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let run: Vec<Message> = ids
            .iter()
            .map(|id| all.iter().find(|m| m.id == *id).unwrap().clone())
            .collect();
        assert_eq!(
            json!(models::turn_start(&run, None, 1_700_000_500_000)),
            case["turnStart"],
            "{ids:?}"
        );
        assert_eq!(
            json!(models::turn_start(&run, None, 1_600_000_000_000)),
            case["turnStartEarly"],
            "{ids:?}"
        );
    }
}

#[test]
fn chats_read_as_on_ios() {
    for case in fixture()["topics"].as_array().unwrap() {
        let topic = Topic::from_wire(serde_json::from_value(case["wire"].clone()).unwrap());
        assert_eq!(json!(topic.read), case["read"]);
        assert_eq!(json!(topic.deletes_ms), case["deletesMs"]);
        assert_eq!(name(&topic.picture), case["picture"]);
        assert_eq!(name(&topic.tools), case["tools"]);
        assert_eq!(topic.state.name(), case["state"]);
        assert_eq!(topic.state.label(), case["label"]);
        assert_eq!(json!(topic.state.needs_attention()), case["attention"]);
    }
}

#[test]
fn clocks_and_timers_read_as_on_ios() {
    let fixture = fixture();
    for case in fixture["clocks"].as_array().unwrap() {
        let seconds = case["seconds"].as_i64().unwrap();
        assert_eq!(models::timer_clock(seconds), case["clock"]);
        assert_eq!(models::timer_widest(seconds), case["widest"]);
        assert_eq!(models::elapsed_text(seconds as f64), case["elapsed"]);
        assert_eq!(
            models::elapsed_text(seconds as f64 + 0.9),
            case["elapsedFrac"]
        );
    }
    for case in fixture["timer"].as_array().unwrap() {
        let now = case["nowMs"].as_i64().unwrap();
        assert_eq!(
            json!(models::timer_remaining(1_700_000_010_500, now)),
            case["remaining"]
        );
        let elapsed = models::timer_elapsed(1_700_000_010_500, now, 1_700_000_000_000);
        assert!((elapsed - case["elapsed"].as_f64().unwrap()).abs() < 1e-6);
    }
    for case in fixture["alerts"].as_array().unwrap() {
        let sound: vendetta_app_wire::AlertSound =
            serde_json::from_value(case["sound"].clone()).unwrap();
        assert_eq!(models::alert_label(sound), case["label"]);
    }
}

#[test]
fn a_question_card_previews_what_it_asks() {
    let card = |review: bool| {
        Message::from_json(json!({
            "id": "1", "topic": "t", "from": "agent", "ts": 1, "kind": "text", "format": "question",
            "text": "Question 1 of 1\nCAPTCHA\nWhat should I type?\n\nChoose one option.",
            "question": {"review": review, "prompt": "CAPTCHA\nWhat should I type?", "multi": false,
                "freeform": false, "options": [], "actions": [], "extras": [], "submits_on_pick": false},
        }))
        .unwrap()
    };
    assert_eq!(card(false).preview(), "What should I type?");
    assert_eq!(card(true).preview(), "Review answers");
}

#[test]
fn only_a_waiting_owner_prompt_is_cancellable() {
    let owner = |receipt: &str, origin: bool| {
        let mut wire = json!({
            "id": "1", "topic": "t", "from": "owner", "ts": 1, "kind": "text", "format": "plain",
            "text": "Shorter", "outcome": "accepted", "receipt": receipt, "cancellable": true,
        });
        if origin {
            wire["origin"] = json!({"kind": "agent", "name": "Lead"});
        }
        Message::from_json(wire).unwrap()
    };
    assert!(owner("waiting", false).cancellable);
    assert!(!owner("read", false).cancellable);
    assert!(!owner("cancelled", false).cancellable);
    assert!(!owner("waiting", true).cancellable);
}

#[test]
fn a_limited_chat_says_when_its_usage_limit_resets_and_sorts_after_work() {
    use vendetta_kit::words;
    assert_eq!(AgentState::parse("limited"), AgentState::Limited);
    assert_eq!(AgentState::Limited.label(), "Usage limit");
    assert!(!AgentState::Limited.needs_attention() && !AgentState::Limited.turn_ended());
    let wire: vendetta_app_wire::Topic = serde_json::from_value(json!({
        "id": "t1", "title": "Refactor", "state": "limited", "limit_resets_ms": 7_200_000,
        "read": "0", "created_ms": 1, "master": false, "manager": false, "muted": false,
        "kept": false, "ephemeral": false, "reload_pending": false, "pins": [], "tools": []}))
    .unwrap();
    let topic = Topic::from_wire(wire);
    assert_eq!(
        (topic.state, topic.limit_resets_ms),
        (AgentState::Limited, Some(7_200_000))
    );
    let minute = 60_000;
    for (resets, said) in [
        (None, ""),
        (Some(0), "Resets soon"),
        (Some(30 * minute - 1), "Resets in 30m"),
        (Some(60 * minute), "Resets in 1h"),
        (Some(130 * minute), "Resets in 2h 10m"),
        (Some((26 * 60 + 5) * minute), "Resets in 1d 2h"),
    ] {
        assert_eq!(words::limit_resets(resets, 0), said, "{resets:?}");
    }
}

#[test]
fn a_chat_running_only_for_background_work_says_so_since_its_turn_ended() {
    use vendetta_kit::words;
    let topic = |state: &str| {
        let wire: vendetta_app_wire::Topic = serde_json::from_value(json!({
            "id": "t1", "title": "Refactor", "state": state,
            "background": {"jobs": 2, "since_ms": 1_000},
            "read": "0", "created_ms": 1, "master": false, "manager": false, "muted": false,
            "kept": false, "ephemeral": false, "reload_pending": false, "pins": [], "tools": []}))
        .unwrap();
        Topic::from_wire(wire)
    };
    let running = topic("running");
    assert_eq!(
        (running.background_jobs, running.background_since_ms),
        (Some(2), Some(1_000))
    );
    // Only while running: any other state is its own.
    let idle = topic("idle");
    assert_eq!(
        (idle.background_jobs, idle.background_since_ms),
        (None, None)
    );
    // The way in to what runs: a count of its own, else what the turn left.
    assert_eq!((running.running_jobs, topic("exited").running_jobs), (2, 0));
    let minute = 60_000;
    for (jobs, since, said) in [
        (2, Some(1_000), "Background · 2 jobs · 12m"),
        (1, Some(1_000), "Background · 1 job · 12m"),
        (1, Some(12 * minute), "Background · 1 job · just now"),
        (0, None, "Background"),
    ] {
        assert_eq!(words::background(jobs, since, 12 * minute + 1_000), said);
    }
}

#[test]
fn a_running_chat_carries_when_its_turn_began_only_while_it_runs_one() {
    let topic = |state: &str, background: bool| {
        let mut wire = json!({
            "id": "t1", "title": "Refactor", "state": state, "turn_started_ms": 4_000,
            "read": "0", "created_ms": 1, "master": false, "manager": false, "muted": false,
            "kept": false, "ephemeral": false, "reload_pending": false, "pins": [], "tools": []});
        if background {
            wire["background"] = json!({"jobs": 1, "since_ms": 5_000});
        }
        Topic::from_wire(serde_json::from_value::<vendetta_app_wire::Topic>(wire).unwrap())
    };
    assert_eq!(topic("running", false).turn_started_ms, Some(4_000));
    assert_eq!(topic("idle", false).turn_started_ms, None);
    // Running only for background work: its line says since the turn ended.
    assert_eq!(topic("running", true).turn_started_ms, None);
}

#[test]
fn a_drawn_picture_reads_apart_from_a_set_one() {
    let mut wire = fixture()["topics"][0]["wire"].clone();
    wire["avatar"] = json!({"image": "gen-1", "generated": true});
    let topic = Topic::from_wire(serde_json::from_value(wire.clone()).unwrap());
    assert_eq!(
        topic.picture,
        Some(models::Picture::Generated("gen-1".into()))
    );
    wire["avatar"] = json!({"image": "avatar-1"});
    let topic = Topic::from_wire(serde_json::from_value(wire).unwrap());
    assert_eq!(
        topic.picture,
        Some(models::Picture::Image("avatar-1".into()))
    );
}

#[test]
fn answers_read_as_their_cards_show_them() {
    for case in fixture()["answered"].as_array().unwrap() {
        let wire: vendetta_app_wire::Answered =
            serde_json::from_value(case["wire"].clone()).unwrap();
        let shown = models::answered(wire);
        assert_eq!(json!(shown), case["shown"], "{}", case["name"]);
    }
}

#[test]
fn a_reply_that_opens_with_a_list_previews_its_first_item() {
    let preview = |text: &str| {
        let wire = json!({"id": "1", "rev": 0, "ts": 1, "from": "agent", "kind": "text",
            "format": "markdown", "text": text});
        Message::from_wire(serde_json::from_value(wire).unwrap()).preview()
    };
    assert_eq!(
        preview("**Two things:**\n\n1. The importer reads `XLSX`.\n2. It is fast."),
        "Two things: The importer reads XLSX."
    );
    assert_eq!(
        preview("What changed:\n- The export\n- The import"),
        "What changed: The export"
    );
    // A year or a version opens a sentence, not a list.
    assert_eq!(
        preview("Numbers:\n2026 was better"),
        "Numbers: 2026 was better"
    );
    assert_eq!(
        preview("Result:\n3.5 million rows"),
        "Result: 3.5 million rows"
    );
    assert_eq!(preview("Read this:"), "Read this:");
    assert_eq!(preview("All done.\nMore below:"), "All done.");
    // Code in a block is no line of prose.
    assert_eq!(
        preview("Run this:\n```sh\ncargo test\n```\nThen push."),
        "Run this: Then push."
    );
    assert_eq!(preview("```sh\nls\n```\nThat lists it."), "That lists it.");
    // Nor is a table.
    let table = "I read four:\n\n| PR | Verdict |\n|---|---|\n| #1 | Merge |";
    assert_eq!(preview(table), "I read four:");
    assert_eq!(
        preview(&format!("{table}\n\nThe first can go in.")),
        "I read four: The first can go in."
    );
    assert_eq!(preview("Left:\n- [X] The export"), "Left: The export");
}

#[test]
fn a_question_previews_what_it_asks() {
    let preview = |prompt: &str| {
        let wire = json!({"id": "1", "rev": 0, "ts": 1, "from": "agent", "kind": "text",
            "format": "question", "text": prompt, "question": {"review": false, "prompt": prompt,
            "multi": false, "freeform": false, "options": [], "actions": [], "extras": [],
            "submits_on_pick": true}});
        Message::from_wire(serde_json::from_value(wire).unwrap()).preview()
    };
    assert_eq!(
        preview("Auth method\nWhich one should the login use?"),
        "Which one should the login use?"
    );
    assert_eq!(preview("Which one?\nThe first is faster."), "Which one?");
    assert_eq!(preview("Name\nPick a name"), "Pick a name");
}
