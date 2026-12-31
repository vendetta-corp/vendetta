//! Each test is its own process under nextest, as `MADE` needs.

use super::*;
use std::sync::Mutex;

instance_local! {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
}

instance_local! {
    /// Made at its first read in each instance.
    static NAMES: Mutex<Vec<String>> = Mutex::new(vec![current().map_or_else(String::new, |i| i.name().into())]);
}

#[test]
fn a_process_of_no_instance_has_one_of_each_local() {
    COUNT.fetch_add(1, Ordering::Relaxed);
    let seen = spawn(|| COUNT.load(Ordering::Relaxed)).join().unwrap();
    assert_eq!(seen, 1);
    assert_eq!(*NAMES.lock().unwrap(), [""]);
}

#[test]
fn each_instance_has_its_own_locals_and_its_threads_carry_it() {
    let (host, inner) = (Instance::new("host"), Instance::new("inner"));
    host.run(|| COUNT.fetch_add(1, Ordering::Relaxed));
    inner.run(|| COUNT.fetch_add(5, Ordering::Relaxed));
    let (host_seen, inner_seen) = (
        host.run(|| spawn(|| COUNT.load(Ordering::Relaxed))),
        inner.run(|| {
            Builder::new()
                .name("t".into())
                .spawn(|| COUNT.load(Ordering::Relaxed))
                .unwrap()
        }),
    );
    assert_eq!(
        (host_seen.join().unwrap(), inner_seen.join().unwrap()),
        (1, 5)
    );
    assert_eq!(inner.run(|| NAMES.lock().unwrap().clone()), ["inner"]);
    let scoped_seen = host.run(|| {
        thread::scope(|scope| {
            scoped(scope, || COUNT.load(Ordering::Relaxed))
                .join()
                .unwrap()
        })
    });
    assert_eq!(scoped_seen, 1);
    // Entering nests, and leaving returns to the one before.
    host.run(|| {
        inner.run(|| assert_eq!(current().unwrap().name(), "inner"));
        assert_eq!(current().unwrap().name(), "host");
    });
    assert!(current().is_none());
}

#[test]
fn a_thread_started_without_its_instance_panics_at_its_first_local() {
    let host = Instance::new("host");
    let _entered = host.enter();
    #[allow(clippy::disallowed_methods)]
    let lost = std::thread::spawn(|| COUNT.load(Ordering::Relaxed)).join();
    let message = lost.unwrap_err();
    let message = message.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("COUNT read on a thread of no instance"),
        "{message}"
    );
}

#[test]
fn an_instances_environment_overlays_the_process_and_reaches_its_children() {
    // SAFETY: set before this test process starts any thread.
    unsafe { std::env::set_var("VENDETTA_INSTANCE_GONE", "process") };
    let host = Instance::new("host");
    host.set_var("VENDETTA_INSTANCE_TEST", "host");
    host.remove_var("VENDETTA_INSTANCE_GONE");
    host.run(|| {
        assert_eq!(var("VENDETTA_INSTANCE_TEST").as_deref(), Ok("host"));
        assert!(var_os("VENDETTA_INSTANCE_GONE").is_none());
        assert_eq!(var_os("HOME"), std::env::var_os("HOME"));
        let out = command("/bin/sh")
            .args([
                "-c",
                "echo \"$VENDETTA_INSTANCE_TEST:${VENDETTA_INSTANCE_GONE:-none}\"",
            ])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "host:none\n");
    });
    assert!(var_os("VENDETTA_INSTANCE_TEST").is_none());
    assert_eq!(var("VENDETTA_INSTANCE_GONE").as_deref(), Ok("process"));
}

#[test]
fn heavy_work_runs_in_its_own_scope_where_systemd_runs_it_and_as_it_was_elsewhere() {
    let mut command = super::command("/bin/sh");
    command
        .args(["-c", "cat /proc/self/cgroup; echo \"$MARK\"; pwd"])
        .env("MARK", "kept")
        .current_dir("/");
    let scoped = super::own_unit(command, "test job");
    let out = String::from_utf8(scoped_output(scoped)).unwrap();
    assert!(out.contains("kept\n/\n"), "{out}");
    if super::scopes_work() {
        assert!(
            out.contains("vendetta-jobs.slice/vendetta-test-job-"),
            "{out}"
        );
    } else {
        assert!(!out.contains("vendetta-jobs.slice"), "{out}");
    }
}

#[test]
fn a_scope_is_made_in_its_makers_slice() {
    let user = "0::/user.slice/user-1000.slice/user@1000.service";
    assert_eq!(
        super::slice_of(&format!("{user}/app.slice/tmux-spawn-1.scope\n")),
        Some("app.slice")
    );
    assert_eq!(
        super::slice_of(&format!(
            "{user}/vendetta_tests.slice/vendetta_tests-a.slice/run-1.scope\n"
        )),
        Some("vendetta_tests-a.slice")
    );
    assert_eq!(super::slice_of(&format!("{user}/init.scope\n")), None);
    assert_eq!(super::slice_of("0::/system.slice/sshd.service\n"), None);
}

fn scoped_output(mut command: std::process::Command) -> Vec<u8> {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    out.stdout
}

#[test]
fn scopes_work_probe_times_out_and_kills_hanging_probe() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("vendetta-instance-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let probe = dir.join("hang-systemd-run");
    let pid_file = dir.join("probe.pid");
    std::fs::write(
        &probe,
        format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o700)).unwrap();

    let started = std::time::Instant::now();
    let timed_out = !super::probe_systemd_run(
        &probe.display().to_string(),
        std::time::Duration::from_millis(80),
    );
    let elapsed = started.elapsed();
    let pid_text = std::fs::read_to_string(&pid_file).ok();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(timed_out);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "probe hung past timeout: {elapsed:?}"
    );
    if let Some(pid_text) = pid_text
        && let Ok(pid) = pid_text.trim().parse::<u32>()
    {
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "timed-out probe process {pid} still alive"
        );
    }
}
