//! Driven only by tests/tmux_telegram_lifecycle.py on its private owned socket.
use super::*;

#[test]
#[ignore = "requires parent-owned real OMP and loopback Telegram fixtures"]
fn telegram_owned_lifecycle_smoke() {
    let get = |name| std::env::var(name).expect(name);
    let socket = PathBuf::from(get("MUXSCOPE_LIFECYCLE_SOCKET"));
    let owned = socket.parent().unwrap().canonicalize().unwrap();
    assert_eq!(owned.parent(), Some(Path::new("/tmp")));
    assert!(
        owned
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("muxscope-telegram-lifecycle-")
    );
    let metadata = fs::symlink_metadata(&owned).unwrap();
    assert_eq!(metadata.mode() & 0o777, 0o700);
    assert_eq!(metadata.uid(), fs::metadata("/proc/self").unwrap().uid());
    let socket_metadata = fs::symlink_metadata(&socket).unwrap();
    assert!(!socket_metadata.file_type().is_symlink());
    assert_eq!(socket_metadata.uid(), metadata.uid());
    let ids: Vec<String> = serde_json::from_str(&get("MUXSCOPE_LIFECYCLE_IDS")).unwrap();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    let directory = owned.join("state/muxscope/notifications");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let state_path = directory.join("messaging-telegram-123-42.json");
    assert!(!state_path.exists());
    let stop = Arc::new(AtomicBool::new(false));
    let settings = super::super::TelegramSettings {
        owner_id: 42,
        token: crate::credentials::TokenSource::Env {
            env: "UNUSED_SYNTHETIC_LIFECYCLE_TOKEN".into(),
        },
    };
    let transport = super::super::telegram::Telegram::connect_for_test(
        &settings,
        stop.clone(),
        &get("MUXSCOPE_LIFECYCLE_API"),
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let tmux = crate::tmux::Tmux::new(Some(socket)).unwrap();
    let mut router = Router::open(
        state_path,
        Backend::Direct(Box::new(Control::new(tmux))),
        Box::new(transport),
        String::new(),
        stop,
        None,
    )
    .unwrap();
    let agents = router.discover().unwrap();
    assert_eq!(agents.len(), 2);
    assert!(
        agents
            .iter()
            .all(|agent| agent.provider == "omp" && ids.contains(&agent.session_id))
    );
    let deadline = Instant::now() + Duration::from_secs(150);
    let mut rejected_offsets = Vec::new();
    while !owned.join("finish").exists() {
        assert!(
            Instant::now() < deadline,
            "Python lifecycle driver timed out"
        );
        if let Err(error) = router.tick() {
            let expected: i64 = fs::read_to_string(owned.join("expected-rejection"))
                .expect("Unexpected router failure")
                .parse()
                .unwrap();
            assert_eq!(router.state.offset, Some(expected), "{error:#}");
            assert!(
                !rejected_offsets.contains(&expected),
                "Repeated router failure: {error:#}"
            );
            rejected_offsets.push(expected);
        }
        let agents = router.call("list_agents", json!({})).unwrap();
        let history = router.call("list_history", json!({})).unwrap();
        let topics: Vec<_> = router
            .state
            .topics
            .iter()
            .map(|topic| {
                json!({
                    "conversation_key": topic.conversation_key,
                    "destination": topic.destination,
                    "deleted": topic.deleted,
                })
            })
            .collect();
        let status = json!({"agents": agents["agents"], "history": history["entries"],
                            "topics": topics, "offset": router.state.offset,
                            "rejected_offsets": rejected_offsets});
        fs::write(
            owned.join("status.next"),
            serde_json::to_vec(&status).unwrap(),
        )
        .unwrap();
        fs::rename(owned.join("status.next"), owned.join("status.json")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let agents = router.discover().unwrap();
    assert!(
        agents.is_empty(),
        "Both explicitly selected seeds must exit"
    );
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .filter(|topic| topic.deleted)
            .count(),
        2
    );
    println!(
        "PASS real Router + Control + Telegram and chooser lifecycle; both exact topics deleted"
    );
}
