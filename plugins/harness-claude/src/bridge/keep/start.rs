//! Starting a headless Claude: its arguments and environment, and what is said when it can't run.

use super::ID;
use super::turns::dashed;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::process::Command;
use vendetta_keeper::{keep, nonce, valid_session};

/// The oldest Claude tried without a terminal.
const OLDEST: [u32; 3] = [2, 1, 358];

/// What makes Claude talk in lines and ask here. `stdio` stands in no help text: the Agent SDK
/// uses it, and `tests/claude_headless.py` watches it on the newest Claude.
const TALK: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--replay-user-messages",
    // `stdio` is undocumented: `tests/claude_headless.py` watches it.
    "--permission-prompt-tool",
    "stdio",
];

/// The settings of a Claude in the conversation `session`. Our Mod alone stays out: the keeper is
/// its helper here. What the owner attached for this conversation is read unasked, by the names the
/// worker gives those files: Claude takes a rule for a path only as it is asked for and with its
/// links resolved, so the folder stands there both ways.
fn settings(session: &str) -> Value {
    let folder = vendetta_protocol_rt::agent_files();
    let real = folder
        .parent()
        .and_then(|parent| parent.canonicalize().ok());
    let real = real
        .zip(folder.file_name())
        .map(|(parent, name)| parent.join(name));
    let prefix = vendetta_protocol_rt::agent_files_prefix(ID, session);
    let mut rules: Vec<String> = [Some(folder), real]
        .into_iter()
        .flatten()
        .filter_map(|folder| Some(format!("Read(/{}/{prefix}*)", literal(folder.to_str()?))))
        .collect();
    rules.dedup();
    json!({
        "enabledPlugins": {"vendetta@skills-dir": false},
        "permissions": {"allow": rules},
    })
}

/// `path` as a rule's pattern that matches it alone.
fn literal(path: &str) -> String {
    let mut pattern = String::new();
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | '!' | '#') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

/// Of the session that started the worker, never this one's.
const NOT_ITS_OWN: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
];

pub(in crate::bridge) struct Launch {
    program: String,
    arguments: Vec<String>,
    pub(super) session: String,
    /// It goes on with a conversation there is.
    pub(super) resumed: bool,
    /// The display name passed via `--name` for a new conversation, if any.
    pub(super) name: Option<String>,
    /// The owner turned Claude's removal checks off.
    pub(super) removals_off: bool,
}

impl keep::Launch for Launch {
    fn read(program: &str, own: &[String]) -> Result<Self> {
        ensure!(
            !own.iter()
                .any(|a| a == "--settings" || a.starts_with("--settings=")),
            "[harnesses.claude] args has --settings, which an agent without a terminal can't take yet"
        );
        let mut arguments = own.to_vec();
        let named = |flags: &[&str]| {
            own.iter().enumerate().find_map(|(at, arg)| {
                if flags.contains(&arg.as_str()) {
                    own.get(at + 1).cloned()
                } else {
                    flags
                        .iter()
                        .filter(|f| f.starts_with("--"))
                        .find_map(|f| arg.strip_prefix(&format!("{f}=")).map(str::to_owned))
                }
            })
        };
        let earlier = named(&["--resume", "-r"]);
        let resumed = earlier.is_some();
        let name = (!resumed)
            .then(|| named(&["--name", "-n"]))
            .flatten()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty());
        let session = match earlier.or_else(|| named(&["--session-id"])) {
            // Resumed by its transcript, which is named by it.
            Some(session) => match session.strip_suffix(".jsonl") {
                Some(path) => path.rsplit('/').next().unwrap_or_default().to_owned(),
                None => session,
            },
            None => {
                let session = uuid(nonce()?);
                arguments.extend(["--session-id".into(), session.clone()]);
                session
            }
        };
        ensure!(valid_session(&session), "Invalid conversation");
        Ok(Self {
            program: program.to_owned(),
            removals_off: super::removals::off(own),
            arguments,
            session,
            resumed,
            name,
        })
    }

    fn check(&self) -> Result<()> {
        let said = Command::new(&self.program)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .with_context(|| format!("Start {}", self.program))?;
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        let version = said.split_whitespace().next().unwrap_or_default();
        new_enough(version).map_err(anyhow::Error::msg)
    }

    fn session(&self) -> &str {
        &self.session
    }

    fn resumed(&self) -> bool {
        self.resumed
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.arguments)
            .args(TALK)
            .arg("--settings")
            .arg(settings(&self.session).to_string())
            .env(
                "CLAUDE_AGENT_SDK_CLIENT_APP",
                concat!("vendetta/", env!("CARGO_PKG_VERSION")),
            )
            .env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1");
        for name in NOT_ITS_OWN {
            command.env_remove(name);
        }
        command
    }
}

/// Whether the Claude that answered the first request with `response` can be kept, else why not.
pub(super) fn fits(response: &Value) -> Result<(), String> {
    new_enough(response["claude_code_version"].as_str().unwrap_or("?"))
}

fn new_enough(version: &str) -> Result<(), String> {
    let mut parts = version.split('.').map_while(|part| part.parse().ok());
    let parts: [u32; 3] = std::array::from_fn(|_| parts.next().unwrap_or(0));
    if parts < OLDEST {
        let [a, b, c] = OLDEST;
        return Err(format!(
            "Claude {version} is too old to run without a terminal: it takes {a}.{b}.{c} or newer. Run `claude update`"
        ));
    }
    Ok(())
}

/// 32 random hex digits as a UUID of version 4.
fn uuid(mut random: String) -> String {
    random.replace_range(12..13, "4");
    let variant = match &random[16..17] {
        "0" | "4" | "8" | "c" => "8",
        "1" | "5" | "9" | "d" => "9",
        "2" | "6" | "a" | "e" => "a",
        _ => "b",
    };
    random.replace_range(16..17, variant);
    dashed(&random)
}
