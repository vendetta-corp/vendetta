//! Starting a headless Claude: its arguments and environment, and what is said when it can't run.

use super::super::{nonce, valid_session};
use super::pipes::Pipes;
use super::turns::dashed;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, process::CommandExt},
    },
    process::{Child, Command},
};
use vendetta_harness::native;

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
    // Our Mod alone stays out: the keeper is its helper here.
    "--settings",
    r#"{"enabledPlugins":{"vendetta@skills-dir":false}}"#,
];

/// Of the session or terminal that started the worker, never this one's.
const NOT_ITS_OWN: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "TMUX",
    "TMUX_PANE",
    "KITTY_PID",
    "KITTY_WINDOW_ID",
];

pub(super) struct Launch {
    program: String,
    arguments: Vec<String>,
    pub(super) session: String,
    /// It goes on with a conversation there is.
    pub(super) resumed: bool,
    /// The display name passed via `--name` for a new conversation, if any.
    pub(super) name: Option<String>,
}

impl Launch {
    /// Of `[--] [env [--] NAME=VALUE…]… PROGRAM ARGUMENT…`, as the worker launches an agent. The
    /// environment becomes this process's: the keeper reads Claude's folder by it too.
    pub(super) fn read(arguments: &[String]) -> Result<Self> {
        let mut rest = arguments;
        while let [first, after @ ..] = rest {
            match first.split_once('=') {
                Some((name, value)) => {
                    ensure!(!name.is_empty(), "Invalid environment");
                    // SAFETY: nothing else runs in this process yet.
                    unsafe { std::env::set_var(name, value) };
                }
                None if first == "env" || first == "--" => {}
                None => break,
            }
            rest = after;
        }
        let (program, own) = rest.split_first().context("keep takes Claude's command")?;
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
            program: program.clone(),
            arguments,
            session,
            resumed,
            name,
        })
    }

    /// Refuses, before anything is stopped for it, what [`Self::start`] would not run.
    pub(super) fn check(&self) -> Result<()> {
        let said = Command::new(&self.program)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .with_context(|| format!("Start {}", self.program))?;
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        let version = said.split_whitespace().next().unwrap_or_default();
        new_enough(version).map_err(anyhow::Error::msg)
    }

    /// Claude, on `pipes`, and what it writes to stderr: a file no folder names, so its words end
    /// with it.
    pub(super) fn start(&self, pipes: &Pipes) -> Result<(Child, File)> {
        let path = native::keep_directory().join(format!("{}.err", nonce()?));
        let errors = File::options()
            .read(true)
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        std::fs::remove_file(&path)?;
        let (input, output) = pipes.ends()?;
        let mut command = Command::new(&self.program);
        command
            .args(&self.arguments)
            .args(TALK)
            .env(
                "CLAUDE_AGENT_SDK_CLIENT_APP",
                concat!("vendetta/", env!("CARGO_PKG_VERSION")),
            )
            .env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
            .stdin(input)
            .stdout(output)
            .stderr(errors.try_clone()?)
            .process_group(0);
        for name in NOT_ITS_OWN {
            command.env_remove(name);
        }
        let child = command
            .spawn()
            .with_context(|| format!("Start {}", self.program))?;
        Ok((child, errors))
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

/// The last line of what an ended Claude wrote to `errors`.
pub(super) fn why_it_ended(mut errors: File) -> Option<String> {
    let end = errors.seek(SeekFrom::End(0)).ok()?;
    errors
        .seek(SeekFrom::Start(end.saturating_sub(4096)))
        .ok()?;
    let mut said = Vec::new();
    errors.read_to_end(&mut said).ok()?;
    let said = String::from_utf8_lossy(&said);
    let line = said.lines().rev().find(|line| !line.trim().is_empty())?;
    let line: String = line.trim().chars().filter(|c| !c.is_control()).collect();
    Some(format!(
        "Claude ended as it started: {}",
        line.chars().take(300).collect::<String>()
    ))
}

/// Lets go of the output and errors of whoever started this keeper, who waits for their end.
pub(super) fn let_go() -> Result<()> {
    let nothing = File::options().write(true).open("/dev/null")?;
    for fd in [1, 2] {
        // SAFETY: both are open descriptors of this process.
        ensure!(
            unsafe { libc::dup2(nothing.as_raw_fd(), fd) } == fd,
            "The keeper holds on to its starter's output"
        );
    }
    Ok(())
}
