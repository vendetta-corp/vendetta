//! Pages replies link, their state, and pins.
use super::*;

/// Runs `write` on `path`, then dates the file a second past its old time,
/// so the change shows whatever the file system's clock resolution.
fn rewritten<T>(path: &Path, write: impl FnOnce() -> T) -> T {
    let before = fs::metadata(path).unwrap().modified().unwrap();
    let written = write();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before + Duration::from_secs(1))
        .unwrap();
    written
}

#[test]
fn replies_carry_linked_pages_from_the_pages_folder_only() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(
        pages.join("tcp handshake.html"),
        "<html><body>TCP</body></html>",
    )
    .unwrap();
    std::fs::write(directory.path().join("outside.html"), "<html>secret</html>").unwrap();
    std::fs::write(pages.join("notes.txt"), "text").unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    let mut app = app.with_pages(pages.clone());
    let destination = topic(&mut app);
    let reply = format!(
        "Here it is: [TCP](file://{}) and [also](<{}>), not [this]({}), [that]({}), or [escape]({}).",
        pages.join("tcp%20handshake.html").display(),
        pages.join("tcp handshake.html").display(),
        directory.path().join("outside.html").display(),
        pages.join("notes.txt").display(),
        pages.join("escape.html").display(),
    );
    let rendered = app.render(&reply, Format::Markdown).unwrap();
    let linked = rendered.last().unwrap().payload["pages"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(linked.len(), 1, "{linked:?}");
    assert!(
        !rendered[0].payload.to_string().contains("<html>"),
        "only paths reach the router"
    );
    app.send(&destination, rendered.last().unwrap()).unwrap();
    let state = hub.lock();
    let message = serde_json::to_value(state.messages.values().flatten().last().unwrap()).unwrap();
    let blob = &message["blobs"][0];
    assert_eq!(blob["mime"], "text/html");
    assert_eq!(blob["file_name"], "tcp handshake");
    let stored = state.blobs.get(blob["id"].as_str().unwrap()).unwrap();
    assert_eq!(stored.bytes.as_slice(), b"<html><body>TCP</body></html>");
    assert!(!stored.owner);
    // A server that no longer holds the page reads it again from the folder,
    // until the file changes.
    let id = blob["id"].as_str().unwrap();
    let again = crate::app::stored_page(id, &pages).unwrap();
    assert_eq!(again.bytes.as_slice(), b"<html><body>TCP</body></html>");
    assert_eq!(again.file_name.as_deref(), Some("tcp handshake"));
    std::fs::write(pages.join("tcp handshake.html"), "<html>changed</html>").unwrap();
    assert!(crate::app::stored_page(id, &pages).is_none());
    assert!(crate::app::stored_page("p0011223344556677.escape", &pages).is_none());
    // Plain replies never look for pages.
    drop(state);
    assert!(
        app.render(&reply, Format::Plain).unwrap()[0]
            .payload
            .get("pages")
            .is_none()
    );
}

#[test]
fn page_titles_come_from_the_head_or_the_file_name() {
    let title = |html: &str| page_title(html.as_bytes(), "2026-10-29-arms-delts_core");
    assert_eq!(
        title("<html><head><TITLE>\n Arms &amp; Delts &#43; Core &#x2014; Thu\n</TITLE></head>"),
        "Arms & Delts + Core — Thu"
    );
    assert_eq!(
        title("<title lang=\"en\">A&nbsp;&unknown; B</title>"),
        "A &unknown; B"
    );
    assert_eq!(
        title("<head></head><body><svg><title>Tooltip</title></svg></body>"),
        "Arms delts core",
        "an SVG's title is not the page's"
    );
    assert_eq!(title("<titlebar>x</titlebar>"), "Arms delts core");
    assert_eq!(title("<title>  </title>"), "Arms delts core");
    assert_eq!(
        title(&format!("<title>{}</title>", "x".repeat(500))).len(),
        120
    );
    assert_eq!(page_title(b"", "notes"), "Notes");
    assert_eq!(page_title(b"", "2026-10-29"), "2026 10 29");
    assert_eq!(page_title(b"", "-"), "-");
}

#[test]
fn blob_ids_name_pages_inside_the_folder_only() {
    assert_eq!(
        page_name("p0011223344556677.tcp handshake"),
        Some("tcp handshake")
    );
    assert_eq!(page_name("p0011223344556677.a.b"), Some("a.b"));
    for bad in [
        "p0011223344556677.",
        "p0011223344556677..hidden",
        "p0011223344556677.a/b",
        "p001122334455667.short",
        "pGG11223344556677.hex",
        "b0011223344556677.x",
        "avatar-x",
    ] {
        assert_eq!(page_name(bad), None, "{bad}");
    }
    for end in wire::LINE_BREAKS {
        let bad = format!("p0011223344556677.a{end}b");
        assert_eq!(page_name(&bad), None, "{bad:?}");
    }
}

#[test]
fn pinned_pages_persist_follow_their_files_and_stop_at_ten() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let chat = topic(&mut app).thread.unwrap();
    let first = write_page(
        &pages,
        "2026-10-29-arms",
        "<head><title>Arms &amp; Delts</title></head>",
    );
    hub.lock().pin_page(&chat, &first).unwrap();
    let pin = json!({"page": "2026-10-29-arms", "title": "Arms & Delts", "blob": first});
    assert_eq!(last_topic(&hub)["pins"], json!([pin]));
    // Pinning again changes nothing, and still answers with the topic.
    let seq = hub.lock().seq;
    hub.lock().pin_page(&chat, &first).unwrap();
    assert_eq!(hub.lock().seq, seq + 1);
    assert_eq!(last_topic(&hub)["pins"], json!([pin]));
    assert!(
        hub.lock()
            .pin_page(&chat, "p0011223344556677.missing")
            .is_err()
    );
    assert!(hub.lock().pin_page("t1", &first).is_err());

    // Pins persist with the chat as page names.
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains("\"pins\":[\"2026-10-29-arms\"]"), "{raw}");
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    reopened.lock().pages = pages.clone();
    assert_eq!(
        reopened.lock().snapshot_json()["topics"][0]["pins"],
        json!([pin])
    );

    // A rewritten page gets a new blob, which fetches its current content;
    // any of its blob IDs still names the page.
    let second = rewritten(&pages.join("2026-10-29-arms.html"), || {
        write_page(&pages, "2026-10-29-arms", "<title>Arms, logged</title>")
    });
    assert_ne!(first, second);
    let seq = hub.lock().seq;
    app.poll(None, &[], &[]).unwrap();
    assert_eq!(hub.lock().seq, seq + 1, "a rewrite is announced once");
    assert_eq!(
        last_topic(&hub)["pins"],
        json!([{"page": "2026-10-29-arms", "title": "Arms, logged", "blob": second}])
    );
    app.poll(None, &[], &[]).unwrap();
    assert_eq!(hub.lock().seq, seq + 1);
    assert_eq!(
        stored_page(&second, &pages).unwrap().bytes.as_slice(),
        b"<title>Arms, logged</title>"
    );
    assert!(stored_page(&first, &pages).is_none());
    hub.lock().pin_page(&chat, &first).unwrap();
    assert_eq!(last_topic(&hub)["pins"].as_array().unwrap().len(), 1);

    // At most ten; a page whose file is gone drops out and makes room.
    let blobs: Vec<String> = (1..=10)
        .map(|index| write_page(&pages, &format!("page-{index}"), "<title>x</title>"))
        .collect();
    for blob in &blobs[..9] {
        hub.lock().pin_page(&chat, blob).unwrap();
    }
    let full = hub.lock().pin_page(&chat, &blobs[9]).unwrap_err();
    assert!(full.to_string().contains("at most ten"), "{full}");
    fs::remove_file(pages.join("page-3.html")).unwrap();
    app.poll(None, &[], &[]).unwrap();
    let shown: Vec<Value> = last_topic(&hub)["pins"].as_array().unwrap().clone();
    assert_eq!(shown.len(), 9);
    assert!(shown.iter().all(|pin| pin["page"] != "page-3"));
    hub.lock().pin_page(&chat, &blobs[9]).unwrap();
    let shown = last_topic(&hub)["pins"].as_array().unwrap().clone();
    assert_eq!(shown.len(), 10);
    assert_eq!(shown[0]["page"], "2026-10-29-arms");
    assert_eq!(shown[9]["page"], "page-10");

    // Unpinning by name, and deleting the chat, drop pins.
    hub.lock().unpin_page(&chat, "2026-10-29-arms").unwrap();
    assert_eq!(last_topic(&hub)["pins"][0]["page"], "page-1");
    hub.lock().unpin_page(&chat, "not-pinned").unwrap();
    let destination = hub.lock().destination(Some(&chat)).unwrap();
    app.delete_topic(&destination).unwrap();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(!raw.contains("page-1"), "{raw}");
    assert!(hub.lock().pin_page(&chat, &blobs[0]).is_err());
}

#[test]
fn page_state_loads_saves_and_stays_beside_its_page() {
    let directory = tempfile::tempdir().unwrap();
    let pages = directory.path().join("pages");
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    assert_eq!(load_page_state(&pages, &blob).unwrap(), Value::Null);
    let data = json!({"sets": [{"exercise": "EZ curl", "kg": 32.5, "reps": 12}]});
    save_page_state(&pages, &blob, &data).unwrap();
    assert_eq!(load_page_state(&pages, &blob).unwrap(), data);
    let file = pages.join("tracker.state.json");
    assert_eq!(fs::read(&file).unwrap(), serde_json::to_vec(&data).unwrap());
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Any blob ID of the page reaches the same state, also after a rewrite.
    write_page(&pages, "tracker", "<title>Tracker v2</title>");
    assert_eq!(load_page_state(&pages, &blob).unwrap(), data);
    // The agent may write it too, as an ordinary file.
    fs::write(&file, "{\"next\": \"35x10\"}").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load_page_state(&pages, &blob).unwrap(),
        json!({"next": "35x10"})
    );
    fs::write(&file, "{not json").unwrap();
    assert!(load_page_state(&pages, &blob).is_err());

    let large = json!({"text": "x".repeat(MAX_PAGE_STATE)});
    let error = save_page_state(&pages, &blob, &large).unwrap_err();
    assert!(error.to_string().contains("256 KiB"), "{error}");
    fs::write(&file, serde_json::to_vec(&large).unwrap()).unwrap();
    assert!(load_page_state(&pages, &blob).is_err());

    // Only pages inside the folder have state.
    fs::write(directory.path().join("outside.html"), "<title>x</title>").unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    for refused in [
        "p0011223344556677.escape",
        "p0011223344556677.missing",
        "p0011223344556677../outside",
        "not-a-page",
    ] {
        assert!(load_page_state(&pages, refused).is_err(), "{refused}");
        assert!(
            save_page_state(&pages, refused, &json!(1)).is_err(),
            "{refused}"
        );
    }
    assert!(!directory.path().join("outside.state.json").exists());
    assert!(!pages.join("escape.state.json").exists());
    // A state file that is a link is never followed.
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(directory.path().join("outside.html"), &file).unwrap();
    assert!(load_page_state(&pages, &blob).is_err());
    let leftovers: Vec<_> = fs::read_dir(&pages)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn pages_send_text_with_their_title_and_file() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let chat = topic(&mut app).thread.unwrap();
    let blob = write_page(&pages, "2026-10-29-arms", "<title>Arms + Core</title>");
    let input = |text: Option<&str>, page: &str| OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "from-page".into(),
        device: None,
        topic: Some(chat.clone()),
        text: text.map(str::to_owned),
        reply_to: None,
        progress_item: None,
        attachments: Vec::new(),
        page: Some(page.into()),
        marks: Vec::new(),
    };
    let id = hub.submit(input(Some("EZ curl 32.5x12"), &blob)).unwrap();
    let state = hub.lock();
    let message = state.message_json(&Some(chat.clone()), &id).unwrap();
    assert_eq!(message["page"], "Arms + Core");
    assert_eq!(message["text"], "EZ curl 32.5x12");
    assert_eq!(message["from"], "owner");
    let path = fs::canonicalize(pages.join("2026-10-29-arms.html")).unwrap();
    assert_eq!(
        state.incoming.back().unwrap().text.as_deref(),
        Some(
            format!(
                "Sent from the Vendetta page \"Arms + Core\" ({}):\nEZ curl 32.5x12",
                path.display()
            )
            .as_str()
        )
    );
    drop(state);
    assert!(hub.submit(input(None, &blob)).is_err());
    assert!(
        hub.submit(input(Some("x"), "p0011223344556677.missing"))
            .is_err()
    );
    assert!(hub.submit(input(Some("x"), "b123")).is_err());
    // An ordinary message has no page.
    let plain = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            page: None,
            ..input(Some("plain"), &blob)
        })
        .unwrap();
    assert!(
        hub.lock()
            .message_json(&Some(chat), &plain)
            .unwrap()
            .get("page")
            .is_none()
    );
}

/// The copy of a page made on another worker, or in a sandbox, is named to its
/// agent as that agent has it.
#[test]
fn a_page_made_elsewhere_is_named_to_its_agent_by_its_own_file() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let chat = topic(&mut app).thread.unwrap();
    let worker = wire::TopicWorker {
        id: "00112233aabbccdd".into(),
        name: "build box".into(),
    };
    let sandbox = wire::AgentSandbox {
        name: "groceries".into(),
        state: wire::SandboxState::Running,
    };
    let here = |page: &str| {
        fs::canonicalize(pages.join(format!("{page}.html")))
            .unwrap()
            .display()
            .to_string()
    };
    for (worker, sandbox, page, place) in [
        (Some(&worker), None, "build box~plan", Some("plan")),
        (
            Some(&worker),
            Some(&sandbox),
            "build box~groceries--plan",
            Some("plan"),
        ),
        (None, Some(&sandbox), "groceries--plan", Some("plan")),
        // Its own page, whatever it is called.
        (None, None, "build box~plan", None),
        (Some(&worker), None, "plan", None),
    ] {
        let blob = write_page(&pages, page, "<title>Plan</title>");
        hub.lock().set_chats(vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "conversation".into(),
            worker: worker.cloned(),
            sandbox: sandbox.cloned(),
            local: worker.is_none(),
            ..Default::default()
        }]);
        hub.submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: format!("from-{page}-{}", worker.is_some()),
            device: None,
            topic: Some(chat.clone()),
            text: Some("Done".into()),
            reply_to: None,
            progress_item: None,
            attachments: Vec::new(),
            page: Some(blob),
            marks: Vec::new(),
        })
        .unwrap();
        let place = place.map_or_else(
            || here(page),
            |own| format!("{own}.html in your pages folder"),
        );
        assert_eq!(
            hub.lock().incoming.back().unwrap().text.as_deref(),
            Some(format!("Sent from the Vendetta page \"Plan\" ({place}):\nDone").as_str()),
            "{page}"
        );
    }
}

#[test]
fn a_page_prompt_in_history_is_the_message_the_page_sent() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    hub.submit(OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "page".into(),
        device: None,
        topic: Some(chat.clone()),
        text: Some("Squat 100x5".into()),
        reply_to: None,
        progress_item: None,
        attachments: Vec::new(),
        page: Some(blob),
        marks: Vec::new(),
    })
    .unwrap();
    let prompt = hub.lock().incoming.back().unwrap().text.clone().unwrap();
    let entry = crate::HistoryEntry {
        owner: true,
        text: prompt,
        ts_ms: crate::app_devices::now_ms(),
        key: 3,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    app.show_history(&destination, std::slice::from_ref(&entry))
        .unwrap();
    let shown = |hub: &Hub| -> Vec<Value> {
        hub.lock().messages[&Some(chat.clone())]
            .iter()
            .map(|message| serde_json::to_value(message).unwrap())
            .collect()
    };
    assert_eq!(shown(&hub).len(), 1, "the chat already shows it");
    // A device that never saw it gets the history copy with its page.
    let (_other, fresh, mut app) = self::hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    app.show_history(&destination, &[entry]).unwrap();
    let messages: Vec<Value> = fresh.lock().messages[&Some(chat)]
        .iter()
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        (
            &messages[0]["text"],
            &messages[0]["page"],
            &messages[0]["from"]
        ),
        (&json!("Squat 100x5"), &json!("Tracker"), &json!("owner"))
    );
}

#[test]
fn web_links_with_exactly_the_endpoint_base_attach_pages_from_the_folder() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app
        .with_pages(pages.clone())
        .with_public_url("wss://host.ts.net:8743/v1");
    let destination = topic(&mut app);
    write_page(&pages, "tcp handshake", "<title>TCP</title>");
    write_page(&pages, "arms", "<title>Arms</title>");
    write_page(&pages, "legs", "<title>Legs</title>");
    fs::write(
        directory.path().join("outside.html"),
        "<title>secret</title>",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    let reply = "See [TCP](https://host.ts.net:8743/?page=tcp%20handshake), \
        then https://host.ts.net:8743/?page=arms. Not \
        [elsewhere](https://other.ts.net:8743/?page=legs), \
        [plain http](http://host.ts.net:8743/?page=legs), \
        [up](https://host.ts.net:8743/?page=..%2Foutside), \
        [link](https://host.ts.net:8743/?page=escape), or \
        [missing](https://host.ts.net:8743/?page=gone).";
    let rendered = app.render(reply, Format::Markdown).unwrap();
    let linked: Vec<String> = serde_json::from_value(rendered[0].payload["pages"].clone()).unwrap();
    let canonical = |name: &str| {
        fs::canonicalize(pages.join(format!("{name}.html")))
            .unwrap()
            .display()
            .to_string()
    };
    assert_eq!(linked, [canonical("tcp handshake"), canonical("arms")]);
    app.send(&destination, &rendered[0]).unwrap();
    let message =
        serde_json::to_value(hub.lock().messages.values().flatten().last().unwrap()).unwrap();
    let names: Vec<&str> = message["blobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|blob| blob["file_name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["tcp handshake", "arms"]);
    // `file://` links keep working beside them.
    let file = format!(
        "[Legs](file://{}) and [Arms](https://host.ts.net:8743/?page=arms)",
        pages.join("legs.html").display()
    );
    let linked: Vec<String> = serde_json::from_value(
        app.render(&file, Format::Markdown).unwrap()[0].payload["pages"].clone(),
    )
    .unwrap();
    assert_eq!(linked, [canonical("legs"), canonical("arms")]);
    // Without a public URL a web link is only a link.
    let (_other, _hub, plain) = self::hub();
    let plain = plain.with_pages(pages.clone());
    assert!(
        plain.render(reply, Format::Markdown).unwrap()[0]
            .payload
            .get("pages")
            .is_none()
    );
}

/// What is here of a page kept elsewhere may be old: a link to it reads it there
/// once opened, in the chat it came in.
#[test]
fn a_link_to_a_page_kept_elsewhere_attaches_no_copy_and_opens_in_its_chat() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app
        .with_pages(pages.clone())
        .with_public_url("wss://host.ts.net:8743/v1");
    let destination = topic(&mut app);
    {
        let mut state = hub.lock();
        state.set_worker_names(vec!["b".into()], vec!["mini".into()]);
        state.set_chats(vec![crate::app::BoundChat {
            topic: destination.thread.clone().unwrap(),
            conversation_key: "own-key".into(),
            local: true,
            sandbox: Some(wire::AgentSandbox {
                name: "groceries".into(),
                state: wire::SandboxState::Running,
            }),
            ..Default::default()
        }]);
    }
    for page in ["mini~plan", "groceries--list"] {
        write_page(&pages, page, "<title>From earlier</title>");
        let link = app.page_link(page).unwrap();
        for reply in [format!("[Plan]({link})"), format!("See {link}.")] {
            let rendered = app.render(&reply, Format::Markdown).unwrap();
            assert_eq!(rendered[0].payload.get("pages"), None, "{reply}");
            app.send(&destination, &rendered[0]).unwrap();
        }
        assert_eq!(
            hub.lock().open_page(page, false).unwrap()["topic"],
            json!(destination.thread),
            "{page}"
        );
    }
}

#[test]
fn open_finds_a_page_with_the_chat_it_was_last_delivered_or_pinned_in() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let first = topic(&mut app);
    let second = app.create("✓ Master", None).unwrap();
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    let open = |hub: &Hub| hub.lock().open_page("tracker", false).unwrap();
    assert_eq!(
        open(&hub),
        json!({"blob": blob, "title": "Tracker", "topic": null}),
        "never delivered"
    );
    let reply = format!("[Tracker](file://{})", pages.join("tracker.html").display());
    let rendered = app.render(&reply, Format::Markdown).unwrap();
    app.send(&first, &rendered[0]).unwrap();
    assert_eq!(open(&hub)["topic"], json!(first.thread));
    hub.lock()
        .pin_page(second.thread.as_deref().unwrap(), &blob)
        .unwrap();
    assert_eq!(open(&hub)["topic"], json!(second.thread));
    // Kept across restarts.
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    reopened.lock().pages = pages.clone();
    assert_eq!(
        reopened.lock().open_page("tracker", false).unwrap()["topic"],
        json!(second.thread)
    );
    // A reply in the root chat, and a deleted chat, leave no chat.
    let root = hub.lock().destination(None).unwrap();
    app.send(&root, &rendered[0]).unwrap();
    assert_eq!(open(&hub)["topic"], Value::Null);
    hub.lock()
        .pin_page(first.thread.as_deref().unwrap(), &blob)
        .unwrap();
    app.delete_topic(&first).unwrap();
    assert_eq!(open(&hub)["topic"], Value::Null);
    // The page's current content, by name.
    let rewritten = write_page(&pages, "tracker", "<title>Tracker v2</title>");
    assert_eq!(open(&hub)["blob"], rewritten);
    assert_eq!(open(&hub)["title"], "Tracker v2");
    for refused in ["missing", "../tracker", ".hidden", ""] {
        assert!(hub.lock().open_page(refused, false).is_err(), "{refused}");
    }
    // Only the newest pages are remembered.
    {
        let mut state = hub.lock();
        for index in 0..MAX_PAGE_CHATS {
            state.page_seen(&format!("page-{index}"), None);
        }
        state.save().unwrap();
        assert_eq!(state.persisted.page_chats.len(), MAX_PAGE_CHATS);
        assert!(
            state
                .persisted
                .page_chats
                .iter()
                .all(|chat| chat.page != "tracker")
        );
    }
    Hub::open(directory.path().to_path_buf()).unwrap();
}

#[test]
fn a_saved_page_whose_name_opens_nothing_is_forgotten() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let kept = |state: &State| {
        let pages: Vec<String> = state
            .persisted
            .page_chats
            .iter()
            .map(|chat| chat.page.clone())
            .collect();
        (state.persisted.topics[&chat].pins.clone(), pages)
    };
    let names = ["tracker".to_owned(), "a\u{2028}b".to_owned()];
    {
        let mut state = hub.lock();
        for name in &names {
            state.page_seen(name, Some(&chat));
        }
        state.set_pins(&chat, names.to_vec()).unwrap();
        assert_eq!(kept(&state), (names.to_vec(), names.to_vec()));
    }
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let one = names[..1].to_vec();
    assert_eq!(kept(&reopened.lock()), (one.clone(), one));
}
