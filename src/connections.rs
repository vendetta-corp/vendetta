//! Providers (docs/protocol.md, "Providers"): what a person can connect or is
//! given, declared by plugins (`set_providers`) and by the worker itself for
//! what the admin shares, and carried to the apps as data. A call from a
//! device or the CLI (`provider_call`) goes to the plugin that owns the
//! provider: the worker announces it by number (`provider_call` event), the
//! plugin reads it (`provider_take`) and answers (`provider_reply`). The
//! worker also does the git plumbing for providers that serve a git host:
//! their folders, the includes, and each machine's mounted folder.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};

/// The layer's version, which `providers` and the apps' features carry.
pub const VERSION: u32 = 1;
/// The icons every app draws; any other is drawn as `box`.
pub const SYMBOLS: [&str; 9] = [
    "code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "box",
];
const MAX_PER_PLUGIN: usize = 8;
const MAX_IMAGE: usize = 22 * 1024;
const MAX_OFFER: usize = 2048;
/// How long a call waits for its plugin.
pub const LIST_TIME: Duration = Duration::from_secs(30);
pub const CALL_TIME: Duration = Duration::from_secs(10);
/// Where a machine sees its providers' folders.
pub const MOUNT: &str = "/run/muxscope-providers";
const GITCONFIG: &str = "gitconfig";

fn text(value: &Value, field: &str, max: usize, required: bool) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(text))
            if !text.is_empty()
                && text.chars().count() <= max
                && !text.chars().any(char::is_control) =>
        {
            Ok(Some(text.clone()))
        }
        _ => bail!("provider {field}: text of 1 to {max} characters, no control characters"),
    }
}

fn word(value: &Value, field: &str) -> Result<String> {
    let word = value[field].as_str().unwrap_or_default();
    ensure!(
        !word.is_empty()
            && word.len() <= 32
            && word
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
        "provider {field}: a lowercase word"
    );
    Ok(word.to_owned())
}

pub fn valid_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && id.len() <= 32
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_url(url: &str) -> bool {
    let loopback = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|prefix| url.starts_with(prefix));
    url.len() <= 2048
        && (url.starts_with("https://") || loopback)
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63)
        && host
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.".contains(&byte))
}

/// A provider as declared, checked and rebuilt with only its known fields;
/// offers keep theirs, as an app that knows a kind may need them.
pub fn validate(provider: &Value, origin: &str) -> Result<Value> {
    let id = provider["id"].as_str().unwrap_or_default();
    ensure!(valid_id(id), "provider id: a lowercase name of up to 32");
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(text(provider, "name", 40, true)?));
    if let Some(description) = text(provider, "description", 120, false)? {
        out.insert("description".into(), json!(description));
    }
    let icon = &provider["icon"];
    let icon = if let Some(symbol) = icon["symbol"].as_str() {
        json!({"symbol": if SYMBOLS.contains(&symbol) { symbol } else { "box" }})
    } else if let Some(image) = icon["image"].as_str() {
        ensure!(
            image.len() <= MAX_IMAGE
                && (image.starts_with("data:image/png;base64,")
                    || image.starts_with("data:image/svg+xml;base64,")),
            "provider icon: a PNG or SVG data URL of at most 16 KiB"
        );
        json!({"image": image})
    } else {
        json!({"symbol": "box"})
    };
    out.insert("icon".into(), icon);
    out.insert("origin".into(), json!(origin));
    let state = &provider["state"];
    let mut checked = Map::new();
    checked.insert("status".into(), json!(word(state, "status")?));
    if let Some(account) = text(state, "account", 64, false)? {
        checked.insert("account".into(), json!(account));
    }
    if let Some(detail) = text(state, "detail", 120, false)? {
        checked.insert("detail".into(), json!(detail));
    }
    if let Some(flow) = state.get("flow").filter(|flow| !flow.is_null()) {
        let mut out_flow = Map::new();
        out_flow.insert("kind".into(), json!(word(flow, "kind")?));
        for (field, max) in [("code", 64), ("label", 80), ("placeholder", 80)] {
            if let Some(value) = text(flow, field, max, false)? {
                out_flow.insert(field.into(), json!(value));
            }
        }
        for field in ["url", "help_url"] {
            if let Some(url) = flow.get(field).and_then(Value::as_str) {
                ensure!(valid_url(url), "provider flow {field}: an https:// address");
                out_flow.insert(field.into(), json!(url));
            }
        }
        if let Some(expires) = flow.get("expires_ms").and_then(Value::as_u64) {
            out_flow.insert("expires_ms".into(), json!(expires));
        }
        checked.insert("flow".into(), Value::Object(out_flow));
    }
    out.insert("state".into(), Value::Object(checked));
    let actions = provider["actions"].as_array().cloned().unwrap_or_default();
    ensure!(actions.len() <= 8, "provider actions: at most 8");
    let actions = actions
        .iter()
        .map(|action| word(&json!({"action": action}), "action"))
        .collect::<Result<Vec<_>>>()?;
    out.insert("actions".into(), json!(actions));
    let offers = provider["offers"].as_array().cloned().unwrap_or_default();
    ensure!(offers.len() <= 8, "provider offers: at most 8");
    for offer in &offers {
        word(offer, "kind")?;
        ensure!(
            offer.to_string().len() <= MAX_OFFER,
            "provider offer: at most 2 KiB"
        );
        if let Some(label) = offer.get("label") {
            text(&json!({"label": label}), "label", 60, true)?;
        }
        if offer["kind"] == "git_host" {
            let hosts = offer["hosts"]
                .as_array()
                .context("git_host offers name hosts")?;
            ensure!(
                (1..=8).contains(&hosts.len())
                    && hosts
                        .iter()
                        .all(|host| host.as_str().is_some_and(valid_host)),
                "git_host hosts: 1 to 8 lowercase host names"
            );
        }
    }
    out.insert("offers".into(), json!(offers));
    Ok(Value::Object(out))
}

/// A call waiting for its plugin.
struct Call {
    owner: u64,
    provider: String,
    action: String,
    args: Value,
    taken: bool,
    reply: SyncSender<Result<Value, String>>,
}

#[derive(Default)]
struct Registry {
    /// Each plugin connection's providers, with its plugin name.
    plugins: BTreeMap<u64, (String, Vec<Value>)>,
    /// Each plugin connection's settings people's copies of it take, by name.
    inherits: BTreeMap<u64, (String, Map<String, Value>)>,
    calls: HashMap<u64, Call>,
    next: u64,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

/// The settings a provider says each person's copy of its plugin takes from
/// this one's (`inherit`): at most 8, each a lowercase word naming a string of
/// up to 256 characters, a number, or a boolean. Public values only: they are
/// written into people's configs.
fn inherit(provider: &Value) -> Result<Map<String, Value>> {
    let Some(inherit) = provider.get("inherit").filter(|value| !value.is_null()) else {
        return Ok(Map::new());
    };
    let table = inherit
        .as_object()
        .context("provider inherit: a table of settings")?;
    ensure!(table.len() <= 8, "provider inherit: at most 8 settings");
    for (key, value) in table {
        word(&json!({"key": key}), "key").context("provider inherit: a setting's name")?;
        ensure!(
            !["enabled", "command"].contains(&key.as_str()),
            "provider inherit: {key} is the admin's to set"
        );
        ensure!(
            match value {
                Value::String(text) =>
                    text.chars().count() <= 256 && !text.chars().any(char::is_control),
                Value::Number(_) | Value::Bool(_) => true,
                _ => false,
            },
            "provider inherit {key}: text of up to 256 characters, a number, or a boolean"
        );
    }
    Ok(table.clone())
}

/// `provider_inherits {}`: each plugin's settings its copy for a person
/// takes, `{plugins: {PLUGIN: {KEY: VALUE}}}`, which `instance add` and
/// `update` write into their config.
pub fn inherits() -> Value {
    let registry = registry().lock().unwrap();
    let mut plugins = Map::new();
    for (plugin, table) in registry.inherits.values() {
        let merged = plugins
            .entry(plugin.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(merged) = merged.as_object_mut() {
            merged.extend(table.clone());
        }
    }
    json!({"plugins": plugins})
}

/// A plugin's providers, replacing what it declared before.
pub fn set(connection: u64, plugin: &str, providers: &Value) -> Result<()> {
    let listed = providers.as_array().context("providers is a list")?;
    let mut inherited = Map::new();
    for provider in listed {
        inherited.extend(inherit(provider)?);
    }
    let providers = listed
        .iter()
        .map(|provider| validate(provider, "own"))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        providers.len() <= MAX_PER_PLUGIN,
        "A plugin declares at most {MAX_PER_PLUGIN} providers"
    );
    let ids: Vec<&str> = providers
        .iter()
        .filter_map(|provider| provider["id"].as_str())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    ensure!(sorted.len() == ids.len(), "Provider ids repeat");
    let own: Vec<String> = worker_ids();
    let mut registry = registry().lock().unwrap();
    for (other, (_, theirs)) in &registry.plugins {
        if *other == connection {
            continue;
        }
        for provider in theirs {
            let id = provider["id"].as_str().unwrap_or_default();
            ensure!(
                !ids.contains(&id),
                "provider_taken: another plugin declares {id}"
            );
        }
    }
    for id in &ids {
        ensure!(
            !own.iter().any(|own| own == id),
            "provider_taken: {id} is the worker's own"
        );
    }
    if inherited.is_empty() {
        registry.inherits.remove(&connection);
    } else {
        registry
            .inherits
            .insert(connection, (plugin.to_owned(), inherited));
    }
    if providers.is_empty() {
        registry.plugins.remove(&connection);
    } else {
        registry
            .plugins
            .insert(connection, (plugin.to_owned(), providers));
    }
    Ok(())
}

/// A plugin's connection ended: its providers go, and its calls fail.
pub fn forget(connection: u64) -> bool {
    let mut registry = registry().lock().unwrap();
    registry.calls.retain(|_, call| {
        if call.owner == connection {
            let _ = call
                .reply
                .try_send(Err("provider_gone: its plugin stopped".into()));
            false
        } else {
            true
        }
    });
    registry.inherits.remove(&connection);
    registry.plugins.remove(&connection).is_some()
}

/// Every provider: the worker's own first, then the plugins', by id.
pub fn list() -> Value {
    let mut providers = worker_providers();
    // What the admin picked for this person: each shared skill and server.
    if let Some(shared) = crate::shared_reload::provider(&admin_name()) {
        providers.push(shared);
    }
    let mut theirs: Vec<Value> = registry()
        .lock()
        .unwrap()
        .plugins
        .values()
        .flat_map(|(_, providers)| providers.iter().cloned())
        .collect();
    theirs.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    providers.extend(theirs);
    json!({"version": VERSION, "providers": providers})
}

/// The plugins' providers that serve a git host, by id.
pub fn git_hosts() -> Vec<(String, Vec<String>)> {
    registry()
        .lock()
        .unwrap()
        .plugins
        .values()
        .flat_map(|(_, providers)| providers.iter())
        .filter_map(|provider| {
            let hosts: Vec<String> = provider["offers"]
                .as_array()?
                .iter()
                .filter(|offer| offer["kind"] == "git_host")
                .flat_map(|offer| offer["hosts"].as_array().cloned().unwrap_or_default())
                .filter_map(|host| host.as_str().map(str::to_owned))
                .collect();
            let id = provider["id"].as_str()?.to_owned();
            (!hosts.is_empty()).then_some((id, hosts))
        })
        .collect()
}

/// The connection that owns `provider`, if a plugin declares it.
fn owner(registry: &Registry, provider: &str) -> Option<u64> {
    registry
        .plugins
        .iter()
        .find(|(_, (_, providers))| providers.iter().any(|p| p["id"] == provider))
        .map(|(connection, _)| *connection)
}

/// Starts a call to a plugin's provider: its number, for the event, and where
/// its answer comes. One call at a time per provider and action.
pub fn begin(
    provider: &str,
    action: &str,
    args: Value,
) -> Result<(u64, Receiver<Result<Value, String>>)> {
    ensure!(valid_id(provider), "No such provider");
    word(&json!({"action": action}), "action")?;
    ensure!(
        args.is_null() || args.is_object(),
        "provider_call args are an object"
    );
    ensure!(
        args.to_string().len() <= 16 * 1024,
        "provider_call args: at most 16 KiB"
    );
    let mut registry = registry().lock().unwrap();
    let owner = owner(&registry, provider).with_context(|| {
        if worker_ids().iter().any(|id| id == provider) {
            format!("provider_unsupported: {provider} has no {action}")
        } else {
            format!("provider_unknown: no provider {provider}")
        }
    })?;
    ensure!(
        !registry
            .calls
            .values()
            .any(|call| call.provider == provider && call.action == action),
        "provider_busy: {provider} is already doing {action}"
    );
    registry.next += 1;
    let id = registry.next;
    let (reply, answer) = mpsc::sync_channel(1);
    registry.calls.insert(
        id,
        Call {
            owner,
            provider: provider.to_owned(),
            action: action.to_owned(),
            args: if args.is_null() { json!({}) } else { args },
            taken: false,
            reply,
        },
    );
    Ok((id, answer))
}

/// A call no answer came for in time: dropped, never resent.
pub fn abandon(call: u64) {
    registry().lock().unwrap().calls.remove(&call);
}

/// The owning plugin reads a call announced to it.
pub fn take(connection: u64, call: u64) -> Result<Value> {
    let mut registry = registry().lock().unwrap();
    let entry = registry
        .calls
        .get_mut(&call)
        .filter(|entry| entry.owner == connection)
        .context("provider_call_unknown: no such call for this plugin")?;
    ensure!(!entry.taken, "provider_call_taken: already read");
    entry.taken = true;
    Ok(
        json!({"call": call, "provider": entry.provider, "action": entry.action, "args": entry.args}),
    )
}

/// The owning plugin answers a call it read.
pub fn reply(connection: u64, call: u64, result: Result<Value, String>) -> Result<()> {
    let mut registry = registry().lock().unwrap();
    let owned = registry
        .calls
        .get(&call)
        .is_some_and(|entry| entry.owner == connection && entry.taken);
    ensure!(owned, "provider_call_unknown: no such call for this plugin");
    let entry = registry.calls.remove(&call).expect("checked");
    let _ = entry.reply.try_send(result);
    Ok(())
}

/// Waits for a call's answer within `time`; past it the call is abandoned.
pub fn wait(call: u64, answer: &Receiver<Result<Value, String>>, time: Duration) -> Result<Value> {
    match answer.recv_timeout(time) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(anyhow!(error)),
        Err(_) => {
            abandon(call);
            bail!("provider_timeout: the provider did not answer in time; nothing was resent")
        }
    }
}

/// This user's machines, by name, with their folders.
pub fn machines() -> Vec<(String, PathBuf)> {
    let state = muxscope_protocol::state_directory();
    let settings = match crate::machines::link::links() {
        Some(links) => links.settings(),
        None => crate::machines::settings(None),
    };
    let Ok(settings) = settings else {
        return Vec::new();
    };
    settings
        .projects
        .keys()
        .filter_map(|name| {
            crate::machines::Machine::new(&settings, name, &state)
                .ok()
                .map(|machine| (name.clone(), machine.directory))
        })
        .collect()
}

/// The folders a git-host provider serves: this person's host, and each of
/// their machines, as `{dir, inside, uid}`.
pub fn targets(provider: &str, state: &Path, machines: &[(String, PathBuf)]) -> Value {
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    let host = state.join("providers").join(provider);
    let mut targets = vec![json!({"id": "host", "dir": host, "inside": host, "uid": uid})];
    for (name, directory) in machines {
        targets.push(json!({
            "id": format!("machine:{name}"),
            "dir": directory.join("providers").join(provider),
            "inside": Path::new(MOUNT).join(provider),
            "uid": uid,
        }));
    }
    json!({"targets": targets})
}

/// The include a folder of providers gets: one `include.path` per git-host
/// provider, at `inside` (its path as git there sees it).
pub fn includes(providers: &[String], inside: &Path) -> String {
    let mut out = String::from("# Muxscope: git through your connected providers.\n");
    for provider in providers {
        out.push_str(&format!(
            "[include]\n\tpath = \"{}\"\n",
            inside.join(provider).join(GITCONFIG).display()
        ));
    }
    out
}

/// Writes the root gitconfig of a providers folder, private, replacing it.
pub fn write_includes(folder: &Path, providers: &[String], inside: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    let text = includes(providers, inside);
    let path = folder.join(GITCONFIG);
    if std::fs::read_to_string(&path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    let temporary = folder.join(".gitconfig.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// This user's git includes the providers' root gitconfig, once, while any
/// provider serves a git host; git skips an include whose file is missing.
pub fn include_in_git(state: &Path) -> Result<()> {
    // A person has no git on the host: the global config is the admin's.
    if crate::person::is_person() {
        return Ok(());
    }
    let include = state.join("providers").join(GITCONFIG);
    let include = include.to_str().context("The state folder is not UTF-8")?;
    let listed = std::process::Command::new("git")
        .args(["config", "--global", "--get-all", "include.path"])
        .stdin(std::process::Stdio::null())
        .output()
        .context("Run git config")?;
    if String::from_utf8_lossy(&listed.stdout)
        .lines()
        .any(|line| line == include)
    {
        return Ok(());
    }
    let added = std::process::Command::new("git")
        .args(["config", "--global", "--add", "include.path", include])
        .stdin(std::process::Stdio::null())
        .output()
        .context("Run git config")?;
    ensure!(
        added.status.success(),
        "git config failed: {}",
        String::from_utf8_lossy(&added.stderr).trim()
    );
    Ok(())
}

/// Keeps the git plumbing in step with the git-host providers: the host's
/// root gitconfig, and each machine's.
pub fn plumb(state: &Path, machines: &[(String, PathBuf)]) {
    let ids: Vec<String> = git_hosts().into_iter().map(|(id, _)| id).collect();
    let host = state.join("providers");
    if ids.is_empty() && !host.exists() {
        return;
    }
    let mut result = write_includes(&host, &ids, &host);
    if result.is_ok() && !ids.is_empty() {
        result = include_in_git(state);
    }
    for (_, directory) in machines {
        let folder = directory.join("providers");
        if directory.is_dir() {
            result = result.and(write_includes(&folder, &ids, Path::new(MOUNT)));
        }
    }
    if let Err(error) = result {
        eprintln!("Providers' git plumbing: {error:#}");
    }
}

// The worker's own providers: what the admin gives this person.

/// The ids of the worker's own providers, which no plugin may take.
fn worker_ids() -> Vec<String> {
    [
        "claude-login",
        "git-proxy",
        "services",
        crate::shared_tools::PROVIDER,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// The admin's name as this person sees it.
fn admin_name() -> String {
    crate::peers::peers()
        .and_then(|peers| {
            peers
                .directory()
                .people
                .into_iter()
                .find(|person| person.admin)
                .map(|person| person.display_name)
        })
        .unwrap_or_else(|| "the admin".into())
}

/// What the admin gives this person, as providers they see and cannot change:
/// none on the admin's own worker.
fn worker_providers() -> Vec<Value> {
    let state = muxscope_protocol::state_directory();
    let Some(modes) = crate::instances::setup::shared(&state) else {
        return Vec::new();
    };
    let admin = crate::peers::peers()
        .and_then(|peers| {
            peers
                .directory()
                .people
                .into_iter()
                .find(|person| person.admin)
                .map(|person| person.display_name)
        })
        .unwrap_or_else(|| "the admin".into());
    let given =
        |mode: crate::instances::registry::Mode| mode == crate::instances::registry::Mode::Proxy;
    let state_of = |on: bool, available: Option<bool>| -> Value {
        match (on, available) {
            (false, _) => json!({"status": "off", "detail": "Your own"}),
            (true, Some(false)) => {
                json!({"status": "unavailable", "detail": format!("{admin} has none set up")})
            }
            (true, _) => json!({"status": "shared", "detail": format!("From {admin}")}),
        }
    };
    let services_available = given(modes.services)
        .then(crate::shared_services::admin_shares_any)
        .flatten();
    let git_hosts = git_proxy_hosts(&state);
    let mut git = json!({"id": "git-proxy", "name": "Git", "description": "Git through the admin's login for their git hosts",
        "icon": {"symbol": "git"}, "origin": "admin",
        "state": state_of(given(modes.git), Some(!git_hosts.is_empty())), "actions": [], "offers": []});
    if given(modes.git) && !git_hosts.is_empty() {
        git["offers"] = json!([{"kind": "git_host", "hosts": git_hosts}]);
    }
    vec![
        json!({"id": "claude-login", "name": "Claude", "description": "Claude Code with the admin's login",
            "icon": {"symbol": "sparkles"}, "origin": "admin",
            "state": state_of(given(modes.claude), None), "actions": [], "offers": []}),
        git,
        json!({"id": "services", "name": "Services", "description": "The admin's shared services, such as transcription and reading aloud",
            "icon": {"symbol": "server"}, "origin": "admin",
            "state": state_of(given(modes.services), services_available), "actions": [], "offers": []}),
    ]
}

/// The hosts the admin's git proxy serves this person, from the gitconfig it
/// keeps in their machines' folders.
fn git_proxy_hosts(_state: &Path) -> Vec<String> {
    let Some(person) = crate::person::current() else {
        return Vec::new();
    };
    let machines = person.root.join("targets/machines");
    let text = std::fs::read_dir(machines)
        .into_iter()
        .flatten()
        .flatten()
        .find_map(|entry| std::fs::read_to_string(entry.path().join(GITCONFIG)).ok());
    text.unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().strip_prefix("insteadOf = https://"))
        .filter_map(|rest| rest.strip_suffix('/'))
        .map(str::to_owned)
        .collect()
}

/// A person's own providers as the admin may see them: names, icons, and
/// state only, never a flow, an offer, or an action.
pub fn summaries() -> Vec<Value> {
    registry()
        .lock()
        .unwrap()
        .plugins
        .values()
        .flat_map(|(_, providers)| providers.iter())
        .map(|provider| {
            json!({
                "id": provider["id"], "name": provider["name"], "icon": provider["icon"],
                "origin": "own",
                "state": {"status": provider["state"]["status"], "account": provider["state"]["account"]},
                "actions": [], "offers": [],
            })
        })
        .collect()
}

/// A summary from another person's worker, checked as untrusted input.
pub fn checked_summary(value: &Value) -> Option<Value> {
    let mut summary = validate(value, "own").ok()?;
    summary["actions"] = json!([]);
    summary["offers"] = json!([]);
    if let Some(state) = summary["state"].as_object_mut() {
        state.remove("flow");
        state.remove("detail");
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github() -> Value {
        json!({"id": "github", "name": "GitHub", "icon": {"symbol": "code"},
            "state": {"status": "connecting", "flow": {"kind": "device_code", "code": "ABCD-1234",
                "url": "https://github.com/login/device", "expires_ms": 5, "extra": "dropped"}},
            "actions": ["cancel"],
            "offers": [{"kind": "project_source", "label": "Copy from GitHub"},
                       {"kind": "git_host", "hosts": ["github.com"]},
                       {"kind": "someday", "whatever": [1, 2]}],
            "secret": "never kept"})
    }

    #[test]
    fn providers_are_checked_and_rebuilt_with_known_fields_only() {
        let checked = validate(&github(), "own").unwrap();
        assert_eq!(checked["origin"], "own");
        assert!(checked.get("secret").is_none());
        assert!(checked["state"]["flow"].get("extra").is_none());
        assert_eq!(checked["state"]["flow"]["code"], "ABCD-1234");
        // An offer kind nobody knows yet is kept, as an app may know it.
        assert_eq!(checked["offers"][2]["whatever"], json!([1, 2]));
        let mut unknown_icon = github();
        unknown_icon["icon"] = json!({"symbol": "rocket"});
        assert_eq!(
            validate(&unknown_icon, "own").unwrap()["icon"],
            json!({"symbol": "box"})
        );
        for (field, bad) in [
            ("id", json!("GitHub")),
            ("name", json!("x".repeat(41))),
            ("icon", json!({"image": "data:text/html;base64,AAAA"})),
            ("state", json!({"status": "Connected!"})),
            (
                "state",
                json!({"status": "connecting", "flow": {"kind": "open_url", "url": "javascript:alert(1)"}}),
            ),
            (
                "offers",
                json!([{"kind": "git_host", "hosts": ["Not A Host"]}]),
            ),
            ("actions", json!(["connect", "Disconnect"])),
        ] {
            let mut provider = github();
            provider[field] = bad;
            assert!(validate(&provider, "own").is_err(), "{field}");
        }
    }

    #[test]
    fn calls_go_to_their_owner_once_and_end_with_it() {
        let (owner, other) = (9001, 9002);
        set(owner, "github", &json!([github()])).unwrap();
        let taken = set(other, "other", &json!([github()])).unwrap_err();
        assert!(taken.to_string().contains("provider_taken"), "{taken}");
        let (call, answer) = begin("github", "list", json!({"query": "x"})).unwrap();
        let busy = begin("github", "list", json!({})).unwrap_err();
        assert!(busy.to_string().contains("provider_busy"), "{busy}");
        assert!(take(other, call).is_err(), "another plugin read the call");
        let read = take(owner, call).unwrap();
        assert_eq!(
            (read["action"].as_str(), read["args"]["query"].as_str()),
            (Some("list"), Some("x"))
        );
        assert!(take(owner, call).is_err(), "read twice");
        reply(owner, call, Ok(json!({"items": []}))).unwrap();
        assert_eq!(
            wait(call, &answer, CALL_TIME).unwrap(),
            json!({"items": []})
        );
        // Unanswered: a timeout, and the call is gone, never resent.
        let (call, answer) = begin("github", "connect", Value::Null).unwrap();
        let late = wait(call, &answer, Duration::from_millis(10)).unwrap_err();
        assert!(late.to_string().contains("provider_timeout"), "{late}");
        assert!(take(owner, call).is_err());
        // Its plugin ends: its calls fail and its providers go.
        let (_, answer) = begin("github", "disconnect", Value::Null).unwrap();
        assert!(forget(owner));
        assert!(
            answer
                .recv()
                .unwrap()
                .unwrap_err()
                .contains("provider_gone")
        );
        assert!(begin("github", "connect", Value::Null).is_err());
        assert!(git_hosts().iter().all(|(id, _)| id != "github"));
    }

    #[test]
    fn includes_name_each_git_host_provider_where_git_sees_it() {
        let text = includes(&["github".into(), "gitlab".into()], Path::new(MOUNT));
        assert!(
            text.contains("[include]\n\tpath = \"/run/muxscope-providers/github/gitconfig\"\n")
        );
        assert!(text.contains("/run/muxscope-providers/gitlab/gitconfig"));
        let summary = checked_summary(&validate(&github(), "own").unwrap()).unwrap();
        assert!(summary["state"].get("flow").is_none() && summary["offers"] == json!([]));
    }
}

/// `muxscope providers`: what this person can connect or is given, and
/// connecting, from a terminal or an agent alike.
#[derive(clap::Subcommand)]
pub enum Command {
    /// Every provider and its state.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Connect a provider: prints its code and address, or reads its secret
    /// from standard input, then waits until it is connected.
    Connect {
        id: String,
        /// Print the code and address, and return without waiting.
        #[arg(long)]
        no_wait: bool,
    },
    /// Forget a provider's credential here.
    Disconnect { id: String },
    /// End a connect that is under way.
    Cancel { id: String },
    /// A project source's items, such as repositories, with an optional search.
    Items {
        id: String,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

fn worker() -> Result<muxscope_protocol::Client> {
    muxscope_protocol::Client::connect(&muxscope_protocol::socket_path()?, "providers")
        .context("The worker is not running: muxscope notify start")
}

fn call(client: &muxscope_protocol::Client, id: &str, action: &str, args: Value) -> Result<Value> {
    client.call_timeout(
        "provider_call",
        json!({"provider": id, "action": action, "args": args}),
        LIST_TIME + Duration::from_secs(5),
    )
}

fn find(client: &muxscope_protocol::Client, id: &str) -> Result<Value> {
    let listed = client.call("providers", json!({}))?;
    listed["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|provider| provider["id"] == id)
        .cloned()
        .with_context(|| format!("No provider {id}: muxscope providers lists them"))
}

/// One line for a provider: name, id, status, and what it says.
pub fn describe(provider: &Value) -> String {
    let state = &provider["state"];
    let mut line = format!(
        "{} ({})  {}",
        provider["name"].as_str().unwrap_or_default(),
        provider["id"].as_str().unwrap_or_default(),
        state["status"]
            .as_str()
            .unwrap_or_default()
            .replace('_', " ")
    );
    if let Some(account) = state["account"].as_str() {
        line.push_str(&format!(" as {account}"));
    }
    if let Some(detail) = state["detail"].as_str() {
        line.push_str(&format!(" — {detail}"));
    }
    let actions: Vec<&str> = provider["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !actions.is_empty() {
        line.push_str(&format!("  [{}]", actions.join(", ")));
    }
    line
}

pub fn command(command: Command) -> Result<()> {
    let client = worker()?;
    match command {
        Command::List { json } => {
            let listed = client.call("providers", json!({}))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&listed)?);
                return Ok(());
            }
            let providers = listed["providers"].as_array().cloned().unwrap_or_default();
            if providers.is_empty() {
                println!("No providers: a plugin such as [plugins.github] declares one.");
            }
            for provider in providers {
                println!("{}", describe(&provider));
            }
            Ok(())
        }
        Command::Connect { id, no_wait } => connect(&client, &id, no_wait),
        Command::Disconnect { id } => {
            call(&client, &id, "disconnect", json!({}))?;
            println!("{}", describe(&find(&client, &id)?));
            Ok(())
        }
        Command::Cancel { id } => {
            call(&client, &id, "cancel", json!({}))?;
            println!("{}", describe(&find(&client, &id)?));
            Ok(())
        }
        Command::Items { id, query, json } => {
            let items = call(
                &client,
                &id,
                "list",
                json!({"offer": "project_source", "query": query}),
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
                return Ok(());
            }
            for item in items["items"].as_array().into_iter().flatten() {
                println!(
                    "{}{}  {}",
                    item["title"].as_str().unwrap_or_default(),
                    if item["private"] == true {
                        " (private)"
                    } else {
                        ""
                    },
                    item["clone_url"].as_str().unwrap_or_default()
                );
            }
            Ok(())
        }
    }
}

fn connect(client: &muxscope_protocol::Client, id: &str, no_wait: bool) -> Result<()> {
    call(client, id, "connect", json!({}))?;
    let started = std::time::Instant::now();
    let mut shown = false;
    loop {
        let provider = find(client, id)?;
        let state = &provider["state"];
        match state["status"].as_str() {
            Some("connected") => {
                println!("{}", describe(&provider));
                return Ok(());
            }
            Some("connecting") => {}
            _ if shown || started.elapsed() > Duration::from_secs(10) => {
                bail!("Not connected: {}", describe(&provider));
            }
            _ => {}
        }
        let flow = &state["flow"];
        if !shown && flow.is_object() {
            shown = true;
            match flow["kind"].as_str() {
                Some("device_code") => println!(
                    "Open {} and enter the code {}",
                    flow["url"].as_str().unwrap_or_default(),
                    flow["code"].as_str().unwrap_or_default()
                ),
                Some("open_url") => {
                    println!("Open {}", flow["url"].as_str().unwrap_or_default())
                }
                Some("secret") => {
                    eprintln!(
                        "{} (read from standard input, never shown):",
                        flow["label"].as_str().unwrap_or("Secret")
                    );
                    let mut secret = String::new();
                    std::io::stdin().read_line(&mut secret)?;
                    let secret = secret.trim_end_matches(['\r', '\n']).to_owned();
                    call(client, id, "submit", json!({"secret": secret}))?;
                }
                other => bail!("This muxscope cannot drive a {other:?} flow; use the apps"),
            }
            if no_wait {
                return Ok(());
            }
        }
        if flow["expires_ms"]
            .as_u64()
            .is_some_and(|expires| expires < now_ms())
        {
            bail!("The code expired: run muxscope providers connect {id} again");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
