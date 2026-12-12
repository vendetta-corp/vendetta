//! Desktop alerts, supervised by the notification worker: each alert the worker
//! says is due is shown with `notify-send` on Linux or Notification Center on
//! macOS, as private as `[notifications]` makes it. Each delivery is reported
//! back to the worker, so `vendetta notify test` fails when the desktop does.
//! Alerts are never replayed: one that expires, or that came while this plugin
//! was down, is not shown.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Heartbeat, Topic, now_ms_i64 as now_ms};
use vendetta_ui_common::plugin::{plugin_table, terminating};

/// Alerts waiting to be shown; more are dropped.
const QUEUE: usize = 32;
/// Attempts per alert, within its expiry.
const ATTEMPTS: u32 = 3;
/// The longest one attempt may take; `VENDETTA_TEST_NOTIFY_ATTEMPT_MS` in a test.
const ATTEMPT_LIMIT: Duration = Duration::from_secs(3);

/// The desktop's notifier: `notify-send` on Linux, AppleScript on macOS.
#[cfg(not(target_os = "macos"))]
const NOTIFIER: &str = "notify-send";
#[cfg(target_os = "macos")]
const NOTIFIER: &str = "osascript";

/// Alerts as desktop notifications when an agent finishes, asks a question, or waits for an approval.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
}

/// One of the worker's notifications; only those with `push` are due.
#[derive(Deserialize)]
struct Notice {
    id: u64,
    #[serde(default)]
    push: Option<Push>,
}

/// What the worker says to show: private by default, as `[notifications]` says.
#[derive(Deserialize)]
struct Push {
    title: String,
    body: String,
    /// Until when it is worth showing, in Unix milliseconds.
    expires_ms: i64,
}

/// The notifier's path on `PATH`.
fn executable(name: &str) -> Result<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join(name))
        .find(|path| {
            std::fs::metadata(path)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .with_context(|| format!("Desktop alerts need {name} on PATH"))
}

#[cfg(not(target_os = "macos"))]
fn arguments(process: &mut Command, push: &Push) {
    let body = push
        .body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    process.args([
        "--app-name=vendetta",
        "--expire-time=10000",
        "--",
        &push.title,
        &body,
    ]);
}

/// The title and body reach the script as its arguments, never as its text.
#[cfg(target_os = "macos")]
fn arguments(process: &mut Command, push: &Push) {
    process.args([
        "-e",
        "on run arguments",
        "-e",
        "display notification (item 2 of arguments) with title (item 1 of arguments)",
        "-e",
        "end run",
        "--",
        &push.title,
        &push.body,
    ]);
}

/// Runs the notifier once, killed at `deadline` or when this plugin stops.
fn run_child(process: &mut Command, deadline: Instant) -> bool {
    if terminating() || Instant::now() >= deadline {
        return false;
    }
    process
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // On Linux, the child dies with this plugin, whatever ends it; macOS has no
    // such signal. The parent check closes the fork/prctl race.
    let parent = std::process::id() as i32;
    unsafe {
        process.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("Desktop alerts exited"));
            }
            Ok(())
        });
    }
    let Ok(mut child) = process.spawn() else {
        return false;
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Err(_) => break,
            Ok(None) => {}
        }
        if terminating() || Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Up to [`ATTEMPTS`] tries, each within [`ATTEMPT_LIMIT`], while the alert is
/// worth showing.
fn deliver(notifier: &Path, push: &Push) -> bool {
    let limit = vendetta_protocol::timer("NOTIFY_ATTEMPT", ATTEMPT_LIMIT);
    for attempt in 0..ATTEMPTS {
        let left = push.expires_ms.saturating_sub(now_ms());
        if left <= 0 || terminating() {
            return false;
        }
        let deadline = Instant::now() + limit.min(Duration::from_millis(left as u64));
        let mut process = Command::new(notifier);
        arguments(&mut process, push);
        if run_child(&mut process, deadline) {
            return true;
        }
        if attempt + 1 < ATTEMPTS {
            let left = push.expires_ms.saturating_sub(now_ms()).max(0);
            thread::sleep(
                Duration::from_millis(250 << attempt).min(Duration::from_millis(left as u64)),
            );
        }
    }
    false
}

/// Shows each due alert in turn and tells the worker whether it was shown.
fn deliveries(notifier: PathBuf, queue: Receiver<(u64, Push)>, client: Arc<Client>) -> Result<()> {
    let heartbeat = Heartbeat::new("desktop alert deliveries", Duration::from_secs(120));
    let mut failing = false;
    while !terminating() {
        heartbeat.beat();
        let (id, push) = match queue.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let delivered = deliver(&notifier, &push);
        if delivered {
            failing = false;
        } else if !failing {
            eprintln!(
                "vendetta-desktop-alerts: {NOTIFIER} failed or the alert expired; further failures are silent until one succeeds"
            );
            failing = true;
        }
        // Reported once; an uncertain report is not repeated.
        let _ = client.call(
            "notification_delivered",
            json!({"id": id, "delivered": delivered}),
        );
        ensure!(!client.closed(), "Control connection closed");
    }
    Ok(())
}

fn read(client: &Client) -> Result<Vec<Notice>> {
    let read = client.call("notifications", json!({}))?;
    Ok(read["notifications"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|notice| serde_json::from_value(notice.clone()).ok())
        .collect())
}

fn main() {
    vendetta_protocol::run_main("vendetta-desktop-alerts", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_ui_common::plugin::config_flag(
        "vendetta-desktop-alerts",
        env!("CARGO_PKG_VERSION"),
        "Vendetta alerts shown as desktop notifications; started by the notification worker",
    );
    vendetta_protocol::supervise()?;
    plugin_table::<Settings>(explicit.as_deref(), "desktop-alerts")?;
    let notifier = executable(NOTIFIER)?;
    let client = Arc::new(Client::from_env("desktop-alerts")?);
    client.subscribe(&[Topic::Notifications, Topic::Resync])?;
    // What was due before this start is never shown.
    let mut sent: HashSet<u64> = read(&client)?
        .into_iter()
        .filter(|notice| notice.push.is_some())
        .map(|notice| notice.id)
        .collect();
    client.call("deliver_notifications", json!({}))?;
    let (jobs, queue) = mpsc::sync_channel(QUEUE);
    let reporter = client.clone();
    thread::Builder::new()
        .name("desktop-deliveries".into())
        .spawn(move || {
            if let Err(error) = deliveries(notifier, queue, reporter) {
                eprintln!("vendetta-desktop-alerts: {error:#}");
                std::process::exit(1);
            }
        })?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("desktop alerts", Duration::from_secs(120));
    let mut warned = false;
    let mut dirty = true;
    while heartbeat.running(&client)? {
        // Short, so the worker's SIGTERM ends it within a quarter second.
        if client.next_event(Duration::from_millis(250))?.is_some() {
            client.drain_events()?;
            dirty = true;
        }
        if !dirty {
            continue;
        }
        let notices = read(&client)?;
        dirty = false;
        let listed: HashSet<u64> = notices.iter().map(|notice| notice.id).collect();
        // Oldest first, each once.
        for notice in notices.into_iter().rev() {
            let Some(push) = notice.push else { continue };
            if !sent.insert(notice.id) {
                continue;
            }
            match jobs.try_send((notice.id, push)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    if !warned {
                        eprintln!(
                            "vendetta-desktop-alerts: too many alerts waiting; one was dropped (further drops are silent)"
                        );
                        warned = true;
                    }
                    let _ = client.call(
                        "notification_delivered",
                        json!({"id": notice.id, "delivered": false}),
                    );
                }
                Err(TrySendError::Disconnected(_)) => anyhow::bail!("Deliveries ended"),
            }
        }
        sent.retain(|id| listed.contains(id));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "desktop-alerts",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    fn push(expires_ms: i64) -> Push {
        Push {
            title: "Vendetta · Codex finished".into(),
            body: "a <b> & c".into(),
            expires_ms,
        }
    }

    #[test]
    fn settings_refuse_unknown_keys() {
        let parse = vendetta_ui_common::plugin::parse_plugin_table::<Settings>;
        assert!(parse("[plugins.desktop-alerts]\n", "desktop-alerts").is_ok());
        assert!(parse("[plugins.desktop-alerts]\nsound = true\n", "desktop-alerts").is_err());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_body_is_escaped_and_both_follow_the_end_of_options() {
        let mut process = Command::new("notify-send");
        arguments(&mut process, &push(0));
        let args: Vec<_> = process
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(
            args[2..],
            ["--", "Vendetta · Codex finished", "a &lt;b&gt; &amp; c"]
        );
    }

    #[test]
    fn an_expired_alert_is_never_shown_and_failures_are_bounded() {
        assert!(!deliver(Path::new("/nonexistent"), &push(now_ms() - 1)));
        let started = Instant::now();
        // From PATH: macOS has them in /usr/bin alone.
        assert!(!deliver(Path::new("false"), &push(now_ms() + 60_000)));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(deliver(Path::new("true"), &push(now_ms() + 60_000)));
    }

    #[test]
    fn a_hung_notifier_is_killed_at_its_deadline() {
        let started = Instant::now();
        let mut process = Command::new("sleep");
        process.arg("30");
        assert!(!run_child(
            &mut process,
            Instant::now() + Duration::from_millis(200)
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
