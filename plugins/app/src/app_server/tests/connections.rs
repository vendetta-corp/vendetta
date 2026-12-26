//! The server's control connections: one request's never holds up another's.

use super::plugin::{Reply, Worker, wait_for};
use super::*;

/// A worker that hangs on `list_projects` and `ui_page` until told, and its socket.
fn hanging() -> (tempfile::TempDir, PathBuf, Arc<Worker>, Arc<AtomicBool>) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let released = Arc::new(AtomicBool::new(false));
    let hung = released.clone();
    let worker = Worker::serve(path.clone(), move |method, _| {
        while matches!(method, "list_projects" | "ui_page") && !hung.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
        }
        Reply::Ok(json!({}))
    });
    (directory, path, worker, released)
}

#[test]
fn a_request_another_worker_leaves_hanging_holds_no_other() {
    let (_directory, path, worker, released) = hanging();
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let ask = |socket: &mut Client, action: &str, request: &str| {
        write(
            socket,
            json!({"type": "agents", "action": action, "request": request, "args": {}}),
        );
    };
    for hung in ["one", "two"] {
        ask(&mut socket, "projects", hung);
    }
    wait_for("both hang", || {
        (worker.called("list_projects").len() == 2).then_some(())
    });
    for request in ["a", "b", "c", "d"] {
        ask(&mut socket, "project_colors", request);
        let answer = next_of(&mut socket, "agents_result");
        assert_eq!(answer["request"], request, "{answer}");
    }
    released.store(true, Ordering::Release);
}

#[test]
fn connections_are_used_again_but_for_one_whose_worker_owes_an_answer() {
    let (_directory, path, worker, released) = hanging();
    let connections = Connections::new(path);
    let opened = || worker.called("hello").len();
    let short = Duration::from_millis(20);
    for _ in 0..5 {
        let client = connections.one().unwrap();
        client.call("pins", json!({})).unwrap();
    }
    assert_eq!(opened(), 1, "one after the other share one");

    let given_up = connections.one().unwrap();
    given_up
        .call_timeout("list_projects", json!({}), short)
        .unwrap_err();
    drop(given_up);
    let next = connections.one().unwrap();
    next.call_timeout("pins", json!({}), Duration::from_secs(10))
        .unwrap();
    drop(next);
    assert_eq!(opened(), 2);

    // As many as are used at once, and two of them kept.
    let all = |count: usize| -> Vec<_> { (0..count).map(|_| connections.one().unwrap()).collect() };
    drop(all(6));
    assert_eq!(opened(), 2 + 5);
    drop(all(3));
    assert_eq!(opened(), 2 + 5 + 1);

    // The history's is the one its handles belong to, unless it hangs.
    let history = connections.history().unwrap();
    assert!(Arc::ptr_eq(&history, &connections.history().unwrap()));
    history
        .call_timeout("list_projects", json!({}), short)
        .unwrap_err();
    assert!(!Arc::ptr_eq(&history, &connections.history().unwrap()));
    released.store(true, Ordering::Release);
}

/// What a send asks of the worker is asked on its device's connection, whose
/// other frames, and watch, wait for it.
#[test]
fn a_frame_asks_a_worker_that_hangs_no_longer_than_its_time() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_APP_FRAME_MS", "200") };
    let (_directory, path, _worker, released) = hanging();
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let asked = Instant::now();
    write(
        &mut socket,
        json!({"type": "send", "client_id": "marked", "text": "Look",
               "page_marks": [
                   {"number": 1, "plugin": "diff", "page": "one", "node": "n", "note": "Split"},
                   {"number": 2, "plugin": "diff", "page": "two", "node": "n", "note": "Join"}]}),
    );
    let answer = next_of(&mut socket, "send_failed");
    assert_eq!(answer["client_id"], "marked", "{answer}");
    assert!(asked.elapsed() < Duration::from_secs(10));
    released.store(true, Ordering::Release);
}
