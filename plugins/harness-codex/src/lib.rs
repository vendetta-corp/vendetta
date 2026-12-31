//! Codex: session roots and headers, resume arguments, transcript records,
//! progress, models, and slash commands.

mod commands;
mod composer;
mod defaults;
mod field;
mod hooks;
mod models;
mod pictures;
mod questions;
mod quiet;
mod server;
mod shown;
mod status;
mod subagents;
mod tools;
mod usage;
mod view;

use anyhow::Result;
use serde_json::Value;
use std::{
    borrow::Cow,
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    Command, HiddenInput, HookSettings, HookStatus, Message, OtherForm, ParseContext, Plugin,
    ProgressBlocks, Reported, ResumeTarget, SessionLayout, TurnEvent, Unattended, UsageRecords,
    complete_line, fallback_id, header_identity, safe_session_id,
    wire::{Asks, Decided, DecidedBy},
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, PaneTitle,
    ProviderId, Services, SharedServer, TitleStep,
};

pub struct Codex;

/// The id of the conversation a tool runs for, in its environment.
const THREAD_VARIABLE: &str = "CODEX_THREAD_ID";

impl Plugin for Codex {
    fn tools_home(&self) -> Result<std::path::PathBuf> {
        tools::home()
    }

    fn tools_register(
        &self,
        request: &vendetta_harness::wire::RegisterRequest,
    ) -> Result<vendetta_harness::wire::Registered> {
        tools::register(&tools::home()?, request)
    }

    fn tools_import(
        &self,
        request: &vendetta_harness::wire::ImportRequest,
    ) -> Result<vendetta_harness::wire::Imported> {
        tools::import(&tools::home()?, request)
    }

    fn id(&self) -> &'static str {
        "codex"
    }

    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::new(status::Rollout::default()))
    }

    fn hook_settings(&self) -> Option<HookSettings> {
        Some(hooks::SETTINGS)
    }

    fn holds(
        &self,
        screen: &vendetta_harness::native::Drawn,
        text: &str,
    ) -> Option<vendetta_harness::native::Holds> {
        composer::holds(screen, text)
    }

    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        let thread = std::env::var(THREAD_VARIABLE).ok();
        hooks::status(event, value, thread.as_deref())
    }

    fn clients(
        &self,
        query: &vendetta_harness::wire::ClientsQuery,
    ) -> Result<vendetta_harness::wire::Clients> {
        server::clients(query)
    }

    fn end_turn(&self, turn: &vendetta_harness::wire::SharedTurn) -> Result<()> {
        server::end_turn(turn)
    }

    fn prompt(
        &self,
        prompt: &vendetta_harness::wire::SharedPrompt,
    ) -> Result<vendetta_harness::wire::Took> {
        server::prompt(prompt)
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
                TerminalHolds,
                NamesMessages,
            ],
            detect: Detect {
                names: vendetta_harness::owned(&["codex"]),
                // `codex app-server`: the server its terminals share, what
                // keeps it up to date, or an editor's.
                services: Some(Services {
                    commands: vendetta_harness::owned(&["app-server"]),
                    ends: vendetta_harness::owned(&["--", "--help", "-h", "--version", "-V"]),
                    value_options: vendetta_harness::owned(&[
                        "-c", "-i", "-m", "-p", "-s", "-C", "-a",
                    ]),
                    switches: vendetta_harness::owned(&[
                        "--strict-config",
                        "--oss",
                        "--approve-for-me",
                        "--dangerously-bypass-approvals-and-sandbox",
                        "--dangerously-bypass-hook-trust",
                        "--search",
                        "--no-alt-screen",
                        "--no-daemon",
                    ]),
                    ..Services::default()
                }),
                shared_server: Some(SharedServer {
                    session_variable: THREAD_VARIABLE.into(),
                    recorded: false,
                }),
                ..Detect::default()
            },
            efforts: vendetta_harness::owned(&["minimal", "low", "medium", "high", "xhigh"]),
            short_flags: [("--model", "-m"), ("--config", "-c")]
                .map(|(long, short)| (long.into(), short.into()))
                .into(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "hook".into(),
            logins: vec![vendetta_protocol::LoginProvider::Codex],
            open_transcript_prefix: Some("rollout-".into()),
            // A spinner over a generic name is no title: the conversation's is.
            pane_title: PaneTitle {
                steps: vec![
                    // While it listens, then while it asks.
                    TitleStep::Leading {
                        chars: "●".into(),
                        space: true,
                        repeat: false,
                    },
                    TitleStep::Prefix {
                        any: vendetta_harness::owned(&[
                            "[ ! ] Action Required | ",
                            "[ . ] Action Required | ",
                            "[ ! ] Action Required",
                            "[ . ] Action Required",
                        ]),
                    },
                    TitleStep::Spinner,
                ],
                generic: Some(vendetta_harness::owned(&["codex", "omp"])),
                empty_keeps_terminal: false,
                asking: vendetta_harness::owned(&[
                    "[ ! ] Action Required",
                    "[ . ] Action Required",
                ]),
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
    fn models(
        &self,
        request: &vendetta_harness::wire::ModelsRequest,
    ) -> Vec<vendetta_harness::wire::OfferedModel> {
        models::offered(request)
            .into_iter()
            .map(vendetta_harness::wire::OfferedModel::named_by_id)
            .collect()
    }

    fn start_defaults(
        &self,
        request: &vendetta_harness::wire::DefaultsRequest,
    ) -> Vec<vendetta_harness::wire::StartDefault> {
        defaults::of(request)
    }

    fn sign_in(
        &self,
        request: &vendetta_harness::wire::ModelsRequest,
    ) -> vendetta_harness::wire::SignIn {
        models::sign_in(request)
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
            .or_else(|| Some(questions::aside(value)?.0))
            .or_else(|| value["id"].as_str())
    }

    fn user_text(&self, value: &Value) -> Option<String> {
        prompt_text(prompt(value)?)
    }

    /// Codex then puts what it had not read back in its composer, or forgets it.
    fn stops_turn(&self, value: &Value) -> bool {
        value["type"] == "event_msg" && value["payload"]["type"] == "turn_aborted"
    }

    /// Esc has a turn end at once for all that waited behind it.
    fn joins_queued(&self) -> bool {
        true
    }

    /// All of it, also what begins as a tag does: context is never in a prompt's event.
    fn history_text(&self, value: &Value) -> Option<String> {
        let text = self.user_text(value)?;
        Some(questions::answered(&text).unwrap_or(text))
    }

    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        if questions::aside(value).is_some() {
            (&value["payload"]["item"]["content"], "Text")
        } else {
            (&value["payload"]["content"], "output_text")
        }
    }

    /// The prompt's event, never the instructions it logs as user messages.
    fn is_user_input(&self, value: &Value) -> bool {
        prompt(value).is_some()
    }

    fn hidden_input(&self, value: &Value) -> Option<HiddenInput> {
        let event = &value["payload"];
        if value["type"] != "event_msg" {
            return None;
        }
        match event["type"].as_str()? {
            "turn_aborted" if event["reason"] == "interrupted" => Some(HiddenInput::Interrupt),
            // A turn's prompt follows where it has one; a review's or a goal's has none.
            "task_started" | "turn_started" => Some(HiddenInput::Wake),
            _ => None,
        }
    }

    /// What Codex tells the agent it logs as a user message with a tag of its own.
    fn goes_on(&self, value: &Value) -> bool {
        const TAGS: [&str; 3] = [
            "<codex_internal_context",
            "<hook_prompt",
            "<subagent_notification",
        ];
        let message = &value["payload"];
        value["type"] == "response_item"
            && message["type"] == "message"
            && message["role"] == "user"
            && message["content"].as_array().is_some_and(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| block["text"].as_str())
                    .any(|text| TAGS.iter().any(|tag| text.starts_with(tag)))
            })
    }

    fn is_error(&self, value: &Value) -> bool {
        value["type"] == "event_msg" && value["payload"]["type"] == "error"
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
        } else {
            prompt(value)
        }
    }

    /// Also what it says beside its turn, which goes on.
    fn is_final_record(&self, value: &Value) -> bool {
        (value["payload"]["role"] == "assistant" && value["payload"]["phase"] == "final_answer")
            || questions::aside(value).is_some()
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

    fn keeps_log(&self) -> bool {
        true
    }

    /// Its rollout, and those of the sub-agents it spawned.
    fn session_files(&self, transcript: &Path, id: &str) -> (PathBuf, Vec<PathBuf>) {
        subagents::files(transcript, id)
    }

    fn quiet(&self, value: &Value) -> bool {
        quiet::quiet(value)
    }

    fn prompt_images(
        &self,
        value: &Value,
        _context: &ParseContext<'_>,
        before: &dyn Fn() -> Option<Value>,
    ) -> Result<Vec<vendetta_protocol::MessageImage>> {
        Ok(pictures::of_prompt(value, before))
    }

    /// The `clientUserMessageId` a turn was started with: ours, or that of a terminal, which names
    /// what is typed there since 0.180. A chat begun before items were recorded, or forked from
    /// one, goes on with the older event.
    fn given_name(&self, value: &Value) -> Option<String> {
        prompt(value)?;
        let event = &value["payload"];
        let name = event["item"]["client_id"].as_str();
        let name = name.or_else(|| event["client_id"].as_str())?;
        (!name.is_empty() && name.len() <= MAX_MESSAGE_ID_BYTES).then(|| name.to_owned())
    }

    /// The owner's `!` line, which Codex runs and tells the agent of.
    fn other_forms(&self, value: &Value) -> Vec<OtherForm> {
        let message = &value["payload"];
        if value["type"] != "response_item"
            || message["type"] != "message"
            || message["role"] != "user"
        {
            return Vec::new();
        }
        let blocks = message["content"].as_array().into_iter().flatten();
        let ran = blocks.filter_map(|block| {
            let ran = block["text"]
                .as_str()?
                .strip_prefix("<user_shell_command>")?;
            let (command, _) = ran.split_once("<command>")?.1.split_once("</command>")?;
            Some(OtherForm::Command(format!("!{}", command.trim())))
        });
        ran.collect()
    }

    fn asks(&self, name: &str) -> Option<Asks> {
        questions::asks(name).then_some(Asks::Question)
    }

    fn asked(&self, name: &str, input: &Value) -> Option<String> {
        self.asks(name)?;
        questions::asked(input)
    }

    fn answer(&self, value: &Value, id: &str) -> Option<String> {
        questions::answer(&self.result_text(value, id)?)
    }

    /// Only a refusal is written. A call that was allowed has its result alone.
    fn decided(&self, value: &Value, id: &str) -> Option<Decided> {
        declined(&self.result_text(value, id)?).then_some(Decided {
            allowed: false,
            by: DecidedBy::Owner,
        })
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

    /// What a tool wrote: its output text, unwrapped from the JSON Codex wraps it in.
    fn result_text(&self, value: &Value, id: &str) -> Option<String> {
        let output = &value["payload"];
        if output["call_id"] != id {
            return None;
        }
        let text = output_text(output);
        Some(
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|json| json["output"].as_str().map(str::to_owned))
                .unwrap_or_else(|| text.into_owned()),
        )
    }

    /// A patch that did not apply, a command that exited nonzero, or one the owner declined.
    fn failed<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        let output = &value["payload"];
        let text = &*output_text(output);
        let nonzero = serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|json| json["metadata"]["exit_code"].as_i64())
            .is_some_and(|code| code != 0)
            || text.starts_with("apply_patch verification failed")
            || declined(text)
            || text
                .split_once("Process exited with code ")
                .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
                .is_some_and(|code| !code.is_empty() && code != "0");
        if nonzero {
            self.answered(value)
        } else {
            Vec::new()
        }
    }

    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        Ok(parse_final(value, context.line_start, context.line_hash))
    }
}

/// What a tool wrote: a text, or a list of them beside its pictures.
fn output_text(output: &Value) -> Cow<'_, str> {
    match &output["output"] {
        Value::String(text) => text.into(),
        Value::Array(parts) => {
            let texts = parts.iter().filter_map(|part| part["text"].as_str());
            texts.collect::<String>().into()
        }
        _ => "".into(),
    }
}

/// Whether a call never ran since the owner said no, by what Codex writes in place of its output.
/// A command that ran has a line of its own above what it wrote.
fn declined(output: &str) -> bool {
    output.starts_with("exec_command failed")
        && output.contains(r#"Rejected(\"rejected by user\")"#)
}

/// What the owner's prompt says, from its event: a `user_message`'s text, or
/// since Codex 0.179 the content of a completed `UserMessage` item.
fn prompt(event: &Value) -> Option<&Value> {
    let payload = &event["payload"];
    if event["type"] != "event_msg" {
        return None;
    }
    match payload["type"].as_str()? {
        "user_message" => Some(&payload["message"]),
        "item_completed" if payload["item"]["type"] == "UserMessage" => {
            Some(&payload["item"]["content"])
        }
        _ => None,
    }
}

/// The text of what [`prompt`] found, without its images.
fn prompt_text(said: &Value) -> Option<String> {
    if let Some(text) = said.as_str() {
        return Some(text.to_owned());
    }
    let text = said
        .as_array()?
        .iter()
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str());
    Some(text.collect())
}

fn parse_final(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    let payload = &value["payload"];
    let (id, text) = if let Some((id, text)) = questions::aside(value) {
        (Some(id), text)
    } else if value["type"] == "response_item"
        && payload["type"] == "message"
        && payload["role"] == "assistant"
        && payload["phase"] == "final_answer"
    {
        let blocks = payload["content"].as_array()?.iter();
        let text = blocks
            .filter(|block| block["type"] == "output_text")
            .filter_map(|block| block["text"].as_str());
        (payload["id"].as_str(), text.collect())
    } else {
        return None;
    };
    if text.trim().is_empty() {
        return None;
    }
    let id = id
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
        error: false,
        record: None,
    })
}

/// Codex's agents: their state, conversations, usage, and launches.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
