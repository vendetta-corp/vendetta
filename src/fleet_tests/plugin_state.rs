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
        let config = format!("{plain}{}", table(script));
        vendetta_protocol_rt::private_state_directory(file.parent().unwrap()).unwrap();
        vendetta_protocol_rt::write_private(&file, br#"{"last_update_id":1}"#).unwrap();
        (worker, file, seen, pid, config)
    };
    let seen = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();

    let old = StandIn::join(&coordinator, "x");
    let linked = old.link(&coordinator, refuse_all());
    let grant = granted(&linked, &old.id, "The stand-in did not get the job");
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

/// `JOB`'s table: the shipped plugin, running `script` instead, with what it can't run
/// without set to something.
fn table(script: String) -> String {
    let effective = toml::from_str(&format!("[plugins.{JOB}]")).unwrap();
    let mut table = format!(
        "\n[plugins.{JOB}]\ncommand = [\"/bin/sh\", \"-c\", {}]\n",
        toml::Value::String(script)
    );
    for (parts, node) in crate::worker::config_check::lacks(JOB, &effective) {
        let value = if node.is_table() {
            "{ command = [\"/bin/sh\"] }"
        } else {
            "\"1\""
        };
        table.push_str(&format!("{} = {value}\n", parts.last().unwrap()));
    }
    table
}

/// A stand-in's grant of `JOB`.
fn granted(linked: &Linked, id: &str, why: &str) -> Value {
    wait(
        || why.into(),
        || {
            let said = json!({"held": [], "wants": [{"job": JOB}]});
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
        let table = table(script);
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
fn a_computer_that_cant_read_a_plugins_key_leaves_it_to_one_that_can() {
    timers(&[("LEASE_TTL", "1000"), ("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let pids = vendetta_layers_testing::tempdir().unwrap();
    let worker = |name: &str, key: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        worker.join(&coordinator, name);
        let pid = pids.path().join(name);
        let script = format!("echo $$ >> {}; exec cat >/dev/null", pid.display());
        let plain = std::fs::read_to_string(worker.0.config()).unwrap();
        let config = format!(
            "{plain}\n[plugins.pager]\ncommand = [\"/bin/sh\", \"-c\", {}]\nruns = \"once\"\n\
             token = {{ command = [\"{key}\"] }}\n",
            toml::Value::String(script)
        );
        std::fs::write(worker.0.config(), config).unwrap();
        (worker, pid)
    };
    // The first enrolled would have the job, if it could read the key.
    let (_a, a_pid) = worker("a", "/nonexistent/key");
    let (_b, b_pid) = worker("b", "/bin/sh");
    wait(
        || "The job did not go to the computer with the key".into(),
        || running(&b_pid).filter(|_| running(&a_pid).is_none()),
    );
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
    let worker = |name: &str, state: &str| {
        let worker = Worker::start(name, "icons = \"text\"\n");
        worker.join(&coordinator, name);
        let at = pids.path().join(name);
        let script = format!(
            "echo \"$VENDETTA_PLUGIN_STATE\" > {0}.folder; echo $$ >> {0}.pid; exec cat >/dev/null",
            at.display()
        );
        let table = format!(
            "\n[plugins.pager]\ncommand = [\"/bin/sh\", \"-c\", {}]\nruns = \"once\"\n\
             state = [{state}]\n",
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

    // B runs an older version, which keeps one file fewer.
    let (a, a_on, a_at) = worker("a", r#""seen.json", "note.txt", "more.json""#);
    std::fs::write(a.0.config(), &a_on).unwrap();
    assert_eq!(std::path::Path::new(started(&a_at).trim()), folder(&a));
    let (b, b_on, b_at) = worker("b", r#""seen.json", "note.txt""#);
    std::fs::write(b.0.config(), &b_on).unwrap();
    for (name, raw) in [
        ("seen.json", r#"{"last":7}"#),
        ("note.txt", "not JSON\n"),
        ("more.json", "[3]"),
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
    assert_eq!((read("more.json"), read("other.json")), (None, None));

    std::fs::write(folder(&b).join("seen.json"), r#"{"last":8}"#).unwrap();
    std::fs::remove_file(a_at.with_extension("pid")).unwrap();
    let off = b_on.replace("[plugins.pager]\n", "[plugins.pager]\nenabled = false\n");
    std::fs::write(b.0.config(), off).unwrap();
    std::fs::write(a.0.config(), &a_on).unwrap();
    started(&a_at);
    let read = |name: &str| std::fs::read_to_string(folder(&a).join(name)).ok();
    assert_eq!(read("seen.json").as_deref(), Some(r#"{"last":8}"#));
    // What B does not keep is neither removed from the record nor here.
    assert_eq!(read("more.json").as_deref(), Some("[3]"));
}

#[test]

fn an_enrolled_worker_with_no_coordinator_table_starts_a_plugin_that_keeps_state() {
    timers(&[("PLUGIN_STATE", "50"), ("COORDINATOR_POLL", "100")]);
    let at = vendetta_layers_testing::tempdir().unwrap();
    let a = Plugged::new("a", at.path(), "[1]");
    // Joined once, its table since taken out.
    a.worker.0.run(|| {
        let directory = vendetta_base::enrollment::directory();
        vendetta_protocol_rt::private_state_directory(&directory).unwrap();
        let enrolled = br#"{"worker_id":"00112233aabbccdd","token":"none"}"#;
        vendetta_protocol_rt::write_private(&directory.join("enrollment.json"), enrolled).unwrap();
    });
    a.turn_on();
    a.worker.call("config_reload", json!({}));
    a.started();
    assert_eq!(a.saw(), "[1]");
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
fn a_holder_on_the_internet_alone_runs_on_though_its_puts_cannot_go_out() {
    let _internet = super::leases::Internet::up();
    timers(&[
        ("LEASE_TTL", "3000"),
        ("COORDINATOR_POLL", "100"),
        ("PLUGIN_STATE", "50"),
    ]);
    let coordinator = Coordinator::start("");
    let at = vendetta_layers_testing::tempdir().unwrap();
    let a = Plugged::new("a", at.path(), "[1]");
    a.turn_on();
    a.worker.join(&coordinator, "a");
    wait(
        || "A was not granted".into(),
        || holds_job(&a).then_some(()),
    );
    let first = a.started();

    coordinator.cut();
    vendetta_protocol_rt::write_private(&a.file, b"[2]").unwrap();
    // sleep-ok: two LEASE_TTLs, in which every put fails
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(running(&a.pid), Some(first));

    coordinator.restore();
    a.worker.0.linked_to(&coordinator.world, "a");
    let b = Plugged::new("b", at.path(), "[0]");
    b.turn_on();
    b.worker.join(&coordinator, "b");
    assert_eq!(running(&a.pid), Some(first));
    a.turn_off();
    b.started();
    wait(
        || format!("B started from {}", b.saw()),
        || (b.saw() == "[2]").then_some(()),
    );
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
