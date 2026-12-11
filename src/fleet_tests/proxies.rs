//! A joined worker's login sockets before the coordinator's first word on
//! them (#417): there from the link on, a connection then waiting for the
//! word and refused with why when it does not come, piped once it does.

use super::*;
use std::os::unix::net::UnixStream;
use vendetta_base::link::wire::Folder;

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
