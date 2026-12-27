//! Tests for chat transport progress tailing and formatting helpers.

use super::*;
use crate::app_wire;

#[test]
fn progress_tails_start_at_boundaries_behind_a_marker_and_keep_quotes() {
    assert_eq!(utf16_tail("short text", 4000), "short text");
    let words = "alpha beta gamma delta epsilon";
    let tail = utf16_tail(words, 20);
    assert!(tail.starts_with("…\n"), "{tail}");
    assert!(tail.encode_utf16().count() <= 20);
    let body = tail.trim_start_matches("…\n");
    assert!(
        words.ends_with(body) && words.contains(&format!(" {body}")),
        "{tail}"
    );

    let lines = format!("{}\nsecond line\nthird line", "x".repeat(50));
    let tail = utf16_tail(&lines, 30);
    assert_eq!(tail, "…\nsecond line\nthird line");

    let quoted = format!("{}\n> reasoning words that keep going on", "x".repeat(50));
    let tail = utf16_tail(&quoted, 30);
    assert!(tail.starts_with("…\n> "), "{tail}");
    assert!(tail.encode_utf16().count() <= 30);

    let emoji = "😀".repeat(3000);
    let tail = utf16_tail(&emoji, 4000);
    assert!(tail.encode_utf16().count() <= 4000);
    assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '😀'));

    // Multi-byte text across the line and word search windows.
    let dashes = "—".repeat(3000);
    let tail = utf16_tail(&dashes, 2000);
    assert!(tail.encode_utf16().count() <= 2000);
    assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '—'));
}

#[test]
fn progress_tails_keep_a_cut_thinking_response_marked() {
    let text = format!(
        "\u{2029}Before\n\n\u{2029}\u{FDD0}{}\u{2029}\n\n\u{2029}After",
        "think ".repeat(1000)
    );
    let tail = utf16_tail(&text, 2000);
    assert!(tail.encode_utf16().count() <= 2000, "{tail}");
    assert!(tail.starts_with("\u{2029}\u{FDD0}…\nthink"), "{tail:?}");
    let split = app_wire::responses(&tail);
    assert_eq!(split.thinking, [0]);
    assert_eq!(split.responses[1], "After");
    // Cut right at the marker.
    let text = format!("{}\n\u{FDD0}Thinking\u{2029}", "x".repeat(50));
    let tail = utf16_tail(&text, 20);
    assert_eq!(tail, "\u{2029}\u{FDD0}…\nThinking\u{2029}");
    // Cut between its two marks, wherever that is: both are kept.
    let piece = vendetta_protocol::Piece {
        source: "record".into(),
        ts_ms: 5,
        ..Default::default()
    };
    let words = "w".repeat(50);
    let text = format!(
        "\u{2029}Before\u{2029}\n\n\u{2029}\u{FDD0}{}{words}",
        piece.mark()
    );
    for limit in 40..text.encode_utf16().count() {
        let tail = utf16_tail(&text, limit);
        assert!(tail.encode_utf16().count() <= limit, "{limit}: {tail:?}");
        let split = app_wire::responses(&tail);
        let last = split.responses.len() as u32 - 1;
        assert!(split.thinking.contains(&last), "{limit}: {tail:?}");
        assert!(tail.contains(&piece.mark()), "{limit}: {tail:?}");
    }
    // Past the thinking response, the cut is ordinary.
    let text = format!(
        "\u{2029}\u{FDD0}Old\u{2029}\n\n\u{2029}{}",
        "word ".repeat(100)
    );
    assert!(utf16_tail(&text, 50).starts_with("…\nword"));
}
