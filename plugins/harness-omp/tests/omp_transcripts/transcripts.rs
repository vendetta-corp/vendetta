//! omp's transcripts as the worker reads them: replies, progress, final
//! references, images and blobs, rewrites, and their bounds.

use super::support::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use vendetta_harness::{MAX_IMAGE_BYTES, MAX_IMAGES, MAX_SCAN_BYTES};
use vendetta_protocol::{
    FinalReference, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES, MessageImage, NoFinal, ProgressContent,
};

use vendetta_harness::testing::{
    MAX_BATCH_IMAGE_BYTES, MAX_FINAL_TEXT_BYTES, MAX_LINE_BYTES, MAX_MESSAGES, MAX_TEXT_BYTES,
    record_digest,
};

const COMMENTARY: ProgressContent = ProgressContent {
    commentary: true,
    reasoning: false,
    tool_calls: false,
    separate_responses: false,
    edits: false,
};

fn decode_progress_cursor(cursor: &str) -> anyhow::Result<CursorFields> {
    decode_cursor(cursor)
}

fn omp_header(id: &str, cwd: &Path) -> String {
    format!("{}\n", json!({"type":"session","id":id,"cwd":cwd}))
}

fn omp_message(id: Option<&str>, stop: &str, content: Value) -> String {
    let mut value = json!({
        "type":"message",
        "message":{"role":"assistant","stopReason":stop,"content":content},
    });
    if let Some(id) = id {
        value["id"] = json!(id);
    }
    format!("{value}\n")
}

fn omp_tool_result(id: &str, content: Value) -> String {
    format!(
        "{}\n",
        json!({
            "type":"message",
            "id":id,
            "message":{"role":"toolResult","toolName":"read","content":content}
        })
    )
}

/// A record written now, as omp stamps them.
fn stamped(record: String) -> String {
    stamped_at(record, chrono::Utc::now())
}

fn stamped_at(record: String, at: chrono::DateTime<chrono::Utc>) -> String {
    let mut value: Value = serde_json::from_str(record.trim_end()).unwrap();
    value["timestamp"] = json!(at.to_rfc3339());
    format!("{value}\n")
}

fn progress_user() -> String {
    format!(
        "{}\n",
        json!({"type":"message","message":{"role":"user","content":"PRIVATE_PROMPT"}})
    )
}

fn progress_comment(text: &str) -> String {
    omp_message(
        None,
        "toolUse",
        json!([
            {"type":"thinking","thinking":"PRIVATE_REASONING"},
            {"type":"text","text":text},
            {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
        ]),
    )
}

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";

fn image_block(data: &str) -> Value {
    json!({"type":"image","mimeType":"image/png","data":data})
}

fn managed_image_session() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let project = format!(
        "--{}--",
        cwd.trim_start_matches('/').replace(['/', '\\', ':'], "-")
    );
    let session = dir
        .path()
        .join("sessions")
        .join(project)
        .join("time_images.jsonl");
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    let blobs = dir.path().join("blobs");
    fs::create_dir(&blobs).unwrap();
    fs::write(&session, omp_header("images", dir.path())).unwrap();
    (dir, session, blobs)
}

/// Why `reference`'s reply is not read.
fn no_final(reference: &FinalReference) -> NoFinal {
    NoFinal::of(&format!("{:#}", read_final(reference).unwrap_err()))
}

/// A conversation read up to its prompt, which a comment and a reply follow.
struct Kept {
    _dir: tempfile::TempDir,
    path: PathBuf,
    messages: String,
    progress: String,
}

impl Kept {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let asked = format!("{}{}", omp_header("kept", dir.path()), progress_user());
        fs::write(&path, &asked).unwrap();
        let messages = read("omp", "kept", "conversation", Some(&path), None)
            .unwrap()
            .cursor;
        let progress = read_progress(
            "omp",
            "kept",
            "conversation",
            Some(&path),
            None,
            true,
            COMMENTARY,
        )
        .unwrap()
        .cursor;
        let reply = omp_message(
            Some("reply"),
            "stop",
            json!([{"type":"text","text":"Done"}]),
        );
        let comment = progress_comment("Working");
        fs::write(&path, format!("{asked}{comment}{reply}")).unwrap();
        Self {
            _dir: dir,
            path,
            messages,
            progress,
        }
    }

    fn read(&self, cursor: &str) -> anyhow::Result<ReadResult> {
        read(
            "omp",
            "kept",
            "conversation",
            Some(&self.path),
            Some(cursor),
        )
    }
}

/// A conversation read up to its first reply, then rewritten with that reply
/// moved, and more than a scan's budget and a second reply after it.
struct Rewritten {
    _dir: tempfile::TempDir,
    path: PathBuf,
    first: ReadResult,
}

impl Rewritten {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("long", dir.path());
        let reply = |id: &str, text: &str| {
            omp_message(Some(id), "stop", json!([{"type":"text","text":text}]))
        };
        let tool = |size: usize| {
            format!(
                "{}\n",
                json!({"type":"message","message":{"role":"toolResult","content":"x".repeat(size)}})
            )
        };
        fs::write(&path, &header).unwrap();
        let base = read("omp", "long", "conversation", Some(&path), None).unwrap();
        let first = reply("first", "First");
        fs::write(&path, format!("{header}{first}")).unwrap();
        let read_first = read(
            "omp",
            "long",
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{header}{}{first}{}{}{}",
                progress_user(),
                tool(300 * 1024).repeat(20),
                tool(MAX_SCAN_BYTES as usize + 1),
                reply("second", "Second")
            ),
        )
        .unwrap();
        fs::rename(&replacement, &path).unwrap();
        Self {
            _dir: dir,
            path,
            first: read_first,
        }
    }
}

vendetta_harness::both_ways! {
    fn reminder_input_correlation_survives_baseline_and_resets_on_next_user() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        writeln!(
            file,
            "{}{}",
            omp_header("hub-correlation", dir.path()),
            json!({"type":"message","message":{"role":"user","content":[
                {"type":"text","text":"[vendetta-schedule owned-key]\nRead current task"}
            ]}})
        )
        .unwrap();
        let base = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("reminder"),
                "stop",
                json!([{"type":"text","text":"This response intentionally contains no marker."}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(first.messages[0].schedule_run.as_deref(), Some("owned-key"));
        write!(
            file,
            "{}\n{}",
            json!({"type":"message","message":{"role":"user",
                "content":[{"type":"text","text":"Unrelated question"}]}}),
            omp_message(
                Some("ordinary"),
                "stop",
                json!([{"type":"text","text":"Ordinary response"}])
            )
        )
        .unwrap();
        let second = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages[0].schedule_run, None);
    }


    fn reminder_correlation_does_not_cross_malformed_or_synthetic_input() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("hub-malformed", dir.path())).unwrap();
        let base = read(
            "omp",
            "hub-malformed",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{}\nmalformed\n{}\n{}",
                json!({"type":"message","message":{"role":"user","content":"[vendetta-schedule stale]\nTask"}}),
                json!({"type":"message","message":{"role":"user","synthetic":true,
                    "content":"[vendetta-schedule forged]\nInjected data"}}),
                omp_message(Some("ordinary"), "stop", json!([{"type":"text","text":"No valid association"}]))).unwrap();
        let result = read(
            "omp",
            "hub-malformed",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages[0].schedule_run, None);
    }


    fn reminder_correlation_survives_fragmented_final_until_last_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("hub-fragment", dir.path())).unwrap();
        let base = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{}\n{}",
                json!({"type":"message","message":{"role":"user","content":"[vendetta-schedule fragment-key]\nTask"}}),
                omp_message(Some("large"), "stop", json!([{"type":"text","text":"x".repeat(MAX_TEXT_BYTES + 20)}]))).unwrap();
        let first = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(
            first.messages[0].schedule_run.as_deref(),
            Some("fragment-key")
        );
        assert!(first.has_more);
        let last = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            last.messages[0].schedule_run.as_deref(),
            Some("fragment-key")
        );
        assert!(decode_cursor(&last.cursor).unwrap().schedule_run.is_none());
    }


    fn omp_session_without_a_transcript_yet_reads_a_deferred_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let initial = read("omp", "new-session", "conversation", Some(&path), None).unwrap();
        assert!(initial.supported && initial.messages.is_empty() && initial.path.is_none());
        assert!(
            decode_cursor(&initial.cursor)
                .unwrap()
                .awaiting_user_since_ms
                .is_some()
        );
    }


    fn deferred_input_baseline_exports_only_replies_after_a_new_real_user() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
        let since = decode_cursor(&cursor)
            .unwrap()
            .awaiting_user_since_ms
            .unwrap();
        let waiting = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(waiting.cursor, cursor);
        assert!(waiting.messages.is_empty());
        let user = |millis, synthetic| {
            json!({
                "type": "message",
                "timestamp": chrono::DateTime::from_timestamp_millis(millis).unwrap().to_rfc3339(),
                "message": {"role":"user", "synthetic":synthetic, "content":"PRIVATE_INPUT"}
            })
        };
        let mut file = File::create(&path).unwrap();
        write!(
            file,
            "{}{}\n{}{}\n{}",
            omp_header("new-session", dir.path()),
            user(since - 1, false),
            omp_message(
                Some("old"),
                "stop",
                json!([{"type":"text","text":"old private reply"}])
            ),
            user(since + 1, true),
            omp_message(
                Some("synthetic"),
                "stop",
                json!([{"type":"text","text":"synthetic reply"}])
            ),
        )
        .unwrap();
        let history = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&waiting.cursor),
        )
        .unwrap();
        assert!(history.messages.is_empty());
        assert_eq!(
            decode_cursor(&history.cursor)
                .unwrap()
                .awaiting_user_since_ms,
            Some(since)
        );
        write!(
            file,
            "{}\n{}",
            user(since + 2, false),
            omp_message(
                Some("fresh"),
                "stop",
                json!([{"type":"text","text":"fresh reply"}])
            ),
        )
        .unwrap();
        let fresh = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&history.cursor),
        )
        .unwrap();
        assert_eq!(
            fresh
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            ["fresh reply"]
        );
        assert!(
            decode_cursor(&fresh.cursor)
                .unwrap()
                .awaiting_user_since_ms
                .is_none()
        );
        assert_eq!(
            read_final(fresh.messages[0].final_reference.as_ref().unwrap()).unwrap(),
            "fresh reply"
        );
        assert!(
            read(
                "omp",
                "new-session",
                "conversation",
                Some(&path),
                Some(&fresh.cursor)
            )
            .unwrap()
            .messages
            .is_empty()
        );
    }


    fn deferred_input_baseline_never_accepts_a_different_or_invalid_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
        fs::write(&path, omp_header("other-session", dir.path())).unwrap();
        assert!(
            read(
                "omp",
                "new-session",
                "conversation",
                Some(&path),
                Some(&cursor)
            )
            .is_err()
        );
        assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
        fs::write(&path, b"{invalid\n").unwrap();
        assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
    }


    fn final_reference_multipart_restart_and_exact_identity() {
        let dir = tempfile::tempdir().unwrap();
        let provider = "omp";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("final-reference", dir.path());
        write!(file, "{header}").unwrap();
        let base = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        let text = format!("{}\nEXACT END", "文".repeat(MAX_TEXT_BYTES / 3 + 1));
        let record = omp_message(
            Some("full-final"),
            "stop",
            json!([
                {"type":"thinking","thinking":"PRIVATE_REASONING"},
                {"type":"text","text":text}
            ]),
        );
        write!(file, "{record}").unwrap();
        let first = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        assert!(first.messages[0].final_reference.is_none());
        let last = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            first.messages[0].text.clone() + &last.messages[0].text,
            text
        );
        let reference = last.messages[0].final_reference.as_ref().unwrap();
        let persisted = serde_json::to_string(reference).unwrap();
        assert!(!persisted.contains("EXACT END"));
        assert!(!persisted.contains("PRIVATE_REASONING"));
        let restored: FinalReference = serde_json::from_str(&persisted).unwrap();
        assert_eq!(read_final(&restored).unwrap(), text);
        assert!(
            read(
                provider,
                "final-reference",
                "conversation",
                Some(file.path()),
                None
            )
            .unwrap()
            .messages
            .is_empty()
        );
        let mut wrong = restored.clone();
        wrong.session_id = "wrong-session".into();
        assert!(read_final(&wrong).is_err());
        wrong = restored.clone();
        wrong.conversation = "wrong-conversation".into();
        assert!(read_final(&wrong).is_err());
        fs::write(
            file.path(),
            format!("{header}{}", record.replace("EXACT END", "CHANGED END")),
        )
        .unwrap();
        assert!(read_final(&restored).is_err());
        fs::write(file.path(), format!("{header}{record}{record}")).unwrap();
        // The digest at the exact offset still identifies the delivered
        // record, even when a later record reuses its provider ID.
        assert_eq!(read_final(&restored).unwrap(), text);
    }


    fn final_reference_omp_rewrite_and_missing_image_blob() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("rewrite-final", dir.path());
        fs::write(&path, &header).unwrap();
        let base = read("omp", "rewrite-final", "conversation", Some(&path), None).unwrap();
        let record = omp_message(
            Some("exact"),
            "stop",
            json!([{"type":"text","text":"Full final"}]),
        );
        fs::write(&path, format!("{header}{record}")).unwrap();
        let delivered = read(
            "omp",
            "rewrite-final",
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        let mut reference = delivered.messages[0].final_reference.clone().unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, format!("{header}{}{record}", progress_user())).unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert_eq!(read_final(&reference).unwrap(), "Full final");
        // Twice in the file, byte for byte, it still is the text delivered.
        fs::write(&path, format!("{header}{record}{record}")).unwrap();
        assert_eq!(read_final(&reference).unwrap(), "Full final");
        // Deliberately unavailable image data must not be opened by text-only
        // rereads, even when the exact final has an explicit image block.
        let with_image = omp_message(
            Some("exact"),
            "stop",
            json!([
                {"type":"text","text":"Full final"},
                {"type":"image","mimeType":"image/png","data":"blob:missing"}
            ]),
        );
        reference.digest = record_digest(&reference, with_image.as_bytes());
        fs::write(&path, format!("{header}{with_image}")).unwrap();
        assert_eq!(read_final(&reference).unwrap(), "Full final");
        fs::write(
            &path,
            format!("{}{with_image}", omp_header("wrong", dir.path())),
        )
        .unwrap();
        assert!(read_final(&reference).is_err());
    }


    fn a_kept_reference_reads_when_the_device_number_changed() {
        let kept = Kept::new();
        let next = kept.read(&kept.messages).unwrap();
        let reference = next.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(&kept_reference(reference)).unwrap(), "Done");
    }


    fn a_kept_cursor_goes_on_when_the_device_number_changed() {
        let kept = Kept::new();
        let next = kept.read(&kept_cursor(&kept.messages)).unwrap();
        assert!(!next.reset);
        assert_eq!(next.messages[0].text, "Done");
    }


    fn a_kept_progress_cursor_goes_on_when_the_device_number_changed() {
        let kept = Kept::new();
        let working = read_progress(
            "omp",
            "kept",
            "conversation",
            Some(&kept.path),
            Some(&kept_cursor(&kept.progress)),
            false,
            COMMENTARY,
        )
        .unwrap();
        assert!(!working.reset);
        assert_eq!(working.text, "\n\nWorking");
    }


    fn a_reference_reads_wherever_a_rewrite_moved_its_record() {
        let long = Rewritten::new();
        let reference = long.first.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(reference).unwrap(), "First");
        // The record gone, or another in its place, is refused.
        let whole = fs::read_to_string(&long.path).unwrap();
        fs::write(&long.path, whole.replace("First", "Other")).unwrap();
        assert_eq!(no_final(reference), NoFinal::Gone);
        let without: String = whole
            .split_inclusive('\n')
            .filter(|line| !line.contains("First"))
            .collect();
        fs::write(&long.path, without).unwrap();
        assert_eq!(no_final(reference), NoFinal::Gone);
    }


    fn why_a_final_is_not_read_says_whether_asking_again_may_help() {
        let kept = Kept::new();
        let next = kept.read(&kept.messages).unwrap();
        let reference = next.messages[0].final_reference.as_ref().unwrap();
        let whole = fs::read(&kept.path).unwrap();
        fs::remove_file(&kept.path).unwrap();
        assert_eq!(no_final(reference), NoFinal::Gone);
        fs::write(&kept.path, omp_header("another", kept._dir.path())).unwrap();
        assert_eq!(no_final(reference), NoFinal::Gone);
        fs::write(&kept.path, whole).unwrap();
        assert_eq!(read_final(reference).unwrap(), "Done");
        let mut malformed = reference.clone();
        malformed.digest.pop();
        assert_eq!(no_final(&malformed), NoFinal::Refused);
    }


    fn a_reply_delivered_in_part_never_goes_on_in_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        // The record before the reply tells its place in any file.
        let asked = [
            omp_header("parts", dir.path()),
            progress_user(),
            omp_message(
                Some("earlier"),
                "stop",
                json!([{"type":"text","text":"Earlier"}]),
            ),
        ]
        .concat();
        fs::write(&path, &asked).unwrap();
        let base = read("omp", "parts", "conversation", Some(&path), None).unwrap();
        let long = "a".repeat(MAX_TEXT_BYTES + 10);
        let reply = omp_message(Some("reply"), "stop", json!([{"type":"text","text":long}]));
        let whole = format!("{asked}{reply}");
        fs::write(&path, &whole).unwrap();
        let first =
            read("omp", "parts", "conversation", Some(&path), Some(&base.cursor)).unwrap();
        assert!(first.has_more && !first.messages.is_empty());
        let rest =
            read("omp", "parts", "conversation", Some(&path), Some(&first.cursor)).unwrap();
        assert!(!rest.reset && !rest.has_more && !rest.messages.is_empty());
        // The same bytes at the same places, in the file omp put in its place.
        let held = File::open(&path).unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, &whole).unwrap();
        fs::rename(&replacement, &path).unwrap();
        drop(held);
        let reset =
            read("omp", "parts", "conversation", Some(&path), Some(&first.cursor)).unwrap();
        assert!(reset.reset && reset.messages.is_empty());
        // Delivered whole, it is gone on after.
        let next = read("omp", "parts", "conversation", Some(&path), Some(&rest.cursor)).unwrap();
        assert!(!next.reset && next.messages.is_empty());
    }


    fn a_cursor_goes_on_wherever_a_rewrite_moved_its_place() {
        let long = Rewritten::new();
        let (mut cursor, mut texts) = (long.first.cursor.clone(), Vec::new());
        loop {
            let next =
                read("omp", "long", "conversation", Some(&long.path), Some(&cursor)).unwrap();
            assert!(!next.reset);
            texts.extend(next.messages.into_iter().map(|message| message.text));
            cursor = next.cursor;
            if !next.has_more {
                break;
            }
        }
        assert_eq!(texts, ["Second"]);
    }


    fn a_reference_never_follows_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("linked", dir.path());
        fs::write(&path, &header).unwrap();
        let base = read("omp", "linked", "conversation", Some(&path), None).unwrap();
        let reply = omp_message(Some("reply"), "stop", json!([{"type":"text","text":"Done"}]));
        fs::write(&path, format!("{header}{reply}")).unwrap();
        let next = read("omp", "linked", "conversation", Some(&path), Some(&base.cursor)).unwrap();
        let reference = next.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(reference).unwrap(), "Done");
        let elsewhere = dir.path().join("elsewhere.jsonl");
        fs::rename(&path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert_eq!(no_final(reference), NoFinal::Gone);
    }


    fn a_record_past_the_bound_never_holds_the_cursor_that_passed_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("huge", dir.path());
        fs::write(&path, &header).unwrap();
        let base = read("omp", "huge", "conversation", Some(&path), None).unwrap();
        let progress =
            read_progress("omp", "huge", "conversation", Some(&path), None, true, COMMENTARY)
                .unwrap();
        let huge = format!("{{\"pad\":\"{}\"}}\n", "a".repeat(MAX_LINE_BYTES));
        fs::write(&path, format!("{header}{huge}")).unwrap();
        let skipped =
            read("omp", "huge", "conversation", Some(&path), Some(&base.cursor)).unwrap();
        assert!(skipped.messages[0].text.contains("over 16 MiB"));
        let fresh = read("omp", "huge", "conversation", Some(&path), None).unwrap();
        let quiet = read_progress(
            "omp",
            "huge",
            "conversation",
            Some(&path),
            Some(&progress.cursor),
            false,
            COMMENTARY,
        )
        .unwrap();
        assert!(quiet.text.is_empty());
        let reply = omp_message(Some("reply"), "stop", json!([{"type":"text","text":"Done"}]));
        fs::write(&path, format!("{header}{huge}{reply}")).unwrap();
        for cursor in [&skipped.cursor, &fresh.cursor] {
            let next = read("omp", "huge", "conversation", Some(&path), Some(cursor)).unwrap();
            assert!(!next.reset);
            assert_eq!(next.messages[0].text, "Done");
        }
    }


    fn final_reference_large_transcript_and_newer_partial_append() {
        let dir = tempfile::tempdir().unwrap();
        let provider = "omp";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("large-final", dir.path());
        let padding = format!(
            "{}\n",
            json!({
                "type":"custom", "padding":"x".repeat(MAX_SCAN_BYTES as usize)
            })
        );
        write!(file, "{header}{padding}").unwrap();
        let base = read(
            provider,
            "large-final",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        let record = omp_message(
            Some("target"),
            "stop",
            json!([{"type":"text","text":"Exact full final"}]),
        );
        write!(file, "{record}").unwrap();
        let result = read(
            provider,
            "large-final",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        let reference = result.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(reference).unwrap(), "Exact full final");
        write!(file, "{{\"type\":\"unfinished").unwrap();
        assert_eq!(read_final(reference).unwrap(), "Exact full final");
        let replacement = dir.path().join("large-replacement");
        fs::write(
            &replacement,
            format!(
                "{header}{padding}{}{record}{{\"type\":\"unfinished",
                progress_user()
            ),
        )
        .unwrap();
        fs::rename(&replacement, file.path()).unwrap();
        assert_eq!(read_final(reference).unwrap(), "Exact full final");
        let changed = record.replace("Exact full", "Another");
        fs::write(file.path(), format!("{header}{padding}{changed}{changed}")).unwrap();
        assert!(read_final(reference).is_err());
    }


    fn final_reference_rejects_oversized_full_text_without_partial_reference() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("too-long", dir.path())).unwrap();
        let mut cursor = read("omp", "too-long", "conversation", Some(file.path()), None)
            .unwrap()
            .cursor;
        let text = "x".repeat(MAX_FINAL_TEXT_BYTES + 1);
        write!(
            file,
            "{}",
            omp_message(
                Some("oversized"),
                "stop",
                json!([{"type":"text","text":text}])
            )
        )
        .unwrap();
        let mut delivered = String::new();
        loop {
            let result = read(
                "omp",
                "too-long",
                "conversation",
                Some(file.path()),
                Some(&cursor),
            )
            .unwrap();
            for message in result.messages {
                if result.has_more {
                    assert!(message.final_reference.is_none());
                } else {
                    let reference = message.final_reference.as_ref().unwrap();
                    assert!(read_final(reference).is_err());
                }
                delivered.push_str(&message.text);
            }
            cursor = result.cursor;
            if !result.has_more {
                break;
            }
        }
        assert_eq!(delivered, text);
    }


    fn progress_content_selection_preserves_order_and_excludes_private_payloads() {
        let provider = "omp";
        for commentary in [false, true] {
            for reasoning in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                write!(
                    file,
                    "{}{}",
                    omp_header("selection", dir.path()),
                    progress_user()
                )
                .unwrap();
                write!(
                    file,
                    "{}",
                    omp_message(
                        None,
                        "toolUse",
                        json!([
                            {"type":"text","text":"Before"},
                            {"type":"thinking","thinking":"Consider","signature":"PRIVATE_SIGNATURE"},
                            {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                            {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                            {"type":"text","text":"After"},
                            {"type":"toolCall","arguments":{"thinking":"PRIVATE_ARGS"}}
                        ])
                    )
                )
                .unwrap();
                write!(
                    file,
                    "{}",
                    omp_tool_result(
                        "tool",
                        json!([
                            {"type":"thinking","thinking":"PRIVATE_OUTPUT"}
                        ])
                    )
                )
                .unwrap();
                let result = read_progress(
                    provider,
                    "selection",
                    "conversation",
                    Some(file.path()),
                    None,
                    true,
                    ProgressContent {
                        commentary,
                        reasoning,
                        tool_calls: false,
                        separate_responses: false,
                        edits: false,
                    },
                )
                .unwrap();
                let expected = match (commentary, reasoning) {
                    (true, true) => "\n\nBefore\n\n> Consider\n\nAfter",
                    (true, false) => "\n\nBefore\n\nAfter",
                    (false, true) => "\n\n> Consider",
                    (false, false) => "",
                };
                // Adjacent OMP text blocks retain their existing concatenation
                // when the intervening reasoning block is disabled.
                let expected = if commentary && !reasoning {
                    "\n\nBeforeAfter"
                } else {
                    expected
                };
                assert_eq!(
                    result.text, expected,
                    "{provider}: {commentary}/{reasoning}"
                );
                let enabled = read_progress(
                    provider,
                    "selection",
                    "conversation",
                    Some(file.path()),
                    Some(&result.cursor),
                    false,
                    ProgressContent::default(),
                )
                .unwrap();
                assert!(enabled.text.is_empty());
                assert_eq!(enabled.cursor, result.cursor);
            }
        }
    }


    fn progress_omp_completed_reasoning_precedes_close_without_final_text_or_strays() {
        for stop in ["stop", "length"] {
            let dir = tempfile::tempdir().unwrap();
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            write!(
                file,
                "{}{}",
                omp_header("completed", dir.path()),
                progress_user()
            )
            .unwrap();
            let base = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                None,
                false,
                ProgressContent::default(),
            )
            .unwrap();
            for rejected in ["error", "aborted"] {
                write!(
                    file,
                    "{}",
                    omp_message(
                        None,
                        rejected,
                        json!([
                            {"type":"thinking","thinking":"PRIVATE_FAILED"},
                            {"type":"text","text":"PRIVATE_FAILED"}
                        ])
                    )
                )
                .unwrap();
            }
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    stop,
                    json!([
                        {"type":"thinking","thinking":"Completed reasoning"},
                        {"type":"text","text":"Separate final"},
                        {"type":"thinking","thinking":"Last reasoning"}
                    ])
                )
            )
            .unwrap();
            write!(file, "{}", progress_comment("PRIVATE_STRAY")).unwrap();
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    stop,
                    json!([
                        {"type":"thinking","thinking":"PRIVATE_LATE_FINAL"}
                    ])
                )
            )
            .unwrap();
            let result = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                Some(&base.cursor),
                false,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(result.text, "\n\n> Completed reasoning\n\n> Last reasoning");
            assert!(decode_progress_cursor(&result.cursor).unwrap().closed);
            let recovered = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(recovered.text, result.text);
            write!(file, "{}", progress_user()).unwrap();
            write!(file, "{}", progress_comment("Next turn")).unwrap();
            let next = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                Some(&result.cursor),
                false,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(next.text, "\n\n> PRIVATE_REASONING\n\nNext turn");
            assert_ne!(next.turn_id, result.turn_id);
        }
    }


    fn progress_live_edits_carry_a_diff_and_settle_in_a_later_poll() {
        let selected = ProgressContent {
            tool_calls: true,
            edits: true,
            ..ProgressContent::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("edits", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(file, "{}", omp_message(None, "toolUse", json!([
                {"type":"toolCall","id":"e1","name":"edit","intent":"Fixing it","arguments":{"path":"src/a.rs","old_text":"let a = 1;\n","new_text":"let a = 2;\n"}},
                {"type":"toolCall","id":"b1","name":"bash","arguments":{"command":"ls"}}
            ]))).unwrap();
        let first = read_progress(
            "omp",
            "edits",
            "conversation",
            Some(file.path()),
            None,
            true,
            selected,
        )
        .unwrap();
        assert_eq!(first.edits.len(), 1);
        let edit = &first.edits[0];
        assert_eq!(edit.status, vendetta_protocol::relayed::EditStatus::Pending);
        assert_eq!(edit.files[0].path, "src/a.rs");
        assert_eq!(edit.files[0].lines, ["@", "-let a = 1;", "+let a = 2;"]);
        let mark = vendetta_protocol::relayed::EDIT_MARK;
        assert!(
            first.text.contains(&format!("{mark}{}{mark}", edit.key)),
            "{:?}",
            first.text
        );
        assert_eq!(first.text.matches(mark).count(), 4);
        // Without the opt-in no diff or mark leaves the worker.
        let plain = read_progress(
            "omp",
            "edits",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent {
                edits: false,
                ..selected
            },
        )
        .unwrap();
        assert!(plain.edits.is_empty() && !plain.text.contains(mark));
        write!(
            file,
            "{}\n{}\n",
            json!({"type":"message","message":{"role":"toolResult","toolCallId":"b1","content":[]}}),
            json!({"type":"message","message":{"role":"toolResult","toolCallId":"e1","isError":true,"content":[]}}),
        )
        .unwrap();
        let later = read_progress(
            "omp",
            "edits",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
            false,
            selected,
        )
        .unwrap();
        // Only the edit's status comes, with no files; the bash result is no edit's.
        assert_eq!(later.edits.len(), 1);
        assert_eq!(later.edits[0].key, edit.key);
        assert_eq!(later.edits[0].status, vendetta_protocol::relayed::EditStatus::Failed);
        assert!(later.edits[0].files.is_empty());
    }

    fn many_parallel_edits_all_settle_in_a_later_poll() {
        let selected = ProgressContent {
            tool_calls: true,
            edits: true,
            ..ProgressContent::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}{}", omp_header("many", dir.path()), progress_user()).unwrap();
        let calls: Vec<_> = (0..20)
            .map(|n| json!({"type":"toolCall","id":format!("e{n}"),"name":"edit",
                "arguments":{"path":format!("src/{n}.rs"),"old_text":"a\n","new_text":"b\n"}}))
            .collect();
        write!(file, "{}", omp_message(None, "toolUse", json!(calls))).unwrap();
        let first = read_progress("omp", "many", "conversation", Some(file.path()), None, true, selected).unwrap();
        assert_eq!(first.edits.len(), 20);
        for n in 0..20 {
            writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","toolCallId":format!("e{n}"),"content":[]}})).unwrap();
        }
        let later = read_progress("omp", "many", "conversation", Some(file.path()), Some(&first.cursor), false, selected).unwrap();
        assert_eq!(later.edits.len(), 20);
        assert!(later.edits.iter().all(|edit| edit.status == vendetta_protocol::relayed::EditStatus::Applied));
    }

    fn a_tool_calls_input_and_result_are_read_by_its_key() {
        let selected = ProgressContent {
            tool_calls: true,
            edits: true,
            ..ProgressContent::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}{}", omp_header("detail", dir.path()), progress_user()).unwrap();
        write!(file, "{}", omp_message(None, "toolUse", json!([
            {"type":"toolCall","id":"b1","name":"bash","intent":"Listing","arguments":{"command":"ls -la\necho done","timeout":5}},
            {"type":"toolCall","id":"r1","name":"read","arguments":{"path":"src/a.rs"}}
        ]))).unwrap();
        let first = read_progress("omp", "detail", "conversation", Some(file.path()), None, true, selected).unwrap();
        let mark = vendetta_protocol::relayed::EDIT_MARK;
        // Every call with an ID has its key after its line, edits or not.
        let keys: Vec<&str> = first.text.split(mark).skip(1).step_by(2).collect();
        assert_eq!(keys.len(), 2, "{:?}", first.text);
        let running = tool_detail("omp", "detail", Some(file.path()), keys[0]).unwrap().unwrap();
        assert_eq!(running.name, "bash");
        assert_eq!(running.status, vendetta_protocol::relayed::ToolStatus::Running);
        // The whole command, not the intent the line shows.
        assert!(running.input.starts_with("ls -la\necho done"), "{}", running.input);
        assert!(running.output.is_none());
        writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","toolCallId":"b1","content":[{"type":"text","text":"total 4\ndone\n"}]}})).unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","toolCallId":"r1","isError":true,"content":[{"type":"text","text":"missing"}]}})).unwrap();
        let ok = tool_detail("omp", "detail", Some(file.path()), keys[0]).unwrap().unwrap();
        assert_eq!(ok.status, vendetta_protocol::relayed::ToolStatus::Ok);
        assert_eq!(ok.output.as_deref(), Some("total 4\ndone"));
        let failed = tool_detail("omp", "detail", Some(file.path()), keys[1]).unwrap().unwrap();
        assert_eq!(failed.status, vendetta_protocol::relayed::ToolStatus::Failed);
        assert_eq!(failed.output.as_deref(), Some("missing"));
        assert!(tool_detail("omp", "detail", Some(file.path()), "knosuchcall").unwrap().is_none());
        assert!(tool_detail("omp", "detail", Some(file.path()), "k/bad").is_err());
    }

    fn progress_tool_calls_are_one_line_summaries_and_never_output() {
        let selected = ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: true,
            separate_responses: false,
            edits: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("tools", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(file, "{}", omp_message(None, "toolUse", json!([
                {"type":"text","text":"Checking"},
                {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test\n--locked"}},
                {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
            ]))).unwrap();
        write!(
            file,
            "{}",
            omp_tool_result("a", json!([{"type":"text","text":"PRIVATE_OUTPUT"}]))
        )
        .unwrap();
        let omp = read_progress(
            "omp",
            "tools",
            "conversation",
            Some(file.path()),
            None,
            true,
            selected,
        )
        .unwrap();
        assert_eq!(
            omp.text,
            "\n\nChecking\n\n⏺ Bash(cargo test)\n\n⏺ Read(Reading the router)"
        );
        let hidden = read_progress(
            "omp",
            "tools",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(hidden.text, "\n\nChecking", "off by default");
    }


    fn progress_marks_each_separate_response_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("separate", dir.path()),
            progress_user()
        )
        .unwrap();
        for text in ["First look", "Then a fix\n\nwith two paragraphs"] {
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    "toolUse",
                    json!([
                        {"type":"text","text":text},
                        {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls"}}
                    ])
                )
            )
            .unwrap();
        }
        let read = |separate_responses| {
            read_progress(
                "omp",
                "separate",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent {
                    separate_responses,
                    ..ProgressContent::default()
                },
            )
            .unwrap()
            .text
        };
        assert_eq!(
            read(true),
            "\n\n\u{2029}First look\n\n\u{2029}Then a fix\n\nwith two paragraphs"
        );
        assert_eq!(
            read(false),
            "\n\nFirst look\n\nThen a fix\n\nwith two paragraphs"
        );
    }


    fn separated_progress_marks_each_thinking_block_as_its_own_response() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("thinking", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(
                file,
                "{}",
                omp_message(
                    None,
                    "toolUse",
                    json!([
                        {"type":"thinking","thinking":"Weigh it\n\n> carefully\u{FDD0}","signature":"PRIVATE_SIGNATURE"},
                        {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                        {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                        {"type":"text","text":"Looking\u{FDD0} now"},
                        {"type":"thinking","thinking":"Then this"},
                        {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls \u{FDD0}x"}}
                    ])
                )
            )
            .unwrap();
        let read = |separate_responses, reasoning| {
            read_progress(
                "omp",
                "thinking",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent {
                    commentary: true,
                    reasoning,
                    tool_calls: true,
                    separate_responses,
                    edits: false,
                },
            )
            .unwrap()
            .text
        };
        assert_eq!(
            read(true, true),
            "\n\n\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n\u{2029}Looking now\n\n\u{2029}\u{FDD0}Then this\u{2029}\n\n⏺ Bash(ls x)"
        );
        assert_eq!(read(true, false), "\n\n\u{2029}Looking now\n\n⏺ Bash(ls x)");
        // Without separate responses, reasoning stays quoted as before.
        assert_eq!(
            read(false, true),
            "\n\n> Weigh it\n> \n> > carefully\n\nLooking now\n\n> Then this\n\n⏺ Bash(ls x)"
        );
        for text in [read(true, true), read(false, true)] {
            assert!(!text.contains("PRIVATE"), "{text:?}");
        }
    }


    fn progress_disabled_content_consumes_records_before_enabling() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("disabled", dir.path()),
            progress_user()
        )
        .unwrap();
        let disabled = ProgressContent {
            commentary: false,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        };
        let base = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            None,
            false,
            disabled,
        )
        .unwrap();
        write!(file, "{}", progress_comment("Skipped commentary")).unwrap();
        let consumed = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            disabled,
        )
        .unwrap();
        assert!(consumed.text.is_empty());
        assert!(
            decode_progress_cursor(&consumed.cursor).unwrap().offset
                > decode_progress_cursor(&base.cursor).unwrap().offset
        );
        write!(
            file,
            "{}",
            omp_message(
                None,
                "toolUse",
                json!([
                    {"type":"thinking","thinking":"New reasoning"},
                    {"type":"text","text":"New commentary"}
                ])
            )
        )
        .unwrap();
        let enabled = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            Some(&consumed.cursor),
            false,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(enabled.text, "\n\n> New reasoning\n\nNew commentary");
    }


    fn progress_omp_replacement_header_alone_never_proves_continuity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("header-only", dir.path());
        fs::write(&path, &header).unwrap();
        let progress = read_progress(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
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
        let finals = read("omp", "header-only", "conversation", Some(&path), None).unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{header}{}{}{}",
                progress_user(),
                progress_comment("Do not replay"),
                omp_message(
                    Some("old-final"),
                    "stop",
                    json!([{"type":"text","text":"Do not replay"}])
                ),
            ),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        let next = read_progress(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
            Some(&progress.cursor),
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
        let reply = read(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
            Some(&finals.cursor),
        )
        .unwrap();
        assert!(next.reset && next.text.is_empty());
        assert!(reply.reset && reply.messages.is_empty());
    }


    fn progress_omp_rewrite_requires_unique_consumed_record_continuity() {
        for ambiguous in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session.jsonl");
            let header = omp_header("rewrite", dir.path());
            let first = omp_message(
                Some("known-record"),
                "toolUse",
                json!([{"type":"text","text":"First update"}]),
            );
            fs::write(&path, format!("{header}{}{first}", progress_user())).unwrap();
            let progress = read_progress(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                None,
                true,
                ProgressContent {
                    commentary: true,
                    reasoning: false,
                    tool_calls: false,
                    separate_responses: false,
                    edits: false,
                },
            )
            .unwrap();
            let finals = read("omp", "rewrite", "conversation", Some(&path), None).unwrap();
            let replacement = dir.path().join("replacement");
            fs::write(
                &replacement,
                format!(
                    "{header}{{\"type\":\"custom\",\"id\":\"metadata\"}}\n{}{first}{}{}{}",
                    progress_user(),
                    if ambiguous { first.as_str() } else { "" },
                    progress_comment("Later update"),
                    omp_message(
                        Some("new-final"),
                        "stop",
                        json!([{"type":"text","text":"Separate final"}])
                    ),
                ),
            )
            .unwrap();
            fs::rename(replacement, &path).unwrap();
            let next = read_progress(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                Some(&progress.cursor),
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
            let reply = read(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                Some(&finals.cursor),
            )
            .unwrap();
            if ambiguous {
                assert!(next.reset && next.text.is_empty());
                assert!(reply.reset && reply.messages.is_empty());
            } else {
                assert!(!next.reset);
                assert_eq!(next.text, "\n\nLater update");
                assert_eq!(next.turn_id, progress.turn_id);
                assert!(!reply.reset);
                assert_eq!(
                    reply
                        .messages
                        .iter()
                        .map(|message| message.text.as_str())
                        .collect::<Vec<_>>(),
                    ["Separate final"]
                );
                let unchanged = read(
                    "omp",
                    "rewrite",
                    "conversation",
                    Some(&path),
                    Some(&reply.cursor),
                )
                .unwrap();
                assert!(unchanged.messages.is_empty());
            }
        }
    }


    fn progress_new_run_recovers_latest_commentary_from_late_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}{}{}{}{}",
            omp_header("late-progress", dir.path()),
            progress_user(),
            progress_comment("Earlier turn"),
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Earlier final"}])
            ),
            progress_user(),
            progress_comment("Current visible update"),
        )
        .unwrap();
        let baseline = read_progress(
            "omp",
            "late-progress",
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
        assert!(baseline.text.is_empty());
        let current = read_progress(
            "omp",
            "late-progress",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
                edits: false,
            },
        )
        .unwrap();
        assert_eq!(current.text, "\n\nCurrent visible update");
        write!(file, "{}", progress_comment("Next visible update")).unwrap();
        let next = read_progress(
            "omp",
            "late-progress",
            "conversation",
            Some(file.path()),
            Some(&current.cursor),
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
        assert_eq!(next.text, "\n\nNext visible update");
    }


    fn progress_continues_through_omp_tool_only_steps_without_exporting_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("tool-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "tool-progress",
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
        write!(file, "{}", progress_comment("First commentary")).unwrap();
        let first = read_progress(
            "omp",
            "tool-progress",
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
        assert_eq!(first.text, "\n\nFirst commentary");
        for (name, failed) in [("read", false), ("write", true)] {
            write!(file, "{}", omp_message(None, "toolUse", json!([
                    {"type":"thinking","thinking":"PRIVATE_REASONING"},
                    {"type":"toolCall","id":"call","name":name,"arguments":{"path":"PRIVATE_ARGUMENT"}},
                ]))).unwrap();
            writeln!(
                file,
                "{}",
                json!({"type":"message","message":{
                    "role":"toolResult","toolName":name,"toolCallId":"call","isError":failed,
                    "content":[{"type":"text","text":"PRIVATE_OUTPUT"}],
                }})
            )
            .unwrap();
        }
        let tools = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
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
        assert!(tools.text.is_empty());
        assert_eq!(tools.turn_id, first.turn_id);
        write!(file, "{}", progress_comment("Continued commentary")).unwrap();
        let continued = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&tools.cursor),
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
        assert_eq!(continued.text, "\n\nContinued commentary");
        write!(
            file,
            "{}",
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Separate final"}])
            )
        )
        .unwrap();
        let final_update = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&continued.cursor),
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
        assert!(final_update.text.is_empty());
        let decoded =
            |cursor: &str| String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).unwrap()).unwrap();
        // Mid-turn the cursor holds only the newest call's summary, as `tools` shows it.
        let mid = decoded(&tools.cursor);
        assert!(!mid.contains("PRIVATE_REASONING") && !mid.contains("PRIVATE_OUTPUT"));
        assert!(tools.tools.len() == 1 && tools.tools[0].done);
        assert!(!decoded(&final_update.cursor).contains("PRIVATE"));
    }


    fn progress_omp_exports_only_proven_commentary_and_keeps_finals_independent() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "progress",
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
        let final_base = read("omp", "progress", "conversation", Some(file.path()), None).unwrap();
        for role in ["toolResult", "developer", "bashExecution"] {
            writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"toolUse","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
        }
        for stop in ["error", "aborted", "unknown"] {
            write!(
                file,
                "{}",
                omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_STOP"}]))
            )
            .unwrap();
        }
        write!(file, "{}", progress_comment("Visible update")).unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"assistant","content":[
                {"type":"text","text":"Tool-bearing update"}, {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
            ]}})).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                "length",
                json!([
                    {"type":"text","text":"Separate final"},
                    {"type":"toolCall","arguments":{"text":"PRIVATE_FINAL_TOOL"}}
                ])
            )
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "progress",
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
        assert_eq!(result.text, "\n\nVisible update\n\nTool-bearing update");
        assert_eq!(result.turn_id, base.turn_id);
        let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(&result.cursor).unwrap()).unwrap();
        assert!(!decoded.contains("PRIVATE"));
        assert!(!decoded.contains("Visible update"));
        let finals = read(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            Some(&final_base.cursor),
        )
        .unwrap();
        assert_eq!(
            finals
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            ["Separate final"]
        );
        let again = read_progress(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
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
        assert!(again.text.is_empty());
        assert_eq!(again.cursor, result.cursor);
    }


    fn progress_baseline_does_not_replay_partial_records_and_new_partials_wait() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let historical = progress_comment("Historical partial");
        write!(
            file,
            "{}{}{}",
            omp_header("partial-progress", dir.path()),
            progress_user(),
            &historical[..historical.len() - 1]
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "partial-progress",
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
        assert!(base.text.is_empty());
        assert!(base.turn_id.is_some());
        writeln!(file).unwrap();
        let committed = read_progress(
            "omp",
            "partial-progress",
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
        assert!(committed.text.is_empty());
        let record = progress_comment("New complete commentary");
        write!(file, "{}", &record[..record.len() - 1]).unwrap();
        let pending = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            Some(&committed.cursor),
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
        assert!(pending.text.is_empty());
        assert_eq!(pending.cursor, committed.cursor);
        writeln!(file).unwrap();
        let ready = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            Some(&pending.cursor),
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
        assert_eq!(ready.text, "\n\nNew complete commentary");
    }


    fn progress_user_and_steering_boundaries_drop_previous_reply_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("turns-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "turns-progress",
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
        write!(
            file,
            "{}{}{}",
            progress_comment("Old turn"),
            progress_user(),
            progress_comment("New turn")
        )
        .unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"user","steering":true,"content":"PRIVATE_STEER"}})).unwrap();
        write!(file, "{}", progress_comment("Steered reply")).unwrap();
        let result = read_progress(
            "omp",
            "turns-progress",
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
        assert_ne!(result.turn_id, base.turn_id);
        assert_eq!(result.text, "\n\nSteered reply");
        write!(file, "{}", progress_user()).unwrap();
        let next = read_progress(
            "omp",
            "turns-progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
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
        assert_ne!(next.turn_id, result.turn_id);
        assert!(next.text.is_empty());
    }


    fn progress_replacement_truncation_and_session_change_rebaseline_without_replay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.jsonl");
        fs::write(
            &path,
            format!(
                "{}{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user(),
                progress_comment("Old historical text")
            ),
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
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
        fs::write(
            &path,
            format!(
                "{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user()
            ),
        )
        .unwrap();
        let truncated = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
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
        assert!(truncated.reset);
        assert!(truncated.text.is_empty());
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{}{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user(),
                progress_comment("Replacement history")
            ),
        )
        .unwrap();
        fs::rename(&replacement, &path).unwrap();
        let replaced = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
            Some(&truncated.cursor),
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
        assert!(replaced.reset);
        assert!(replaced.text.is_empty());
        fs::write(
            &path,
            format!(
                "{}{}{}",
                omp_header("new-session", dir.path()),
                progress_user(),
                progress_comment("New session history")
            ),
        )
        .unwrap();
        let changed = read_progress(
            "omp",
            "new-session",
            "new-conversation",
            Some(&path),
            Some(&replaced.cursor),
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
        assert!(changed.reset);
        assert!(changed.text.is_empty());
    }


    fn progress_read_errors_do_not_consume_final_messages() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("independent-progress", dir.path())).unwrap();
        let base = read(
            "omp",
            "independent-progress",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Still delivered"}])
            )
        )
        .unwrap();
        assert!(
            read_progress(
                "omp",
                "independent-progress",
                "conversation",
                Some(file.path()),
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
            .is_err()
        );
        let finals = read(
            "omp",
            "independent-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(finals.messages[0].text, "Still delivered");
    }


    fn progress_large_backlog_resets_to_recent_turn_without_replaying() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("backlog-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "backlog-progress",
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
        writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","content":"x".repeat(MAX_SCAN_BYTES as usize)}})).unwrap();
        write!(
            file,
            "{}{}",
            progress_user(),
            progress_comment("Skipped backlog")
        )
        .unwrap();
        let reset = read_progress(
            "omp",
            "backlog-progress",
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
        assert!(reset.reset);
        assert!(reset.text.is_empty());
        assert_ne!(reset.turn_id, base.turn_id);
        write!(file, "{}", progress_comment("Newest update")).unwrap();
        let newest = read_progress(
            "omp",
            "backlog-progress",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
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
        assert_eq!(newest.text, "\n\nNewest update");
        assert!(!newest.reset);
    }


    fn progress_malformed_record_cannot_hide_a_turn_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("malformed-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "malformed-progress",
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
        write!(
            file,
            "{}invalid json\n{}",
            progress_comment("Old text"),
            progress_comment("Ambiguous turn")
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "malformed-progress",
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
        assert!(result.reset);
        assert!(result.text.is_empty());
        assert!(result.turn_id.is_none());
        write!(
            file,
            "{}{}",
            progress_user(),
            progress_comment("Verified new turn")
        )
        .unwrap();
        let recovered = read_progress(
            "omp",
            "malformed-progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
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
        assert_eq!(recovered.text, "\n\nVerified new turn");
    }


    fn final_inline_image_only_advances_once_and_private_images_are_never_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("images", dir.path())).unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        let private = image_block("blob:sha256:../../PRIVATE");
        let private_text = json!({"type":"text","text":"![private](local://../private.png)"});
        for role in ["user", "developer", "bashExecution", "fileMention"] {
            writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[private.clone(), private_text.clone()]}})).unwrap();
        }
        for stop in ["toolUse", "error", "aborted"] {
            write!(
                file,
                "{}",
                omp_message(None, stop, json!([private.clone(), private_text.clone()]))
            )
            .unwrap();
        }
        writeln!(file, "{}", json!({"type":"custom","images":[private]})).unwrap();
        write!(
            file,
            "{}",
            omp_message(Some("photo"), "stop", json!([image_block(PNG)]))
        )
        .unwrap();
        let result = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].id, "photo");
        assert!(result.messages[0].text.is_empty());
        assert_eq!(
            result.messages[0].images,
            vec![MessageImage {
                mime_type: "image/png".into(),
                data: PNG.into(),
            }]
        );
        assert!(result.messages[0].image_refs.is_empty());
        assert!(read_final(result.messages[0].final_reference.as_ref().unwrap()).is_err());
        let end = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
        )
        .unwrap();
        assert_eq!(end.cursor, result.cursor);
        assert!(end.messages.is_empty());
    }


    fn a_blob_still_missing_past_its_wait_is_said_and_passed() {
        let (_dir, session, _blobs) = managed_image_session();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        let hash = format!("{:x}", Sha256::digest(b"deleted"));
        let old = chrono::Utc::now() - chrono::Duration::minutes(10);
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        write!(
            file,
            "{}",
            stamped_at(
                omp_message(
                    Some("gone"),
                    "stop",
                    json!([{"type":"text","text":"Here:"}, image_block(&format!("blob:sha256:{hash}"))])
                ),
                old
            )
        )
        .unwrap();
        let read = read("omp", "images", "conversation", Some(&session), Some(&base.cursor)).unwrap();
        assert_eq!(read.messages.len(), 1);
        assert!(read.messages[0].images.is_empty());
        assert_eq!(read.messages[0].text, "Here:\n\n_1 image not attached: could not be read._");
    }


    fn tool_images_deliver_once_without_private_text_or_final_references() {
        for use_blob in [false, true] {
            let (_dir, session, blobs) = managed_image_session();
            let mut file = OpenOptions::new().append(true).open(&session).unwrap();
            // Baseline must not resolve or replay historical tool images.
            write!(
                file,
                "{}",
                omp_tool_result("old", json!([image_block("not base64")]))
            )
            .unwrap();
            let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
            assert!(base.messages.is_empty());
            let bytes = STANDARD.decode(PNG).unwrap();
            let hash = format!("{:x}", Sha256::digest(&bytes));
            let data = if use_blob {
                format!("blob:sha256:{hash}")
            } else {
                PNG.into()
            };
            let record = stamped(omp_tool_result(
                "preview",
                json!([
                    {"type":"text","text":"PRIVATE ![secret](local://../secret.png)"},
                    {"type":"toolCall","arguments":{"path":"/private.png","image":image_block("invalid")}},
                    {"type":"result","content":[image_block("invalid")]},
                    image_block(&data)
                ]),
            ));
            let offset = file.metadata().unwrap().len();
            file.write_all(&record.as_bytes()[..record.len() - 1])
                .unwrap();
            let incomplete = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&base.cursor),
            )
            .unwrap();
            assert!(incomplete.messages.is_empty());
            assert_eq!(incomplete.cursor, base.cursor);
            file.write_all(b"\n").unwrap();
            if use_blob {
                // Missing blobs fail atomically; the same cursor can retry once
                // the exact content-addressed blob becomes available.
                assert!(
                    read(
                        "omp",
                        "images",
                        "conversation",
                        Some(&session),
                        Some(&base.cursor)
                    )
                    .is_err()
                );
                fs::write(blobs.join(&hash), &bytes).unwrap();
            }
            let result = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&base.cursor),
            )
            .unwrap();
            assert_eq!(result.messages.len(), 1);
            let message = &result.messages[0];
            assert_eq!(message.id, "preview");
            assert!(message.text.is_empty());
            assert!(message.image_refs.is_empty());
            assert!(message.final_reference.is_none());
            assert_eq!(
                message.images,
                vec![MessageImage {
                    mime_type: "image/png".into(),
                    data: PNG.into()
                }]
            );
            let end = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&result.cursor),
            )
            .unwrap();
            assert_eq!(end.cursor, result.cursor);
            assert!(end.messages.is_empty());

            // Even a correctly bound, digest-valid reference cannot authorize
            // speaking the private text of a tool result.
            let mut reference = FinalReference {
                provider: "omp".into(),
                session_id: "images".into(),
                conversation: "conversation".into(),
                path: session.clone(),
                record_id: "preview".into(),
                digest: String::new(),
                offset,
                sandbox: None,
                peer: None,
                worker: None,
            };
            reference.digest = record_digest(&reference, record.as_bytes());
            assert!(read_final(&reference).is_err());
        }
    }


    fn image_attaches_only_to_last_text_fragment_and_reset_never_replays_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("images", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        let text = format!(
            "```markdown\n{}\n![example](/private/image.png)\n```\n![real](local://later.png)",
            "界".repeat(MAX_TEXT_BYTES / 3 + 19)
        );
        let record = omp_message(
            Some("reply"),
            "length",
            json!([
                {"type":"text","text":text}, image_block(PNG)
            ]),
        );
        write!(file, "{record}").unwrap();
        let first = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.messages[0].images.is_empty());
        assert!(first.messages[0].image_refs.is_empty());
        let second = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            format!("{}{}", first.messages[0].text, second.messages[0].text),
            text
        );
        assert_ne!(first.messages[0].id, second.messages[0].id);
        assert_eq!(second.messages[0].images[0].data, PNG);
        assert_eq!(second.messages[0].image_refs, ["local://later.png"]);
        let retry = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(retry.messages, second.messages);
        let end = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&second.cursor),
        )
        .unwrap();
        assert!(end.messages.is_empty());
        let changed = omp_message(
            Some("new"),
            "stop",
            json!([
                {"type":"text","text":"![replacement](local://replacement.png)"}, image_block(PNG)
            ]),
        );
        fs::write(file.path(), format!("{header}{changed}")).unwrap();
        let reset = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
        let after = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
        )
        .unwrap();
        assert!(after.messages.is_empty());
    }


    fn managed_blob_and_sdk_display_hardlink_resolve_to_inline_bytes() {
        let (_dir, session, blobs) = managed_image_session();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        fs::write(blobs.join(&hash), bytes).unwrap();
        fs::hard_link(blobs.join(&hash), blobs.join(format!("{hash}.png"))).unwrap();
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("blob"),
                "stop",
                json!([image_block(&format!("blob:sha256:{hash}"))])
            )
        )
        .unwrap();
        let result = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages[0].images[0].data, PNG);
        assert!(
            read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&result.cursor)
            )
            .unwrap()
            .messages
            .is_empty()
        );
        fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
        let single = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(single.messages, result.messages);
    }


    fn unsafe_or_corrupt_blobs_fail_without_falling_back_to_other_paths() {
        use std::os::unix::fs::symlink;
        let (dir, _session, blobs) = managed_image_session();
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let path = blobs.join(&hash);
        fs::write(&path, b"corrupt").unwrap();
        assert!(vendetta_harness_omp::read_blob(&blobs, &hash, "png").is_err());
        fs::write(&path, &bytes).unwrap();
        fs::hard_link(&path, blobs.join("unknown")).unwrap();
        assert!(vendetta_harness_omp::read_blob(&blobs, &hash, "png").is_err());
        fs::hard_link(&path, blobs.join(format!("{hash}.png"))).unwrap();
        assert!(vendetta_harness_omp::read_blob(&blobs, &hash, "png").is_err());
        fs::remove_file(blobs.join("unknown")).unwrap();
        assert!(vendetta_harness_omp::read_blob(&blobs, &hash, "webp").is_err());
        fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
        let saved = blobs.join("saved");
        fs::rename(&path, &saved).unwrap();
        symlink(&saved, &path).unwrap();
        assert!(vendetta_harness_omp::read_blob(&blobs, &hash, "png").is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(&saved, &path).unwrap();
        let alias = dir.path().join("alias");
        symlink(&blobs, &alias).unwrap();
        assert!(vendetta_harness_omp::read_blob(&alias, &hash, "png").is_err());
        let reference = image_block(&format!("blob:sha256:{hash}"));
        assert!(vendetta_harness_omp::read_image(&reference, None).is_err());
        assert!(vendetta_harness_omp::read_image(&image_block("blob:sha256:../../outside"), Some(&blobs)).is_err());
    }


    // A reply's images that cannot be read, or past ten, are left out and said: the reply,
    // and every one after it, still reaches the owner.
    fn invalid_images_are_left_out_and_said_and_the_cursor_passes_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("images", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        let unreadable = "_1 image not attached: could not be read._";
        for (content, kept, said) in [
            (json!([{"type":"image","mimeType":"image/gif","data":PNG}]), 0, unreadable),
            (json!([image_block("not base64!")]), 0, unreadable),
            (json!([image_block("")]), 0, unreadable),
            (
                json!(vec![image_block(PNG); MAX_IMAGES + 1]),
                MAX_IMAGES,
                "_1 image not attached: a reply attaches at most ten._",
            ),
            (
                json!([image_block(&STANDARD.encode(vec![0; MAX_IMAGE_BYTES + 1]))]),
                0,
                unreadable,
            ),
        ] {
            for record in [
                omp_message(None, "stop", content.clone()),
                omp_tool_result("invalid-tool-image", content),
            ] {
                fs::write(file.path(), format!("{header}{record}")).unwrap();
                let read = read(
                    "omp",
                    "images",
                    "conversation",
                    Some(file.path()),
                    Some(&base.cursor),
                )
                .unwrap();
                assert_eq!(read.messages.len(), 1);
                assert_eq!(read.messages[0].images.len(), kept);
                assert_eq!(read.messages[0].text, said);
            }
        }
        fs::write(
            file.path(),
            format!(
                "{header}{}",
                omp_message(Some("fixed"), "stop", json!([image_block(PNG)]))
            ),
        )
        .unwrap();
        let recovered = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(recovered.messages[0].id, "fixed");
        assert_eq!(recovered.messages[0].images[0].data, PNG);
    }


    fn blob_batches_bound_total_payload_and_resume_at_next_whole_message() {
        let (_dir, session, blobs) = managed_image_session();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        let bytes = vec![0; MAX_IMAGE_BYTES];
        let hash = format!("{:x}", Sha256::digest(&bytes));
        fs::write(blobs.join(&hash), &bytes).unwrap();
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        for index in 0..=MAX_IMAGES {
            write!(
                file,
                "{}",
                omp_message(
                    Some(&format!("photo-{index}")),
                    "stop",
                    json!([image_block(&format!("blob:sha256:{hash}"))])
                )
            )
            .unwrap();
        }
        let first = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        let total: usize = first
            .messages
            .iter()
            .flat_map(|message| &message.images)
            .map(|image| image.data.len())
            .sum();
        assert_eq!(total, MAX_BATCH_IMAGE_BYTES);
        assert!(first.has_more);
        let second = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 1);
        assert_eq!(second.messages[0].id, format!("photo-{MAX_IMAGES}"));
        assert_eq!(
            STANDARD.decode(&second.messages[0].images[0].data).unwrap(),
            bytes
        );
        assert!(!second.has_more);
    }


    fn partial_json_waits_for_a_complete_newline() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("omp-partial", dir.path())).unwrap();
        let baseline = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{{\"type\":\"message\",\"message\":").unwrap();
        let pending = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert!(pending.messages.is_empty());
        assert_eq!(pending.cursor, baseline.cursor);
        assert!(!pending.has_more);
        writeln!(file, "{{\"role\":\"assistant\",\"stopReason\":\"stop\",\"content\":[{{\"type\":\"text\",\"text\":\"done\"}}]}}}}").unwrap();
        let complete = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            Some(&pending.cursor),
        )
        .unwrap();
        assert_eq!(complete.messages[0].text, "done");
    }


    fn wrong_header_and_cursor_conversation_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(file.path(), omp_header("exact", dir.path())).unwrap();
        assert!(read("omp", "different", "conversation", Some(file.path()), None).is_err());
        let baseline = read("omp", "exact", "conversation", Some(file.path()), None).unwrap();
        assert!(
            read(
                "omp",
                "exact",
                "other-conversation",
                Some(file.path()),
                Some(&baseline.cursor)
            )
            .is_err()
        );
        let other = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(other.path(), omp_header("other-session", dir.path())).unwrap();
        assert!(
            read(
                "omp",
                "other-session",
                "conversation",
                Some(other.path()),
                Some(&baseline.cursor)
            )
            .is_err()
        );
    }


    fn filters_non_final_and_private_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut omp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(omp, "{}", omp_header("omp-filter", dir.path())).unwrap();
        let base = read("omp", "omp-filter", "conversation", Some(omp.path()), None).unwrap();
        write!(
            omp,
            "{}",
            omp_message(
                Some("tool"),
                "toolUse",
                json!([{"type":"text","text":"no"}])
            )
        )
        .unwrap();
        for stop in ["error", "aborted"] {
            write!(
                omp,
                "{}",
                omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_FAILED"}]))
            )
            .unwrap();
        }
        for role in ["user", "toolResult"] {
            writeln!(omp, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
        }
        write!(
            omp,
            "{}",
            omp_message(
                Some("thinking"),
                "stop",
                json!([{"type":"thinking","thinking":"no"}])
            )
        )
        .unwrap();
        write!(omp, "{}", omp_message(Some("final"), "length", json!([{"type":"thinking","thinking":"no"},{"type":"text","text":"    yes\n"},{"type":"toolCall","name":"no"}]))).unwrap();
        let result = read(
            "omp",
            "omp-filter",
            "conversation",
            Some(omp.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].id, "final");
        assert_eq!(result.messages[0].text, "    yes\n");
        assert!(result.messages[0].images.is_empty());
        assert!(result.messages[0].image_refs.is_empty());
    }


    fn oversized_provider_ids_use_bounded_stable_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
        let provider = "omp";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let (header, message) = (
            omp_header("ids", dir.path()),
            omp_message(
                Some(&oversized_id),
                "stop",
                json!([{"type":"text","text":"visible"}]),
            ),
        );
        write!(file, "{header}").unwrap();
        let baseline = read(provider, "ids", "conversation", Some(file.path()), None).unwrap();
        write!(file, "{message}").unwrap();
        let delta = read(
            provider,
            "ids",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert_eq!(delta.messages[0].text, "visible");
        assert!(delta.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
        let replay = read(
            provider,
            "ids",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert_eq!(delta.messages, replay.messages);
    }


    fn bounded_continuation_advances_without_replaying_messages() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("omp-bounded", dir.path())).unwrap();
        let mut cursor = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap()
        .cursor;
        for index in 0..(MAX_MESSAGES + 2) {
            write!(
                file,
                "{}",
                omp_message(
                    Some(&format!("m{index}")),
                    "stop",
                    json!([{ "type":"text", "text":format!("reply-{index}") }])
                )
            )
            .unwrap();
        }
        let first = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(first.messages.len(), MAX_MESSAGES);
        assert!(first.has_more);
        cursor = first.cursor;
        let second = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 2);
        assert_eq!(second.messages[0].text, format!("reply-{MAX_MESSAGES}"));
        assert_eq!(
            second.messages[1].text,
            format!("reply-{}", MAX_MESSAGES + 1)
        );
        assert!(!second.has_more);
    }


    fn truncation_resets_to_current_complete_end_without_replay() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("omp-reset", dir.path());
        write!(file, "{}", header).unwrap();
        let baseline = read("omp", "omp-reset", "conversation", Some(file.path()), None).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("old"),
                "stop",
                json!([{ "type":"text", "text":"old" }])
            )
        )
        .unwrap();
        let old = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        file.as_file_mut().set_len(header.len() as u64).unwrap();
        let reset = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&old.cursor),
        )
        .unwrap();
        assert!(reset.reset);
        assert!(reset.messages.is_empty());
        file.seek(SeekFrom::End(0)).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("new"),
                "stop",
                json!([{ "type":"text", "text":"new" }])
            )
        )
        .unwrap();
        let fresh = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
        )
        .unwrap();
        assert_eq!(fresh.messages[0].id, "new");
    }


    fn long_unicode_replies_paginate_losslessly_with_stable_distinct_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("long", dir.path())).unwrap();
        let base = read("omp", "long", "conversation", Some(file.path()), None).unwrap();
        let text = "界".repeat(MAX_TEXT_BYTES / 3 + 19);
        let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
        write!(
            file,
            "{}",
            omp_message(
                Some(&oversized_id),
                "stop",
                json!([{"type":"text","text":text}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        assert!(first.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
        assert!(first.messages[0].text.len() <= MAX_TEXT_BYTES);
        let replay = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(first.messages, replay.messages);
        let second = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(!second.has_more);
        assert_ne!(first.messages[0].id, second.messages[0].id);
        assert_eq!(
            format!("{}{}", first.messages[0].text, second.messages[0].text),
            text
        );
        let end = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&second.cursor),
        )
        .unwrap();
        assert!(end.messages.is_empty());
        assert_eq!(end.cursor, second.cursor);
    }


    fn a_record_larger_than_scan_budget_does_not_stall_following_replies() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("large", dir.path())).unwrap();
        let base = read("omp", "large", "conversation", Some(file.path()), None).unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"x".repeat(MAX_SCAN_BYTES as usize)}]}})).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("after"),
                "stop",
                json!([{"type":"text","text":"visible"}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "large",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.messages.is_empty());
        assert!(first.has_more);
        let second = read(
            "omp",
            "large",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 1);
        assert_eq!(second.messages[0].id, "after");
        assert_eq!(second.messages[0].text, "visible");
        assert!(second.messages[0].images.is_empty());
        assert!(second.messages[0].image_refs.is_empty());
        assert!(!second.has_more);
    }


    fn oversized_cursors_fail_and_an_unfinished_oversized_record_waits_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("bounds", dir.path())).unwrap();
        let base = read("omp", "bounds", "conversation", Some(file.path()), None).unwrap();
        assert!(
            read(
                "omp",
                "bounds",
                "conversation",
                Some(file.path()),
                Some(&"x".repeat(MAX_CURSOR_BYTES + 1))
            )
            .is_err()
        );
        assert!(
            read(
                "omp",
                "bounds",
                "conversation",
                Some(file.path()),
                Some("invalid")
            )
            .is_err()
        );
        // Past the record bound and not yet ended, it waits where it starts; once
        // ended it is skipped and said (the reader's own tests).
        file.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]).unwrap();
        let waiting = read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(waiting.messages.is_empty());
        assert_eq!(
            decode_cursor(&waiting.cursor).unwrap().offset,
            decode_cursor(&base.cursor).unwrap().offset
        );
        file.as_file_mut()
            .set_len(decode_cursor(&base.cursor).unwrap().offset)
            .unwrap();
        file.seek(SeekFrom::End(0)).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("recovered"),
                "stop",
                json!([{"type":"text","text":"visible"}])
            )
        )
        .unwrap();
        let recovered = read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(recovered.messages[0].text, "visible");
    }


    fn replacement_and_in_place_rewrite_reset_without_replaying_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("exact.jsonl");
        let header = omp_header("reset", dir.path());
        let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
        std::fs::write(&path, format!("{header}{old}")).unwrap();
        let base = read("omp", "reset", "conversation", Some(&path), None).unwrap();
        let new = omp_message(Some("new"), "stop", json!([{"type":"text","text":"new"}]));
        std::fs::write(&path, format!("{header}{new}")).unwrap();
        let rewritten = read(
            "omp",
            "reset",
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(rewritten.reset && rewritten.messages.is_empty());
        let replacement = dir.path().join("replacement.jsonl");
        std::fs::write(&replacement, format!("{header}{old}")).unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let replaced = read(
            "omp",
            "reset",
            "conversation",
            Some(&path),
            Some(&rewritten.cursor),
        )
        .unwrap();
        assert!(replaced.reset && replaced.messages.is_empty());
        std::fs::remove_file(&path).unwrap();
        assert!(
            read(
                "omp",
                "reset",
                "conversation",
                Some(&path),
                Some(&replaced.cursor)
            )
            .is_err()
        );
    }


    fn rewriting_pending_long_reply_never_joins_unrelated_fragments() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("parts", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "parts", "conversation", Some(file.path()), None).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("reply"),
                "stop",
                json!([{"type":"text","text":"a".repeat(MAX_TEXT_BYTES + 10)}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "parts",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        let changed = omp_message(
            Some("reply"),
            "stop",
            json!([{"type":"text","text":"b".repeat(MAX_TEXT_BYTES + 10)}]),
        );
        std::fs::write(file.path(), format!("{header}{changed}")).unwrap();
        let reset = read(
            "omp",
            "parts",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
    }


    fn baseline_skips_old_replies_but_retains_an_incomplete_final_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
        let pending = omp_message(None, "stop", json!([{"type":"text","text":"pending"}]));
        write!(
            file,
            "{}{old}{}",
            omp_header("baseline", dir.path()),
            pending.trim_end()
        )
        .unwrap();
        let base = read("omp", "baseline", "conversation", Some(file.path()), None).unwrap();
        assert!(base.messages.is_empty());
        writeln!(file).unwrap();
        let completed = read(
            "omp",
            "baseline",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(completed.messages.len(), 1);
        assert_eq!(completed.messages[0].text, "pending");
        let replay = read(
            "omp",
            "baseline",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(replay.messages[0].id, completed.messages[0].id);
    }

}
