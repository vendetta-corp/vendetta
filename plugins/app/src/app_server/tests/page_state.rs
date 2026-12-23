//! Tests for app server page state updates and subscription deltas.

use super::*;

fn blob(page: &str) -> String {
    format!("p0123456789abcdef.{page}")
}

fn page(socket: &mut Client, request: &str, action: &str, args: Value) -> Value {
    write(
        socket,
        json!({"type": "page", "request": request, "action": action, "args": args}),
    );
    loop {
        let reply = next_of(socket, "page_result");
        if reply["request"] == request {
            return reply;
        }
    }
}

/// Writes the state as an agent does: a temporary file renamed over it.
fn agent_writes(pages: &std::path::Path, page: &str, text: &str) {
    let temporary = pages.join(format!(".{page}.tmp"));
    std::fs::write(&temporary, text).unwrap();
    std::fs::rename(&temporary, pages.join(format!("{page}.state.json"))).unwrap();
}

/// The whole test's limit, so a frame that never comes fails it rather than
/// holding `cargo test`, which has no limit of its own: past what
/// [`PATIENCE`] allows a few frames on a loaded host.
const LIMIT: Duration = Duration::from_secs(300);

/// Runs `test` on its own thread; fails if it has not ended within [`LIMIT`].
fn limited(test: impl FnOnce() + Send + 'static) {
    let (done, ended) = std::sync::mpsc::channel();
    let runner = std::thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    match ended.recv_timeout(LIMIT) {
        Ok(()) => runner.join().unwrap(),
        // It panicked: its panic is the failure.
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            std::panic::resume_unwind(runner.join().unwrap_err())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("still running after {LIMIT:?}")
        }
    }
}

#[test]
fn followers_hear_state_changes_but_never_their_own_save() {
    limited(|| followers_hear(false));
}

/// Where there is no inotify (macOS), the files' times tell the changes.
#[test]
fn followers_hear_state_changes_from_file_times() {
    limited(|| followers_hear(true));
}

/// A page's state may change after its follower read it and before the folder
/// is watched: the follower hears of that change too.
#[test]
fn a_change_made_before_the_folder_is_watched_is_heard() {
    limited(|| {
        let fixture = fixture();
        let pages = fixture.directory.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        fixture.hub.lock().pages = pages.clone();
        std::fs::write(pages.join("log.html"), "<title>Log</title>").unwrap();
        let folder = pages.clone();
        crate::app_server::page_state::BEFORE_WATCH
            .lock()
            .unwrap()
            .push((
                pages.clone(),
                Box::new(move || agent_writes(&folder, "log", "{\"n\": 1}")),
            ));
        let (mut a, _, _) = pair(&fixture);
        let watched = page(&mut a, "w1", "watch", json!({"blob": blob("log")}));
        assert_eq!(watched["data"]["state"], Value::Null, "{watched}");
        assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 1}));
    });
}

/// A second follower that has read the state, not followed the page yet,
/// hears of a save the first one makes at that moment.
#[test]
fn a_save_while_another_follows_reaches_it() {
    limited(|| {
        let fixture = fixture();
        let pages = fixture.directory.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        fixture.hub.lock().pages = pages.clone();
        std::fs::write(pages.join("log.html"), "<title>Log</title>").unwrap();
        let (mut a, _, _) = pair(&fixture);
        let (mut b, _, _) = pair(&fixture);
        assert!(page(&mut b, "w1", "watch", json!({"blob": blob("log")}))["ok"] == true);
        let (saved, heard) = std::sync::mpsc::channel();
        let hook = Box::new(move || {
            std::thread::spawn(move || {
                let reply = page(
                    &mut b,
                    "s1",
                    "save",
                    json!({"blob": blob("log"), "data": {"n": 1}}),
                );
                let _ = saved.send(reply["ok"] == true);
                b
            });
            // The save waits until the page is followed; one that did not
            // would answer well within this.
            assert!(
                heard.recv_timeout(Duration::from_millis(500)).is_err(),
                "saved between a follower's read and its follow"
            );
        });
        crate::app_server::page_state::BEFORE_FOLLOW
            .lock()
            .unwrap()
            .push((pages.clone(), hook));
        let watched = page(&mut a, "w2", "watch", json!({"blob": blob("log")}));
        assert_eq!(watched["data"]["state"], Value::Null, "{watched}");
        assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 1}));
    });
}

fn followers_hear(polled: bool) {
    let fixture = fixture();
    let pages = fixture.directory.join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    if polled {
        crate::app_server::page_state::POLLED
            .lock()
            .unwrap()
            .push(pages.clone());
    }
    fixture.hub.lock().pages = pages.clone();
    std::fs::write(pages.join("log.html"), "<title>Log</title>").unwrap();
    let (mut a, _, _) = pair(&fixture);
    let (mut b, _, _) = pair(&fixture);

    let watched = page(&mut a, "w1", "watch", json!({"blob": blob("log")}));
    assert_eq!(
        watched["data"],
        json!({"page": "log", "state": null}),
        "{watched}"
    );
    assert!(page(&mut b, "w2", "watch", json!({"blob": blob("log")}))["ok"] == true);

    // A's save reaches B at once, and never A.
    assert!(
        page(
            &mut a,
            "s1",
            "save",
            json!({"blob": blob("log"), "data": {"n": 1}})
        )["ok"]
            == true
    );
    let heard = next_of(&mut b, "page_state");
    assert_eq!(
        heard,
        json!({"type": "page_state", "page": "log", "data": {"n": 1}})
    );

    // The agent rewrites the file: both hear it; A's first frame is this one.
    agent_writes(&pages, "log", "{\"n\": 2}");
    assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 2}));
    assert_eq!(next_of(&mut b, "page_state")["data"], json!({"n": 2}));

    // A file that is not JSON sends nothing; the next valid one does.
    agent_writes(&pages, "log", "{not json");
    // sleep-ok: the watcher settles (200 ms) on the bad file alone, which sends nothing to wait on
    std::thread::sleep(Duration::from_millis(400));
    agent_writes(&pages, "log", "{\"n\": 3}");
    assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 3}));
    assert_eq!(next_of(&mut b, "page_state")["data"], json!({"n": 3}));

    // B stops following; a removed file reaches A as null.
    assert!(page(&mut b, "u1", "unwatch", json!({"page": "log"}))["ok"] == true);
    std::fs::remove_file(pages.join("log.state.json")).unwrap();
    assert_eq!(next_of(&mut a, "page_state")["data"], Value::Null);
    // B's next frame answers its next request: no page_state came between.
    let pong = page(&mut b, "w3", "load", json!({"blob": blob("log")}));
    assert_eq!(pong["data"], Value::Null, "{pong}");
}

#[test]
fn a_connection_follows_at_most_sixteen_pages() {
    let fixture = fixture();
    let pages = fixture.directory.join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    fixture.hub.lock().pages = pages.clone();
    let (mut a, _, _) = pair(&fixture);
    for i in 0..=crate::app_server::page_state::MAX_FOLLOWED {
        std::fs::write(pages.join(format!("p{i}.html")), "<title>P</title>").unwrap();
    }
    for i in 0..crate::app_server::page_state::MAX_FOLLOWED {
        let reply = page(
            &mut a,
            &format!("w{i}"),
            "watch",
            json!({"blob": blob(&format!("p{i}"))}),
        );
        assert!(reply["ok"] == true, "{reply}");
    }
    // Following one again is no new page.
    assert!(page(&mut a, "again", "watch", json!({"blob": blob("p0")}))["ok"] == true);
    let over = page(
        &mut a,
        "over",
        "watch",
        json!({"blob": blob(&format!("p{}", crate::app_server::page_state::MAX_FOLLOWED))}),
    );
    assert!(over["ok"] == false, "{over}");
    let missing = page(&mut a, "missing", "watch", json!({"blob": blob("gone")}));
    assert!(missing["ok"] == false, "{missing}");
}
