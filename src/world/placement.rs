//! Placement rules through the worker: a create of a denied harness on this
//! host is refused before anything starts, a chat's folder too, `launch_options` says so per
//! place, and an `allow` after the `deny` lets it start.

use super::{tests::wait_for_pid, *};

#[test]
fn a_denied_harness_is_refused_and_options_say_why() {
    let world = World::with_tmux();
    let project = world.project("placed");
    let create = |check_only: bool| {
        world.call(
            "create_agent",
            json!({"provider": "fixture", "cwd": project, "project": "placed",
                "check_only": check_only}),
        )
    };
    let deny = "[[placement]]\ndeny = \"fixture\"\non = { kind = \"host\" }\n\
                reason = \"no fixtures here\"\n";
    world.configure(deny);
    for check_only in [true, false] {
        let error = format!("{:#}", create(check_only).unwrap_err());
        assert!(
            error.contains("harness_denied: fixture may not run on ")
                && error.ends_with(": no fixtures here"),
            "{error}"
        );
    }
    assert_eq!(
        world.call("list_agents", json!({})).unwrap()["agents"],
        json!([]),
        "a refused create started an agent"
    );
    // A refused chat leaves no folder in Chats.
    let chats = vendetta_protocol::chats_directory();
    let refused = world
        .call("create_agent", json!({"provider": "fixture"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("harness_denied"),
        "{refused:#}"
    );
    assert!(
        std::fs::read_dir(&chats).map_or(true, |mut entries| entries.next().is_none()),
        "a refused chat left a folder in {}",
        chats.display()
    );
    let options = world.call("launch_options", json!({})).unwrap();
    assert_eq!(
        options["placement"]["host"]["fixture"]["reason"], "no fixtures here",
        "{options}"
    );

    // An exception after it wins: the last matching rule decides.
    world.configure(&format!(
        "{deny}[[placement]]\nallow = \"fixture\"\non = {{ os = \"{}\" }}\n",
        std::env::consts::OS
    ));
    let options = world.call("launch_options", json!({})).unwrap();
    assert_eq!(options["placement"], Value::Null, "{options}");
    let created = create(false).unwrap();
    wait_for_pid(&world, &created);
}
