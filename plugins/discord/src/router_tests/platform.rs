//! The router over Discord's adapter itself.

use super::*;

#[test]
fn discord_sends_the_voice_retry_and_takes_its_press() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().discord = true;
    harness.lock().discord_callbacks = Some(crate::discord::callback_data);
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button Discord sends");
    assert!(
        router.state.notices.is_empty(),
        "the notice's outcome is certain"
    );
    harness.lock().fail_transcription = false;
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "heard on retry");
}

/// A dialog its terminal shows, answered by a press on its card here.
#[test]
fn a_press_answers_a_dialog_of_the_agents_terminal() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().discord = true;
    harness.lock().discord_callbacks = Some(crate::discord::callback_data);
    harness.lock().dialog = Some(json!({
        "id": "d".repeat(32), "question": "Allow this command?",
        "options": [{"label": "Yes"}, {"label": "No"}], "answer": {"kind": "pick"},
    }));
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, destination, &data);
    router.tick().unwrap();
    let harness = harness.lock();
    let calls = harness.calls.iter();
    let answers: Vec<_> = calls
        .filter(|(name, _)| name == "answer_agent_dialog")
        .map(|(_, args)| (&args["dialog_id"], &args["option"]))
        .collect();
    assert_eq!(answers, [(&json!("d".repeat(32)), &json!(1))]);
}
