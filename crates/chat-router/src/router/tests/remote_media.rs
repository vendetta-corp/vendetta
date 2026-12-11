//! The owner's photos and files for an agent on another machine: another
//! worker's, or any agent from the coordinator's app, whose plugin's disk no
//! agent reads. Photos go as bytes for that worker to write, files in pieces;
//! `/photo PATH` reads there.

use super::*;

fn photo_update(router: &Router, harness: &Arc<Mutex<Harness>>) -> Incoming {
    harness.lock().photos.insert("image".into(), image_bytes());
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("Look".into());
    incoming.photo = Some(super::super::super::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    incoming
}

fn prompts(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_message" | "send_image"))
        .cloned()
        .collect()
}

/// A Claude agent (no native images) the router reaches as `place` says.
fn claude_fixture(place: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", false);
    {
        let mut h = harness.lock();
        h.agents[0]["provider"] = json!("claude");
        match place {
            "worker" => {
                h.agents[0]["worker"] = json!({"id": "57d7de7dc0f986f4", "name": "mac"});
            }
            "coordinator" => h.away_from_worker = true,
            _ => {}
        }
    }
    router.tick().unwrap();
    (directory, harness, router)
}

#[test]
fn a_photo_for_an_agent_on_another_machine_goes_as_bytes_and_no_file_is_written_here() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        let incoming = photo_update(&router, &harness);
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        let sent = prompts(&harness);
        assert_eq!(sent.len(), 1, "{place}: {sent:?}");
        assert_eq!(sent[0].0, "send_image", "{place}");
        assert_eq!(sent[0].1["text"], "Look", "{place}");
        assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 1, "{place}");
        assert!(
            !directory.path().join("state.media").exists(),
            "{place}: a file was written where its agent cannot read it"
        );
    }
}

#[test]
fn a_photo_for_a_local_agent_without_native_images_is_still_a_file_here() {
    let (_directory, harness, mut router) = claude_fixture("local");
    let incoming = photo_update(&router, &harness);
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent = prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "send_message");
    assert!(
        sent[0].1["text"]
            .as_str()
            .unwrap()
            .contains("private local image file")
    );
}

#[test]
fn a_document_for_an_agent_on_another_machine_is_written_on_its_worker() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        harness
            .lock()
            .documents
            .insert("file".into(), b"zip bytes".to_vec());
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.document = Some(remote_document("file"));
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        let sent = prompts(&harness);
        assert_eq!(sent.len(), 1, "{place}: {sent:?}");
        assert_eq!(sent[0].0, "send_message", "{place}");
        let paths = document_paths(sent[0].1["text"].as_str().unwrap());
        assert_eq!(
            paths,
            vec![PathBuf::from(
                "/remote/worker-files.media/document-upload-0.zip"
            )],
            "{place}"
        );
        let h = harness.lock();
        assert_eq!(h.staged["upload-0"].0, b"zip bytes", "{place}");
        assert!(
            !directory.path().join("state.media").exists(),
            "{place}: a file was written where its agent cannot read it"
        );
    }
}

#[test]
fn a_kept_video_for_an_agent_on_another_machine_goes_in_pieces() {
    let (directory, harness, mut router) = claude_fixture("coordinator");
    // More than one piece's worth.
    let size = vendetta_protocol::rpc::people::MAX_STAGED_PIECE + 1000;
    let video: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
    let kept = directory.path().join("kept-video");
    std::fs::write(&kept, &video).unwrap();
    harness.lock().kept_files.insert("clip".into(), kept);
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    let mut document = remote_document("clip");
    document.kept = true;
    document.video = true;
    document.mime_type = Some("video/quicktime".into());
    document.size = Some(size as u64);
    incoming.document = Some(document);
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent = prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let text = sent[0].1["text"].as_str().unwrap();
    assert!(
        text.contains("/remote/worker-files.media/video-upload-0.mov"),
        "{text}"
    );
    let h = harness.lock();
    let pieces = h
        .calls
        .iter()
        .filter(|(name, _)| name == "stage_agent_file")
        .count();
    assert_eq!(pieces, 2);
    assert_eq!(h.staged["upload-0"].0, video);
    assert!(!directory.path().join("state.media").exists());
}

#[test]
fn photo_reads_an_agent_on_another_machines_file_on_its_worker() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        // A file here at the same path is never opened.
        let path = directory.path().join("shot.png");
        std::fs::write(&path, b"not an image").unwrap();
        harness
            .lock()
            .sandbox_files
            .insert(path.display().to_string(), image_bytes());
        update(
            &mut router,
            &harness,
            1,
            &format!("/photo {}", path.display()),
            false,
        );
        router.tick().unwrap();
        let h = harness.lock();
        assert_eq!(h.sent_images[0].1, image_bytes(), "{place}");
        assert!(
            h.calls
                .iter()
                .any(|(name, args)| name == "read_agent_file_image"
                    && args["path"] == path.display().to_string()),
            "{place}"
        );
    }
}

#[test]
fn a_reply_from_an_agent_on_another_machine_brings_its_images_loaded_there() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        // A file here at the path the reply names is never opened.
        let here = directory.path().join("shot.png");
        std::fs::write(&here, image_bytes()).unwrap();
        let image = STANDARD.encode(image_bytes());
        harness.lock().batches.insert(
            Some("baseline".into()),
            json!({"cursor":"next","supported":true,"has_more":false,"reset":false,"untrusted":true,
            "messages":[
                {"id":"r1","text":"Here it is.","images":[{"mime_type":"image/png","data":image}]},
                {"id":"r2","text":"Named a file.","image_refs":[here.display().to_string()]},
                {"id":"r3","text":"Could not load.","images_error":"too large"},
            ]}),
        );
        router.tick().unwrap();
        assert_eq!(
            replies(&harness),
            ["Here it is.", "Named a file.", "Could not load."],
            "{place}"
        );
        let h = harness.lock();
        assert_eq!(h.sent_images.len(), 1, "{place}");
        assert_eq!(h.sent_images[0].1, image_bytes(), "{place}");
        assert!(
            h.calls
                .iter()
                .filter(|(name, _)| name == "read_agent_messages")
                .all(|(_, args)| args["load_images"] == true),
            "{place}"
        );
    }
}

#[test]
fn a_local_agents_reply_images_are_read_here_as_before() {
    let (_directory, harness, mut router) = claude_fixture("local");
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "read_agent_messages")
            .all(|(_, args)| args.get("load_images").is_none())
    );
}
