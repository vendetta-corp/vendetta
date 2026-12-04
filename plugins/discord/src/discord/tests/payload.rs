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

/// Which of Vendetta's own layouts `component_nodes` walks, in what order, and
/// every shape it refuses: the bound on what a click may be matched against.
#[test]
fn component_nodes_walk_only_vendettas_own_layouts() {
    use crate::discord::payload::component_nodes;
    let text = || json!({"type": 10, "content": "x"});
    let button = || json!({"type": 2, "custom_id": "q:a", "style": 1});
    let select = || json!({"type": 3, "custom_id": "s", "options": []});
    let row = |children: Vec<Value>| json!({"type": 1, "components": children});
    let section = |children: Vec<Value>, accessory: Value| json!({"type": 9, "components": children, "accessory": accessory});
    let container = |children: Vec<Value>| json!({"type": 17, "components": children});
    let thumbnail = || json!({"type": 11, "media": {"url": "attachment://a.png"}});
    let walked = |components: Vec<Value>| {
        component_nodes(&json!({"components": components})).map(|nodes| {
            nodes
                .iter()
                .map(|node| node["type"].as_u64().unwrap())
                .collect::<Vec<_>>()
        })
    };

    for (components, types) in [
        (
            vec![
                text(),
                json!({"type": 12}),
                json!({"type": 13}),
                json!({"type": 14}),
            ],
            vec![10, 12, 13, 14],
        ),
        (vec![row(vec![button(); 5])], vec![1, 2, 2, 2, 2, 2]),
        (vec![row(vec![select()])], vec![1, 3]),
        (
            vec![section(vec![text(), text(), text()], button())],
            vec![9, 10, 10, 10, 2],
        ),
        (vec![section(vec![text()], thumbnail())], vec![9, 10, 11]),
        (
            vec![container(vec![
                text(),
                section(vec![text()], thumbnail()),
                row(vec![button()]),
                json!({"type": 12}),
                json!({"type": 13}),
                json!({"type": 14}),
            ])],
            vec![17, 10, 9, 10, 11, 1, 2, 12, 13, 14],
        ),
        ((0..40).map(|_| text()).collect(), vec![10; 40]),
        // What is never walked is never matched: a leaf's components, an
        // accessory off a section.
        (
            vec![json!({"type": 10, "content": "x", "components": [button()]})],
            vec![10],
        ),
        (
            vec![json!({"type": 17, "components": [text()], "accessory": button()})],
            vec![17, 10],
        ),
        (vec![], vec![]),
    ] {
        assert_eq!(walked(components.clone()), Some(types), "{components:?}");
    }

    for components in [
        // Top level: only rows, sections, text, galleries, files, separators,
        // containers.
        vec![button()],
        vec![select()],
        vec![json!({"type": 4})],
        vec![json!({"type": 5})],
        vec![json!({"type": 8})],
        vec![thumbnail()],
        vec![json!({"type": 15})],
        vec![json!({"type": 99})],
        vec![json!({"content": "x"})],
        // A container holds no container, and is never empty.
        vec![container(vec![container(vec![text()])])],
        vec![container(vec![])],
        vec![json!({"type": 17})],
        // A section: one to three texts, and a button or thumbnail beside them.
        vec![section(vec![], button())],
        vec![section(vec![text(); 4], button())],
        vec![section(vec![json!({"type": 12})], button())],
        vec![json!({"type": 9, "components": [text()]})],
        vec![section(vec![text()], Value::Null)],
        vec![section(vec![text()], text())],
        vec![section(vec![text()], select())],
        // A row: up to five buttons, or one select.
        vec![row(vec![])],
        vec![row(vec![button(); 6])],
        vec![row(vec![select(), select()])],
        vec![row(vec![button(), select()])],
        vec![row(vec![text()])],
        vec![row(vec![json!({"type": 5, "custom_id": "users"})])],
        vec![container(vec![row(vec![button(); 6])])],
        // At most 40 nodes.
        (0..41).map(|_| text()).collect(),
        vec![container((0..40).map(|_| text()).collect())],
    ] {
        assert_eq!(walked(components.clone()), None, "{components:?}");
    }
    assert!(component_nodes(&json!({})).is_none());
}
