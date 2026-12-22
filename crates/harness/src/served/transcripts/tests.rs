//! Unit tests for transcript scanning, progress quotes, and image limits.

use super::*;
use serde_json::json;
use std::fs;
use vendetta_protocol::{Declaration, MAX_PROGRESS_TEXT_BYTES};

/// A harness whose tool calls are `{"call": {"id", "input"}}` and whose
/// results are `{"result": id}`.
struct Calls;

impl crate::Plugin for Calls {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(json!({
            "id": "calls", "name": "Calls",
            "icon": {"glyph": "C", "fallback": "Calls", "color": "#000000"},
            "capabilities": ["transcripts"], "detect": {"names": ["calls"]},
        }))
        .unwrap()
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        value["result"].as_str().into_iter().collect()
    }
    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        value["call"]["id"]
            .as_str()
            .map(|id| (id, &value["call"]["input"]))
            .into_iter()
            .collect()
    }
    fn checks_links(&self) -> bool {
        true
    }
    fn is_final_record(&self, value: &Value) -> bool {
        value["final"].is_string()
    }
    /// `{"id", "final", "transient": true}` is an error it may retry.
    fn is_transient_error(&self, value: &Value) -> bool {
        value["transient"] == true
    }
    /// `{"id", "final"}` is a final reply; `{"broken": true}` one it cannot read.
    fn parse_final(
        &self,
        value: &Value,
        _context: &crate::ParseContext<'_>,
    ) -> Result<Option<Message>> {
        ensure!(value["broken"] != true, "This reply cannot be parsed");
        Ok(value["final"].as_str().map(|text| Message {
            id: value["id"].as_str().unwrap().to_owned(),
            text: text.to_owned(),
            images: Vec::new(),
            image_refs: Vec::new(),
            final_reference: None,
            schedule_run: None,
        }))
    }
}

fn cursor_at(scan: Option<&Scan>) -> Cursor {
    Cursor {
        v: 2,
        conversation: "c".into(),
        provider: "claude".into(),
        session_id: "s".into(),
        path_hash: 0,
        inode: 0,
        offset: scan.map_or(0, |scan| scan.offset),
        anchor: 0,
        text_offset: scan.map_or(0, |scan| scan.text_offset),
        line_hash: scan.and_then(|scan| scan.line_hash),
        awaiting_user_since_ms: None,
        schedule_run: None,
        claude_final: None,
    }
}

/// One scan of `records` from `cursor`, as `read` makes it.
fn scan_records(path: &Path, cursor: &Cursor) -> Scan {
    let mut file = File::open(path).unwrap();
    let len = file.metadata().unwrap().len();
    scan(&mut file, cursor, &kit(), len, None, path)
        .unwrap()
        .unwrap()
}

#[test]
fn records_that_cannot_be_read_are_said_in_their_place_and_never_stop_the_replies_after_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let huge = format!("{{\"pad\":\"{}\"}}\n", "a".repeat(MAX_LINE_BYTES));
    let records = format!(
        "{}\n{}\n{huge}{}\n",
        json!({"id": "a", "final": "first"}),
        json!({"broken": true}),
        json!({"id": "b", "final": "after"})
    );
    fs::write(&path, &records).unwrap();
    // The skipped record spends the scan budget; the next read goes on after it.
    let first = scan_records(&path, &cursor_at(None));
    assert!(first.has_more);
    let scan = scan_records(&path, &cursor_at(Some(&first)));
    assert!(!scan.has_more);
    let mut messages = first.messages;
    messages.extend(scan.messages.iter().cloned());
    let texts: Vec<&str> = messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "first",
            "_Here a reply could not be read; see it in the agent's terminal._",
            "_Here a transcript record over 16 MiB was skipped; see it in the agent's terminal._",
            "after"
        ]
    );
    assert_eq!(scan.offset, records.len() as u64);
    // Its place names it: read again, it is the same message.
    assert!(messages[1].id.starts_with("vendetta-unreadable:"));
    assert_ne!(messages[1].id, messages[2].id);
}

#[test]
fn a_reply_held_back_says_when_a_read_gives_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    // How long after it was written a reply of `age_ms` is held back until, as
    // a read of it says; `None` when the read gives it.
    let held = |mut reply: Value, stamp: &str, age_ms: i64, then: &str| {
        let written = chrono::Utc::now() - chrono::Duration::milliseconds(age_ms);
        reply["id"] = json!("a");
        reply["content"] = reply["final"].clone();
        reply[stamp] = json!(written.to_rfc3339());
        fs::write(&path, format!("{reply}\n{then}")).unwrap();
        let scan = scan_records(&path, &cursor_at(None));
        let until = scan.held_until_ms;
        assert_eq!(scan.messages.is_empty(), until.is_some(), "{reply}");
        assert_eq!(scan.offset == 0, until.is_some(), "{reply}");
        until.map(|until| until - written.timestamp_millis())
    };
    let linked = json!({"final": "See [it](vendetta://conversation/00)."});
    // omp's records name their time one way, agy's another.
    for stamp in ["timestamp", "created_at"] {
        assert_eq!(held(linked.clone(), stamp, 0, ""), Some(5_000));
        assert_eq!(held(linked.clone(), stamp, 2_000, ""), Some(5_000));
        assert_eq!(held(linked.clone(), stamp, 5_000, ""), None);
        // What follows it settles it at once; one with no link never waits.
        assert_eq!(
            held(linked.clone(), stamp, 0, "{\"type\":\"user\"}\n"),
            None
        );
        assert_eq!(held(json!({"final": "Done."}), stamp, 0, ""), None);
    }
    // An error that may be retried waits longer, whatever it links.
    for mut error in [json!({"final": "Overloaded"}), linked] {
        error["transient"] = json!(true);
        assert_eq!(held(error.clone(), "timestamp", 0, ""), Some(150_000));
        assert_eq!(held(error.clone(), "timestamp", 10_000, ""), Some(150_000));
        assert_eq!(held(error, "timestamp", 150_000, ""), None);
    }
}

#[test]
fn an_over_long_record_still_being_written_waits_where_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let first = format!("{}\n", json!({"id": "a", "final": "first"}));
    fs::write(
        &path,
        format!("{first}{{\"pad\":\"{}", "a".repeat(MAX_LINE_BYTES + 8)),
    )
    .unwrap();
    let scan = scan_records(&path, &cursor_at(None));
    assert_eq!(scan.messages.len(), 1);
    assert_eq!(scan.offset, first.len() as u64);
}

#[test]
fn a_reply_past_the_batch_text_bound_is_read_in_parts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let long = "é".repeat(200 * 1024);
    fs::write(
        &path,
        format!(
            "{}\n{}\n",
            json!({"id": "long", "final": long}),
            json!({"id": "b", "final": "after"})
        ),
    )
    .unwrap();
    let mut cursor = cursor_at(None);
    let mut text = String::new();
    let mut after = false;
    for _ in 0..4 {
        let scan = scan_records(&path, &cursor);
        for message in &scan.messages {
            assert!(message.text.len() <= MAX_TEXT_BYTES);
            if message.text == "after" {
                after = true;
            } else {
                text.push_str(&message.text);
            }
        }
        cursor = cursor_at(Some(&scan));
        if !scan.has_more {
            break;
        }
    }
    assert_eq!(text, long);
    assert!(after);
}

fn kit() -> Kit {
    crate::served::Served::new(&Calls).kit
}

#[test]
fn images_read_back_from_owner_uploads_are_recognized_by_their_call() {
    let dir = tempfile::tempdir().unwrap();
    let notifications = dir.path().join("notifications");
    let media = notifications.join("chats-owner.media");
    fs::create_dir_all(&media).unwrap();
    let upload = media.join("image-1.jpg");
    let other = dir.path().join("chart.png");
    fs::write(&upload, b"x").unwrap();
    fs::write(&other, b"x").unwrap();
    let transcript = dir.path().join("t.jsonl");
    let mut text = String::new();
    for (id, file) in [("own", &upload), ("other", &other)] {
        text += &format!(
            "{}\n",
            json!({"call": {"id": id, "input": {"file_path": file}}})
        );
    }
    fs::write(&transcript, &text).unwrap();
    let offset = text.len() as u64;
    let kit = kit();
    let reads = |id: &str, notifications: &Path| {
        reads_owner_upload(
            &kit,
            &transcript,
            offset,
            &json!({"result": id}),
            notifications,
        )
    };
    assert!(reads("own", &notifications));
    assert!(!reads("other", &notifications));
    assert!(!reads("missing", &notifications));
    // A folder that only looks like an upload folder elsewhere is not one.
    assert!(!reads("own", dir.path()));
    // A `path` input reads the upload too.
    let paths = dir.path().join("paths.jsonl");
    fs::write(
        &paths,
        format!(
            "{}\n",
            json!({"call": {"id": "c1", "input": {"path": upload}}})
        ),
    )
    .unwrap();
    let end = fs::metadata(&paths).unwrap().len();
    assert!(reads_owner_upload(
        &kit,
        &paths,
        end,
        &json!({"result": "c1"}),
        &notifications
    ));
}

#[test]
fn a_reply_with_more_images_than_it_may_attach_is_read_with_ten_and_says_so() {
    let mut text: String = (0..12)
        .map(|n| format!("![shot {n}](/tmp/shot{n}.png)\n"))
        .collect();
    let attached = attach_images(&mut text);
    assert_eq!(attached.len(), 10);
    assert!(
        text.ends_with("_2 images not attached: a reply attaches at most ten._"),
        "{text}"
    );
    let mut plain = String::from("![one](/tmp/one.png)");
    assert_eq!(attach_images(&mut plain), ["/tmp/one.png"]);
    assert_eq!(plain, "![one](/tmp/one.png)");
}

#[test]
fn progress_quotes_all_reasoning_lines_without_absorbing_commentary() {
    let mut text = String::new();
    append_progress_reasoning(&mut text, "First line\n\n**Second paragraph**\n");
    append_progress_suffix(&mut text, "\n\nVisible commentary");
    assert_eq!(
        text,
        "\n\n> First line\n> \n> **Second paragraph**\n> \n\nVisible commentary"
    );
}

#[test]
fn progress_quote_tail_stays_bounded_with_unicode_and_many_lines() {
    for part in [
        format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)),
        format!("{}newest", "界\n".repeat(MAX_PROGRESS_TEXT_BYTES)),
    ] {
        let mut text = String::from("Earlier commentary");
        append_progress_reasoning(&mut text, &part);
        assert!(text.starts_with("\n\n> "));
        assert!(text.ends_with("newest"));
        assert!(text.len() <= MAX_PROGRESS_TEXT_BYTES);
        assert!(!text.contains("Earlier"));
        for line in text.trim_start_matches('\n').split('\n') {
            assert!(line.starts_with("> "));
        }
    }
}

#[test]
fn a_record_is_found_across_windows_the_newest_first_and_never_an_over_long_one() {
    let line = |name: &str, size: usize| format!("{name}{}\n", "x".repeat(size));
    let window = crate::MAX_SCAN_BYTES as usize;
    // `b` spans two windows, `huge` more than two and the record's bound.
    let parts = [
        line("a", 10),
        line("twice", 0),
        line("huge", MAX_LINE_BYTES + window),
        line("b", window + 5),
        line("twice", 0),
        line("twice", 0),
        line("c", 10),
        "unfinished".to_owned(),
    ];
    let mut file = tempfile::tempfile().unwrap();
    std::io::Write::write_all(&mut file, parts.concat().as_bytes()).unwrap();
    let len = file.metadata().unwrap().len();
    let mut find = |name: &str, within: u64| {
        find::newest(&mut file, len, within, |line| {
            line.starts_with(name.as_bytes())
        })
        .unwrap()
        .map(|found| {
            let at = parts
                .iter()
                .scan(0, |end, part| {
                    let start = *end;
                    *end += part.len();
                    Some((start as u64, part))
                })
                .position(|(start, part)| start == found.start && part.as_bytes() == found.line);
            (at.expect("a whole record, at its place"), found.alone)
        })
    };
    assert_eq!(find("a", u64::MAX), Some((0, true)));
    assert_eq!(find("b", u64::MAX), Some((3, true)));
    assert_eq!(find("twice", u64::MAX), Some((5, false)));
    assert_eq!(find("c", u64::MAX), Some((6, true)));
    for none in ["huge", "xxx", "unfinished"] {
        assert_eq!(find(none, u64::MAX), None, "{none}");
    }
    assert_eq!(find("a", 100), None);
}
