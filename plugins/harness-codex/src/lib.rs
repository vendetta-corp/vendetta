//! Codex: session roots and headers, resume arguments, transcript records,
//! progress, models, and slash commands.

mod blocker;
mod commands;
mod hooks;
mod models;
mod status;
mod subagents;
mod usage;

use anyhow::Result;
use serde_json::Value;
use std::{
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    Command, HookSettings, HookStatus, Message, ParseContext, Plugin, ProgressBlocks, Reported,
    ResumeTarget, SessionLayout, TurnEvent, Unattended, UsageRecords, complete_line, fallback_id,
    header_identity, safe_session_id,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, PaneTitle,
    ProviderId, TitleStep,
};

pub struct Codex;

impl Plugin for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::new(status::Rollout::default()))
    }

    fn hook_settings(&self) -> Option<HookSettings> {
        Some(hooks::SETTINGS)
    }

    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }

    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        let thread = std::env::var("CODEX_THREAD_ID").ok();
        hooks::status(event, value, thread.as_deref())
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new("codex").expect("valid id"),
            name: "Codex".into(),
            icon: HarnessIcon {
                glyph: "\u{ec81}".into(), // nf-cod-openai
                fallback: "Codex".into(),
                color: "#cba6f7".into(),
                large_glyph: true,
                logo: Some(Logo {
                    svg: include_str!("../logo/light.svg").into(),
                    svg_dark: Some(include_str!("../logo/dark.svg").into()),
                }),
            },
            capabilities: vec![
                Launch,
                Transcripts,
                UsageLimits,
                Sandboxes,
                Completes,
                ConversationTitles,
                TranscriptStatus,
                IndexTitles,
                ReadsSinceStart,
                LaunchInstructions,
                // Its SessionStart hook runs with its first prompt.
                IdleUntilRecorded,
            ],
            detect: Detect {
                names: vendetta_harness::owned(&["codex"]),
                ..Detect::default()
            },
            efforts: vendetta_harness::owned(&["minimal", "low", "medium", "high", "xhigh"]),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "hook".into(),
            logins: vec![vendetta_protocol::LoginProvider::Codex],
            open_transcript_prefix: Some("rollout-".into()),
            // A spinner over a generic name is no title: the conversation's is.
            pane_title: PaneTitle {
                steps: vec![TitleStep::Spinner],
                generic: Some(vendetta_harness::owned(&["codex", "omp"])),
                empty_keeps_terminal: false,
            },
        }
    }

    /// The session index beside `sessions/`, or with no transcript, its home's.
    fn title_index(&self, transcript: Option<&Path>) -> Option<PathBuf> {
        let home = match transcript {
            Some(transcript) => transcript
                .ancestors()
                .find(|ancestor| {
                    ancestor
                        .file_name()
                        .is_some_and(|name| name == "sessions" || name == "archived_sessions")
                })?
                .parent()?
                .to_owned(),
            None => std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
                }),
        };
        Some(home.join("session_index.jsonl"))
    }

    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|home| home.join(".codex")))
            .into_iter()
            .flat_map(|root| [root.join("sessions"), root.join("archived_sessions")])
            .collect()
    }

    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(SessionLayout {
            suffix: format!("-{id}.jsonl"),
            exact_name: false,
            max_depth: 3,
            skip_directory: None,
        })
    }

    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        let header: Value = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        if header["type"] != "session_meta" {
            return None;
        }
        let metadata = &header["payload"];
        header_identity(
            metadata["id"].as_str()?,
            metadata["cwd"].as_str()?,
            id,
            safe_session_id,
        )
    }

    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["resume", target.session_id])
    }

    /// Codex adds `developer_instructions` to every turn's context, so they
    /// outlast compaction.
    fn instructions_arguments(&self, text: &str) -> Vec<String> {
        vec![
            "-c".into(),
            // A JSON string is a TOML basic string: Codex reads `-c` values as TOML.
            format!(
                "developer_instructions={}",
                serde_json::Value::String(text.to_owned())
            ),
        ]
    }

    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--config=model_reasoning_effort=\"{effort}\""))
    }

    /// A sandbox's Codex runs Vendetta's hooks, which no one is there to trust.
    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &[
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ],
            environment: &[],
        }
    }

    /// Codex's picker shows each model by its slug.
    fn models(&self, environment: &[String]) -> Vec<vendetta_harness::wire::OfferedModel> {
        vendetta_harness::config_folder(environment, "CODEX_HOME", ".codex")
            .map(|home| models::listed(&home))
            .unwrap_or_default()
            .into_iter()
            .map(vendetta_harness::wire::OfferedModel::named_by_id)
            .collect()
    }

    /// `codex exec`, ephemeral, without the user's config or rules, read-only,
    /// the prompt on standard input.
    fn complete_command(
        &self,
        request: &vendetta_harness::wire::CompleteRequest,
    ) -> Result<vendetta_harness::wire::CompleteCommand> {
        let mut argv = vendetta_harness::wire::program_or(&request.program, "codex");
        argv.extend(
            [
                "exec",
                "--ephemeral",
                "--ignore-user-config",
                "--ignore-rules",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
            ]
            .map(str::to_owned),
        );
        if let Some(effort) = &request.effort {
            argv.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
        }
        if let Some(model) = &request.model {
            argv.extend(["-m".into(), model.clone()]);
        }
        argv.push("-".into());
        Ok(vendetta_harness::wire::CompleteCommand {
            argv,
            env: Vec::new(),
            stdin: Some(request.prompt.clone()),
        })
    }

    /// Codex has no live list; its built-ins are typed into its terminal.
    fn commands(
        &self,
        _reported: Option<Vec<Reported>>,
        terminal: bool,
        _cwd: &str,
    ) -> (bool, Vec<Command>) {
        (
            false,
            if terminal {
                commands::list()
            } else {
                Vec::new()
            },
        )
    }

    fn usage(&self) -> Option<Box<dyn UsageRecords>> {
        Some(Box::<usage::Usage>::default())
    }

    fn record_id<'v>(&self, value: &'v Value) -> Option<&'v str> {
        value["payload"]["id"]
            .as_str()
            .or_else(|| value["id"].as_str())
    }

    /// Its `user_message` event.
    fn user_text(&self, value: &Value) -> Option<String> {
        (value["type"] == "event_msg" && value["payload"]["type"] == "user_message")
            .then(|| value["payload"]["message"].as_str().map(str::to_owned))
            .flatten()
    }

    /// Its `user_message` event, never the instructions it logs as user messages.
    fn is_user_input(&self, value: &Value) -> bool {
        value["type"] == "event_msg" && value["payload"]["type"] == "user_message"
    }

    /// It logs each prompt twice; the event is the one without injected context.
    fn is_logged_prompt(&self, value: &Value) -> bool {
        value["type"] == "event_msg"
    }

    /// It sends a call's arguments as JSON text.
    fn subagents(
        &self,
        session_id: &str,
        transcript: &Path,
    ) -> Vec<vendetta_harness::native::Subagent> {
        subagents::running(self, session_id, transcript)
    }

    fn call_input<'v>(&self, input: &'v Value) -> std::borrow::Cow<'v, Value> {
        input
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .filter(Value::is_object)
            .map_or(std::borrow::Cow::Borrowed(input), std::borrow::Cow::Owned)
    }

    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        if value["type"] == "response_item"
            && value["payload"]["type"] == "message"
            && value["payload"]["role"] == "user"
        {
            Some(&value["payload"]["content"])
        } else if value["type"] == "event_msg" && value["payload"]["type"] == "user_message" {
            Some(&value["payload"]["message"])
        } else {
            None
        }
    }

    fn is_final_record(&self, value: &Value) -> bool {
        value["payload"]["role"] == "assistant" && value["payload"]["phase"] == "final_answer"
    }

    fn turn_event(&self, value: &Value, _offset: u64) -> TurnEvent {
        let payload = &value["payload"];
        if value["type"] == "turn_context"
            || (value["type"] == "event_msg"
                && matches!(
                    payload["type"].as_str(),
                    Some("task_started" | "turn_started")
                ))
        {
            payload["turn_id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
                .map_or(TurnEvent::None, |id| TurnEvent::Opened(id.to_owned()))
        } else if (value["type"] == "event_msg"
            && matches!(
                payload["type"].as_str(),
                Some("task_complete" | "task_completed" | "turn_completed" | "turn_aborted")
            ))
            || (value["type"] == "response_item"
                && payload["type"] == "message"
                && payload["role"] == "assistant"
                && payload["phase"] == "final_answer")
        {
            TurnEvent::Closed
        } else {
            TurnEvent::None
        }
    }

    /// Readable reasoning summaries and commentary messages; encrypted reasoning is never eligible.
    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        if value["type"] != "response_item" {
            return None;
        }
        let message = &value["payload"];
        if message["type"] == "reasoning" {
            Some(ProgressBlocks {
                blocks: message["summary"].as_array()?,
                text_type: "",
                thinking_type: "summary_text",
                thinking_field: "text",
                commentary: false,
            })
        } else if message["type"] == "message"
            && message["role"] == "assistant"
            && message["phase"] == "commentary"
        {
            Some(ProgressBlocks {
                blocks: message["content"].as_array()?,
                text_type: "output_text",
                thinking_type: "",
                thinking_field: "text",
                commentary: true,
            })
        } else {
            None
        }
    }

    /// A record that is itself a tool call: function, custom tool, or local shell.
    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        let call = &value["payload"];
        if value["type"] != "response_item" {
            return Vec::new();
        }
        let id = call["call_id"].as_str();
        match call["type"].as_str() {
            Some("function_call") => call["name"]
                .as_str()
                .map(|name| (id, name, &call["arguments"])),
            Some("custom_tool_call") => {
                call["name"].as_str().map(|name| (id, name, &call["input"]))
            }
            Some("local_shell_call") => Some((id, "shell", &call["action"]["command"])),
            _ => None,
        }
        .into_iter()
        .collect()
    }

    /// The tool call a tool-output record answers.
    fn answered<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        let output = &value["payload"];
        if value["type"] != "response_item"
            || !matches!(
                output["type"].as_str(),
                Some("function_call_output" | "custom_tool_call_output")
            )
        {
            return Vec::new();
        }
        output["call_id"].as_str().into_iter().collect()
    }

    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        Ok(parse_final(value, context.line_start, context.line_hash))
    }
}

fn parse_final(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    if value["type"] != "response_item" {
        return None;
    }
    let payload = &value["payload"];
    if payload["type"] != "message"
        || payload["role"] != "assistant"
        || payload["phase"] != "final_answer"
    {
        return None;
    }
    let text = payload["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "output_text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let id = payload["id"]
        .as_str()
        .or_else(|| value["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_id("codex", line_start, line_hash));
    Some(Message {
        id,
        text,
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    })
}

/// Codex's agents: their state, conversations, usage, and launches.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
