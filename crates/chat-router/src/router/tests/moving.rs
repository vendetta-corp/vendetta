//! A saved chat goes to another computer and back (`vendetta_protocol::moving`):
//! its keys and prompt ids say their computer on the way.

use super::*;
use vendetta_protocol::moving;

const A: &str = "00112233aabbccdd";
const B: &str = "ffeeddccbbaa9988";

/// The state at `path` and the cursors beside it, taken from computer `from`
/// to computer `to`, as they are then on disk there.
fn carried(path: &Path, from: &str, to: &str) -> (TempDir, PathBuf) {
    let side = |path: &Path| {
        let mut name = path.as_os_str().to_owned();
        name.push(".cursors");
        PathBuf::from(name)
    };
    let (state, cursors) = (fs::read(path).unwrap(), fs::read(side(path)).unwrap());
    let sent = moving::leaving_cursors(from, &state, &cursors)
        .unwrap()
        .unwrap();
    let directory = TempDir::new().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let there = directory.path().join(path.file_name().unwrap());
    let arrived = moving::arriving(to, &moving::leaving(from, &state).unwrap()).unwrap();
    vendetta_protocol_rt::write_private(&there, &arrived).unwrap();
    let arrived = moving::arriving(to, &sent).unwrap();
    vendetta_protocol_rt::write_private(&side(&there), &arrived).unwrap();
    (directory, there)
}

#[test]
fn a_chat_and_its_cursor_go_to_another_computer_and_back_unchanged() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    // A chat of B's agent, as A holds it, and one thing of A's own.
    let key = vendetta_protocol::serialized_key("conversation", &["omp", "b-1"]);
    let theirs = vendetta_protocol::worker_key(B, &key).unwrap();
    let own_process = vendetta_protocol::serialized_key("process", &["boot", "omp", "7", "1"]);
    router.state.topics[0].conversation_key = theirs;
    router.state.topics[0].process_key = own_process.clone();
    let destination = serde_json::to_value(&router.state.topics[0].destination).unwrap();
    router.state.waiting = serde_json::from_value(json!([
        {"prompt": format!("{B}/1-2"), "destination": destination, "message": "m1"},
        {"prompt": "1-3", "destination": destination, "message": "m2"},
    ]))
    .unwrap();
    router.persist().unwrap();
    router.state.topics[0].cursor = Some("moved".into());
    router.persist().unwrap();
    let path = router.store.path.clone();
    let before = on_disk(&path);

    let (_on_b, there) = carried(&path, A, B);
    let b = on_disk(&there);
    // B's own are plain on B, and A's say they are A's.
    assert_eq!(b["topics"][0]["conversation_key"], key);
    assert_eq!(
        b["topics"][0]["process_key"],
        vendetta_protocol::worker_key(A, &own_process).unwrap()
    );
    assert_eq!(b["waiting"][0]["prompt"], "1-2");
    assert_eq!(b["waiting"][1]["prompt"], format!("{A}/1-3"));
    assert_eq!(b["topics"][0]["cursor"], "moved");

    let (_on_a, back) = carried(&there, B, A);
    assert_eq!(on_disk(&back), before);

    // Cursors of another write of the state are not sent with it.
    let other = moving::leaving_cursors(A, b"{}", &fs::read(router.store.cursors_path()).unwrap());
    assert!(other.unwrap().is_none());
}
