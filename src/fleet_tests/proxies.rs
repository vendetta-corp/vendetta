//! A joined worker's login sockets before the coordinator's first word on
//! them (#417): there from the link on, a connection then waiting for the
//! word and refused with why when it does not come, piped once it does. And
//! the word itself, kept for a target this worker does not know yet: a
//! person's sandbox, until their worker lists it.

use super::*;
use base64::Engine as _;
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt},
    net::{UnixListener, UnixStream},
};
use vendetta_base::link::wire::{File, Folder};

/// What a request on `socket` gets back: an HTTP answer, or nothing when
/// the connection just ends.
fn ask(socket: &std::path::Path) -> String {
    let mut stream =
        UnixStream::connect(socket).unwrap_or_else(|error| panic!("{}: {error}", socket.display()));
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream
        .write_all(b"POST /v1/messages HTTP/1.1\r\nhost: x\r\ncontent-length: 0\r\n\r\n")
        .unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).into_owned()
}

#[test]
fn a_joined_workers_login_sockets_wait_for_the_coordinators_word() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("PROXY_TOLD", "1000"),
    ]);
    // A Claude proxy that never asks for its targets: the coordinator never
    // has a word on this worker's folders.
    let coordinator = Coordinator::start("[plugins.claude-proxy]\ncommand = [\"cat\"]\n");
    let worker = Worker::start("w", "");
    worker.join(&coordinator, "w");
    wait(
        || format!("the welcome named no Claude proxy: {}", worker.status()),
        || (worker.status()["proxies"]["claude"] == true).then_some(()),
    );
    let dir = worker.state().join("coordinator/proxies");
    let sockets = ["claude.sock", "codex.sock", "agy.sock"].map(|name| dir.join(name));
    wait(
        || format!("linked, its login sockets are not there: {}", dir.display()),
        || sockets.iter().all(|socket| socket.exists()).then_some(()),
    );

    // No word: refused with why after a while, the socket staying.
    let answer = ask(&sockets[0]);
    assert!(
        answer.starts_with("HTTP/1.1 503 ") && answer.contains("not started serving"),
        "{answer}"
    );
    let answer = ask(&sockets[2]);
    assert!(answer.contains("Antigravity login"), "{answer}");
    assert!(sockets.iter().all(|socket| socket.exists()));

    // The word has claude.sock: its connection goes to the coordinator, which
    // ends it, as its proxy serves no socket there; agy.sock still waits.
    worker.0.run(|| {
        crate::worker::proxies::folders(vec![Folder {
            target: vendetta_base::proxies::HOST.into(),
            sockets: vec!["claude.sock".into()],
            files: None,
        }])
    });
    assert_eq!(ask(&sockets[0]), "");
    assert!(ask(&sockets[2]).contains("not started serving"));
    assert!(sockets.iter().all(|socket| socket.exists()));
}

/// Proxies that never ask for their targets, so the only word is the test's.
const SILENT: &str = "[plugins.claude-proxy]\ncommand = [\"cat\"]\n\
     [plugins.git-proxy]\ncommand = [\"cat\"]\n\
     [plugins.git-proxy.hosts.\"git.example.dev\"]\ntoken = [\"true\"]\n";

/// The coordinator's folder for `target`, its `gitconfig` `text` if told anew.
fn told(target: &str, sockets: &[&str], text: Option<&str>) -> Folder {
    Folder {
        target: target.into(),
        sockets: sockets.iter().map(|&socket| socket.to_owned()).collect(),
        files: text.map(|text| {
            vec![File {
                path: "gitconfig".into(),
                mode: 0o600,
                data: Some(base64::engine::general_purpose::STANDARD.encode(text)),
                link: None,
            }]
        }),
    }
}

fn write_private(path: &std::path::Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// What ana takes.
const ANAS: &[&str] = &["claude", "git"];

/// Shares `what` with ana, and nothing else.
fn share(state: &std::path::Path, what: &[&str]) {
    let entries: Vec<_> = what
        .iter()
        .map(|what| json!({"to": "person:ana", "what": what}))
        .collect();
    write_private(
        &state.join("sharing.json"),
        &json!({ "entries": entries }).to_string(),
    );
}

/// A worker joined to `coordinator` with a sandbox of its own, `lab`, whose
/// person ana takes Claude and Git.
fn with_ana(coordinator: &Coordinator) -> Worker {
    let (dir, instance) = crate::world::worker::folders("w");
    let state = instance.run(vendetta_protocol_rt::state_directory);
    crate::world::people::registry(&state, &[("ana", "Ana")]);
    share(&state, ANAS);
    let sandboxes = state.join("sandboxes");
    std::fs::create_dir_all(&sandboxes).unwrap();
    std::fs::set_permissions(&sandboxes, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lab = json!({"lab": {"repo": dir.path(), "origin": "existing", "created_ms": 0}});
    write_private(&sandboxes.join("projects.json"), &lab.to_string());
    let path = dir.path().to_path_buf();
    let worker = crate::world::worker::Worker::start_in(
        instance,
        &path,
        Some(dir),
        "[people]\nmaster = false\n",
        None,
    )
    .unwrap();
    let worker = Worker(worker, std::sync::OnceLock::new(), None);
    worker.join(coordinator, "w");
    wait(
        || format!("the welcome named no proxies: {}", worker.status()),
        || {
            let proxies = &worker.status()["proxies"];
            (proxies["claude"] == true && proxies["git"][0] == "git.example.dev").then_some(())
        },
    );
    worker
}

/// Ana's worker comes up on the socket the admin's link calls: its one
/// sandbox, `shop`, is listed from then on.
fn ana_lists_shop(worker: &Worker) {
    let runtime = PathBuf::from(worker.0.instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let admin = crate::world::people::admin();
    crate::world::people_overview::stand_in_peer(
        &runtime.join(format!("vendetta/links/ana/{admin}.sock")),
        crate::world::people_overview::peer_answers(
            "ana",
            "Ana",
            "0000000000000000",
            &[("shop", "running")],
            json!([]),
            "K7Q-2MX",
        ),
    );
}

const SHOP: &str = "instance:ana/sandbox:shop";

#[test]
fn a_target_told_before_it_is_known_is_served_once_it_is_with_its_files() {
    timers(&[("COORDINATOR_POLL", "200"), ("CLAUDE_SOURCES", "100")]);
    let coordinator = Coordinator::start(SILENT);
    let worker = with_ana(&coordinator);
    let ana = worker.state().join("people/ana/targets");
    let (claude, git) = (ana.join("sandboxes/shop"), ana.join("git/shop"));
    let served = [claude.join("claude.sock"), git.join("git.sock")];

    // Told while ana's worker has not listed it, as just after a restart;
    // a target this worker never has, and a path, among them.
    worker.0.run(|| {
        crate::worker::proxies::folders(vec![
            told("host", &["claude.sock", "git.sock"], Some("[host]\n")),
            told(
                SHOP,
                &["claude.sock", "git.sock", "../x.sock"],
                Some("[shop]\n"),
            ),
            told(
                "instance:bo/sandbox:lab",
                &["claude.sock", "git.sock"],
                Some("[lab]\n"),
            ),
        ])
    });
    let host = worker.state().join("coordinator/proxies");
    assert_eq!(
        std::fs::read_to_string(host.join("gitconfig")).unwrap(),
        "[host]\n"
    );
    assert!(host.join("git.sock").exists());
    assert!(!served.iter().any(|socket| socket.exists()));
    assert!(!git.join("gitconfig").exists());

    // A connection handed over from before the restart waits for it.
    let (mut client, handed) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(WAIT)).unwrap();
    client
        .write_all(b"POST /v1/messages HTTP/1.1\r\nhost: x\r\n\r\n")
        .unwrap();
    worker.0.run(|| {
        crate::worker::proxies::adopt_awaiting(vec![crate::worker::proxies::AwaitingStream {
            target: SHOP.into(),
            socket: "claude.sock".into(),
            remaining_ms: WAIT.as_millis() as u64,
            stream: handed,
        }])
    });

    // Ana's worker lists it: served, with no new word.
    ana_lists_shop(&worker);
    let serving = || {
        (served.iter().all(|socket| socket.exists())
            && std::fs::read_to_string(git.join("gitconfig")).is_ok_and(|text| text == "[shop]\n"))
        .then_some(())
    };
    wait(
        || format!("listed, {SHOP} is not served in {}", ana.display()),
        serving,
    );
    // Its connections, the waiting one too, go to the coordinator, which
    // ends them, as its proxy serves no socket there: none is refused here.
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert_eq!(answer, "");
    assert_eq!(ask(&served[0]), "");

    // Gone from this worker, it is served no more; back, it is again.
    let registry = worker.state().join("instances.json");
    let people = std::fs::read(&registry).unwrap();
    std::fs::write(&registry, r#"{"instances": []}"#).unwrap();
    wait(
        || format!("gone, {SHOP} is still served"),
        || (!served.iter().any(|socket| socket.exists())).then_some(()),
    );
    std::fs::remove_file(git.join("gitconfig")).unwrap();
    std::fs::write(&registry, people).unwrap();
    wait(|| format!("back, {SHOP} is not served"), serving);
    assert!(!worker.state().join("people/bo").exists());
}

/// A listener on `path`, as the worker before this one served it, and its inode.
fn bound(path: &std::path::Path) -> (UnixListener, u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(path).unwrap();
    (listener, std::fs::metadata(path).unwrap().ino())
}

#[test]
fn listeners_waiting_for_their_target_outlast_restart_after_restart() {
    timers(&[("COORDINATOR_POLL", "200"), ("CLAUDE_SOURCES", "100")]);
    let coordinator = Coordinator::start(SILENT);
    let mut worker = with_ana(&coordinator);
    let ana = worker.state().join("people/ana/targets");
    let sockets = ["sandboxes/shop/claude.sock", "git/shop/git.sock"].map(|at| ana.join(at));
    // Before the coordinator's first word one waits too, until a word without it.
    let (listener, _) = bound(&sockets[1]);
    worker.0.run(|| {
        let early = (SHOP.into(), "git.sock".into(), sockets[1].clone(), listener);
        crate::worker::proxies::adopt(vec![early]);
        crate::worker::proxies::refresh();
        assert!(sockets[1].exists());
        crate::worker::proxies::folders(vec![told(SHOP, &["claude.sock"], None)]);
        assert!(!sockets[1].exists());
    });

    let bo = worker
        .state()
        .join("people/bo/targets/sandboxes/lab/claude.sock");
    worker.0.run(|| {
        crate::worker::proxies::folders(vec![told(SHOP, &["claude.sock", "git.sock"], None)])
    });

    let mut handed = Vec::new();
    let mut inodes = Vec::new();
    for (name, path) in ["claude.sock", "git.sock"].into_iter().zip(&sockets) {
        let (listener, inode) = bound(path);
        handed.push((SHOP.to_owned(), name.to_owned(), path.clone(), listener));
        inodes.push(inode);
    }
    // One the coordinator's word does not name closes.
    let (listener, _) = bound(&bo);
    handed.push((
        "instance:bo/sandbox:lab".into(),
        "claude.sock".into(),
        bo.clone(),
        listener,
    ));
    let mut early = UnixStream::connect(&sockets[1]).unwrap();
    early.set_read_timeout(Some(WAIT)).unwrap();

    // Ana's worker lists nothing all along: still handed on, each time.
    for restart in 1..=2 {
        let next = worker.0.run(|| {
            crate::worker::proxies::adopt(handed);
            crate::worker::proxies::refresh();
            crate::worker::proxies::stop_for_handover().listeners
        });
        handed = next
            .into_iter()
            .filter(|(target, ..)| target.starts_with("instance:"))
            .collect();
        let names: Vec<_> = handed
            .iter()
            .map(|(target, name, ..)| (target.as_str(), name.as_str()))
            .collect();
        assert_eq!(
            names,
            [(SHOP, "claude.sock"), (SHOP, "git.sock")],
            "restart {restart} did not hand on what waits"
        );
        assert!(!bo.exists(), "a socket the word does not name stayed");
        worker = worker.restart();
    }
    worker.0.run(|| crate::worker::proxies::adopt(handed));
    ana_lists_shop(&worker);
    // Accepted, and ended: the coordinator serves nothing there.
    assert_eq!(early.read(&mut [0; 8]).unwrap(), 0);
    let now: Vec<_> = sockets
        .iter()
        .map(|path| std::fs::metadata(path).unwrap().ino())
        .collect();
    assert_eq!(now, inodes);
}

/// This worker's own proxy may bind the path a listener waits on: its socket
/// stays when that listener closes, moves or is handed on.
#[test]
fn a_waiting_listener_leaves_the_socket_another_proxy_bound_there() {
    timers(&[("COORDINATOR_POLL", "200"), ("CLAUDE_SOURCES", "100")]);
    let coordinator = Coordinator::start(SILENT);
    let worker = with_ana(&coordinator);
    let targets = worker.state().join("people/ana/targets");
    let path = targets.join("sandboxes/shop/claude.sock");
    let before = targets.join("before/shop/claude.sock");
    let named = |sockets| crate::worker::proxies::folders(vec![told(SHOP, sockets, None)]);
    // One waits on `path` while the word names it, then another proxy takes over.
    let taken_over = |path: &PathBuf| {
        named(&["claude.sock"]);
        let (listener, _) = bound(path);
        let handed = (SHOP.into(), "claude.sock".into(), path.clone(), listener);
        crate::worker::proxies::adopt(vec![handed]);
        crate::worker::proxies::refresh();
        assert!(path.exists(), "it did not wait");
        std::fs::remove_file(path).unwrap();
        bound(path)
    };
    let stays = |path: &PathBuf, (own, inode): (UnixListener, u64), when: &str| {
        let now = std::fs::metadata(path).map(|meta| meta.ino()).ok();
        assert_eq!(now, Some(inode), "{when}: the other proxy's socket went");
        UnixStream::connect(path).unwrap();
        own.set_nonblocking(true).unwrap();
        own.accept().expect(when);
        std::fs::remove_file(path).unwrap();
    };

    worker.0.run(|| {
        let own = taken_over(&path);
        named(&["git.sock"]);
        stays(&path, own, "the word no longer names it");
    });

    // Its target, once known, is served at another path.
    let own = worker.0.run(|| taken_over(&before));
    ana_lists_shop(&worker);
    wait(
        || format!("{SHOP} is not served"),
        || path.exists().then_some(()),
    );
    stays(&before, own, "served elsewhere");

    // Handed on, the next worker would take the other's socket for its own.
    std::fs::write(
        worker.state().join("instances.json"),
        r#"{"instances": []}"#,
    )
    .unwrap();
    wait(
        || format!("gone, {SHOP} is still served"),
        || (!path.exists()).then_some(()),
    );
    worker.0.run(|| {
        let own = taken_over(&path);
        let handed = crate::worker::proxies::stop_for_handover().listeners;
        assert!(handed.iter().all(|(target, ..)| target != SHOP));
        stays(&path, own, "handed on");
    });
}

/// A worker with ana's `shop` and its own `lab` served, and their sockets:
/// ana's, then its own, `claude.sock` first.
fn both_served(coordinator: &Coordinator) -> (Worker, [PathBuf; 4]) {
    let worker = with_ana(coordinator);
    let word = |text| {
        ["host", SHOP, "sandbox:lab"]
            .map(|target| told(target, &["claude.sock", "git.sock"], Some(text)))
            .to_vec()
    };
    worker
        .0
        .run(|| crate::worker::proxies::folders(word("[one]\n")));
    ana_lists_shop(&worker);
    let state = worker.state();
    let sockets = [
        "people/ana/targets/sandboxes/shop/claude.sock",
        "people/ana/targets/git/shop/git.sock",
        "sandboxes/lab/claude/claude.sock",
        "sandboxes/lab/git/git.sock",
    ]
    .map(|at| state.join(at));
    serving(&worker, &sockets, [true; 4]);
    (worker, sockets)
}

/// Waits until exactly the `sockets` that `are` are served, and stays so at a pass.
fn serving(worker: &Worker, sockets: &[PathBuf; 4], are: [bool; 4]) {
    let now = || sockets.each_ref().map(|socket| socket.exists());
    wait(
        || format!("served {:?}, not {are:?}", now()),
        || (now() == are).then_some(()),
    );
    worker.0.run(crate::worker::proxies::refresh);
    assert_eq!(now(), are);
}

/// The targets the git proxy asks for and gets, and those the coordinator's
/// Claude proxy serves the login to.
fn asked(worker: &Worker) -> (Vec<String>, Vec<String>) {
    worker.0.run(|| {
        let git = vendetta_people::git_proxy::targets_value().targets;
        let claude =
            vendetta_people::claude_proxy::targets_value(vendetta_base::logins::Login::Coordinator);
        let claude = claude.targets.into_iter().filter(|target| target.claude);
        (
            git.into_iter().map(|target| target.id).collect(),
            claude.map(|target| target.id).collect(),
        )
    })
}

#[test]
fn a_config_that_cannot_be_read_keeps_its_sandboxes_and_no_login_taken_away() {
    timers(&[("COORDINATOR_POLL", "200"), ("CLAUDE_SOURCES", "100")]);
    let coordinator = Coordinator::start(SILENT);
    let (worker, sockets) = both_served(&coordinator);
    let all = ["sandbox:lab", SHOP, "host"].map(str::to_owned).to_vec();
    let not_anas = ["sandbox:lab", "host"].map(str::to_owned).to_vec();

    // Half-saved, as an editor may leave it for a moment: nothing goes.
    std::fs::write(worker.0.config(), "[people\n").unwrap();
    serving(&worker, &sockets, [true; 4]);
    assert_eq!(asked(&worker), (all.clone(), all.clone()));

    // Ana's logins taken away meanwhile go at once, and both proxies hear it.
    share(&worker.state(), &[]);
    serving(&worker, &sockets, [false, false, true, true]);
    assert_eq!(asked(&worker), (not_anas.clone(), not_anas.clone()));

    // So does ana, removed.
    share(&worker.state(), ANAS);
    serving(&worker, &sockets, [true; 4]);
    std::fs::write(
        worker.state().join("instances.json"),
        r#"{"instances": []}"#,
    )
    .unwrap();
    serving(&worker, &sockets, [false, false, true, true]);
    assert_eq!(asked(&worker), (not_anas.clone(), not_anas));
}

#[test]
fn sharing_that_cannot_be_read_serves_no_login_it_may_have_taken_away() {
    timers(&[("COORDINATOR_POLL", "200"), ("CLAUDE_SOURCES", "100")]);
    let coordinator = Coordinator::start(SILENT);
    let (worker, sockets) = both_served(&coordinator);
    write_private(&worker.state().join("sharing.json"), "{");
    // The owner's git is never shared away; whose Claude login lab takes is.
    serving(&worker, &sockets, [false, false, false, true]);
    let host = worker.state().join("coordinator/proxies/claude.sock");
    assert!(host.exists());
    assert_eq!(
        asked(&worker),
        (
            vec!["sandbox:lab".into(), "host".into()],
            vec!["host".into()]
        )
    );
    share(&worker.state(), ANAS);
    serving(&worker, &sockets, [true; 4]);
}

const ROUTED_CONFIG: &str = "[harnesses.routed]\ncommand = [\"/bin/true\"]\n";

/// Worker `w`, joined to a coordinator whose proxy serves its logins.
fn routing() -> (Coordinator, Worker) {
    timers(&[("COORDINATOR_POLL", "50"), ("CLAUDE_SOURCES", "50")]);
    let coordinator = Coordinator::start(SILENT);
    let worker = Worker::start("w", ROUTED_CONFIG);
    worker.join(&coordinator, "w");
    served(&worker);
    (coordinator, worker)
}

fn served(worker: &Worker) {
    wait(
        || {
            format!(
                "the coordinator does not serve its logins: {}",
                worker.status()
            )
        },
        || (worker.status()["proxies"]["claude"] == true).then_some(()),
    );
}

/// [`ROUTED`](vendetta_layers_testing::ROUTED)'s entry in `launch_options`:
/// its default login's source, the logins it offers, and those of them said
/// missing, each `codex/own`.
fn routed(worker: &Worker) -> (String, Vec<String>, Vec<String>) {
    let options = worker.call("launch_options", json!({}));
    let entry = options["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["provider"] == vendetta_layers_testing::ROUTED)
        .unwrap_or_else(|| panic!("not launchable: {options}"));
    let logins = entry["logins"].as_array().unwrap();
    let name = |login: &Value| {
        let part = |key: &str| login[key].as_str().unwrap().to_owned();
        format!("{}/{}", part("provider"), part("source"))
    };
    (
        name(&entry["default_login"]),
        logins.iter().map(name).collect(),
        logins
            .iter()
            .filter(|login| login["missing"] == true)
            .map(name)
            .collect(),
    )
}

/// What [`routed`] gives.
fn row(default: &str, offered: &[&str], missing: &[&str]) -> (String, Vec<String>, Vec<String>) {
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    (default.to_owned(), owned(offered), owned(missing))
}

const ALL: [&str; 4] = [
    "codex/own",
    "codex/coordinator",
    "google/own",
    "google/coordinator",
];

/// Neither side has a Codex login.
fn no_codex() -> (String, Vec<String>, Vec<String>) {
    row(
        "codex/own",
        &["codex/own", "google/own", "google/coordinator"],
        &["codex/own"],
    )
}

/// The logins its agents take unless a start names others.
fn taken(worker: &Worker) -> Value {
    let taken = worker
        .0
        .run(|| vendetta_agents::agents::logins::defaults(vendetta_layers_testing::ROUTED));
    serde_json::to_value(taken).unwrap()
}

/// The coordinator's Claude proxy says which logins it has.
fn says(worker: &Worker, source: Value) {
    let report = json!({"source": source, "targets": []});
    let report = serde_json::from_value(report).unwrap();
    worker
        .0
        .run(|| vendetta_people::claude_proxy::report(&report, true))
        .unwrap();
}

/// It has Claude's and Google's, and Codex's as `codex` says.
fn has(codex: bool) -> Value {
    json!({"present": true, "codex": {"present": codex}, "agy": {"present": true}})
}

/// It has not looked for its Codex and Google logins.
fn unasked() -> Value {
    json!({"present": true, "codex": null, "agy": null})
}

/// #736: `auto` takes from the coordinator only a login it has, or may have.
#[test]
fn a_login_the_coordinator_says_it_has_none_of_is_this_workers_own() {
    let (_coordinator, worker) = routing();
    // Not known yet, then not asked for yet: the coordinator's.
    assert_eq!(routed(&worker).0, "codex/coordinator");
    let with = row("codex/coordinator", &ALL, &[]);
    says(&worker, unasked());
    assert_eq!(routed(&worker), with);

    // It looked, and has no Codex login; nor has the harness, which says so.
    says(&worker, has(false));
    assert_eq!(routed(&worker), no_codex());
    assert_eq!(
        taken(&worker),
        json!({"codex": "own", "google": "coordinator"})
    );
    let refused = worker
        .try_call(
            "create_agent",
            json!({"cwd": worker.state(), "provider": "routed",
                "login": {"provider": "codex", "source": "coordinator"}}),
        )
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("login_unavailable: the coordinator has no Codex login"),
        "{refused}"
    );

    // Signed in there since.
    says(&worker, has(true));
    assert_eq!(routed(&worker), with);
}

/// Kept over a restart, and by a report that says nothing of it.
#[test]
fn the_logins_the_coordinator_said_it_has_none_of_outlast_a_restart() {
    let (_coordinator, worker) = routing();
    says(&worker, has(false));
    let worker = worker.restart();
    assert_eq!(taken(&worker)["codex"], "own");
    served(&worker);
    says(&worker, unasked());
    wait(
        || format!("linked again: {:?}", routed(&worker)),
        || (routed(&worker) == no_codex()).then_some(()),
    );
}

/// A source named in the config stays as named: listed, and said missing,
/// as the worker's own is.
#[test]
fn a_coordinators_login_the_config_names_is_never_swapped() {
    let (_coordinator, worker) = routing();
    says(&worker, has(false));
    let config = std::fs::read_to_string(worker.0.config()).unwrap();
    let named = config.replace(
        ROUTED_CONFIG,
        &format!("{ROUTED_CONFIG}logins = {{ codex = \"coordinator\" }}\n"),
    );
    assert_ne!(named, config);
    std::fs::write(worker.0.config(), named).unwrap();
    wait(
        || format!("the config's source is not taken: {}", taken(&worker)),
        || (taken(&worker)["codex"] == "coordinator").then_some(()),
    );
    assert_eq!(
        routed(&worker),
        row(
            "codex/coordinator",
            &ALL,
            &["codex/own", "codex/coordinator"]
        )
    );
}

/// Nor is one no coordinator serves it, as where the worker joined none:
/// said so, as signing in there would not help.
#[test]
fn a_named_coordinators_login_nothing_serves_is_said_unserved() {
    let config = format!("{ROUTED_CONFIG}logins = {{ codex = \"coordinator\" }}\n");
    let worker = Worker::start("w", &config);
    let offered = ["codex/own", "codex/coordinator", "google/own"];
    assert_eq!(routed(&worker), row("codex/coordinator", &offered, &[]));
    let (logins, _) = worker
        .0
        .run(|| vendetta_agents::agents::logins::offered(vendetta_layers_testing::ROUTED));
    let unserved: Vec<bool> = logins.iter().map(|login| login.unserved).collect();
    assert_eq!(unserved, [false, true, false]);
}

/// Sharing says where this worker's own agents take Claude's.
#[test]
fn sharing_says_this_workers_claude_where_the_coordinator_has_none() {
    let (_coordinator, worker) = routing();
    let sharing = || {
        let overview = worker.owner("people_overview", json!({}));
        let login = &overview["host"]["sharing"][0]["login"];
        (login["uses"].clone(), login["default"].clone())
    };
    let both = |source: &str| (json!(source), json!(source));
    assert_eq!(sharing(), both("coordinator"));
    says(&worker, json!({"present": false}));
    assert_eq!(sharing(), both("own"));
}
