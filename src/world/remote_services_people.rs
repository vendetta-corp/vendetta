//! Service calls from the admin into a person's worker (`service_call` `at:
//! {person}`), once `tests/remote_services_people.py`: the admin's worker
//! and ana's, a person in the admin's registry whose worker runs in the
//! admin's folders and links to the admin's as `vendetta people` sets it up;
//! a scripted plugin of hers serves `remote-echo`, and each worker's
//! scripted plugin makes the calls.

use super::people_overview::admin;
use super::worker::Worker;
use super::*;

#[test]
fn the_admin_calls_a_persons_services_and_she_calls_no_others() {
    let admin_name = admin();
    let (dir, instance) = super::worker::folders("admin");
    let state = instance.run(vendetta_protocol::state_directory);
    private(&state);
    std::fs::write(
        state.join("instances.json"),
        json!({"instances": [{"name": "ana", "port": 18745, "public_url": "wss://test.ts.net:18745/v1",
            "state": "ready", "created": "2026-11-22T00:00:00Z", "display_name": "Ana", "master": false}]})
        .to_string(),
    )
    .unwrap();
    let runtime = PathBuf::from(instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let path = dir.path().to_path_buf();
    // Its scripted plugin calls, as only supervised plugins and the owner call another worker's services.
    let config = format!(
        "[people]\nmaster = false\n{}",
        super::worker_agents::scripted_plugin(&instance, &path)
    );
    let admin = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();

    // Ana's worker, in her folders under the admin's, as `vendetta person` runs it.
    let (dir, instance) = super::worker::folders("ana");
    let root = state.join("people/ana");
    let ana_runtime = runtime.join("vendetta/people/ana");
    for folder in [root.join("state/vendetta"), ana_runtime.clone()] {
        for folder in folder.ancestors().take(3) {
            private(folder);
        }
    }
    instance.set_var("XDG_STATE_HOME", root.join("state").as_os_str());
    instance.set_var("XDG_RUNTIME_DIR", ana_runtime.as_os_str());
    let path = dir.path().to_path_buf();
    // Her config where a person's worker reads its `[person]`: her config folder.
    private(&root.join("config/vendetta"));
    instance.set_var("XDG_CONFIG_HOME", root.join("config").as_os_str());
    std::os::unix::fs::symlink(
        path.join("config.toml"),
        root.join("config/vendetta/config.toml"),
    )
    .unwrap();
    private(&path.join("agents"));
    std::fs::write(
        path.join("agents/plugin-services.json"),
        json!([{"name": "remote-echo", "methods": [
            {"name": "echo", "remote": ["host"]},
            {"name": "admin", "remote": ["admin"]},
        ]}])
        .to_string(),
    )
    .unwrap();
    let config = format!(
        "[person]\nname = \"ana\"\nadmin = {admin_name:?}\nroot = {:?}\nlinks = {:?}\n\n[master]\n\n\
         [plugins.terminal-tmux]\nenabled = false\nsocket = {:?}\n\n{}",
        root,
        runtime.join("vendetta/links"),
        path.join("no-tmux"),
        super::worker_agents::scripted_plugin(&instance, &path),
    );
    let ana = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();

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
