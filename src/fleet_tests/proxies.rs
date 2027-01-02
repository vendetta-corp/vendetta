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
use vendetta_base::{
    link::wire::{File, Folder},
    logins::Login,
};

/// What a request on `socket` gets back: an HTTP answer, or nothing when
/// the connection just ends.
fn ask(socket: &std::path::Path) -> String {
    let mut stream =
        UnixStream::connect(socket).unwrap_or_else(|error| panic!("{}: {error}", socket.display()));
    stream.set_read_timeout(Some(WAIT)).unwrap();
    // A refusal may come, and the connection end, before all of it is written.
    let _ = stream.write_all(b"POST /v1/messages HTTP/1.1\r\nhost: x\r\ncontent-length: 0\r\n\r\n");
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
        ("LEASE_TTL", "500"),
    ]);
    // A holder that never says what its folders hold: the coordinator never
    // has a word on this worker's.
    let coordinator = Coordinator::start("");
    let _holder = holder(&coordinator, "h", HOSTS, Arc::new(|_, _| None));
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

    // The word has claude.sock: its connection goes to the holder, which
    // ends it, serving no socket there; agy.sock still waits.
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

/// The coordinator is replaced by a newer one just as a worker has stepped
/// down for the old one (#1294): the worker links at the newest by itself, and
/// a model request under way since before ends whole.
#[test]
fn a_worker_that_stepped_down_as_the_coordinator_was_updated_links_at_the_newest() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let coordinator = Coordinator::start("");
    // The holder's proxy, which answers in two halves.
    let folder = vendetta_layers_testing::tempdir().unwrap();
    let served = folder.path().join("claude.sock");
    let proxy = UnixListener::bind(&served).unwrap();
    let path = served.clone();
    let _holder = holder(
        &coordinator,
        "h",
        HOSTS,
        Arc::new(move |_, _| Some(path.clone())),
    );
    let worker = Worker::start("w", "");
    let id = worker.join(&coordinator, "w");
    let host = vendetta_base::proxies::HOST;
    let socket = worker.state().join("coordinator/proxies/claude.sock");
    wait(
        || format!("linked, it has no {}", socket.display()),
        || socket.exists().then_some(()),
    );
    worker
        .0
        .run(|| crate::worker::proxies::folders(vec![told(host, &["claude.sock"], None)]));
    let mut asks = UnixStream::connect(&socket).unwrap();
    asks.set_read_timeout(Some(WAIT)).unwrap();
    asks.write_all(b"question").unwrap();
    let (mut answers, _) = proxy.accept().unwrap();
    answers.set_read_timeout(Some(WAIT)).unwrap();
    let mut heard = [0; 8];
    answers.read_exact(&mut heard).unwrap();
    answers.write_all(b"first,").unwrap();
    let mut first = [0; 6];
    asks.read_exact(&mut first).unwrap();

    let state = || {
        let listed = coordinator.world.workers().unwrap();
        let listed = listed.into_iter().find(|one| one.id == id).unwrap();
        serde_json::to_value(listed.state).unwrap()
    };
    coordinator.cut();
    wait(
        || format!("cut, it is {}", state()),
        || (state() == "unreachable").then_some(()),
    );
    coordinator.older_for(2);
    coordinator.restore();
    wait(
        || format!("refused {:?}, it is {}", coordinator.refused(), state()),
        || (state() == "linked").then_some(()),
    );
    // Its third hello, at 7, was the first this coordinator heard.
    assert_eq!(coordinator.refused(), [LINK_PROTOCOL, LINK_PROTOCOL - 1]);
    answers.write_all(b"second").unwrap();
    drop(answers);
    let mut rest = String::new();
    asks.read_to_string(&mut rest).unwrap();
    assert_eq!((&first, rest.as_str()), (b"first,", "second"));
}

const HOSTS: &[&str] = &["git.example.dev"];

/// A coordinator and a holder that says nothing of its folders, so the only
/// word is the test's.
fn silent(rules: &str) -> (Coordinator, Holder) {
    let coordinator = Coordinator::start(rules);
    let holder = holder(&coordinator, "h", HOSTS, Arc::new(|_, _| None));
    (coordinator, holder)
}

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
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let (coordinator, _holder) = silent("");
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
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let (coordinator, _holder) = silent("");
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
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let (coordinator, _holder) = silent("");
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
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let (coordinator, _holder) = silent("");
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
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("CLAUDE_SOURCES", "100"),
        ("LEASE_TTL", "500"),
    ]);
    let (coordinator, _holder) = silent("");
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

const ROUTED: &str = "[harnesses.routed]\ncommand = [\"/usr/bin/true\"]\n";

/// Worker `w` with `config`, joined to a coordinator whose proxy serves its logins.
fn routing(config: &str) -> (Coordinator, Worker, Holder) {
    routing_under("", config)
}

/// As [`routing`], under the coordinator's placement `rules`.
fn routing_under(rules: &str, config: &str) -> (Coordinator, Worker, Holder) {
    timers(&[
        ("COORDINATOR_POLL", "50"),
        ("CLAUDE_SOURCES", "50"),
        ("LEASE_TTL", "500"),
    ]);
    let coordinator = Coordinator::start(rules);
    let holder = holder(&coordinator, "h", HOSTS, Arc::new(|_, _| None));
    let worker = Worker::start("w", config);
    worker.join(&coordinator, "w");
    wait(
        || format!("its logins are not served: {}", worker.status()),
        || (worker.status()["proxies"]["claude"] == true).then_some(()),
    );
    (coordinator, worker, holder)
}

/// What a proxy says of a login where it looked and there is none.
fn none() -> Value {
    json!({"present": false, "refresh": vendetta_protocol::rpc::ui::SIGNED_OUT})
}

/// The coordinator's Claude proxy says which logins it has.
fn says(worker: &Worker, source: Value) {
    let report = serde_json::from_value(json!({"source": source, "targets": []})).unwrap();
    worker
        .0
        .run(|| vendetta_people::claude_proxy::report(&report, None))
        .unwrap();
}

/// The login the menu starts [`ROUTED`]'s agents on, and those it offers.
fn menu(worker: &Worker) -> (String, Vec<String>) {
    let options = worker.call("launch_options", json!({}));
    let providers = options["providers"].as_array().unwrap();
    let entry = providers
        .iter()
        .find(|entry| entry["provider"] == vendetta_layers_testing::ROUTED)
        .unwrap_or_else(|| panic!("not launchable: {options}"));
    let name = |login: &Value| {
        let part = |key: &str| login[key].as_str().unwrap().to_owned();
        format!("{}/{}", part("provider"), part("source"))
    };
    let logins = entry["logins"].as_array().unwrap();
    (
        name(&entry["default_login"]),
        logins.iter().map(name).collect(),
    )
}

/// What Auto picks by: a login of the coordinator's is refused once it says that
/// there is none, not while it has not said, and each time it says other.
#[test]
fn a_harness_is_judged_anew_when_the_coordinator_says_which_logins_it_has() {
    timers(&[("HARNESSES", "600000")]);
    let (_coordinator, worker, _holder) =
        routing(&format!("{ROUTED}[claude]\nlogin = \"coordinator\"\n"));
    let refused = |what: &str, is: &dyn Fn(Option<&str>) -> bool| {
        wait(
            || what.to_owned(),
            || {
                let known =
                    (worker.0).run(|| crate::worker::harnesses::known(worker.0.config()))?;
                let routed = known
                    .harnesses
                    .iter()
                    .find(|one| one.harness == vendetta_layers_testing::ROUTED)?;
                is(routed.refused.as_deref()).then_some(())
            },
        );
    };
    refused("nothing said is no refusal", &|why| why.is_none());
    says(
        &worker,
        json!({"present": false, "codex": none(), "agy": none()}),
    );
    refused("it has none", &|why| {
        why.is_some_and(|why| why.contains("the coordinator has no"))
    });
    says(
        &worker,
        json!({"present": false, "codex": {"present": true}, "agy": {"present": true}}),
    );
    refused("it has one", &|why| why.is_none());
}

/// #736: `auto` takes from the coordinator only a login it has, or may have.
#[test]
fn a_login_the_coordinator_says_it_lacks_is_this_workers_own() {
    let (_coordinator, worker, _holder) = routing(ROUTED);
    let home = worker.state().join("fixture-home");
    std::fs::create_dir_all(&home).unwrap();
    worker.0.instance.set_var("FIXTURE_AGENT_DIR", &home);
    let all = [
        "codex/own",
        "codex/coordinator",
        "google/own",
        "google/coordinator",
    ];
    let whole = |default: &str| (default.to_owned(), all.map(str::to_owned).to_vec());
    // Not looked for yet, it may have them.
    says(
        &worker,
        json!({"present": true, "codex": null, "agy": null}),
    );
    assert_eq!(menu(&worker), whole("codex/coordinator"));

    // Nor may one it could not read be taken for none.
    let codex = |said: Value| json!({"present": true, "codex": said, "agy": {"present": true}});
    says(&worker, codex(json!({"present": false})));
    assert_eq!(menu(&worker), whole("codex/coordinator"));

    says(&worker, codex(none()));
    let (default, offered) = menu(&worker);
    assert_eq!(default, "codex/own");
    assert_eq!(offered, ["codex/own", "google/own", "google/coordinator"]);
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

    // Nor has this worker one: a start still takes its own, which can sign in.
    let marked = || {
        let options = worker.call("launch_options", json!({}));
        let providers = options["providers"].as_array().unwrap();
        let entry = providers
            .iter()
            .find(|entry| entry["provider"] == vendetta_layers_testing::ROUTED)
            .unwrap();
        let logins = entry["logins"].as_array().unwrap().iter();
        logins
            .filter(|login| login["signed_out"] == true)
            .map(|login| format!("{}/{}", login["provider"], login["source"]).replace('"', ""))
            .collect::<Vec<_>>()
    };
    assert!(marked().is_empty());
    let signed_out = home.join("signed-out");
    std::fs::write(&signed_out, "").unwrap();
    assert_eq!(marked(), ["codex/own"]);
    assert_eq!(menu(&worker), (default, offered));
    std::fs::remove_file(&signed_out).unwrap();
    assert!(marked().is_empty());

    // What it said holds over a restart, before it says any again.
    let worker = worker.restart();
    assert_eq!(menu(&worker).0, "codex/own");
    wait(
        || format!("its logins are not served: {}", worker.status()),
        || (worker.status()["state"] == "linked").then_some(()),
    );
    assert_eq!(menu(&worker).0, "codex/own");

    // None it is, until it is seen there.
    says(&worker, codex(json!({"present": false})));
    assert_eq!(menu(&worker).0, "codex/own");
    says(&worker, codex(json!({"present": true})));
    assert_eq!(menu(&worker), whole("codex/coordinator"));

    // Sharing says where this worker's own agents take Claude's.
    let claude = || {
        let overview = worker.owner("people_overview", json!({}));
        overview["host"]["sharing"][0]["login"]["uses"].clone()
    };
    assert_eq!(claude(), "coordinator");
    says(&worker, none());
    assert_eq!(claude(), "own");
    // And so does the status, where the host has one row.
    let status = worker.call("claude_login", json!({}));
    let hosts: Vec<_> = (status["targets"].as_array().unwrap().iter())
        .filter(|target| target["id"] == "host")
        .map(|target| target["login"].clone())
        .collect();
    assert_eq!(hosts, ["own"], "{status}");
}

/// An agy that runs on the coordinator's login keeps the key in its token file
/// while the coordinator is signed out; set to its own login, it goes.
#[test]
fn a_running_agy_keeps_its_key_while_the_coordinator_is_signed_out() {
    let (_coordinator, worker, _holder) = routing("");
    let key = worker.0.run(|| {
        let home = vendetta_protocol_rt::dirs::var_os("HOME").unwrap();
        std::path::PathBuf::from(home).join(".gemini/antigravity-cli/antigravity-oauth-token")
    });
    std::fs::create_dir_all(key.parent().unwrap()).unwrap();
    std::fs::write(
        &key,
        r#"{"token": {"access_token": "vendetta-agy-of-this-test"}}"#,
    )
    .unwrap();
    for agy in [none(), json!({"present": true}), none()] {
        says(&worker, json!({"present": true, "agy": agy}));
        worker.0.run(crate::worker::proxies::refresh);
        assert!(key.exists(), "taken from a running agy: {agy}");
    }
    worker.0.run(|| {
        let own = vendetta_base::settings::claude::Settings {
            login: vendetta_base::settings::claude::Default::Own,
        };
        vendetta_people::claude_proxy::configure(&own, &Default::default());
        crate::worker::proxies::refresh();
    });
    assert!(!key.exists(), "left on this worker's own login");
}

/// A login a rule denies as this worker's own does not fall back, so one that
/// starts on another of the coordinator's, or resumes on them all, still may.
#[test]
fn a_login_denied_as_its_own_stays_the_coordinators_where_it_lacks_it() {
    use vendetta_projects::rules;
    use vendetta_protocol::{
        LoginProvider::{Codex, Google},
        rpc::launch::LoginPick,
    };
    let (_coordinator, worker, _holder) = routing_under(
        "[[placement]]\ndeny = \"*\"\nlogin = { codex = \"own\" }\n",
        ROUTED,
    );
    wait(
        || "the coordinator's rules did not come".to_owned(),
        || {
            let rules = worker.0.run(vendetta_base::placement::active).rules;
            (!rules.is_empty()).then_some(())
        },
    );
    says(
        &worker,
        json!({"present": true, "codex": none(), "agy": {"present": true}}),
    );
    let all = [Codex, Google].map(|login| (login, Login::Coordinator));
    worker.0.run(|| {
        let pick: LoginPick =
            serde_json::from_value(json!({"provider": "google", "source": "coordinator"})).unwrap();
        let taken = rules::resolve("", "routed", Some(pick)).unwrap();
        assert_eq!(taken.logins, all.into());
        // The kept logins of one that resumes.
        rules::check("", "routed", &taken).unwrap();

        // Named, its own is refused as before.
        let pick: LoginPick =
            serde_json::from_value(json!({"provider": "codex", "source": "own"})).unwrap();
        let refused = rules::resolve("", "routed", Some(pick)).unwrap_err();
        assert!(refused.to_string().contains("_denied"), "{refused}");
    });
}

/// #487: a create naming a login's provider alone takes its other source where
/// rules deny the configured one; one naming the source is refused.
#[test]
fn a_login_named_without_its_source_moves_where_that_is_denied() {
    use vendetta_protocol::{LoginProvider::Codex, rpc::ui::LoginSource};
    let (_coordinator, worker, _holder) = routing_under(
        "[[placement]]\ndeny = \"*\"\nlogin = { codex = \"coordinator\" }\n",
        &format!("{ROUTED}logins = {{ codex = \"coordinator\" }}\n"),
    );
    wait(
        || "the coordinator's rules did not come".to_owned(),
        || {
            let rules = worker.0.run(vendetta_base::placement::active).rules;
            (!rules.is_empty()).then_some(())
        },
    );
    let resolve = |pick: Value| {
        let pick = serde_json::from_value(pick).unwrap();
        (worker.0).run(|| vendetta_projects::rules::resolve("", "routed", Some(pick)))
    };
    let taken = resolve(json!({"provider": "codex"})).unwrap();
    let pick = taken.pick().unwrap();
    assert_eq!((pick.provider, pick.source), (Codex, LoginSource::Own));
    let named = json!({"provider": "codex", "source": "coordinator"});
    let refused = resolve(named).unwrap_err().to_string();
    assert!(refused.starts_with("login_denied"), "{refused}");
}

/// A source the config names is never swapped.
#[test]
fn a_named_coordinators_login_stays_where_the_coordinator_lacks_it() {
    let (_coordinator, worker, _holder) =
        routing(&format!("{ROUTED}logins = {{ codex = \"coordinator\" }}\n"));
    says(
        &worker,
        json!({"present": true, "codex": none(), "agy": null}),
    );
    let (default, offered) = menu(&worker);
    assert_eq!(default, "codex/coordinator");
    assert!(offered.contains(&default), "{offered:?}");
}

/// The agent of `conversation` that runs on `worker` now, idle after a reply, and
/// the login its process was started on.
fn idle_on(worker: &Worker, conversation: &str) -> (crate::world::Agent, Value, String) {
    let listed = || {
        worker.call("list_agents", json!({}))["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["conversation_key"] == conversation)
            .cloned()
    };
    let agent = wait(|| format!("{conversation} listed"), listed);
    let pid = agent["pid"].as_u64().unwrap() as u32;
    let process = worker.0.agent_at(pid);
    worker.0.reply(&process, "Done.");
    worker.0.status(&process, json!({"state": "idle"}));
    let agent = wait(
        || format!("{conversation} listed idle"),
        || listed().filter(|agent| agent["state"] == "idle"),
    );
    let info = worker.call("agent_info", json!({"conversation_key": conversation}));
    let part = |key: &str| info["login"][key].as_str().unwrap_or_default().to_owned();
    (
        process,
        agent,
        format!("{}/{}", part("provider"), part("source")),
    )
}

/// An agent, and the Master, go on with their conversation on another login, and
/// stay on it at the next restart; a login that is not there stops nothing.
#[test]
fn a_restart_moves_a_running_agent_to_another_login() {
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::LOGINS, "codex,google") };
    timers(&[
        ("LEASE_TTL", "500"),
        ("COORDINATOR_POLL", "50"),
        ("CLAUDE_SOURCES", "50"),
        ("AGENT_SCAN", "250"),
    ]);
    // The holder enrolls first, and the first worker would run the Master.
    let (coordinator, _holder) = silent("master_worker = \"w\"");
    let worker = Worker::with_tmux("w", None, |_| {
        "[master.start]\nharness = \"fixture\"\n".to_owned()
    });
    worker.join(&coordinator, "w");
    wait(
        || format!("its logins are not served: {}", worker.status()),
        || (worker.status()["proxies"]["claude"] == true).then_some(()),
    );
    let folder = worker.0.dir.join("member");
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let own = json!({"provider": "codex", "source": "own"});
    worker.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": folder, "project": "Work", "login": own}),
    );
    worker.owner("start_master", json!({}));
    let conversation = |master: bool| {
        wait(
            || format!("listed, the Master: {master}"),
            || {
                let listed = worker.call("list_agents", json!({}));
                let mut agents = listed["agents"].as_array()?.iter();
                let named = |agent: &&Value| {
                    (agent["master"] == true) == master && agent["session_id"] != ""
                };
                agents.find(named)?["conversation_key"]
                    .as_str()
                    .map(str::to_owned)
            },
        )
    };
    let (member, master) = (conversation(false), conversation(true));
    let restart = |agent: &Value, login: Value| {
        let mut ask = json!({"id": agent["conversation_key"]});
        if !login.is_null() {
            ask["login"] = login;
        }
        worker.owner("restart_agent", ask)
    };
    // Only the owner restarts the Master, and only where it would start again.
    let kept = |why: &str, answer: Value| {
        assert_eq!(answer["restarted"], false, "{answer}");
        assert!(
            answer["reason"].as_str().unwrap().starts_with(why),
            "{answer}"
        );
    };
    let caller = worker.0.start_agent(&worker.0.dir, "caller");
    let (_master, running, _) = idle_on(&worker, &master);
    let forced = json!({"id": master, "force": true, "login": own});
    let agents = worker.0.as_agent(&caller, "restart_agent", forced);
    kept("master: Only its owner", agents.unwrap());
    let tmux = |args: &[&str]| {
        let done = worker.2.as_ref().unwrap().command(args);
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    };
    let pane = running["pane"].as_str().unwrap();
    let folder = running["cwd"].as_str().unwrap();
    let split = ["split-window", "-d", "-t", pane, "-c", folder, "-P", "-F"];
    let beside = tmux(&[&split[..], &["#{pane_id}", "sleep 600"]].concat());
    kept(
        "master: It would not start again",
        restart(&running, own.clone()),
    );
    tmux(&["kill-pane", "-t", &beside]);
    let (_same, still, _) = idle_on(&worker, &master);
    assert_eq!(still["pid"], running["pid"]);
    let coordinators = json!({"provider": "codex", "source": "coordinator"});
    for (conversation, first) in [(&member, "codex/own"), (&master, "codex/coordinator")] {
        let (_first, agent, login) = idle_on(&worker, conversation);
        assert_eq!(login, first);
        // Not there: refused, and it runs on.
        says(
            &worker,
            json!({"present": true, "codex": {"present": true}, "agy": none()}),
        );
        for (pick, why) in [
            (
                json!({"provider": "google", "source": "coordinator"}),
                "login_unavailable: ",
            ),
            (json!({"provider": "claude"}), "unsupported: "),
            (
                if first == "codex/own" {
                    own.clone()
                } else {
                    coordinators.clone()
                },
                "already: ",
            ),
        ] {
            let refused = restart(&agent, pick);
            assert_eq!(refused["restarted"], false, "{refused}");
            let reason = refused["reason"].as_str().unwrap();
            assert!(reason.starts_with(why), "{reason}");
        }
        let (_same, still, _) = idle_on(&worker, conversation);
        assert_eq!(still["pid"], agent["pid"]);

        let (pick, other) = if first == "codex/own" {
            (&coordinators, "codex/coordinator")
        } else {
            (&own, "codex/own")
        };
        let mut before = agent;
        let mut running = Vec::new();
        for login in [pick.clone(), Value::Null] {
            let restarted = restart(&before, login);
            assert_eq!(restarted["restarted"], true, "{restarted}");
            assert_eq!(restarted["conversation_key"], conversation.as_str());
            let (process, after, login) = idle_on(&worker, conversation);
            assert_ne!(after["pid"], before["pid"]);
            assert_eq!(after["master"], before["master"]);
            assert_eq!(login, other);
            before = after;
            running.push(process);
        }
    }
}

/// What the coordinator's proxy read of its Claude login is what each agent on
/// that login shows, whatever its harness can read itself; one on this
/// computer's own login shows none of it. A window past its reset is gone.
#[test]
fn an_agent_on_the_coordinators_login_shows_its_limits() {
    // SAFETY: as in `timers`.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::LOGINS, "claude") };
    timers(&[
        ("LEASE_TTL", "500"),
        ("COORDINATOR_POLL", "50"),
        ("CLAUDE_SOURCES", "50"),
        ("AGENT_SCAN", "250"),
    ]);
    let (coordinator, _holder) = silent("");
    let worker = Worker::with_tmux("w", None, |_| String::new());
    worker.join(&coordinator, "w");
    wait(
        || format!("its logins are not served: {}", worker.status()),
        || (worker.status()["proxies"]["claude"] == true).then_some(()),
    );
    let now = vendetta_protocol::now_ms_i64();
    let limit = |name: &str, used: f64, resets: i64| json!({"name": name, "used_percent": used, "resets_at_ms": resets, "as_of_ms": now - 1000});
    says(
        &worker,
        json!({"present": true, "limits": [
            limit("5-hour", 80.0, now - 1),
            limit("weekly", 42.0, now + 3_600_000),
        ]}),
    );
    for (source, shown) in [
        ("coordinator", json!([["weekly", 42.0, now - 1000]])),
        ("own", json!([])),
    ] {
        let folder = worker.0.dir.join(source);
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        worker.owner(
            "create_agent",
            json!({"provider": "fixture", "cwd": folder, "project": source,
                "login": {"provider": "claude", "source": source}}),
        );
        let conversation = wait(
            || format!("the agent on the {source} login is listed"),
            || {
                let listed = worker.call("list_agents", json!({}));
                let mut agents = listed["agents"].as_array()?.iter();
                agents.find(|agent| {
                    agent["cwd"]
                        .as_str()
                        .is_some_and(|cwd| cwd.ends_with(source))
                        && agent["session_id"] != ""
                })?["conversation_key"]
                    .as_str()
                    .map(str::to_owned)
            },
        );
        let info = worker.call("agent_info", json!({"conversation_key": conversation}));
        assert_eq!(info["login"]["source"], source, "{info}");
        let limits: Vec<Value> = info["limits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|limit| json!([limit["name"], limit["used_percent"], limit["as_of_ms"]]))
            .collect();
        assert_eq!(json!(limits), shown, "{info}");
    }
}
