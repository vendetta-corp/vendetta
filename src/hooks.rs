//! Observer integrations and status records (with `integrations/omp.ts`).

use crate::codex::{State, ancestor, process_start, processes};
use crate::history::Activity;
use crate::providers::detect::{process_provider, python_entrypoint};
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
pub enum Provider {
    Codex,
    Gemini,
    Aider,
}

impl Provider {
    fn kind(self) -> muxscope_protocol::Provider {
        match self {
            Self::Codex => muxscope_protocol::Provider::Codex,
            Self::Gemini => muxscope_protocol::Provider::Gemini,
            Self::Aider => muxscope_protocol::Provider::Aider,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct HookState {
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    #[serde(default)]
    pub question_pending: Option<bool>,
    pub detail: String,
    /// When the observed state last changed.
    pub updated_ms: i64,
    /// Native marker liveness; never an activity time.
    #[serde(default)]
    pub heartbeat_ms: i64,
}

pub fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

pub fn load() -> HashMap<u32, Vec<HookState>> {
    load_from(&directory())
}

fn load_from(dir: &std::path::Path) -> HashMap<u32, Vec<HookState>> {
    let mut hooks: HashMap<u32, Vec<HookState>> = HashMap::new();
    let mut native: HashMap<(u32, String), (HookState, bool)> = HashMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return hooks;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|s| s == "json") {
            continue;
        }
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        let Ok(hook) = serde_json::from_slice::<HookState>(&raw) else {
            continue;
        };
        // Only absence proves death: permissions and transient read failures
        // must never remove the last known status of a live agent.
        if !muxscope_protocol::process::alive(hook.pid) {
            let _ = fs::remove_file(path);
            continue;
        }
        if let Some(fresh) = crate::claude_bridge::record_fresh(&path, &hook) {
            let key = (hook.pid, hook.process_start.clone());
            if native.get(&key).is_none_or(|(previous, was_fresh)| {
                (fresh, hook.heartbeat_ms) > (*was_fresh, previous.heartbeat_ms)
            }) {
                native.insert(key, (hook, fresh));
            }
            continue;
        }
        if hook.provider == muxscope_protocol::Provider::Claude {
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
                .is_some_and(|script| script == "muxscope-aider"))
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
            muxscope_protocol::process::command_line(pid).unwrap_or_default()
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

pub fn record(provider: Provider) -> Result<()> {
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
    crate::history::record_hook(&record)?;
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
        Provider::Aider => anyhow::bail!("Aider uses the opt-in muxscope-aider launcher"),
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
            json!({"name":"muxscope","type":"command","command":command,"timeout":3000})
        } else {
            json!({"type":"command","command":command,"timeout":3})
        };
        groups.push(json!({"hooks":[handler]}));
        changed = true;
    }
    Ok(changed)
}

pub fn install_omp() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
        .join(".omp/agent/extensions");
    install_extension_file(
        &dir.join(".muxscope/interactive.ts"),
        include_str!("../integrations/.muxscope/interactive.ts"),
    )?;
    let path = dir.join("muxscope.ts");
    install_extension_file(&path, include_str!("../integrations/omp.ts"))?;
    println!(
        "Installed {}. Restart omp and resume your conversation to load the extension.",
        path.display()
    );
    Ok(())
}

pub fn install_opencode() -> Result<()> {
    let dir = if let Some(path) = std::env::var_os("OPENCODE_CONFIG_DIR") {
        PathBuf::from(path)
    } else if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(path).join("opencode")
    } else {
        PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".config/opencode")
    }
    .join("plugins");
    let helper_changed = install_extension_file(
        &dir.join(".muxscope/interactive.ts"),
        include_str!("../integrations/.muxscope/interactive.ts"),
    )?;
    let path = dir.join("muxscope.ts");
    let changed = install_extension_file(&path, include_str!("../integrations/opencode.ts"))?;
    if !changed && !helper_changed {
        println!("Muxscope OpenCode plugin is already installed.");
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

pub fn install(provider: Provider) -> Result<()> {
    let (variable, default_dir, filename) = match provider {
        Provider::Codex => (Some("CODEX_HOME"), ".codex", "hooks.json"),
        Provider::Gemini => (None, ".gemini", "settings.json"),
        Provider::Aider => anyhow::bail!("Aider uses the opt-in muxscope-aider launcher"),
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
        println!("Muxscope hooks are already installed.");
        return Ok(());
    }
    if let Some(raw) = previous {
        let backup = dir.join(format!(
            "{filename}.muxscope-{}.bak",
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
    let tmp = dir.join(format!(".hooks.muxscope-{}.tmp", std::process::id()));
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
            "Open /hooks in Codex to review and trust the new muxscope hooks.\nAlready-running sessions are detected through their live processes and transcripts."
        ),
        Provider::Gemini => println!(
            "Restart Gemini CLI or review /hooks to load the observer hooks. Disabled hooks and untrusted workspaces may prevent them from running; enable/trust settings were not changed."
        ),
        Provider::Aider => unreachable!("Aider has no native settings installer"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dead_native_bridge_cannot_recover_readiness_from_observer_records() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut record = HookState {
            provider: "claude".into(),
            pid: std::process::id(),
            process_start: process_start(std::process::id()),
            session_id: "native-session".into(),
            state: State::Idle,
            activity: Some(Activity::Completed),
            question_pending: Some(false),
            detail: "claude-native-idle".into(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
            heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        };
        let native = dir.path().join(format!(
            "claude-native-{}-{}-{}-0.json",
            record.pid,
            record.process_start,
            u32::MAX
        ));
        fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
        record.updated_ms += 1000;
        record.detail = "Ready for a prompt".into();
        fs::write(
            dir.path().join("observer.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let loaded = load_from(dir.path());
        let records = &loaded[&record.pid];
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, State::Unknown);
        assert_eq!(records[0].session_id, "native-session");
        assert_eq!(records[0].activity, None);
        assert!(native.exists());
    }

    #[test]
    fn loading_reclaims_dead_records_but_preserves_live_and_unknown_files() {
        let dir = crate::test_support::tempdir().unwrap();
        let live = HookState {
            provider: "codex".into(),
            pid: std::process::id(),
            process_start: process_start(std::process::id()),
            session_id: "fixture".into(),
            state: State::Idle,
            activity: None,
            question_pending: None,
            detail: String::new(),
            updated_ms: 0,
            heartbeat_ms: 0,
        };
        let live_path = dir.path().join("live.json");
        fs::write(&live_path, serde_json::to_vec(&live).unwrap()).unwrap();
        let dead_path = dir.path().join("dead.json");
        let dead = HookState {
            pid: u32::MAX,
            ..live
        };
        fs::write(&dead_path, serde_json::to_vec(&dead).unwrap()).unwrap();
        let unknown = dir.path().join("unknown.json");
        fs::write(&unknown, b"{}").unwrap();
        let hooks = load_from(dir.path());
        assert_eq!(hooks[&std::process::id()][0].session_id, "fixture");
        assert!(!hooks.contains_key(&u32::MAX));
        assert!(!dead_path.exists());
        assert!(live_path.exists());
        assert!(unknown.exists());
    }

    #[test]
    fn merge_preserves_existing_hooks_and_is_idempotent() {
        let existing =
            json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
        let mut value = json!({"description":"mine","hooks":{"PreToolUse":[existing.clone()]}});
        assert!(merge(&mut value, "/tmp/it's here/muxscope", Provider::Codex).unwrap());
        assert_eq!(value["hooks"]["PreToolUse"][0], existing);
        assert_eq!(value["description"], "mine");
        assert!(!merge(&mut value, "/tmp/it's here/muxscope", Provider::Codex).unwrap());
    }
    #[test]
    fn approval_question_and_completion_have_distinct_activities() {
        assert_eq!(
            transition(Provider::Codex, "PermissionRequest", &json!({}), None)
                .unwrap()
                .2,
            Activity::Approval
        );
        assert_eq!(
            transition(
                Provider::Codex,
                "PreToolUse",
                &json!({"tool_name":"request_user_input"}),
                None
            )
            .unwrap()
            .2,
            Activity::Input
        );
        assert_eq!(
            transition(Provider::Codex, "Stop", &json!({}), None)
                .unwrap()
                .2,
            Activity::Completed
        );
    }

    #[test]
    fn codex_events_reject_a_foreign_thread() {
        let root = json!({"session_id": "root-thread", "tool_name": "Bash"});
        assert!(transition(Provider::Codex, "Stop", &root, Some("codex-parent")).is_none());
        assert_eq!(
            transition(Provider::Codex, "Stop", &root, Some("root-thread"))
                .unwrap()
                .0,
            State::Input
        );
    }

    #[test]
    fn provider_ancestry_stays_on_the_matching_branch() {
        let tree = std::collections::HashMap::from([
            (10, (1, "codex".into())),
            (20, (10, "gemini".into())),
            (30, (20, "sh".into())),
            (40, (30, "muxscope".into())),
            (50, (10, "gemini".into())),
        ]);
        assert_eq!(hook_ancestor(40, &tree, Provider::Gemini), Some(20));
        assert_eq!(hook_ancestor(40, &tree, Provider::Codex), Some(10));
        assert_eq!(hook_ancestor(10, &tree, Provider::Gemini), None);
    }

    #[test]
    fn gemini_permission_notifications_only_allow_explicit_questions() {
        for (details, expected) in [
            (json!({"type":"ask_user"}), State::Input),
            (json!({"type":"exec","prompt":"ask_user"}), State::Approval),
            (json!({"type":"future_permission"}), State::Approval),
            (json!({"type":null}), State::Approval),
            (json!(null), State::Approval),
        ] {
            let value = json!({"notification_type":"ToolPermission","details":details});
            assert_eq!(
                transition(Provider::Gemini, "Notification", &value, None)
                    .unwrap()
                    .0,
                expected
            );
        }
        for value in [
            json!({"notification_type":"future","details":{"type":"ask_user"}}),
            json!({"message":"ToolPermission","details":{"type":"ask_user"}}),
            json!({"notification_type":{"type":"ToolPermission"}}),
            json!(null),
        ] {
            assert_eq!(
                transition(Provider::Gemini, "Notification", &value, None)
                    .unwrap()
                    .0,
                State::Unknown
            );
        }
    }

    #[test]
    fn gemini_lifecycle_records_metadata_without_prompt_or_tool_content() {
        let value = json!({
            "session_id":"gemini-session",
            "prompt":"private sentinel",
            "prompt_response":"private sentinel",
            "tool_name":"private sentinel",
            "tool_input":{"command":"private sentinel"},
            "tool_response":{"error":"private sentinel"},
            "transcript_path":"private sentinel",
            "message":"private sentinel",
            "notification_type":"ToolPermission",
            "details":{"type":"exec","command":"private sentinel"}
        });
        for (event, expected_state, expected_activity) in [
            ("SessionStart", State::Idle, Activity::Started),
            ("BeforeAgent", State::Running, Activity::Working),
            ("BeforeTool", State::Running, Activity::Working),
            ("AfterTool", State::Running, Activity::Working),
            ("Notification", State::Approval, Activity::Approval),
            ("AfterAgent", State::Input, Activity::Completed),
            ("SessionEnd", State::Idle, Activity::Stopped),
            ("", State::Unknown, Activity::Detected),
        ] {
            let (state, detail, activity) =
                transition(Provider::Gemini, event, &value, Some("outer-codex")).unwrap();
            assert_eq!((state, activity), (expected_state, expected_activity));
            let record = HookState {
                provider: "gemini".into(),
                pid: 1,
                process_start: "123".into(),
                session_id: "gemini-session".into(),
                state,
                activity: Some(activity),
                question_pending: Some(activity == Activity::Input),
                detail,
                updated_ms: 0,
                heartbeat_ms: 0,
            };
            assert!(
                !serde_json::to_string(&record)
                    .unwrap()
                    .contains("private sentinel")
            );
        }
    }

    #[test]
    fn gemini_install_preserves_user_hooks_and_security_settings() {
        let existing = json!({
            "matcher":"run_shell_command",
            "hooks":[{"type":"command","command":"check-permission","timeout":9000}]
        });
        let mut value = json!({
            "hooksConfig":{"enabled":false,"disabled":["muxscope","other"]},
            "security":{"folderTrust":{"enabled":true}},
            "hooks":{"Notification":[existing.clone()],"BeforeModel":[existing.clone()]}
        });
        let original = value.clone();
        assert!(merge(&mut value, "/tmp/it's here/muxscope", Provider::Gemini).unwrap());
        assert_eq!(value["hooksConfig"], original["hooksConfig"]);
        assert_eq!(value["security"], original["security"]);
        assert_eq!(value["hooks"]["Notification"][0], existing);
        assert_eq!(
            value["hooks"]["BeforeModel"],
            original["hooks"]["BeforeModel"]
        );
        for event in GEMINI_EVENTS {
            let handler = &value["hooks"][*event].as_array().unwrap().last().unwrap()["hooks"][0];
            assert_eq!(handler["name"], "muxscope");
            assert_eq!(handler["timeout"], 3000);
            assert_eq!(
                handler["command"],
                "'/tmp/it'\"'\"'s here/muxscope' hook --provider gemini >/dev/null 2>&1 || true"
            );
        }
        let installed = value.clone();
        assert!(!merge(&mut value, "/tmp/it's here/muxscope", Provider::Gemini).unwrap());
        assert_eq!(value, installed);
    }

    #[test]
    fn aider_hooks_require_the_exact_opt_in_python_launcher() {
        assert!(hook_process_matches(
            Provider::Aider,
            "python3.13",
            b"python3.13\0/home/me/.local/bin/muxscope-aider\0--model\0example\0"
        ));
        assert!(hook_process_matches(
            Provider::Aider,
            "python3",
            b"python3\0-B\0-I\0/home/me/.local/bin/muxscope-aider\0"
        ));
        for (name, command) in [
            ("aider", b"aider\0".as_slice()),
            ("python3", b"python3\0-m\0aider\0".as_slice()),
            ("python3", b"python3\0/usr/bin/aider\0".as_slice()),
            ("python3", b"python3\0-c\0muxscope-aider\0".as_slice()),
            (
                "python3",
                b"python3\0/tmp/tool.py\0muxscope-aider\0".as_slice(),
            ),
            ("python3", b"python3\0-B\0-c\0muxscope-aider\0".as_slice()),
            ("python3", b"python3\0-I\0-m\0muxscope-aider\0".as_slice()),
            ("node", b"node\0/tmp/muxscope-aider\0".as_slice()),
        ] {
            assert!(!hook_process_matches(Provider::Aider, name, command));
        }
    }

    #[test]
    fn aider_identity_is_process_only_and_never_a_resume_id() {
        assert!(valid_session_id(Provider::Aider, ""));
        assert!(!valid_session_id(Provider::Aider, "invented-session"));
        for provider in [Provider::Codex, Provider::Gemini] {
            assert!(!valid_session_id(provider, ""));
            assert!(valid_session_id(provider, "session-123"));
            assert!(!valid_session_id(provider, "../session"));
        }
    }

    #[test]
    fn aider_only_becomes_writable_at_an_explicit_normal_prompt() {
        let value = json!({"session_id":"","completed":false,"prompt":"private sentinel"});
        for (event, expected_state, expected_activity) in [
            ("SessionStart", State::Unknown, Activity::Detected),
            ("InputReady", State::Input, Activity::Started),
            ("UserPromptSubmit", State::Running, Activity::Working),
            ("BeforeModel", State::Running, Activity::Working),
            ("PermissionRequest", State::Approval, Activity::Approval),
            ("PermissionResolved", State::Running, Activity::Working),
            ("SessionEnd", State::Unknown, Activity::Stopped),
        ] {
            let (state, detail, activity) =
                transition(Provider::Aider, event, &value, Some("outer-codex")).unwrap();
            assert_eq!((state, activity), (expected_state, expected_activity));
            assert!(!detail.contains("private sentinel"));
        }
        let (state, _, activity) = transition(
            Provider::Aider,
            "InputReady",
            &json!({"completed":true}),
            None,
        )
        .unwrap();
        assert_eq!((state, activity), (State::Input, Activity::Completed));
        for completed in [json!(null), json!("true")] {
            assert_eq!(
                transition(
                    Provider::Aider,
                    "InputReady",
                    &json!({"completed":completed}),
                    None,
                )
                .unwrap()
                .0,
                State::Unknown
            );
        }
    }
}
