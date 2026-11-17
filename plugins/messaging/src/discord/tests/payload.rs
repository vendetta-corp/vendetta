//! Components V2 payload checks.

use super::*;
use crate::discord::payload::has_control;

#[test]
fn native_output_rejects_malformed_trees_without_losing_text_or_injecting_controls() {
    let server = Server::new(ordinary_reply);
    let client = server.connect();
    let text = "a".repeat(4000);
    let panel = components::message(vec![components::text(text.clone())]);
    assert_eq!(
        components::text_content(&client.payload(&panel, false).unwrap()).unwrap(),
        text
    );
    let mut oversized = panel.payload.clone();
    oversized["components"]
        .as_array_mut()
        .unwrap()
        .push(components::text("b"));
    assert!(
        client
            .payload(&Rendered { payload: oversized }, false)
            .is_err()
    );
    let many = components::message((0..40).map(|_| components::text("a")).collect());
    assert!(client.payload(&many, false).is_ok());
    let mut too_many = many.payload;
    too_many["components"]
        .as_array_mut()
        .unwrap()
        .push(components::text("a"));
    assert!(
        client
            .payload(&Rendered { payload: too_many }, false)
            .is_err()
    );
    let nested = components::message(vec![components::container(
        vec![components::container(
            vec![components::text("must not disappear")],
            None,
        )],
        None,
    )]);
    assert!(client.payload(&nested, false).is_err());
    let mut controls = components::message(vec![components::text("Question")]);
    controls.payload["reply_markup"] = json!({"inline_keyboard": [[
        {"text": "Answer", "callback_data": "q:nonce:0:pick-0:0"}
    ]]});
    assert!(client.payload(&controls, false).is_err());
    let allowed = client.payload(&controls, true).unwrap();
    assert!(has_control(
        &allowed,
        "q:nonce:0:pick-0:0",
        "q:nonce:0:pick-0:0"
    ));
    assert_eq!(
        components::text_content(&allowed).as_deref(),
        Some("Question")
    );
}
