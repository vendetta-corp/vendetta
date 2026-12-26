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

/// A page another worker keeps opens by the fleet's name for it, read there
/// each time; while that worker cannot be asked, the copy opens and says that
/// it is one, or the reason is said when there is none. What that worker answers
/// stands, whatever is kept here.
#[test]
fn a_page_of_another_worker_opens_by_name() {
    limited(|| {
        let fixture = fixture_with(Some("control.sock"));
        type Page = std::result::Result<(&'static str, bool), &'static str>;
        let html = Arc::new(Mutex::new(Page::Ok(("<title>Plan</title>", false))));
        let calls = {
            let html = html.clone();
            fake_control(
                fixture.directory.join("control.sock"),
                move |method, params| {
                    if method != "read_page" {
                        return Some(Ok(json!({})));
                    }
                    use base64::Engine;
                    Some(match *html.lock().unwrap() {
                        Ok((html, copy)) => Ok(json!({"page": params["page"], "copy": copy,
                        "data": base64::engine::general_purpose::STANDARD.encode(html)})),
                        Err(error) => Err(error.into()),
                    })
                },
            )
        };
        let pages = fixture.directory.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        std::fs::write(pages.join("plan.html"), "<title>Mine</title>").unwrap();
        {
            let mut state = fixture.hub.lock();
            state.pages = pages.clone();
            state.set_self_worker(Some(wire::TopicWorker {
                id: "a".into(),
                name: "desk".into(),
            }));
            state.set_worker_names(
                vec!["a".into(), "b".into()],
                vec!["desk".into(), "mini".into()],
            );
        }
        let (mut device, _, _) = pair(&fixture);
        let mut open =
            |request: &str, name: &str| page(&mut device, request, "open", json!({"page": name}));
        let opened = open("o1", "mini~plan");
        assert_eq!(opened["data"]["title"], "Plan", "{opened}");
        assert_eq!(opened["data"]["copy"], Value::Null, "{opened}");
        assert_eq!(
            opened["data"]["blob"]
                .as_str()
                .unwrap()
                .split_once('.')
                .unwrap()
                .1,
            "mini~plan"
        );
        *html.lock().unwrap() = Ok(("<title>Plan v2</title>", false));
        assert_eq!(open("o2", "mini~plan")["data"]["title"], "Plan v2");
        for (request, silent) in [
            ("o3", "worker_unreachable: no worker mini is linked"),
            ("o3b", "worker_uncertain: mini did not answer in time"),
        ] {
            *html.lock().unwrap() = Err(silent);
            let copy = open(request, "mini~plan");
            assert_eq!(copy["data"]["title"], "Plan v2", "{copy}");
            assert_eq!(copy["data"]["copy"], true, "{copy}");
        }
        *html.lock().unwrap() = Err("No page plan");
        let gone = open("o3c", "mini~plan");
        assert_eq!(gone["message"], "No page plan", "{gone}");
        // The copy mini keeps of its sandbox's, which it cannot reach.
        *html.lock().unwrap() = Ok(("<title>Theirs</title>", true));
        let theirs = open("o3d", "mini~box--plan");
        assert_eq!(theirs["data"]["title"], "Theirs", "{theirs}");
        assert_eq!(theirs["data"]["copy"], true, "{theirs}");
        *html.lock().unwrap() = Err("worker_unreachable: no worker mini is linked");
        let refused = open("o4", "mini~other");
        assert_eq!(
            (&refused["ok"], &refused["message"]),
            (&json!(false), &json!("no worker mini is linked"))
        );
        // This worker's own, as it and as the coordinator's app name it.
        assert_eq!(open("o5", "plan")["data"]["title"], "Mine");
        let mine = open("o6", "desk~plan");
        assert_eq!(mine["data"]["title"], "Mine");
        assert_eq!(mine["data"]["copy"], Value::Null);
        // Left by a worker no longer in the fleet: nobody has a newer one.
        std::fs::write(pages.join("gone~plan.html"), "<title>Left</title>").unwrap();
        assert_eq!(open("o7", "gone~plan")["data"]["copy"], true);
        let asked: Vec<Value> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == "read_page")
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(asked.len(), 7, "{asked:?}");
        assert_eq!(asked[0], json!({"page": "plan", "at": "mini"}));
    });
}
