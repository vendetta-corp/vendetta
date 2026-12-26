//! Tests for agent transcript reading, progress, and team origin tags.

use super::*;
use crate::agents::prompts::{Origin, OriginKind};
use serde_json::Value;
use vendetta_protocol::MAX_PROGRESS_TEXT_BYTES;

use serde_json::json;
use std::io::Write;

#[test]
fn a_turn_is_over_only_at_its_reply_its_failure_or_a_stop() {
    let entry = || HistoryEntry {
        ts_ms: 7,
        ..serde_json::from_value::<vendetta_protocol::relayed::HistoryEntry>(
            json!({"owner": false, "text": "", "ts_ms": 7, "key": 1}),
        )
        .unwrap()
        .into()
    };
    let set = |change: fn(&mut HistoryEntry)| {
        let mut changed = entry();
        change(&mut changed);
        ended(&changed)
    };
    assert_eq!(ended(&entry()), Some(7));
    // A prompt, text before a call still running, and what starts a turn unshown.
    assert_eq!(set(|entry| entry.owner = true), None);
    assert_eq!(set(|entry| entry.response = true), None);
    assert_eq!(set(|entry| entry.thinking = true), None);
    assert_eq!(set(|entry| entry.hidden = true), None);
    assert_eq!(
        set(|entry| (entry.hidden, entry.interrupted) = (true, true)),
        Some(7)
    );
    assert_eq!(
        set(|entry| (entry.response, entry.error) = (true, true)),
        Some(7)
    );
}

#[test]
fn team_updates_carry_the_workers_origin_whether_sent_idle_or_mid_turn() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let update = format!(
        "{}\n- \"web\" (fixture, vendetta, k) finished its turn.",
        crate::agents::relay::notice::<()>(&[], &[], false, 0).trim_end()
    );
    let user = |id: &str, text: &str| {
        format!(
            "{}\n",
            json!({"type":"message","id":id,"message":{"role":"user","content":text}})
        )
    };
    write!(file, "{}", fixture_header("team-updates", dir.path())).unwrap();
    for (id, text) in [
        ("first", "PRIVATE_INPUT".to_owned()),
        // A worker's update, as a prompt of its own.
        ("update", update.clone()),
        (
            "run",
            vendetta_protocol::schedule_run::mark("hub-1", "Remind me"),
        ),
        // The owner quoting an update is still the owner's.
        ("quote", format!("Why? {update}")),
        // In a shared conversation the sender line comes first.
        ("shared", format!("Vendetta: from \"Georgi\".\n{update}")),
    ] {
        write!(file, "{}", user(id, &text)).unwrap();
    }
    let entries = history("fixture", "team-updates", Some(file.path()), 10, false)
        .unwrap()
        .unwrap();
    let team = Some(Origin::of(OriginKind::Worker, Some("Team update".into())));
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.text.as_str(), entry.origin.clone()))
        .collect();
    let quoted = format!("Why? {update}");
    let shared = format!("Vendetta: from \"Georgi\".\n{update}");
    assert_eq!(
        shown,
        [
            (true, "PRIVATE_INPUT", None),
            (true, update.as_str(), team.clone()),
            (
                true,
                "[vendetta-schedule hub-1]\nRemind me",
                Some(Origin::of(OriginKind::Schedule, Some("hub-1".into())))
            ),
            (true, quoted.as_str(), None),
            (true, shared.as_str(), team),
        ]
    );
    let wire = serde_json::to_value(&entries[1]).unwrap();
    assert_eq!(
        wire["origin"],
        json!({"kind":"worker","name":"Team update"})
    );
    assert!(
        serde_json::to_value(&entries[0])
            .unwrap()
            .get("origin")
            .is_none()
    );
}

#[test]
fn a_peek_is_reused_until_its_transcript_changes() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}{}",
        fixture_header("peeked", dir.path()),
        progress_user(),
        fixture_message(Some("one"), "stop", json!([{"type":"text","text":"One"}]))
    )
    .unwrap();
    let peeked = peek("fixture", "peeked", Some(file.path()), None)
        .unwrap()
        .unwrap();
    assert_eq!(peeked.messages.last().unwrap().text, "One");
    // The cached transcript is the hint, and unchanged it is not reread.
    let mut stale = peeked.clone();
    stale.messages.clear();
    let reused = peek("fixture", "peeked", None, Some(&stale))
        .unwrap()
        .unwrap();
    assert!(reused.messages.is_empty());
    write!(
        file,
        "{}",
        fixture_message(
            Some("two"),
            "stop",
            json!([{"type":"text","text":"Shipped"}])
        )
    )
    .unwrap();
    let changed = peek("fixture", "peeked", None, Some(&stale))
        .unwrap()
        .unwrap();
    assert_eq!(changed.messages.last().unwrap().text, "Shipped");
    assert!(peek("agy", "x", None, None).unwrap().is_none());
    assert!(history("agy", "x", None, 10, false).unwrap().is_none());
}

fn fixture_header(id: &str, cwd: &Path) -> String {
    format!("{}\n", json!({"type":"session","id":id,"cwd":cwd}))
}

fn fixture_message(id: Option<&str>, stop: &str, content: Value) -> String {
    let mut value = json!({
        "type":"message",
        "message":{"role":"assistant","stopReason":stop,"content":content},
    });
    if let Some(id) = id {
        value["id"] = json!(id);
    }
    format!("{value}\n")
}

fn fixture_tool_result(id: &str, content: Value) -> String {
    format!(
        "{}\n",
        json!({
            "type":"message",
            "id":id,
            "message":{"role":"toolResult","toolName":"read","content":content}
        })
    )
}

fn progress_user() -> String {
    format!(
        "{}\n",
        json!({"type":"message","message":{"role":"user","content":"PRIVATE_PROMPT"}})
    )
}

fn progress_comment(text: &str) -> String {
    fixture_message(
        None,
        "toolUse",
        json!([
            {"type":"thinking","thinking":"PRIVATE_REASONING"},
            {"type":"text","text":text},
            {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
        ]),
    )
}

#[test]
fn progress_lists_the_turns_open_tool_calls_or_its_newest_done() {
    vendetta_layers_testing::serve();
    let call = |name: &str, detail: &str| ToolCall {
        name: name.into(),
        detail: Some(detail.into()),
        done: false,
    };
    let done = |name: &str, detail: &str| ToolCall {
        done: true,
        ..call(name, detail)
    };
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let read = |path: &Path, provider: &str, session: &str, cursor: Option<&str>| {
        read_progress(
            provider,
            session,
            "conversation",
            Some(path),
            cursor,
            true,
            ProgressContent::default(),
        )
        .unwrap()
    };

    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        fixture_header("open", dir.path()),
        progress_user()
    )
    .unwrap();
    write!(file, "{}", fixture_message(None, "toolUse", json!([
            {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test"}},
            {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
        ]))).unwrap();
    let first = read(file.path(), "fixture", "open", None);
    assert_eq!(
        first.tools,
        [
            call("Bash", "cargo test"),
            call("Read", "Reading the router")
        ],
        "whatever content is picked"
    );
    let mut answer: Value = serde_json::from_str(&fixture_tool_result(
        "r",
        json!([{"type":"text","text":"PRIVATE_OUTPUT"}]),
    ))
    .unwrap();
    answer["message"]["toolCallId"] = json!("a");
    writeln!(file, "{answer}").unwrap();
    let next = read(file.path(), "fixture", "open", Some(&first.cursor));
    assert_eq!(next.tools, [call("Read", "Reading the router")]);
    let still = read(file.path(), "fixture", "open", Some(&next.cursor));
    assert_eq!(still.tools, next.tools, "an unchanged poll keeps them");
    answer["message"]["toolCallId"] = json!("b");
    writeln!(file, "{answer}").unwrap();
    let thinking = read(file.path(), "fixture", "open", Some(&still.cursor));
    assert_eq!(
        thinking.tools,
        [done("Read", "Reading the router")],
        "with none open, the newest stays until the next"
    );
    let still = read(file.path(), "fixture", "open", Some(&thinking.cursor));
    assert_eq!(still.tools, thinking.tools);
    write!(
        file,
        "{}",
        fixture_message(None, "stop", json!([{"type":"text","text":"Done"}]))
    )
    .unwrap();
    assert!(
        read(file.path(), "fixture", "open", Some(&still.cursor))
            .tools
            .is_empty(),
        "the turn ended"
    );
}

#[test]
fn subagents_calls_join_the_agents_own_newest_last() {
    let call = |name: &str, done: bool| ToolCall {
        name: name.into(),
        detail: Some("x".into()),
        done,
    };
    let done = |name: &str, _: &str| call(name, true);
    let calls = |names: &[&str]| {
        names
            .iter()
            .map(|name| call(name, false))
            .collect::<Vec<_>>()
    };
    // Open calls: the agent's, then its subagents', the newest four.
    assert_eq!(
        with_subagent_tools(calls(&["Agent"]), calls(&["Bash", "Read"])),
        calls(&["Agent", "Bash", "Read"])
    );
    assert_eq!(
        with_subagent_tools(calls(&["A", "B"]), calls(&["C", "D", "E"])),
        calls(&["B", "C", "D", "E"])
    );
    // An open call outranks any done one.
    assert_eq!(
        with_subagent_tools(vec![done("Edit", "x")], calls(&["Bash"])),
        calls(&["Bash"])
    );
    assert_eq!(
        with_subagent_tools(calls(&["Bash"]), vec![done("Read", "x")]),
        calls(&["Bash"])
    );
    // With none open, the agent's own last call, else a subagent's.
    assert_eq!(
        with_subagent_tools(vec![done("Edit", "x")], vec![done("Read", "x")]),
        [done("Edit", "x")]
    );
    assert_eq!(
        with_subagent_tools(Vec::new(), vec![done("Read", "x")]),
        [done("Read", "x")]
    );
    assert!(with_subagent_tools(Vec::new(), Vec::new()).is_empty());
}

#[test]
fn progress_bounds_unicode_tail_and_fails_closed_without_turn_metadata() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", fixture_header("bounded-progress", dir.path())).unwrap();
    let base = read_progress(
        "fixture",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    write!(file, "{}", progress_comment("No trustworthy turn")).unwrap();
    let unknown = read_progress(
        "fixture",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert!(unknown.text.is_empty());
    assert!(unknown.turn_id.is_none());
    write!(
        file,
        "{}{}",
        progress_user(),
        progress_comment(&format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)))
    )
    .unwrap();
    let result = read_progress(
        "fixture",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        Some(&unknown.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert_eq!(
        result.text,
        format!("{}newest", "界".repeat((MAX_PROGRESS_TEXT_BYTES - 6) / 3))
    );
    let unsupported = read_progress(
        "opencode",
        "",
        "",
        None,
        Some("invalid"),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert!(!unsupported.supported);
    assert!(unsupported.text.is_empty());
}

#[test]
fn unsupported_providers_return_an_empty_supported_false_result() {
    let result = read("unknown", "id", "conversation", None, None, None, false).unwrap();
    assert!(!result.supported);
    assert!(result.messages.is_empty());
    assert!(result.cursor.is_empty());
}
