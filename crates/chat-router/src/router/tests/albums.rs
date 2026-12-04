//! Albums and documents: collection, limits, ordering, and never partial batches.

use super::*;

fn album_member(sequence: i64, destination: Destination) -> Incoming {
    let mut update = rich_update(sequence, destination);
    update.message_id = Some(sequence.to_string());
    update.media_group_id = Some("album-group".into());
    update.document = Some(remote_document(&format!("file-{sequence}")));
    update.text = Some(format!("caption-{sequence}"));
    update
}

fn quiet_album(router: &mut Router) {
    for album in &mut router.albums {
        album.last = Instant::now() - crate::router::album::QUIET - Duration::from_secs(1);
    }
}

#[test]
fn album_collection_reports_specific_document_time_and_binding_causes() {
    for (boundary, cause) in [
        ("member", "member is invalid or unsupported"),
        ("documents", "references exceed ten documents"),
        ("document-size", "document exceeds the 20 MiB"),
        ("document-total", "combined 40 MiB"),
        ("deadline", "ten-second deadline"),
        ("binding", "bound when album collection began has changed"),
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=6 {
            let mut member = album_member(sequence, destination.clone());
            if boundary == "member" && sequence == 1 {
                member.album_invalid = true;
            }
            if boundary == "documents" {
                member.reply_document = Some(super::super::super::ReplyDocument {
                    document: remote_document("reference"),
                    caption: None,
                });
            }
            if boundary == "document-size" {
                member.document.as_mut().unwrap().size =
                    Some(super::super::super::MAX_DOCUMENT_BYTES as u64 + 1);
            }
            if boundary == "document-total" {
                member.document.as_mut().unwrap().size = Some(8 * 1024 * 1024);
            }
            router.collect_album(&member).unwrap();
        }
        if boundary == "deadline" {
            router.albums[0].first =
                Instant::now() - crate::router::album::DEADLINE - Duration::from_secs(1);
        } else {
            quiet_album(&mut router);
        }
        if boundary == "binding" {
            router.state.topics[0].process_key = "replacement-process".into();
        }
        router.finish_albums().unwrap();
        let h = harness.lock();
        assert!(
            h.sent.iter().any(|message| message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))),
            "{boundary}"
        );
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        );
        assert_eq!(h.document_downloads, 0, "{boundary}");
    }
}

#[test]
fn album_collection_capacity_rejection_stays_closed_to_late_members() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=129 {
        let mut member = album_member(sequence, destination.clone());
        member.media_group_id = Some(format!("group-{sequence}"));
        router.collect_album(&member).unwrap();
    }
    assert_eq!(router.albums.len(), 128);
    assert!(!router.state.albums[128].collecting);
    let mut late = album_member(130, destination);
    late.media_group_id = Some("group-129".into());
    router.collect_album(&late).unwrap();
    let h = harness.lock();
    for cause in [
        "collection capacity reached",
        "late member was not submitted",
    ] {
        assert!(h.sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))
        }));
    }
    assert!(
        !h.calls
            .iter()
            .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
    );
    assert_eq!(h.document_downloads, 0);
}

fn photo_album_member(sequence: i64, destination: Destination) -> Incoming {
    let mut member = album_member(sequence, destination);
    member.document = None;
    member.photo = Some(super::super::super::RemotePhoto {
        id: format!("image-{sequence}"),
        unique_id: format!("unique-{sequence}"),
        size: None,
    });
    member
}

#[test]
fn archived_photo_album_resumes_exactly_once_and_waits_for_approval() {
    for approval in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        prepare_dead_resume(&harness);
        harness.lock().native_images.insert("resumed".into());
        if approval {
            harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
        }
        for sequence in (1..=3).rev() {
            let mut bytes = image_bytes();
            bytes.push(sequence as u8);
            harness
                .lock()
                .photos
                .insert(format!("image-{sequence}"), bytes);
            router
                .collect_album(&photo_album_member(sequence, destination.clone()))
                .unwrap();
        }
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
        if approval {
            assert!(
                !harness
                    .lock()
                    .calls
                    .iter()
                    .any(|(name, _)| name == "send_image")
            );
            let mut followup = photo_album_member(4, destination.clone());
            followup.media_group_id = Some("following-album".into());
            harness
                .lock()
                .photos
                .insert("image-4".into(), image_bytes());
            router.collect_album(&followup).unwrap();
            quiet_album(&mut router);
            router.finish_albums().unwrap();
            router.retry_held_prompts().unwrap();
            assert_eq!(harness.lock().photo_downloads, 0);
            harness.lock().agents[0]["state"] = json!("idle");
            router.retry_held_prompts().unwrap();
            router.retry_held_prompts().unwrap();
        }
        let sent: Vec<_> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_image")
            .map(|(_, args)| args.clone())
            .collect();
        let batches = if approval { 2 } else { 1 };
        assert_eq!(sent.len(), batches);
        if approval {
            assert_eq!(sent[1]["id"], "resumed");
            assert_eq!(sent[1]["images"].as_array().unwrap().len(), 1);
            assert_eq!(
                STANDARD
                    .decode(sent[1]["images"][0]["data"].as_str().unwrap())
                    .unwrap(),
                image_bytes()
            );
        }
        assert_eq!(sent[0]["id"], "resumed");
        let actual: Vec<_> = sent[0]["images"]
            .as_array()
            .unwrap()
            .iter()
            .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
            .collect();
        let expected: Vec<_> = (1..=3)
            .map(|sequence| {
                let mut bytes = image_bytes();
                bytes.push(sequence);
                bytes
            })
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(
            router.state.topics[0].destination.as_ref(),
            Some(&destination)
        );
        assert_eq!(harness.lock().creates, 1);
        router.finish_albums().unwrap();
        router.retry_held_prompts().unwrap();
        assert_eq!(resume_calls(&harness).len(), 1);
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| name == "send_image")
                .count(),
            batches
        );
    }
}

#[test]
fn archived_albums_keep_replacement_uncertainty_and_restart_guards() {
    for boundary in [
        "live-replacement",
        "history-replacement",
        "uncertain-resume",
        "held-replacement",
        "held-restart",
    ] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        prepare_dead_resume(&harness);
        {
            let mut h = harness.lock();
            h.native_images.insert("resumed".into());
            h.photos.insert("image-1".into(), image_bytes());
            match boundary {
                "live-replacement" => h.agents = h.resumed_agents.clone().unwrap(),
                "history-replacement" => h.history[0]["process_key"] = json!("other-process"),
                "uncertain-resume" => h.fail_resume = true,
                _ => h.resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval"),
            }
        }
        let member = photo_album_member(1, destination);
        router.collect_album(&member).unwrap();
        router.state.offset = Some(2);
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        if boundary == "held-replacement" {
            harness.lock().agents[0]["process_key"] = json!("external-replacement");
            harness.lock().agents[0]["state"] = json!("idle");
        } else if boundary == "held-restart" {
            drop(router);
            router = reopen(&directory, &harness);
            harness.lock().agents[0]["state"] = json!("idle");
        }
        router.retry_held_prompts().unwrap();
        router.collect_album(&member).unwrap();
        router.finish_albums().unwrap();
        assert_eq!(
            resume_calls(&harness).len(),
            usize::from(!boundary.ends_with("-replacement") || boundary == "held-replacement"),
            "{boundary}"
        );
        let h = harness.lock();
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message")),
            "{boundary}"
        );
        assert!(
            !h.acknowledgments
                .iter()
                .any(|(_, _, outcome)| *outcome == InputOutcome::Accepted),
            "{boundary}"
        );
    }
}

#[test]
fn native_photo_albums_preserve_order_and_count_references_in_the_ten_image_limit() {
    for (count, reference, accepted) in [
        (5, false, true),
        (10, false, true),
        (9, true, true),
        (10, true, false),
        (11, false, false),
    ] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().native_images.insert("live-a".into());
        let mut expected = Vec::new();
        if reference {
            let mut bytes = image_bytes();
            bytes.push(0);
            harness
                .lock()
                .photos
                .insert("reference".into(), bytes.clone());
            expected.push(bytes);
        }
        for sequence in 1..=count {
            let mut bytes = image_bytes();
            bytes.push(sequence as u8);
            harness
                .lock()
                .photos
                .insert(format!("image-{sequence}"), bytes.clone());
            expected.push(bytes);
        }
        // Arrival order must not become native attachment or caption order.
        for sequence in (1..=count).rev() {
            let mut member = photo_album_member(sequence, destination.clone());
            if reference && sequence == 1 {
                member.reply_photo = Some(super::super::super::ReplyPhoto {
                    photo: super::super::super::RemotePhoto {
                        id: "reference".into(),
                        unique_id: "reference-id".into(),
                        size: None,
                    },
                    caption: Some("reference caption".into()),
                });
            }
            router.collect_album(&member).unwrap();
        }
        assert!(mutations(&harness).is_empty());
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        let h = harness.lock();
        let sent: Vec<_> = h
            .calls
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
            .collect();
        assert_eq!(sent.len(), usize::from(accepted), "{count}/{reference}");
        assert_eq!(h.acknowledgments.len(), count as usize);
        assert!(h.acknowledgments.iter().all(|(_, _, outcome)| *outcome
            == if accepted {
                InputOutcome::Accepted
            } else {
                InputOutcome::Rejected
            }));
        if accepted {
            assert_eq!(sent[0].0, "send_image");
            let actual: Vec<_> = sent[0].1["images"]
                .as_array()
                .unwrap()
                .iter()
                .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
                .collect();
            assert_eq!(actual, expected);
            let prompt = sent[0].1["text"].as_str().unwrap();
            for sequence in 1..count {
                assert!(
                    prompt.find(&format!("\"caption-{sequence}\"")).unwrap()
                        < prompt
                            .find(&format!("\"caption-{}\"", sequence + 1))
                            .unwrap()
                );
            }
        } else {
            assert_eq!(h.photo_downloads, 0);
            let cause = if reference {
                "references exceed ten photos"
            } else {
                "exceeds ten members"
            };
            assert!(h.sent.iter().any(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(cause))
            }));
        }
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!state.contains("caption-") && !state.contains("reference caption"));
    }
}

#[test]
fn albums_for_agents_without_native_images_arrive_as_ordered_private_files() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().agents[0]["provider"] = json!("claude");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=3 {
        let mut bytes = image_bytes();
        bytes.push(sequence as u8);
        harness
            .lock()
            .photos
            .insert(format!("image-{sequence}"), bytes);
    }
    for sequence in (1..=3).rev() {
        router
            .collect_album(&photo_album_member(sequence, destination.clone()))
            .unwrap();
    }
    quiet_album(&mut router);
    router.finish_albums().unwrap();
    let h = harness.lock();
    let sent: Vec<_> = h
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message", "never a native batch");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert_eq!(prompt.matches("private local image file").count(), 3);
    for sequence in 1..3 {
        assert!(
            prompt.find(&format!("\"caption-{sequence}\"")).unwrap()
                < prompt
                    .find(&format!("\"caption-{}\"", sequence + 1))
                    .unwrap()
        );
    }
    assert!(
        h.acknowledgments
            .iter()
            .all(|(_, _, outcome)| *outcome == InputOutcome::Accepted)
    );
}

#[test]
fn photo_album_byte_limits_reject_before_any_native_dispatch() {
    for boundary in [
        "exact-total",
        "total",
        "reported-image",
        "actual-image",
        "download",
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().native_images.insert("live-a".into());
        let count = if boundary == "total" { 3 } else { 2 };
        for sequence in 1..=count {
            let mut member = photo_album_member(sequence, destination.clone());
            let mut bytes = image_bytes();
            if matches!(boundary, "exact-total" | "total") && sequence <= 2 {
                bytes.resize(vendetta_media::MAX_IMAGE_BYTES, 0);
            } else if boundary == "actual-image" && sequence == 2 {
                bytes.resize(vendetta_media::MAX_IMAGE_BYTES + 1, 0);
            }
            if boundary == "reported-image" && sequence == 2 {
                member.photo.as_mut().unwrap().size =
                    Some(vendetta_media::MAX_IMAGE_BYTES as u64 + 1);
            }
            if boundary != "download" || sequence != 2 {
                harness
                    .lock()
                    .photos
                    .insert(format!("image-{sequence}"), bytes);
            }
            router.collect_album(&member).unwrap();
        }
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        let h = harness.lock();
        let sent: Vec<_> = h
            .calls
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
            .collect();
        if boundary == "exact-total" {
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].0, "send_image");
            assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 2);
        } else {
            assert!(sent.is_empty(), "{boundary}");
            assert_eq!(h.acknowledgments.len(), count as usize);
            assert!(
                h.acknowledgments
                    .iter()
                    .all(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
            );
            let cause = match boundary {
                "total" => "combined 16 MiB",
                "reported-image" => "exceeds the 8 MiB",
                _ => "could not be downloaded or validated",
            };
            assert!(
                h.sent.iter().any(|message| message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(cause))),
                "{boundary}"
            );
            assert!(
                !h.sent.iter().any(|message| message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("uncertain outcome"))),
                "{boundary}"
            );
        }
    }
}

#[test]
fn album_rejection_keeps_the_first_known_cause() {
    for invalid_first in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=12 {
            let mut member = photo_album_member(sequence, destination.clone());
            member.album_invalid = sequence == if invalid_first { 2 } else { 12 };
            router.collect_album(&member).unwrap();
        }
        router.albums[0].first =
            Instant::now() - crate::router::album::DEADLINE - Duration::from_secs(1);
        router.finish_albums().unwrap();
        let cause = if invalid_first {
            "member is invalid or unsupported"
        } else {
            "exceeds ten members"
        };
        let h = harness.lock();
        assert!(h.sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))
        }));
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        );
        assert_eq!(h.photo_downloads, 0);
        assert!(
            h.acknowledgments
                .iter()
                .all(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
        );
    }
}

#[test]
fn albums_wait_for_quiet_and_submit_every_member_once_across_polls() {
    for split in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=3 {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
            if split {
                router.tick().unwrap();
                assert!(mutations(&harness).is_empty());
                assert!(harness.lock().acknowledgments.is_empty());
            }
        }
        router.tick().unwrap();
        assert_eq!(harness.lock().document_downloads, 0);
        let mut duplicate = album_member(4, destination.clone());
        duplicate.message_id = Some("2".into());
        harness.lock().rich_updates.push(duplicate);
        let last = router.albums[0].last;
        router.tick().unwrap();
        assert_eq!(router.albums[0].last, last);
        quiet_album(&mut router);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 1);
        let prompt = calls[0].1["text"].as_str().unwrap();
        let paths = document_paths(prompt);
        assert_eq!(paths.len(), 3);
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), [index as u8 + 1]);
            assert!(prompt.contains(&format!("caption-{}", index + 1)));
        }
        assert_eq!(
            harness
                .lock()
                .acknowledgments
                .iter()
                .map(|(_, id, outcome)| (id.clone(), *outcome))
                .collect::<Vec<_>>(),
            vec![
                ("1".into(), InputOutcome::Accepted),
                ("2".into(), InputOutcome::Accepted),
                ("3".into(), InputOutcome::Accepted)
            ]
        );
        harness
            .lock()
            .rich_updates
            .push(album_member(5, destination));
        router.tick().unwrap();
        assert_eq!(mutations(&harness).len(), 1);
        assert_eq!(harness.lock().document_downloads, 3);
        assert_eq!(
            harness.lock().acknowledgments.last().unwrap().2,
            InputOutcome::Rejected
        );
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(
            !state.contains("file-1")
                && !state.contains("caption-1")
                && !state.contains("private \\\"file")
        );
    }
}

#[test]
fn album_failures_never_submit_siblings() {
    for boundary in [
        "invalid",
        "download",
        "count",
        "image-count",
        "document-size",
        "total-size",
        "deadline",
        "replacement",
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let count = if matches!(boundary, "count" | "image-count") {
            11
        } else {
            3
        };
        for sequence in 1..=count {
            let mut member = album_member(sequence, destination.clone());
            if boundary != "download" || sequence != 2 {
                harness
                    .lock()
                    .documents
                    .insert(format!("file-{sequence}"), vec![1]);
            }
            if sequence == 2 && boundary == "invalid" {
                member.album_invalid = true;
            }
            if boundary == "image-count" {
                member.document = None;
                member.photo = Some(super::super::super::RemotePhoto {
                    id: format!("image-{sequence}"),
                    unique_id: format!("unique-{sequence}"),
                    size: None,
                });
            }
            if boundary == "document-size" && sequence == 2 {
                member.document.as_mut().unwrap().size =
                    Some(super::super::super::MAX_DOCUMENT_BYTES as u64 + 1);
            }
            if boundary == "total-size" {
                member.document.as_mut().unwrap().size =
                    Some(super::super::super::MAX_DOCUMENT_BYTES as u64);
            }
            harness.lock().rich_updates.push(member);
        }
        router.tick().unwrap();
        if boundary == "deadline" {
            router.albums[0].first =
                Instant::now() - crate::router::album::DEADLINE - Duration::from_secs(1);
        } else {
            quiet_album(&mut router);
        }
        if boundary == "replacement" {
            harness.lock().agents[0]["process_key"] = json!("replacement-process");
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        assert!(
            !harness
                .lock()
                .calls
                .iter()
                .any(|(name, _)| name == "send_image"),
            "{boundary}"
        );
        assert!(
            !harness
                .lock()
                .acknowledgments
                .iter()
                .any(|(_, _, outcome)| *outcome == InputOutcome::Accepted),
            "{boundary}"
        );
    }
}

#[test]
fn interrupted_and_uncertain_albums_are_never_replayed_after_restart() {
    for uncertain in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=2 {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![1]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
        }
        router.tick().unwrap();
        if uncertain {
            harness.lock().fail_input = true;
            quiet_album(&mut router);
            let _ = router.tick();
        }
        // An unconfirmed album is marked refused on its messages, never accepted.
        assert!(
            harness
                .lock()
                .acknowledgments
                .iter()
                .all(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
        );
        assert_eq!(harness.lock().acknowledgments.is_empty(), !uncertain);
        let count = mutations(&harness).len();
        assert_eq!(count, usize::from(uncertain));
        drop(router);
        let mut router = reopen(&directory, &harness);
        harness
            .lock()
            .rich_updates
            .push(album_member(3, destination));
        let _ = router.tick();
        assert_eq!(mutations(&harness).len(), count);
        assert!(router.albums.is_empty());
    }
}

#[test]
fn pending_album_defers_followups_without_overtaking() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().documents.insert("file-1".into(), vec![1]);
    harness
        .lock()
        .rich_updates
        .push(album_member(1, destination.clone()));
    let mut later = rich_update(2, destination);
    later.text = Some("later prompt".into());
    harness.lock().rich_updates.push(later);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(harness.lock().acknowledgments.is_empty());
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert!(
        !calls[0].1["text"]
            .as_str()
            .unwrap()
            .contains("later prompt")
    );
    assert_eq!(calls[1].1["text"], "later prompt");
}
#[test]
fn deferred_input_stays_between_albums_and_is_discarded_on_restart() {
    for restart in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in [1, 3] {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8]);
            let mut member = album_member(sequence, destination.clone());
            member.media_group_id = Some(format!("album-{sequence}"));
            harness.lock().rich_updates.push(member);
        }
        let mut later = rich_update(2, destination);
        later.text = Some("between albums".into());
        harness.lock().rich_updates.push(later);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
        if restart {
            drop(router);
            let mut router = reopen(&directory, &harness);
            let _ = router.tick();
            assert!(mutations(&harness).is_empty());
            assert!(router.deferred_inputs.is_empty());
            assert!(
                router
                    .state
                    .albums
                    .iter()
                    .all(|receipt| receipt.deferred_count == 0 && !receipt.collecting)
            );
        } else {
            quiet_album(&mut router);
            router.tick().unwrap();
            let calls = mutations(&harness);
            assert_eq!(calls.len(), 3);
            assert!(calls[0].1["text"].as_str().unwrap().contains("caption-1"));
            assert_eq!(calls[1].1["text"], "between albums");
            assert!(calls[2].1["text"].as_str().unwrap().contains("caption-3"));
        }
    }
}

#[test]
fn album_scope_is_exact_and_ten_documents_remain_supported() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=10 {
        harness
            .lock()
            .documents
            .insert(format!("file-{sequence}"), vec![sequence as u8]);
        harness
            .lock()
            .rich_updates
            .push(album_member(sequence, destination.clone()));
    }
    let mut foreign = album_member(11, destination.clone());
    foreign.authorized = false;
    foreign.album_invalid = true;
    harness.lock().rich_updates.push(foreign);
    router.tick().unwrap();
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 1);
    let paths = document_paths(calls[0].1["text"].as_str().unwrap());
    assert_eq!(paths.len(), 10);
    assert_eq!(fs::read(&paths[9]).unwrap(), [10]);
    let other = Destination {
        thread: Some("other-topic".into()),
        ..destination
    };
    let member = album_member(12, other);
    assert!(router.collect_album(&member).unwrap());
    assert_eq!(router.state.albums.len(), 2);
    assert!(router.state.albums[1].collecting);
}

#[test]
fn album_original_bytes_enforce_combined_document_limit() {
    for overflow in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=if overflow { 3 } else { 2 } {
            let size = if sequence == 3 {
                1
            } else {
                super::super::super::MAX_DOCUMENT_BYTES
            };
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8; size]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
        }
        router.tick().unwrap();
        quiet_album(&mut router);
        router.tick().unwrap();
        assert_eq!(mutations(&harness).len(), usize::from(!overflow));
        if !overflow {
            let calls = mutations(&harness);
            let paths = document_paths(calls[0].1["text"].as_str().unwrap());
            assert_eq!(
                fs::metadata(&paths[0]).unwrap().len(),
                super::super::super::MAX_DOCUMENT_BYTES as u64
            );
            assert_eq!(
                fs::metadata(&paths[1]).unwrap().len(),
                super::super::super::MAX_DOCUMENT_BYTES as u64
            );
        }
    }
}

#[test]
fn unbound_album_opens_one_wizard_only_after_quiet_and_retains_every_file() {
    let (_directory, harness, mut router) = session_fixture();
    let destination = destination(Some("fresh-topic"));
    for sequence in 1..=3 {
        harness
            .lock()
            .documents
            .insert(format!("file-{sequence}"), vec![sequence as u8]);
        let member = album_member(sequence, destination.clone());
        router.collect_album(&member).unwrap();
    }
    assert!(router.session_wizard.is_none());
    assert!(mutations(&harness).is_empty());
    quiet_album(&mut router);
    router.finish_albums().unwrap();
    assert!(router.session_wizard.is_some());
    assert_eq!(router.initial_sessions.len(), 1);
    for label in ["existing", "OMP", "Existing environment", "Start"] {
        router
            .handle(&wizard_click(&harness, destination.clone(), label))
            .unwrap();
    }
    let mut observed = agent("idle");
    for (key, value) in [
        ("id", "auto-agent"),
        ("process_key", "auto-process"),
        ("conversation_key", "auto-conversation"),
        ("tmux_session_id", "$7"),
        ("window", "@9"),
        ("pane", "%12"),
        ("launch_token", "launch-exact"),
        ("server_key", "server-exact"),
    ] {
        observed[key] = json!(value);
    }
    harness.lock().agents = vec![observed];
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    router
        .handle(&wizard_click(&harness, destination, "Yes"))
        .unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 1);
    let paths = document_paths(calls[0].1["text"].as_str().unwrap());
    assert_eq!(paths.len(), 3);
    assert_eq!(fs::read(&paths[2]).unwrap(), [3]);
}

#[test]
fn native_image_album_keeps_member_captions_and_quoted_document_in_one_submission() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().native_images.insert("live-a".into());
    for sequence in 1..=2 {
        let mut member = album_member(sequence, destination.clone());
        member.document = None;
        member.photo = Some(super::super::super::RemotePhoto {
            id: format!("image-{sequence}"),
            unique_id: format!("image-unique-{sequence}"),
            size: None,
        });
        harness
            .lock()
            .photos
            .insert(format!("image-{sequence}"), image_bytes());
        if sequence == 2 {
            member.reply_document = Some(super::super::super::ReplyDocument {
                document: remote_document("quoted-file"),
                caption: Some("quoted document context".into()),
            });
            harness
                .lock()
                .documents
                .insert("quoted-file".into(), b"original quoted bytes".to_vec());
        }
        harness.lock().rich_updates.push(member);
    }
    router.tick().unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "send_image")
    );
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = harness.lock().calls.clone();
    let sent: Vec<_> = calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_image");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert!(
        prompt.contains("caption-1")
            && prompt.contains("caption-2")
            && prompt.contains("quoted document context")
    );
    assert_eq!(
        fs::read(&document_paths(prompt)[0]).unwrap(),
        b"original quoted bytes"
    );
    assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 2);
    for index in 0..2 {
        assert_eq!(
            STANDARD
                .decode(sent[0].1["images"][index]["data"].as_str().unwrap())
                .unwrap(),
            image_bytes()
        );
    }
    assert_eq!(
        harness
            .lock()
            .acknowledgments
            .iter()
            .map(|(_, id, outcome)| (id.clone(), *outcome))
            .collect::<Vec<_>>(),
        vec![
            ("1".into(), InputOutcome::Accepted),
            ("2".into(), InputOutcome::Accepted)
        ]
    );
}

#[test]
fn documents_preserve_exact_bytes_and_quoted_metadata_for_every_provider() {
    for provider in ["omp", "codex", "claude", "opencode", "gemini"] {
        let (directory, harness, mut router) = fixture("running");
        harness.lock().agents[0]["provider"] = json!(provider);
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        update.reply_document = Some(super::super::super::ReplyDocument {
            document: remote_document("reference"),
            caption: Some("private reference \"caption\"\nnext".into()),
        });
        update.document = Some(remote_document("current"));
        {
            let mut harness = harness.lock();
            harness
                .documents
                .insert("reference".into(), vec![0, 255, 13, 10, 128]);
            harness.documents.insert("current".into(), Vec::new());
            harness.rich_updates.push(update);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 1, "{provider}");
        assert_eq!(calls[0].0, "send_message");
        let prompt = calls[0].1["text"].as_str().unwrap();
        let paths = document_paths(prompt);
        assert_eq!(paths.len(), 2);
        assert_ne!(paths[0], paths[1]);
        assert_eq!(fs::read(&paths[0]).unwrap(), [0, 255, 13, 10, 128]);
        assert_eq!(fs::read(&paths[1]).unwrap(), Vec::<u8>::new());
        for path in &paths {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert!(
                !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("private")
            );
        }
        assert!(prompt.contains(&serde_json::to_string("../../private \"file\"\n.zip").unwrap()));
        assert!(prompt.contains("MIME type (quoted): \"application/zip\""));
        assert!(
            prompt.contains(&serde_json::to_string("private reference \"caption\"\nnext").unwrap())
        );
        assert!(
            prompt.find("Replied-to document").unwrap() < prompt.find("Current document").unwrap()
        );
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!state.contains("private reference"));
        assert!(!state.contains(paths[0].to_str().unwrap()));
        assert_eq!(harness.lock().document_downloads, 2);
    }
}

#[test]
fn document_and_native_image_reply_context_submit_together() {
    for reply_image in [false, true] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        let photo = super::super::super::RemotePhoto {
            id: "image".into(),
            unique_id: "image-id".into(),
            size: None,
        };
        if reply_image {
            update.document = Some(remote_document("file"));
            update.reply_photo = Some(super::super::super::ReplyPhoto {
                photo,
                caption: Some("reference image caption".into()),
            });
        } else {
            update.photo = Some(photo);
            update.reply_document = Some(super::super::super::ReplyDocument {
                document: remote_document("file"),
                caption: Some("reference file caption".into()),
            });
        }
        update.text = Some("current caption".into());
        {
            let mut harness = harness.lock();
            harness.native_images.insert("live-a".into());
            harness.photos.insert("image".into(), image_bytes());
            harness
                .documents
                .insert("file".into(), b"exact bytes".to_vec());
            harness.rich_updates.push(update);
        }
        router.tick().unwrap();
        let calls = harness.lock().calls.clone();
        let sent: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "send_image" || name == "send_message")
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "send_image");
        let prompt = sent[0].1["text"].as_str().unwrap();
        assert!(prompt.contains(if reply_image {
            "reference image caption"
        } else {
            "reference file caption"
        }));
        assert!(prompt.contains("current caption"));
        assert_eq!(
            fs::read(&document_paths(prompt)[0]).unwrap(),
            b"exact bytes"
        );
        assert_eq!(
            STANDARD
                .decode(sent[0].1["images"][0]["data"].as_str().unwrap())
                .unwrap(),
            image_bytes()
        );
    }
}

#[test]
fn document_failure_and_target_changes_never_submit_partial_context() {
    for boundary in [
        "missing-reference",
        "missing-current",
        "oversized-hint",
        "oversized-body",
        "replacement",
        "approval",
        "question",
        "native-question",
        "slash",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        update.document = Some(remote_document("current"));
        update.reply_document = Some(super::super::super::ReplyDocument {
            document: remote_document("reference"),
            caption: Some("reference".into()),
        });
        update.text = Some(
            if boundary == "slash" {
                "/stop"
            } else {
                "current"
            }
            .into(),
        );
        if boundary == "oversized-hint" {
            update.reply_document.as_mut().unwrap().document.size =
                Some(super::super::super::MAX_DOCUMENT_BYTES as u64 + 1);
        }
        if matches!(boundary, "question" | "native-question") {
            pending_question(&harness);
            if boundary == "native-question" {
                let mut harness = harness.lock();
                harness.agents[0]["question_pending"] = json!(false);
                harness.after_document_question = harness.questions.remove("live-a");
            }
        }
        {
            let mut harness = harness.lock();
            if boundary != "missing-reference" {
                harness.documents.insert(
                    "reference".into(),
                    if boundary == "oversized-body" {
                        vec![0; super::super::super::MAX_DOCUMENT_BYTES + 1]
                    } else {
                        b"reference".to_vec()
                    },
                );
            }
            if boundary != "missing-current" {
                harness
                    .documents
                    .insert("current".into(), b"current".to_vec());
            }
            if boundary == "replacement" || boundary == "approval" {
                let mut changed = agent(if boundary == "approval" {
                    "approval"
                } else {
                    "running"
                });
                if boundary == "replacement" {
                    changed["process_key"] = json!("replacement");
                }
                harness.after_document = Some(vec![changed]);
            }
            harness.rich_updates.push(update);
        }
        let _ = router.tick();
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        if matches!(boundary, "slash" | "oversized-hint" | "question") {
            assert_eq!(harness.lock().document_downloads, 0, "{boundary}");
        }
    }
}

#[test]
fn uncertain_document_submission_is_not_replayed_or_persisted_as_text() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    update.document = Some(remote_document("secret-document"));
    update.text = Some("secret document caption".into());
    harness
        .lock()
        .documents
        .insert("secret-document".into(), b"secret bytes".to_vec());
    harness.lock().rich_updates.push(update);
    harness.lock().fail_input = true;
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("secret-document"));
    assert!(!state.contains("secret document caption"));
    drop(router);
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().document_downloads, 1);
}
