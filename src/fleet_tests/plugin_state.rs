//! A run-once plugin's state goes along to the next computer
//! (docs/dev/coordinator-state.md): a stand-in holds the job first and hands
//! it on, then one worker's scripted plugin moves to another.

use super::*;
use std::path::PathBuf;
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
        let config = format!("{plain}{}", table(JOB, script));
        vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
        vendetta_protocol_rt::write_private(&file, br#"{"last_update_id":1}"#).unwrap();
        (worker, file, seen, pid, config)
    };
    let seen = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();

    let old = StandIn::join(&coordinator, "x");
    let linked = old.link(&coordinator, refuse_all());
    let grant = granted(&linked, &old.id, JOB, "The stand-in did not get the job");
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
        "[plugins.telegram-group]\n",
        "[plugins.telegram-group]\nenabled = false\n",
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
        let on = format!("{plain}{}", table("github", script));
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
    let c_id = c.join(&coordinator, "c");
    let lacks = || c.0.run(|| unheld("github"));
    wait(
        || "C did not learn of the login it lacks".into(),
        || lacks().then_some(()),
    );
    // Also with a copy from before it was removed: finding the record sealed
    // to others drops it.
    c.0.run(|| {
        let me = vendetta_people::identity::seal_public().unwrap();
        let me = vendetta_secrets::sealed::public_key(&me).unwrap();
        let old = vendetta_secrets::sealed::Sealed::new("plugin.github", 1, b"old", &[(c_id, me)]);
        vendetta_people::credentials::records()
            .put(&old.unwrap())
            .unwrap();
        assert!(!unheld("github"));
        assert!(crate::worker::credentials::arrive("plugin.github").is_err());
        assert!(unheld("github"));
    });
    // Alone again, it waits for nobody.
    c.0.leave_coordinator().unwrap();
    assert!(!lacks());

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
    let grant = granted(
        &linked,
        &old.id,
        "github",
        "The stand-in did not get the job",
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
    let worker = |name: &str, has: Option<&str>| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        let file = worker.state().join("github/account.json");
        if let Some(login) = has {
            vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
            vendetta_protocol_rt::write_private(&file, login.as_bytes()).unwrap();
        }
        worker.join(&coordinator, name);
        let pid = pids.path().join(format!("{name}.pid"));
        let script = format!("echo $$ >> {}; exec cat >/dev/null", pid.display());
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        let on = format!("{plain}{}", table("github", script));
        (worker, file, pid, on)
    };
    let (a, a_file, a_pid, a_on) = worker("a", None);
    std::fs::write(a.0.config(), &a_on).unwrap();
    wait(
        || "The plugin did not start on A".into(),
        || running(&a_pid),
    );
    assert!(!a_file.exists());

    // B comes with a login from before, its plugin never run.
    let (b, _, b_pid, b_on) = worker("b", Some(login));
    std::fs::write(b.0.config(), &b_on).unwrap();
    wait(
        || "The login did not reach the holder".into(),
        || (std::fs::read_to_string(&a_file).ok()? == login).then_some(()),
    );
    assert!(running(&b_pid).is_none(), "B runs it too");
}

/// `job`'s table: the shipped plugin, running `script` instead, with what it can't run
/// without set to something.
fn table(job: &str, script: String) -> String {
    let effective = toml::from_str(&format!("[plugins.{job}]")).unwrap();
    let mut table = format!(
        "\n[plugins.{job}]\ncommand = [\"/bin/sh\", \"-c\", {}]\n",
        toml::Value::String(script)
    );
    for (parts, node) in crate::worker::config_check::lacks(job, &effective) {
        let value = if node.is_table() {
            "{ command = [\"/bin/sh\"] }"
        } else {
            "\"1\""
        };
        table.push_str(&format!("{} = {value}\n", parts.last().unwrap()));
    }
    table
}

/// A stand-in's grant of `job`.
fn granted(linked: &Linked, id: &str, job: &str, why: &str) -> Value {
    wait(
        || why.into(),
        || {
            let said = json!({"held": [], "wants": [{"job": job}]});
            let synced = linked.call("leases_sync", said).ok()?;
            let lease = synced["jobs"][0]["lease"].clone();
            (lease["holder"] == id).then_some(lease)
        },
    )
}

/// A plugin of a worker, under `JOB`'s lease, saying as it starts what its
/// file held.
struct Plugged {
    worker: Worker,
    file: PathBuf,
    seen: PathBuf,
    pid: PathBuf,
    /// Its table in the worker's config.
    table: String,
}

impl Plugged {
    fn new(name: &str, at: &std::path::Path, value: &str) -> Self {
        let worker = Worker::start(name, "icons = \"text\"\n");
        let file = worker.state().join("telegram-group/state.json");
        let seen = at.join(format!("{name}.seen"));
        let pid = at.join(format!("{name}.pid"));
        let script = format!(
            "cat {} > {}; echo $$ >> {}; exec cat >/dev/null",
            file.display(),
            seen.display(),
            pid.display(),
        );
        let table = table(JOB, script);
        vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
        vendetta_protocol_rt::write_private(&file, value.as_bytes()).unwrap();
        Self {
            worker,
            file,
            seen,
            pid,
            table,
        }
    }

    fn turn_on(&self) {
        let config = self.worker.0.config();
        let plain = std::fs::read_to_string(config).unwrap();
        std::fs::write(config, format!("{plain}{}", self.table)).unwrap();
    }

    fn turn_off(&self) {
        let config = self.worker.0.config();
        let on = std::fs::read_to_string(config).unwrap();
        let off = on.replace(
            "[plugins.telegram-group]\n",
            "[plugins.telegram-group]\nenabled = false\n",
        );
        std::fs::write(config, off).unwrap();
    }

    fn started(&self) -> i32 {
        wait(
            || format!("The plugin did not start: {}", self.pid.display()),
            || running(&self.pid),
        )
    }

    fn saw(&self) -> String {
        std::fs::read_to_string(&self.seen).unwrap_or_default()
    }
}

#[test]
fn a_plugin_vendetta_does_not_ship_takes_the_files_it_declares() {
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    // Each says where it was told to keep its files.
    let worker = |name: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        worker.join(&coordinator, name);
        let at = pids.path().join(name);
        let script = format!(
            "echo \"$VENDETTA_PLUGIN_STATE\" > {0}.folder; echo $$ >> {0}.pid; exec cat >/dev/null",
            at.display()
        );
        let table = format!(
            "\n[plugins.pager]\ncommand = [\"/bin/sh\", \"-c\", {}]\nruns = \"once\"\n\
             state = [\"seen.json\", \"note.txt\"]\n",
            toml::Value::String(script)
        );
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        (worker, format!("{plain}{table}"), at)
    };
    let folder = |worker: &Worker| worker.state().join("plugins/pager");
    let started = |at: &std::path::Path| {
        wait(
            || format!("The plugin did not start: {}", at.display()),
            || running(&at.with_extension("pid")),
        );
        std::fs::read_to_string(at.with_extension("folder")).unwrap()
    };

    let (a, a_on, a_at) = worker("a");
    std::fs::write(a.0.config(), &a_on).unwrap();
    assert_eq!(std::path::Path::new(started(&a_at).trim()), folder(&a));
    let (b, b_on, b_at) = worker("b");
    std::fs::write(b.0.config(), b_on).unwrap();
    for (name, raw) in [
        ("seen.json", r#"{"last":7}"#),
        ("note.txt", "not JSON\n"),
        ("other.json", "{}"),
    ] {
        std::fs::write(folder(&a).join(name), raw).unwrap();
    }
    let off = a_on.replace("[plugins.pager]\n", "[plugins.pager]\nenabled = false\n");
    std::fs::write(a.0.config(), off).unwrap();

    assert_eq!(std::path::Path::new(started(&b_at).trim()), folder(&b));
    let read = |name: &str| std::fs::read_to_string(folder(&b).join(name)).ok();
    assert_eq!(read("seen.json").as_deref(), Some(r#"{"last":7}"#));
    assert_eq!(read("note.txt").as_deref(), Some("not JSON\n"));
    assert_eq!(read("other.json"), None);
}

#[test]
fn a_last_put_made_with_the_link_away_goes_out_before_the_job_is_given_up() {
    // A grant that outlasts the cut and the backoff of linking again, on a loaded computer
    // too; under the 20 s a wait for the first grant takes.
    timers(&[
        ("LEASE_TTL", "15000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let coordinator = Coordinator::start("");
    let at = vendetta_layers_testing::tempdir().unwrap();
    let a = Plugged::new("a", at.path(), "[1]");
    a.turn_on();
    a.worker.join(&coordinator, "a");
    // It runs alone before it joined, and again under its lease.
    let holds = || a.worker.status()["leases"].as_array().map(Vec::len) == Some(1);
    wait(|| "A was not granted".into(), || holds().then_some(()));
    let markers = a.worker.state().join("plugin-state.json");
    wait(
        || "A's state was not in step".into(),
        || markers.exists().then_some(()),
    );
    let pid = a.started();
    let b = Plugged::new("b", at.path(), "[0]");
    b.turn_on();
    b.worker.join(&coordinator, "b");

    coordinator.cut();
    vendetta_protocol_rt::write_private(&a.file, b"[9]").unwrap();
    a.turn_off();
    wait(
        || "The plugin did not stop".into(),
        || (!alive(pid)).then_some(()),
    );
    // Past the time an unused job is kept: the put is still owed.
    // sleep-ok: an unused job is let go after 3 s with no event when it is not, which is proved.
    thread::sleep(Duration::from_millis(3500));
    coordinator.restore();
    wait(
        || format!("B's plugin saw {:?}", b.saw()),
        || (b.saw() == "[9]" && holds_job(&b)).then_some(()),
    );
}

fn holds_job(plugged: &Plugged) -> bool {
    plugged.worker.status()["leases"].as_array().map(Vec::len) == Some(1)
}

#[test]
fn the_awaited_worker_hands_its_files_in_with_the_plugin_off() {
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let mut coordinator = Coordinator::start("");
    let at = vendetta_layers_testing::tempdir().unwrap();
    // A's files, its plugin off; the grant as a coordinator of before left it.
    let a = Plugged::new("a", at.path(), "[7]");
    let id = a.worker.join(&coordinator, "a");
    let state = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory);
    coordinator.restart("", &[], || {
        std::fs::remove_dir_all(state.join("plugin-state")).unwrap();
        let grant = json!({"job": JOB, "holder": id, "epoch": 1, "expires_ms": 0});
        let leases = json!({"grants": [grant], "epochs": {JOB: 1}});
        vendetta_protocol_rt::write_private(
            &state.join("leases.json"),
            leases.to_string().as_bytes(),
        )
        .unwrap();
    });
    let b = Plugged::new("b", at.path(), "[0]");
    b.turn_on();
    b.worker.join(&coordinator, "b");
    wait(
        || format!("B's plugin saw {:?}", b.saw()),
        || (b.saw() == "[7]").then_some(()),
    );
}

#[test]
fn a_fresh_holders_disconnect_and_a_forgotten_credential_bring_back_no_older_login() {
    use crate::worker::credentials::{Under, sync};
    timers(&[
        ("LEASE_TTL", "1000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let login = r#"{"access_token":"fixture-fresh"}"#;
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    let a = Worker::start("a", "icons = \"text\"\n");
    a.join(&coordinator, "a");
    let file = a.state().join("github/account.json");
    let pid = pids.path().join("a.pid");
    let script = format!("echo $$ >> {}; exec cat >/dev/null", pid.display());
    let plain = std::fs::read_to_string(a.0.config()).unwrap();
    let on = format!("{plain}{}", table("github", script));
    std::fs::write(a.0.config(), &on).unwrap();
    wait(|| "The plugin did not start".into(), || running(&pid));
    let credential = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("credentials/plugin.github.json");
    let marked = || {
        std::fs::read_to_string(a.state().join("plugin-state.json"))
            .is_ok_and(|markers| markers.contains("github"))
    };
    let connect = || {
        vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
        vendetta_protocol_rt::write_private(&file, login.as_bytes()).unwrap();
    };
    let kept = |there: bool, what: &str| {
        wait(
            || what.into(),
            || (credential.exists() == there).then_some(()),
        );
    };

    connect();
    wait(
        || "The connect was not marked".into(),
        || (credential.exists() && marked()).then_some(()),
    );
    // With no epoch, its holder too is refused once a record exists.
    let error = a.0.run(|| sync("plugin.github", b"older", Under::Nothing));
    let error = format!("{:#}", error.unwrap_err());
    assert!(error.contains("lease_stale"), "{error}");

    std::fs::remove_file(&file).unwrap();
    kept(false, "The disconnect did not reach the coordinator");
    // sleep-ok: past several of the holder's asks, none may bring it back.
    std::thread::sleep(Duration::from_millis(800));
    assert!(!file.exists() && !credential.exists());

    connect();
    kept(true, "The second connect did not go in");
    a.owner("credential_forget", json!({"name": "plugin.github"}));
    assert!(!credential.exists());
    let off = on.replace("[plugins.github]\n", "[plugins.github]\nenabled = false\n");
    std::fs::write(a.0.config(), off).unwrap();
    kept(
        true,
        "The last put did not bring the forgotten credential back",
    );
}
