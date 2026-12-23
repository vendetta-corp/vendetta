//! Media download, album flushing, resume readiness, and `post` service tests.

use super::*;
use crate::resolve::resolve_all_bindings;
use crate::runtime::turns::OpenTurns;
use crate::telegram_io::{AlbumMember, InboundMedia, ReplyTarget};
use std::path::Path;
use vendetta_protocol::rpc::conversation::AgentMessage;

const TEST_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5, 0x1c, 0x0c,
    0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc, 0xff, 0x1f, 0x00,
    0x03, 0x03, 0x02, 0x00, 0xee, 0xa3, 0x45, 0x99, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

#[test]
fn prepare_prompt_downloads_photo_and_document_into_private_cache() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let token = format!("123:{}", "a".repeat(35));
    thread::spawn(move || {
        for idx in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            // The whole request: closing with part of it unread resets the connection,
            // which can drop the answer before the client reads it.
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                let complete = text.find("\r\n\r\n").is_some_and(|end| {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    request.len() >= end + 4 + length
                });
                if n == 0 || complete {
                    break;
                }
            }
            let (ct, body): (&str, Vec<u8>) = match idx {
                0 => (
                    "application/json",
                    serde_json::to_vec(&json!({
                        "ok": true,
                        "result": {
                            "file_id": "doc-1",
                            "file_unique_id": "u-doc-1",
                            "file_size": 5,
                            "file_path": "docs/spec.txt"
                        }
                    }))
                    .unwrap(),
                ),
                1 => ("application/octet-stream", b"hello".to_vec()),
                2 => (
                    "application/json",
                    serde_json::to_vec(&json!({
                        "ok": true,
                        "result": {
                            "file_id": "photo-1",
                            "file_unique_id": "u-photo-1",
                            "file_size": TEST_PNG.len(),
                            "file_path": "photos/car.png"
                        }
                    }))
                    .unwrap(),
                ),
                _ => ("image/png", TEST_PNG.to_vec()),
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });

    let bot = BotClient::for_test(
        &token,
        &format!("http://{addr}"),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let media_dir = temp.path().join("state.media");
    let mut cache = PhotoCache::new(media_dir.clone()).unwrap();
    let media = InboundMedia {
        photos: vec![vendetta_media::RemotePhoto {
            id: "photo-1".into(),
            unique_id: "u-photo-1".into(),
            size: Some(TEST_PNG.len() as u64),
        }],
        documents: vec![crate::telegram_io::GroupDocument {
            label: "Current document".into(),
            document: vendetta_media::RemoteDocument {
                id: "doc-1".into(),
                unique_id: "u-doc-1".into(),
                size: Some(5),
                file_name: Some("spec.txt".into()),
                mime_type: Some("text/plain".into()),
                kept: false,
                video: false,
            },
            caption: None,
        }],
        voices: Vec::new(),
    };

    let prompt = prepare_prompt_with_media(
        &bot,
        &mut cache,
        "[Telegram @alice]: дай ми стил кавър",
        &media,
    )
    .unwrap();
    assert!(prompt.contains("Original filename (quoted): \"spec.txt\""));
    assert!(prompt.contains(vendetta_protocol::PHOTO_FILE_LEAD));
    assert!(prompt.contains("дай ми стил кавър"));

    let entries: Vec<_> = std::fs::read_dir(&media_dir)
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn limited_or_unknown_agent_holds_group_messages() {
    let binding: GroupBinding =
        serde_json::from_value(json!({"chat_id": -1001, "title": "^backend-api$"})).unwrap();
    let bindings = vec![&binding];
    for (state, busy) in [
        ("input", false),
        ("idle", false),
        ("limited", true),
        ("unknown", true),
        ("running", true),
    ] {
        let agent: AgentInfo = serde_json::from_value(sample_agent(state, false)).unwrap();
        let resolved = resolve_all_bindings(&bindings, &[agent], &[]);
        assert_eq!(
            binding_busy(&resolved.per_binding[0], &resolved, &OpenTurns::default()),
            busy,
            "{state}"
        );
    }
}

/// A worker no test here reaches.
struct NullWorker;

impl WorkerClient for NullWorker {
    fn subscribe(&self, _: &[Topic]) -> Result<()> {
        unreachable!()
    }
    fn call(&self, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn call_timeout(&self, _: &str, _: Value, _: Duration) -> Result<Value> {
        unreachable!()
    }
    fn next_event(&self, _: Duration) -> Result<Option<Event>> {
        unreachable!()
    }
    fn drain_events(&self) -> Result<Vec<Event>> {
        unreachable!()
    }
    fn closed(&self) -> bool {
        false
    }
}

#[test]
fn flush_pending_albums_gathers_addressed_and_drops_unaddressed() {
    let token = format!("123:{}", "a".repeat(35));
    let bot = BotClient::for_test(
        &token,
        "http://127.0.0.1:1",
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let settings: Settings = serde_json::from_value(json!({
        "token": {"env": "UNUSED"},
        "allowed_user_ids": [42],
        "groups": [{
            "chat_id": -1001,
            "title": "worker"
        }]
    }))
    .unwrap();
    let mut agent: AgentInfo = serde_json::from_value(sample_agent("idle", false)).unwrap();
    agent.title = "worker".into();
    let agents = vec![agent];
    let resolved = resolve_current(&settings, &agents, &[]);
    let cursors = HashMap::new();
    let mut pending_albums = HashMap::new();
    let now = Instant::now();
    let old = now - Duration::from_secs(5);

    // Unaddressed album -> silently dropped.
    pending_albums.insert(
        (-1001, None, 42, "unaddressed".into()),
        PendingAlbum {
            first: old,
            last: old,
            first_message_id: 10,
            addressed_message_id: None,
            message_ids: vec![10],
            members: vec![AlbumMember {
                media_group_id: "unaddressed".into(),
                addressed: false,
                sender: "@alice".into(),
                caption: String::new(),
                quoted_reply: None,
                photo: Some(vendetta_media::RemotePhoto {
                    id: "p0".into(),
                    unique_id: "u0".into(),
                    size: None,
                }),
                document: None,
                reply_photo: None,
                reply_document: None,
                reply_caption: None,
            }],
        },
    );

    // Addressed 2-photo album -> flushed as one ActionJob::DeliverPrompt.
    pending_albums.insert(
        (-1001, Some(77), 42, "addressed".into()),
        PendingAlbum {
            first: old,
            last: old,
            first_message_id: 20,
            addressed_message_id: Some(20),
            message_ids: vec![20, 21],
            members: vec![
                AlbumMember {
                    media_group_id: "addressed".into(),
                    addressed: true,
                    sender: "@alice".into(),
                    caption: "check both".into(),
                    quoted_reply: None,
                    photo: Some(vendetta_media::RemotePhoto {
                        id: "p1".into(),
                        unique_id: "u1".into(),
                        size: None,
                    }),
                    document: None,
                    reply_photo: None,
                    reply_document: None,
                    reply_caption: None,
                },
                AlbumMember {
                    media_group_id: "addressed".into(),
                    addressed: false,
                    sender: "@alice".into(),
                    caption: String::new(),
                    quoted_reply: None,
                    photo: Some(vendetta_media::RemotePhoto {
                        id: "p2".into(),
                        unique_id: "u2".into(),
                        size: None,
                    }),
                    document: None,
                    reply_photo: None,
                    reply_document: None,
                    reply_caption: None,
                },
            ],
        },
    );

    let mut in_flight = HashSet::new();
    let mut active_turns = OpenTurns::default();
    let mut outbound_queue = VecDeque::new();
    let (action_tx, action_rx) = mpsc::channel();

    let mut waiting = Waiting::default();
    flush_pending_albums(
        &mut crate::runtime::prompts::PromptDispatch {
            feed: &NullWorker,
            bot: &bot,
            resolved: &resolved,
            in_flight_keys: &mut in_flight,
            active_turns: &mut active_turns,
            waiting: &mut waiting,
            action_tx: &action_tx,
        },
        &settings,
        &cursors,
        &mut pending_albums,
        &mut outbound_queue,
        crate::runtime::prompts::AlbumWindow {
            quiet: ALBUM_QUIET,
            deadline: ALBUM_DEADLINE,
            now,
        },
    );

    assert!(pending_albums.is_empty());
    let job = action_rx.try_recv().expect("expected one album job");
    assert!(action_rx.try_recv().is_err());
    match job {
        ActionJob::DeliverPrompt {
            thread_id,
            message_id,
            prompt_text,
            media,
            ..
        } => {
            assert_eq!(thread_id, Some(77));
            assert_eq!(message_id, 20);
            assert_eq!(prompt_text, "[Telegram @alice]: check both");
            assert_eq!(media.photos.len(), 2);
            assert_eq!(media.photos[0].id, "p1");
            assert_eq!(media.photos[1].id, "p2");
        }
    }
}

/// Where the replies of these tests go.
const TOPIC: ReplyTarget = ReplyTarget {
    chat_id: -1001,
    thread_id: Some(77),
    reply_to_message_id: Some(55),
};

fn answer(text: &str) -> AgentMessage {
    AgentMessage {
        text: text.to_owned(),
        ..Default::default()
    }
}

/// `text` with an image of its own.
fn answer_with_image(text: &str) -> AgentMessage {
    use base64::{Engine, engine::general_purpose::STANDARD};
    AgentMessage {
        images: vec![vendetta_protocol::MessageImage {
            mime_type: "image/png".into(),
            data: STANDARD.encode(TEST_PNG),
        }],
        ..answer(text)
    }
}

/// What a reply puts in the group: each send by its kind, a note by its text.
fn media_of(message: &AgentMessage, files: Files<'_>, local_root: Option<&Path>) -> Vec<String> {
    let mut queue = VecDeque::new();
    let any = enqueue_reply_media(&mut queue, TOPIC, message, files, local_root);
    assert_eq!(any, !queue.is_empty());
    queue
        .into_iter()
        .map(|send| match send.payload {
            OutboundPayload::Photo(_) => "photo".to_owned(),
            OutboundPayload::MediaGroup(images) => format!("{} photos", images.len()),
            OutboundPayload::Chunk(chunk) => chunk.text,
            OutboundPayload::Document { name, .. } => name,
            _ => "other".to_owned(),
        })
        .collect()
}

#[test]
fn an_answers_own_images_are_posted_but_never_out_of_a_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), TEST_PNG).unwrap();
    let here = Files::Here(dir.path());
    let linked = "![one](a.png)";
    assert_eq!(media_of(&answer_with_image(""), here, None), ["photo"]);
    assert_eq!(
        media_of(&answer_with_image(linked), here, None),
        ["2 photos"]
    );
    let kept = ["Images and files stay in the project sandbox and were not attached."];
    for text in ["", linked] {
        assert_eq!(
            media_of(&answer_with_image(text), Files::Sandbox, None),
            kept
        );
    }
    let mut broken = answer_with_image("");
    broken.images[0].data = "not base64".into();
    let note = ["Couldn't attach an image: unreadable file"];
    assert_eq!(media_of(&broken, here, None), note);
}

#[test]
fn an_agent_on_another_computer_gives_its_images_and_none_of_this_ones_files() {
    let dir = tempfile::tempdir().unwrap();
    let (image, report) = (dir.path().join("a.png"), dir.path().join("report.pdf"));
    std::fs::write(&image, TEST_PNG).unwrap();
    std::fs::write(&report, b"%PDF-1.4\n").unwrap();
    let text = format!(
        "![one]({})\n[Report]({})",
        image.display(),
        report.display()
    );
    let note = "Linked files are on another computer and were not attached.";
    assert_eq!(media_of(&answer(&text), Files::Away, None), [note]);
    let given = media_of(&answer_with_image(&text), Files::Away, None);
    assert_eq!(given, ["photo", note]);
    let unread = AgentMessage {
        images_error: Some("gone".into()),
        ..answer("![one](/x/a.png)")
    };
    let note = ["Couldn't attach the linked images: unreadable"];
    assert_eq!(media_of(&unread, Files::Away, None), note);
}

#[test]
fn local_images_come_from_the_agents_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("shot.png"), TEST_PNG).unwrap();
    let message = answer("![shot](local://shot.png)");
    let here = Files::Here(Path::new("/nonexistent"));
    assert_eq!(media_of(&message, here, Some(dir.path())), ["photo"]);
    let note = ["Couldn't attach shot.png: unreadable file"];
    assert_eq!(media_of(&message, here, None), note);
}

#[test]
fn more_files_than_a_reply_may_link_are_said_not_to_be_attached() {
    let dir = tempfile::tempdir().unwrap();
    let most = vendetta_media::file::MAX_FILES;
    let link = |n: usize| {
        let path = dir.path().join(format!("{n}.pdf"));
        std::fs::write(&path, b"%PDF-1.4\n").unwrap();
        format!("[Report {n}]({})\n", path.display())
    };
    let text: String = (0..=most).map(link).collect();
    let note = [format!(
        "Couldn't attach the files: more than {most} linked"
    )];
    assert_eq!(
        media_of(&answer(&text), Files::Here(dir.path()), None),
        note
    );
}

#[test]
fn enqueue_reply_media_handles_single_photo_album_and_documents() {
    let dir = tempfile::tempdir().unwrap();
    let img1 = dir.path().join("a.png");
    let img2 = dir.path().join("b.png");
    let pdf = dir.path().join("report.pdf");
    let docx = dir.path().join("brief.docx");
    let mp4 = dir.path().join("clip.mp4");
    let mp3 = dir.path().join("voice.mp3");
    std::fs::write(&img1, TEST_PNG).unwrap();
    std::fs::write(&img2, TEST_PNG).unwrap();
    std::fs::write(&pdf, b"%PDF-1.4\n").unwrap();
    std::fs::write(&docx, b"PK\x03\x04").unwrap();
    std::fs::write(&mp4, b"\x00\x00\x00\x18ftypmp42").unwrap();
    std::fs::write(&mp3, b"ID3\x03\x00").unwrap();

    // Single image + video + audio + PDF + DOCX -> Photo + Video + Audio + 2 Documents
    // (Documents use absolute paths per vendetta_media::video::media_reference_path rules.)
    let mut queue = VecDeque::new();
    let body = format!(
        "Here:\n![one](a.png)\n[Clip](clip.mp4)\n[Track](voice.mp3)\n[Report]({})\n[Brief]({})",
        pdf.display(),
        docx.display()
    );
    assert!(enqueue_reply_media(
        &mut queue,
        TOPIC,
        &answer(&body),
        Files::Here(dir.path()),
        None,
    ));
    assert_eq!(queue.len(), 5);
    assert!(matches!(queue[0].payload, OutboundPayload::Photo(_)));
    assert_eq!(queue[0].thread_id, Some(77));
    assert_eq!(queue[0].reply_to_message_id, Some(55));
    assert!(matches!(queue[1].payload, OutboundPayload::Video { .. }));
    assert!(matches!(queue[2].payload, OutboundPayload::Audio { .. }));
    assert!(matches!(queue[3].payload, OutboundPayload::Document { .. }));
    assert!(matches!(queue[4].payload, OutboundPayload::Document { .. }));

    // Two images -> MediaGroup
    let mut queue2 = VecDeque::new();
    let body2 = "![one](a.png)\n![two](b.png)";
    assert!(enqueue_reply_media(
        &mut queue2,
        TOPIC,
        &answer(body2),
        Files::Here(dir.path()),
        None,
    ));
    assert_eq!(queue2.len(), 1);
    match &queue2[0].payload {
        OutboundPayload::MediaGroup(imgs) => assert_eq!(imgs.len(), 2),
        _ => panic!("expected MediaGroup"),
    }

    // Sandboxed agent -> never reads host files, sends short notice instead.
    let mut sandbox_queue = VecDeque::new();
    assert!(enqueue_reply_media(
        &mut sandbox_queue,
        TOPIC,
        &answer(&body),
        Files::Sandbox,
        None,
    ));
    assert_eq!(sandbox_queue.len(), 1);
    match &sandbox_queue[0].payload {
        OutboundPayload::Chunk(chunk) => {
            assert_eq!(
                chunk.text,
                "Images and files stay in the project sandbox and were not attached."
            );
        }
        _ => panic!("expected Chunk notice for sandboxed agent"),
    }
    let mut sandbox_plain = VecDeque::new();
    assert!(!enqueue_reply_media(
        &mut sandbox_plain,
        TOPIC,
        &answer("plain text without links"),
        Files::Sandbox,
        None,
    ));
    assert!(sandbox_plain.is_empty());
}

#[test]
fn prompt_to_exited_agent_waits_for_ready_shows_typing_and_delivers() {
    let harness = TestHarness::start(
        MockControlState {
            agents: Vec::new(),
            history: vec![sample_history_entry()],
            // Resumed agent starts in `unknown` state before becoming `input` ready.
            resume_into_agent: Some(sample_agent("unknown", false)),
            scripted_agent_polls: VecDeque::from([
                vec![sample_agent("unknown", false)],
                vec![sample_agent("unknown", false)],
                vec![sample_agent("input", false)],
            ]),
            append_reply_on_prompt: Some(
                json!({"id": "m-resumed", "text": "resumed and delivered", "schedule_run": null}),
            ),
            messages: vec![json!({"id": "old-0", "text": "old", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 71,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot please resume",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let chat_actions = harness.bot_state.lock().chat_actions.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    let resume_calls = harness.ctrl_state.lock().resume_calls;
    harness.finish();

    assert_eq!(resume_calls, 1);
    assert_eq!(prompts.len(), 1);
    assert!(
        chat_actions
            .iter()
            .any(|a| a["chat_id"] == -1001 && a["action"] == "typing"),
        "typing action must be sent while waiting for resumed agent: {chat_actions:?}"
    );
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "resumed and delivered");
    assert_eq!(sent[0]["reply_to_message_id"], 71);
}

#[test]
fn transient_unknown_state_after_resume_retries_and_delivers() {
    let harness = TestHarness::start(
        MockControlState {
            agents: Vec::new(),
            history: vec![sample_history_entry()],
            resume_into_agent: Some(sample_agent("input", false)),
            // First plugin_prompt hits a transient unknown_state race; retry succeeds.
            reject_prompt_reason: Some("unknown_state".into()),
            append_reply_on_prompt: Some(
                json!({"id": "m-retry", "text": "delivered after retry", "schedule_run": null}),
            ),
            messages: vec![json!({"id": "old-0", "text": "old", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 72,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot retry race",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    harness.finish();

    assert_eq!(
        prompts.len(),
        2,
        "transient unknown_state after resume must be retried"
    );
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "delivered after retry");
}

#[test]
fn resumed_agent_approval_pending_holds_prompt_until_approved() {
    let harness = TestHarness::start(
        MockControlState {
            agents: Vec::new(),
            history: vec![sample_history_entry()],
            resume_into_agent: Some(sample_agent("approval", false)),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 73,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot blocked",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 73 && r["reaction"][0]["emoji"] == "👀")
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        harness.ctrl_state.lock().prompts.is_empty(),
        "approval-pending resumed agent must not receive PluginPrompt"
    );

    // Approved: the waiting message goes.
    harness.ctrl_state.lock().agents = vec![sample_agent("input", false)];
    harness.emit_event(1, Event::Agents);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && harness.ctrl_state.lock().prompts.is_empty() {
        thread::sleep(Duration::from_millis(20));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    harness.finish();

    assert_eq!(prompts.len(), 1);
    assert!(sent.is_empty(), "the group is told nothing: {sent:?}");
}

#[test]
fn enqueue_reply_media_posts_note_when_linked_file_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let missing_img = dir.path().join("delivered-m3h-cover.jpg");
    let missing_doc = dir.path().join("report.pdf");
    let body = format!(
        "Here is the cover ![cover]({}) and [report]({}).",
        missing_img.display(),
        missing_doc.display()
    );
    let mut queue = VecDeque::new();
    assert!(enqueue_reply_media(
        &mut queue,
        TOPIC,
        &answer(&body),
        Files::Here(dir.path()),
        None,
    ));
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].chat_id, -1001);
    assert_eq!(queue[0].thread_id, Some(77));
    assert_eq!(queue[0].reply_to_message_id, Some(55));
    match &queue[0].payload {
        OutboundPayload::Chunk(chunk) => {
            assert_eq!(
                chunk.text,
                "Couldn't attach delivered-m3h-cover.jpg: file not found\nCouldn't attach report.pdf: file not found"
            );
        }
        _ => panic!("expected Chunk note for missing reply attachments"),
    }
}

#[test]
fn non_group_turn_then_group_turn_with_late_transcript_after_idle_delivers_reply() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    // 1. Another agent prompts the bound agent directly and the agent replies.
    let polls_before_direct = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("running", false)];
    harness.emit_event(1, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().list_agents_calls == polls_before_direct
    {
        thread::sleep(Duration::from_millis(15));
    }

    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("input", false)];
        c.messages.push(json!({
            "id": "m-direct",
            "text": "non-group direct reply",
            "schedule_run": null
        }));
    }
    harness.emit_event(2, Event::Agents);
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(harness.bot_state.lock().sent_messages.is_empty());

    // 2. Group member prompts the bound agent; agent accepts and starts running.
    harness.bot_state.lock().updates.push(json!({
        "update_id": 1,
        "message": {
            "message_id": 80,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000002,
            "text": "@grp_bot добави го към запитванията",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 80 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }

    // Agent runs, then transitions to `input` BEFORE its transcript flushes the reply.
    let polls_before_running = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("running", false)];
    harness.emit_event(4, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().list_agents_calls == polls_before_running
    {
        thread::sleep(Duration::from_millis(15));
    }

    let polls_before_idle = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("input", false)];
    harness.emit_event(5, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().list_agents_calls == polls_before_idle
    {
        thread::sleep(Duration::from_millis(15));
    }

    // 3. Late Event::Transcript arrives with the group reply after State::Input was already seen.
    harness.ctrl_state.lock().messages.push(json!({
        "id": "m-group",
        "text": "Добавено е към запитванията.",
        "schedule_run": null
    }));
    harness.emit_event(
        6,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "Добавено е към запитванията.");
    assert_eq!(sent[0]["reply_to_message_id"], 80);
}

#[test]
fn service_post_sends_markdown_and_local_files_to_bound_group_and_topic() {
    let tmp_files = tempfile::tempdir().unwrap();
    let img_path = tmp_files.path().join("chart.png");
    let doc_path = tmp_files.path().join("summary.pdf");
    std::fs::write(&img_path, TEST_PNG).unwrap();
    std::fs::write(&doc_path, b"%PDF-1.4 test\n").unwrap();

    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..Default::default()
        },
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let registered = harness.ctrl_state.lock().registered_services.clone();
    assert!(
        registered.is_some(),
        "plugin must register telegram-group service"
    );
    let services = &registered.unwrap()["services"];
    assert_eq!(services[0]["name"], "telegram-group");
    assert_eq!(services[0]["methods"][0]["name"], "post");
    assert_eq!(services[0]["methods"][0]["callers"], json!(["any"]));

    harness.ctrl_state.lock().pending_service_calls.insert(
        77,
        json!({
            "call": 77,
            "service": "telegram-group",
            "method": "post",
            "args": {
                "chat": -1001,
                "topic": 555,
                "text": "**Update:** deployed",
                "files": [img_path, doc_path]
            },
            "caller": {"kind": "any"},
            "deadline_ms": 9999999999999u64
        }),
    );
    harness.emit_event(
        1,
        Event::ServiceCall {
            call: 77,
            service: PLUGIN.into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().service_replies.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    let replies = harness.ctrl_state.lock().service_replies.clone();
    let sent_msgs = harness.bot_state.lock().sent_messages.clone();
    let sent_photos = harness.bot_state.lock().sent_photos.clone();
    let sent_docs = harness.bot_state.lock().sent_documents.clone();
    harness.finish();

    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["call"], 77);
    assert_eq!(replies[0]["result"]["ok"], true);
    assert_eq!(replies[0]["result"]["chat"], -1001);
    assert_eq!(replies[0]["result"]["topic"], 555);
    assert_eq!(replies[0]["result"]["sent"], 3);

    assert_eq!(sent_msgs.len(), 1);
    assert_eq!(sent_msgs[0]["chat_id"], -1001);
    assert_eq!(sent_msgs[0]["message_thread_id"], 555);
    assert_eq!(sent_msgs[0]["text"], "Update: deployed");

    assert_eq!(sent_photos.len(), 1);
    assert!(sent_photos[0].contains("-1001"));
    assert!(sent_photos[0].contains("555"));

    assert_eq!(sent_docs.len(), 1);
    assert!(sent_docs[0].contains("-1001"));
    assert!(sent_docs[0].contains("555"));
    assert!(sent_docs[0].contains("summary.pdf"));
}

#[test]
fn service_post_rejects_unbound_chat_and_missing_files() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..Default::default()
        },
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    harness.ctrl_state.lock().pending_service_calls.insert(
        81,
        json!({
            "call": 81,
            "service": "telegram-group",
            "method": "post",
            "args": {"chat": -9999, "text": "hello"},
            "caller": {"kind": "any"},
            "deadline_ms": 9999999999999u64
        }),
    );
    harness.ctrl_state.lock().pending_service_calls.insert(
        82,
        json!({
            "call": 82,
            "service": "telegram-group",
            "method": "post",
            "args": {"chat": -1001, "files": ["/tmp/definitely-missing-vendetta-file.txt"]},
            "caller": {"kind": "any"},
            "deadline_ms": 9999999999999u64
        }),
    );
    harness.emit_event(
        1,
        Event::ServiceCall {
            call: 81,
            service: PLUGIN.into(),
        },
    );
    harness.emit_event(
        2,
        Event::ServiceCall {
            call: 82,
            service: PLUGIN.into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().service_replies.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }

    let replies = harness.ctrl_state.lock().service_replies.clone();
    let sent_msgs = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(replies.len(), 2);
    assert!(
        replies[0]["error"]
            .as_str()
            .is_some_and(|e| e.contains("not a bound Telegram group")),
        "expected unbound chat error: {:?}",
        replies[0]
    );
    assert!(
        replies[1]["error"]
            .as_str()
            .is_some_and(|e| e.contains("read file")),
        "expected missing file error: {:?}",
        replies[1]
    );
    assert!(sent_msgs.is_empty());
}

#[test]
fn new_busy_turn_during_finishing_grace_retires_group_turn_and_does_not_leak() {
    let harness = TestHarness::start(
        MockControlState {
            transcript: Some(Vec::new()),
            agents: vec![sample_agent("input", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 90,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot run silent task",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 90 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }

    // Group turn runs (`Running`), then finishes (`Input`) with no reply yet (enters FINISHING_TURN_GRACE).
    seen_as(&harness, 1, "running");

    let polls_before_idle = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("input", false)];
    harness.emit_event(2, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().list_agents_calls == polls_before_idle
    {
        thread::sleep(Duration::from_millis(15));
    }

    // Within FINISHING_TURN_GRACE, a new busy turn (owner's private prompt) starts.
    let polls_before_owner_running = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("running", false)];
    harness.emit_event(3, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().list_agents_calls == polls_before_owner_running
    {
        thread::sleep(Duration::from_millis(15));
    }

    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("input", false)];
        owner_sends(&mut c, "a private prompt", Some("owner private reply"));
    }
    harness.emit_event(4, Event::Agents);
    harness.emit_event(
        5,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 2 {
        thread::sleep(Duration::from_millis(15));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert!(
        !sent.iter().any(|m| {
            m["text"]
                .as_str()
                .is_some_and(|t| t.contains("owner private reply"))
        }),
        "new busy turn during FINISHING_TURN_GRACE must not leak to group: {sent:?}"
    );
}
