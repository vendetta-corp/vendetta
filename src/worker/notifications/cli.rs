//! CLI subcommands for `vendetta notify`: start, stop, status, test,
//! memory diagnostics, and running the resident worker.

use super::{TEST_WAIT, run, validate};
use anyhow::{Context, Result, bail, ensure};
use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command as Process, Stdio},
    thread,
    time::{Duration, Instant},
};
use vendetta_base::config::Config;
use vendetta_base::files::replaced_binary;
use vendetta_base::worker_state::{Paths, WorkerState, stop};
use vendetta_protocol_rt::programs::RESTART_WORKER;
#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Start one detached worker for this state directory.
    Start,
    /// Request a clean stop, without signalling a PID.
    Stop,
    /// Show whether the notification worker holds its process lock.
    Status,
    /// Run in the foreground (for a service manager).
    Run {
        #[arg(long, hide = true)]
        startup_id: Option<String>,
    },
    /// Send a test alert through every plugin that delivers alerts;
    /// fail if any of them fails.
    Test,
    /// What holds the running worker's heap: glibc's counts, then the code
    /// that allocated what is live, sampled, largest first.
    Memory {
        /// How many places to list.
        #[arg(long, default_value_t = 15)]
        top: usize,
        /// Print the worker's answer as JSON, its frames unnamed.
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn command(
    config: Option<PathBuf>,
    socket: Option<PathBuf>,
    command: Command,
) -> Result<()> {
    let paths = Paths::new()?;
    match command {
        Command::Stop => stop(&paths),
        Command::Status => status(&paths),
        Command::Start => {
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            start(&paths, config, socket)
        }
        Command::Memory { top, json } => memory(top, json),
        Command::Run { startup_id } => {
            vendetta_protocol_rt::keep_state_private()?;
            crate::worker::heap::start();
            vendetta_protocol_rt::exit_on_panic();
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            run(&paths, vendetta_base::config::path(config)?, startup_id)
        }
        Command::Test => {
            let config = Config::load(config)?;
            let settings = &config.notifications;
            validate(settings)?;
            let mut failed = Vec::new();
            // The HUD's alerts, and every plugin's that delivers them, come from the worker.
            let tested = vendetta_protocol_rt::worker("notify-test")?.call_timeout(
                "test_notification",
                serde_json::json!({}),
                TEST_WAIT + Duration::from_secs(5),
            )?;
            let deliveries = tested["deliveries"].as_array().cloned().unwrap_or_default();
            for delivery in &deliveries {
                let plugin = delivery["plugin"].as_str().unwrap_or("plugin");
                if delivery["delivered"].as_bool() != Some(true) {
                    failed.push(plugin.to_owned());
                }
            }
            // An enabled plugin that delivers alerts but is not running fails too.
            for (name, plugin) in vendetta_plugins::enabled_plugins(&config.plugins) {
                if plugin.manifest(name).delivers_alerts
                    && !deliveries
                        .iter()
                        .any(|delivery| delivery["plugin"] == **name)
                {
                    failed.push(format!("{name} (not running)"));
                }
            }
            ensure!(
                failed.is_empty(),
                "Notification test failed for {}; check its connectivity and credentials (delivery after an uncertain response is not exactly-once)",
                failed.join(", ")
            );
            if deliveries.is_empty() {
                let enable: Vec<String> = vendetta_plugins::shipped_alert_plugins()
                    .map(|name| format!("`vendetta plugin enable {name}`"))
                    .collect();
                println!(
                    "Test alert sent, but no plugin reported delivering it. The HUD, or a plugin that only listens for alerts, may still show it. For alerts on your phone or desktop, {}.",
                    enable.join(" or ")
                );
                return Ok(());
            }
            let through: Vec<&str> = deliveries
                .iter()
                .filter_map(|delivery| delivery["plugin"].as_str())
                .collect();
            println!("Test alert delivered through {}", through.join(", "));
            Ok(())
        }
    }
}

/// Prints `worker_memory`: each place with its frames named by `addr2line`
/// from the binaries' symbols, the allocator's own frames left out.
fn memory(top: usize, json: bool) -> Result<()> {
    let report: vendetta_protocol::rpc::control::Report =
        vendetta_protocol_rt::worker("notify-memory")?
            .request(&vendetta_protocol::rpc::control::WorkerMemory { top: Some(top) })?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    println!(
        "heap: {:.1} MB in use, {:.1} MB free inside it, {:.1} MB in mappings of their own",
        mb(report.in_use),
        mb(report.free),
        mb(report.mapped)
    );
    if !report.sampling {
        println!("This worker does not sample its heap.");
        return Ok(());
    }
    let sampled: u64 = report.sites.iter().map(|site| site.bytes).sum();
    println!(
        "top {} places, {:.1} MB of the sampled heap:",
        report.sites.len(),
        mb(sampled)
    );
    let names = name_frames(&report.sites);
    for site in &report.sites {
        println!("\n{:7.1} MB  {} samples", mb(site.bytes), site.samples);
        let names: Vec<&str> = site
            .frames
            .iter()
            .map(|frame| names.get(frame).map_or(frame.as_str(), String::as_str))
            .filter(|name| !name.contains("vendetta::worker::heap"))
            .collect();
        // What was allocated, then the Vendetta code that asked for it.
        if let Some(first) = names.first() {
            println!("    {}", shorten(first));
        }
        for name in names.iter().skip(1).filter(|name| ours(name)).take(6) {
            println!("    {}", shorten(name));
        }
    }
    Ok(())
}

/// Whether a frame is Vendetta's own code, not a library's or the standard one.
fn ours(name: &str) -> bool {
    let path = name.trim_start_matches('<');
    path.starts_with("vendetta")
}

/// A frame's name cut to one line.
fn shorten(name: &str) -> String {
    const WIDTH: usize = 160;
    if name.chars().count() <= WIDTH {
        return name.to_owned();
    }
    let cut: String = name.chars().take(WIDTH).collect();
    format!("{cut}…")
}

/// `PATH+0xADDRESS` to its function's name, each file's frames in one `addr2line`.
fn name_frames(
    sites: &[vendetta_protocol::rpc::control::Site],
) -> std::collections::HashMap<String, String> {
    let mut by_file: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for frame in sites.iter().flat_map(|site| &site.frames) {
        if let Some((path, address)) = frame.rsplit_once('+') {
            by_file.entry(path).or_default().push(address);
        }
    }
    let mut names = std::collections::HashMap::new();
    for (path, mut addresses) in by_file {
        addresses.sort_unstable();
        addresses.dedup();
        let Ok(out) = std::process::Command::new("addr2line")
            .args(["-f", "-C", "-e", path])
            .args(&addresses)
            .stderr(std::process::Stdio::null())
            .output()
        else {
            break;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().collect();
        for (address, pair) in addresses.iter().zip(lines.chunks(2)) {
            if pair[0] != "??" {
                names.insert(format!("{path}+{address}"), pair[0].to_owned());
            }
        }
    }
    names
}

/// The worker serves the chooser and plugins even with no alert backend.
pub(super) fn ensure_worker_enabled(config: &Config) -> Result<()> {
    validate(&config.notifications)
}

/// Starts `notify run` detached, with the `--config` and `--socket` it was
/// given, so a restart from its command line starts the same worker.
fn start(paths: &Paths, config: Option<PathBuf>, socket: Option<PathBuf>) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.worker_lock()?.is_none() {
        println!(
            "Notification worker is already running; stop it before changing its configuration"
        );
        return Ok(());
    }
    let id = vendetta_protocol_rt::process::uuid()?;
    paths.open("worker.log", true)?.set_len(0)?;
    // Appended to, so it can be trimmed under the worker.
    let log = std::fs::OpenOptions::new()
        .append(true)
        .open(paths.dir.join("worker.log"))?;
    let mut process = Process::new(std::env::current_exe()?);
    if let Some(socket) = socket {
        process.arg("--socket").arg(socket);
    }
    if let Some(config) = config {
        process.arg("--config").arg(config);
    }
    let mut child = process
        .args(["notify", "run", "--startup-id", &id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .context("Start notification worker")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait()?.is_some() {
            bail!(
                "Notification worker failed to start; inspect {}",
                paths.dir.join("worker.log").display()
            );
        }
        if paths
            .load::<WorkerState>("status.json")
            .ok()
            .flatten()
            .is_some_and(|state| state.id == id && state.pid == child.id() && state.ready)
        {
            println!("Notification worker started (PID {})", child.id());
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "Notification worker did not become ready within 10 seconds; inspect {}",
                paths.dir.join("worker.log").display()
            );
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn status(paths: &Paths) -> Result<()> {
    if paths.lock("worker.lock")?.is_some() {
        println!("Notification worker is stopped");
    } else if let Some(state) = paths.load::<WorkerState>("status.json")? {
        println!(
            "Notification worker {} (PID {}; plugins: {})",
            if state.ready { "running" } else { "starting" },
            state.pid,
            if state.plugins.is_empty() {
                "off".to_owned()
            } else {
                state
                    .plugins
                    .iter()
                    .map(|(name, health)| format!("{name}={health}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        if let Some(installed) = replaced_binary(state.pid) {
            println!(
                "It runs a vendetta that an install has since replaced at {}: restart it to \
                 run the installed one ({RESTART_WORKER}{})",
                installed.display(),
                // launchd starts a stopped one again by itself.
                if cfg!(target_os = "macos") {
                    ""
                } else {
                    ", or vendetta notify stop, then start"
                }
            );
        }
        let stale = vendetta_people::people::sandboxes::attach::stale_panes();
        if !stale.is_empty() {
            let pids: Vec<String> = stale.iter().map(|(pid, _)| pid.to_string()).collect();
            println!(
                "{} sandbox attach pane{} (PID {}) run{} a vendetta an install has since \
                 replaced, from a build that cannot run the installed one in place: close \
                 each pane and open its sandbox again",
                stale.len(),
                if stale.len() == 1 { "" } else { "s" },
                pids.join(", "),
                if stale.len() == 1 { "s" } else { "" },
            );
        }
        if state.plugins.values().any(|health| health == "unavailable") {
            println!(
                "A plugin that stays unavailable logs why: see {}{}",
                paths.dir.join("worker.log").display(),
                if cfg!(target_os = "macos") {
                    ""
                } else {
                    ", or under a service manager its journal"
                }
            );
        }
    } else {
        println!("Notification worker starting (process lock held)");
    }
    Ok(())
}
