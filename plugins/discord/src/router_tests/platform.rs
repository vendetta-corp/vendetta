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
