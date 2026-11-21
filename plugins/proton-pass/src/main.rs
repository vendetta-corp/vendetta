//! Proton Pass for Vendetta's secrets, supervised by the worker: serves
//! `secrets-pass` (docs/protocol.md, "Secrets") to the worker alone, over
//! `pass-cli` signed in with the plugin's own token from the GNOME keyring.
//! Values travel only in a call's answer, through pipes, never argv; nothing
//! pass-cli prints is logged or passed on.
mod fault;
mod pass;
mod run;
mod session;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use vendetta_protocol::{
    CallerKind, Client, Event, Heartbeat, MethodDeclaration, ServiceCall, ServiceDeclaration,
    Topic,
    secrets::{DESCRIBE, ErrorCode, REVEAL, SAVE, SEARCH, STATUS, service_for},
};
use vendetta_ui_common::plugin::{control_socket, load_config, terminating, watch_termination};

/// How long the worker waits for each method, and the longest a call is worked on.
const DEADLINE: Duration = Duration::from_secs(60);
/// A save's values, JSON-escaped at worst, with room.
const SAVE_ARGS: usize = 1024 * 1024;
const LOCK_POLL: Duration = Duration::from_millis(20);

#[derive(Parser)]
#[command(
    name = "vendetta-proton-pass",
    version,
    about = "Proton Pass for Vendetta's secrets; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.proton-pass]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// pass-cli: a path, `~/` for your home, or a name on PATH; default
    /// `pass-cli` on PATH, else `~/.local/bin/pass-cli`.
    pass_cli: Option<String>,
    /// The attributes the plugin's token is stored under in the GNOME
    /// keyring, as `secret-tool store` took them.
    keyring: Option<BTreeMap<String, String>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "proton-pass")]
    proton_pass: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn default_keyring() -> Vec<(String, String)> {
    vec![
        ("application".into(), "vendetta".into()),
        ("credential".into(), "proton-pass".into()),
    ]
}

fn keyring(table: Option<BTreeMap<String, String>>) -> Result<Vec<(String, String)>> {
    let Some(table) = table else {
        return Ok(default_keyring());
    };
    ensure!(
        (1..=8).contains(&table.len()),
        "plugins.proton-pass.keyring names one to eight attributes"
    );
    let plain =
        |text: &str| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control);
    ensure!(
        table
            .iter()
            .all(|(name, value)| plain(name) && plain(value)),
        "plugins.proton-pass.keyring's attributes are plain text"
    );
    Ok(table.into_iter().collect())
}

fn on_path(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Where pass-cli is: `configured` (a path, `~/…`, or a name on PATH), else
/// `pass-cli` on PATH, else `~/.local/bin/pass-cli`.
fn pass_cli(
    configured: Option<&str>,
    home: Option<&Path>,
    path: Option<&std::ffi::OsStr>,
) -> Result<PathBuf> {
    let home_path =
        |rest: &str| -> Result<PathBuf> { Ok(home.context("HOME is not set")?.join(rest)) };
    match configured {
        Some(text) => {
            ensure!(
                !text.is_empty() && !text.contains('\0'),
                "plugins.proton-pass.pass_cli is empty"
            );
            if let Some(rest) = text.strip_prefix("~/") {
                home_path(rest)
            } else if text.contains('/') {
                ensure!(
                    Path::new(text).is_absolute(),
                    "plugins.proton-pass.pass_cli is an absolute path, ~/…, or a name on PATH"
                );
                Ok(PathBuf::from(text))
            } else {
                Ok(on_path(text, path).unwrap_or_else(|| PathBuf::from(text)))
            }
        }
        None => match on_path("pass-cli", path) {
            Some(found) => Ok(found),
            None => home_path(".local/bin/pass-cli"),
        },
    }
}

fn build(settings: Settings) -> Result<pass::Provider> {
    let keyring = keyring(settings.keyring)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let program = pass_cli(
        settings.pass_cli.as_deref(),
        home.as_deref(),
        std::env::var_os("PATH").as_deref(),
    )?;
    let root = vendetta_protocol::state_directory().join("proton-pass");
    let session = session::Session::new(root, session::Tools::new(program), keyring);
    Ok(pass::Provider::new(session))
}

/// The service: every method the worker's alone.
fn declaration() -> ServiceDeclaration {
    let method = |name: &str| MethodDeclaration {
        name: name.into(),
        callers: Vec::new(),
        deadline_ms: Some(DEADLINE.as_millis() as u64),
        max_args: (name == SAVE).then_some(SAVE_ARGS),
        max_result: None,
        max_calls: Some(4),
        people: None,
        limits: Default::default(),
    };
    ServiceDeclaration {
        name: service_for(pass::SCHEME),
        methods: [STATUS, SEARCH, DESCRIBE, REVEAL, SAVE]
            .map(method)
            .to_vec(),
        events: Vec::new(),
    }
}

/// When the caller stops waiting, as an instant, at most [`DEADLINE`] away.
fn deadline_of(deadline_ms: u64) -> Instant {
    let now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(now_ms)).min(DEADLINE)
}

/// Runs one call, as the provider is free, and answers it once.
fn answer(
    provider: &Mutex<pass::Provider>,
    taken: ServiceCall,
    stop: &AtomicBool,
) -> serde_json::Value {
    let call = taken.call;
    let deadline = deadline_of(taken.deadline_ms);
    let refuse = |error: fault::Fault| json!({"call": call, "error": error.to_string()});
    if taken.caller.kind != CallerKind::Worker {
        return refuse(fault::Fault::new(
            ErrorCode::Denied,
            "only the worker calls this provider",
        ));
    }
    // One pass-cli at a time in the session, as pass-cli-agent's lock keeps it.
    let mut held = loop {
        match provider.try_lock() {
            Ok(held) => break held,
            // Unreachable while a panic ends the plugin; answered all the same.
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return refuse(fault::Fault::failed("the provider is unavailable"));
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                if stop.load(Ordering::Acquire) {
                    return refuse(fault::STOPPED);
                }
                if Instant::now() >= deadline {
                    return refuse(fault::TIMED_OUT);
                }
                thread::sleep(LOCK_POLL);
            }
        }
    };
    match held.handle(&taken.method, taken.args, deadline, stop) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => refuse(error),
    }
}

/// A call that was taken answers, whatever happens to it: an error is
/// `secrets_failed`, never silence. (A panic ends the plugin, and the worker
/// answers its calls `service_gone`.)
fn serve(client: &Client, provider: &Mutex<pass::Provider>, call: u64, stop: &AtomicBool) {
    let Ok(taken) = client.call("service_take", json!({"call": call})) else {
        // Cancelled before it was read, or another's: nothing to answer.
        return;
    };
    let reply = match serde_json::from_value::<ServiceCall>(taken) {
        Ok(taken) => answer(provider, taken, stop),
        Err(_) => unread(call),
    };
    // A late or lost answer is the caller's to report; it is never sent again.
    let _ = client.call("service_reply", reply);
}

fn unread(call: u64) -> serde_json::Value {
    json!({"call": call, "error": fault::Fault::failed("the call could not be read").to_string()})
}

/// Answers a call no thread could be started for.
fn refuse_busy(client: &Client, call: u64) {
    if client.call("service_take", json!({"call": call})).is_ok() {
        let busy = fault::Fault::failed("the provider is busy");
        let _ = client.call(
            "service_reply",
            json!({"call": call, "error": busy.to_string()}),
        );
    }
}

type Stops = Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>;

fn main() {
    if let Err(error) = run() {
        eprintln!("vendetta-proton-pass: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let provider = Arc::new(Mutex::new(build(config.plugins.proton_pass)?));
    let client = Arc::new(Client::connect(&control_socket()?, "proton-pass")?);
    let service = service_for(pass::SCHEME);
    // Subscribed before declaring, so no call is missed.
    client.subscribe(&[Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [serde_json::to_value(declaration())?]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    let stops: Stops = Arc::default();
    let heartbeat = Heartbeat::new("Proton Pass", Duration::from_secs(120));
    while !terminating() {
        heartbeat.beat();
        ensure!(!client.closed(), "Control connection closed");
        // Short, so the worker's SIGTERM ends it within a quarter second.
        match client.next_event(Duration::from_millis(250))? {
            Some(Event::ServiceCall {
                call,
                service: named,
            }) if named == service => {
                let stop = Arc::new(AtomicBool::new(false));
                stops.lock().unwrap().insert(call, stop.clone());
                let (serving, provider, done) = (client.clone(), provider.clone(), stops.clone());
                let spawned = thread::Builder::new()
                    .name("proton-pass-call".into())
                    .spawn(move || {
                        serve(&serving, &provider, call, &stop);
                        done.lock().unwrap().remove(&call);
                    });
                if spawned.is_err() {
                    stops.lock().unwrap().remove(&call);
                    refuse_busy(&client, call);
                }
            }
            Some(Event::ServiceCancelled { call }) => {
                if let Some(stop) = stops.lock().unwrap().get(&call) {
                    stop.store(true, Ordering::Release);
                }
            }
            _ => {}
        }
    }
    for stop in stops.lock().unwrap().values() {
        stop.store(true, Ordering::Release);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
