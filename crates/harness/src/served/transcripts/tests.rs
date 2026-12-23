//! Unit tests for transcript scanning, progress quotes, and image limits.

use super::finals::read_finals_by;
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::{io::BufRead, time::Instant};
use vendetta_protocol::{Declaration, FinalReference, MAX_PROGRESS_TEXT_BYTES, NoFinal};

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
    /// `{"session": id}` begins its transcripts.
    fn session_header(&self, reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let header: Value = serde_json::from_str(&line).ok()?;
        (header["session"] == id).then(|| (id.to_owned(), "/".to_owned()))
    }
    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["final"], "")
    }
    /// `{"sent_back": true}` sends the final before it back for its links.
    fn is_links_continuation(&self, value: &Value) -> bool {
        value["sent_back"] == true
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
            error: false,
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
        place: scan.and_then(|scan| scan.place),
        text_offset: scan.map_or(0, |scan| scan.text_offset),
        line_hash: scan.and_then(|scan| scan.line_hash),
        awaiting_user_since_ms: None,
        schedule_run: None,
        claude_final: None,
    }
}

/// One scan of `records` from `cursor`, as `read` makes it.
fn scan_records(path: &Path, cursor: &Cursor) -> Scan {
    scan_records_of(path, cursor, false)
}

/// The scan of an agent whose process has `ended`, or not.
fn scan_records_of(path: &Path, cursor: &Cursor, ended: bool) -> Scan {
    let mut file = File::open(path).unwrap();
    let len = file.metadata().unwrap().len();
    scan(&mut file, cursor, &kit(), len, None, path, ended)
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
        // Once its agent has exited, a read gives it at once.
        let last = scan_records_of(&path, &cursor_at(None), true);
        assert_eq!((last.messages.len(), last.held_until_ms), (1, None));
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
fn a_cursors_place_twice_within_the_bound_tells_none_however_far_apart() {
    let place = "{\"id\":\"a\"}\n";
    let gap = |mib: usize| format!("{}\n", "x".repeat(1024 * 1024 - 1)).repeat(mib);
    let recover = |text: &str, within: u64| {
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
        let hash = hash_bytes(place.as_bytes());
        recover_offset(&file, text.len() as u64, within, hash).unwrap()
    };
    for apart in [0, 1, 9, 20] {
        let twice = format!("{place}{}{place}{}", gap(apart), gap(1));
        assert_eq!(recover(&twice, RECORD_BYTES), None, "{apart} MiB apart");
    }
    let once = format!("{}{place}{}", gap(1), gap(20));
    let after = (1024 * 1024 + place.len()) as u64;
    assert_eq!(recover(&once, RECORD_BYTES), Some(after));
    // Past the bound it is not seen.
    assert_eq!(recover(&once, 1024 * 1024), None);
}

#[test]
fn a_cursor_keeps_the_last_record_with_an_id_past_those_that_say_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let named = |value: Value| (format!("{value}\n"), true);
    let other = |value: Value| (format!("{value}\n"), false);
    // The place after each record: the last one with an id, until one without
    // has said something, which reading on from there would say again.
    let records = [
        other(json!({"type": "mode"})),
        named(json!({"id": "a", "final": "first"})),
        other(json!({"type": "mode"})),
        other(json!({"type": "last-prompt"})),
        named(json!({"id": "b", "type": "note"})),
        // Its header: every transcript of the session has it.
        other(json!({"id": "s"})),
    ];
    let mut text = String::new();
    let mut place = None;
    let mut cursor = cursor_at(None);
    for (line, tells) in &records {
        text.push_str(line);
        fs::write(&path, &text).unwrap();
        cursor = cursor_at(Some(&scan_records(&path, &cursor)));
        if *tells {
            place = Some(hash_bytes(line.as_bytes()));
        }
        assert_eq!(cursor.place, place, "{line}");
        // One that starts at the end keeps the same.
        let mut file = File::open(&path).unwrap();
        let start = baseline(&mut file, text.len() as u64, &kit(), "s").unwrap();
        assert_eq!((start.offset, start.place), (cursor.offset, place));
    }
    for said in [
        json!({"result": "call"}).to_string(),
        json!({"broken": true}).to_string(),
        json!({"final": "no id", "id": "s"}).to_string(),
        "not json".to_owned(),
    ] {
        fs::write(&path, format!("{text}{said}\n")).unwrap();
        assert_eq!(scan_records(&path, &cursor).place, None, "{said}");
    }
}

#[test]
fn a_digest_tells_its_record_alone_and_whose_it_is_apart() {
    let reference = |record_id: &str, path: &str| FinalReference {
        provider: "claude".into(),
        session_id: "s".into(),
        conversation: "c".into(),
        path: path.into(),
        record_id: record_id.into(),
        digest: String::new(),
        offset: 0,
        sandbox: None,
        peer: None,
        worker: None,
    };
    let digest = record_digest(&reference("a", "/t"), b"line\n");
    assert_eq!(digest.len(), 64);
    // The line's half is the same whoever names it, so one hash of a line
    // tells which of many references may name it.
    let of_line = format!("{:x}", Sha256::digest(b"line\n"));
    assert_eq!(digest[..32], of_line[..32]);
    for other in [reference("b", "/t"), reference("a", "/u")] {
        let other = record_digest(&other, b"line\n");
        assert_eq!(digest[..32], other[..32]);
        assert_ne!(digest[32..], other[32..]);
    }
    let other = record_digest(&reference("a", "/t"), b"lime\n");
    assert_ne!(digest[..32], other[..32]);
    assert_ne!(digest[32..], other[32..]);
}

/// The reference to the final reply `line` records in `path`, said to be at
/// `offset`.
fn reference_to(path: &Path, line: &str, offset: usize) -> FinalReference {
    let mut reference = FinalReference {
        provider: kit().id.to_string(),
        session_id: "s".into(),
        conversation: "c".into(),
        path: path.to_owned(),
        record_id: "r".into(),
        digest: String::new(),
        offset: offset as u64,
        sandbox: None,
        peer: None,
        worker: None,
    };
    reference.digest = record_digest(&reference, line.as_bytes());
    reference
}

#[test]
fn a_list_of_finals_is_read_each_on_its_own_in_one_pass_of_each_file() {
    let dir = tempfile::tempdir().unwrap();
    let (path, other) = (dir.path().join("t.jsonl"), dir.path().join("o.jsonl"));
    let header = format!("{}\n", json!({"session": "s"}));
    let reply = |text: &str| {
        let content = format!("{text} vendetta://x");
        format!(
            "{}\n",
            json!({"id": text, "final": text, "content": content})
        )
    };
    let many: Vec<String> = (0..20).map(|n| reply(&format!("reply {n}"))).collect();
    let (here, back, last) = (reply("here"), reply("back"), reply("last"));
    let sent_back = format!("{}\n", json!({"sent_back": true}));
    let user = format!("{}\n", json!({"type": "user"}));
    let replies = many.join(&user);
    let text = [&header, &here, &back, &sent_back, &replies, &user, &last].map(String::as_str);
    fs::write(&path, text.concat()).unwrap();
    fs::write(&other, format!("{header}{here}")).unwrap();

    // Read where it was, though it is there again.
    let mut references = vec![reference_to(&path, &here, header.len())];
    let mut expected = vec![Ok("here".to_owned())];
    // Moved, the last asked for first.
    for line in many.iter().rev().chain([&many[0], &last]) {
        references.push(reference_to(&path, line, 3));
        let value: Value = serde_json::from_str(line).unwrap();
        expected.push(Ok(value["final"].as_str().unwrap().to_owned()));
    }
    let bare = reference_to(&path, &here, 3);
    for (reference, why) in [
        (reference_to(&path, &reply("never"), 3), NoFinal::Gone),
        // Another's record under this one's name.
        (
            FinalReference {
                record_id: "another".into(),
                ..bare.clone()
            },
            NoFinal::Gone,
        ),
        // A history leaves it out: moved, and where it was.
        (reference_to(&path, &back, 3), NoFinal::Refused),
        (
            reference_to(&path, &back, header.len() + here.len()),
            NoFinal::Refused,
        ),
        (reference_to(&path, &user, 3), NoFinal::Refused),
        (
            FinalReference {
                digest: "x".into(),
                ..bare.clone()
            },
            NoFinal::Refused,
        ),
        (
            FinalReference {
                provider: "another".into(),
                ..bare.clone()
            },
            NoFinal::Refused,
        ),
        (
            reference_to(&dir.path().join("none"), &here, 0),
            NoFinal::Gone,
        ),
    ] {
        references.push(reference);
        expected.push(Err(why));
    }
    references.push(reference_to(&other, &here, 3));
    expected.push(Ok("here".to_owned()));

    let made = back::MADE.get();
    let read: Vec<Result<String, NoFinal>> = read_finals(&kit(), &references)
        .into_iter()
        .map(|read| read.map_err(|error| NoFinal::of(&error)))
        .collect();
    assert_eq!(read, expected);
    assert_eq!(back::MADE.get() - made, 2, "one pass of each file");
    for reference in &references[..3] {
        let alone = read_finals(&kit(), std::slice::from_ref(reference));
        assert!(alone.len() == 1 && alone[0].is_ok());
    }
    // Out of time, only what no time would change is said for good.
    for (at, read) in read_finals_by(&kit(), &references, Instant::now())
        .into_iter()
        .enumerate()
    {
        let why = NoFinal::of(&read.unwrap_err());
        let for_good = references[at].validate().is_err()
            || references[at].provider == "another"
            || !references[at].path.exists();
        assert_eq!(why != NoFinal::NotNow, for_good, "{at}: {why:?}");
    }
}

#[test]
fn a_search_ends_well_before_its_callers_deadline() {
    use crate::rpc::Request;
    let read = json!({"session": {"session_id": "s"}, "conversation": "c"});
    let reference = json!({
        "provider": "claude", "session_id": "s", "conversation": "c", "path": "/t",
        "record_id": "r", "digest": "", "offset": 0
    });
    for (method, params, time) in [
        (
            "final_texts",
            json!({"references": [reference]}),
            RECORD_TIME,
        ),
        ("messages", read.clone(), RECORD_TIME),
        (
            "progress",
            json!({"read": read, "from_turn_start": false, "content": {}}),
            RECORD_TIME,
        ),
        (
            "tool_detail",
            json!({"session": {"session_id": "s"}, "conversation": "c", "key": "k"}),
            crate::served::tool_detail::SCAN_TIME,
        ),
    ] {
        let request: Request =
            serde_json::from_value(json!({"method": method, "params": params})).unwrap();
        // What is left goes to reading the record found and answering.
        assert!(time * 3 / 2 <= request.limits().deadline, "{method}");
    }
}
