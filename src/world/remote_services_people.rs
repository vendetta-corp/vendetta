//! Service calls from the admin into a person's worker (`service_call` `at:
//! {person}`), once `tests/remote_services_people.py`: the admin's worker
//! and ana's, a person in the admin's registry whose worker runs in the
//! admin's folders and links to the admin's as `vendetta people` sets it up;
//! a scripted plugin of hers serves `remote-echo`, and each worker's
//! scripted plugin makes the calls.

use super::people::{person, registry};
use super::worker::Worker;
use super::*;

#[test]
fn the_admin_calls_a_persons_services_and_she_calls_no_others() {
    let (dir, instance) = super::worker::folders("admin");
    registry(
        &instance.run(vendetta_protocol::state_directory),
        &[("ana", "Ana")],
    );
    let path = dir.path().to_path_buf();
    // Its scripted plugin calls, as only supervised plugins and the owner call another worker's services.
    let config = format!(
        "[people]\nmaster = false\n{}",
        super::worker_agents::scripted_plugin(&instance, &path)
    );
    let admin = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    let ana = person(&admin, "ana", |instance, path| {
        std::fs::write(
            path.join("agents/plugin-services.json"),
            json!([{"name": "remote-echo", "methods": [
                {"name": "echo", "remote": ["host"]},
                {"name": "admin", "remote": ["admin"]},
            ]}])
            .to_string(),
        )
        .unwrap();
        super::worker_agents::scripted_plugin(instance, path)
    });

    let call = |worker: &Worker, method: &str, person: &str| {
        worker
            .plugin_call(Some((
                "service_call",
                json!({"service": "remote-echo", "method": method, "args": {"n": 1},
                       "at": {"person": person}}),
            )))
            .map_err(|error| format!("{error:#}"))
    };
    // Until the admin's link to ana is up, and her plugin serves.
    let mut answered = Err(String::new());
    wait("the admin reaches ana's service", || {
        answered = call(&admin, "admin", "ana");
        answered.is_ok()
    });
    assert_eq!(
        answered.unwrap(),
        json!({"args": {"n": 1}, "caller": {"kind": "worker", "on_behalf": "admin"}})
    );

    let refused = call(&admin, "echo", "ana").unwrap_err();
    assert!(
        refused.starts_with("service_refused") && refused.contains("from the admin"),
        "{refused}"
    );
    let unknown = call(&admin, "admin", "nobody").unwrap_err();
    assert!(unknown.starts_with("person_unknown"), "{unknown}");

    let sideways = call(&ana, "admin", "ana").unwrap_err();
    assert!(
        sideways.starts_with("service_refused") && sideways.contains("only the admin"),
        "{sideways}"
    );
}
