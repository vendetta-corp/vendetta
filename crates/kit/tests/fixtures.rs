//! Replays `fixtures/kit`: each case is what the iOS kit did before it
//! called this crate (search: what Foundation finds), so both apps and the
//! server keep that behaviour.
mod common;

use serde_json::Value;
use vendetta_kit::mention_menu::{self, MentionChat, MentionMenuInput, MentionRow};
use vendetta_kit::{commands, fold, keymap, markdown, mentions, speakable};

use common::kit as fixture;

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
            parsed.as_ref().map(|call| call.name.as_str()),
            case["name"].as_str(),
            "{line:?}"
        );
        assert_eq!(
            parsed.as_ref().and_then(|call| call.detail.as_deref()),
            case["detail"].as_str(),
            "{line:?}"
        );
        assert_eq!(
            parsed.is_some_and(|call| call.described),
            case["described"] == true,
            "{line:?}"
        );
    }
}

#[test]
fn previews_never_show_tool_call_lines() {
    for case in fixture("tool_previews").as_array().unwrap() {
        let message = vendetta_kit::models::Message::from_json(case["wire"].clone()).unwrap();
        let id = &case["wire"]["id"];
        assert_eq!(message.preview(), str_of(&case["preview"]), "{id}");
        for state in ["running", "idle"] {
            let agent = vendetta_kit::models::AgentState::ALL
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
fn markdown_blocks_are_what_every_client_draws() {
    for case in fixture("markdown").as_array().unwrap() {
        let text = str_of(&case["text"]);
        let blocks = serde_json::to_value(markdown::blocks(text)).unwrap();
        assert_eq!(blocks, case["blocks"], "{text:?}");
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
        let finished = case.get("finished").map(strings).unwrap_or_default();
        let term = mentions::typing(text, &finished);
        assert_eq!(term, case["term"].as_str(), "{text:?}");
    }
    for case in cases["inserted"].as_array().unwrap() {
        let result = mentions::inserted(str_of(&case["name"]), str_of(&case["text"]));
        assert_eq!(result, str_of(&case["result"]), "{case}");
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

/// A row of the @ menu as the cases write it: "chat run", "older 2".
fn mention_row(row: &MentionRow, input: &MentionMenuInput) -> String {
    match row {
        MentionRow::First { index } => format!("first {}", input.first[*index as usize]),
        MentionRow::Chat { index } => format!("chat {}", input.chats[*index as usize].topic),
        MentionRow::Task { index } => format!("task {}", input.tasks[*index as usize].title),
        MentionRow::Older { count } => format!("older {count}"),
        MentionRow::Elsewhere { count } => format!("elsewhere {count}"),
    }
}

#[test]
fn the_at_menu_orders_and_narrows_by_project() {
    let menu = &fixture("mentions")["menu"];
    for case in menu["cases"].as_array().unwrap() {
        let mut input = menu["input"].clone();
        for (key, value) in case["change"].as_object().unwrap() {
            input[key] = value.clone();
        }
        let input: MentionMenuInput = serde_json::from_value(input).unwrap();
        let menu = mention_menu::menu(&input);
        let rows: Vec<String> = menu.rows.iter().map(|r| mention_row(r, &input)).collect();
        assert_eq!(rows, strings(&case["rows"]), "{}", case["name"]);
        assert_eq!(menu.chosen, str_of(&case["chosen"]), "{}", case["name"]);
        assert_eq!(menu.over, case["over"].as_bool().unwrap());
        if let Some(projects) = case.get("projects") {
            let ids: Vec<&str> = menu.projects.iter().map(|p| p.id.as_str()).collect();
            assert_eq!(ids, strings(projects), "{}", case["name"]);
        }
    }
}

#[test]
fn the_at_menu_leaves_no_chat_of_many_out() {
    let chats: Vec<MentionChat> = (0..900)
        .map(|n| MentionChat {
            topic: format!("t{n}"),
            title: format!("Chat {n}"),
            project: Some(format!("g{}", n % 45)),
            state: ["running", "idle", "exited"][n % 3].into(),
            ..MentionChat::default()
        })
        .collect();
    let mut input = MentionMenuInput {
        chats,
        older: true,
        ..MentionMenuInput::default()
    };
    let all = mention_menu::menu(&input);
    assert_eq!((all.projects.len(), all.rows.len()), (46, 900));
    let mut reached = 0;
    for project in &all.projects[1..] {
        input.chosen = Some(project.id.clone());
        reached += mention_menu::menu(&input).rows.len();
    }
    assert_eq!(reached, 900);
}

#[test]
fn the_at_menu_marks_what_was_typed() {
    for case in fixture("mentions")["marks"].as_array().unwrap() {
        let marks = mention_menu::marks(str_of(&case["text"]), str_of(&case["term"]));
        assert_eq!(serde_json::json!(marks), case["marks"], "{case}");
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
            vendetta_kit::models::Message::from_json(serde_json::json!({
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
            vendetta_kit::team::shown(text).as_deref(),
            case["shown"].as_str(),
            "{text}"
        );
        // A worker's prompt is Markdown, an update in its shown form.
        let message = vendetta_kit::models::Message::from_json(serde_json::json!({
            "id": "1", "from": "owner", "ts": 0, "kind": "text", "format": "plain", "rev": 0,
            "text": text, "origin": {"kind": "worker", "name": "Team update"},
        }))
        .unwrap();
        assert_eq!(message.format, vendetta_app_wire::TextFormat::Markdown);
        assert_eq!(message.text, case["shown"].as_str().unwrap_or(text));
    }
}

#[test]
fn approval_cards_fold_commands_and_edits_and_group_in_runs() {
    use vendetta_kit::approval;
    let cases = fixture("approvals");
    for case in cases["cards"].as_array().unwrap() {
        let wire = serde_json::from_value(case["approval"].clone()).unwrap();
        let always = case
            .get("always")
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let deny_words = case
            .get("deny_words")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        assert_eq!(
            serde_json::to_value(approval::card(&wire, always.as_ref(), deny_words)).unwrap(),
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

#[test]
fn keymap_is_the_table_and_grammar_every_client_reads() {
    let case = fixture("keymap");
    let actions: Vec<Value> = keymap::ACTIONS
        .iter()
        .map(|a| serde_json::json!({"id": a.name, "label": a.label, "group": a.group, "keys": a.keys}))
        .collect();
    assert_eq!(Value::from(actions), case["actions"]);
    let fixed: Vec<Value> = keymap::FIXED
        .iter()
        .map(|f| serde_json::json!({"label": f.label, "keys": f.keys}))
        .collect();
    assert_eq!(Value::from(fixed), case["fixed"]);
    for n in case["normalize"].as_array().unwrap() {
        let text = str_of(&n["text"]);
        let mac = n["mac"].as_bool().unwrap();
        assert_eq!(
            keymap::normalize(text, mac).as_deref(),
            n["normal"].as_str(),
            "{text:?} mac={mac}"
        );
    }
    for l in case["labels"].as_array().unwrap() {
        let binding = str_of(&l["binding"]);
        let mac = l["mac"].as_bool().unwrap();
        assert_eq!(
            keymap::label(binding, mac),
            str_of(&l["label"]),
            "{binding:?} mac={mac}"
        );
        assert_eq!(
            keymap::hint(binding, mac),
            str_of(&l["hint"]),
            "{binding:?} mac={mac}"
        );
    }
}

#[test]
fn the_login_row_and_placement_read_as_every_app_shows_them() {
    use vendetta_kit::{logins, placement};
    let cases = fixture("logins");
    let options: vendetta_app_wire::LaunchOptions =
        serde_json::from_value(cases["options"].clone()).unwrap();
    for case in cases["rows"].as_array().unwrap() {
        let (place, provider) = (str_of(&case["place"]), str_of(&case["provider"]));
        let denied = placement::denied(&options, place, provider);
        assert_eq!(denied.is_some(), case["denied"] == true, "{case}");
        assert_eq!(denied.as_deref(), case["reason"].as_str(), "{case}");
        let row = logins::row(&options, place, provider, case["host"].as_str());
        if let Some(labels) = case["labels"].as_array() {
            let named: Vec<_> = row.iter().map(|entry| entry.label.as_str()).collect();
            assert_eq!(named, labels.iter().map(str_of).collect::<Vec<_>>());
        }
        let key = |entry: &logins::KitLoginEntry| format!("{}/{}", entry.provider, entry.source);
        let selected: Vec<_> = row.iter().filter(|e| e.selected).map(key).collect();
        assert_eq!(
            selected.first().map(String::as_str),
            case["selected"].as_str(),
            "{case}"
        );
        assert!(selected.len() <= 1);
        for entry in &row {
            let denied = case["denials"][key(entry)].as_str();
            assert_eq!(entry.reason.as_deref(), denied, "{case} {}", key(entry));
            assert_eq!(entry.allowed, denied.is_none());
            assert!(!entry.label.is_empty());
        }
    }
    for case in cases["running"].as_array().unwrap() {
        let agent = serde_json::from_value(case["agent"].clone()).unwrap();
        let shown = logins::running(&options, &agent);
        let labels: Vec<_> = shown.iter().map(|entry| entry.label.as_str()).collect();
        let expected: Vec<_> = case["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(str_of)
            .collect();
        assert_eq!(labels, expected, "{case}");
        let selected: Vec<_> = (shown.iter().filter(|entry| entry.selected))
            .map(|entry| format!("{}/{}", entry.provider, entry.source))
            .collect();
        let expected: Vec<_> = case["selected"].as_str().into_iter().collect();
        assert_eq!(selected, expected, "{case}");
    }
    for case in cases["models"].as_array().unwrap() {
        let shown = logins::models(
            &options,
            str_of(&case["provider"]),
            str_of(&case["login"]),
            str_of(&case["source"]),
        );
        let expected: Vec<u32> = serde_json::from_value(case["models"].clone()).unwrap();
        assert_eq!(shown, expected, "{case}");
    }
}
