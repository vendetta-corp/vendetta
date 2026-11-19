//! Observer integrations and status records (with `integrations/omp.ts`).

use crate::agents::discovery::{State, ancestor, process_start, processes};
use crate::agents::providers::detect::{process_provider, python_entrypoint};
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

const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Stop",
    "Interrupt",
    "SessionEnd",
];

const GEMINI_EVENTS: &[&str] = &[
    "SessionStart",
    "BeforeAgent",
    "BeforeTool",
    "AfterTool",
    "Notification",
    "AfterAgent",
    "SessionEnd",
];

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Provider {
    Codex,
    Gemini,
    Aider,
}

impl Provider {
    fn kind(self) -> vendetta_protocol::Provider {
        match self {
            Self::Codex => vendetta_protocol::Provider::Codex,
            Self::Gemini => vendetta_protocol::Provider::Gemini,
            Self::Aider => vendetta_protocol::Provider::Aider,
        }
    }
}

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
        // A provider with the Mod reports only through its native bridge.
        if vendetta_protocol::Provider::parse(&hook.provider).is_some_and(|p| p.has_mod()) {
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
            hook.detail = "Native Claude integration is unavailable".into();
            hook.stale = true;
        }
        records.push(hook);
    }
    hooks
}

fn transition(
    provider: Provider,
    event: &str,
    value: &Value,
    codex_thread: Option<&str>,
) -> Option<(State, String, Activity)> {
    match provider {
        Provider::Codex
            if codex_thread.is_some_and(|thread| value["session_id"].as_str() != Some(thread)) =>
        {
            return None;
        }
        Provider::Gemini => return gemini_transition(event, value),
        Provider::Aider => return aider_transition(event, value),
        Provider::Codex => {}
    }
    let tool = value["tool_name"].as_str().unwrap_or_default();
    match event {
        "SessionStart" => Some((State::Idle, "Ready for a prompt".into(), Activity::Started)),
        "UserPromptSubmit" => Some((State::Running, "Working".into(), Activity::Working)),
        "PreToolUse"
            if tool.contains("request_user_input")
                || value["tool_input"]
                    .to_string()
                    .contains("functions.request_user_input") =>
        {
            Some((
                State::Input,
                "Question needs an answer".into(),
                Activity::Input,
            ))
        }
        "PreToolUse" | "PostToolUse" => {
            Some((State::Running, format!("Tool: {tool}"), Activity::Working))
        }
        "PermissionRequest" => Some((
            State::Approval,
            format!("Permission: {tool}"),
            Activity::Approval,
        )),
        "Stop" => Some((
            State::Input,
            "Turn complete · ready for you".into(),
            Activity::Completed,
        )),
        "Interrupt" => Some((State::Idle, "Interrupted".into(), Activity::Interrupted)),
        "SessionEnd" => Some((State::Idle, "Session ended".into(), Activity::Stopped)),
        _ => None,
    }
}

fn gemini_transition(event: &str, value: &Value) -> Option<(State, String, Activity)> {
    let (state, detail, activity) = match event {
        "SessionStart" => (State::Idle, "Ready for a prompt", Activity::Started),
        "BeforeAgent" => (State::Running, "Working", Activity::Working),
        "BeforeTool" => (State::Running, "Using a tool", Activity::Working),
        "AfterTool" => (State::Running, "Tool complete", Activity::Working),
        "Notification" if value["notification_type"] == "ToolPermission" => {
            if value["details"]["type"] == "ask_user" {
                (State::Input, "Question needs an answer", Activity::Input)
            } else {
                (State::Approval, "Permission needed", Activity::Approval)
            }
        }
        "AfterAgent" => (
            State::Input,
            "Turn complete · ready for you",
            Activity::Completed,
        ),
        "SessionEnd" => (State::Idle, "Session ended", Activity::Stopped),
        // Unknown or malformed notifications must revoke stale writable state.
        _ => (
            State::Unknown,
            "Unrecognized hook event",
            Activity::Detected,
        ),
    };
    Some((state, detail.into(), activity))
}

fn aider_transition(event: &str, value: &Value) -> Option<(State, String, Activity)> {
    let (state, detail, activity) = match event {
        "SessionStart" => (State::Unknown, "Starting", Activity::Detected),
        "UserPromptSubmit" | "BeforeModel" | "PermissionResolved" => {
            (State::Running, "Working", Activity::Working)
        }
        "InputReady" if value["completed"].as_bool() == Some(true) => (
            State::Input,
            "Turn complete · ready for you",
            Activity::Completed,
        ),
        "InputReady" if value["completed"].as_bool() == Some(false) => {
            (State::Input, "Ready for a prompt", Activity::Started)
        }
        "PermissionRequest" => (State::Approval, "Permission needed", Activity::Approval),
        "SessionEnd" => (State::Unknown, "Session ended", Activity::Stopped),
        _ => (
            State::Unknown,
            "Unrecognized hook event",
            Activity::Detected,
        ),
    };
    Some((state, detail.into(), activity))
}

fn hook_process_matches(provider: Provider, name: &str, command_line: &[u8]) -> bool {
    if process_provider(name, command_line) != Some(provider.kind()) {
        return false;
    }
    // Only the opt-in launcher has the version-gated Aider observer contract.
    provider != Provider::Aider
        || (name.starts_with("python")
            && python_entrypoint(command_line)
                .and_then(|script| std::path::Path::new(script).file_name())
                .is_some_and(|script| script == "vendetta-aider"))
}

fn hook_ancestor(
    mut pid: u32,
    tree: &std::collections::HashMap<u32, (u32, String)>,
    provider: Provider,
) -> Option<u32> {
    if provider == Provider::Codex {
        return ancestor(pid, tree, provider.kind().as_str());
    }
    for _ in 0..128 {
        let (parent, name) = tree.get(&pid)?;
        let command_line = if matches!(name.as_str(), "node" | "nodejs" | "bun" | "MainThread")
            || name.starts_with("python")
        {
            vendetta_protocol::process::command_line(pid).unwrap_or_default()
        } else {
            Vec::new()
        };
        if hook_process_matches(provider, name, &command_line) {
            return Some(pid);
        }
        if *parent == pid {
            break;
        }
        pid = *parent;
    }
    None
}

fn valid_session_id(provider: Provider, session_id: &str) -> bool {
    if provider == Provider::Aider {
        // Aider has no resumable conversation ID; identify only PID/start time.
        return session_id.is_empty();
    }
    !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub(crate) fn record(provider: Provider) -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin()
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 8 * 1024 * 1024, "Hook input too large");
    let value: Value = serde_json::from_slice(&raw)?;
    let session_id = value["session_id"].as_str().context("Missing session_id")?;
    ensure!(valid_session_id(provider, session_id), "Invalid session_id");
    let codex_thread = if provider == Provider::Codex {
        std::env::var("CODEX_THREAD_ID").ok()
    } else {
        None
    };
    let Some((state, detail, activity)) = transition(
        provider,
        value["hook_event_name"].as_str().unwrap_or_default(),
        &value,
        codex_thread.as_deref(),
    ) else {
        return Ok(());
    };
    let Some(pid) = hook_ancestor(std::process::id(), &processes(), provider) else {
        return Ok(());
    };
    let start = process_start(pid);
    ensure!(!start.is_empty(), "Missing process start time");
    let record = HookState {
        provider: provider.kind().to_string(),
        pid,
        process_start: start,
        session_id: session_id.into(),
        state,
        activity: Some(activity),
        question_pending: Some(activity == Activity::Input),
        detail,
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

fn merge(value: &mut Value, executable: &str, provider: Provider) -> Result<bool> {
    let root = value
        .as_object_mut()
        .context("Hook settings must be an object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks must be an object")?;
    let executable = executable.replace('\'', "'\"'\"'");
    let (events, command) = match provider {
        Provider::Codex => (EVENTS, format!("'{executable}' hook")),
        Provider::Gemini => (
            GEMINI_EVENTS,
            format!("'{executable}' hook --provider gemini >/dev/null 2>&1 || true"),
        ),
        Provider::Aider => anyhow::bail!("Aider uses the opt-in vendetta-aider launcher"),
    };
    let mut changed = false;
    for event in events {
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
        let handler = if provider == Provider::Gemini {
            json!({"name":"vendetta","type":"command","command":command,"timeout":3000})
        } else {
            json!({"type":"command","command":command,"timeout":3})
        };
        groups.push(json!({"hooks":[handler]}));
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

pub(crate) fn install(provider: Provider) -> Result<()> {
    let (variable, default_dir, filename) = match provider {
        Provider::Codex => (Some("CODEX_HOME"), ".codex", "hooks.json"),
        Provider::Gemini => (None, ".gemini", "settings.json"),
        Provider::Aider => anyhow::bail!("Aider uses the opt-in vendetta-aider launcher"),
    };
    let dir = match variable.and_then(std::env::var_os) {
        Some(path) => PathBuf::from(path),
        None => {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(default_dir)
        }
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
    if !merge(&mut value, &exe.to_string_lossy(), provider)? {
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
    match provider {
        Provider::Codex => println!(
            "Open /hooks in Codex to review and trust the new vendetta hooks.\nAlready-running sessions are detected through their live processes and transcripts."
        ),
        Provider::Gemini => println!(
            "Restart Gemini CLI or review /hooks to load the observer hooks. Disabled hooks and untrusted workspaces may prevent them from running; enable/trust settings were not changed."
        ),
        Provider::Aider => unreachable!("Aider has no native settings installer"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
