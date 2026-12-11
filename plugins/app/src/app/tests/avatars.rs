//! Chat pictures.
use super::*;

#[test]
fn chat_pictures_are_an_emoji_or_a_small_image() {
    assert_eq!(avatar_emoji("  🦀 ").unwrap(), "🦀");
    assert_eq!(avatar_emoji("👩‍💻").unwrap(), "👩‍💻");
    for bad in ["", "   ", "a b", "x\u{7}", &"🦀".repeat(9)] {
        assert!(avatar_emoji(bad).is_err(), "{bad:?}");
    }
    avatar_image("image/png", png(512, 512)).unwrap();
    avatar_image("image/png", png(1024, 1024)).unwrap();
    assert!(avatar_image("image/png", png(1025, 1)).is_err());
    assert!(avatar_image("image/jpeg", png(8, 8)).is_err());
    assert!(avatar_image("image/png", b"not an image".to_vec()).is_err());
    let mut large = png(8, 8);
    large.resize(MAX_AVATAR_BYTES + 1, 0);
    assert!(avatar_image("image/png", large).is_err());
}

#[test]
fn chat_pictures_reach_devices_persist_and_their_files_follow_the_chats() {
    let (directory, hub, mut app) = hub();
    let first = topic(&mut app).thread.unwrap();
    let second = app.create("✓ Master", None).unwrap().thread.unwrap();
    let folder = directory.path().join(AVATARS);
    let last_topic = |hub: &Hub| -> Value {
        let state = hub.lock();
        let (_, event) = state.recorded().pop().unwrap();
        let event: Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["type"], "topic", "{event}");
        event["topic"].clone()
    };

    hub.lock()
        .set_avatar(&first, Some(Picture::Emoji("🦀".into())))
        .unwrap();
    assert_eq!(last_topic(&hub)["avatar"], json!({"emoji": "🦀"}));

    // An image replaces the emoji and lives in a private file named by its hash.
    hub.lock()
        .set_avatar(&first, Some(picture(64, 64)))
        .unwrap();
    let id = last_topic(&hub)["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(last_topic(&hub)["avatar"].get("emoji").is_none());
    let file = folder.join(avatar_file(&id).unwrap());
    assert_eq!(fs::read(&file).unwrap(), png(64, 64));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let blob = hub.lock().avatar(&id).unwrap();
    assert_eq!(
        (blob.mime.as_str(), blob.bytes.as_slice()),
        ("image/png", &png(64, 64)[..])
    );

    // The Master's chat shows the same image from the same file.
    hub.lock()
        .set_avatar(&second, Some(picture(64, 64)))
        .unwrap();
    assert_eq!(last_topic(&hub)["avatar"]["image"], id);
    hub.lock()
        .set_avatar(&first, Some(Picture::Emoji("🎯".into())))
        .unwrap();
    assert!(file.exists(), "another chat still shows it");
    hub.lock().set_avatar(&second, None).unwrap();
    assert!(last_topic(&hub).get("avatar").is_none());
    assert!(!file.exists(), "no chat shows it");
    assert!(hub.lock().avatar(&id).is_none());

    // Pictures persist with their chats as references only.
    hub.lock()
        .set_avatar(&second, Some(picture(32, 32)))
        .unwrap();
    let id = last_topic(&hub)["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains(&id) && raw.contains("🎯"), "{raw}");
    // Stray files from an interrupted write or failed save are swept on open.
    let stray = folder.join("ab".repeat(32));
    fs::write(&stray, png(2, 2)).unwrap();
    fs::write(folder.join(".partial-1.tmp"), b"x").unwrap();
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let snapshot = reopened.lock().snapshot_json();
    let avatars: HashMap<String, Value> = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| {
            (
                topic["id"].as_str().unwrap().to_owned(),
                topic["avatar"].clone(),
            )
        })
        .collect();
    assert_eq!(avatars[&first], json!({"emoji": "🎯"}));
    assert_eq!(avatars[&second], json!({"image": id}));
    assert!(reopened.lock().avatar(&id).is_some());
    assert!(!stray.exists());
    assert!(!folder.join(".partial-1.tmp").exists());

    // Deleting the chat removes the picture it alone showed.
    let mut app = App::with_hub(Arc::new(reopened), Arc::new(AtomicBool::new(false)));
    let destination = Destination {
        channel: CHANNEL.into(),
        thread: Some(second.clone()),
        group: None,
    };
    app.delete_topic(&destination).unwrap();
    assert!(!folder.join(avatar_file(&id).unwrap()).exists());
    assert!(app.hub.lock().avatar(&id).is_none());
    assert!(
        app.hub
            .lock()
            .set_avatar(&second, Some(Picture::Emoji("🦀".into())))
            .is_err()
    );
    // Lookups take only well-formed picture IDs.
    for bad in ["avatar-../app-topics.json", "avatar-ABC", "b1"] {
        assert!(app.hub.lock().avatar(bad).is_none());
    }
}

#[test]
fn chat_pictures_drawn_for_a_conversation_show_until_the_owner_sets_one() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread.unwrap();
    let drawn = format!("gen-{}", "a1".repeat(32));
    let last_topic = |hub: &Hub| -> Value {
        let state = hub.lock();
        let (_, event) = state.recorded().pop().unwrap();
        let event: Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["type"], "topic", "{event}");
        event["topic"].clone()
    };
    let bind = |picture: Option<&str>| {
        hub.lock().set_chats(vec![BoundChat {
            topic: topic.clone(),
            conversation_key: "conv-a".into(),
            picture: picture.map(str::to_owned),
            ..Default::default()
        }]);
    };

    // The drawn picture arrives: every device gets the chat's topic.
    bind(Some(&drawn));
    assert_eq!(
        last_topic(&hub)["avatar"],
        json!({"image": drawn, "generated": true})
    );
    assert!(hub.lock().picture_shown(&drawn));
    // An ID that is not a drawn one is never shown or served.
    bind(Some("gen-../../secret"));
    assert!(last_topic(&hub).get("avatar").is_none());
    bind(Some(&drawn));

    // The owner's picture wins; removing it shows the drawn one again.
    hub.lock()
        .set_avatar(&topic, Some(Picture::Emoji("🦀".into())))
        .unwrap();
    assert_eq!(last_topic(&hub)["avatar"], json!({"emoji": "🦀"}));
    assert!(
        !hub.lock().picture_shown(&drawn),
        "the chat shows the owner's"
    );
    hub.lock().set_avatar(&topic, None).unwrap();
    assert_eq!(last_topic(&hub)["avatar"]["generated"], true);

    // It goes: the chat shows none.
    bind(None);
    assert!(last_topic(&hub).get("avatar").is_none());
    assert!(!hub.lock().picture_shown(&drawn));
}

#[test]
fn chat_pictures_reach_history_entries_as_their_chats_would_show_them() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread.unwrap();
    hub.lock()
        .set_avatar(&topic, Some(Picture::Emoji("🦀".into())))
        .unwrap();
    let drawn = format!("gen-{}", "b2".repeat(32));
    let other = format!("gen-{}", "c3".repeat(32));
    let mut entries = json!([
        {"conversation_key": "a", "topic": topic, "picture": other},
        {"conversation_key": "b", "picture": drawn},
        {"conversation_key": "c", "picture": "gen-../../secret"},
        {"conversation_key": "d"},
    ]);
    hub.lock().history_avatars(&mut entries);
    // The owner's picture for its chat wins over the drawn one.
    assert_eq!(entries[0]["avatar"], json!({"emoji": "🦀"}));
    assert_eq!(
        entries[1]["avatar"],
        json!({"image": drawn, "generated": true})
    );
    assert!(entries[2].get("avatar").is_none());
    assert!(entries[3].get("avatar").is_none());
    assert!(hub.lock().picture_shown(&drawn));
    assert!(
        !hub.lock().picture_shown(&other),
        "its chat shows the owner's"
    );

    // The next listing replaces what fetch serves.
    hub.lock().history_avatars(&mut json!([]));
    assert!(!hub.lock().picture_shown(&drawn));
}
