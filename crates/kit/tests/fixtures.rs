//! Replays `fixtures/kit`: each case is what the iOS kit did before it
//! called this crate (search: what Foundation finds), so both apps and the
//! server keep that behaviour.
use muxscope_kit::{commands, fold, markdown, mentions, speakable};
use serde_json::Value;
use std::path::Path;

fn fixture(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/kit/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn str_of(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn strings(value: &Value) -> Vec<&str> {
    value.as_array().unwrap().iter().map(str_of).collect()
}

#[test]
fn speakable_reads_what_ios_read() {
    for case in fixture("speakable").as_array().unwrap() {
        let text = str_of(&case["text"]);
        assert_eq!(
            speakable::speakable(text),
            str_of(&case["spoken"]),
            "{text:?}"
        );
    }
}

#[test]
fn tool_call_lines_leave_the_rest() {
    for case in fixture("tool_calls").as_array().unwrap() {
        let text = str_of(&case["text"]);
        assert_eq!(
            markdown::without_tool_calls(text),
            str_of(&case["without"]),
            "{text:?}"
        );
    }
}

#[test]
fn tool_calls_parse_and_name_their_kind() {
    let cases = fixture("tool_kinds");
    for (name, kind) in cases["kinds"].as_object().unwrap() {
        assert_eq!(markdown::tool_kind(name).name(), str_of(kind), "{name}");
    }
    for case in cases["lines"].as_array().unwrap() {
        let line = str_of(&case["line"]);
        let parsed = markdown::tool_call(line);
        assert_eq!(
            parsed.as_ref().map(|(name, _)| name.as_str()),
            case["name"].as_str(),
            "{line:?}"
        );
        assert_eq!(
            parsed.as_ref().and_then(|(_, detail)| detail.as_deref()),
            case["detail"].as_str(),
            "{line:?}"
        );
    }
}

#[test]
fn previews_never_show_tool_call_lines() {
    for case in fixture("tool_previews").as_array().unwrap() {
        let message = muxscope_kit::models::Message::from_json(case["wire"].clone()).unwrap();
        let id = &case["wire"]["id"];
        assert_eq!(message.preview(), str_of(&case["preview"]), "{id}");
        for state in ["running", "idle"] {
            let agent = muxscope_kit::models::AgentState::ALL
                .iter()
                .find(|s| s.name() == state)
                .unwrap();
            assert_eq!(
                message.row_preview(*agent),
                str_of(&case[state]),
                "{id} {state}"
            );
        }
    }
}

#[test]
fn markdown_blocks_are_what_ios_made() {
    for case in fixture("markdown").as_array().unwrap() {
        let text = str_of(&case["text"]);
        let blocks = serde_json::to_value(markdown::blocks(text)).unwrap();
        assert_eq!(blocks, case["blocks"], "{text:?}");
        let web: Value = serde_json::from_str(&markdown::blocks_json(text)).unwrap();
        assert_eq!(web, case["blocks"], "the web's JSON for {text:?}");
    }
}

#[test]
fn search_finds_what_foundation_finds() {
    let grid = fixture("search");
    let texts = strings(&grid["texts"]);
    for query in grid["queries"].as_array().unwrap() {
        let matcher = fold::Matcher::new(str_of(&query["query"]));
        for (text, found) in texts.iter().zip(query["found"].as_array().unwrap()) {
            assert_eq!(
                matcher.matches(text),
                found.as_bool().unwrap(),
                "{:?} in {text:?}",
                query["query"]
            );
        }
    }
}

#[test]
fn mentions_type_insert_match_and_reference_as_on_ios() {
    let cases = fixture("mentions");
    for case in cases["typing"].as_array().unwrap() {
        let text = str_of(&case["text"]);
        assert_eq!(mentions::typing(text), case["term"].as_str(), "{text:?}");
    }
    for case in cases["inserted"].as_array().unwrap() {
        let result = mentions::inserted(str_of(&case["name"]), str_of(&case["text"]));
        assert_eq!(result, str_of(&case["result"]), "{case}");
    }
    for case in cases["matches"].as_array().unwrap() {
        let found = mentions::matches(&strings(&case["fields"]), str_of(&case["term"]));
        assert_eq!(found, case["matches"].as_bool().unwrap(), "{case}");
    }
    for case in cases["references"].as_array().unwrap() {
        let list: Vec<(&str, &str, &str)> = case["mentions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (str_of(&m["kind"]), str_of(&m["id"]), str_of(&m["name"])))
            .collect();
        let named: Vec<Value> = mentions::references(str_of(&case["text"]), &list)
            .into_iter()
            .map(|index| serde_json::json!({"kind": list[index].0, "id": list[index].1}))
            .collect();
        assert_eq!(Value::from(named), case["named"], "{case}");
    }
}

#[test]
fn owner_messages_show_without_the_references_block() {
    for case in fixture("mentions")["shown"].as_array().unwrap() {
        let text = str_of(&case["text"]);
        let shown = mentions::shown(text)
            .map(|(text, links)| serde_json::json!({"text": text, "mentions": links}));
        assert_eq!(shown.unwrap_or(Value::Null), case["shown"], "{text:?}");
        // The model shows an owner's message so, and an agent's as it came.
        let wire = |from: &str| {
            muxscope_kit::models::Message::from_json(serde_json::json!({
                "id": "1", "from": from, "ts": 0, "kind": "text", "format": "plain", "rev": 0, "text": text,
            }))
            .unwrap()
        };
        let owner = wire("owner");
        let expected = case["shown"]["text"].as_str().unwrap_or(text);
        assert_eq!(owner.text, expected, "{text:?}");
        let links = serde_json::to_value(&owner.mentions).unwrap();
        let wanted = &case["shown"]["mentions"];
        let none = wanted.as_array().is_none_or(Vec::is_empty);
        assert_eq!(
            links,
            if none { Value::Null } else { wanted.clone() },
            "{text:?}"
        );
        let agent = wire("agent");
        assert_eq!((agent.text.as_str(), agent.mentions), (text, None));
    }
}

#[test]
fn an_edited_queued_message_keeps_the_references_it_still_names() {
    for case in fixture("mentions")["edited"].as_array().unwrap() {
        let edited = mentions::edited(str_of(&case["queued"]), str_of(&case["edited"]));
        assert_eq!(edited, str_of(&case["text"]), "{case}");
        // What the queue shows of it again is the edit.
        let shown = mentions::shown(&edited).map_or(edited.clone(), |(text, _)| text);
        assert_eq!(shown, str_of(&case["edited"]));
    }
}

#[test]
fn slash_commands_match_as_on_ios() {
    let cases = fixture("commands");
    for case in cases["typing"].as_array().unwrap() {
        let text = str_of(&case["text"]);
        assert_eq!(commands::typing(text), case["name"].as_str(), "{text:?}");
    }
    let list: Vec<(&str, &str)> = cases["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                str_of(&c["name"]),
                c["description"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    for case in cases["matching"].as_array().unwrap() {
        let query = str_of(&case["query"]);
        let found = commands::matching(query, &list);
        let names: Vec<&str> = found.iter().map(|(index, _)| list[*index].0).collect();
        let ranks: Vec<u32> = found.iter().map(|(_, rank)| *rank).collect();
        assert_eq!(names, strings(&case["names"]), "{query:?}");
        let expected: Vec<u32> = case["ranks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_u64().unwrap() as u32)
            .collect();
        assert_eq!(ranks, expected, "{query:?}");
    }
    for case in cases["matched"].as_array().unwrap() {
        let name = str_of(&case["name"]);
        let part = commands::matched(name, str_of(&case["query"])).map(|range| &name[range]);
        assert_eq!(part, case["part"].as_str(), "{case}");
    }
    for case in cases["labels"].as_array().unwrap() {
        let label = commands::source_label(str_of(&case["source"]));
        assert_eq!(label, case["label"].as_str(), "{case}");
    }
}

#[test]
fn team_updates_show_each_member_in_a_line() {
    for case in fixture("team_updates").as_array().unwrap() {
        let text = str_of(&case["text"]);
        assert_eq!(
            muxscope_kit::team::shown(text).as_deref(),
            case["shown"].as_str(),
            "{text}"
        );
        // A worker's prompt is Markdown, an update in its shown form.
        let message = muxscope_kit::models::Message::from_json(serde_json::json!({
            "id": "1", "from": "owner", "ts": 0, "kind": "text", "format": "plain", "rev": 0,
            "text": text, "origin": {"kind": "worker", "name": "Team update"},
        }))
        .unwrap();
        assert_eq!(message.format, muxscope_app_wire::TextFormat::Markdown);
        assert_eq!(message.text, case["shown"].as_str().unwrap_or(text));
    }
}

#[test]
fn dashboard_lanes_keep_the_servers_order_and_the_filter() {
    let fixture = fixture("dashboard");
    let overview: muxscope_app_wire::Overview =
        serde_json::from_value(fixture["overview"].clone()).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = str_of(&case["name"]);
        let filter: muxscope_kit::dashboard::Filter =
            serde_json::from_value(case["filter"].clone()).unwrap();
        let dashboard = muxscope_kit::dashboard::lanes(&overview, &filter);
        let ids: Vec<&str> = dashboard
            .lanes
            .iter()
            .map(|lane| lane.id.as_str())
            .collect();
        assert_eq!(ids, ["needs", "working", "ready", "ended"], "{name}");
        for lane in &dashboard.lanes {
            let keys: Vec<&str> = lane.cards.iter().map(|card| card.key.as_str()).collect();
            assert_eq!(
                keys,
                strings(&case["lanes"][&lane.id]),
                "{name}: {}",
                lane.id
            );
            for card in &lane.cards {
                let list = &fixture["overview"][&card.list];
                let agent = &list[card.index as usize];
                let key = match str_of(&agent["conversation_key"]) {
                    "" => str_of(&agent["id"]),
                    key => key,
                };
                assert_eq!(key, card.key, "{name}: a card names its agent");
            }
        }
        assert_eq!(dashboard.projects, strings(&case["projects"]), "{name}");
        assert_eq!(dashboard.providers, strings(&case["providers"]), "{name}");
        assert_eq!(dashboard.managers, strings(&case["managers"]), "{name}");
        let json = muxscope_kit::dashboard::lanes_json(
            &fixture["overview"].to_string(),
            &case["filter"].to_string(),
        );
        assert_eq!(
            serde_json::from_str::<Value>(&json).unwrap(),
            serde_json::to_value(&dashboard).unwrap(),
            "{name}: the JSON call is the same"
        );
    }
}

#[test]
fn approval_cards_fold_commands_and_edits_and_group_in_runs() {
    use muxscope_kit::approval;
    let cases = fixture("approvals");
    for case in cases["cards"].as_array().unwrap() {
        let wire = serde_json::from_value(case["approval"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(approval::card(&wire)).unwrap(),
            case["card"],
            "{}",
            case["approval"]
        );
    }
    for case in cases["groups"].as_array().unwrap() {
        let flags: Vec<bool> = serde_json::from_value(case["approvals"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(approval::group_places(&flags)).unwrap(),
            case["places"]
        );
    }
}
