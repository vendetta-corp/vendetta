//! A run-once plugin's state goes along to the next computer
//! (docs/dev/coordinator-state.md): a stand-in holds the job first and hands
//! it on, then one worker's scripted plugin moves to another.

use super::*;
use vendetta_coordinator::coordinator::plugin_state::Content;

const JOB: &str = "telegram-group";

#[test]
fn a_jobs_file_is_in_place_before_the_next_holder_runs_and_a_late_put_is_refused() {
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    // The plugin reads nothing: it says what its file held as it started.
    let worker = |name: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        let file = worker.state().join("telegram-group/state.json");
        let seen = pids.path().join(format!("{name}.seen"));
        let pid = pids.path().join(format!("{name}.pid"));
        let script = format!(
            "cat {file} > {seen}; echo $$ >> {pid}; exec cat >/dev/null",
            file = file.display(),
            seen = seen.display(),
            pid = pid.display(),
        );
        // What the world wrote of the config stays, its plugin added and taken out.
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        let config = format!(
            "{plain}\n[plugins.grouper]\ncommand = [\"/bin/sh\", \"-c\", {}]\n\
             lease = \"{JOB}\"\n",
            toml::Value::String(script)
        );
        vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
        vendetta_protocol_rt::write_private(&file, br#"{"last_update_id":1}"#).unwrap();
        (worker, file, seen, pid, config)
    };
    let seen = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();

    let old = StandIn::join(&coordinator, "x");
    let linked = old.link(&coordinator, refuse_all());
    let grant = wait(
        || "The stand-in did not get the job".into(),
        || {
            let grant = linked.call("lease_acquire", json!({"job": JOB})).ok()?;
            (grant["holder"] == old.id.as_str()).then_some(grant)
        },
    );
    let epoch = grant["epoch"].clone();
    let put = |value: &str| {
        let files = json!({"state.json": Content::pack(value.as_bytes()).unwrap()});
        linked.call(
            "plugin_state_put",
            json!({"job": JOB, "epoch": epoch, "files": files}),
        )
    };
    put(r#"{"last_update_id":7}"#).unwrap();
    linked
        .call("lease_release", json!({"job": JOB, "epoch": epoch}))
        .unwrap();

    let (a, a_file, a_seen, a_pid, a_config) = worker("a");
    std::fs::write(a.0.config(), &a_config).unwrap();
    a.join(&coordinator, "a");
    wait(
        || "The plugin did not start on A".into(),
        || running(&a_pid),
    );
    assert_eq!(seen(&a_seen), r#"{"last_update_id":7}"#);

    let (b, b_file, b_seen, b_pid, b_config) = worker("b");
    std::fs::write(b.0.config(), &b_config).unwrap();
    b.join(&coordinator, "b");
    // It saves, and is turned off on A: B goes on from what it saved.
    vendetta_protocol_rt::write_private(&a_file, br#"{"last_update_id":9}"#).unwrap();
    let joined = std::fs::read_to_string(a.0.config()).unwrap();
    let off = joined.replace(
        "[plugins.grouper]\n",
        "[plugins.grouper]\nenabled = false\n",
    );
    std::fs::write(a.0.config(), off).unwrap();
    wait(
        || "The plugin did not start on B".into(),
        || running(&b_pid),
    );
    assert_eq!(seen(&b_seen), r#"{"last_update_id":9}"#);
    assert_eq!(seen(&b_file), r#"{"last_update_id":9}"#);

    let error = put(r#"{"last_update_id":2}"#).unwrap_err();
    assert!(format!("{error:#}").contains("lease_stale"), "{error:#}");
}
