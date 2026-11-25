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

#[test]
fn followers_hear_state_changes_but_never_their_own_save() {
    let fixture = fixture();
    let pages = fixture.directory.join("pages");
    std::fs::create_dir_all(&pages).unwrap();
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
