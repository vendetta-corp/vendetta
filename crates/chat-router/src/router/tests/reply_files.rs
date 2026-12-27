//! A final reply's linked documents on a chat service: sent as files after
//! its text; its videos stay links there.
use super::*;

#[test]
fn a_reply_sends_its_linked_documents_after_its_text() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("Intro-Meeting-Plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let fake = directory.path().join("page.pdf");
    fs::write(&fake, b"<html>").unwrap();
    let clip = directory.path().join("clip.mp4");
    fs::write(&clip, b"not read").unwrap();
    let text = format!(
        "Done: [Meeting plan]({}), [page]({}), [clip]({}), [rel](plan.pdf).",
        pdf.display(),
        fake.display(),
        clip.display()
    );
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!(
        h.sent_files,
        [(
            "Intro-Meeting-Plan.pdf".to_owned(),
            b"%PDF-1.7 plan".to_vec(),
            "Meeting plan".to_owned()
        )]
    );
    drop(h);
    // The file that is not what its name says is told beside the reply.
    let texts = sent_texts(&harness);
    assert!(
        texts.iter().any(|text| text
            == "File page.pdf was not attached: its contents are not what its name says."),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|text| text.contains("clip.mp4 was")));
    // Delivered once.
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_files.len(), 1);
}

#[test]
fn without_files_a_reply_stays_text() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let text = format!("[plan]({})", pdf.display());
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", text.as_str())], false),
    );
    router.tick().unwrap();
    assert!(harness.lock().sent_files.is_empty());
}

#[test]
fn same_named_files_are_distinguished_and_same_path_is_not_repeated() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let docs_dir = directory.path().join("docs");
    let building_dir = directory
        .path()
        .join("website/docs/src/content/docs/building");
    fs::create_dir_all(&docs_dir).unwrap();
    fs::create_dir_all(&building_dir).unwrap();
    let first = docs_dir.join("protocol.md");
    let second = building_dir.join("protocol.md");
    fs::write(&first, [0u8, 1, 2]).unwrap();
    fs::write(&second, [0u8, 1, 2]).unwrap();
    let missing_dot = directory.path().join(".").join("missing.pdf");
    let missing = directory.path().join("missing.pdf");
    let text = format!(
        "See [docs](file://{}) and [building](file://{}); also [a]({}) and [b]({}).",
        first.display(),
        second.display(),
        missing_dot.display(),
        missing.display(),
    );
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    let notes = texts
        .iter()
        .find(|text| text.contains("was not attached"))
        .unwrap_or_else(|| panic!("expected refusal notes in {texts:?}"));
    assert!(
        notes.contains(
            "File docs/protocol.md was not attached: its contents are not what its name says."
        ),
        "{notes}"
    );
    assert!(
        notes.contains(
            "File building/protocol.md was not attached: its contents are not what its name says."
        ),
        "{notes}"
    );
    assert_eq!(
        notes.matches("missing.pdf was not attached").count(),
        1,
        "{notes}"
    );
}

#[test]
fn a_reply_from_another_machine_attaches_its_linked_documents() {
    for place in ["worker", "coordinator"] {
        let (_directory, harness, mut router) = fixture("idle");
        {
            let mut h = harness.lock();
            h.takes_files = true;
            h.linked_file_limit = Some(512 * 1024);
            match place {
                "worker" => {
                    h.agents[0]["worker"] = json!({"id": "57d7de7dc0f986f4", "name": "mac"});
                }
                "coordinator" => h.away_from_worker = true,
                _ => {}
            }
        }
        router.tick().unwrap();
        let first_path = "/remote/wt/docs/protocol.md";
        let second_path = "/remote/wt/website/docs/src/content/docs/building/protocol.md";
        let big_path = "/remote/wt/huge.pdf";
        let missing_path = "/remote/wt/missing.pdf";
        let missing_dot = "/remote/wt/./missing.pdf";
        let first_bytes = "# Protocol A\n".repeat(20_000).into_bytes();
        let second_bytes = "# Protocol B\n".repeat(21_000).into_bytes();
        let mut big_bytes = b"%PDF-1.7\n".to_vec();
        big_bytes.resize(600 * 1024, b'a');
        let text = format!(
            "Read [docs](file://{first_path}) and [building](file://{second_path}), \
             skip [huge]({big_path}), and [gone1]({missing_path}) / [gone2]({missing_dot})."
        );
        {
            let mut h = harness.lock();
            h.remote_files
                .insert(first_path.into(), first_bytes.clone());
            h.remote_files
                .insert(second_path.into(), second_bytes.clone());
            h.remote_files.insert(big_path.into(), big_bytes);
            h.batches.insert(
                Some("baseline".into()),
                batch("finished", &[("final", text.as_str())], false),
            );
        }
        router.tick().unwrap();
        let h = harness.lock();
        assert_eq!(
            h.sent_files,
            [
                ("protocol.md".to_owned(), first_bytes, "docs".to_owned()),
                (
                    "protocol.md".to_owned(),
                    second_bytes,
                    "building".to_owned()
                ),
            ],
            "{place}"
        );
        let calls = h
            .calls
            .iter()
            .filter(|(name, _)| name == "read_agent_file")
            .count();
        assert!(calls >= 4, "{place}: {calls}");
        drop(h);
        let texts = sent_texts(&harness);
        let notes = texts
            .iter()
            .find(|text| text.contains("was not attached"))
            .unwrap_or_else(|| panic!("{place}: expected refusal notes in {texts:?}"));
        assert!(
            notes.contains("File huge.pdf was not attached: larger than this chat service takes."),
            "{place}: {notes}"
        );
        assert_eq!(
            notes
                .matches("File missing.pdf was not attached: the file could not be read.")
                .count(),
            1,
            "{place}: {notes}"
        );
        // Decided once: a second tick neither re-fetches nor re-sends.
        let before_calls = harness.lock().calls.len();
        router.tick().unwrap();
        assert_eq!(harness.lock().sent_files.len(), 2, "{place}");
        assert_eq!(
            harness.lock().calls[before_calls..]
                .iter()
                .filter(|(name, _)| name == "read_agent_file")
                .count(),
            0,
            "{place}"
        );
    }
}

#[test]
fn a_remote_multi_piece_document_attaches_whole() {
    let (_directory, harness, mut router) = fixture("idle");
    let limit = vendetta_media::file::MAX_FILE_BYTES;
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.away_from_worker = true;
        h.linked_file_limit = Some(limit);
    }
    router.tick().unwrap();
    let path = "/remote/wt/large.md";
    let bytes = vec![b'a'; vendetta_protocol::rpc::people::MAX_STAGED_PIECE + 1000];
    let text = format!("[large](file://{path})");
    {
        let mut h = harness.lock();
        h.remote_files.insert(path.into(), bytes.clone());
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!(
        h.sent_files,
        [("large.md".to_owned(), bytes, "large".to_owned())]
    );
    assert_eq!(
        h.calls
            .iter()
            .filter(|(name, _)| name == "read_agent_file")
            .count(),
        2
    );
}

#[test]
fn distinct_names_tell_same_named_paths_apart() {
    assert_eq!(
        distinct_names(&[
            Path::new("/a/docs/protocol.md"),
            Path::new("/b/docs/protocol.md"),
            Path::new("/c/building/protocol.md"),
            Path::new("/d/unique.pdf"),
        ]),
        [
            "a/docs/protocol.md",
            "b/docs/protocol.md",
            "building/protocol.md",
            "unique.pdf",
        ]
    );
    assert_eq!(
        distinct_names(&[
            Path::new("/docs/protocol.md"),
            Path::new("/x/docs/protocol.md"),
        ]),
        ["/docs/protocol.md", "x/docs/protocol.md"]
    );
}

#[test]
fn remote_reply_with_transport_error_delivers_text_and_not_attached_note() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.away_from_worker = true;
        h.linked_file_limit = Some(512 * 1024);
        h.remote_file_error = Some("worker_unreachable: agent host vanished".into());
    }
    router.tick().unwrap();
    let path = "/remote/wt/report.md";
    let text = format!("Report ready: [report](file://{path}).");
    {
        let mut h = harness.lock();
        h.remote_files.insert(path.into(), b"# Report\n".to_vec());
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    assert!(texts.iter().any(|sent| sent == &text), "{texts:?}");
    let note = texts
        .iter()
        .find(|sent| sent.contains("was not attached"))
        .unwrap_or_else(|| panic!("expected refusal note in {texts:?}"));
    assert!(
        note.contains("File report.md was not attached: the file could not be read."),
        "{note}"
    );
    assert!(harness.lock().sent_files.is_empty());
    // Decided once on transport failure too: second tick does not re-fetch.
    let before = harness.lock().calls.len();
    router.tick().unwrap();
    assert_eq!(
        harness.lock().calls[before..]
            .iter()
            .filter(|(name, _)| name == "read_agent_file")
            .count(),
        0
    );
}

#[test]
fn remote_reply_caps_remote_fetches_at_50_mib() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.away_from_worker = true;
        h.linked_file_limit = Some(64 * 1024 * 1024);
    }
    router.tick().unwrap();
    let first_path = "/remote/wt/first.md";
    let second_path = "/remote/wt/second.md";
    let chunk = vec![b'a'; 30 * 1024 * 1024];
    let text = format!("[first](file://{first_path}) and [second](file://{second_path}).");
    {
        let mut h = harness.lock();
        h.remote_files.insert(first_path.into(), chunk.clone());
        h.remote_files.insert(second_path.into(), chunk.clone());
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", text.as_str())], false),
        );
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_files.len(), 1);
    assert_eq!(harness.lock().sent_files[0].0, "first.md");
    let texts = sent_texts(&harness);
    let note = texts
        .iter()
        .find(|sent| sent.contains("was not attached"))
        .unwrap_or_else(|| panic!("expected remote cap refusal note in {texts:?}"));
    assert!(
        note.contains(
            "File second.md was not attached: too large to fetch from another machine (50 MiB per reply)."
        ),
        "{note}"
    );
}

#[test]
fn reply_deduplicates_parent_directory_segments_and_refuses_mismatched_remote_file() {
    let (_directory, harness, mut router) = fixture("idle");
    let local_dir = tempfile::tempdir().unwrap();
    let docs = local_dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let doc = docs.join("protocol.md");
    std::fs::write(&doc, b"# Local\n").unwrap();
    let canonical_doc = doc.display().to_string();
    let parent_doc = format!("{}/docs/../docs/protocol.md", local_dir.path().display());
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.linked_file_limit = Some(512 * 1024);
    }
    router.tick().unwrap();
    let local_text = format!("[a](file://{canonical_doc}) and [b](file://{parent_doc}).");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("m1", &[("final", local_text.as_str())], false),
    );
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_files.len(), 1);
    assert_eq!(harness.lock().sent_files[0].0, "protocol.md");

    // Remote mismatched-type file (binary content named .pdf) is refused by probe.
    let bad_path = "/remote/wt/fake.pdf";
    let bad_text = format!("[bad](file://{bad_path})");
    {
        let mut h = harness.lock();
        h.away_from_worker = true;
        h.remote_files
            .insert(bad_path.into(), b"\x7fELF\x02\x01\x01\x00binary".to_vec());
        h.batches.insert(
            Some("m1".into()),
            batch("m2", &[("final", bad_text.as_str())], false),
        );
    }
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    assert!(
        texts.iter().any(|sent| sent
            .contains("File fake.pdf was not attached: its contents are not what its name says.")),
        "{texts:?}"
    );
}

#[test]
fn a_stop_before_a_replys_linked_file_keeps_the_chat_and_sends_the_file_next() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let text = format!("Done: [plan]({}).", pdf.display());
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.batches.insert(
            Some("baseline".into()),
            batch(
                "finished",
                &[("reply", text.as_str()), ("later", "NEXT REPLY")],
                false,
            ),
        );
        h.stop_after_send = Some(router.stop.clone());
    }
    let chat = router.state.topics[0].destination.clone();
    assert!(router.tick().is_err());
    assert!(harness.lock().sent_files.is_empty());
    harness.lock().stop_after_send = None;
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    assert_eq!(resumed.state.topics.len(), 1);
    resumed.tick().unwrap();
    assert_eq!(resumed.state.topics[0].destination, chat);
    assert_eq!(harness.lock().sent_files.len(), 1);
    assert_eq!(replies(&harness), [text.as_str(), "NEXT REPLY"]);
}

/// A reply of three parts and a linked file, cut by a stop after its first part; the file is as
/// `change` leaves it when the next run reads it. The texts sent in all, and the files.
fn cut_before_its_file(change: impl Fn(&std::path::Path)) -> (Vec<String>, Vec<Vec<u8>>) {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let pdf = directory.path().join("plan.pdf");
    fs::write(&pdf, b"%PDF-1.7 plan").unwrap();
    let text = format!("one|two|three [plan]({}).", pdf.display());
    {
        let mut h = harness.lock();
        h.takes_files = true;
        h.batches.insert(
            Some("baseline".into()),
            batch(
                "finished",
                &[("reply", text.as_str()), ("later", "NEXT REPLY")],
                false,
            ),
        );
        h.refuse_send_at = Some((h.send_attempts + 2, Some(Duration::ZERO)));
        h.sent.clear();
    }
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["one"]);
    drop(router);
    // A new process checks the file again.
    harness.lock().linked_files = None;
    change(&pdf);
    let mut resumed = reopen(&directory, &harness);
    for _ in 0..3 {
        resumed.tick().unwrap();
    }
    let sent = harness.lock().sent_files.clone();
    let files = sent.into_iter().map(|(_, bytes, _)| bytes).collect();
    let texts = sent_texts(&harness).into_iter();
    let short = texts.map(|text| text.split(" [plan]").next().unwrap().to_owned());
    (short.collect(), files)
}

#[test]
fn a_reply_a_stop_cut_is_finished_though_its_linked_file_was_edited() {
    let (texts, files) =
        cut_before_its_file(|pdf| fs::write(pdf, b"%PDF-1.7 another plan").unwrap());
    assert_eq!(texts, ["one", "two", "three", "NEXT REPLY"]);
    assert_eq!(files, [b"%PDF-1.7 another plan"]);
}

#[test]
fn a_reply_a_stop_cut_is_finished_though_its_linked_file_is_gone() {
    let (texts, files) = cut_before_its_file(|pdf| fs::remove_file(pdf).unwrap());
    assert_eq!(texts[..3], ["one", "two", "three"]);
    assert!(
        texts[3].starts_with("File plan.pdf was not attached"),
        "{texts:?}"
    );
    assert_eq!(texts[4..], ["NEXT REPLY"]);
    assert!(files.is_empty());
}

#[test]
fn a_reply_cut_by_a_rate_limit_is_finished_though_its_images_cannot_be_read_once() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let read = |error: Option<&str>| {
        let mut finished = batch(
            "finished",
            &[("reply", "one|two|three"), ("later", "NEXT REPLY")],
            false,
        );
        if let Some(error) = error {
            finished["messages"][0]["images_error"] = json!(error);
        }
        let mut h = harness.lock();
        h.batches.insert(Some("baseline".into()), finished);
    };
    read(None);
    {
        let mut h = harness.lock();
        h.refuse_send_at = Some((h.send_attempts + 2, Some(Duration::ZERO)));
    }
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["one"]);
    read(Some("could not be read"));
    router.tick().unwrap();
    read(None);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["one", "two", "three", "NEXT REPLY"]);
}
