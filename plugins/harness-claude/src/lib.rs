//! Claude Code: session roots and headers, resume arguments, transcript
//! records, progress, usage, models, slash commands, and workspace trust.
//! The Mod and its helper's bridge stay in core (`src/claude/`).

mod commands;
mod composer;
mod models;
mod usage;

pub use models::offered as offered_models;
pub use usage::{cached_account, config_root, live_limits, merge_limits};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    fs,
    io::BufRead,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::{
    Command, MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, Message, ParseContext, Plugin,
    ProgressBlocks, Reported, ResumeTarget, SessionLayout, TurnEvent, Unattended, UsageRecords,
    complete_line, header_identity, owned, resume_from_file, session_metadata, wire::AccountLimits,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, MessageImage,
    PaneTitle, ProviderId, Refusals, Runtime, Script, TitleStep,
};

/// Claude's native built-in tools, which a session profile may name.
pub const PROFILE_TOOLS: &[&str] = &[
    "Agent",
    "Artifact",
    "AskUserQuestion",
    "Bash",
    "CronCreate",
    "CronDelete",
    "CronList",
    "Edit",
    "EndConversation",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "Glob",
    "Grep",
    "ListAgents",
    "ListMcpResourcesTool",
    "LSP",
    "Monitor",
    "NotebookEdit",
    "PowerShell",
    "PushNotification",
    "Read",
    "ReadMcpResourceTool",
    "RemoteTrigger",
    "ReportFindings",
    "ScheduleWakeup",
    "SendFeedback",
    "SendMessage",
    "SendUserFile",
    "ShareOnboardingGuide",
    "Skill",
    "SubagentHandback",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskOutput",
    "TaskStop",
    "TaskUpdate",
    "TodoWrite",
    "ToolSearch",
    "WaitForMcpServers",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

pub struct Claude;

impl Plugin for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new("claude").expect("valid id"),
            name: "Claude".into(),
            icon: HarnessIcon {
                glyph: "\u{ec82}".into(), // nf-cod-claude
                fallback: "Claude".into(),
                color: "#fab387".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("../logo/light.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: vec![
                Launch,
                Transcripts,
                NativeInteraction,
                ModBridge,
                NativeReports,
                NamesAtLaunch,
                ResumesFromFile,
                ChangesModelLive,
                SessionProfiles,
                UsageLimits,
                Machines,
                Completes,
                DefersBaseline,
                TitlesPane,
                TranscriptCwd,
                RepeatsFinals,
                IdleBookkeeping,
            ],
            detect: Detect {
                names: owned(&["claude"]),
                scripts: vec![
                    Script {
                        runtime: Runtime::Node,
                        basename: "claude".into(),
                        suffix: None,
                    },
                    Script {
                        runtime: Runtime::Node,
                        basename: "cli.js".into(),
                        suffix: Some("/@anthropic-ai/claude-code/cli.js".into()),
                    },
                ],
                python_modules: Vec::new(),
                services: None,
            },
            efforts: owned(&["low", "medium", "high", "xhigh", "max"]),
            profile_tools: owned(PROFILE_TOOLS),
            refusals: Refusals {
                reset: Some(
                    "Claude conversation reset is local-only. Use /clear in the native Claude terminal. Nothing was sent."
                        .into(),
                ),
            },
            status_source: "hook".into(),
            open_transcript_prefix: None,
            // Claude leads its title with a status glyph it cycles while working.
            pane_title: PaneTitle {
                steps: vec![TitleStep::Leading {
                    chars: "✳✱✢✶✻✽·*".into(),
                    space: true,
                    repeat: true,
                }],
                generic: None,
                empty_keeps_terminal: true,
            },
        }
    }

    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        session_roots(home)
    }

    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(SessionLayout {
            suffix: format!("{id}.jsonl"),
            exact_name: true,
            max_depth: 1,
            skip_directory: Some("subagents"),
        })
    }

    fn valid_session_id(&self, id: &str) -> bool {
        is_session_id(id)
    }

    fn accepts_session_path(&self, path: &Path, id: &str) -> bool {
        accepts_session_path(path, id)
    }

    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        session_header(&mut reader, id)
    }

    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        self.verify_resume(target)?;
        resume_from_file(self.id(), target.session_file)
    }

    /// Only the exact saved transcript, still naming the saved working directory.
    fn verify_resume(&self, target: &ResumeTarget<'_>) -> Result<()> {
        ensure!(
            is_session_id(target.session_id),
            "Invalid Claude session UUID"
        );
        let (_, cwd) = session_metadata(self, Path::new(target.session_file), target.session_id)
            .context("The exact saved Claude conversation is unavailable")?;
        ensure!(
            cwd == target.cwd,
            "Saved Claude working directory does not match its transcript"
        );
        Ok(())
    }

    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &["--dangerously-skip-permissions"],
            environment: &[],
        }
    }

    fn check_profile(&self, profile: &vendetta_protocol::Profile) -> Result<()> {
        ensure!(
            profile.skills.as_ref().is_none_or(Vec::is_empty),
            "Claude skills support inheritance or [] (disable all skills and commands), not an allowlist"
        );
        Ok(())
    }

    fn profile_arguments(
        &self,
        skills: Option<&[String]>,
        tools: Option<&[String]>,
    ) -> Vec<String> {
        let mut arguments = Vec::new();
        if skills.is_some() {
            arguments.push("--disable-slash-commands".into());
        }
        if let Some(tools) = tools {
            arguments.push(format!("--tools={}", tools.join(",")));
        }
        arguments
    }

    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--effort={effort}"))
    }

    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec!["--name".into(), name.into()]
    }

    /// Vendetta launches are explicit: a new project does not stop at
    /// Claude's workspace trust dialog.
    fn prepare(&self, cwd: &Path) -> Result<()> {
        trust_workspace(cwd)
    }

    fn account(&self, transcript: &Path) -> Option<std::path::PathBuf> {
        config_root(transcript)
    }

    fn live_limits(&self, live: &vendetta_harness::wire::LiveLimits) -> AccountLimits {
        let mut merged = live.current.clone();
        if let Some((plan, cached)) = live.config.as_deref().and_then(cached_account) {
            merged.plan = merged.plan.take().or(plan);
            merge_limits(&mut merged.limits, cached);
        }
        for reading in &live.readings {
            merge_limits(&mut merged.limits, live_limits(reading));
        }
        merged
    }

    fn composer(&self, screen: &str) -> Option<bool> {
        composer::holds_text(screen)
    }

    fn models(&self, environment: &[String]) -> Vec<String> {
        vendetta_harness::config_folder(environment, "CLAUDE_CONFIG_DIR", ".claude")
            .map(|config| models::offered(&config))
            .unwrap_or_default()
    }

    /// `vendetta-harness-claude complete`, beside this program: Claude's
    /// print mode, whose streamed events it turns into plain text.
    fn complete_command(
        &self,
        request: &vendetta_harness::wire::CompleteRequest,
    ) -> Result<vendetta_harness::wire::CompleteCommand> {
        let current = std::env::current_exe()?;
        let current = current.to_string_lossy();
        let program = Path::new(current.strip_suffix(" (deleted)").unwrap_or(&current))
            .with_file_name("vendetta-harness-claude");
        let mut argv = vec![program.to_string_lossy().into_owned(), "complete".into()];
        if let Some(model) = &request.model {
            argv.extend(["--model".into(), model.clone()]);
        }
        if let Some(effort) = &request.effort {
            argv.extend(["--effort".into(), effort.clone()]);
        }
        Ok(vendetta_harness::wire::CompleteCommand {
            argv,
            env: Vec::new(),
            stdin: Some(request.prompt.clone()),
        })
    }

    /// The Mod's live list when it could be asked, else the vendored built-ins;
    /// both with the command and skill files. Commands reach Claude through
    /// its bridge, so a terminal is not needed.
    fn commands(
        &self,
        reported: Option<Vec<Reported>>,
        _terminal: bool,
        cwd: &str,
    ) -> (bool, Vec<Command>) {
        commands::list(reported, || {
            commands::discover(&commands::config_root(), cwd)
        })
    }

    fn usage(&self) -> Option<Box<dyn UsageRecords>> {
        Some(Box::<usage::Usage>::default())
    }

    fn validate_record(&self, value: Option<&Value>, session_id: &str) -> Result<()> {
        validate_record(
            value.context("Invalid Claude transcript record")?,
            session_id,
        )
    }

    fn record_id<'v>(&self, value: &'v Value) -> Option<&'v str> {
        value["uuid"].as_str()
    }

    /// Claude may repeat a final under the same UUID; this identifies it for dedupe.
    fn final_uuid<'v>(&self, value: &'v Value) -> Option<&'v str> {
        is_final(value).then(|| value["uuid"].as_str()).flatten()
    }

    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["message"]["content"], "text")
    }

    fn is_user_input(&self, value: &Value) -> bool {
        user(value)
    }

    fn is_transient_error(&self, value: &Value) -> bool {
        transient_error(value)
    }

    fn is_continuation(&self, value: &Value) -> bool {
        root(value) && value["type"] == "user" && continuation(value)
    }

    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        reminder_content(value)
    }

    fn is_final_record(&self, value: &Value) -> bool {
        is_final(value)
    }

    fn turn_event(&self, value: &Value, _offset: u64) -> TurnEvent {
        turn_event(value)
    }

    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        progress_blocks(value)
    }

    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        calls(value)
    }

    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        result_ids(value)
    }

    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        call_inputs(value)
    }

    fn steered_prompts(&self, value: &Value) -> Vec<String> {
        steered(value)
    }

    fn is_tool_result(&self, value: &Value) -> bool {
        tool_result(value)
    }

    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        parse_final(value, context.text_end)
    }

    fn parse_tool_images(
        &self,
        value: &Value,
        context: &ParseContext<'_>,
    ) -> Result<Option<Message>> {
        parse_tool_images(value, context.text_end)
    }
}

/// The folder Claude keys workspace trust on: the git root, else the folder.
fn trust_root(cwd: &Path) -> PathBuf {
    std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|root| PathBuf::from(root.trim_end_matches('\n')))
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// Accept Claude Code's workspace trust dialog for a Vendetta launch, the
/// documented `projects[root].hasTrustDialogAccepted` entry in `~/.claude.json`.
/// Writes under Claude's own `<file>.lock` directory; any failure leaves the
/// dialog to Claude.
pub fn trust_workspace(cwd: &Path) -> Result<()> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .context("Missing home directory")?
        .join(".claude.json");
    trust(&config, &trust_root(cwd))
}

fn trust(config: &Path, root: &Path) -> Result<()> {
    let root = root.to_str().context("Non-UTF8 project path")?;
    let lock = config.with_extension("json.lock");
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Err(error) = fs::create_dir(&lock) {
        ensure!(
            error.kind() == std::io::ErrorKind::AlreadyExists && Instant::now() < deadline,
            "Claude configuration is locked"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = (|| -> Result<()> {
        let mut value: Value = serde_json::from_slice(&fs::read(config)?)?;
        let projects = value
            .as_object_mut()
            .context("Invalid Claude configuration")?
            .entry("projects")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude projects")?;
        let project = projects
            .entry(root)
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude project entry")?;
        if project.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        let mode = fs::metadata(config)?.permissions().mode();
        let temporary = config.with_extension("json.vendetta");
        fs::write(&temporary, serde_json::to_vec_pretty(&value)?)?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
        fs::rename(&temporary, config)?;
        Ok(())
    })();
    let _ = fs::remove_dir(&lock);
    result
}

fn session_roots(home: Option<&Path>) -> Vec<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".claude")))
        .map(|root| root.join("projects"))
        .into_iter()
        .collect()
}

pub fn is_session_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// Claude root transcripts use an exact UUID filename, never a subagent path.
fn accepts_session_path(path: &Path, id: &str) -> bool {
    path.file_stem().and_then(|stem| stem.to_str()) == Some(id)
        && path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
        && !path
            .components()
            .any(|part| part.as_os_str() == "subagents")
}

fn session_header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    if !id.is_empty() && !is_session_id(id) {
        return None;
    }
    for _ in 0..256 {
        let line = complete_line(reader)?;
        let record: serde_json::Value = serde_json::from_str(&line).ok()?;
        if record.get("sessionId").is_some_and(|saved| {
            saved
                .as_str()
                .is_none_or(|saved| !is_session_id(saved) || (!id.is_empty() && saved != id))
        }) || record
            .get("isSidechain")
            .is_some_and(|sidechain| sidechain != false)
        {
            return None;
        }
        // Claude adds metadata record types over time (for example
        // last-prompt); only conversation messages establish identity.
        match record["type"].as_str()? {
            "user" | "assistant" if record["isSidechain"] == false => {
                let saved_id = record["sessionId"].as_str()?;
                let cwd = record["cwd"].as_str()?;
                return header_identity(saved_id, cwd, id, is_session_id);
            }
            "user" | "assistant" => return None,
            _ => continue,
        }
    }
    None
}

// Claude's queue records are not input boundaries. Tool results are persisted
// as user messages too; only real root text/image input opens a turn.
fn root(value: &Value) -> bool {
    value["isSidechain"] == false
        && value["sessionId"].as_str().is_some_and(|id| !id.is_empty())
        && value["uuid"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

fn user(value: &Value) -> bool {
    root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && !continuation(value)
        && (value["message"]["content"].is_string()
            || value["message"]["content"]
                .as_array()
                .is_some_and(|blocks| {
                    !blocks.is_empty()
                        && blocks
                            .iter()
                            .all(|block| matches!(block["type"].as_str(), Some("text" | "image")))
                }))
}

/// An API error that ended the turn but may clear on its own; the mod may continue the turn.
fn transient_error(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["isApiErrorMessage"] == true
        && matches!(value["error"].as_str(), Some("server_error" | "overloaded"))
}

/// The mod's own prompt that continues such a turn; not the user's input.
fn continuation(value: &Value) -> bool {
    let origin = &value["origin"];
    origin["kind"] == "plugin" && origin["name"] == "vendetta" && origin["asUser"] != true
}

fn tool_result(value: &Value) -> bool {
    root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(tool_block))
}

/// The line Claude Code, and the Mod's held prompts, put before a prompt
/// that joins a tool result mid-turn.
const STEERED: &str = "The user sent a new message while you were working:\n";

/// The prompts a root tool result carries, delivered mid-turn.
fn steered(value: &Value) -> Vec<String> {
    if !tool_result(value) {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str()?.strip_prefix(STEERED))
        .map(str::trim)
        // Tagged input, such as another session's message, is not a prompt.
        .filter(|text| !text.is_empty() && !text.starts_with('<'))
        .map(str::to_owned)
        .collect()
}

fn tool_block(block: &Value) -> bool {
    block["type"] == "tool_result"
        && block["tool_use_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

fn parse_tool_images(value: &Value, text_end: usize) -> Result<Option<Message>> {
    let blocks = value["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| tool_block(block))
        .filter_map(|block| block["content"].as_array())
        .flatten();
    parse_content(value, blocks, text_end, false)
}

fn is_final(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["message"]["role"] == "assistant"
        && matches!(
            value["message"]["stop_reason"].as_str(),
            Some("end_turn" | "stop_sequence" | "max_tokens")
        )
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| !blocks.iter().any(|block| block["type"] == "tool_use"))
}

// Validate each newly consumed record; never rescan an unbounded history or
// infer ownership from the filename alone.
fn validate_record(value: &Value, session_id: &str) -> Result<()> {
    ensure!(
        value["sessionId"]
            .as_str()
            .is_none_or(|id| id == session_id),
        "Claude record belongs to another session"
    );
    if matches!(value["type"].as_str(), Some("user" | "assistant")) && value["isSidechain"] != true
    {
        ensure!(
            root(value) && value["sessionId"] == session_id,
            "Claude root record has no exact identity"
        );
    }
    Ok(())
}

pub fn parse_final(value: &Value, text_end: usize) -> Result<Option<Message>> {
    if !is_final(value) {
        return Ok(None);
    }
    parse_content(
        value,
        value["message"]["content"].as_array().unwrap().iter(),
        text_end,
        true,
    )
}

fn parse_content<'a>(
    value: &Value,
    content: impl Iterator<Item = &'a Value> + Clone,
    text_end: usize,
    include_text: bool,
) -> Result<Option<Message>> {
    let text = if include_text {
        content
            .clone()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<String>()
    } else {
        String::new()
    };
    let image_count = content
        .clone()
        .filter(|block| block["type"] == "image")
        .count();
    ensure!(
        image_count <= MAX_IMAGES,
        "Claude message exceeds the ten-image limit"
    );
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    let mut images = Vec::new();
    if text_end != 0 && text.len() <= text_end {
        for block in content.filter(|block| block["type"] == "image") {
            let source = &block["source"];
            ensure!(
                source["type"] == "base64",
                "Unsupported Claude image source"
            );
            let mime = source["media_type"]
                .as_str()
                .context("Claude image has no media type")?;
            ensure!(
                matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
                "Claude image must be JPEG, PNG, or WebP"
            );
            let data = source["data"]
                .as_str()
                .context("Claude image has no data")?;
            ensure!(
                !data.is_empty() && data.len() <= MAX_IMAGE_BASE64_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            let bytes = STANDARD
                .decode(data)
                .context("Invalid Claude image base64")?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            images.push(MessageImage {
                mime_type: mime.to_owned(),
                data: data.to_owned(),
            });
        }
    }
    Ok(Some(Message {
        id: value["uuid"].as_str().unwrap().to_owned(),
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    }))
}

/// The user-input content of a record, for reminder association.
fn reminder_content(value: &Value) -> Option<&Value> {
    user(value).then(|| &value["message"]["content"])
}

/// Association with a turn: a real user record opens it, a final answer closes it.
fn turn_event(value: &Value) -> TurnEvent {
    if !root(value) {
        TurnEvent::None
    } else if user(value) {
        value["uuid"]
            .as_str()
            .map_or(TurnEvent::None, |uuid| TurnEvent::Opened(uuid.to_owned()))
    } else if is_final(value) && !transient_error(value) {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// Assistant commentary and final answers carry progress; tool-use turns are commentary.
fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
    if !(root(value) && value["type"] == "assistant" && value["message"]["role"] == "assistant") {
        return None;
    }
    let blocks = value["message"]["content"].as_array()?;
    let commentary = value["message"]["stop_reason"] == "tool_use";
    if !is_final(value) && !commentary {
        return None;
    }
    Some(ProgressBlocks {
        blocks,
        text_type: "text",
        thinking_type: "thinking",
        thinking_field: "thinking",
        commentary,
    })
}

/// Tool-use IDs a tool-result record answers.
fn result_ids(value: &Value) -> Vec<&str> {
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| tool_block(block))
        .filter_map(|block| block["tool_use_id"].as_str())
        .collect()
}

/// Tool calls of an assistant record as `(id, input)`.
fn call_inputs(value: &Value) -> Vec<(&str, &Value)> {
    if value["type"] != "assistant" {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| Some((block["id"].as_str()?, &block["input"])))
        .collect()
}

/// The root agent's tool calls; a subagent's stay with the subagent.
fn calls(value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    if !(root(value) && value["type"] == "assistant" && value["message"]["role"] == "assistant") {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| {
            Some((
                block["id"].as_str(),
                block["name"].as_str()?,
                &block["input"],
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_conforms() {
        use vendetta_harness::conformance::{Fixtures, run};
        run(
            &Claude,
            &Fixtures {
                agents: &[
                    ("claude", b"claude\0"),
                    (
                        "node",
                        b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0",
                    ),
                    ("node", b"node\0/home/me/.local/bin/claude\0--resume\0"),
                ],
                not_agents: &[
                    ("node", b"node\0/srv/app/cli.js\0"),
                    ("python3", b"python3\0/home/me/.local/bin/claude\0"),
                    ("bash", b"bash\0-c\0claude\0"),
                ],
                pane_titles: &[
                    ("✳ Fix the login form", None, "", "", "Fix the login form"),
                    ("✻ Fix the login form", None, "", "", "Fix the login form"),
                    ("· Fix the login form", None, "", "", "Fix the login form"),
                    ("✳ ✢ Twice", None, "", "", "Twice"),
                    ("✳", None, "", "", "✳"),
                    ("*nix tools", None, "", "", "*nix tools"),
                    ("Fix ✳ glyphs", None, "", "", "Fix ✳ glyphs"),
                    ("  Plain  ", Some("Named"), "app", "/w/app", "Plain"),
                ],
                ..Default::default()
            },
        );
    }

    #[test]
    fn profiles_inherit_or_disable_skills_but_never_list_them() {
        let profile = |skills: Option<&[&str]>| vendetta_protocol::Profile {
            name: "p".into(),
            description: String::new(),
            provider: ProviderId::new("claude").unwrap(),
            skills: skills.map(owned),
            tools: Some(owned(PROFILE_TOOLS)),
            model: None,
        };
        assert!(Claude.check_profile(&profile(None)).is_ok());
        assert!(Claude.check_profile(&profile(Some(&[]))).is_ok());
        assert!(Claude.check_profile(&profile(Some(&["review"]))).is_err());
    }

    #[test]
    fn a_rewrite_runs_its_own_complete_beside_this_program() {
        let command = Claude
            .complete_command(&vendetta_harness::wire::CompleteRequest {
                prompt: "Rewrite this".into(),
                effort: Some("low".into()),
                model: Some("haiku".into()),
            })
            .unwrap();
        let program = std::path::Path::new(&command.argv[0]);
        assert_eq!(program.file_name().unwrap(), "vendetta-harness-claude");
        assert_eq!(program.parent(), std::env::current_exe().unwrap().parent());
        assert_eq!(
            command.argv[1..],
            ["complete", "--model", "haiku", "--effort", "low"]
        );
        assert_eq!(command.stdin.as_deref(), Some("Rewrite this"));
    }

    #[test]
    fn a_launch_names_its_conversation() {
        assert_eq!(
            Claude.name_arguments("Gym refund"),
            ["--name", "Gym refund"]
        );
    }

    #[test]
    fn trust_marks_only_the_root_and_keeps_everything_else() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join(".claude.json");
        fs::write(&config, r#"{"other":1,"projects":{"/a":{"x":2}}}"#).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        trust(&config, Path::new("/a")).unwrap();
        trust(&config, Path::new("/b")).unwrap();
        let value: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(value["other"], 1);
        assert_eq!(value["projects"]["/a"]["x"], 2);
        assert_eq!(value["projects"]["/a"]["hasTrustDialogAccepted"], true);
        assert_eq!(value["projects"]["/b"]["hasTrustDialogAccepted"], true);
        assert_eq!(
            fs::metadata(&config).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!config.with_extension("json.lock").exists());
        // While Claude holds its lock, the dialog is left to Claude.
        fs::create_dir(config.with_extension("json.lock")).unwrap();
        assert!(trust(&config, Path::new("/c")).is_err());
    }
}
