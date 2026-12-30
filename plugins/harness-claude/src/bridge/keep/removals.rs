//! Claude's checks for dangerous removals, which the owner turns off with
//! `CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS=1`. Claude ignores that where something else
//! answers its prompts, as the keeper does, so the keeper keeps to it: for those checks alone, and
//! only where Claude in a terminal would. Whatever is not known for certain goes to the owner.

use super::{Desk, Talk, answer};
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

const VARIABLE: &str = "CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS";
/// How long Claude may take to tell its rules and hooks before the owner is asked.
const WITHIN: Duration = Duration::from_secs(5);
/// How Claude's reason begins where a command removes something critical, or may.
const REASONS: &[&str] = &[
    "Dangerous rm operation ",
    "Dangerous rmdir operation ",
    "Claude Code can't be sure it read this command the way the shell will, so it can't rule out a dangerous removal.",
    "This shell -c script runs rm and could not be checked",
];
/// What a request has when something besides the check wants the owner asked.
const MORE: &[&str] = &[
    "matched_ask_rule",
    "hook_asked",
    "requires_user_interaction",
    "blocked_path",
];
/// The tools whose deny and ask rules keep Claude's checks on.
const RULED: &[&str] = &["Bash", "Monitor", "Read", "Edit", "Write"];

/// Whether the owner turned the checks off for a Claude started with `arguments` in this
/// process's environment. Tools denied by an argument stand in no settings Claude tells of.
pub(super) fn off(arguments: &[String]) -> bool {
    let denies = |argument: &String| {
        let flag = argument.split('=').next().unwrap_or_default();
        matches!(flag, "--disallowedTools" | "--disallowed-tools")
    };
    std::env::var(VARIABLE).is_ok_and(|set| set == "1") && !arguments.iter().any(denies)
}

/// Whether `request` asks for nothing but one of these checks.
pub(super) fn asks(request: &Value) -> bool {
    let text = |key: &str| request[key].as_str().unwrap_or_default();
    let reason = text("decision_reason");
    let code = &request["decision_reason_code"];
    matches!(text("tool_name"), "Bash" | "Monitor")
        && request["input"].is_object()
        && matches!(
            text("decision_reason_type"),
            "safetyCheck" | "subcommandResults"
        )
        && (code.is_null() || code == "wide_removal")
        && REASONS.iter().any(|begins| reason.starts_with(begins))
        // Claude joins the reasons of a read the settings block to it.
        && !reason.contains("blockReadsOutsideWorkingDirectories")
        && MORE
            .iter()
            .all(|more| request[more].is_null() || request[more] == false)
}

/// Whether Claude's `settings` leave the checks off.
fn unruled(settings: &Value) -> bool {
    let effective = &settings["effective"];
    let rules = &effective["permissions"];
    let ruled = |kind: &str| match &rules[kind] {
        Value::Null => false,
        Value::Array(rules) => rules.iter().any(|rule| {
            let tool = rule.as_str().and_then(|rule| rule.split('(').next());
            tool.is_none_or(|tool| tool.contains('*') || RULED.contains(&tool.trim()))
        }),
        _ => true,
    };
    let blocks = &rules["blockReadsOutsideWorkingDirectories"];
    effective.is_object()
        && !ruled("deny")
        && !ruled("ask")
        && (blocks.is_null() || blocks == false)
        && settings["applied"]["outsideFileToolReadsBlocked"] != true
}

/// Whether `listing` has no hook that may answer the prompt itself: it runs beside the keeper's
/// answer, and the first one counts.
fn unhooked(listing: &Value) -> bool {
    let hooks = listing["hooks"].as_array();
    hooks.is_some_and(|hooks| {
        let event = |hook: &Value| {
            hook["event"]
                .as_str()
                .map(|event| event != "PermissionRequest")
        };
        hooks.iter().all(|hook| event(hook) == Some(true))
    })
}

/// Whether none of the `plugins` Claude loaded is a mod. A mod may ask too, and Claude then says so
/// nowhere: neither the request nor the hooks listing tells of it.
pub(super) fn unmodded(plugins: &Value) -> bool {
    let plain = |plugin: &Value| match plugin["path"].as_str() {
        Some("builtin") => true,
        Some(path) => Path::new(path).is_dir() && names_no_module(Path::new(path)),
        None => false,
    };
    plugins
        .as_array()
        .is_some_and(|plugins| plugins.iter().all(plain))
}

/// Whether the plugin in `folder` names no hooks module, in its hooks file or through its manifest.
fn names_no_module(folder: &Path) -> bool {
    let read = |file: &str| match fs::read(folder.join(file)) {
        Ok(text) => serde_json::from_slice(&text).ok(),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(json!({})),
        Err(_) => None,
    };
    let plain = |hooks: &Value| hooks.is_object() && hooks["modules"].is_null();
    read("hooks/hooks.json").is_some_and(|hooks| plain(&hooks))
        && read(".claude-plugin/plugin.json").is_some_and(|manifest: Value| {
            // Another file it names may hold modules.
            manifest.is_object() && (manifest["hooks"].is_null() || plain(&manifest["hooks"]))
        })
}

/// A request held while Claude tells what else has a say.
pub(super) struct Check {
    pub(super) request_id: String,
    pub(super) request: Value,
    settings: Option<String>,
    hooks: Option<String>,
    until: Instant,
}

impl Check {
    pub(super) fn begin(desk: &mut Desk, request_id: &str, request: &Value) -> Result<Self> {
        Ok(Self {
            request_id: request_id.to_owned(),
            request: request.clone(),
            settings: Some(desk.ask(json!({"subtype": "get_settings"}))?),
            hooks: Some(desk.ask(json!({"subtype": "get_hooks_listing"}))?),
            until: Instant::now() + WITHIN,
        })
    }

    /// Whether the call may run, once `line` settles that.
    pub(super) fn heard(&mut self, line: &Value) -> Option<bool> {
        let (asked, fits): (_, fn(&Value) -> bool) =
            if answer(line, self.settings.as_deref()).is_some() {
                (&mut self.settings, unruled)
            } else {
                (&mut self.hooks, unhooked)
            };
        let fits = answer(line, asked.as_deref())?.is_ok_and(fits);
        *asked = None;
        if !fits {
            return Some(false);
        }
        (self.settings.is_none() && self.hooks.is_none()).then_some(true)
    }

    pub(super) fn overdue(&self, now: Instant) -> bool {
        now >= self.until
    }
}
