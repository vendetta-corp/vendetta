use crate::codex::{State, ancestor, process_start, processes};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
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

#[derive(Serialize, Deserialize)]
pub struct HookState {
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    pub state: State,
    pub detail: String,
    pub updated_ms: i64,
}

pub fn directory() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        })
        .join("muxscope")
}

pub fn load() -> Vec<HookState> {
    let Ok(entries) = fs::read_dir(directory()) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|p| p.path().extension().is_some_and(|s| s == "json"))
        .filter_map(|p| fs::read(p.path()).ok())
        .filter_map(|raw| serde_json::from_slice(&raw).ok())
        .collect()
}

fn transition(event: &str, value: &Value) -> Option<(State, String)> {
    let tool = value["tool_name"].as_str().unwrap_or_default();
    match event {
        "SessionStart" => Some((State::Idle, "Ready for a prompt".into())),
        "UserPromptSubmit" => Some((State::Running, "Working".into())),
        "PreToolUse"
            if tool.contains("request_user_input")
                || value["tool_input"]
                    .to_string()
                    .contains("functions.request_user_input") =>
        {
            Some((State::Input, "Question needs an answer".into()))
        }
        "PreToolUse" | "PostToolUse" => Some((State::Running, format!("Tool: {tool}"))),
        "PermissionRequest" => Some((State::Approval, format!("Permission: {tool}"))),
        "Stop" => Some((State::Input, "Turn complete · ready for you".into())),
        "Interrupt" => Some((State::Idle, "Interrupted".into())),
        "SessionEnd" => Some((State::Idle, "Session ended".into())),
        _ => None,
    }
}

pub fn record() -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin()
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 8 * 1024 * 1024, "Hook input too large");
    let value: Value = serde_json::from_slice(&raw)?;
    let session_id = value["session_id"].as_str().context("Missing session_id")?;
    ensure!(
        !session_id.is_empty()
            && session_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-'),
        "Invalid session_id"
    );
    // Agent tools inherit the root thread id; don't attribute a different thread's events to it.
    if std::env::var("CODEX_THREAD_ID").is_ok_and(|id| id != session_id) {
        return Ok(());
    }
    let Some((state, detail)) = transition(
        value["hook_event_name"].as_str().unwrap_or_default(),
        &value,
    ) else {
        return Ok(());
    };
    let Some(pid) = ancestor(std::process::id(), &processes(), "codex") else {
        return Ok(());
    };
    let record = HookState {
        provider: "codex".into(),
        pid,
        process_start: process_start(pid),
        session_id: session_id.into(),
        state,
        detail,
        updated_ms: chrono::Utc::now().timestamp_millis(),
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

fn merge(value: &mut Value, executable: &str) -> Result<bool> {
    let root = value
        .as_object_mut()
        .context("hooks.json must be an object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks must be an object")?;
    let command = format!("'{}' hook", executable.replace('\'', "'\"'\"'"));
    let mut changed = false;
    for event in EVENTS {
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
        groups.push(json!({"hooks":[{"type":"command","command":command,"timeout":3}]}));
        changed = true;
    }
    Ok(changed)
}

pub fn install_omp() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
        .join(".omp/agent/extensions");
    fs::create_dir_all(&dir)?;
    let path = dir.join("muxscope.ts");
    if path.exists() && fs::read_to_string(&path)? != include_str!("../integrations/omp.ts") {
        let backup = dir.join(format!(
            "muxscope.ts.{}.bak",
            chrono::Utc::now().timestamp_millis()
        ));
        fs::copy(&path, backup)?;
    }
    fs::write(&path, include_str!("../integrations/omp.ts"))?;
    println!(
        "Installed {}. Restart omp or use /reload to load the extension.",
        path.display()
    );
    Ok(())
}

pub fn install() -> Result<()> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
        });
    let path = codex_home.join("hooks.json");
    fs::create_dir_all(&codex_home)?;
    let previous = if path.exists() {
        Some(fs::read(&path)?)
    } else {
        None
    };
    let mut value = previous
        .as_ref()
        .map(|raw| serde_json::from_slice(raw))
        .transpose()?
        .unwrap_or(json!({}));
    let exe = std::env::current_exe()?;
    if !merge(&mut value, &exe.to_string_lossy())? {
        println!("Muxscope hooks are already installed.");
        return Ok(());
    }
    if let Some(raw) = previous {
        let backup = codex_home.join(format!(
            "hooks.json.muxscope-{}.bak",
            chrono::Utc::now().timestamp_millis()
        ));
        fs::write(&backup, raw)?;
        println!("Backup: {}", backup.display());
    }
    let tmp = codex_home.join(format!(".hooks.muxscope-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    use std::io::Write;
    writeln!(file, "{}", serde_json::to_string_pretty(&value)?)?;
    fs::rename(tmp, &path)?;
    println!(
        "Installed observer hooks in {}.\nOpen /hooks in Codex to review and trust the new muxscope hooks.\nAlready-running sessions are detected through their live processes and transcripts.",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_preserves_existing_hooks_and_is_idempotent() {
        let existing =
            json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
        let mut value = json!({"description":"mine","hooks":{"PreToolUse":[existing.clone()]}});
        assert!(merge(&mut value, "/tmp/it's here/muxscope").unwrap());
        assert_eq!(value["hooks"]["PreToolUse"][0], existing);
        assert_eq!(value["description"], "mine");
        assert!(!merge(&mut value, "/tmp/it's here/muxscope").unwrap());
    }
    #[test]
    fn approval_and_question_have_distinct_states() {
        assert_eq!(
            transition("PermissionRequest", &json!({})).unwrap().0,
            State::Approval
        );
        assert_eq!(
            transition("PreToolUse", &json!({"tool_name":"request_user_input"}))
                .unwrap()
                .0,
            State::Input
        );
        assert_eq!(transition("Stop", &json!({})).unwrap().0, State::Input);
    }
}
