//! The fleet's library (docs/skills-and-tools.md): on one computer, by its
//! plugin's lease, reached by the others through the coordinator.

use super::*;
use std::os::unix::net::{UnixListener, UnixStream};

const JOB: &str = "library";
/// A worker set to keep the library: its plugin says nothing, so the test
/// says for it.
const KEEPS: &str = "[plugins.library]\ncommand = [\"/bin/sh\", \"-c\", \"exec cat >/dev/null\"]\n";

fn epoch(worker: &Worker) -> Option<u64> {
    worker.0.run(|| crate::worker::leases::epoch(JOB))
}

fn library_of(worker: &Worker, id: &str, revision: u64) {
    let dir = worker.state().join("tools");
    std::fs::create_dir_all(&dir).unwrap();
    let kept = json!({"id": id, "revision": revision});
    std::fs::write(dir.join("library.json"), kept.to_string()).unwrap();
}

fn listen(worker: &Worker, socket: &str) -> UnixListener {
    let dir = worker.state().join("tools");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{socket}.sock"));
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(path).unwrap()
}

/// The pipe a computer's `asker` opens to the fleet's library.
fn ask(asker: &Linked, socket: &str) -> UnixStream {
    let (near, far) = UnixStream::pair().unwrap();
    asker
        .instance
        .run(|| asker.link.open_pipe("tools:coordinator", socket, far))
        .unwrap();
    near.set_read_timeout(Some(WAIT)).unwrap();
    near
}

fn line(from: &mut UnixStream) -> String {
    let mut line = Vec::new();
    let mut byte = [0];
    while from.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
        line.push(byte[0]);
    }
    String::from_utf8(line).unwrap()
}

#[test]
fn the_library_is_reached_on_its_computer() {
    timers(&[("COORDINATOR_POLL", "100"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let holder = Worker::start("holder", KEEPS);
    library_of(&holder, "one", 3);
    let provide = listen(&holder, "provide");
    let owned = listen(&holder, "library");
    holder.join(&coordinator, "holder");
    wait(|| "no library grant".into(), || epoch(&holder));

    let asker = StandIn::join(&coordinator, "x");
    let asker = asker.link(&coordinator, refuse_all());
    for (socket, listener) in [("provide", &provide), ("library", &owned)] {
        let mut asks = ask(&asker, socket);
        // What the asker claims comes after the coordinator's own line.
        asks.write_all(b"{\"from\":\"holder\"}\n").unwrap();
        let (mut heard, _) = listener.accept().unwrap();
        heard.set_read_timeout(Some(WAIT)).unwrap();
        assert_eq!(line(&mut heard), r#"{"from":"x"}"#);
        assert_eq!(line(&mut heard), r#"{"from":"holder"}"#);
        heard.write_all(b"answer\n").unwrap();
        assert_eq!(line(&mut asks), "answer");
    }
}

#[test]
fn with_its_computer_away_no_other_takes_the_library_over() {
    timers(&[("COORDINATOR_POLL", "100"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let away = StandIn::join(&coordinator, "away");
    let link = away.link(&coordinator, refuse_all());
    let claim = json!({"held": [], "wants":
        [{"job": JOB, "library": {"id": "one", "revision": 3}}]});
    wait(
        || "no library grant".into(),
        || {
            let synced = link.call("leases_sync", claim.clone()).ok()?;
            (synced["jobs"][0]["lease"]["holder"] == away.id.as_str()).then_some(())
        },
    );
    drop(link);

    let newer = Worker::start("newer", KEEPS);
    library_of(&newer, "one", 9);
    newer.join(&coordinator, "newer");
    // sleep-ok: well past a lease's TTL, the grant stays where it was.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(epoch(&newer), None);
    let asker = StandIn::join(&coordinator, "x");
    let asker = asker.link(&coordinator, refuse_all());
    assert_eq!(ask(&asker, "provide").read(&mut [0; 1]).unwrap(), 0);
}
