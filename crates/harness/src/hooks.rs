//! Observer hooks: a harness that reports its agents' status by running a
//! hook command from its own hook settings, and what one hook event records.

use crate::Plugin;
use crate::{detect, status::HookRecord};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::HashMap;
use vendetta_protocol::{Detect, Runtime, State, history::Activity};

/// The most hook input one event may carry.
pub const MAX_HOOK_INPUT: usize = 8 * 1024 * 1024;

/// What one hook event says of its agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookStatus {
    pub state: State,
    /// Worded for the owner; never the prompt's or a tool's content.
    pub detail: String,
    pub activity: Activity,
    /// The event begins a compaction, which the next one ends.
    pub compacting: bool,
}

impl HookStatus {
    pub fn new(state: State, detail: impl Into<String>, activity: Activity) -> Self {
        Self {
            state,
            detail: detail.into(),
            activity,
            compacting: false,
        }
    }
}

/// Where a harness's hook settings live and what Vendetta adds to them.
#[derive(Clone, Copy, Debug)]
pub struct HookSettings {
    /// An environment variable naming the settings folder, over `folder`.
    pub variable: Option<&'static str>,
    /// The settings folder, under the home directory.
    pub folder: &'static str,
    /// The settings file in it: strict JSON with a `hooks` object.
    pub file: &'static str,
    /// The events that each run the hook.
    pub events: &'static [&'static str],
    /// What follows the quoted executable in the hook's command.
    pub arguments: &'static str,
    /// The handler entry for a command.
    pub handler: fn(&str) -> Value,
    /// What the owner does next, shown after an install.
    pub next: &'static str,
}

/// What hook input `raw` says of `plugin`'s agent among this process's
/// ancestors: the record to write, or nothing for an event it ignores or
/// a hook no agent of it ran.
pub fn observe(plugin: &dyn Plugin, raw: &[u8]) -> Result<Option<HookRecord>> {
    ensure!(raw.len() <= MAX_HOOK_INPUT, "Hook input too large");
    let value: Value = serde_json::from_slice(raw)?;
    let session_id = value["session_id"].as_str().context("Missing session_id")?;
    ensure!(plugin.hook_session_id(session_id), "Invalid session_id");
    let event = value["hook_event_name"].as_str().unwrap_or_default();
    let Some(status) = plugin.hook_status(event, &value) else {
        return Ok(None);
    };
    let declaration = plugin.declaration();
    let tree = vendetta_protocol_rt::process::table();
    // Its own rules first; the program its worker runs it through only when
    // they find none, so most hooks read no file.
    let holder = holder(std::process::id(), &tree, plugin, &declaration.detect).or_else(|| {
        let detect = detect::own(plugin)?;
        holder(std::process::id(), &tree, plugin, &detect)
    });
    // Which client shows a shared server's conversation is not the hook's to
    // say: its record is the server's, for whichever does.
    let (pid, shared) = match holder {
        Some(Holder::Agent(pid)) => (pid, false),
        Some(Holder::Server(pid)) => (pid, true),
        None => return Ok(None),
    };
    let start = vendetta_protocol_rt::process::process_start(pid);
    ensure!(!start.is_empty(), "Missing process start time");
    let (cwd, terminal) = crate::status::place(pid, shared);
    let now = chrono::Utc::now().timestamp_millis();
    Ok(Some(HookRecord {
        provider: declaration.id.to_string(),
        pid,
        process_start: start,
        shared,
        session_id: session_id.into(),
        state: status.state,
        activity: Some(status.activity),
        question_pending: Some(status.activity == Activity::Input),
        detail: status.detail,
        updated_ms: now,
        cwd,
        terminal,
        heartbeat_ms: 0,
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: word(&value["permission_mode"]),
        choice_ms: None,
        compacting_ms: status.compacting.then_some(now),
        turn: word(&value["turn_id"]),
        unseen: None,
        model_moved: None,
        approval_ms: None,
    }))
}

/// A short token a hook payload names (a permission mode, a turn id): ASCII
/// letters, digits, and `-_.:` only, at most 64, else nothing. Never free text.
fn word(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)))
    .then(|| text.to_owned())
}

/// What runs a hook: an agent, or the background server its agents share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Agent(u32),
    Server(u32),
}

/// The nearest process among `pid` and its ancestors in `tree` (pid to parent
/// and name) that is, by `detect`, `plugin`'s agent that may record its hooks,
/// or the server its agents share.
pub fn holder(
    mut pid: u32,
    tree: &HashMap<u32, (u32, String)>,
    plugin: &dyn Plugin,
    detect: &Detect,
) -> Option<Holder> {
    for _ in 0..128 {
        let (parent, name) = tree.get(&pid)?;
        let needs_command_line = Runtime::of(name).is_some()
            || detect::versioned(name)
            || (detect.services.is_some() && detect.names.iter().any(|own| own == name));
        let command_line = if needs_command_line {
            vendetta_protocol_rt::process::command_line(pid).unwrap_or_default()
        } else {
            Vec::new()
        };
        if detect::identifies(detect, name, &command_line)
            && plugin.records_hooks(name, &command_line)
        {
            return Some(Holder::Agent(pid));
        }
        if detect::is_shared_server(detect, name, &command_line) {
            return Some(Holder::Server(pid));
        }
        if *parent == pid {
            break;
        }
        pid = *parent;
    }
    None
}

#[cfg(test)]
mod word_tests {
    use super::word;
    use serde_json::json;

    #[test]
    fn a_payload_names_a_mode_or_turn_only_as_a_short_token() {
        assert_eq!(word(&json!("acceptEdits")).as_deref(), Some("acceptEdits"));
        assert_eq!(
            word(&json!("019e-aa:1.x_y")).as_deref(),
            Some("019e-aa:1.x_y")
        );
        for bad in [
            json!(""),
            json!("two words"),
            json!("a\nb"),
            json!(7),
            json!(null),
        ] {
            assert_eq!(word(&bad), None);
        }
        assert_eq!(word(&json!("x".repeat(65))), None);
    }
}
