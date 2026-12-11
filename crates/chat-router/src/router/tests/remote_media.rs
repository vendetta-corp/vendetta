//! The owner's photos and files for an agent on another machine: another
//! worker's, or any agent from the coordinator's app, whose plugin's disk no
//! agent reads. Photos go as bytes for that worker to write; files are refused.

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
fn a_document_for_an_agent_on_another_machine_is_refused_with_why() {
    for place in ["worker", "coordinator"] {
        let (_directory, harness, mut router) = claude_fixture(place);
        harness
            .lock()
            .documents
            .insert("file".into(), b"zip bytes".to_vec());
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.document = Some(remote_document("file"));
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        assert!(prompts(&harness).is_empty(), "{place}");
        assert_eq!(harness.lock().document_downloads, 0, "{place}");
        let texts = sent_texts(&harness);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("cannot reach an agent on another machine")),
            "{place}: {texts:?}"
        );
    }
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
