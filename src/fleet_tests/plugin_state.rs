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

#[test]
fn a_plugins_login_travels_sealed_and_a_disconnect_arrives() {
    use crate::worker::plugin_keys::unheld;
    use std::os::unix::fs::PermissionsExt;
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let nonce = std::process::id() as u128 * 1_000_003 + Instant::now().elapsed().as_nanos();
    let token = |which: &str| format!(r#"{{"access_token":"fixture-{which}-{nonce:x}-Kq7Wz2"}}"#);
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    let worker = |name: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        worker.join(&coordinator, name);
        let file = worker.state().join("github/account.json");
        let seen = pids.path().join(format!("{name}.seen"));
        let pid = pids.path().join(format!("{name}.pid"));
        let script = format!(
            "cat {file} > {seen}; echo $$ >> {pid}; exec cat >/dev/null",
            file = file.display(),
            seen = seen.display(),
            pid = pid.display(),
        );
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        let on = format!(
            "{plain}\n[plugins.github]\ncommand = [\"/bin/sh\", \"-c\", {}]\n",
            toml::Value::String(script)
        );
        let off = on.replace("[plugins.github]\n", "[plugins.github]\nenabled = false\n");
        (worker, file, seen, pid, on, off)
    };
    let set = |worker: &Worker, config: &str| std::fs::write(worker.0.config(), config).unwrap();
    let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
    let (a, a_file, a_seen, a_pid, a_on, a_off) = worker("a");
    let (b, b_file, b_seen, b_pid, b_on, b_off) = worker("b");

    // A is connected; B takes over what A last renewed.
    vendetta_protocol_rt::private_state_directory(a_file.parent().unwrap()).unwrap();
    vendetta_protocol_rt::write_private(&a_file, token("first").as_bytes()).unwrap();
    set(&a, &a_on);
    wait(
        || "The plugin did not start on A".into(),
        || running(&a_pid),
    );
    set(&b, &b_on);
    vendetta_protocol_rt::write_private(&a_file, token("renewed").as_bytes()).unwrap();
    set(&a, &a_off);
    wait(
        || "The plugin did not start on B".into(),
        || running(&b_pid),
    );
    assert_eq!(read(&b_seen), token("renewed"));
    let mode = std::fs::metadata(&b_file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // Nothing the coordinator keeps holds it.
    let mut stack = vec![coordinator.world.dir.path().to_owned()];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            stack.extend(
                std::fs::read_dir(&path)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path()),
            );
        } else if let Ok(data) = std::fs::read(&path) {
            let text = String::from_utf8_lossy(&data);
            assert!(!text.contains("fixture-"), "{}", path.display());
        }
    }

    // A computer joined later has no key, and says so.
    let c = Worker::start("c", "icons = \"text\"\n");
    c.join(&coordinator, "c");
    wait(
        || "C did not learn of the login it lacks".into(),
        || c.0.run(|| unheld("github")).then_some(()),
    );

    // Disconnected on B, it is gone from A too.
    let credential = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("credentials/plugin.github.json");
    assert!(credential.exists());
    std::fs::remove_file(&b_file).unwrap();
    wait(
        || "The credential was not forgotten".into(),
        || (!credential.exists()).then_some(()),
    );
    std::fs::remove_file(&a_seen).unwrap();
    set(&a, &a_on);
    set(&b, &b_off);
    wait(
        || "The plugin did not start on A again".into(),
        || running(&a_pid).filter(|_| a_seen.exists()),
    );
    assert_eq!((read(&a_seen), a_file.exists()), (String::new(), false));
}

#[test]
fn a_late_push_of_a_plugins_login_is_refused() {
    timers(&[("LEASE_TTL", "1000"), ("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let old = StandIn::join(&coordinator, "x");
    let linked = old.link(&coordinator, refuse_all());
    let grant = wait(
        || "The stand-in did not get the job".into(),
        || {
            let grant = linked
                .call("lease_acquire", json!({"job": "github"}))
                .ok()?;
            (grant["holder"] == old.id.as_str()).then_some(grant)
        },
    );
    let epoch = grant["epoch"].clone();
    linked
        .call("lease_release", json!({"job": "github", "epoch": epoch}))
        .unwrap();
    let recipients = [(old.id.clone(), [9; 32])];
    let sealed =
        vendetta_secrets::sealed::Sealed::new("plugin.github", 1, b"late", &recipients).unwrap();
    for push in [
        json!({"credential": sealed, "lease": {"job": "github", "epoch": epoch}}),
        json!({"credential": sealed, "lease": {"job": "refresh:plugin.github", "epoch": epoch}}),
    ] {
        linked.call("credential_put", push).unwrap_err();
    }
    let files = json!({"account.json": {"credential": {"name": "plugin.github", "version": 1}}});
    let error = linked
        .call(
            "plugin_state_put",
            json!({"job": "github", "epoch": epoch, "files": files}),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("lease_stale"), "{error:#}");
}

#[test]
fn a_login_only_another_computer_has_reaches_the_holder() {
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let login = r#"{"access_token":"fixture-handed-in"}"#;
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    let worker = |name: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        worker.join(&coordinator, name);
        let pid = pids.path().join(format!("{name}.pid"));
        let script = format!("echo $$ >> {}; exec cat >/dev/null", pid.display());
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        let on = format!(
            "{plain}\n[plugins.github]\ncommand = [\"/bin/sh\", \"-c\", {}]\n",
            toml::Value::String(script)
        );
        let file = worker.state().join("github/account.json");
        (worker, file, pid, on)
    };
    let (a, a_file, a_pid, a_on) = worker("a");
    let (b, b_file, b_pid, b_on) = worker("b");
    std::fs::write(a.0.config(), &a_on).unwrap();
    wait(
        || "The plugin did not start on A".into(),
        || running(&a_pid),
    );
    assert!(!a_file.exists());

    vendetta_protocol_rt::private_state_directory(b_file.parent().unwrap()).unwrap();
    vendetta_protocol_rt::write_private(&b_file, login.as_bytes()).unwrap();
    std::fs::write(b.0.config(), &b_on).unwrap();
    wait(
        || "The login did not reach the holder".into(),
        || (std::fs::read_to_string(&a_file).ok()? == login).then_some(()),
    );
    assert!(running(&b_pid).is_none(), "B runs it too");
}
