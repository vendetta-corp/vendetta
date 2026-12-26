//! A worker that answers nothing holds up its own chats alone.

use super::*;

#[test]
fn a_worker_that_answers_nothing_is_not_waited_for_at_each_read() {
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("VENDETTA_TEST_ROUTER_READ_MS", "50") };
    let (_directory, harness, mut router) = fixture("idle");
    let key = |worker: &str, name: &str| {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 1, "1", name);
        vendetta_protocol::worker_key(&worker.repeat(16), &inner).unwrap()
    };
    let late = std::time::Duration::from_millis(60);
    harness.lock().hung = ["a", "b"].map(|id| (id.to_owned(), late)).into();
    let mut read = |id: &str, key: &str| {
        let before = harness.lock().calls.len();
        let args = json!({"id": id, "conversation_key": key});
        let answer = router.call("read_agent_progress", args);
        (answer.is_ok(), harness.lock().calls.len() - before)
    };
    assert_eq!(read("a", &key("1", "a")), (false, 1));
    // Its other chat fails at once; another worker's and this one's are read.
    assert_eq!(read("b", &key("1", "b")), (false, 0));
    assert_eq!(read("c", &key("2", "c")).1, 1);
    assert_eq!(read("d", "conversation-d").1, 1);
    // Asked again after a pause, and as before once it answers.
    harness.lock().hung.clear();
    while read("a", &key("1", "a")).1 == 0 {
        std::thread::yield_now();
    }
    assert_eq!(read("b", &key("1", "b")).1, 1);
}
