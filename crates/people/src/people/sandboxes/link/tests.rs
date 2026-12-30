//! Unit tests for sandbox link connections, protocol checks, tools delivery,
//! and socket forwarding.

use super::conn::{Carrier, Conn, Reply};
use super::host_calls::notes_after;
use super::supervisor::{delivered_report, sandbox_provider};
use super::*;
use vendetta_link::Side;

/// A note number that went back, however far it went first, starts
/// afresh: nothing is shown again.
#[test]
fn note_numbers_that_go_back_start_afresh() {
    let mut seen = None;
    assert_eq!(
        notes_after(&mut seen, 3),
        None,
        "the first read is not news"
    );
    assert_eq!(notes_after(&mut seen, 5), Some(3));
    assert_eq!(notes_after(&mut seen, u64::MAX), Some(5));
    assert_eq!(notes_after(&mut seen, 1), None, "replayed from the start");
    assert_eq!(notes_after(&mut seen, 2), Some(1));
}

/// A sandbox's caller that went ends its own call alone, whoever else serves one.
#[test]
fn a_call_ended_in_the_sandbox_ends_here() {
    let serving = super::host_calls::Serving::default();
    let ended = |served: &super::host_calls::Served| served.ended.load(Ordering::Acquire);
    let (one, two) = (serving.begin(1), serving.begin(2));
    serving.end(1);
    assert!(ended(&one) && !ended(&two));
    // The number again, from a worker started afresh.
    drop(one);
    let again = serving.begin(1);
    assert!(!ended(&again));
    serving.end(7);
    assert!(!ended(&again) && !ended(&two));
    // Gone with the sandbox's worker, a save is still done; its caller gone, it is not.
    two.finishes();
    serving.lost(1);
    serving.lost(2);
    assert!(ended(&again) && !ended(&two));
    serving.end(2);
    assert!(ended(&two));
}

/// Every field of what changed wakes the refresh, notes too.
#[test]
fn a_note_alone_wakes_the_refresh() {
    let none = Dirty {
        agents: false,
        history: false,
        teams: false,
        prompts: false,
        projects: false,
        activity: false,
        notes: false,
        transcripts: BTreeSet::new(),
    };
    assert!(!none.any());
    assert!(
        Dirty {
            notes: true,
            ..none
        }
        .any()
    );
    assert!(Dirty::all().any());
}

pub(super) fn sandbox(name: &str) -> Sandbox {
    Sandbox {
        name: name.into(),
        container: "c".into(),
        claude_volume: String::new(),
        state_volume: String::new(),
        tools_volume: String::new(),
        clone_volume: String::new(),
        repo: "/home/u/groceries".into(),
        clone: "/state/sandboxes/groceries/groceries".into(),
        inbox: "/state/sandboxes/groceries/inbox".into(),
        directory: "/state/sandboxes/groceries".into(),
        memory: String::new(),
        claude_dir: None,
        git_dir: None,
        own_claude: false,
        cpus: None,
        pids: None,
        on_host: None,
        attached: false,
        runtime: "podman".into(),
        no_binds: false,
        disk: None,
    }
}

/// A shared project's "+" names no harness: it never takes Codex where no
/// ChatGPT login is shared, only Claude (#528).
#[test]
fn a_harness_with_no_login_here_is_never_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut box_ = sandbox("shop");
    box_.claude_dir = Some(dir.path().to_owned());
    let missing = crate::people::sandboxes::login_missing(&box_, "codex").unwrap();
    assert!(missing.starts_with("login_missing:"), "{missing}");
    assert_eq!(
        crate::people::sandboxes::login_missing(&box_, "claude"),
        None
    );
    let usable = |id: &str| crate::people::sandboxes::login_missing(&box_, id).is_none();
    let image = vec!["codex".to_owned(), "omp".to_owned(), "claude".to_owned()];
    assert_eq!(
        sandbox_provider(image.clone(), "codex", usable).as_deref(),
        Some("claude")
    );
    let _served = std::os::unix::net::UnixListener::bind(
        dir.path().join(vendetta_base::proxies::CODEX_SOCKET),
    )
    .unwrap();
    assert_eq!(
        crate::people::sandboxes::login_missing(&box_, "codex"),
        None
    );
    assert_eq!(
        sandbox_provider(image, "codex", usable).as_deref(),
        Some("codex")
    );
}

#[test]
fn a_sandboxes_plugin_command_names_only_its_own_agent_and_clone() {
    let sandbox = sandbox("groceries");
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let caller = json!({"conversation_key": inner, "cwd": "/state/sandboxes/groceries/groceries/src",
        "top": "/state/sandboxes/groceries/groceries", "branch": "fix/login", "owner": false});
    let host = host_caller(&sandbox, &caller).unwrap();
    assert_eq!(
        vendetta_protocol::sandbox_identity(host["conversation_key"].as_str().unwrap()),
        Some(("groceries", inner.as_str()))
    );
    assert_eq!(
        (
            host["sandbox"].clone(),
            host["branch"].clone(),
            host["owner"].clone()
        ),
        (json!("groceries"), json!("fix/login"), json!(false))
    );
    // Outside its clone, through `..`, with no agent, or a branch that is no name: refused or dropped.
    for cwd in [
        "/home/u/groceries",
        "/state/sandboxes/groceries/groceries/../inbox",
        "src",
    ] {
        let mut bad = caller.clone();
        bad["cwd"] = json!(cwd);
        assert!(host_caller(&sandbox, &bad).is_err(), "{cwd}");
    }
    let mut owner = caller.clone();
    owner["conversation_key"] = Value::Null;
    assert!(host_caller(&sandbox, &owner).is_err());
    let mut odd = caller.clone();
    odd["branch"] = json!("a b; rm");
    assert!(host_caller(&sandbox, &odd).unwrap()["branch"].is_null());
}

/// A stand-in for a reporter of the image before crates/link: it says
/// hello with `protocol`, connects pipe 1 of its old numbering, and
/// connects the next each time the host shuts one, as a bridge inside
/// reconnects at once, until a thousand, so a spin fails rather than
/// hangs. It writes how many lines it read to `count`.
fn old_reporter(protocol: u32, count: &std::path::Path) -> std::process::Command {
    let script = r#"
import json, sys
protocol, count = int(sys.argv[1]), sys.argv[2]
def up(line):
    sys.stdout.write(json.dumps(line) + "\n"); sys.stdout.flush()
up({"hello": {"protocol": protocol, "version": "0.1.0", "sandbox": "m", "providers": []}})
s, read = 1, 0
up({"connect": {"s": s, "socket": "git/git.sock"}})
for line in sys.stdin:
    read += 1
    open(count, "w").write(str(read))
    if "shut" in json.loads(line).get("pipe", {}):
        s += 1
        if s > 1000:
            break
        up({"connect": {"s": s, "socket": "git/git.sock"}})
"#;
    let mut command = vendetta_instance::command("python3");
    command
        .args(["-I", "-c", script])
        .arg(protocol.to_string())
        .arg(count);
    command
}

#[test]
fn an_old_reporter_is_refused_at_once_and_never_spins() {
    let links = Links {
        links: Mutex::default(),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    };
    let links = Arc::new(links);
    for protocol in [2, LINK_PROTOCOL] {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("count");
        let link = Arc::new(Link::new(sandbox("m")));
        let (conn, stdout) = spawn_command(old_reporter(protocol, &count)).unwrap();
        let started = Instant::now();
        read(link.clone(), links.clone(), conn.clone(), stdout);
        // Refused at its hello, or at its first pipe: at once, never after
        // a run of connections.
        assert!(started.elapsed() < Duration::from_secs(5), "{protocol}");
        let read_lines: u32 = std::fs::read_to_string(&count)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        assert!(read_lines <= 2, "protocol {protocol}: {read_lines} lines");
        let error = link.known().error.unwrap_or_default();
        assert!(
            error.contains("protocol mismatch")
                && error.contains("vendetta sandbox update-all")
                && error.contains("vendetta sandbox image refresh"),
            "{error}"
        );
        assert!(conn.closed.load(Ordering::Acquire));
        // Its reporter ended, and none is started again for the longest wait.
        let Carrier::Process(child) = &mut *conn.carrier.lock().unwrap() else {
            panic!("a test's reporter is a process");
        };
        assert!(child.try_wait().unwrap().is_some());
        let retry = link.retry.lock().unwrap();
        assert!(!retry.ready() && retry.wait() == vendetta_link::BACKOFF_MOST);
    }
}

#[test]
fn a_page_named_with_its_sandbox_is_that_sandboxes() {
    use vendetta_protocol::PageNames;
    let names = |links: &Links| PageNames {
        sandboxes: links.names(),
        ..Default::default()
    };
    let named = |name: &str| (name.to_owned(), Arc::new(Link::new(sandbox(name))));
    let links = Links {
        links: Mutex::new([named("m"), named("a--b")].into()),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    };
    for (name, found) in [
        ("m--plan", Some(("m", "plan"))),
        ("m--plan--b", Some(("m", "plan--b"))),
        ("a--b--plan", Some(("a--b", "plan"))),
        ("a--plan", None),
        ("plan", None),
        ("m--", None),
    ] {
        let page = links.page(&names(&links), name);
        let page = page
            .as_ref()
            .map(|(link, page)| (link.sandbox.name.as_str(), page.as_str()));
        assert_eq!(page, found, "{name}");
    }
    // Two sandboxes fit: it is the longest's, and never the other's.
    (links.links.lock().unwrap()).extend([named("a"), named("ana")]);
    let sandbox = |names: &PageNames, name: &str| {
        let page = links.page(names, name)?;
        Some((page.0.sandbox.name.clone(), page.1))
    };
    let of = |sandbox: &str, page: &str| Some((sandbox.to_owned(), page.to_owned()));
    let mut there = names(&links);
    assert_eq!(sandbox(&there, "a--b--plan"), of("a--b", "plan"));
    assert_eq!(sandbox(&there, "a--plan"), of("a", "plan"));
    assert_eq!(sandbox(&there, "ana--s--plan"), of("ana", "s--plan"));
    // A page a person shared is asked of no sandbox here.
    there.people.entry("ana".into()).or_default();
    assert_eq!(sandbox(&there, "ana--s--plan"), None);
    assert_eq!(sandbox(&there, "ana--plan"), of("ana", "plan"));
}

#[test]
fn a_reporter_that_ends_after_its_hello_backs_off_ever_longer() {
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    });
    let link = Arc::new(Link::new(sandbox("m")));
    let mut waits = Vec::new();
    for _ in 0..3 {
        let mut command = vendetta_instance::command("sh");
        command.args([
            "-c",
            &format!(
                r#"echo '{{"hello":{{"protocol":{LINK_PROTOCOL},"version":"1","sandbox":"m","providers":[]}}}}'"#
            ),
        ]);
        let (conn, stdout) = spawn_command(command).unwrap();
        read(link.clone(), links.clone(), conn, stdout);
        waits.push(link.retry.lock().unwrap().wait().as_secs());
    }
    // A hello alone is no working link: the wait keeps doubling.
    assert_eq!(waits, [2, 4, 8]);
}

#[test]
fn a_sandbox_not_read_yet_is_waited_for_and_never_called_unfinished() {
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    });
    let link = Arc::new(Link::new(sandbox("m")));
    // Listed as starting, never absent, until the worker's first look.
    assert_eq!(
        link.listed_state(),
        vendetta_protocol::rpc::people::SandboxProjectState::Starting
    );
    let error = link
        .call("x", json!({}), Duration::from_secs(1))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("sandbox_unreachable: m's state is not read yet"),
        "{error:#}"
    );
    // The worker's first look comes while a call waits: the call meets it.
    let (reader, writer) = (link.clone(), link.clone());
    let looked = vendetta_instance::spawn(move || {
        // sleep-ok: lets the reader start waiting first; it meets the look either way.
        thread::sleep(Duration::from_millis(50));
        writer.set(
            &links,
            Known {
                state: Some(SandboxState::Stopped),
                error: None,
                image: String::new(),
            },
        );
    });
    let started = Instant::now();
    reader.settle(Duration::from_secs(5));
    assert!(started.elapsed() < Duration::from_secs(4));
    looked.join().unwrap();
    let error = link
        .call("x", json!({}), Duration::from_secs(1))
        .unwrap_err();
    assert!(format!("{error:#}").contains("m is stopped"), "{error:#}");
    assert_eq!(
        link.listed_state(),
        vendetta_protocol::rpc::people::SandboxProjectState::Stopped
    );
    // Once read, an absent container is unfinished, and nothing waits.
    let made = Arc::new(Link::new(sandbox("n")));
    made.read.store(true, Ordering::Release);
    let started = Instant::now();
    made.settle(Duration::from_secs(5));
    assert!(started.elapsed() < Duration::from_secs(1));
    let error = made
        .call("x", json!({}), Duration::from_secs(1))
        .unwrap_err();
    assert!(format!("{error:#}").contains("never finished"), "{error:#}");
    assert_eq!(
        made.listed_state(),
        vendetta_protocol::rpc::people::SandboxProjectState::Absent
    );
}

/// A reporter that never reads or writes.
fn deaf() -> Arc<Conn> {
    let mut command = vendetta_instance::command("sleep");
    command.arg("30");
    spawn_command(command).unwrap().0
}

#[test]
fn a_reporter_that_stops_reading_or_answering_reads_as_stalled() {
    let conn = deaf();
    assert!(
        !conn
            .writer
            .stalled(Duration::from_secs(60), Duration::from_secs(60))
    );
    // More than the pipe holds (64 KiB on Linux and macOS): the writer
    // blocks, callers do not.
    let started = Instant::now();
    for id in 0..4 {
        conn.send_frame(
            1,
            &Frame::Request {
                id,
                method: "x".repeat(256 << 10),
                params: Value::Null,
            },
        )
        .unwrap();
    }
    // A blocked caller would wait for the reporter's 30 s; serializing
    // takes a second or more on a loaded runner.
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "a write blocked its caller"
    );
    // The blocked write reads stalled once it has taken longer than asked.
    let deadline = Instant::now() + Duration::from_secs(10);
    let writing = || {
        conn.writer
            .stalled(Duration::from_millis(100), Duration::from_secs(60))
    };
    while !writing() {
        assert!(
            Instant::now() < deadline,
            "a blocked write never read stalled"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        conn.writer
            .stalled(Duration::from_secs(60), Duration::from_millis(100))
    );
    conn.close();
}

#[test]
fn a_call_written_before_its_channel_ended_is_uncertain() {
    let conn = deaf();
    let (sender, receiver) = mpsc::sync_channel(1);
    conn.pending.lock().unwrap().insert((3, 1), sender);
    conn.channel_closed(3, "Channel closed");
    let error = conn
        .wait((3, 1), receiver, Duration::from_secs(1))
        .unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error));
    // The sandbox's own refusal is certain.
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .try_send(Reply::Refused("sandbox says no".into()))
        .ok();
    let error = conn
        .wait((3, 2), receiver, Duration::from_secs(1))
        .unwrap_err();
    assert!(!vendetta_protocol_rt::uncertain(&error));
    assert!(!vendetta_protocol_rt::uncertain(&certain(
        vendetta_protocol_rt::Uncertain("x".into()).into()
    )));
    conn.close();
}

#[test]
fn a_persons_sandbox_is_told_what_the_admins_plugin_delivered_to_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(delivered_report(dir.path(), "shop"), None);
    let shared = dir.path().join("vendetta-tools/shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("state.json"), r#"{"skills":"a","mcp":"b"}"#).unwrap();
    assert_eq!(
        delivered_report(dir.path(), "shop"),
        None,
        "no revision yet"
    );
    std::fs::write(
        shared.join("state.json"),
        r#"{"revision":9,"skills":"sha256:ab","gateway":true}"#,
    )
    .unwrap();
    let report = delivered_report(dir.path(), "shop").unwrap();
    let target = &report["targets"][0];
    assert_eq!(target["id"], "person:shop");
    assert_eq!(target["kind"], "person");
    assert_eq!(target["revision"], 9);
    assert_eq!(target["skills"], "sha256:ab");
    assert_eq!(target["gateway"], true);
    assert_eq!(target["dir"], "/run/vendetta-tools/shared");
}

#[test]
fn a_copied_in_sandbox_is_told_only_once_its_files_are_there() {
    let claude = tempfile::tempdir().unwrap();
    std::fs::write(claude.path().join("settings.json"), "{}").unwrap();
    let mut copied = sandbox("far");
    copied.no_binds = true;
    copied.claude_dir = Some(claude.path().to_path_buf());
    let link = Link::new(copied);
    assert!(!link.files_current(), "nothing copied yet");
    *link.copied.lock().unwrap() = Some(super::super::ssh_hosts::fingerprint(&link.sandbox));
    assert!(link.files_current());
    std::fs::write(claude.path().join("settings.json"), "{\"new\": 1}").unwrap();
    assert!(!link.files_current(), "the files changed since the copy");
    // A mounted sandbox sees the host's files itself.
    assert!(Link::new(sandbox("near")).files_current());
}

#[test]
fn a_sandbox_is_told_its_one_target_once_the_plugin_delivered_to_it() {
    use vendetta_protocol::rpc::ui::ToolsTargetState;
    let link = Link::new(sandbox("shop"));
    assert_eq!(link.tools_report(), None);
    let target = |state: &str, revision: Option<u64>| ToolsTargetState {
        id: "sandbox:shop".into(),
        state: state.into(),
        revision,
        skills: Some("sha256:ab".into()),
        gateway: Some(true),
        ..Default::default()
    };
    heard_tools(&[target("ready", None)]);
    assert_eq!(link.tools_report(), None, "no revision yet");
    heard_tools(&[target("error", Some(7))]);
    assert_eq!(link.tools_report(), None, "a target in error is not told");
    heard_tools(&[target("ready", Some(7))]);
    let report = link.tools_report().unwrap();
    let target = &report["targets"][0];
    assert_eq!(target["id"], "sandbox:shop");
    assert_eq!(target["kind"], "sandbox");
    assert_eq!(target["dir"], "/run/vendetta-tools/shared");
    assert_eq!(target["revision"], 7);
    assert_eq!(target["skills"], "sha256:ab");
    assert_eq!(target["gateway"], true);
    assert_eq!(report["targets"].as_array().unwrap().len(), 1);
}

#[test]
fn a_sandbox_reaches_only_the_sockets_it_was_served() {
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join("git");
    std::fs::create_dir_all(&git).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(git.join("git.sock")).unwrap();
    let other = std::os::unix::net::UnixListener::bind(dir.path().join("other.sock")).unwrap();
    other.set_nonblocking(true).unwrap();
    let conn = deaf();
    conn.serve(&super::super::sockets::Folders {
        git: Some(git.clone()),
        ..Default::default()
    });
    assert_eq!(
        conn.served.lock().unwrap().keys().collect::<Vec<_>>(),
        ["git/git.sock"]
    );
    // A name it was not served, or a path, joins nothing.
    let theirs = |n| Side::Listener.number(n);
    for name in ["claude/claude.sock", "git/../other.sock", "/tmp/x.sock"] {
        conn.connect(theirs(1), name);
        assert_eq!(conn.pipes.len(), 0, "{name}");
    }
    assert!(other.accept().is_err());
    // Nor does a number of the host's own.
    conn.connect(1, "git/git.sock");
    assert_eq!(conn.pipes.len(), 0);
    // The served one is joined to the host's socket.
    conn.connect(theirs(2), "git/git.sock");
    assert_eq!(conn.pipes.len(), 1);
    listener.accept().unwrap();
    conn.close();
    assert_eq!(conn.pipes.len(), 0);
}

#[test]
fn work_with_a_deadline_waits_no_longer_on_a_sandbox_that_hangs() {
    let conn = deaf();
    let long = Duration::from_secs(60);
    let started = Instant::now();
    vendetta_protocol_rt::deadline::by(started + Duration::from_millis(50), || {
        // The channel's hello, then a call on one already open.
        assert!(conn.lease().is_err());
        assert!(
            conn.request(1, "read_agent_history", json!({}), long)
                .is_err()
        );
    });
    assert!(started.elapsed() < Duration::from_secs(5));
    conn.close();
}

#[test]
fn a_link_out_of_channels_refuses_and_keeps_its_calls() {
    let conn = deaf();
    while conn.numbers.allocate().is_some() {}
    let error = conn.lease().err().unwrap();
    assert!(error.to_string().starts_with("sandbox_busy"), "{error}");
    assert!(!conn.closed.load(Ordering::Acquire));
    conn.close();
    // Numbers the reporter closed are opened again before new ones: one free
    // for a call at once, one a caller holds only once it let it go.
    let conn = deaf();
    let (held, free) = (
        conn.numbers.allocate().unwrap(),
        conn.numbers.allocate().unwrap(),
    );
    conn.free.lock().unwrap().push(free);
    for c in [held, held, free, free] {
        conn.channel_closed(c, "Channel closed");
    }
    assert!(conn.free.lock().unwrap().is_empty());
    assert_eq!(conn.numbers.allocate(), Some(free));
    assert_eq!(conn.numbers.allocate(), Some(free + 1));
    conn.numbers.let_go(held);
    assert_eq!(conn.numbers.allocate(), Some(held));
    conn.close();
}

#[test]
fn a_launch_naming_no_harness_takes_the_default_when_sandboxes_run_it() {
    let image = || vec!["codex".to_owned(), "omp".to_owned(), "claude".to_owned()];
    let sandboxed = |id: &str| id != "codex";
    assert_eq!(
        sandbox_provider(image(), "claude", sandboxed).as_deref(),
        Some("claude")
    );
    // A default sandboxes do not run takes Claude, wherever the image lists it.
    assert_eq!(
        sandbox_provider(image(), "codex", sandboxed).as_deref(),
        Some("claude")
    );
    assert_eq!(
        sandbox_provider(vec!["omp".to_owned()], "codex", sandboxed).as_deref(),
        Some("omp")
    );
    assert_eq!(sandbox_provider(Vec::new(), "claude", sandboxed), None);
}
