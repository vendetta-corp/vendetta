//! Agents outside tmux: input, status, and stop without a terminal.

use super::*;

#[test]
fn an_agent_outside_tmux_takes_input_without_a_terminal_to_read() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "owner input", false);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".to_owned(),
            json!({"id":"live-a","text":"owner input"})
        )]
    );
    update(&mut router, &harness, 2, "/read", false);
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn status_answers_for_an_agent_outside_tmux() {
    for (state, block, expected) in [
        ("running", None, "Agent is running.\n"),
        ("idle", None, "Agent is idle."),
        (
            "idle",
            Some("no_terminal"),
            "Remote input is blocked. This agent has no terminal",
        ),
    ] {
        let (_directory, harness, mut router) = fixture(state);
        {
            let mut h = harness.lock();
            h.agents[0]["pane"] = json!("");
            h.readiness_block = block.map(str::to_owned);
        }
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/status", false);
        router.tick().unwrap();
        let sent = sent_texts(&harness);
        assert!(
            sent.iter().any(|text| text.starts_with(expected)),
            "{state} {block:?}: {sent:?}"
        );
        assert!(mutations(&harness).is_empty(), "{state} {block:?}");
    }
}

#[test]
fn stop_works_for_an_agent_outside_tmux() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [("interrupt_agent".to_owned(), json!({"id":"live-a"}))]
    );
    // In the owner's chat /stop ends the process, as for an agent in tmux.
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert!(router.state.topics[0].closed && !router.state.topics[0].deleted);
}

#[test]
fn status_card_controls_work_for_an_agent_outside_tmux() {
    let (_directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.agents[0]["pane"] = json!("");
    }
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    router.status_callback(&refresh).unwrap();
    assert!(mutations(&harness).is_empty());
    let stop = status_click(&router, "stop");
    // The card's guards hold without a terminal.
    harness.lock().agents[0]["state"] = json!("approval");
    assert!(router.status_callback(&stop).is_err());
    harness.lock().agents[0]["state"] = json!("running");
    harness.lock().agents[0]["question_pending"] = json!(true);
    assert!(router.status_callback(&stop).is_err());
    harness.lock().agents[0]["question_pending"] = json!(false);
    assert!(mutations(&harness).is_empty());
    router.status_callback(&stop).unwrap();
    assert_eq!(
        mutations(&harness),
        [("interrupt_agent".to_owned(), json!({"id":"live-a"}))]
    );
    assert!(router.state.topics[0].pending.is_none());
}
