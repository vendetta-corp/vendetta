use super::*;
use crate::chat::markdown::tests::text;
use ratatui::backend::TestBackend;
use ratatui::widgets::Paragraph;
use serde_json::{Value, json};
use std::path::Path;
use vendetta_kit::chat::{self, Chat};

const NOW: i64 = 1_700_000_600_000;

fn options(running: bool) -> RowsOptions {
    RowsOptions {
        rows: 60,
        show_thinking: true,
        show_tool_calls: true,
        fold_responses: true,
        running,
    }
}

/// A chat's messages after the server's frames in `fixtures/app/NAME.json`.
fn replayed(name: &str, topic: &str) -> Vec<Message> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/app/{name}.json"));
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat = Chat::new();
    for frame in fixture["frames"].as_array().unwrap() {
        chat.apply(frame);
    }
    chat.list(&chat::key(Some(topic))).to_vec()
}

fn message(value: Value) -> Message {
    Message::from_json(value).unwrap()
}

fn agent(id: &str, text: &str) -> Message {
    message(
        json!({"id": id, "topic": "t1", "from": "agent", "ts": NOW - 60_000, "kind": "text", "text": text, "format": "markdown"}),
    )
}

fn owner(id: &str, text: &str, receipt: Option<&str>) -> Message {
    let mut value = json!({"id": id, "topic": "t1", "from": "owner", "ts": NOW - 120_000, "kind": "text", "text": text, "format": "plain", "outcome": "accepted"});
    if let Some(receipt) = receipt {
        value["receipt"] = json!(receipt);
    }
    message(value)
}

fn draw(
    messages: &[Message],
    view: &TranscriptView,
    width: u16,
    running: bool,
) -> (Transcript, Vec<String>) {
    let drawn = transcript(messages, view, width, NOW, &options(running));
    let lines = text(&drawn.lines)
        .into_iter()
        .map(|line| line.trim_end().to_owned())
        .collect();
    (drawn, lines)
}

/// The transcript as a terminal shows it, through ratatui's test backend.
fn screen(lines: &[Line<'static>], width: u16, height: u16) -> Vec<String> {
    let mut terminal = ratatui::Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new(lines.to_vec()), frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

#[test]
fn replies_are_markdown_and_owner_messages_sit_right_with_receipts() {
    let messages = [
        owner("1", "Make the table", Some("read")),
        agent(
            "2",
            "# Done\n\n- one\n  - nested\n\n| Col | Value |\n|---|---|\n| a | b |\n\nSee [docs](https://docs.example).",
        ),
    ];
    let (drawn, lines) = draw(&messages, &TranscriptView::default(), 50, false);
    let right = |needle: &str| {
        lines
            .iter()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no {needle:?} in {lines:#?}"))
            .clone()
    };
    // Right-aligned: the line ends at the edge, after the gutter.
    assert_eq!(right("Make the table").len(), 50);
    assert!(right("You · ").ends_with(" · Read"));
    for expected in [
        "  Done",
        "  • one",
        "    • nested",
        "  ┌─────┬───────┐",
        "  │ Col │ Value │",
        "  See docs (https://docs.example).",
    ] {
        assert!(
            lines.contains(&expected.to_owned()),
            "{expected:?} in {lines:#?}"
        );
    }
    assert_eq!(drawn.spans.len(), 2);
    assert!(drawn.cards.is_empty());
    let shown = screen(&drawn.lines, 50, drawn.lines.len() as u16);
    assert!(
        shown.iter().any(|line| line == "  │ a   │ b     │"),
        "{shown:#?}"
    );
}

#[test]
fn receipts_from_the_servers_frames() {
    let messages = replayed("receipts", "t1");
    let (_, lines) = draw(&messages, &TranscriptView::default(), 60, false);
    let meta: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("You · "))
        .collect();
    assert_eq!(meta.len(), 4, "{lines:#?}");
    assert!(meta[0].ends_with("· Read"));
    assert!(meta[1].ends_with("· Not delivered"));
    // Untracked: delivered as accepted, nothing more known.
    assert!(meta[2].ends_with("· ✓"));
}

#[test]
fn waiting_cancelled_and_refused_receipts() {
    let mut refused = owner("3", "no", None);
    refused.delivery = Some(Delivery::Rejected);
    refused.reason = Some("The chat is paused".to_owned());
    let messages = [
        owner("1", "a", Some("waiting")),
        owner("2", "b", Some("cancelled")),
        refused,
    ];
    let (_, lines) = draw(&messages, &TranscriptView::default(), 60, false);
    let meta: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("You · "))
        .collect();
    assert!(meta[0].ends_with("· ◷ Waiting"));
    assert!(meta[1].ends_with("· Cancelled"));
    assert!(
        meta[2].ends_with("· Not taken: The chat is paused"),
        "{meta:?}"
    );
}

fn turn() -> Vec<Message> {
    vec![
        owner("1", "Fix it", Some("read")),
        message(json!({
            "id": "2", "topic": "t1", "from": "agent", "ts": NOW - 30_000, "kind": "text", "text": "", "format": "progress",
            "responses": ["Thinking about the bug", "Looking at the code.\n\n⏺ Bash(cargo test)", "Found it"],
            "thinking": [0],
        })),
    ]
}

#[test]
fn in_between_responses_fold_and_open() {
    let messages = turn();
    let view = TranscriptView {
        turn_started_ms: Some(NOW - 200_000),
        ..TranscriptView::default()
    };
    let (drawn, lines) = draw(&messages, &view, 60, true);
    assert!(
        lines.contains(&"  ▸ 3 in-between responses · Found it".to_owned()),
        "{lines:#?}"
    );
    assert_eq!(lines.last().unwrap(), "  ● Working · 3m 20s");
    assert!(!lines.iter().any(|line| line.contains("⏺ Bash")));
    let folded = drawn
        .spans
        .iter()
        .find(|(id, _)| id == "responses-2~0")
        .unwrap();
    assert_eq!(folded.1.len(), 1);

    let mut view = view;
    view.unfolded.insert("responses-2~0".to_owned());
    view.selected = Some("2~1".to_owned());
    let (drawn, lines) = draw(&messages, &view, 60, true);
    assert!(
        lines.contains(&"  ▾ 3 in-between responses".to_owned()),
        "{lines:#?}"
    );
    assert!(lines.contains(&"  ✻ Thinking".to_owned()));
    // The selected response is marked in the gutter.
    assert!(
        lines.contains(&"▌ ⏺ Bash(cargo test)".to_owned()),
        "{lines:#?}"
    );
    let (_, range) = drawn.spans.iter().find(|(id, _)| id == "2~1").unwrap();
    assert!(
        range
            .clone()
            .all(|at| text(&drawn.lines)[at].starts_with('▌'))
    );
    // Tool calls are dim.
    let bash = drawn
        .lines
        .iter()
        .flat_map(|l| l.spans.iter())
        .find(|s| s.content == "⏺")
        .unwrap();
    assert_eq!(bash.style.fg, Some(MUTED));
}

#[test]
fn an_interrupted_turn_is_marked() {
    let mut messages = turn();
    messages[1].interrupted = true;
    let (_, lines) = draw(&messages, &TranscriptView::default(), 60, false);
    assert!(lines.contains(&"  ■ Interrupted".to_owned()), "{lines:#?}");
}

#[test]
fn a_team_update_is_one_line_per_member() {
    let text = "Vendetta team update: 2 members\n- \"Docs\" (claude, vendetta, abc) [chat](vendetta://conversation/a1) finished its turn: [reply](vendetta://conversation/a1#r2)\n- \"Tests\" (codex, vendetta, def) [chat](vendetta://conversation/b2) asks a question: which?\n\nYour reply to this update goes to the owner.";
    let update = message(json!({
        "id": "5", "topic": "t1", "from": "owner", "ts": NOW, "kind": "text", "text": text, "format": "plain",
        "origin": {"kind": "worker", "name": "Team update"},
    }));
    let (_, lines) = draw(&[update], &TranscriptView::default(), 70, false);
    assert!(lines[0].starts_with("  ┃ Team update · "), "{lines:#?}");
    assert_eq!(
        lines[1..],
        [
            "  ┃ Docs finished its turn: reply",
            "  ┃",
            "  ┃ Tests asks a question",
        ]
    );
}

#[test]
fn an_agents_prompt_is_a_card_from_it() {
    let sent = message(json!({
        "id": "6", "topic": "t1", "from": "owner", "ts": NOW, "kind": "text", "text": "Please review", "format": "plain",
        "origin": {"kind": "agent", "name": "Lead", "topic": "t9"},
    }));
    let (_, lines) = draw(&[sent], &TranscriptView::default(), 60, false);
    assert!(lines[0].starts_with("  ┃ From Lead · "), "{lines:#?}");
    assert_eq!(lines[1], "  ┃ Please review");
    assert!(!lines.iter().any(|line| line.contains("You")));
}

#[test]
fn question_cards_from_the_servers_frames() {
    let messages = replayed("question", "t1");
    let (drawn, lines) = draw(&messages, &TranscriptView::default(), 60, false);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  ┃ ● Question · 2 of 2")),
        "{lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("1 ( ) Under each manager"))
    );
    let hit = &drawn.cards[0];
    assert_eq!(hit.message, "201");
    assert_eq!(hit.topic.as_deref(), Some("t1"));
    assert!(hit.choices.len() >= 2);
    // Another person's chat whose sharer is out of reach takes no answer.
    let shared = TranscriptView {
        shared: Some(false),
        ..TranscriptView::default()
    };
    let (drawn, _) = draw(&messages, &shared, 60, false);
    assert!(drawn.cards.is_empty());
}

#[test]
fn approval_cards_from_the_servers_frames() {
    let messages = replayed("approval", "t1");
    let (drawn, lines) = draw(&messages, &TranscriptView::default(), 70, false);
    // Approvals in a row share one panel: no blank line between them.
    let cards: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("  ┃"))
        .collect();
    let first = lines
        .iter()
        .position(|line| line.starts_with("  ┃"))
        .unwrap();
    let last = lines
        .iter()
        .rposition(|line| line.starts_with("  ┃"))
        .unwrap();
    assert_eq!(cards.len(), last - first + 1, "{lines:#?}");
    assert!(lines.iter().any(|line| line.contains("Needs approval")));
    assert!(lines.iter().any(|line| line.contains("The agent exited.")));
    // Only the open one takes a press.
    assert_eq!(drawn.cards.len(), 1);
    assert_eq!(drawn.cards[0].message, "303");
    // Approvals stay the owner's in a shared chat.
    let shared = TranscriptView {
        shared: Some(true),
        ..TranscriptView::default()
    };
    let (drawn, _) = draw(&messages, &shared, 70, false);
    assert!(drawn.cards.is_empty());
}

#[test]
fn media_alerts_and_timers_are_one_line() {
    let photo = message(json!({
        "id": "7", "topic": "t1", "from": "agent", "ts": NOW, "kind": "image", "text": "", "format": "plain",
        "blobs": [{"id": "m-1", "mime": "image/png", "size": 1536, "file_name": "plot.png"}],
    }));
    let alert = message(json!({
        "id": "8", "topic": "t1", "from": "agent", "ts": NOW, "kind": "text", "text": "Build **done**", "format": "plain", "alert": "bell",
    }));
    let timer = message(json!({
        "id": "9", "topic": "t1", "from": "agent", "ts": NOW, "kind": "text", "text": "Rest", "format": "plain",
        "timer": {"id": "a", "ends_ms": NOW + 90_000, "state": "running"},
    }));
    let (_, lines) = draw(
        &[photo, alert, timer],
        &TranscriptView::default(),
        60,
        false,
    );
    assert_eq!(
        lines,
        [
            "  ▣ plot.png · 1.5 KB",
            "",
            "  🔔 Build done · Bell",
            "",
            "  ⏱ Rest · 1:30"
        ]
    );
}

#[test]
fn progress_from_the_servers_frames() {
    let messages = replayed("progress-plan", "t-lead");
    let (_, lines) = draw(&messages, &TranscriptView::default(), 70, false);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  Progress · 0/5")),
        "{lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("● Fix login token refresh"))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  Progress · 1/5 · "))
    );
}
