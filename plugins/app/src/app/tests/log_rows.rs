//! What the message log's rows draw beside their words: the files a message carried, what a
//! question asks.

use super::*;
use vendetta_chat_router::router::Home;
use vendetta_protocol::rpc::{chat_log::LogRow, conversation::GivenRow};

fn row(kind: &str, text: &str, data: Value) -> LogRow {
    LogRow {
        chat: "log-chat".into(),
        key: 4,
        kind: kind.into(),
        text: text.into(),
        data: Some(data),
        ..LogRow::default()
    }
}

/// The owner sends `kind` in `topic`, and it becomes the row `source`; its blob.
fn send(hub: &Arc<Hub>, topic: &Option<String>, kind: AttachmentKind, source: &str) -> String {
    let (mime, bytes) = match kind {
        AttachmentKind::Voice => ("audio/wav", b"RIFF-a-recording".to_vec()),
        _ => ("image/png", png(2, 3)),
    };
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: source.into(),
            device: None,
            topic: topic.clone(),
            text: None,
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: vec![Attachment {
                kind,
                mime: mime.into(),
                bytes,
                file_name: None,
                duration: matches!(kind, AttachmentKind::Voice).then_some(3),
                marks: Vec::new(),
                video: None,
            }],
            marks: Vec::new(),
        })
        .unwrap();
    let given = GivenRow {
        source: source.into(),
        ts_ms: 5,
    };
    let mut state = hub.lock();
    state.input_row(topic, &id, Some(&given));
    hub.note_sent(&state, topic, &id);
    let message = state.message_json(topic, &id).unwrap();
    message["blobs"][0]["id"].as_str().unwrap().to_owned()
}

#[test]
fn a_row_shows_the_photo_and_the_voice_the_owner_sent_after_a_restart_too() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let photo = send(&hub, &topic, AttachmentKind::Photo, "photo");
    let voice = send(&hub, &topic, AttachmentKind::Voice, "voice");
    drop((app, hub));
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    let draw = |source: &str, text: &str, files: Value| {
        let row = LogRow {
            request: Some(source.into()),
            files: serde_json::from_value(files).unwrap(),
            ..row("message", text, json!({}))
        };
        hub.log_message(&hub.lock(), &topic, &row).unwrap()
    };
    let shown = draw("photo", "", json!([]));
    assert_eq!((shown.kind, &*shown.blobs[0].id), (Kind::Image, &*photo));
    assert!(shown.blobs[0].size > 0);
    assert_eq!(
        shown.topic.as_deref(),
        Some("log-chat"),
        "in its log's chat"
    );
    // Pictures its harness stored are files of the row: not twice.
    let stored = json!([{"hash": "h", "size": 3, "media_type": "image/png"}]);
    assert!(draw("photo", "", stored).blobs.is_empty());

    let shown = draw("voice", "What it said", json!([]));
    assert_eq!((shown.kind, &*shown.blobs[0].id), (Kind::Voice, &*voice));
    assert_eq!(shown.blobs[0].duration, Some(3));
    assert_eq!(shown.transcript.as_deref(), Some("What it said"));
    assert!(shown.text.is_empty());
    // A copy removed since still says what it was.
    hub.media().remove(&voice);
    let shown = draw("voice", "What it said", json!([]));
    assert_eq!((&*shown.blobs[0].id, shown.blobs[0].size), (&*voice, 0));
    assert_eq!(shown.blobs[0].duration, Some(3));
    assert!(hub.media().was_removed(&voice));
    // One of somebody else's row has none.
    let other = draw("other", "Words", json!([]));
    assert_eq!((other.kind, other.blobs.len()), (Kind::Text, 0));
}

/// Where no bridge named the send, the row's name is all the two share.
#[test]
fn a_row_no_request_names_shows_what_all_its_messages_carried() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let draw = |source: &str| {
        let row = LogRow {
            source: Some(source.into()),
            ..row("message", "Look here", json!({}))
        };
        let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
        let blobs = shown.blobs.iter().map(|blob| blob.id.clone());
        (
            shown.kind,
            shown.text,
            shown.transcript,
            blobs.collect::<Vec<_>>(),
        )
    };
    let voice = send(&hub, &topic, AttachmentKind::Voice, "alone");
    let said = Some("Look here".to_owned());
    assert_eq!(
        draw("alone"),
        (Kind::Voice, String::new(), said, vec![voice])
    );

    let voice = send(&hub, &topic, AttachmentKind::Voice, "both");
    let photo = send(&hub, &topic, AttachmentKind::Photo, "both");
    let both = (Kind::Text, "Look here".to_owned(), None, vec![voice, photo]);
    assert_eq!(draw("both"), both);
    // Noted again, one at a time, nothing is lost or there twice.
    let state = hub.lock();
    let own = state.messages[&topic].iter();
    let ids: Vec<String> = own.map(|message| message.id.clone()).collect();
    for id in &ids {
        hub.note_sent(&state, &topic, id);
    }
    drop(state);
    assert_eq!(draw("both"), both);
}

#[test]
fn a_reply_s_row_has_its_files_and_one_that_was_not_kept_none() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let text = "Here they are";
    let anchor = vendetta_protocol::reference::reply_anchor(text);
    let mut ids = Vec::new();
    for (index, width) in [2, 3].into_iter().enumerate() {
        let image = vendetta_media::Image::from_bytes(png(width, 3)).unwrap();
        let mut media = hub.media();
        let id = (media.pin_image(&image, None, topic.as_deref(), false)).unwrap();
        let path = PathBuf::from(format!("/work/{index}.png"));
        (media.record_export(topic.as_deref(), &anchor, &path, &id)).unwrap();
        ids.push(id);
        // The root chat gave the same words with the same.
        (media.record_export(None, &anchor, &path, ids.last().unwrap())).unwrap();
    }
    let draw = |topic: &Option<String>, text: &str| {
        let row = row("reply", text, json!({}));
        let shown = hub.log_message(&hub.lock(), topic, &row).unwrap();
        shown
            .blobs
            .into_iter()
            .map(|blob| blob.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(draw(&topic, text), ids);
    assert!(draw(&topic, "Another reply").is_empty());
    assert!(draw(&None, text).is_empty(), "no app chat of it");
}

/// They are kept as each was copied, a converted video after what the reply names later.
#[test]
fn a_reply_s_row_has_its_files_in_the_order_the_reply_names_them() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let text = "![first](/work/first.png), ![second](out/second.png) and ![third](/work/third.png)";
    let anchor = vendetta_protocol::reference::reply_anchor(text);
    for (name, width) in [("third", 4), ("other", 5), ("out/second", 3), ("first", 2)] {
        let image = vendetta_media::Image::from_bytes(png(width, 3)).unwrap();
        let mut media = hub.media();
        let id = (media.pin_image(&image, None, topic.as_deref(), false)).unwrap();
        let path = PathBuf::from(format!("/work/{name}.png"));
        (media.record_export(topic.as_deref(), &anchor, &path, &id)).unwrap();
    }
    let row = row("reply", text, json!({}));
    let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
    let widths: Vec<_> = shown.blobs.iter().map(|blob| blob.width).collect();
    assert_eq!(widths, [Some(2), Some(3), Some(4), Some(5)]);
}

#[test]
fn a_question_draws_what_it_asks_and_a_tool_call_nothing() {
    let (_directory, hub, _app) = hub();
    let draw = |kind, data| hub.log_message(&hub.lock(), &None, &row(kind, "Ask", data));
    let asked = json!({"asked": "**Which color?**\n\n- Red"});
    for kind in ["question", "approval"] {
        let shown = draw(kind, asked.clone()).unwrap();
        assert_eq!(shown.text, "**Which color?**\n\n- Red");
        assert_eq!(
            (shown.from, shown.format),
            (Sender::Agent, TextFormat::Markdown)
        );
        assert!(shown.anchor.is_none(), "no link names it as a reply");
    }
    assert!(draw("question", json!({})).is_none());
    assert!(draw("tool", asked).is_none());
}

#[test]
fn spoken_notes_of_marks_have_their_recordings() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mark: wire::Mark = serde_json::from_value(json!({
        "number": 1, "blob": "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d", "at_ms": 1}))
    .unwrap();
    let item = crate::marks::Item {
        id: mark.blob.clone(),
        media: crate::marks::Media {
            kind: crate::marks::MediaKind::Video,
            width: 2,
            height: 2,
            duration_ms: Some(10),
        },
        name: "a.mp4".into(),
        sent_from: "/owned/a.mp4".into(),
        pinned: format!("kept by Vendetta ({})", mark.blob),
        tracks: Vec::new(),
    };
    let voice = crate::marks::Voice {
        message: false,
        notes: [(1, "Shorter".to_owned())].into(),
    };
    let block = crate::marks::render(std::slice::from_ref(&mark), &[item], &[], &voice);
    let id = (hub.media())
        .pin_clip(b"RIFF-a-note", "audio/wav", None, Some(2), topic.as_deref())
        .unwrap();
    let mut message = wire::Message::new(
        "1".into(),
        topic.clone(),
        Sender::Owner,
        1,
        Kind::Text,
        String::new(),
    );
    message.spoken.push(wire::Spoken {
        mark: Some(1),
        blob: hub.media().blob_ref(&id),
        transcript: None,
    });
    hub.media()
        .record_sent("marked", &message, message.kind)
        .unwrap();
    let row = LogRow {
        request: Some("marked".into()),
        ..row("message", &format!("Look\n\n{block}"), json!({}))
    };
    let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
    assert_eq!(
        (shown.kind, &*shown.text, shown.marks.len()),
        (Kind::Text, "Look", 1)
    );
    let spoken = &shown.spoken[0];
    assert_eq!(spoken.transcript.as_deref(), Some("Shorter"));
    assert_eq!(spoken.blob.as_ref().map(|blob| &*blob.id), Some(&*id));
}

/// A server at `hub.example` that `desk` runs, with a chat of the conversation `key`, and what a
/// final reply there draws: its text and its pages' names.
struct Linking {
    _directory: tempfile::TempDir,
    hub: Arc<Hub>,
    app: App,
    destination: Destination,
    topic: Option<String>,
    pages: PathBuf,
}

const LINKS_AT: &str = "https://web.example/#/at/hub.example/view/";

impl Linking {
    /// `relayed`: this is the coordinator's own app, else that of the worker `desk`.
    fn new(key: &str, relayed: bool, pages: &[&str]) -> Self {
        let (directory, hub, app) = hub();
        let folder = directory.path().join("vendetta/pages");
        fs::create_dir_all(&folder).unwrap();
        for page in pages {
            fs::write(folder.join(format!("{page}.html")), page).unwrap();
        }
        let address = match relayed {
            true => "wss://hub.example/v1",
            false => "wss://desk.example:8743/v1",
        };
        let mut app = app
            .with_web(address, Some("https://web.example"))
            .with_pages(folder.clone());
        let destination = topic(&mut app);
        let topic = destination.thread.clone();
        let mut state = hub.lock();
        let desk = wire::TopicWorker {
            id: DESK.into(),
            name: "desk".into(),
        };
        if relayed {
            state.set_own_worker(Some(desk));
            state.workers = [(DESK, "desk"), (MAC, "mac")]
                .map(|(id, name)| wire::WorkerAddress {
                    id: id.into(),
                    name: name.into(),
                    os: String::new(),
                    icon: None,
                    run: None,
                    url: Some(format!("wss://{name}.example:8743/v1")),
                    state: wire::WorkerState::Linked,
                    needs_update: false,
                    no_agents: false,
                })
                .into();
        } else {
            state.set_self_worker(Some(desk));
            state.set_worker_id(Some(DESK.into()));
            state.coordinator_app = Some("wss://hub.example/v1".into());
        }
        let ids = vec![DESK.into(), MAC.into()];
        state.set_worker_names(ids, vec!["desk".into(), "mac".into()]);
        let chat = topic.clone().unwrap();
        state.conversation_keys.insert(chat, key.into());
        drop(state);
        Self {
            _directory: directory,
            hub,
            app,
            destination,
            topic,
            pages: folder,
        }
    }

    fn draw(&self, text: &str) -> (String, Vec<String>) {
        let row = row("reply", text, json!({}));
        let shown = self.hub.log_message(&self.hub.lock(), &self.topic, &row);
        let shown = shown.unwrap();
        // Links name a reply by the words its agent wrote.
        let anchor = vendetta_protocol::reference::reply_anchor(text);
        assert_eq!(shown.anchor, Some(anchor));
        let pages = shown.blobs.iter().map(|blob| {
            let kept = crate::app::stored_page(&blob.id, &self.pages).unwrap();
            assert_eq!(
                (&*blob.mime, blob.size as usize),
                ("text/html", kept.bytes.len())
            );
            blob.file_name.clone().unwrap()
        });
        (shown.text, pages.collect())
    }

    /// The pages the live message of the same words carries.
    fn deliver(&mut self, text: &str, home: &Home) -> Vec<String> {
        let parts = self.app.render_final(text, "", home).unwrap();
        self.app.send(&self.destination, &parts[0]).unwrap();
        let state = self.hub.lock();
        let sent = state.messages[&self.topic].back().unwrap();
        let names = sent.blobs.iter().map(|blob| blob.file_name.clone());
        names.map(Option::unwrap).collect()
    }

    fn file(&self, page: &str) -> String {
        format!("file://{}/{page}.html", self.pages.display())
    }
}

const DESK: &str = "57d7de7dc0f986f4";
const MAC: &str = "67d7de7dc0f986f5";

fn on_the_mac(sandbox: Option<&str>) -> String {
    let own = vendetta_protocol::conversation_key("", "claude", 0, "", "session");
    let own = match sandbox {
        Some(name) => vendetta_protocol::sandbox_key(name, &own).unwrap(),
        None => own,
    };
    vendetta_protocol::worker_key(MAC, &own).unwrap()
}

/// The log has a reply as its agent wrote it: a page of another computer's agent is here by the name
/// the fleet has for it, however that agent linked it.
#[test]
fn a_reply_from_another_computer_shows_the_page_it_links() {
    let chat = Linking::new(&on_the_mac(None), true, &["mac~plan", "plan"]);
    let kept = chat.file("mac~plan");
    for link in [
        "file:///home/a/.local/state/vendetta/pages/plan.html",
        "https://mac.example:8743/?page=plan",
        &format!("{LINKS_AT}mac~plan"),
    ] {
        let (text, pages) = chat.draw(&format!("Done: [the plan]({link})."));
        assert_eq!(text, format!("Done: [the plan]({kept})."), "{link}");
        assert_eq!(pages, ["mac~plan"], "{link}");
    }
    let bare = chat.draw(&format!("Done: {LINKS_AT}mac~plan"));
    assert_eq!(
        bare,
        (
            format!("Done: [mac\\~plan]({kept})"),
            vec!["mac~plan".into()]
        )
    );
    // One not copied yet opens by its name.
    let later = chat.draw("[new](file:///home/a/.local/state/vendetta/pages/new.html)");
    assert_eq!(later, (format!("[new]({LINKS_AT}mac~new)"), vec![]));
}

/// Paired with a worker, whose agents link their pages at its coordinator.
#[test]
fn a_workers_own_app_shows_the_page_a_reply_links_at_the_coordinator() {
    let own = vendetta_protocol::conversation_key("", "claude", 0, "", "session");
    let chat = Linking::new(&own, false, &["plan"]);
    let (text, pages) = chat.draw(&format!("[plan]({LINKS_AT}desk~plan)"));
    assert_eq!(text, format!("[plan]({})", chat.file("plan")));
    assert_eq!(pages, ["plan"]);
}

#[test]
fn a_link_to_a_strangers_server_shows_no_page_and_stays_as_it_is() {
    for key in [on_the_mac(None), on_the_mac(Some("lab"))] {
        let kept = ["mac~plan", "plan", "mac~lab--plan"];
        let chat = Linking::new(&key, true, &kept);
        for link in [
            "https://stranger.example/?page=plan",
            "https://stranger.example/?page=mac~plan",
            "https://hub.example:8743/?page=mac~plan",
            "https://web.example/#/at/stranger.example/view/mac~plan",
            "https://hub.example/#/at/stranger.example/view/mac~plan",
        ] {
            let text = format!("[plan]({link}) {link}");
            assert_eq!(chat.draw(&text), (text, vec![]), "{key} {link}");
        }
    }
}

/// Also once its agent is gone, when only the chat's key says it ran in one.
#[test]
fn a_sandboxes_reply_shows_its_own_page_and_none_of_its_computers() {
    let kept = ["mac~plan", "plan", "mac~lab--plan", "mac~secret", "secret"];
    let mut chat = Linking::new(&on_the_mac(Some("lab")), true, &kept);
    let own = chat.draw("[plan](file:///agent/.local/state/vendetta/pages/plan.html)");
    let shown = format!("[plan]({})", chat.file("mac~lab--plan"));
    assert_eq!(own, (shown, vec!["mac~lab--plan".into()]));
    let mine = chat.file("secret");
    for link in [
        &*mine,
        &format!("{LINKS_AT}mac~secret"),
        &format!("{LINKS_AT}secret"),
    ] {
        let (text, pages) = chat.draw(&format!("[it]({link})"));
        assert!(pages.is_empty(), "{link}: {pages:?}");
        assert!(
            !text.contains("/view/mac~secret") && !text.contains(&mine),
            "{link}: {text}"
        );
    }
    // However it is written, in the log's row and in the live message.
    let home = Home {
        away: true,
        worker: Some("mac".into()),
        sandbox: Some("lab".into()),
        key: on_the_mac(Some("lab")),
        ..Home::default()
    };
    let there = format!("{LINKS_AT}mac~secret");
    for text in [
        format!("[it][r]\n\n[r]: {there}"),
        format!("[it][r]\n\n[r]: {mine}"),
        format!("[it]({})", there.replace('~', "\\~")),
        format!("```\n{there}\n```"),
        format!("[{there}](https://example.com)"),
    ] {
        assert_eq!(chat.draw(&text).1, Vec::<String>::new(), "{text}");
        assert_eq!(chat.deliver(&text, &home), Vec::<String>::new(), "{text}");
    }
    let own = format!("[plan]({})", chat.file("mac~lab--plan"));
    assert_eq!(chat.deliver(&own, &home), ["mac~lab--plan"]);
}
