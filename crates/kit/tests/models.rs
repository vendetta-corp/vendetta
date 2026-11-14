//! Replays `fixtures/kit/models.json`: wire messages and chats as the iOS kit
//! read them, with what it derived from each.
use muxscope_kit::models::{self, AgentState, Message, Row, Topic};
use serde_json::{Value, json};
use std::path::Path;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/models.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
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
        let (lead, label) = models::origin_label(origin);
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
        let message = Message::from_json(case["wire"].clone()).expect("a message");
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
                "id": b.id, "aspect": models::aspect_ratio(b.width, b.height).map(|a| if a.fract() == 0.0 { json!(a as i64) } else { json!(a) }), "audioFile": models::is_audio_file(b),
                "markable": models::is_markable(&b.mime, &b.id), "gone": models::is_gone(b.size), "page": models::page_name(b),
                "tracks": models::tracks(b).iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        // What the engine reports of each shown message, worked out without making them.
        let facts: Vec<models::Shown> = message
            .displayed()
            .iter()
            .map(|m| models::Shown {
                is_status: m.is_status(),
                may_be_spoken: m.may_be_spoken(),
            })
            .collect();
        assert_eq!(message.shown_facts(), facts, "{id}");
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
            } else {
                case[key].clone()
            };
            assert_eq!(value, &expected, "{key} of {id}");
        }
    }
}

#[test]
fn lists_group_fold_and_time_as_on_ios() {
    let fixture = fixture();
    let all: Vec<Message> = fixture["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| Message::from_json(case["wire"].clone()).unwrap())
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
        let shown: Vec<Message> = run.iter().flat_map(Message::displayed).collect();
        let grouped: Vec<Value> = models::grouping_images(&run)
            .iter()
            .map(|m| json!({"id": m.id, "kind": name(m.kind), "ts": m.ts, "blobs": m.blobs.iter().map(|b| b.id.clone()).collect::<Vec<_>>()}))
            .collect();
        assert_eq!(Value::from(grouped), case["grouped"], "grouped {ids:?}");
        let folded: Vec<Value> = models::folding_responses(&shown)
            .iter()
            .map(|row| {
                let indexes = match row {
                    Row::Message(index) => vec![*index],
                    Row::Responses(run) => run.clone(),
                };
                json!({
                    "id": models::row_id(row, &shown), "folded": matches!(row, Row::Responses(_)),
                    "ids": indexes.iter().map(|i| shown[*i].id.clone()).collect::<Vec<_>>(),
                })
            })
            .collect();
        assert_eq!(Value::from(folded), case["folded"], "folded {ids:?}");
        let mut marks = models::interrupted_at(&run, &shown);
        marks.sort();
        assert_eq!(json!(marks), case["interruptedAt"], "interrupted {ids:?}");
        assert_eq!(
            json!(models::turn_start(&run, 1_700_000_500_000)),
            case["turnStart"],
            "{ids:?}"
        );
        assert_eq!(
            json!(models::turn_start(&run, 1_600_000_000_000)),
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
        let tool = topic
            .current_tool()
            .map(|(call, others)| json!({"name": call.name, "others": others}));
        assert_eq!(opt(tool), case["currentTool"]);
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
        let sound: muxscope_app_wire::AlertSound =
            serde_json::from_value(case["sound"].clone()).unwrap();
        assert_eq!(models::alert_label(sound), case["label"]);
    }
}
