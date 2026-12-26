//! Tests for app server page state updates and subscription deltas.

use super::plugin::wait_for;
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

/// The state of one page, where another worker or a sandbox keeps it.
#[derive(Default)]
struct Kept {
    state: Value,
    writes: u64,
    /// Every state saved there, in order.
    saved: Vec<Value>,
    /// What it answers instead.
    refuses: Option<&'static str>,
    /// Its next save is made and never answered.
    lost: bool,
}

impl Kept {
    fn write(&mut self, state: Value) {
        self.state = state;
        self.writes += 1;
    }

    fn answer(&mut self, method: &str, params: &Value) -> Option<Result<Value, String>> {
        let sandbox = params["at"].is_null().then_some("shop");
        if !matches!(method, "page_state" | "save_page_state") {
            return Some(Ok(json!({})));
        }
        if let Some(why) = self.refuses {
            return Some(Err(why.into()));
        }
        if method == "save_page_state" {
            self.write(params["state"].clone());
            self.saved.push(params["state"].clone());
            if std::mem::take(&mut self.lost) {
                return None;
            }
            return Some(Ok(json!({"page": params["page"], "sandbox": sandbox})));
        }
        let etag = format!("e{}", self.writes);
        let unchanged = params["etag"] == etag;
        let state = if unchanged {
            Value::Null
        } else {
            self.state.clone()
        };
        Some(Ok(
            json!({"page": params["page"], "state": state, "etag": etag,
            "unchanged": unchanged, "sandbox": sandbox}),
        ))
    }
}

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A server whose worker, `desk`, asks `kept` for a page's state, with copies
/// of the pages `mini~log` (of the worker `mini`) and `shop--log` (of the
/// sandbox `shop`).
fn elsewhere(
    answer: impl Fn(&str, &Value) -> Option<Result<Value, String>> + Send + Sync + 'static,
) -> (Fixture, Calls, PathBuf) {
    let fixture = fixture_with(Some("control.sock"));
    let calls = fake_control(fixture.directory.join("control.sock"), answer);
    let pages = fixture.directory.join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    for name in ["mini~log", "shop--log"] {
        std::fs::write(pages.join(format!("{name}.html")), "<title>Log</title>").unwrap();
    }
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
    drop(state);
    (fixture, calls, pages)
}

fn asked(calls: &Mutex<Vec<(String, Value)>>, method: &str) -> Vec<Value> {
    let calls = calls.lock().unwrap();
    let asked = calls.iter().filter(|(name, _)| name == method);
    asked.map(|(_, params)| params.clone()).collect()
}

#[test]
fn a_page_of_another_worker_loads_saves_and_changes_there() {
    limited(|| state_is_kept_elsewhere("mini~log", json!({"page": "log", "at": "mini"})));
}

#[test]
fn a_page_of_a_sandbox_loads_saves_and_changes_there() {
    limited(|| state_is_kept_elsewhere("shop--log", json!({"page": "shop--log"})));
}

fn state_is_kept_elsewhere(name: &str, named: Value) {
    let kept = Arc::new(Mutex::new(Kept::default()));
    let (fixture, calls, pages) = {
        let kept = kept.clone();
        elsewhere(move |method, params| kept.lock().unwrap().answer(method, params))
    };
    let (mut a, _, _) = pair(&fixture);
    let (mut b, _, _) = pair(&fixture);
    let log = || json!({"blob": blob(name)});
    let saves = |n: u64| json!({"blob": blob(name), "data": {"n": n}});

    assert_eq!(page(&mut a, "l1", "load", log())["data"], Value::Null);
    assert_eq!(asked(&calls, "page_state")[0], named);
    kept.lock().unwrap().write(json!({"n": 1}));
    assert_eq!(page(&mut a, "l2", "load", log())["data"], json!({"n": 1}));
    for (socket, request) in [(&mut a, "w1"), (&mut b, "w2")] {
        let watched = page(socket, request, "watch", log());
        assert_eq!(
            watched["data"],
            json!({"page": name, "state": {"n": 1}}),
            "{watched}"
        );
    }

    // A's save is there once it is answered, and reaches B, never A.
    let saved = page(&mut a, "s1", "save", saves(2));
    assert_eq!(saved["ok"], true, "{saved}");
    let mut asks = named.clone();
    asks["state"] = json!({"n": 2});
    assert_eq!(asked(&calls, "save_page_state"), [asks]);
    assert_eq!(
        next_of(&mut b, "page_state"),
        json!({"type": "page_state", "page": name, "data": {"n": 2}})
    );
    // The agent writes there: both hear it, A of nothing else before.
    kept.lock().unwrap().write(json!({"n": 3}));
    assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 3}));
    assert_eq!(next_of(&mut b, "page_state")["data"], json!({"n": 3}));

    // Out of reach: the copy still shows, and a save is refused, not kept here.
    kept.lock().unwrap().refuses = Some("worker_unreachable: mini has no link");
    assert_eq!(page(&mut a, "l3", "load", log())["data"], json!({"n": 3}));
    let refused = page(&mut a, "s2", "save", saves(4));
    assert_eq!(
        (&refused["ok"], &refused["message"]),
        (&json!(false), &json!("mini has no link")),
        "{refused}"
    );
    let copy = vendetta_protocol_rt::page_state::load(&pages, name).unwrap();
    assert_eq!(copy, json!({"n": 3}));
    // Its answer stands, whatever is kept here.
    kept.lock().unwrap().refuses = Some("That page is no longer in the pages folder");
    for (request, action) in [("l4", "load"), ("w3", "watch")] {
        let gone = page(&mut a, request, action, log());
        assert_eq!(
            gone["message"], "That page is no longer in the pages folder",
            "{gone}"
        );
    }
    // Back, and changed meanwhile.
    {
        let mut kept = kept.lock().unwrap();
        kept.refuses = None;
        kept.write(json!({"n": 5}));
    }
    assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 5}));
    assert_eq!(next_of(&mut b, "page_state")["data"], json!({"n": 5}));

    // A save made but never answered says so; what is there is heard.
    kept.lock().unwrap().lost = true;
    let lost = page(&mut a, "s3", "save", saves(6));
    let said = lost["message"].as_str().unwrap();
    assert!(said.ends_with("the change may not be saved"), "{lost}");
    assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 6}));
    assert_eq!(
        kept.lock().unwrap().saved,
        [json!({"n": 2}), json!({"n": 6})]
    );

    // Nobody follows it: it is no longer asked for.
    for (socket, request) in [(&mut a, "u1"), (&mut b, "u2")] {
        assert_eq!(
            page(socket, request, "unwatch", json!({"page": name}))["ok"],
            true
        );
    }
    quiet(&calls);
}

/// Waits until the page's state is asked for no more.
fn quiet(calls: &Mutex<Vec<(String, Value)>>) {
    let deadline = Instant::now() + PATIENCE;
    let mut before = usize::MAX;
    loop {
        let now = asked(calls, "page_state").len();
        if now == before {
            return;
        }
        assert!(Instant::now() < deadline, "still asked for");
        before = now;
        // sleep-ok: several times how often a followed page is asked for
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// While one save is on its way, those after it wait, and the newest is what
/// is saved: each is answered.
#[test]
fn saves_of_a_page_kept_elsewhere_keep_their_order() {
    limited(|| {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (fixture, calls, _) = {
            let kept = kept.clone();
            elsewhere(move |method, params| {
                if method == "save_page_state" {
                    let _ = held.lock().unwrap().recv();
                }
                kept.lock().unwrap().answer(method, params)
            })
        };
        let (mut a, _, _) = pair(&fixture);
        let save = |n: u64| {
            json!({"type": "page", "request": format!("s{n}"), "action": "save",
                "args": {"blob": blob("mini~log"), "data": {"n": n}}})
        };
        write(&mut a, save(1));
        let deadline = Instant::now() + PATIENCE;
        while asked(&calls, "save_page_state").is_empty() {
            assert!(Instant::now() < deadline, "no save went there");
            // sleep-ok: between looks at the calls made
            std::thread::sleep(Duration::from_millis(5));
        }
        write(&mut a, save(2));
        write(&mut a, save(3));
        // Opened again meanwhile: it waits for them.
        let log = json!({"blob": blob("mini~log")});
        write(
            &mut a,
            json!({"type": "page", "request": "l", "action": "load", "args": log}),
        );
        // Answered at once and after them: both saves are taken.
        assert_eq!(
            page(&mut a, "u", "unwatch", json!({"page": "x"}))["ok"],
            true
        );
        release.send(()).unwrap();
        release.send(()).unwrap();
        for n in 1..=3 {
            let reply = next_of(&mut a, "page_result");
            assert_eq!(reply["request"], format!("s{n}"), "{reply}");
            assert_eq!(reply["ok"], true, "{reply}");
        }
        assert_eq!(
            kept.lock().unwrap().saved,
            [json!({"n": 1}), json!({"n": 3})]
        );
        let loaded = next_of(&mut a, "page_result");
        assert_eq!(loaded["request"], "l", "{loaded}");
        assert_eq!(loaded["data"], json!({"n": 3}), "{loaded}");
    });
}

fn save_of(n: u64) -> Value {
    json!({"type": "page", "request": format!("s{n}"), "action": "save",
        "args": {"blob": blob("mini~log"), "data": {"n": n}}})
}

/// A device that connects again saves after what it saved before, which may
/// still be on its way.
#[test]
fn a_save_after_a_reconnect_lands_after_those_before_it() {
    limited(|| {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (fixture, calls, _) = {
            let kept = kept.clone();
            elsewhere(move |method, params| {
                if method == "save_page_state" && params["state"]["n"] == 1 {
                    let _ = held.lock().unwrap().recv();
                    // The time for a later one to overtake it.
                    let until = Instant::now() + Duration::from_millis(500);
                    while Instant::now() < until && kept.lock().unwrap().saved.is_empty() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                kept.lock().unwrap().answer(method, params)
            })
        };
        let (mut a, token, _) = pair(&fixture);
        // An answer to what came after a save: the save is taken.
        let taken = |socket: &mut Client| {
            assert_eq!(
                page(socket, "u", "unwatch", json!({"page": "x"}))["ok"],
                true
            );
        };
        write(&mut a, save_of(1));
        wait_for("the first save", || {
            (!asked(&calls, "save_page_state").is_empty()).then_some(())
        });
        write(&mut a, save_of(2));
        taken(&mut a);
        drop(a);
        let mut again = connect(&fixture);
        write(
            &mut again,
            json!({"type": "hello", "token": token, "epoch": "", "cursor": "0"}),
        );
        next_of(&mut again, "snapshot");
        write(&mut again, save_of(3));
        taken(&mut again);
        release.send(()).unwrap();
        let saved = wait_for("all three saves", || {
            let saved = kept.lock().unwrap().saved.clone();
            (saved.len() == 3).then_some(saved)
        });
        assert_eq!(saved, [json!({"n": 1}), json!({"n": 2}), json!({"n": 3})]);
        let reply = next_of(&mut again, "page_result");
        assert_eq!(
            (&reply["request"], &reply["ok"]),
            (&json!("s3"), &json!(true)),
            "{reply}"
        );
    });
}

/// One taken while as many calls run as may is made, though its device went
/// away before its turn came.
#[test]
fn a_save_that_waits_its_turn_is_made_though_its_connection_closed() {
    limited(|| {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let hold = Arc::new(AtomicBool::new(true));
        let (fixture, calls, _) = {
            let (kept, hold) = (kept.clone(), hold.clone());
            elsewhere(move |method, params| {
                while method == "page_state" && hold.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                kept.lock().unwrap().answer(method, params)
            })
        };
        let (mut a, _, _) = pair(&fixture);
        let (mut b, _, _) = pair(&fixture);
        for n in 0..MAX_CALLS {
            write(
                &mut b,
                json!({"type": "page", "request": format!("l{n}"), "action": "load",
                    "args": {"blob": blob("mini~log")}}),
            );
        }
        wait_for("a read in every place", || {
            (asked(&calls, "page_state").len() == MAX_CALLS).then_some(())
        });
        write(&mut a, save_of(1));
        assert_eq!(
            page(&mut a, "u", "unwatch", json!({"page": "x"}))["ok"],
            true
        );
        assert!(fixture.hub.lock().is_open(1));
        drop(a);
        wait_for("the connection's end", || {
            (!fixture.hub.lock().is_open(1)).then_some(())
        });
        assert!(asked(&calls, "save_page_state").is_empty());
        hold.store(false, Ordering::Release);
        wait_for("the save", || {
            (kept.lock().unwrap().saved == [json!({"n": 1})]).then_some(())
        });
    });
}

/// A save that waited behind another ends when a device's own wait for it does.
#[test]
fn a_save_behind_one_that_is_never_answered_is_told_as_soon() {
    unsafe { std::env::set_var("VENDETTA_TEST_PAGE_HOME_MS", "1500") };
    limited(|| {
        let (_never, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (fixture, _, _) = elsewhere(move |method, _| {
            if method == "save_page_state" {
                let _ = held.lock().unwrap().recv();
            }
            Some(Ok(json!({})))
        });
        let (mut a, _, _) = pair(&fixture);
        for n in [1, 2] {
            write(
                &mut a,
                json!({"type": "page", "request": format!("s{n}"), "action": "save",
                    "args": {"blob": blob("mini~log"), "data": {"n": n}}}),
            );
        }
        let mut told = Vec::new();
        for n in [1, 2] {
            let reply = next_of(&mut a, "page_result");
            assert_eq!(reply["request"], format!("s{n}"), "{reply}");
            let message = reply["message"].as_str().unwrap_or_default();
            assert!(message.contains("may not be saved"), "{reply}");
            told.push(Instant::now());
        }
        assert!(told[1] - told[0] < Duration::from_secs(1));
    });
}

/// One that waited until its time was over, too late to be asked for at all.
#[test]
fn a_save_whose_time_is_over_is_told_as_one_without_an_answer() {
    unsafe { std::env::set_var("VENDETTA_TEST_PAGE_HOME_MS", "0") };
    limited(|| {
        let (fixture, calls, _) = elsewhere(|_, _| Some(Ok(json!({}))));
        let (mut a, _, _) = pair(&fixture);
        write(
            &mut a,
            json!({"type": "page", "request": "s1", "action": "save",
                "args": {"blob": blob("mini~log"), "data": {"n": 1}}}),
        );
        let reply = next_of(&mut a, "page_result");
        assert_eq!(
            reply["message"], "No answer from mini: the change may not be saved",
            "{reply}"
        );
        assert!(asked(&calls, "save_page_state").is_empty());
    });
}

/// Follows both pages, and both change; `mini` never answers a read made while
/// the flag holds.
fn one_place_silent() -> (Fixture, Client, Arc<AtomicBool>) {
    let kept = Arc::new(Mutex::new(Kept::default()));
    let hold = Arc::new(AtomicBool::new(false));
    let (reached, holding) = std::sync::mpsc::channel::<()>();
    let (fixture, _, _) = {
        let (kept, hold) = (kept.clone(), hold.clone());
        elsewhere(move |method, params| {
            if params["at"] == "mini" && hold.load(Ordering::Acquire) {
                let _ = reached.send(());
                loop {
                    std::thread::park();
                }
            }
            kept.lock().unwrap().answer(method, params)
        })
    };
    let (mut a, _, _) = pair(&fixture);
    for name in ["mini~log", "shop--log"] {
        let log = json!({"blob": blob(name)});
        assert_eq!(page(&mut a, name, "watch", log)["ok"], true);
    }
    hold.store(true, Ordering::Release);
    holding.recv_timeout(PATIENCE).unwrap();
    kept.lock().unwrap().write(json!({"n": 1}));
    (fixture, a, hold)
}

#[test]
fn a_place_that_does_not_answer_holds_up_no_other_ones_changes() {
    limited(|| {
        let asked = Instant::now();
        let (_fixture, mut a, _hold) = one_place_silent();
        let news = next_of(&mut a, "page_state");
        assert_eq!(
            (&news["page"], &news["data"]),
            (&json!("shop--log"), &json!({"n": 1}))
        );
        // Long before the read of the other is given up.
        assert!(asked.elapsed() < Duration::from_secs(10));
    });
}

#[test]
fn a_followed_page_whose_read_was_never_answered_is_asked_for_again() {
    unsafe { std::env::set_var("VENDETTA_TEST_PAGE_HOME_MS", "300") };
    limited(|| {
        let (_fixture, mut a, hold) = one_place_silent();
        assert_eq!(next_of(&mut a, "page_state")["page"], "shop--log");
        hold.store(false, Ordering::Release);
        let news = next_of(&mut a, "page_state");
        assert_eq!(
            (&news["page"], &news["data"]),
            (&json!("mini~log"), &json!({"n": 1}))
        );
    });
}

/// A device that stops following a page before it was read there does not
/// follow it once it is.
#[test]
fn a_watch_taken_back_before_its_answer_follows_nothing() {
    limited(|| {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (fixture, calls, _) = {
            let kept = kept.clone();
            elsewhere(move |method, params| {
                if method == "page_state" {
                    let _ = held.lock().unwrap().recv();
                }
                kept.lock().unwrap().answer(method, params)
            })
        };
        let (mut a, _, _) = pair(&fixture);
        write(
            &mut a,
            json!({"type": "page", "request": "w", "action": "watch",
                "args": {"blob": blob("mini~log")}}),
        );
        let gone = page(&mut a, "u", "unwatch", json!({"page": "mini~log"}));
        assert_eq!(gone["ok"], true, "{gone}");
        drop(release);
        let watched = next_of(&mut a, "page_result");
        assert_eq!(
            (&watched["request"], &watched["ok"]),
            (&json!("w"), &json!(true))
        );
        quiet(&calls);
        assert_eq!(asked(&calls, "page_state").len(), 1);
    });
}

/// What was read there before a save is not news after it.
#[test]
fn a_state_read_before_a_save_is_not_heard_after_it() {
    limited(|| {
        let kept = Arc::new(Mutex::new(Kept::default()));
        // Holds one answer to the server's own asking, made before the save.
        let hold = Arc::new(AtomicBool::new(false));
        let (reached, holding) = std::sync::mpsc::channel::<()>();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (fixture, _, _) = {
            let (kept, hold) = (kept.clone(), hold.clone());
            elsewhere(move |method, params| {
                let answer = kept.lock().unwrap().answer(method, params);
                if method == "page_state" && hold.swap(false, Ordering::AcqRel) {
                    reached.send(()).unwrap();
                    let _ = held.lock().unwrap().recv();
                }
                answer
            })
        };
        let (mut a, _, _) = pair(&fixture);
        let log = json!({"blob": blob("mini~log")});
        assert_eq!(page(&mut a, "w", "watch", log)["ok"], true);
        // The agent's write is read, and held on its way back.
        {
            let mut kept = kept.lock().unwrap();
            hold.store(true, Ordering::Release);
            kept.write(json!({"n": 1}));
        }
        holding.recv_timeout(PATIENCE).unwrap();
        let data = json!({"blob": blob("mini~log"), "data": {"n": 2}});
        assert_eq!(page(&mut a, "s", "save", data)["ok"], true);
        release.send(()).unwrap();
        kept.lock().unwrap().write(json!({"n": 3}));
        assert_eq!(next_of(&mut a, "page_state")["data"], json!({"n": 3}));
    });
}
