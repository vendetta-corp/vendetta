//! `create_agent` with photos, through the worker on its own tmux server: a
//! refused one starts nothing; the new agent gets the caption once with its
//! photos, byte for byte, once it takes input. A provider without native
//! images gets them as private files instead (`sandboxes::inside`'s tests).

use super::{tests::wait_for_pid, *};

const CAPTION: &str = "What is in this picture?";
pub(super) const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[test]
fn a_created_agent_gets_its_caption_and_photos_once_and_a_refused_one_starts_nothing() {
    let world = World::with_tmux();
    let project = world.project("photos");
    let photo = json!({"mime_type": "image/png", "data": PNG});
    let create = |extra: Value| {
        let mut args = json!({"provider": "fixture", "cwd": project, "project": "photos",
            "prompt": CAPTION});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        world.call("create_agent", args)
    };
    for (refused, why) in [
        (
            json!({"images": [{"mime_type": "image/png", "data": "bm90IGEgcGhvdG8="}]}),
            "a bad photo",
        ),
        (json!({"images": [photo], "manager": true}), "a manager"),
        (json!({"images": vec![photo.clone(); 11]}), "eleven"),
    ] {
        assert!(create(refused).is_err(), "{why} was taken");
    }
    assert_eq!(
        world.call("list_agents", json!({})).unwrap()["agents"],
        json!([]),
        "a refused create started an agent"
    );

    let created = create(json!({"images": [photo], "ephemeral": true})).unwrap();
    assert_eq!(created["prompt_error"], Value::Null, "{created}");
    let pid = wait_for_pid(&world, &created);
    let agent = world.agent_at(pid);
    assert_eq!(world.listed(&agent).unwrap()["ephemeral"], true);
    wait("the agent got its first message", || {
        !agent.received().is_empty()
    });
    let received = agent.received();
    assert_eq!(received.len(), 1, "sent once: {received:?}");
    assert_eq!(received[0].matches(CAPTION).count(), 1, "{received:?}");
    assert_eq!(agent.photos(), [photo]);
}
