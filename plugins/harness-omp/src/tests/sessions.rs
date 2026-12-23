//! An omp transcript's session header, what names its conversation and
//! working directory, and where its history shows a turn interrupted, failed or answered
//! with an image alone.

use crate::Omp;
use std::fs::{self, File};

#[test]
fn session_header_requires_a_complete_record_on_the_opened_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.jsonl");
    let exact = serde_json::json!({"type":"session","id":"exact","cwd":dir.path()});
    fs::write(&path, exact.to_string()).unwrap();
    assert!(vendetta_harness::session_metadata(&Omp, &path, "exact").is_none());
    fs::write(&path, format!("{exact}\n")).unwrap();
    let mut opened = File::open(&path).unwrap();
    let replacement = dir.path().join("replacement.jsonl");
    fs::write(
        &replacement,
        format!(
            "{}\n",
            serde_json::json!({"type":"session","id":"other","cwd":dir.path()})
        ),
    )
    .unwrap();
    fs::rename(replacement, &path).unwrap();
    assert_eq!(
        vendetta_harness::session_metadata_file(&Omp, &mut opened, "exact"),
        Some(("exact".into(), dir.path().to_string_lossy().into_owned()))
    );
    assert!(vendetta_harness::session_metadata(&Omp, &path, "exact").is_none());
}

#[test]
fn an_interrupted_turn_is_marked_where_hidden_input_is_asked_for() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stopped.jsonl");
    let records = [
        json!({"type":"session","id":"stopped","cwd":dir.path()}),
        json!({"type":"message","id":"a","message":{"role":"user",
            "content":[{"type":"text","text":"Fix it"}]}}),
        json!({"type":"message","id":"b","message":{"role":"assistant","content":[],
            "stopReason":"aborted","errorMessage":"Operation aborted"}}),
    ];
    let text: String = records.iter().map(|record| format!("{record}\n")).collect();
    fs::write(&path, text).unwrap();
    let harness = vendetta_harness::testing::harness(&Omp);
    let shown = |hidden| {
        let content = vendetta_harness::wire::HistoryContent {
            responses: false,
            reasoning: false,
            hidden,
        };
        vendetta_harness::testing::history_of(harness, "stopped", Some(&path), 10, content)
            .unwrap()
            .unwrap()
            .iter()
            .map(|entry| (entry.text.clone(), entry.interrupted))
            .collect::<Vec<_>>()
    };
    let prompt = ("Fix it".to_owned(), false);
    assert_eq!(shown(false), std::slice::from_ref(&prompt));
    assert_eq!(shown(true), [prompt, (String::new(), true)]);
}

/// What the history of a session with `records` shows: with `hidden`, each entry's text, whether
/// it is an error, and whether it names a reply's record.
fn shown(records: &[serde_json::Value], hidden: bool) -> Vec<(String, bool, bool)> {
    let entries = entries(records, hidden, None).into_iter();
    entries
        .map(|entry| (entry.text, entry.error, entry.record.is_some()))
        .collect()
}

/// The history of an agent whose process started then.
fn entries(
    records: &[serde_json::Value],
    hidden: bool,
    started_ms: Option<i64>,
) -> Vec<vendetta_harness::wire::HistoryEntry> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shown.jsonl");
    let header = serde_json::json!({"type":"session","id":"shown","cwd":dir.path()});
    let lines = std::iter::once(&header).chain(records);
    let text: String = lines.map(|record| format!("{record}\n")).collect();
    fs::write(&path, text).unwrap();
    let content = vendetta_harness::wire::HistoryContent {
        responses: false,
        reasoning: false,
        hidden,
    };
    let harness = vendetta_harness::testing::harness(&Omp);
    vendetta_harness::testing::history_since(harness, "shown", Some(&path), 10, content, started_ms)
        .unwrap()
        .unwrap()
}

#[test]
fn a_failed_turn_is_marked_where_hidden_input_is_asked_for_unless_the_agent_works_on() {
    use serde_json::json;
    let prompt = json!({"type":"message","id":"a","message":{"role":"user",
        "content":[{"type":"text","text":"Fix it"}]}});
    let failed = json!({"type":"message","id":"b","message":{"role":"assistant","content":[],
        "stopReason":"error","errorMessage":"PRIVATE_LIMIT"}});
    let answer = json!({"type":"message","id":"c","message":{"role":"assistant",
        "content":[{"type":"text","text":"Fixed"}],"stopReason":"stop"}});
    let asked = ("Fix it".to_owned(), false, false);
    let turn = [prompt, failed, answer];
    assert_eq!(shown(&turn[..2], false), std::slice::from_ref(&asked));
    let error = (String::new(), true, false);
    assert_eq!(shown(&turn[..2], true), [asked.clone(), error]);
    assert_eq!(
        shown(&turn, true),
        [asked, ("Fixed".to_owned(), false, true)]
    );
}

#[test]
fn an_answer_of_images_alone_is_shown_where_hidden_input_is_asked_for() {
    use serde_json::json;
    let turn = [
        json!({"type":"message","id":"a","message":{"role":"user",
            "content":[{"type":"text","text":"Draw it"}]}}),
        json!({"type":"message","id":"b","message":{"role":"assistant","stopReason":"stop",
            "content":[{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}]}}),
    ];
    let asked = ("Draw it".to_owned(), false, false);
    assert_eq!(shown(&turn, false), std::slice::from_ref(&asked));
    assert_eq!(shown(&turn, true), [asked, (String::new(), false, true)]);
}

#[test]
fn what_opens_a_turn_without_a_prompt_is_hidden_input_and_what_joins_one_is_not() {
    use serde_json::{Value, json};
    let message = |role: &str, stop: &str, text: &str| {
        json!({"type":"message","id":text,"message":{"role":role,"stopReason":stop,
            "content":[{"type":"text","text":text}]}})
    };
    let custom = |kind: &str, details: Value| json!({"type":"custom_message","customType":kind,"content":"PRIVATE","details":details});
    let prompt = message("user", "", "Do it");
    let done = |text: &str| message("assistant", "stop", text);
    let started = json!({"type":"message","id":"r","message":{"role":"toolResult",
        "toolCallId":"c","content":[],"details":{"async":{"jobId":"own"}}}});
    let step = json!({"type":"message","id":"c","message":{"role":"assistant","stopReason":"toolUse",
        "content":[{"type":"toolCall","id":"c","name":"bash","arguments":{}}]}});
    let jobs = |ids: &[&str]| {
        let jobs: Vec<_> = ids.iter().map(|id| json!({"jobId": id})).collect();
        custom("async-result", json!({"jobs": jobs}))
    };
    let mail = custom("irc:incoming", json!({}));
    let failed = json!({"type":"message","id":"e","message":{"role":"assistant","content":[],
        "stopReason":"error"}});
    let texts = |records: &[Value]| {
        let shown = shown(records, true).into_iter();
        shown.map(|(text, ..)| text).collect::<Vec<_>>()
    };
    // Taken in at work.
    let joined = [
        prompt.clone(),
        step.clone(),
        mail.clone(),
        jobs(&["other"]),
        done("Done"),
    ];
    assert_eq!(texts(&joined), ["Do it", "Done"]);
    let before_work = [prompt.clone(), jobs(&["other"]), mail.clone(), done("Done")];
    assert_eq!(texts(&before_work), ["Do it", "Done"]);
    // The turn's own job, and a stop handler's block, go on with it.
    let own = [
        prompt.clone(),
        step.clone(),
        started.clone(),
        done("Started"),
        jobs(&["own"]),
        done("Done"),
        custom("session-stop-continuation", json!({})),
        done("Whole"),
    ];
    assert_eq!(texts(&own), ["Do it", "Started", "Done", "Whole"]);
    // Others open one of their own, but not the context of a prompt.
    for opens in [
        jobs(&["own", "other"]),
        jobs(&["other"]),
        mail.clone(),
        custom("skill-prompt", json!({})),
        custom("goal-continuation", json!({})),
    ] {
        let turn = [
            prompt.clone(),
            step.clone(),
            started.clone(),
            done("Done"),
            opens.clone(),
            done("PRIVATE"),
        ];
        assert_eq!(texts(&turn), ["Do it", "Done", "", "PRIVATE"], "{opens}");
        // After a failed turn too, whose mark stays.
        let turn = [
            prompt.clone(),
            failed.clone(),
            opens.clone(),
            step.clone(),
            done("PRIVATE"),
        ];
        assert_eq!(texts(&turn), ["Do it", "", "", "PRIVATE"], "{opens}");
        // And once its process ended at work: another goes on with nothing by itself.
        let turn = [
            prompt.clone(),
            step.clone(),
            started.clone(),
            json!({"type":"custom","customType":"session_exit","data":{}}),
            opens.clone(),
            done("PRIVATE"),
        ];
        assert_eq!(texts(&turn), ["Do it", "", "PRIVATE"], "{opens}");
    }
    let context = [
        done("Done"),
        custom("image-attachment", json!({})),
        prompt,
        done("Seen"),
    ];
    assert_eq!(texts(&context), ["Done", "Do it", "Seen"]);
}

#[test]
fn what_a_process_was_at_is_over_once_it_ended() {
    use serde_json::{Value, json};
    let at = |second: u32, mut record: Value| {
        record["timestamp"] = json!(format!("2026-12-14T14:00:{second:02}Z"));
        record
    };
    let prompt = json!({"type":"message","id":"p","message":{"role":"user",
        "content":[{"type":"text","text":"Do it"}]}});
    let step = json!({"type":"message","id":"c","message":{"role":"assistant","stopReason":"toolUse",
        "content":[{"type":"toolCall","id":"c","name":"bash","arguments":{}}]}});
    let mail = json!({"type":"custom_message","customType":"irc:incoming","content":"PRIVATE"});
    let done = json!({"type":"message","id":"d","message":{"role":"assistant","stopReason":"stop",
        "content":[{"type":"text","text":"Done"}]}});
    // Killed: only the next process's start tells.
    let killed = [
        at(1, prompt.clone()),
        at(2, step.clone()),
        at(20, mail),
        at(21, done),
    ];
    let texts = |started_ms: Option<i64>| {
        let shown = entries(&killed, true, started_ms).into_iter();
        shown.map(|entry| entry.text).collect::<Vec<_>>()
    };
    let start = chrono::DateTime::parse_from_rfc3339("2026-12-14T14:00:00Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(texts(Some(start)), ["Do it", "Done"]);
    assert_eq!(texts(Some(start + 10_000)), ["Do it", "", "Done"]);
    // Told to end, omp stops its work itself; after another prompt the owner does.
    let exit = json!({"type":"custom","customType":"session_exit","data":{}});
    let result = json!({"type":"message","id":"r","message":{"role":"toolResult",
        "toolCallId":"c","content":[]}});
    let aborted = json!({"type":"message","id":"a","message":{"role":"assistant","content":[],
        "stopReason":"aborted"}});
    let marks = |records: &[Value]| {
        let last = entries(records, true, None).pop().unwrap();
        (last.interrupted, last.error)
    };
    let ended = [
        prompt.clone(),
        step.clone(),
        exit.clone(),
        result,
        aborted.clone(),
    ];
    assert_eq!(marks(&ended), (false, true));
    let stopped = [prompt.clone(), exit, prompt, step, aborted];
    assert_eq!(marks(&stopped), (true, false));
}

/// The prompts of a history that came before the agent was done with the one before.
fn joined(records: &[serde_json::Value], started_ms: Option<i64>) -> Vec<String> {
    let entries = entries(records, true, started_ms).into_iter();
    let joined = entries.filter(|entry| entry.joined);
    joined.map(|entry| entry.text).collect()
}

#[test]
fn a_prompt_given_before_the_last_ones_reply_joins_its_turn() {
    use serde_json::json;
    let prompt = |text: &str| {
        json!({"type":"message","id":text,"timestamp":"2026-12-14T14:00:01Z",
            "message":{"role":"user","content":[{"type":"text","text":text}]}})
    };
    let reply = |stop: &str| {
        json!({"type":"message","id":"r","timestamp":"2026-12-14T14:00:01Z",
            "message":{"role":"assistant","stopReason":stop,"content":[]}})
    };
    let step = json!({"type":"message","id":"c","message":{"role":"assistant","stopReason":"toolUse",
        "content":[{"type":"toolCall","id":"c","name":"bash","arguments":{}}]}});
    let exit = json!({"type":"custom","customType":"session_exit","data":{}});
    assert_eq!(
        joined(
            &[prompt("one"), prompt("two"), reply("stop"), prompt("three")],
            None
        ),
        ["two"]
    );
    assert_eq!(
        joined(&[prompt("one"), step.clone(), prompt("two")], None),
        ["two"]
    );
    for over in [reply("stop"), reply("error"), reply("aborted"), exit] {
        let turn = [prompt("one"), step.clone(), over.clone(), prompt("two")];
        assert!(joined(&turn, None).is_empty(), "{over}");
    }
    let mut again = prompt("two");
    again["timestamp"] = json!("2026-12-14T14:00:09Z");
    let start = chrono::DateTime::parse_from_rfc3339("2026-12-14T14:00:05Z")
        .unwrap()
        .timestamp_millis();
    assert!(joined(&[prompt("one"), step, again], Some(start)).is_empty());
}

#[test]
fn a_prompt_after_what_the_agent_goes_on_with_joins_it_and_one_after_context_does_not() {
    use serde_json::{Value, json};
    let prompt = |text: &str| {
        json!({"type":"message","id":text,"message":{"role":"user",
            "content":[{"type":"text","text":text}]}})
    };
    let step = json!({"type":"message","id":"c","message":{"role":"assistant","stopReason":"toolUse",
        "content":[{"type":"toolCall","id":"c","name":"bash","arguments":{}}]}});
    let started = json!({"type":"message","id":"r","message":{"role":"toolResult",
        "toolCallId":"c","content":[],"details":{"async":{"jobId":"own"}}}});
    let done = json!({"type":"message","id":"d","message":{"role":"assistant","stopReason":"stop",
        "content":[{"type":"text","text":"Done"}]}});
    let custom = |kind: &str, details: Value| json!({"type":"custom_message","customType":kind,"content":"PRIVATE","details":details});
    let own = || custom("async-result", json!({"jobs":[{"jobId":"own"}]}));
    let turn = |then: &[Value]| {
        let turn = [prompt("one"), step.clone(), started.clone(), done.clone()];
        [&turn[..], then].concat()
    };
    for goes_on in [
        own(),
        custom("async-result", json!({"jobs":[{"jobId":"other"}]})),
        custom("session-stop-continuation", json!({})),
        custom("irc:incoming", json!({})),
        custom("of-an-extension", json!({})),
    ] {
        let next = [goes_on.clone(), prompt("two")];
        assert_eq!(joined(&turn(&next), None), ["two"], "{goes_on}");
        // Done with it.
        let next = [goes_on.clone(), done.clone(), prompt("two")];
        assert!(joined(&turn(&next), None).is_empty(), "{goes_on}");
        // Its process ended before that.
        let exit = json!({"type":"custom","customType":"session_exit","data":{}});
        let next = [goes_on.clone(), exit, prompt("two")];
        assert!(joined(&turn(&next), None).is_empty(), "{goes_on}");
    }
    for context in ["image-attachment", "goal-mode-context", "xdev-mount-notice"] {
        let context = custom(context, json!({}));
        let next = [context.clone(), prompt("two")];
        assert!(joined(&turn(&next), None).is_empty(), "{context}");
        // Beside the turn's own job it opens no other turn.
        for next in [[context.clone(), own()], [own(), context.clone()]] {
            let records = turn(&[&next[..], std::slice::from_ref(&done)].concat());
            let shown = entries(&records, true, None).into_iter();
            let shown: Vec<_> = shown.map(|entry| entry.text).collect();
            assert_eq!(shown, ["one", "Done", "Done"], "{context}");
        }
    }
}
