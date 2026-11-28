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
//! The app's paired devices are the coordinator's: their file is copied to
//! every linked worker whenever it changes and when a worker links, so a
//! device paired once works directly on any worker.

use super::{Line, Own, serve::Coordinator};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime},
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
    std::fs::create_dir_all(state_home())?;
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

pub fn revoke(id: &str) -> Result<()> {
    app(&["revoke", id])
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
    let status = std::process::Command::new(program)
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

/// What the coordinator answers itself of a relayed plugin's calls: what is
/// the coordinator's, not the worker's it is relayed to.
fn answered(coordinator: &Coordinator, method: &str) -> Option<Result<Value>> {
    match method {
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
            params: json!({"plugin": format!("relay:{plugin}"), "protocol": vendetta_protocol::PROTOCOL}),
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
    // The plugin's own hello: the worker's helper answers it.
    vendetta_protocol::write_frame(&mut to_worker, &Frame::Request { id, method, params })?;
    let back = {
        let writer = writer.clone();
        thread::Builder::new()
            .name("coordinator relay back".into())
            .spawn(move || {
                while let Ok(Some(line)) = vendetta_link::read_line(&mut from_worker) {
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
        if let Ok(Frame::Request { id, method, .. }) = serde_json::from_slice::<Frame>(&line)
            && let Some(result) = answered(coordinator, &method)
        {
            let frame = Frame::response(id, result, "The answer is too large");
            let _ = vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame);
            continue;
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

/// The coordinator's app's paired devices, as its plugin keeps them.
fn devices_file() -> PathBuf {
    state_home().join("vendetta/notifications/app-devices.json")
}

/// The devices to copy: every paired device, its token's digest and push
/// tokens with it; never a pending pairing.
fn paired() -> Option<Value> {
    let bytes = std::fs::read(devices_file()).ok()?;
    let file: Value = serde_json::from_slice(&bytes).ok()?;
    Some(file.get("devices").cloned().unwrap_or_else(|| json!([])))
}

/// Copies the devices to each linked worker: at its link, and again on
/// every change. Runs for the coordinator's life.
pub fn copy_devices(coordinator: Arc<Coordinator>) -> Result<()> {
    let every = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    thread::Builder::new()
        .name("coordinator devices".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol::Heartbeat::new("Coordinator devices", Duration::from_secs(120));
            let mut stamp: Option<(SystemTime, u64)> = None;
            let mut current: Option<Value> = None;
            // What each link was sent last, by the link it was sent on.
            let mut sent: HashMap<String, (usize, Value)> = HashMap::new();
            loop {
                heartbeat.beat();
                let now = std::fs::metadata(devices_file())
                    .ok()
                    .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
                if now != stamp {
                    stamp = now;
                    current = paired();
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
                                devices: devices.clone(),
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
