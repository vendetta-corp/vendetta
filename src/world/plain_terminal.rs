//! An agent in a plain terminal, with no tmux server running (once the
//! worker half of `tests/plain_terminal_control.py`): listed under its git
//! project, named and unnamed, terminal input refused without a host while
//! readiness checks answer, a launch opening the configured terminal, and a
//! guarded close stopping the exact process. The agent is of a harness with
//! no native bridge, so nothing but a terminal could type into it.

use super::*;

/// What a strict agent runs: short sleeps, so none outlives it by long.
pub(super) const LOOP: &str = "while :; do sleep 1; done";

/// A `strict-agent` process outside every tmux server, running `script`
/// under `sh`, with the status record its hooks would write.
pub(super) fn strict_agent(world: &World, cwd: &Path, script: &str) -> Agent {
    // Each in a folder of its own: the program's name is what discovery reads.
    let folder = tempfile::tempdir_in(world.dir.path()).unwrap().keep();
    let program = folder.join("strict-agent");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes the two descriptors it opens.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(opened, 0, "openpty");
    // SAFETY: both were just opened and are owned here alone.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // Its environment names the worker's state, as an agent of this worker's does.
    let state = vendetta_protocol::dirs::var_os("XDG_STATE_HOME").unwrap();
    let pid = detached(&program, cwd, &[("XDG_STATE_HOME", &state)], slave);
    let mut start = String::new();
    wait("the agent runs", || {
        start = vendetta_protocol::process::process_start(pid);
        !start.is_empty()
            && vendetta_protocol::process::info(pid).is_some_and(|(_, name)| name == "strict-agent")
    });
    let session = format!("hostless-{pid}");
    let hooks = vendetta_agents::agents::hooks::directory();
    private(&hooks);
    let record = json!({"provider": vendetta_layers_testing::STRICT, "pid": pid,
        "process_start": start, "session_id": session, "state": "idle",
        "detail": "Fixture ready", "updated_ms": chrono::Utc::now().timestamp_millis()});
    let path = hooks.join(format!("{pid}.json"));
    std::fs::write(path.with_extension("tmp"), record.to_string()).unwrap();
    std::fs::rename(path.with_extension("tmp"), path).unwrap();
    Agent {
        _terminal: Some(master),
        pid,
        start,
        session,
        dir: world.dir.path().to_owned(),
    }
}

#[test]
fn an_agent_outside_every_terminal_is_listed_named_refused_input_and_closed() {
    let world = World::new();
    let project = world.project("plain-project");
    let workdir = project.join("src");
    std::fs::create_dir(&workdir).unwrap();
    // A terminal that notes how it was started.
    let terminal = world.dir.path().join("terminal");
    let opened = world.dir.path().join("terminal.log");
    std::fs::write(
        &terminal,
        format!(
            "#!/bin/sh\n{{ pwd; printf '%s\\n' \"${{TMUX:-none}}\" \"$@\"; }} > '{}'\n",
            opened.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &terminal,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    world.configure(&format!(
        "[launch]\nwindow = [{:?}, \"--directory\", \"{{cwd}}\", \"--\"]\n",
        terminal.display().to_string()
    ));

    let agent = strict_agent(&world, &workdir, LOOP);
    let mut listed = None;
    wait("the agent outside tmux is listed", || {
        listed = world
            .listed(&agent)
            .filter(|listed| listed["session_id"] != "");
        listed.is_some()
    });
    let listed = listed.unwrap();
    assert_eq!(
        listed["provider"],
        vendetta_layers_testing::STRICT,
        "{listed}"
    );
    assert_eq!(listed["state"], "idle", "{listed}");
    assert_eq!(listed["project"], "plain-project", "{listed}");
    assert_eq!(listed["cwd"], workdir.display().to_string(), "{listed}");
    assert_eq!(listed["pane"], "", "{listed}");
    assert_eq!(listed["tmux_session_id"], "", "{listed}");
    assert_eq!(listed["sessions"], json!([]), "{listed}");
    assert_eq!(listed["session_id"], agent.session, "{listed}");
    assert!(
        listed["process_key"]
            .as_str()
            .is_some_and(|key| !key.is_empty())
    );
    let id = listed["id"].clone();
    let key = listed["conversation_key"].clone();

    // Named in listings and history; an empty name removes it.
    let renamed = world
        .call(
            "rename_agent",
            json!({"id": id, "name": "  Plain\n agent "}),
        )
        .unwrap();
    assert_eq!(
        renamed,
        json!({"conversation_key": key, "name": "Plain agent"})
    );
    let titled = |title: &Value| {
        world
            .listed(&agent)
            .is_some_and(|listed| &listed["title"] == title)
    };
    wait("the name retitles the agent", || {
        titled(&json!("Plain agent"))
    });
    let history = world.history();
    assert_eq!(history[key.as_str().unwrap()]["title"], "Plain agent");
    assert!(
        world
            .call(
                "rename_agent",
                json!({"conversation_key": "vendetta:conversation:v1/6:strict/7:missing", "name": "Nobody"}),
            )
            .is_err()
    );
    world
        .call("rename_agent", json!({"conversation_key": key, "name": ""}))
        .unwrap();
    wait("an empty name restores the title", || {
        titled(&listed["title"])
    });

    // Terminal input, capture, and interrupt refuse without a host; a
    // readiness check answers from native state, with no terminal text.
    let sent = world
        .call(
            "send_message",
            json!({"id": id, "text": "must not be typed"}),
        )
        .unwrap();
    assert_eq!(sent["submitted"], false, "{sent}");
    assert_eq!(sent["reason"], "no_terminal", "{sent}");
    let unread = world.call("read_agent", json!({"id": id})).unwrap_err();
    assert!(format!("{unread:#}").contains("no terminal"), "{unread:#}");
    let checked = world
        .call(
            "read_agent",
            json!({"id": id, "lines": 1, "check_input": true}),
        )
        .unwrap();
    assert_eq!(
        checked,
        json!({"id": id, "text": "", "truncated": false, "untrusted": true,
               "input_ready": false, "input_blocked_reason": "no_terminal"})
    );
    let interrupted = world.call("interrupt_agent", json!({"id": id})).unwrap();
    assert_eq!(interrupted["interrupt_sent"], false, "{interrupted}");
    assert_eq!(interrupted["rejected"], true, "{interrupted}");

    // A launch with no tmux opens the configured terminal; a bad one opens none.
    let refused = world.call(
        "create_agent",
        json!({"provider": "fixture", "cwd": workdir, "project": "x", "placement": "terminal"}),
    );
    assert!(refused.is_err() && !opened.exists(), "{refused:?}");
    let launched = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": workdir, "placement": "terminal"}),
        )
        .unwrap();
    assert_eq!(launched["placement"], "terminal", "{launched}");
    assert_eq!(launched["project"], "plain-project", "{launched}");
    assert!(launched.get("target").is_none() && launched.get("server_key").is_none());
    wait("the terminal starts", || {
        std::fs::read_to_string(&opened).is_ok_and(|text| text.lines().count() >= 5)
    });
    let started = std::fs::read_to_string(&opened).unwrap();
    let lines: Vec<&str> = started.lines().collect();
    assert_eq!(lines[0], workdir.display().to_string(), "{started}");
    assert_eq!(lines[1], "none", "{started}");
    assert_eq!(
        lines[2..4],
        ["--directory", &workdir.display().to_string()],
        "{started}"
    );
    assert_eq!(lines[4], "--", "{started}");

    // Guarded, as a chat's /stop asks: the exact process.
    let closed = world
        .call("close_agent", json!({"id": id, "guard_state": true}))
        .unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    wait("the agent ended", || {
        vendetta_protocol::process::process_start(agent.pid) != agent.start
            || std::fs::read_to_string(format!("/proc/{}/stat", agent.pid)).is_ok_and(|stat| {
                stat.rsplit(')').next().unwrap().split_whitespace().next() == Some("Z")
            })
    });
}
