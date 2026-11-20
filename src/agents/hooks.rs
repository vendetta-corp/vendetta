//! Observer integrations and status records (with `integrations/omp.ts`).

use crate::agents::discovery::{State, process_start, processes};
use crate::agents::providers::{
    detect,
    registry::{self, Harness},
};
use crate::chooser::history::Activity;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};
use vendetta_provider::HookSettings;

#[derive(Serialize, Deserialize)]
pub(crate) struct HookState {
    pub(crate) provider: String,
    pub(crate) pid: u32,
    pub(crate) process_start: String,
    pub(crate) session_id: String,
    pub(crate) state: State,
    #[serde(default)]
    pub(crate) activity: Option<Activity>,
    #[serde(default)]
    pub(crate) question_pending: Option<bool>,
    pub(crate) detail: String,
    /// When the observed state last changed.
    pub(crate) updated_ms: i64,
    /// Native marker liveness; never an activity time.
    #[serde(default)]
    pub(crate) heartbeat_ms: i64,
    /// A native record no helper keeps fresh: its Mod stopped reporting.
    #[serde(skip)]
    pub(crate) stale: bool,
}

pub(crate) fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

pub(super) fn load() -> HashMap<u32, Vec<HookState>> {
    load_from(&directory())
}

fn load_from(dir: &std::path::Path) -> HashMap<u32, Vec<HookState>> {
    // A record renamed over during the listing is still read by its path:
    // missing it would drop a live Claude's session for that scan.
    let json = |path: &std::path::Path| path.extension().is_some_and(|s| s == "json");
    let paths = crate::listing::list(dir, json).unwrap_or_default();
    load_paths(paths.into_iter().map(|(path, _)| path))
}

fn load_paths(paths: impl Iterator<Item = PathBuf>) -> HashMap<u32, Vec<HookState>> {
    let mut hooks: HashMap<u32, Vec<HookState>> = HashMap::new();
    let mut native: HashMap<(u32, String), (HookState, bool)> = HashMap::new();
    for path in paths {
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        let Ok(hook) = serde_json::from_slice::<HookState>(&raw) else {
            continue;
        };
        // Only absence proves death: permissions and transient read failures
        // must never remove the last known status of a live agent.
        if !vendetta_protocol::process::alive(hook.pid) {
            let _ = fs::remove_file(path);
            continue;
        }
        if let Some(fresh) = crate::claude::bridge::record_fresh(&path, &hook) {
            let key = (hook.pid, hook.process_start.clone());
            if native.get(&key).is_none_or(|(previous, was_fresh)| {
                (fresh, hook.heartbeat_ms) > (*was_fresh, previous.heartbeat_ms)
            }) {
                native.insert(key, (hook, fresh));
            }
            continue;
        }
        // A harness with the Mod reports only through its native bridge.
        if registry::capabilities(&hook.provider).has_mod {
            continue;
        }
        hooks.entry(hook.pid).or_default().push(hook);
    }
    for ((pid, _), (mut hook, fresh)) in native {
        let records = hooks.entry(pid).or_default();
        if !fresh {
            hook.state = State::Unknown;
            hook.activity = None;
            hook.question_pending = None;
            hook.detail = "Its native integration is unavailable".into();
            hook.stale = true;
        }
        records.push(hook);
    }
    hooks
}

/// The process among `pid` and its ancestors that is the harness's agent
/// recording this hook.
fn hook_ancestor(
    mut pid: u32,
    tree: &std::collections::HashMap<u32, (u32, String)>,
    harness: &Harness,
) -> Option<u32> {
    for _ in 0..128 {
        let (parent, name) = tree.get(&pid)?;
        let command_line = if detect::needs_command_line(name) {
            vendetta_protocol::process::command_line(pid).unwrap_or_default()
        } else {
            Vec::new()
        };
        if detect::harness(name, &command_line).is_some_and(|found| found.id() == harness.id())
            && harness.plugin.records_hooks(name, &command_line)
        {
            return Some(pid);
        }
        if *parent == pid {
            break;
        }
        pid = *parent;
    }
    None
}

/// Records hook input on stdin for harness `id`'s agent.
pub(crate) fn record(id: &str) -> Result<()> {
    let harness = registry::get(id).with_context(|| format!("Unknown harness: {id}"))?;
    let mut raw = Vec::new();
    std::io::stdin()
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 8 * 1024 * 1024, "Hook input too large");
    let value: Value = serde_json::from_slice(&raw)?;
    let session_id = value["session_id"].as_str().context("Missing session_id")?;
    ensure!(
        harness.plugin.hook_session_id(session_id),
        "Invalid session_id"
    );
    let event = value["hook_event_name"].as_str().unwrap_or_default();
    let Some(status) = harness.plugin.hook_status(event, &value) else {
        return Ok(());
    };
    let Some(pid) = hook_ancestor(std::process::id(), &processes(), harness) else {
        return Ok(());
    };
    let start = process_start(pid);
    ensure!(!start.is_empty(), "Missing process start time");
    let record = HookState {
        provider: id.into(),
        pid,
        process_start: start,
        session_id: session_id.into(),
        state: status.state,
        activity: Some(status.activity),
        question_pending: Some(status.activity == Activity::Input),
        detail: status.detail,
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: 0,
        stale: false,
    };
    let dir = directory();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let destination = dir.join(format!("{pid}-{session_id}.json"));
    let temporary = dir.join(format!(".{pid}-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec(&record)?)?;
    fs::rename(&temporary, destination)?;
    crate::chooser::history::record_hook(&record)?;
    Ok(())
}

fn merge(value: &mut Value, executable: &str, settings: &HookSettings) -> Result<bool> {
    let root = value
        .as_object_mut()
        .context("Hook settings must be an object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks must be an object")?;
    let executable = executable.replace('\'', "'\"'\"'");
    let command = format!("'{executable}' {}", settings.arguments);
    let mut changed = false;
    for event in settings.events {
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Hook groups must be arrays")?;
        if groups.iter().any(|group| {
            group["hooks"].as_array().is_some_and(|handlers| {
                handlers
                    .iter()
                    .any(|h| h["command"].as_str() == Some(&command))
            })
        }) {
            continue;
        }
        groups.push(json!({"hooks": [(settings.handler)(&command)]}));
        changed = true;
    }
    Ok(changed)
}

pub(crate) fn install_omp() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
        .join(".omp/agent/extensions");
    install_extension_file(
        &dir.join(".vendetta/interactive.ts"),
        include_str!("../../integrations/.vendetta/interactive.ts"),
    )?;
    let path = dir.join("vendetta.ts");
    install_extension_file(&path, include_str!("../../integrations/omp.ts"))?;
    println!(
        "Installed {}. Restart omp and resume your conversation to load the extension.",
        path.display()
    );
    Ok(())
}

pub(crate) fn install_opencode() -> Result<()> {
    let dir = if let Some(path) = std::env::var_os("OPENCODE_CONFIG_DIR") {
        PathBuf::from(path)
    } else if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(path).join("opencode")
    } else {
        PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".config/opencode")
    }
    .join("plugins");
    let helper_changed = install_extension_file(
        &dir.join(".vendetta/interactive.ts"),
        include_str!("../../integrations/.vendetta/interactive.ts"),
    )?;
    let path = dir.join("vendetta.ts");
    let changed = install_extension_file(&path, include_str!("../../integrations/opencode.ts"))?;
    if !changed && !helper_changed {
        println!("Vendetta OpenCode plugin is already installed.");
        return Ok(());
    }
    println!(
        "Installed {}. Restart OpenCode to load the integration.",
        path.display()
    );
    Ok(())
}

pub(crate) fn install_extension_file(path: &std::path::Path, source: &str) -> Result<bool> {
    let directory = path.parent().context("Extension path has no parent")?;
    fs::create_dir_all(directory)?;
    if path.exists() {
        if fs::read_to_string(path)? == source {
            return Ok(false);
        }
        let name = path
            .file_name()
            .context("Extension path has no filename")?
            .to_string_lossy();
        fs::copy(
            path,
            directory.join(format!(
                "{name}.{}.bak",
                chrono::Utc::now().timestamp_millis()
            )),
        )?;
    }
    fs::write(path, source)?;
    Ok(true)
}

/// Merges harness `id`'s observer hooks into its settings file.
pub(crate) fn install(id: &str) -> Result<()> {
    let harness = registry::get(id).with_context(|| format!("Unknown harness: {id}"))?;
    let settings = harness
        .plugin
        .hook_settings()
        .with_context(|| format!("{} has no observer hooks", harness.declaration.name))?;
    let filename = settings.file;
    let dir = match settings.variable.and_then(std::env::var_os) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
            .join(settings.folder),
    };
    let path = dir.join(filename);
    fs::create_dir_all(&dir)?;
    let previous = if path.exists() {
        Some(fs::read(&path)?)
    } else {
        None
    };
    let mut value = previous
        .as_ref()
        .map(|raw| serde_json::from_slice(raw))
        .transpose()
        .with_context(|| {
            format!(
                "{} must contain strict JSON; comments/JSONC are not rewritten",
                path.display()
            )
        })?
        .unwrap_or(json!({}));
    let exe = std::env::current_exe()?;
    if !merge(&mut value, &exe.to_string_lossy(), &settings)? {
        println!("Vendetta hooks are already installed.");
        return Ok(());
    }
    if let Some(raw) = previous {
        let backup = dir.join(format!(
            "{filename}.vendetta-{}.bak",
            chrono::Utc::now().timestamp_millis()
        ));
        use std::io::Write;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&backup)?
            .write_all(&raw)?;
        println!("Backup: {}", backup.display());
    }
    let tmp = dir.join(format!(".hooks.vendetta-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    use std::io::Write;
    writeln!(file, "{}", serde_json::to_string_pretty(&value)?)?;
    fs::rename(tmp, &path)?;
    println!("Installed observer hooks in {}.", path.display());
    println!("{}", settings.next);
    Ok(())
}

#[cfg(test)]
mod tests;
