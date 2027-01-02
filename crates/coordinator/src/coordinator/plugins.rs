//! The coordinator's plugins (docs/dev/coordinator-apps.md, "Calls"):
//! `[app]` and `[plugins.ntfy]` of `coordinator.toml`, supervised as a
//! worker supervises its own, with their state under the coordinator's
//! (`plugins/vendetta`), apart from any worker's on the same box.
//!
//! The coordinator answers the app's control connections itself (`app.rs`).
//! What it has no answer for goes to one linked worker, the Master's first: a
//! channel of its link whose hello names `relay:NAME`, which that worker serves
//! as the plugin `coordinator-NAME` with the plugin's rights, seeing the whole
//! fleet. All of the app's connections use the same one. When its link ends, so
//! do they, never the app: it connects again (`vendetta_protocol_rt::Kept`), and
//! the next linked worker takes the rest. One that hangs is passed over. Once the
//! Master's worker is linked again they end too, together and with nothing under
//! way ([`UnderWay`]), and it takes the rest again.
//!
//! That worker names its own agents by plain keys. Its id is put on each here
//! (`vendetta_protocol::computers`) and taken off on the way in, so the app has
//! one name for an agent whichever worker answers.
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
    time::{Duration, Instant},
};
use vendetta_base::conduit::Conduit;
use vendetta_protocol::rpc::deletions::{BoundChatsDeleted, DeletedConversation};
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

/// What the coordinator runs: `[app]` and its `[plugins]` tables, checked as a
/// worker's are.
pub fn plugins(config: &super::Config) -> Result<vendetta_plugins::Plugins> {
    let mut plugins: vendetta_plugins::Plugins = toml::Value::Table(config.tables())
        .try_into()
        .context("[plugins]")?;
    vendetta_plugins::validate(&plugins, false)?;
    vendetta_plugins::with_defaults(&mut plugins);
    // A coordinator runs no harness, though a worker runs Vendetta's with no table.
    let off: vendetta_plugins::Plugin = toml::from_str("enabled = false")?;
    for harness in vendetta_plugins::harness_plugin_names(&plugins) {
        plugins.insert(harness, off.clone());
    }
    Ok(plugins)
}

/// The group plugin `name` starts with.
fn group_of(name: &str) -> Group {
    if name == vendetta_plugins::APP {
        Group::App
    } else if super::plugin_secrets::is_provider(name) || name == "tools" {
        Group::Standalone
    } else {
        Group::Linked
    }
}

/// Which of the coordinator's plugins start together.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Those that start with the coordinator: its password managers, which it
    /// answers itself, and `tools`.
    Standalone,
    /// The app, which needs no worker: at the start, after [`wait_adopted`].
    App,
    /// The others, the proxies included: once a worker links.
    Linked,
}

/// Starts one group of the coordinator's plugins on its control socket.
pub fn start(
    config: &super::Config,
    control: &std::path::Path,
    supervision: &vendetta_plugins::Supervision,
    group: Group,
) -> Result<vendetta_plugins::Supervisor> {
    let mut plugins = plugins(config)?;
    let off: vendetta_plugins::Plugin = toml::from_str("enabled = false")?;
    for name in plugins.keys().cloned().collect::<Vec<_>>() {
        if group_of(&name) != group {
            plugins.insert(name, off.clone());
        }
    }
    let raw: toml::Table = [("plugins".to_owned(), toml::Value::Table(config.tables()))]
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
            vendetta_protocol_rt::write_private(
                &revoked_file(),
                &serde_json::to_vec_pretty(&list)?,
            )?;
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
        vendetta_protocol_rt::write_private(&revoked_file(), &serde_json::to_vec_pretty(&before)?)?;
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
        .context("Turn the app on in coordinator.toml: [app]")?;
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
/// coordinator resolves it (`master.rs`), when linked; then the others in the
/// order they enrolled. One that needs its update comes after those, as it
/// reaches none of the others for the plugin, and one that hangs comes last.
pub(super) fn linked(coordinator: &Coordinator) -> Vec<(String, Arc<super::link::Link>)> {
    let linked = |id: &str| coordinator.router.linked(id).filter(|link| !link.closed());
    let master = coordinator.master.resolve(&coordinator.registry);
    let mut records = coordinator.registry.records();
    records.sort_by_key(|record| record.enrolled_ms);
    let others = records
        .into_iter()
        .filter(|record| record.provisioned_by.is_none())
        .map(|record| record.id);
    let master = master.map(|master| master.id);
    let mut workers: Vec<(String, Arc<super::link::Link>)> = Vec::new();
    for id in master.into_iter().chain(others) {
        if !workers.iter().any(|(listed, _)| *listed == id)
            && let Some(link) = linked(&id)
        {
            workers.push((id, link));
        }
    }
    workers.sort_by_key(|(id, link)| (link.hangs(), coordinator.registry.current(id).is_err()));
    workers
}

pub(super) fn pick(coordinator: &Coordinator) -> Option<(String, Arc<super::link::Link>)> {
    linked(coordinator).into_iter().next()
}

/// A worker's answer to a relayed connection's hello.
enum Hello {
    /// Its end, and what it sends.
    Taken(UnixStream, BufReader<UnixStream>),
    Refused(String),
}

/// How long a worker has to answer that hello. `VENDETTA_TEST_RELAY_HELLO_MS` in a test.
fn relay_hello_time() -> Duration {
    vendetta_protocol::deadline("RELAY_HELLO", Duration::from_secs(5))
}

/// Opens a channel to a worker for `plugin`, which says `hello` there; an error
/// is its link's, or its silence.
fn relayed(
    coordinator: &Coordinator,
    plugin: &str,
    hello: &Value,
    link: &Arc<super::link::Link>,
) -> Result<Hello> {
    let mut channel = link.open_stream()?;
    let (began, whole) = (Instant::now(), relay_hello_time());
    channel.set_read_timeout(Some(whole))?;
    let mut from_worker = BufReader::new(channel.try_clone()?);
    for hello in [relay_hello(coordinator, plugin, false), hello.clone()] {
        let sent = Frame::Request {
            id: 0,
            method: "hello".into(),
            params: hello,
        };
        vendetta_protocol::write_frame(&mut channel, &sent)?;
        let answer = vendetta_protocol::read_frame(&mut from_worker);
        if answer.is_err() {
            if began.elapsed() >= whole {
                link.unanswered();
            }
            let _ = channel.shutdown(std::net::Shutdown::Both);
        }
        match answer? {
            Some(Frame::Response { error: None, .. }) => {}
            None => bail!("its link ended"),
            other => return Ok(Hello::Refused(format!("{other:?}"))),
        }
    }
    channel.set_read_timeout(None)?;
    Ok(Hello::Taken(channel, from_worker))
}

/// Whether relayed plugin `plugin` speaks for the owner's devices, as setting a worker's icon
/// needs: the app alone, which checks each device is the admin's.
pub(super) fn speaks_for_devices(plugin: &str) -> bool {
    plugin == "app"
}

/// What the coordinator answers itself of a relayed plugin's calls: what is
/// the coordinator's, not the worker's it is relayed to.
pub(super) fn answered(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    if let Err(refused) = super::approvals::allow(coordinator, plugin, method) {
        return Some(Err(refused));
    }
    match method {
        // A reference a provider of the coordinator's serves is read here.
        vendetta_protocol::secrets::SECRET_CONFIG => {
            super::plugin_secrets::config(coordinator, plugin, params)
        }
        // Its own items are the coordinator's, as a proxy's are.
        method if vendetta_secrets::plugin_api::serves(method) => Some(
            super::plugin_secrets::serve(coordinator, plugin, method, params.clone()),
        ),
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
        "plugin_runs" => {
            Some(serde_json::to_value(super::leases::runs(coordinator)).map_err(Into::into))
        }
        "list_workers" => Some(
            serde_json::to_value(ListWorkersReply {
                workers: coordinator.registry.list(),
            })
            .map_err(Into::into),
        ),
        // The coordinator's app keeps its own `public_url`, not a worker's address. With a
        // web app its links open there, those of the chat services it runs too.
        "app_address" => Some(Ok(match &coordinator.web_address {
            Some(web) => json!({ "url": coordinator.app_url, "web_address": web }),
            None => json!({}),
        })),
        _ => None,
    }
}

/// The hello of a channel relaying `plugin`: with every `{ secret }`
/// reference `coordinator.toml` names, which the worker confirms and reads.
/// With `secrets`, the channel is for the plugin's secret calls alone, never
/// its relayed connection.
fn relay_hello(coordinator: &Coordinator, plugin: &str, secrets: bool) -> Value {
    let mut hello = json!({
        "plugin": format!("relay:{plugin}"),
        "protocol": vendetta_protocol::PROTOCOL,
        "references": super::plugin_secrets::all_references(coordinator),
    });
    if secrets {
        hello["secrets"] = json!(true);
    }
    hello
}

/// Tells the worker the coordinator's plugins relay to the references they
/// name now, as a relayed plugin's hello would, so `vendetta secret confirm`
/// lists a plugin's new declaration without waiting for one. The worker is
/// told on a thread of its own; a declaration waits for it a few seconds
/// (`wait`), so a `secret confirm` that follows it finds the reference. A
/// worker told nothing hears at its next hello.
pub fn announce(coordinator: &Coordinator, plugin: &str, wait: bool) {
    let Some((_, link)) = pick(coordinator) else {
        return;
    };
    // Each announcement is numbered as its snapshot is taken, the two together; they are told one
    // at a time, and one older than what was told already is dropped, so an older
    // snapshot never lands last.
    let (number, hello) = {
        static ORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _order = ORDER.lock().unwrap();
        let number = ANNOUNCED.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        (number, relay_hello(coordinator, plugin, true))
    };
    let told_last = told_last();
    let (done, told) = std::sync::mpsc::channel::<()>();
    let spawned = vendetta_instance::Builder::new()
        .name("coordinator announce".into())
        .spawn(move || {
            {
                let mut last = told_last.lock().unwrap();
                if number > *last {
                    *last = number;
                    let _ = tell_worker(&link, hello);
                }
            }
            let _ = done.send(());
        });
    if wait && spawned.is_ok() {
        let _ = told.recv_timeout(ANNOUNCE_WAIT);
    }
}

/// The number of the last announcement made.
static ANNOUNCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The last announcement told, one for every plugin: each carries all the
/// references, and the worker replaces its list by the last it hears.
fn told_last() -> Arc<std::sync::Mutex<u64>> {
    static TOLD: std::sync::OnceLock<Arc<std::sync::Mutex<u64>>> = std::sync::OnceLock::new();
    TOLD.get_or_init(Default::default).clone()
}

/// How long a declaration waits for the worker to hear it.
const ANNOUNCE_WAIT: Duration = Duration::from_secs(5);

/// The worker that was picked to hear the plugins' references has just
/// linked, or another took its place: it is told them.
pub fn announce_all(coordinator: &Coordinator) {
    // Every announcement carries all the references: one tells them.
    let references = super::plugin_secrets::all_references(coordinator);
    if let Some(reference) = references.first() {
        let plugin = reference
            .plugin
            .trim_start_matches("coordinator-")
            .to_owned();
        announce(coordinator, &plugin, false);
    }
}

fn tell_worker(link: &Arc<super::link::Link>, hello: Value) -> Option<()> {
    let channel = link.open_stream().ok()?;
    let _ = channel.set_read_timeout(Some(Duration::from_secs(15)));
    let mut to_worker = channel.try_clone().ok()?;
    let mut from_worker = BufReader::new(channel.try_clone().ok()?);
    let sent = vendetta_protocol::write_frame(
        &mut to_worker,
        &Frame::Request {
            id: 0,
            method: "hello".into(),
            params: hello,
        },
    );
    if sent.is_ok() {
        let _ = vendetta_protocol::read_frame(&mut from_worker);
    }
    let _ = channel.shutdown(std::net::Shutdown::Both);
    Some(())
}

/// `secret_config` from the coordinator's plugin `plugin` that is not
/// relayed (a proxy, or another): asked of the worker its relayed plugins go
/// to, which reads only what `coordinator.toml`'s `[plugins.PLUGIN]` names.
pub fn secret_config(coordinator: &Coordinator, plugin: &str, params: Value) -> Result<Value> {
    if let Some(answer) = super::plugin_secrets::config(coordinator, plugin, &params) {
        return answer;
    }
    let wait = params
        .get("wait_ms")
        .and_then(Value::as_u64)
        .unwrap_or(vendetta_protocol::secrets::DEFAULT_WAIT_MS)
        .min(vendetta_protocol::secrets::MAX_WAIT_MS);
    worker_call(
        coordinator,
        plugin,
        vendetta_protocol::secrets::SECRET_CONFIG,
        params,
        Duration::from_millis(wait) + Duration::from_secs(15),
    )
}

/// One secret call (`secret_config`, `secret_confirmed`) of plugin `plugin`'s
/// to the worker its connections go to: a channel with the plugin's secrets
/// hello, one request, its answer.
pub fn worker_call(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value> {
    let (worker, link) =
        pick(coordinator).context("coordinator_unreachable: no worker is linked; try again")?;
    let hello = relay_hello(coordinator, plugin, true);
    secret_call(&link, &worker, hello, method, params, within)
}

/// [`worker_call`] of `worker`, on `link`, after `hello`.
pub(super) fn secret_call(
    link: &Arc<super::link::Link>,
    worker: &str,
    hello: Value,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value> {
    let mut channel = Channel::new(link, worker)?;
    channel.ask("hello", hello, within)?;
    channel.ask(method, params, within)
}

/// A channel of the coordinator's own to a worker, asked as a plugin relayed
/// there would, one question at a time.
pub(super) struct Channel {
    worker: String,
    stream: UnixStream,
    answers: BufReader<UnixStream>,
    asked: u64,
    /// An answer did not come, and may still: the next would be taken for it.
    broken: bool,
}

impl Channel {
    fn new(link: &Arc<super::link::Link>, worker: &str) -> Result<Self> {
        let stream = link.open_stream()?;
        Ok(Self {
            worker: worker.to_owned(),
            answers: BufReader::new(stream.try_clone()?),
            stream,
            asked: 0,
            broken: false,
        })
    }

    /// One with the rights of `plugin` there.
    pub(super) fn open(link: &Arc<super::link::Link>, worker: &str, plugin: &str) -> Result<Self> {
        let mut channel = Self::new(link, worker)?;
        let (began, whole) = (Instant::now(), relay_hello_time());
        for plugin in [format!("relay:{plugin}"), plugin.to_owned()] {
            let hello = json!({"plugin": plugin, "protocol": vendetta_protocol::PROTOCOL});
            let answer = channel.ask("hello", hello, whole);
            if answer.is_err() && began.elapsed() >= whole {
                link.unanswered();
            }
            answer?;
        }
        Ok(channel)
    }

    /// Its answer to `method`, every key named as the relayed plugin has it.
    pub(super) fn call(&mut self, method: &str, params: Value, within: Duration) -> Result<Value> {
        let mut answer = self.ask(method, params, within)?;
        super::route::WRAPPING.wrap_prompts(&self.worker, method, &mut answer);
        vendetta_protocol::computers::name(&self.worker, &mut answer);
        Ok(answer)
    }

    /// Whether it can be asked nothing more.
    pub(super) fn broken(&self) -> bool {
        self.broken
    }

    fn ask(&mut self, method: &str, params: Value, within: Duration) -> Result<Value> {
        ensure!(
            !self.broken,
            "coordinator_unreachable: an earlier answer of worker {} did not come",
            self.worker
        );
        // Until this one's answer is here.
        self.broken = true;
        let id = self.asked;
        self.asked += 1;
        self.stream.set_read_timeout(Some(within))?;
        vendetta_protocol::write_frame(
            &mut self.stream,
            &Frame::Request {
                id,
                method: method.into(),
                params,
            },
        )?;
        match vendetta_protocol::read_frame(&mut self.answers)? {
            Some(Frame::Response {
                id: of,
                result,
                error,
            }) if of == id => {
                self.broken = false;
                match error {
                    None => Ok(result.unwrap_or(Value::Null)),
                    Some(error) => bail!("{error}"),
                }
            }
            other => bail!(
                "coordinator_unreachable: worker {} answered {other:?}",
                self.worker
            ),
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Worker `caller` deleted conversations of its own (`{deleted}`): kept until
/// the app's chats of them are deleted ([`delete_chats`]).
pub fn chats_deleted(coordinator: &Coordinator, caller: &str, params: &Value) -> Result<Value> {
    let deleted: Vec<DeletedConversation> = serde_json::from_value(params["deleted"].clone())
        .context("fleet_chats_deleted names the conversations deleted")?;
    ensure!(deleted.len() <= 256, "At most 256 conversations");
    ensure!(
        !coordinator.registry.provisioned(caller)
            || coordinator.deleted_chats.takes(caller, &deleted),
        "{}: too many deleted chats of worker {caller} wait",
        vendetta_protocol::rpc::hosts::PROVISIONED_HOST
    );
    let own = deleted.iter().map(|one| one.conversation.clone());
    super::groups::chats_deleted(coordinator, caller, own);
    let deleted: Vec<_> = deleted
        .into_iter()
        .filter_map(|one| {
            Some(DeletedConversation {
                conversation: vendetta_protocol::worker_key(caller, &one.conversation)?,
                ..one
            })
        })
        .collect();
    let keys: Vec<_> = deleted.iter().map(|one| one.conversation.clone()).collect();
    coordinator.deleted_chats.add(deleted)?;
    coordinator.deletions.deleted_since(&keys)?;
    Ok(json!({}))
}

/// The worker the app's connection that says which chats are bound goes to.
pub type AppRelay = Arc<(String, Arc<super::link::Link>)>;

/// Whether a request of the app's declares which of its chats are bound. Its
/// other connections, such as the voice one, declare theirs too.
fn declares_chats(method: &str, params: &Value) -> bool {
    method == "set_services"
        && params["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|service| service["methods"].as_array())
            .flatten()
            .any(|method| method["name"] == vendetta_protocol::services::BOUND_TOPICS)
}

/// Has the worker the app is relayed to, which alone asks the app which chats
/// are bound, delete those of `deleted` there (`delete_bound_chats`); without
/// an app, the worker plugins are relayed to. The keys left to try again.
pub(super) fn delete_chats(
    coordinator: &Coordinator,
    deleted: &[DeletedConversation],
) -> Result<Vec<String>> {
    let to = if coordinator.runs_app {
        let relay = coordinator.app_relay.lock().unwrap().clone();
        relay.context("the coordinator's app is not connected")?
    } else {
        Arc::new(pick(coordinator).context("no worker is linked")?)
    };
    let (worker, link) = &*to;
    let answer = link
        .lease()?
        .call(
            "delete_bound_chats",
            json!({"deleted": deleted, "app": coordinator.runs_app}),
            Duration::from_secs(60),
        )
        .with_context(|| format!("worker {worker}"))?;
    let answer: BoundChatsDeleted = serde_json::from_value(answer)?;
    Ok(answer.left)
}

/// What one connection of the app's has under way. While it has anything, its
/// rest stays where it is.
#[derive(Default)]
pub(super) struct UnderWay(Mutex<Doing>);

#[derive(Default)]
struct Doing {
    /// The requests read and not answered yet, by id, with the service call one takes.
    requests: HashMap<u64, Option<u64>>,
    /// The service calls the app took and has not answered, and when it did.
    calls: HashMap<u64, Instant>,
    /// When the last request came or was answered.
    last: Option<Instant>,
    /// Its rest goes back to the Master's worker: nothing more is run for it.
    left: bool,
}

impl UnderWay {
    fn lock(&self) -> std::sync::MutexGuard<'_, Doing> {
        self.0.lock().unwrap()
    }

    /// Request `id` was read. False when the connection is ending: it is not run.
    pub(super) fn begin(&self, id: u64, method: &str, params: &Value) -> bool {
        let mut doing = self.lock();
        if doing.left {
            return false;
        }
        let call = params["call"].as_u64();
        let takes = call.filter(|_| method == "service_take");
        doing.requests.insert(id, takes);
        doing.last = Some(Instant::now());
        match call {
            Some(call) if takes.is_some() => drop(doing.calls.insert(call, Instant::now())),
            Some(call) if method == "service_reply" => drop(doing.calls.remove(&call)),
            _ => {}
        }
        true
    }

    /// Request `id`'s answer was written, one that says it was `carried_out` or not.
    pub(super) fn done(&self, id: u64, carried_out: bool) {
        let mut doing = self.lock();
        if let Some(Some(call)) = doing.requests.remove(&id)
            && !carried_out
        {
            doing.calls.remove(&call);
        }
        doing.last = Some(Instant::now());
    }
}

impl Doing {
    /// Whether nothing is under way, nor was for `pause`.
    fn quiet(&mut self, pause: Duration) -> bool {
        // Its caller waits for one no longer.
        self.calls
            .retain(|_, taken| taken.elapsed() < vendetta_protocol::services::MAX_DEADLINE);
        self.requests.is_empty()
            && self.calls.is_empty()
            && self.last.is_none_or(|last| last.elapsed() >= pause)
    }
}

/// How long the app asks nothing before its rest goes back to the Master's
/// worker, so that no action of several calls is cut. `VENDETTA_TEST_RELAY_BACK_MS`
/// in a test.
fn relay_back_pause() -> Duration {
    vendetta_protocol::timer("RELAY_BACK", Duration::from_secs(1))
}

/// After so many pauses without one, a moment with nothing under way is enough.
const BUSY_PAUSES: u32 = 30;

/// One connection's channel to the rest's worker.
struct Held {
    channel: UnixStream,
    /// What the app said hello with.
    hello: Value,
    under_way: Arc<UnderWay>,
}

/// Where the connections of one plugin go: one worker for all of them, until
/// none is open or the Master's worker takes them back.
#[derive(Default)]
pub struct Relay {
    on: Option<(String, Arc<super::link::Link>)>,
    /// The channels open on it, by their connection's number.
    channels: HashMap<u64, Held>,
    connections: u64,
    /// The Master's worker's link that takes them back, and since when it could.
    back: Option<(Arc<super::link::Link>, Instant)>,
    /// Whether that worker is being asked now, and when it last was.
    trying: bool,
    tried: Option<Tried>,
    /// The app's voice call, which ends with its connection, and until when it may last.
    voice: Option<(String, Instant)>,
}

pub type Relays = Mutex<HashMap<String, Arc<Mutex<Relay>>>>;

impl Relay {
    fn end(&mut self, connection: u64) {
        self.channels.remove(&connection);
        if self.channels.is_empty() {
            self.on = None;
        }
    }

    /// The worker its next connection goes to first, then the rest.
    fn order(&self, coordinator: &Coordinator) -> Vec<(String, Arc<super::link::Link>)> {
        let mut workers = linked(coordinator);
        if let Some((_, on)) = &self.on
            && !on.hangs()
            && let Some(at) = workers.iter().position(|(_, link)| Arc::ptr_eq(link, on))
        {
            workers[..=at].rotate_right(1);
        }
        workers
    }

    /// Takes a channel on `worker`: those on another end, so their connections
    /// are made again, to this one.
    fn take(
        &mut self,
        worker: &str,
        link: &Arc<super::link::Link>,
        channel: &UnixStream,
        hello: &Value,
        under_way: &Arc<UnderWay>,
    ) -> Result<u64> {
        let channel = channel.try_clone()?;
        if self
            .on
            .as_ref()
            .is_none_or(|(_, on)| !Arc::ptr_eq(on, link))
        {
            self.shut();
            self.on = Some((worker.to_owned(), link.clone()));
        }
        self.connections += 1;
        let held = Held {
            channel,
            hello: hello.clone(),
            under_way: under_way.clone(),
        };
        self.channels.insert(self.connections, held);
        Ok(self.connections)
    }

    /// Ends its channels, and with each its connection, which is made again.
    fn shut(&mut self) {
        for (_, old) in self.channels.drain() {
            let _ = old.channel.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Whether `master`, the Master's worker's link, may take its connections back now:
    /// none has anything under way, so nothing is cut off, asked twice or left
    /// unknown. A link that just came is left a round, as it may flap.
    fn may_go_back(&mut self, master: Option<&Arc<super::link::Link>>) -> bool {
        let elsewhere = |link: &&Arc<_>| {
            self.on
                .as_ref()
                .is_some_and(|(_, on)| !Arc::ptr_eq(on, link))
        };
        let Some(master) = master.filter(elsewhere) else {
            self.back = None;
            return false;
        };
        if !(self.back.as_ref()).is_some_and(|(link, _)| Arc::ptr_eq(link, master)) {
            self.back = Some((master.clone(), Instant::now()));
            return false;
        }
        let talks = (self.voice.as_ref()).is_some_and(|(_, until)| Instant::now() < *until);
        !talks && self.when_quiet(|_| ())
    }

    /// Does `with` what each connection has under way, if that is nothing.
    fn when_quiet(&self, with: impl Fn(&mut Doing)) -> bool {
        let pause = relay_back_pause();
        let since = self.back.as_ref().map(|(_, since)| since.elapsed());
        let pause = match since.unwrap_or_default() < pause * BUSY_PAUSES {
            true => pause,
            false => Duration::ZERO,
        };
        let mut doing: Vec<_> = (self.channels.values())
            .map(|held| held.under_way.lock())
            .collect();
        let quiet = doing.iter_mut().all(|doing| doing.quiet(pause));
        if quiet {
            doing.iter_mut().for_each(|doing| with(doing));
        }
        quiet
    }

    /// Ends its connections, all together, unless something came under way.
    fn leave(&mut self) -> bool {
        let left = self.when_quiet(|doing| doing.left = true);
        if left {
            self.shut();
            self.on = None;
            self.back = None;
        }
        left
    }
}

/// When a relay last tried to go back, and how long it waits before the next try:
/// longer each time, so a worker that is linked but slow, or that comes and goes,
/// does not have the app connect anew over and over.
#[derive(Clone, Copy)]
struct Tried {
    at: Instant,
    wait: Duration,
}

impl Tried {
    /// The longest wait, in pauses; tries are forgotten after twice that.
    const MOST: u32 = 300;

    /// The try after `before`, or none while it is too soon.
    fn next(before: Option<Self>, pause: Duration) -> Option<Self> {
        let wait = match before {
            Some(before) if before.at.elapsed() < before.wait => return None,
            Some(before) if before.at.elapsed() < pause * Self::MOST * 2 => {
                (before.wait * 2).min(pause * Self::MOST)
            }
            _ => pause,
        };
        let at = Instant::now();
        Some(Self { at, wait })
    }
}

/// The relay of `plugin`'s connections.
fn relay(coordinator: &Coordinator, plugin: &str) -> Arc<Mutex<Relay>> {
    let mut relays = coordinator.relays.lock().unwrap();
    relays.entry(plugin.to_owned()).or_default().clone()
}

/// The Master's worker's link, when it would take a plugin's next connection.
fn masters(coordinator: &Coordinator) -> Option<Arc<super::link::Link>> {
    let master = coordinator.master.resolve(&coordinator.registry)?;
    let (id, link) = pick(coordinator)?;
    (id == master.id && !link.hangs()).then_some(link)
}

/// Has the rest go back to the Master's worker where another took it while that
/// one was away, once it answers a hello as the app's.
pub(super) fn go_back(coordinator: &Arc<Coordinator>) {
    let relays: Vec<_> = (coordinator.relays.lock().unwrap().iter())
        .map(|(plugin, relay)| (plugin.clone(), relay.clone()))
        .collect();
    for (plugin, relay) in relays {
        let mut held = relay.lock().unwrap();
        let master = masters(coordinator);
        if !held.may_go_back(master.as_ref()) || held.trying {
            continue;
        }
        let hello = held.channels.values().next().map(|held| held.hello.clone());
        let before = held.tried;
        let (Some(link), Some(hello), Some(tried)) =
            (master, hello, Tried::next(before, relay_back_pause()))
        else {
            continue;
        };
        (held.trying, held.tried) = (true, Some(tried));
        drop(held);
        let (trying, coordinator) = (relay.clone(), coordinator.clone());
        let spawned = vendetta_instance::Builder::new()
            .name("coordinator app goes back".into())
            .spawn(move || {
                let answers = match relayed(&coordinator, &plugin, &hello, &link) {
                    Ok(Hello::Taken(channel, _)) => {
                        let _ = channel.shutdown(std::net::Shutdown::Both);
                        true
                    }
                    _ => false,
                };
                let mut relay = trying.lock().unwrap();
                relay.trying = false;
                let at = Instant::now();
                relay.tried = Some(Tried { at, ..tried });
                let still = masters(&coordinator).filter(|now| Arc::ptr_eq(now, &link));
                if answers && !(relay.may_go_back(still.as_ref()) && relay.leave()) {
                    // It would take them: something came under way meanwhile.
                    relay.tried = before;
                }
            });
        if spawned.is_err() {
            relay.lock().unwrap().trying = false;
        }
    }
}

/// Notes a voice call the app's hub starts or ends at its provider and brain
/// (docs/protocol.md, "Voice calls"): the hub's connection lasts as long.
pub(super) fn note_voice(coordinator: &Coordinator, plugin: &str, params: &Value) {
    let args = &params["args"];
    let Some(call) = args["call"].as_str() else {
        return;
    };
    let relay = relay(coordinator, plugin);
    let voice = &mut relay.lock().unwrap().voice;
    match params["method"].as_str() {
        Some("start") => {
            let most = args["max_seconds"].as_u64().unwrap_or_default().min(7200);
            *voice = Some((call.to_owned(), Instant::now() + Duration::from_secs(most)));
        }
        Some("stop" | "close") => drop(voice.take_if(|(on, _)| on == call)),
        _ => {}
    }
}

/// The names on one relayed connection: its worker's own agents and prompts
/// have the worker's id for the plugin, and never for the worker.
struct Names {
    worker: String,
    under_way: Arc<UnderWay>,
    /// Requests under way whose answer names prompts, by id.
    asked: Mutex<HashMap<u64, String>>,
    /// Deletions under way, by the id of their request.
    deletes: Mutex<HashMap<u64, Deleting>>,
}

/// A conversation asked to be deleted: once it is, no list of the
/// coordinator's has it, before its worker says so.
struct Deleting {
    worker: String,
    /// Wrapped as its worker's.
    key: String,
    processes: Vec<String>,
}

impl Names {
    /// Whether `line` may hold a key at all: most do not, and pass unread.
    fn keyed(line: &[u8]) -> bool {
        memchr::memmem::find(line, b"vendetta:").is_some()
    }

    /// A line of the worker's, as the plugin reads it.
    fn out(&self, line: Vec<u8>) -> Vec<u8> {
        let keyed = Self::keyed(&line);
        if !keyed && self.asked.lock().unwrap().is_empty() {
            return line;
        }
        let Ok(mut frame) = serde_json::from_slice::<Value>(&line) else {
            return line;
        };
        let method = (frame["type"] == "response")
            .then(|| frame["id"].as_u64())
            .flatten()
            .and_then(|id| self.asked.lock().unwrap().remove(&id));
        if !keyed && method.is_none() {
            return line;
        }
        if let Some(method) = method
            && let Some(result) = frame.get_mut("result")
        {
            super::route::WRAPPING.wrap_prompts(&self.worker, &method, result);
        }
        vendetta_protocol::computers::name(&self.worker, &mut frame);
        serde_json::to_vec(&frame).unwrap_or(line)
    }

    /// Hands on what the worker sends, until its channel ends; then so does the
    /// app's connection, which it makes again.
    fn back(
        &self,
        coordinator: &Coordinator,
        mut from_worker: BufReader<UnixStream>,
        conduit: &Arc<Conduit>,
    ) {
        while let Ok(Some(line)) = vendetta_link::read_line(&mut from_worker) {
            let answered = answer_to(&line);
            let mut line = self.out(line);
            if line.starts_with(br#"{"type":"event""#) {
                if let Ok(Frame::Event { event, .. }) = serde_json::from_slice(&line) {
                    conduit.queue(&event);
                }
                continue;
            }
            self.deleted(coordinator, &line);
            line.push(b'\n');
            if conduit.answer(|app| Ok(app.write_all(&line)?)).is_err() {
                break;
            }
            if let Some((id, carried_out)) = answered {
                self.under_way.done(id, carried_out);
            }
        }
        super::app::shut(conduit);
    }

    /// Takes a deleted conversation from the lists before the app hears it is.
    fn deleted(&self, coordinator: &Coordinator, line: &[u8]) {
        let mut deletes = self.deletes.lock().unwrap();
        if deletes.is_empty() {
            return;
        }
        let Ok(Frame::Response { id, result, .. }) = serde_json::from_slice(line) else {
            return;
        };
        if let Some(deleting) = deletes.remove(&id)
            && result.is_some_and(|answer| answer["deleted"] == true)
        {
            let Deleting {
                worker,
                key,
                processes,
            } = deleting;
            coordinator.router.deleted(&worker, processes);
            coordinator.joined.deleted(&worker, &key);
        }
    }

    /// A request of the plugin's, as the worker reads it.
    fn to_worker(&self, id: u64, method: String, mut params: Value) -> Vec<u8> {
        vendetta_protocol::computers::plain(&self.worker, &mut params);
        super::route::WRAPPING.unwrap_prompts(&self.worker, &method, &mut params);
        if vendetta_people::people::remote::answers_prompts(&method) {
            self.asked.lock().unwrap().insert(id, method.clone());
        }
        serde_json::to_vec(&Frame::Request { id, method, params })
            .expect("a request read as JSON is written as JSON")
    }
}

/// The id of the request a line of a worker's answers, and whether it was carried out.
fn answer_to(line: &[u8]) -> Option<(u64, bool)> {
    #[derive(serde::Deserialize)]
    struct Answer {
        id: Option<u64>,
        error: Option<serde::de::IgnoredAny>,
    }
    let answer = serde_json::from_slice::<Answer>(line).ok()?;
    Some((answer.id?, answer.error.is_none()))
}

/// A connection of the app's that reads the message logs: what it sends, and
/// what it is sent.
pub(super) type Taken = (BufReader<UnixStream>, Arc<Mutex<UnixStream>>);

/// The channel one connection of the app's has to the worker that answers what
/// neither the coordinator nor another worker does.
pub(super) struct Rest {
    worker: String,
    link: Arc<super::link::Link>,
    channel: UnixStream,
    names: Arc<Names>,
    relays: Arc<Mutex<Relay>>,
    connection: u64,
    /// It said which chats are bound from here on.
    app_relay: Option<AppRelay>,
    back: thread::JoinHandle<()>,
}

impl Rest {
    /// Opens one for `plugin`, whose own `hello` that worker answers too. Its
    /// answers and events go out on `conduit`, which ends when it does.
    pub(super) fn open(
        coordinator: &Arc<Coordinator>,
        plugin: &str,
        hello: &Value,
        conduit: &Arc<Conduit>,
        under_way: &Arc<UnderWay>,
    ) -> Result<Self> {
        let relays = relay(coordinator, plugin);
        // One that hangs, or whose link just ended, holds the app up no longer than its
        // hello: the next takes it. The hellos go unlocked, so connections wait side by side.
        let mut tried: Vec<Arc<super::link::Link>> = Vec::new();
        let untried = |tried: &[Arc<super::link::Link>], link: &Arc<super::link::Link>| {
            !tried.iter().any(|one| Arc::ptr_eq(one, link))
        };
        let mut why = "no worker is linked".to_owned();
        loop {
            let workers = relays.lock().unwrap().order(coordinator);
            let Some((worker, link)) = workers.into_iter().find(|(_, link)| untried(&tried, link))
            else {
                bail!("coordinator_unreachable: {why}; try again");
            };
            let (channel, from_worker) = match relayed(coordinator, plugin, hello, &link) {
                Ok(Hello::Taken(channel, from_worker)) => (channel, from_worker),
                Ok(Hello::Refused(answer)) => {
                    bail!("coordinator_unreachable: worker {worker} refused the app: {answer}")
                }
                Err(error) => {
                    why = format!("worker {worker} did not answer: {error:#}");
                    tried.push(link);
                    continue;
                }
            };
            let connection = {
                let mut relays = relays.lock().unwrap();
                // All go to one worker: another connection may have settled on one meanwhile.
                let settled = relays.on.as_ref().is_some_and(|(_, on)| {
                    let mut linked = linked(coordinator).into_iter();
                    !Arc::ptr_eq(on, &link)
                        && !on.hangs()
                        && untried(&tried, on)
                        && linked.any(|(_, link)| Arc::ptr_eq(&link, on))
                });
                if settled {
                    let _ = channel.shutdown(std::net::Shutdown::Both);
                    continue;
                }
                relays.take(&worker, &link, &channel, hello, under_way)?
            };
            let names = Arc::new(Names {
                worker: worker.clone(),
                under_way: under_way.clone(),
                asked: Mutex::default(),
                deletes: Mutex::default(),
            });
            let back = {
                let (names, conduit, coordinator) =
                    (names.clone(), conduit.clone(), coordinator.clone());
                vendetta_instance::Builder::new()
                    .name("coordinator app back".into())
                    .spawn(move || names.back(&coordinator, from_worker, &conduit))
            };
            return match back {
                Ok(back) => Ok(Self {
                    worker,
                    link,
                    channel,
                    names,
                    relays: relays.clone(),
                    connection,
                    app_relay: None,
                    back,
                }),
                Err(error) => {
                    relays.lock().unwrap().end(connection);
                    let _ = channel.shutdown(std::net::Shutdown::Both);
                    Err(error.into())
                }
            };
        }
    }

    /// Sends it request `id`.
    pub(super) fn pass(
        &mut self,
        coordinator: &Coordinator,
        plugin: &str,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<()> {
        let declares = plugin == vendetta_plugins::APP && declares_chats(method, &params);
        if method == "delete_agent"
            && let Some(key) = params["agent"].as_str()
            && let Some((worker, own)) = vendetta_protocol::worker_identity(key)
        {
            let deleting = Deleting {
                worker: worker.to_owned(),
                key: key.to_owned(),
                // One that runs it again may be told before the answer is read.
                processes: coordinator.router.processes(worker, own),
            };
            self.names.deletes.lock().unwrap().insert(id, deleting);
        }
        let mut line = self.names.to_worker(id, method.to_owned(), params);
        line.push(b'\n');
        self.channel
            .write_all(&line)
            .context("coordinator_unreachable: its worker's link ended; try again")?;
        if declares {
            let relay = Arc::new((self.worker.clone(), self.link.clone()));
            *coordinator.app_relay.lock().unwrap() = Some(relay.clone());
            self.app_relay = Some(relay);
            coordinator.deleted_chats.wake();
        }
        Ok(())
    }

    /// The app's connection ended.
    pub(super) fn end(self, coordinator: &Coordinator) {
        if let Some(ended) = self.app_relay {
            // Unless the app has connected anew by now.
            coordinator
                .app_relay
                .lock()
                .unwrap()
                .take_if(|now| Arc::ptr_eq(now, &ended));
        }
        let _ = self.channel.shutdown(std::net::Shutdown::Both);
        let _ = self.back.join();
        self.relays.lock().unwrap().end(self.connection);
    }
}

/// Takes a linked worker's app's read markers into the fleet's, beside the
/// app's chats, the newest of each kept: the app reads its chats up to them.
pub(crate) fn take_reads(given: &vendetta_protocol_rt::app_reads::Reads) -> Result<()> {
    use vendetta_protocol_rt::app_reads::{FLEET, merge, read, write};
    // One worker's link at a time: each merges into what the last wrote.
    vendetta_instance::instance_local! {
        static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    }
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let directory = notifications();
    vendetta_protocol_rt::private_state_directory(&directory)?;
    let path = directory.join(FLEET);
    let mut reads = read(&path);
    if merge(&mut reads, given) {
        write(&path, &reads)?;
    }
    Ok(())
}

/// Where the coordinator's app keeps its paired devices and web push key.
fn notifications() -> PathBuf {
    state_home().join("vendetta/notifications")
}

/// The devices to copy: every paired device, its token's digest and push
/// tokens with it; never a pending pairing.
fn paired() -> Option<Value> {
    crate::app_devices::paired_in(&notifications()).map(Value::Array)
}

vendetta_instance::instance_local! {
    /// Set once the coordinator's app started: its web push key is its own from
    /// then on.
    static STARTED: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    /// Set once the Master's worker told its devices.
    static ADOPTED: AtomicBool = AtomicBool::new(false);
}

/// Whether the app's start waits for the Master's worker's devices: it has
/// none of its own and a computer of the owner's is enrolled that may bring them.
pub(crate) fn devices_may_come(coordinator: &Coordinator) -> bool {
    let has =
        paired().is_some_and(|devices| devices.as_array().is_some_and(|list| !list.is_empty()));
    let registry = &coordinator.registry;
    !has && registry
        .records()
        .iter()
        .any(|record| registry.is_owner_worker(&record.id))
}

/// Waits, before the app starts, for the Master's worker's devices,
/// so it starts with them and with the key their subscriptions are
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
            vendetta_protocol_rt::write_private(&path, &serde_json::to_vec(file)?)?;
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

/// Copies the devices to each linked worker of the owner's own: at its link,
/// and again on every change. A host another worker made gets no device, only
/// which are revoked: one its app holds goes too. Runs for the coordinator's life.
pub(crate) fn copy_devices(coordinator: Arc<Coordinator>) -> Result<()> {
    let every = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    vendetta_instance::Builder::new()
        .name("coordinator devices".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol_rt::Heartbeat::new(
                "Coordinator devices",
                Duration::from_secs(120),
            );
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
                        let mut devices = devices.clone();
                        if !coordinator.registry.is_owner_worker(&id) {
                            devices.0 = Value::Array(Vec::new());
                        }
                        let key = Arc::as_ptr(&link) as usize;
                        if sent
                            .get(&id)
                            .is_some_and(|(at, value)| *at == key && *value == devices)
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
                            sent.insert(id, (key, devices));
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

#[cfg(test)]
mod names {
    use super::*;
    use vendetta_protocol::{serialized_key, worker_key};

    const ME: &str = "00112233aabbccdd";
    const OTHER: &str = "ffeeddccbbaa9988";

    #[test]
    fn a_plugin_has_one_name_for_an_agent_and_a_prompt_whichever_worker_it_is_on() {
        let names = Names {
            worker: ME.into(),
            under_way: Arc::default(),
            asked: Mutex::default(),
            deletes: Mutex::default(),
        };
        let own = serialized_key("conversation", &["claude", "s"]);
        let (mine, theirs) = (
            worker_key(ME, &own).unwrap(),
            worker_key(OTHER, &own).unwrap(),
        );
        let out = |line: Value| -> Value {
            serde_json::from_slice(&names.out(serde_json::to_vec(&line).unwrap())).unwrap()
        };
        let asked = |id: u64, method: &str, params: Value| -> Value {
            serde_json::from_slice(&names.to_worker(id, method.into(), params)).unwrap()
        };
        let listed = |own: &str| json!({"type": "response", "id": 7, "result": {"agents": [{"conversation_key": own}, {"conversation_key": theirs}]}});
        assert_eq!(out(listed(&own)), listed(&mine));
        let event = |key: &str| json!({"type": "event", "seq": 1, "event": {"kind": "transcript", "process_key": key}});
        assert_eq!(out(event(&own)), event(&mine));
        assert_eq!(
            asked(
                1,
                "list_history",
                json!({"conversation_keys": [mine, theirs]})
            )["params"],
            json!({"conversation_keys": [own, theirs]})
        );
        // Its prompts too, each answer by what was asked, never by another's.
        let sent =
            |prompt: &str| json!({"type": "response", "id": 3, "result": {"prompt": prompt}});
        assert_eq!(out(sent("5f-1")), sent("5f-1"));
        asked(3, "send_message", json!({"id": mine, "message": "hello"}));
        assert_eq!(out(sent("5f-1")), sent(&format!("{ME}/5f-1")));
        assert_eq!(out(sent("5f-1")), sent("5f-1"));
        assert_eq!(
            asked(4, "cancel_prompt", json!({"prompt": format!("{ME}/5f-1")}))["params"],
            json!({"prompt": "5f-1"})
        );
    }
}

#[cfg(test)]
mod announce_order {
    #[test]
    fn one_counter_orders_every_plugin_s_announcement() {
        // Each announcement carries all references and the worker keeps the last it hears, so
        // plugin B's newer one must not be overwritten by plugin A's older one.
        let (first, second) = (super::told_last(), super::told_last());
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }
}

#[cfg(test)]
mod going_back {
    use super::*;

    #[test]
    fn a_connection_is_quiet_once_all_it_asked_and_took_is_answered() {
        let under_way = UnderWay::default();
        let quiet = |pause| under_way.lock().quiet(Duration::from_secs(pause));
        assert!(quiet(60));
        assert!(under_way.begin(1, "create_agent", &json!({})));
        assert!(under_way.begin(2, "service_take", &json!({"call": 7})));
        under_way.done(1, true);
        assert!(!quiet(0));
        under_way.done(2, true);
        // The call it took is unanswered still.
        assert!(!quiet(0));
        assert!(under_way.begin(3, "service_reply", &json!({"call": 7, "result": {}})));
        assert!(!quiet(0));
        under_way.done(3, true);
        assert!(quiet(0));
        // One it could not take is not its to answer.
        assert!(under_way.begin(4, "service_take", &json!({"call": 8})));
        under_way.done(4, false);
        assert!(quiet(0));
        assert!(!quiet(60), "the next call of one action may follow");
        under_way.lock().left = true;
        assert!(!under_way.begin(5, "create_agent", &json!({})));
    }

    #[test]
    fn a_worker_s_answer_names_its_request_and_an_event_none() {
        let id = |line: Value| answer_to(line.to_string().as_bytes());
        assert_eq!(
            id(json!({"type": "response", "id": 5, "result": {"id": "x"}})),
            Some((5, true))
        );
        assert_eq!(
            id(json!({"type": "response", "id": 6, "error": "no"})),
            Some((6, false))
        );
        let event = json!({"type": "event", "seq": 1, "event": {"kind": "agents"}});
        assert_eq!(id(event), None);
    }

    #[test]
    fn each_try_soon_after_another_waits_longer() {
        let pause = Duration::from_secs(1);
        let ago = |at: u64, wait: u64| Tried {
            at: Instant::now().checked_sub(Duration::from_secs(at)).unwrap(),
            wait: Duration::from_secs(wait),
        };
        let wait = |before| Tried::next(before, pause).map(|tried| tried.wait.as_secs());
        assert_eq!(wait(None), Some(1));
        assert_eq!(wait(Some(ago(1, 2))), None);
        assert_eq!(wait(Some(ago(3, 2))), Some(4));
        assert_eq!(wait(Some(ago(301, 300))), Some(300));
        assert_eq!(wait(Some(ago(601, 300))), Some(1));
    }
}
