//! The coordinator's plugins (docs/dev/coordinator-apps.md, "Relay"):
//! `[plugins.app|ntfy]` of `coordinator.toml`, supervised as a
//! worker supervises its own, with their state under the coordinator's
//! (`plugins/vendetta`), apart from any worker's on the same box.
//!
//! The app and ntfy plugins speak the worker's control protocol. Each of
//! their connections to the coordinator's control socket is relayed to one
//! linked worker, the Master's first: a channel of its link whose hello
//! names `relay:NAME`, which that worker serves as the plugin
//! `coordinator-NAME` with the plugin's rights, seeing the whole fleet. The
//! coordinator answers `list_workers` itself. When that worker's link ends,
//! so does the plugin's connection, and the plugin connects again, to the
//! next linked worker.
//!
//! The app's paired devices (docs/dev/coordinator-apps.md, "Devices"): the
//! Master's worker's own are adopted into the coordinator's app when it
//! tells them, so the owner's existing pairings carry over and are pushed
//! to; the coordinator's are merged into every linked worker's whenever
//! they change and when a worker links, so a device paired once works
//! directly on any worker. A merge never drops a device; only one revoked
//! with `vendetta coordinator revoke` goes, everywhere.

use super::{Line, Own, serve::Coordinator};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_protocol::{Frame, rpc::coordinator::ListWorkersReply};

/// Set for the coordinator's plugins: the app pushes even though it sees a
/// linked worker, since it is the one that pushes for the fleet.
pub const ENV: &str = "VENDETTA_COORDINATOR_PLUGIN";

/// `XDG_STATE_HOME` of the coordinator's plugins: their state is its `vendetta/`.
pub fn state_home() -> PathBuf {
    super::state_directory().join("plugins")
}

/// What every plugin of the coordinator's is started with.
pub fn env() -> Vec<(String, String)> {
    vec![
        (
            "XDG_STATE_HOME".into(),
            state_home().to_string_lossy().into_owned(),
        ),
        (ENV.into(), "1".into()),
    ]
}

/// The `[plugins]` tables of `coordinator.toml`, checked as a worker's are.
pub fn plugins(config: &super::Config) -> Result<vendetta_plugins::Plugins> {
    let mut plugins: vendetta_plugins::Plugins = toml::Value::Table(config.plugins.clone())
        .try_into()
        .context("[plugins]")?;
    vendetta_plugins::validate(&plugins, false)?;
    // A coordinator runs no harness, though a worker runs Vendetta's with no table.
    let off: vendetta_plugins::Plugin = toml::from_str("enabled = false")?;
    for harness in vendetta_plugins::harness_plugin_names(&plugins) {
        plugins.insert(harness, off.clone());
    }
    Ok(plugins)
}

/// Starts the coordinator's plugins on its control socket.
pub fn start(
    config: &super::Config,
    control: &std::path::Path,
    supervision: &vendetta_plugins::Supervision,
) -> Result<vendetta_plugins::Supervisor> {
    let plugins = plugins(config)?;
    let raw: toml::Table = [(
        "plugins".to_owned(),
        toml::Value::Table(config.plugins.clone()),
    )]
    .into_iter()
    .collect();
    // Their state directory, which a plugin writes into without making it.
    std::fs::create_dir_all(state_home().join("vendetta"))?;
    vendetta_plugins::Supervisor::start_with(
        &plugins,
        &raw,
        control,
        Some(&super::config_path()),
        supervision,
        Vec::new(),
        env(),
    )
}

/// `vendetta coordinator pair`: the coordinator's app's pairing code.
pub fn pair(json: bool) -> Result<()> {
    let mut words = vec!["pair"];
    if json {
        words.push("--json");
    }
    app(&words)
}

/// `vendetta coordinator devices` and `revoke ID`: the devices paired with
/// the coordinator's app, as `vendetta app` manages a worker's.
pub fn devices() -> Result<()> {
    app(&["devices"])
}

/// Revokes a device on the coordinator, and through it on every worker:
/// its token's digest joins the revoked list the workers are sent.
pub fn revoke(id: &str) -> Result<()> {
    let token = paired()
        .and_then(|devices| {
            devices
                .as_array()?
                .iter()
                .find(|device| device["id"].as_str() == Some(id))
                .and_then(|device| device["token_sha256"].as_str().map(str::to_owned))
        })
        .with_context(|| format!("No device {id} is paired with the coordinator's app"))?;
    // Revoked and dropped in one step under the app's device lock, which a
    // worker's report merges under too: it never hands the device back, nor
    // drops it between the two.
    let mut before = None;
    let merged = crate::app_devices::merge_into(
        &notifications(),
        &[],
        || {
            let old = revoked();
            let mut list = old.clone();
            if !list.contains(&token) {
                list.push(token);
            }
            // The oldest go first, once there are more than a fleet's devices can be.
            let excess = list.len().saturating_sub(MAX_REVOKED);
            list.drain(..excess);
            vendetta_protocol::write_private(&revoked_file(), &serde_json::to_vec_pretty(&list)?)?;
            before = Some(old);
            Ok(list)
        },
        crate::app_devices::Merge {
            add: false,
            ties: false,
        },
        None,
    );
    if let (Err(_), Some(before)) = (&merged, before) {
        vendetta_protocol::write_private(&revoked_file(), &serde_json::to_vec_pretty(&before)?)?;
    }
    merged?;
    println!("Revoked {id}");
    Ok(())
}

/// Revoked token digests kept at most.
const MAX_REVOKED: usize = 256;

/// The digests of devices revoked through the coordinator.
fn revoked_file() -> PathBuf {
    super::state_directory().join("app-devices-revoked.json")
}

fn revoked() -> Vec<String> {
    std::fs::read(revoked_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Runs the coordinator's app plugin's command `words` on its state.
fn app(words: &[&str]) -> Result<()> {
    let config = super::Config::load(&super::config_path())?;
    let plugins = plugins(&config)?;
    let mut argv = vendetta_plugins::pairing(&plugins, Some(&super::config_path()), false)
        .context("Turn the app on in coordinator.toml: [plugins.app]")?;
    // The pairing argv ends with its own command: the plugin's argv and config before it.
    argv.pop();
    let (program, arguments) = argv.split_first().context("An empty plugin command")?;
    let status = vendetta_instance::command(program)
        .args(arguments)
        .args(words)
        .envs(env())
        .env(vendetta_protocol::SOCKET_ENV, super::socket_path()?)
        .status()
        .with_context(|| format!("Run {program}"))?;
    ensure!(status.success(), "vendetta coordinator {} failed", words[0]);
    Ok(())
}

/// The linked worker a plugin's connection goes to: the Master's, as the
/// coordinator resolves it (`master.rs`), when linked; else the first
/// enrolled that is.
fn pick(coordinator: &Coordinator) -> Option<(String, Arc<super::link::Link>)> {
    let linked = |id: &str| {
        coordinator
            .router
            .link(id)
            .ok()
            .filter(|link| !link.closed())
    };
    let master = coordinator.master.resolve(&coordinator.registry);
    if let Some(master) = master
        && let Some(link) = linked(&master.id)
    {
        return Some((master.id, link));
    }
    let mut records = coordinator.registry.records();
    records.sort_by_key(|record| record.enrolled_ms);
    records
        .into_iter()
        .find_map(|record| Some((record.id.clone(), linked(&record.id)?)))
}

/// Whether relayed plugin `plugin` speaks for the owner's devices, as setting a worker's icon
/// needs: the app alone, which checks each device is the admin's.
fn speaks_for_devices(plugin: &str) -> bool {
    plugin == "app"
}

/// What the coordinator answers itself of a relayed plugin's calls: what is
/// the coordinator's, not the worker's it is relayed to.
fn answered(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    match method {
        "worker_set_icon" if !speaks_for_devices(plugin) => Some(Err(anyhow::anyhow!(
            "admin_only: only the admin's devices set a worker's icon, not the {plugin} plugin"
        ))),
        "worker_set_icon" => Some(
            serde_json::from_value::<vendetta_protocol::rpc::coordinator::WorkerSetIcon>(
                params.clone(),
            )
            .map_err(Into::into)
            .and_then(|set| coordinator.registry.set_icon(&set.id, set.icon))
            .map(|()| json!({})),
        ),
        "list_workers" => Some(
            serde_json::to_value(ListWorkersReply {
                workers: coordinator.registry.list(),
            })
            .map_err(Into::into),
        ),
        // The coordinator's app keeps its own `public_url`, not a worker's address.
        "app_address" => Some(Ok(json!({}))),
        _ => None,
    }
}

/// The hello of a channel relaying `plugin`: with every `{ secret }`
/// reference `coordinator.toml` names, which the worker confirms and reads.
fn relay_hello(coordinator: &Coordinator, plugin: &str) -> Value {
    json!({
        "plugin": format!("relay:{plugin}"),
        "protocol": vendetta_protocol::PROTOCOL,
        "references": coordinator.references,
    })
}

/// `secret_config` from the coordinator's plugin `plugin` that is not
/// relayed (a proxy, or another): asked of the worker its relayed plugins go
/// to, which reads only what `coordinator.toml`'s `[plugins.PLUGIN]` names.
pub fn secret_config(coordinator: &Coordinator, plugin: &str, params: Value) -> Result<Value> {
    let (worker, link) =
        pick(coordinator).context("coordinator_unreachable: no worker is linked; try again")?;
    let wait = params
        .get("wait_ms")
        .and_then(Value::as_u64)
        .unwrap_or(vendetta_protocol::secrets::DEFAULT_WAIT_MS)
        .min(vendetta_protocol::secrets::MAX_WAIT_MS);
    let channel = link.open_stream()?;
    channel.set_read_timeout(Some(Duration::from_millis(wait) + Duration::from_secs(15)))?;
    let mut to_worker = channel.try_clone()?;
    let mut from_worker = BufReader::new(channel.try_clone()?);
    let mut call = |id: u64, method: &str, params: Value| -> Result<Value> {
        vendetta_protocol::write_frame(
            &mut to_worker,
            &Frame::Request {
                id,
                method: method.into(),
                params,
            },
        )?;
        match vendetta_protocol::read_frame(&mut from_worker)? {
            Some(Frame::Response {
                error: None,
                result,
                ..
            }) => Ok(result.unwrap_or(Value::Null)),
            Some(Frame::Response {
                error: Some(error), ..
            }) => bail!("{error}"),
            other => bail!("coordinator_unreachable: worker {worker} answered {other:?}"),
        }
    };
    call(0, "hello", relay_hello(coordinator, plugin))?;
    let answer = call(1, vendetta_protocol::secrets::SECRET_CONFIG, params);
    let _ = channel.shutdown(std::net::Shutdown::Both);
    answer
}

/// Worker `caller` deleted conversations of its own (`{keys}`): the worker its
/// app is relayed to, which alone asks the app which chats are bound, deletes
/// them there (`delete_bound_chats`). Nothing when that worker is the caller,
/// whose own deletion asked already.
pub fn chats_deleted(coordinator: &Coordinator, caller: &str, params: &Value) -> Result<Value> {
    let Some((worker, link)) = pick(coordinator).filter(|(worker, _)| worker != caller) else {
        return Ok(json!({"topics": 0}));
    };
    let keys: Vec<String> = params["keys"]
        .as_array()
        .context("fleet_chats_deleted names keys")?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|key| vendetta_protocol::worker_key(caller, key))
        .collect();
    ensure!(keys.len() <= 256, "At most 256 conversations");
    let answer = link.lease()?.call(
        "delete_bound_chats",
        json!({"keys": keys}),
        Duration::from_secs(60),
    );
    answer.with_context(|| format!("worker {worker} deleting the app's chats"))
}

/// One connection of the coordinator's plugin `plugin`, relayed to a worker.
pub fn relay(stream: UnixStream, plugin: &str, coordinator: &Coordinator) -> Result<()> {
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let mut reader = BufReader::new(stream);
    let Some(Frame::Request { id, method, params }) = vendetta_protocol::read_frame(&mut reader)?
    else {
        bail!("A control connection starts with a request");
    };
    let refuse = |error: String| {
        let frame = Frame::response(id, Err(anyhow::anyhow!(error)), "");
        let _ = vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame);
    };
    if method != "hello" {
        refuse("hello must come first".into());
        return Ok(());
    }
    let Some((worker, link)) = pick(coordinator) else {
        refuse("coordinator_unreachable: no worker is linked; try again".into());
        return Ok(());
    };
    let channel = link.open_stream()?;
    channel.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut to_worker = channel.try_clone()?;
    let mut from_worker = BufReader::new(channel.try_clone()?);
    vendetta_protocol::write_frame(
        &mut to_worker,
        &Frame::Request {
            id: 0,
            method: "hello".into(),
            params: relay_hello(coordinator, plugin),
        },
    )?;
    match vendetta_protocol::read_frame(&mut from_worker)? {
        Some(Frame::Response { error: None, .. }) => {}
        other => {
            refuse(format!(
                "coordinator_unreachable: worker {worker} refused the relay: {other:?}"
            ));
            return Ok(());
        }
    }
    channel.set_read_timeout(None)?;
    // The plugin's own hello: the worker answers it.
    vendetta_protocol::write_frame(&mut to_worker, &Frame::Request { id, method, params })?;
    // The app's own `ui_call`s that flip a setting, with the key (and value,
    // when the call says it) read from the call here: the worker's
    // `shared_set` answer only approves them (`settings::edit::apply_flip`).
    // Likewise its Install on a fleet install: the entry is the one the
    // call's row names, and the worker's `install_confirm` only approves it.
    enum Expected {
        Flip((String, Option<bool>)),
        Install(u64),
    }
    let settings_calls: Arc<Mutex<HashMap<u64, Expected>>> = Arc::default();
    let back = {
        let writer = writer.clone();
        let settings_calls = settings_calls.clone();
        let installs = coordinator.installs.clone();
        vendetta_instance::Builder::new()
            .name("coordinator relay back".into())
            .spawn(move || {
                while let Ok(Some(mut line)) = vendetta_link::read_line(&mut from_worker) {
                    if let Ok(Frame::Response {
                        id,
                        result: Some(result),
                        ..
                    }) = serde_json::from_slice::<Frame>(&line)
                        && let Some(expected) = settings_calls.lock().unwrap().remove(&id)
                        && let Some(applied) = match &expected {
                            Expected::Flip(flip) => vendetta_base::settings::edit::apply_flip(
                                &super::config_path(),
                                flip,
                                &result,
                            ),
                            Expected::Install(entry) => confirm_install(&installs, *entry, &result),
                        }
                    {
                        if let Err(error) = &applied {
                            eprintln!("Coordinator: a shared setting from its app: {error:#}");
                        }
                        let frame = Frame::response(id, applied, "The answer is too large");
                        line = serde_json::to_vec(&frame).unwrap_or_default();
                    }
                    let mut writer = writer.lock().unwrap();
                    if writer
                        .write_all(&line)
                        .and_then(|()| writer.write_all(b"\n"))
                        .is_err()
                    {
                        break;
                    }
                }
                // The worker or its link went: the plugin connects again.
                let _ = writer.lock().unwrap().shutdown(std::net::Shutdown::Both);
            })?
    };
    while let Ok(Some(line)) = vendetta_link::read_line(&mut reader) {
        if let Ok(Frame::Request { id, method, params }) = serde_json::from_slice::<Frame>(&line)
            && let Some(result) = answered(coordinator, plugin, &method, &params)
        {
            let frame = Frame::response(id, result, "The answer is too large");
            let _ = vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame);
            continue;
        }
        if plugin == "app"
            && let Ok(Frame::Request { id, method, params }) =
                serde_json::from_slice::<Frame>(&line)
        {
            let mut calls = settings_calls.lock().unwrap();
            // An id used again is the new call's alone.
            calls.remove(&id);
            let expected = (method == "ui_call")
                .then(|| {
                    vendetta_base::settings::edit::expected_flip(&params)
                        .map(Expected::Flip)
                        .or_else(|| {
                            vendetta_base::settings::edit::expected_install(&params)
                                .map(Expected::Install)
                        })
                })
                .flatten();
            if let Some(expected) = expected {
                // A call the worker never answers is forgotten once many follow it.
                if calls.len() >= 256 {
                    calls.clear();
                }
                calls.insert(id, expected);
            }
        }
        if to_worker
            .write_all(&line)
            .and_then(|()| to_worker.write_all(b"\n"))
            .is_err()
        {
            break;
        }
    }
    let _ = channel.shutdown(std::net::Shutdown::Both);
    let _ = back.join();
    Ok(())
}

/// Records the owner's confirmation of fleet install `entry` once the relay
/// worker's `answer` approves it (`{install_confirm: ...}`), and pins its
/// source and commit in the shared layer; `None` when `answer` is none.
fn confirm_install(
    installs: &super::installs::Installs,
    entry: u64,
    answer: &Value,
) -> Option<Result<Value>> {
    answer.get(vendetta_base::settings::edit::INSTALL_CONFIRM)?;
    Some((|| {
        let (plugin, source, commit) = installs.confirm(entry, answer)?;
        super::installs::pin(&super::config_path(), &plugin, &source, &commit)
    })())
}

/// Where the coordinator's app keeps its paired devices and web push key.
/// Takes a linked worker's app's read markers into the fleet's, beside the
/// app's chats, the newest of each kept: the app reads its chats up to them.
pub(crate) fn take_reads(given: &vendetta_protocol::app_reads::Reads) -> Result<()> {
    use vendetta_protocol::app_reads::{FLEET, merge, read, write};
    // One worker's link at a time: each merges into what the last wrote.
    vendetta_instance::instance_local! {
        static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    }
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let directory = notifications();
    vendetta_protocol::private_state_directory(&directory)?;
    let path = directory.join(FLEET);
    let mut reads = read(&path);
    if merge(&mut reads, given) {
        write(&path, &reads)?;
    }
    Ok(())
}

fn notifications() -> PathBuf {
    state_home().join("vendetta/notifications")
}

/// The devices to copy: every paired device, its token's digest and push
/// tokens with it; never a pending pairing.
fn paired() -> Option<Value> {
    crate::app_devices::paired_in(&notifications()).map(Value::Array)
}

vendetta_instance::instance_local! {
    /// Set once the coordinator's plugins started: its app's web push key is
    /// its own from then on.
    static STARTED: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    /// Set once the Master's worker told its devices.
    static ADOPTED: AtomicBool = AtomicBool::new(false);
}

/// Waits, before the plugins start, for the Master's worker's devices,
/// so the app starts with them and with the key their subscriptions are
/// bound to; never longer than `within`.
pub(crate) fn wait_adopted(within: Duration) {
    let deadline = std::time::Instant::now() + within;
    while !ADOPTED.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    STARTED.store(true, Ordering::Release);
}

/// A linked worker's own devices, adopted into the coordinator's app: all of
/// an owner's workers' devices are the owner's. A newer sighting of a device
/// the coordinator knows replaces its copy, push tokens with it. Each
/// browser subscription keeps the key it was made with, the worker's; the
/// Master's worker's key becomes the app's while the app has not started
/// and holds no browser subscription of its own, as on a first start. A
/// subscription made with another key is pushed by the worker that holds it
/// (`web_push.rs` `signs`).
pub fn adopt(
    coordinator: &Coordinator,
    worker: &str,
    devices: &[Value],
    web_push: Option<&Value>,
) -> Result<()> {
    use crate::app_devices::{Merge, WEB_PUSH_KEY, keyed, merge_into, public_key};
    let master = coordinator
        .master
        .resolve(&coordinator.registry)
        .is_some_and(|master| master.id == worker);
    let directory = notifications();
    let theirs = web_push.and_then(public_key);
    let devices = keyed(devices, theirs.as_deref());
    let added = merge_into(
        &directory,
        &devices,
        || Ok(revoked()),
        Merge {
            add: true,
            ties: true,
        },
        None,
    )?;
    if added {
        eprintln!("Coordinator: the app's devices took a linked worker's own");
    }
    let path = directory.join(WEB_PUSH_KEY);
    let ours = || {
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|file| public_key(&file))
    };
    if master
        && !STARTED.load(Ordering::Acquire)
        && let (Some(file), Some(theirs)) = (web_push, &theirs)
    {
        // Taken only while no browser is subscribed to the app's own key.
        let current = ours();
        let bound = paired().is_some_and(|devices| {
            devices.as_array().is_some_and(|list| {
                list.iter().any(|device| {
                    device["web_push"]["key"].as_str().is_some()
                        && device["web_push"]["key"].as_str() == current.as_deref()
                })
            })
        });
        if current.as_ref() != Some(theirs) && !bound {
            vendetta_protocol::write_private(&path, &serde_json::to_vec(file)?)?;
            eprintln!("Coordinator: the app's web push key is the Master's worker's");
        }
    }
    if let (Some(theirs), Some(ours)) = (&theirs, ours())
        && *theirs != ours
        && devices.iter().any(|device| device["web_push"].is_object())
    {
        eprintln!(
            "Coordinator: browsers subscribed on worker {worker} use its own web push key, not the app's: it pushes to them itself"
        );
    }
    if master {
        ADOPTED.store(true, Ordering::Release);
    }
    Ok(())
}

/// What a worker is told of the devices: the coordinator's, the revoked
/// digests, and its app's public web push key.
type Told = (Value, Vec<String>, Option<String>);

/// Copies the devices to each linked worker: at its link, and again on
/// every change. Runs for the coordinator's life.
pub(crate) fn copy_devices(coordinator: Arc<Coordinator>) -> Result<()> {
    let every = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    vendetta_instance::Builder::new()
        .name("coordinator devices".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol::Heartbeat::new("Coordinator devices", Duration::from_secs(120));
            let mut stamp = None;
            let mut current: Option<Told> = None;
            // What each link was sent last, by the link it was sent on.
            let mut sent: HashMap<String, (usize, Told)> = HashMap::new();
            loop {
                heartbeat.beat();
                let file = |path: PathBuf| {
                    std::fs::metadata(path)
                        .ok()
                        .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
                };
                let key = notifications().join(crate::app_devices::WEB_PUSH_KEY);
                let now = (
                    crate::app_devices::stamp(&notifications()),
                    file(revoked_file()),
                    file(key.clone()),
                );
                if Some(now) != stamp {
                    stamp = Some(now);
                    let public = std::fs::read(&key)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                        .and_then(|file| crate::app_devices::public_key(&file));
                    current = paired().map(|devices| (devices, revoked(), public));
                }
                if let Some(devices) = &current {
                    for (id, _, link) in coordinator.router.all() {
                        let key = Arc::as_ptr(&link) as usize;
                        if sent
                            .get(&id)
                            .is_some_and(|(at, value)| *at == key && value == devices)
                        {
                            continue;
                        }
                        if link
                            .send(&Line::Other(Own::Devices {
                                devices: devices.0.clone(),
                                revoked: devices.1.clone(),
                                web_push_key: devices.2.clone(),
                            }))
                            .is_ok()
                        {
                            sent.insert(id, (key, devices.clone()));
                        }
                    }
                }
                thread::sleep(every);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_app_speaks_for_the_admins_devices() {
        assert!(super::speaks_for_devices("app"));
        for plugin in ["ntfy", "telegram", "discord", "webhooks"] {
            assert!(!super::speaks_for_devices(plugin), "{plugin}");
        }
    }
}
