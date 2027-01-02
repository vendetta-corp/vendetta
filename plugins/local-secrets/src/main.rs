//! Vendetta's own sealed secrets, supervised by the worker or the coordinator:
//! serves `secrets-local` (docs/protocol.md, "Secrets") to its host alone.
//! Items live in a private file per vault, sealed under a key that
//! `systemd-creds` seals to this host and its TPM where there is one, else a private file.
//! Values travel only in a call's answer; nothing is logged.
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
#[cfg(test)]
use vendetta_local_secrets::vault;
use vendetta_local_secrets::{fault, key, provider};
use vendetta_plugin_rt::{control_socket, plugin_table};
use vendetta_protocol::{
    Event, MethodDeclaration, ServiceCall, ServiceDeclaration, Topic,
    secrets::{DESCRIBE, REVEAL, SAVE, SEARCH, STATUS, UPDATE, service_for},
};
use vendetta_protocol_rt::{Client, Heartbeat, QUIET, plugin_programs::Programs};

/// The scheme this provider serves: `local://VAULT/ITEM[/FIELD]`.
const SCHEME: &str = "local";
/// How long the host waits for each method.
const DEADLINE: Duration = Duration::from_secs(30);

/// Items sealed in files on this host, as `local://VAULT/ITEM`.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the host, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// Where the key comes from: `auto` seals it with `systemd-creds` to this
    /// host and its TPM where it has one and keeps it in a private file
    /// otherwise; `file` always keeps a private file.
    #[schemars(extend("default" = "auto"))]
    key: Option<KeySource>,
    /// The `systemd-creds` program: an absolute path or a name on `PATH`.
    /// Unset, `systemd-creds` on `PATH`. Changing it, or the plugin's command,
    /// asks for your confirmation again.
    #[serde(rename = "systemd_creds")]
    _systemd_creds: Option<String>,
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum KeySource {
    Auto,
    File,
}

/// `systemd-creds` as this was started with: the file may name another by now.
fn creds(settings: &Settings, programs: &Programs) -> key::Creds {
    if settings.key == Some(KeySource::File) {
        return key::Creds(None);
    }
    key::Creds(Some(PathBuf::from(
        programs.get("systemd_creds").unwrap_or("systemd-creds"),
    )))
}

fn declaration() -> ServiceDeclaration {
    let method = |name: &str| MethodDeclaration {
        name: name.into(),
        callers: Vec::new(),
        deadline_ms: Some(DEADLINE.as_millis() as u64),
        max_args: None,
        max_result: None,
        max_calls: Some(4),
        people: None,
        limits: Default::default(),
        remote: Vec::new(),
        fill: false,
        session_key: None,
        session_end: false,
    };
    ServiceDeclaration {
        name: service_for(SCHEME),
        methods: [STATUS, SEARCH, DESCRIBE, REVEAL, SAVE, UPDATE]
            .map(method)
            .to_vec(),
        events: Vec::new(),
    }
}

/// When the caller stops waiting, at most [`DEADLINE`] away.
fn deadline_of(deadline_ms: u64) -> Instant {
    let now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(now_ms)).min(DEADLINE)
}

fn answer(
    provider: &Mutex<provider::Provider>,
    taken: ServiceCall,
    stop: &AtomicBool,
) -> serde_json::Value {
    let call = taken.call;
    let deadline = deadline_of(taken.deadline_ms);
    let refuse = |error: fault::Fault| json!({"call": call, "error": error.to_string()});
    // Calls are quick, one at a time: the vault files change under one lock.
    let mut held = loop {
        match provider.try_lock() {
            Ok(held) => break held,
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
                thread::sleep(Duration::from_millis(10));
            }
        }
    };
    match held.handle(&taken.method, taken.args, &taken.caller, stop) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => refuse(error),
    }
}

fn serve(client: &Client, provider: &Mutex<provider::Provider>, call: u64, stop: &AtomicBool) {
    let Ok(taken) = client.call("service_take", json!({"call": call})) else {
        return;
    };
    let reply = match serde_json::from_value::<ServiceCall>(taken) {
        Ok(taken) => answer(provider, taken, stop),
        Err(_) => {
            json!({"call": call, "error": fault::Fault::failed("the call could not be read").to_string()})
        }
    };
    let _ = client.call("service_reply", reply);
}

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
    vendetta_protocol_rt::run_main("vendetta-local-secrets", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-local-secrets",
        env!("CARGO_PKG_VERSION"),
        "Vendetta's sealed local secrets; started by the worker or the coordinator",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "local-secrets")?;
    let settings = config.settings.unwrap_or_default();
    let programs = Programs::given()?;
    let root = vendetta_protocol_rt::state_directory().join("local-secrets");
    let provider = Arc::new(Mutex::new(provider::Provider::new(
        root,
        creds(&settings, &programs),
    )));
    let client = Arc::new(Client::connect(&control_socket()?, "local-secrets")?);
    let service = service_for(SCHEME);
    client.subscribe(&[Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [serde_json::to_value(declaration())?]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    let stops: Stops = Arc::default();
    let heartbeat = Heartbeat::new("Local secrets", Duration::from_secs(120));
    while heartbeat.running(&client)? {
        match client.next_event(QUIET)? {
            Some(Event::ServiceCall {
                call,
                service: named,
            }) if named == service => {
                let stop = Arc::new(AtomicBool::new(false));
                stops.lock().unwrap().insert(call, stop.clone());
                let (serving, provider, done) = (client.clone(), provider.clone(), stops.clone());
                let spawned = thread::Builder::new()
                    .name("local-secrets-call".into())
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
