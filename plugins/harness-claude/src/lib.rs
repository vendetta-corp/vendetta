//! Claude Code: session roots and headers, resume arguments, transcript
//! records, progress, usage, models, slash commands, and workspace trust.
//! The Mod and its helper's bridge stay in core (`src/claude/`).

mod beside;
mod blocker;
mod commands;
mod composer;
mod defaults;
mod models;
pub mod open;
mod quiet;
pub mod reload;
mod titles;
mod tools;
mod usage;

pub use commands::only_in_terminal;
pub use usage::{EFFORTS, Switch, compacted_since, effort_of, switch_said, switches};

pub use usage::{cached_account, config_root, live_limits, merge_limits};

use anyhow::{Context, Result, bail, ensure};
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
    Background, Command, HiddenInput, JobAt, JobOutput, MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES,
    MAX_IMAGES, Message, OtherForm, ParseContext, Plugin, ProgressBlocks, Reported, ResumeTarget,
    SessionLayout, TurnEvent, Unattended, UsageRecords, complete_line, header_identity, owned,
    resume_from_file, session_metadata,
    status::BackgroundKind,
    wire::{AccountLimits, Asks, Decided, DecidedBy},
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, MessageImage,
    PaneTitle, ProviderId, Refusals, Runtime, Script, TitleStep, rpc::homes::ChatState,
};

/// How the Mod's refusals begin that say the owner's answer from Vendetta (`bridge.js`, `plans.js`).
const APPROVED: &str = "The owner approved this call from Vendetta, but it has not run yet";
const DECLINED: &str = "The owner declined this call from Vendetta.";
const PLAN_REJECTED: &str = "The owner rejected this plan from Vendetta";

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

    fn tools_home(&self) -> Result<std::path::PathBuf> {
        Ok(tools::Paths::current()?.config)
    }

    fn tools_register(
        &self,
        request: &vendetta_harness::wire::RegisterRequest,
    ) -> Result<vendetta_harness::wire::Registered> {
        tools::register(&tools::Paths::current()?, request)
    }

    fn tools_reload(
        &self,
        request: &vendetta_harness::wire::ReloadRequest,
    ) -> Result<vendetta_harness::wire::Reloaded> {
        reload::reload(
            &request.target,
            &reload::Applied {
                skills: request.skills.clone(),
                gateway: request.gateway,
            },
        )
    }

    fn tools_import(
        &self,
        request: &vendetta_harness::wire::ImportRequest,
    ) -> Result<vendetta_harness::wire::Imported> {
        tools::import(&tools::Paths::current()?, request)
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
                DeliversNow,
                NativeReports,
                NamesAtLaunch,
                SessionAtLaunch,
                ResumesFromFile,
                ChangesModelLive,
                SessionProfiles,
                UsageLimits,
                Sandboxes,
                Completes,
                Talks,
                Master,
                DefersBaseline,
                ReadsSinceStart,
                TitlesPane,
                ConversationTitles,
                TranscriptCwd,
                Moves,
                RepeatsFinals,
                IdleBookkeeping,
                SystemInstructions,
                NamesMessages,
                SavesMessages,
                RestartsUnknown,
                Headless,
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
                folders: Default::default(),
                shared_server: None,
                services: None,
            },
            efforts: owned(&EFFORTS),
            short_flags: Default::default(),
            profile_tools: owned(PROFILE_TOOLS),
            refusals: Refusals {
                reset: Some(
                    "Claude conversation reset is local-only. Use /clear in the native Claude terminal. Nothing was sent."
                        .into(),
                ),
                ..Refusals::default()
            },
            status_source: "hook".into(),
            logins: vec![vendetta_protocol::LoginProvider::Claude],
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
                asking: Vec::new(),
            },
        }
    }

    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        session_roots(home)
    }

    fn process_session_roots(&self, environment: &[String]) -> Option<Vec<PathBuf>> {
        process_session_roots(environment)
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

    fn conversation_title(&self, file: &mut std::fs::File, id: &str) -> Option<String> {
        titles::conversation_title(file, id)
    }

    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        self.verify_resume(target)?;
        resume_from_file(self.id(), target.session_file)
    }

    /// Only the exact saved transcript. Which folder it lives in is the worker's to say.
    fn verify_resume(&self, target: &ResumeTarget<'_>) -> Result<()> {
        ensure!(
            is_session_id(target.session_id),
            "Invalid Claude session UUID"
        );
        session_metadata(self, Path::new(target.session_file), target.session_id)
            .context("The exact saved Claude conversation is unavailable")?;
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

    fn session_arguments(&self, id: &str) -> Vec<String> {
        vec!["--session-id".into(), id.into()]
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

    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }

    fn models(
        &self,
        request: &vendetta_harness::wire::ModelsRequest,
    ) -> Vec<vendetta_harness::wire::OfferedModel> {
        models::offered(request)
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

    /// Its launcher, `claude-master`, written to Vendetta's state directory,
    /// given the default prompt when the owner has none of their own: the
    /// launcher refuses to start without one.
    fn master_command(
        &self,
        request: &vendetta_harness::wire::MasterRequest,
    ) -> Result<vendetta_harness::wire::MasterCommand> {
        let mut request = request.clone();
        if !request
            .arguments
            .iter()
            .any(|argument| argument == "--prompt-file")
            && let Some(prompt) = vendetta_harness::install::default_master_prompt(include_str!(
                "../../../integrations/master-prompt.md"
            ))?
        {
            let prompt = prompt.to_str().context("Non-UTF-8 prompt path")?.to_owned();
            request
                .arguments
                .splice(0..0, ["--prompt-file".to_owned(), prompt]);
        }
        vendetta_harness::install::master_command(
            "claude-master",
            include_str!("../integrations/master"),
            &request,
        )
    }

    /// `vendetta-harness-claude complete`, beside this program: Claude's
    /// print mode, whose streamed events it turns into plain text.
    fn complete_command(
        &self,
        request: &vendetta_harness::wire::CompleteRequest,
    ) -> Result<vendetta_harness::wire::CompleteCommand> {
        let mut argv = sibling("complete")?;
        choice(&mut argv, request.model.as_ref(), request.effort.as_ref());
        Ok(vendetta_harness::wire::CompleteCommand {
            argv,
            env: program_env(&request.program)?,
            stdin: Some(request.prompt.clone()),
        })
    }

    /// `vendetta-harness-claude talk`, beside this program: one warm Claude
    /// print mode for the conversation, turns in and text out as JSON lines.
    fn talk_command(
        &self,
        request: &vendetta_harness::wire::TalkRequest,
    ) -> Result<vendetta_harness::wire::TalkCommand> {
        let mut argv = sibling("talk")?;
        argv.extend(["--system-prompt".into(), request.system.clone()]);
        choice(&mut argv, request.model.as_ref(), request.effort.as_ref());
        Ok(vendetta_harness::wire::TalkCommand {
            argv,
            env: program_env(&request.program)?,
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

    /// A message that joined a turn of a Claude without a terminal has a row of its own id, which
    /// nobody is told: the one it was given under names it.
    fn record_id<'v>(&self, value: &'v Value) -> Option<&'v str> {
        joined(value).or(value["uuid"].as_str())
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

    fn is_error(&self, value: &Value) -> bool {
        api_error(value) || filler(value)
    }
    fn is_transient_error(&self, value: &Value) -> bool {
        transient_error(value)
    }

    fn is_continuation(&self, value: &Value) -> bool {
        root(value) && value["type"] == "user" && continuation(value)
    }

    fn is_given(&self, value: &Value) -> bool {
        given(value)
    }

    fn given_name(&self, value: &Value) -> Option<String> {
        let own = || value["uuid"].as_str().filter(|_| from_keeper(value));
        let uuid = joined(value).or_else(|| own().filter(|_| user(value)))?;
        let plain = uuid.replace('-', "");
        (plain.len() == 32 && plain.bytes().all(|b| b.is_ascii_hexdigit())).then_some(plain)
    }

    fn checks_links(&self) -> bool {
        true
    }

    fn marks_turn_end(&self) -> bool {
        true
    }

    /// Claude closes a turn with its duration, once its Stop hooks let it end.
    fn is_turn_end_record(&self, value: &Value) -> bool {
        value["type"] == "system" && value["subtype"] == "turn_duration"
    }

    /// Claude writes a Stop hook's block as a meta (or synthetic, headless)
    /// prompt: the Mod's and keeper's name a final's broken links.
    fn is_links_continuation(&self, value: &Value) -> bool {
        root(value)
            && value["type"] == "user"
            && (value["isMeta"] == true || value["isSynthetic"] == true)
            && {
                let text = content_text(&value["message"]["content"]);
                text.starts_with(STOP_HOOK) && vendetta_harness::native::sends_back(&text)
            }
    }

    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        reminder_content(value)
    }

    fn hidden_input(&self, value: &Value) -> Option<HiddenInput> {
        if slash_command(value) {
            return Some(if own_command(value) {
                HiddenInput::Command
            } else {
                HiddenInput::Owner
            });
        }
        if interrupted(value) {
            return Some(HiddenInput::Interrupt);
        }
        if let Some(call) = task_notification(value) {
            return Some(HiddenInput::FollowUp(call.into_iter().collect()));
        }
        // Another session's message, a compaction's summary, and what Claude tells itself; not
        // what goes on with a turn past its end.
        (root(value)
            && value["type"] == "user"
            && (value["isMeta"] == true || value["isCompactSummary"] == true)
            && !continuation(value)
            && !value["message"]["content"]
                .as_str()
                .is_some_and(|text| text.starts_with(STOP_HOOK)))
        .then_some(HiddenInput::Wake)
    }

    fn command_typed(&self, value: &Value) -> Option<String> {
        // `/rename`, `/context` and `/usage` are kept as lines of the system.
        let system = value["type"] == "system" && value["subtype"] == "local_command";
        let content = match system {
            true => &value["content"],
            false => reminder_content(value)?,
        };
        let text = content.as_str()?;
        let tagged = |tag: &str| {
            let (_, rest) = text.split_once(&format!("<{tag}>"))?;
            Some(rest.split_once(&format!("</{tag}>"))?.0.trim())
        };
        let name = tagged("command-name")?;
        let typed = format!("{name} {}", tagged("command-args").unwrap_or_default());
        Some(typed.trim().to_owned())
    }

    /// Claude tags what is only context, or puts it in blocks.
    fn goes_on(&self, value: &Value) -> bool {
        root(value)
            && value["type"] == "user"
            && (continuation(value)
                || value["isMeta"] == true
                    && value["message"]["content"]
                        .as_str()
                        .is_some_and(|text| !text.trim_start().starts_with(['<', '['])))
    }

    fn ended_work<'v>(&self, value: &'v Value) -> Option<&'v str> {
        ended_task(value)
    }

    fn work_over<'v>(&self, value: &'v Value) -> Option<&'v str> {
        work_over(value)
    }

    fn background<'v>(&self, value: &'v Value) -> Vec<Background<'v>> {
        background(value)
    }

    fn tells_jobs(&self) -> bool {
        true
    }

    fn names_job_output(&self, value: &Value, transcript: &Path) -> bool {
        named_output(value)
            .and_then(|file| Path::new(file).parent())
            .zip(tasks_folder(transcript))
            .is_some_and(|(folder, own)| folder.ends_with(own))
    }

    fn job_output(&self, job: &JobAt) -> Option<JobOutput> {
        let result = &job.started["toolUseResult"];
        let tasks = tasks_folder(job.transcript)?;
        let name = format!("{}.output", job.id);
        let own = tasks.join(&name);
        if let Some(path) = result["backgroundOutputPath"].as_str() {
            return Some(JobOutput {
                files: vec![path.into()],
                own,
                printed: true,
            });
        }
        // A watcher's result doesn't name its file, which Claude keeps where a
        // command's is: in the folder the last one was, else in its temporary
        // folder, which `CLAUDE_CODE_TMPDIR` alone moves from `/tmp`.
        result["timeoutMs"].as_u64()?;
        let named = (job.named.and_then(named_output))
            .and_then(|file| Path::new(file).parent())
            .map(|folder| folder.join(&name));
        let set = vendetta_protocol_rt::process::variable(job.environment, "CLAUDE_CODE_TMPDIR")
            .filter(|folder| !folder.is_empty())
            .unwrap_or("/tmp");
        Some(JobOutput {
            files: (named.into_iter())
                .chain([Path::new(set).join(&own)])
                .collect(),
            own,
            printed: false,
        })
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

    fn failed<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        value["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| tool_block(block) && block["is_error"] == true)
            .filter_map(|block| block["tool_use_id"].as_str())
            .collect()
    }

    fn result_text(&self, value: &Value, id: &str) -> Option<String> {
        let block = value["message"]["content"]
            .as_array()?
            .iter()
            .find(|block| tool_block(block) && block["tool_use_id"] == id)?;
        Some(match &block["content"] {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        })
    }

    fn keeps_log(&self) -> bool {
        true
    }

    /// What Claude Code keeps by the conversation's id: its folder beside the transcript
    /// (subagents, large tool outputs, MCP tasks), the edit snapshots `/rewind` goes back to, its
    /// task list, files sent to it from the phone, and its plan. What hooks saved of its environment
    /// stays here, since that may hold secrets.
    fn session_files(&self, transcript: &Path, id: &str) -> (PathBuf, Vec<PathBuf>) {
        let own = transcript.with_extension("");
        let Some(root) = usage::config_root(transcript) else {
            let folder = transcript.parent().unwrap_or(transcript);
            return (folder.to_owned(), vec![own]);
        };
        let kept = ["file-history", "tasks", "uploads"].map(|folder| root.join(folder).join(id));
        let plans = beside::plans(&root, transcript);
        let all = std::iter::once(own).chain(kept).chain(plans);
        (root, all.collect())
    }

    fn project_folder(&self, transcript: &Path, project: &Path) -> Option<PathBuf> {
        beside::memory(&usage::config_root(transcript)?, project)
    }

    fn takes_session(&self, id: &str, _state: Option<&ChatState>) -> Result<()> {
        match open::open_in(id) {
            Some(pid) => bail!(
                "Claude Code (process {pid}) has this chat open on the computer it is to go to. Close it there, then try again"
            ),
            None => Ok(()),
        }
    }

    fn session_place(&self, root: &Path, name: &Path, id: &str) -> Option<PathBuf> {
        beside::place(root, name, id)
    }

    fn quiet(&self, value: &Value) -> bool {
        quiet::quiet(value)
    }

    fn prompt_images(
        &self,
        value: &Value,
        _: &ParseContext<'_>,
        _: &dyn Fn() -> Option<Value>,
    ) -> Result<Vec<MessageImage>> {
        Ok(reminder_content(value)
            .map(content_images)
            .unwrap_or_default())
    }

    fn asks(&self, name: &str) -> Option<Asks> {
        match name {
            "AskUserQuestion" => Some(Asks::Question),
            "ExitPlanMode" => Some(Asks::Approval),
            _ => None,
        }
    }

    fn asked(&self, name: &str, input: &Value) -> Option<String> {
        match self.asks(name)? {
            Asks::Approval => input["plan"].as_str().map(str::to_owned),
            Asks::Question => {
                let questions = input["questions"].as_array()?.iter();
                let asked = questions.filter_map(|question| {
                    let mut asked = format!("**{}**", question["question"].as_str()?.trim());
                    for (at, option) in question["options"]
                        .as_array()
                        .iter()
                        .copied()
                        .flatten()
                        .enumerate()
                    {
                        let break_ = if at == 0 { "\n\n" } else { "\n" };
                        asked += &format!("{break_}- {}", option["label"].as_str()?);
                        let more = option["description"].as_str().unwrap_or_default().trim();
                        if !more.is_empty() {
                            asked += &format!(": {more}");
                        }
                    }
                    Some(asked)
                });
                Some(asked.collect::<Vec<_>>().join("\n\n"))
            }
        }
        .filter(|asked| !asked.trim().is_empty())
    }

    /// Claude says why a call it did not run was refused. The owner's answer from Vendetta is one
    /// of the Mod's refusals, told by its words. One that was stopped, or never answered, is no
    /// decision, and neither is a kind not known here.
    fn decided(&self, value: &Value, id: &str) -> Option<Decided> {
        let by = match value["toolDenialKind"].as_str()? {
            "user-rejected" if value["toolDenialUnanswered"] != true => DecidedBy::Owner,
            "permission-rule"
            | "automode-blocked"
            | "automode-unavailable"
            | "automode-parsing-error" => DecidedBy::Rule,
            _ => return None,
        };
        let text = self.result_text(value, id)?;
        let answers = [(APPROVED, true), (DECLINED, false), (PLAN_REJECTED, false)];
        let answer = answers.iter().find(|(words, _)| text.contains(words));
        Some(match answer {
            Some((_, allowed)) => Decided {
                allowed: *allowed,
                by: DecidedBy::Owner,
            },
            None => Decided { allowed: false, by },
        })
    }

    /// Claude keeps a question's answers beside the result's words, which speak to the model.
    fn answer(&self, value: &Value, id: &str) -> Option<String> {
        let answers = value["toolUseResult"]["answers"].as_object()?;
        let questions = value["toolUseResult"]["questions"].as_array();
        let asked = questions.into_iter().flatten();
        let asked = asked.filter_map(|question| question["question"].as_str());
        let given: Vec<_> = asked
            .filter_map(|asked| {
                let mut answer = answers.get(asked)?.as_str()?.to_owned();
                let note = &value["toolUseResult"]["annotations"][asked]["notes"];
                if let Some(note) = note.as_str().filter(|note| !note.trim().is_empty()) {
                    answer = format!("{answer}\n{note}");
                }
                Some((asked, answer))
            })
            .collect();
        match &given[..] {
            // Not all is known here: as Claude words it.
            _ if given.is_empty() || given.len() < answers.len() => self.result_text(value, id),
            [(_, answer)] => Some(answer.clone()),
            _ => {
                let lines = given
                    .iter()
                    .map(|(asked, answer)| format!("{asked} {answer}"));
                Some(lines.collect::<Vec<_>>().join("\n"))
            }
        }
    }

    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        call_inputs(value)
    }

    fn other_forms(&self, value: &Value) -> Vec<OtherForm> {
        match other_form(value) {
            Some(form) => vec![form],
            None => tagged(value),
        }
    }

    fn holds_words(&self, value: &Value) -> bool {
        holds_words(value)
    }

    fn steered_prompts(&self, value: &Value) -> Vec<(String, bool)> {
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

/// The folder Claude keys workspace trust on: the git root, else the folder,
/// as its real path (Claude's cwd), which a symlink such as Fedora's
/// `/home` -> `var/home` changes.
fn trust_root(cwd: &Path) -> PathBuf {
    let cwd = &fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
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
/// documented `projects[root].hasTrustDialogAccepted` entry in `~/.claude.json`,
/// and, where Claude never ran, its first-run onboarding (`hasCompletedOnboarding`),
/// whose theme picker would hold the launch before any prompt: a host whose
/// Claude login is the coordinator's never runs Claude by hand. A missing
/// `~/.claude.json` is made, private. Writes under Claude's own `<file>.lock`
/// directory; any failure leaves the dialogs to Claude.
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
        let (mut value, mode): (Value, u32) = match fs::read(config) {
            Ok(bytes) => (
                serde_json::from_slice(&bytes)?,
                fs::metadata(config)?.permissions().mode(),
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Value::Object(Default::default()), 0o600)
            }
            Err(error) => return Err(error.into()),
        };
        let object = value
            .as_object_mut()
            .context("Invalid Claude configuration")?;
        let onboarded = object.contains_key("hasCompletedOnboarding");
        if !onboarded {
            object.insert("hasCompletedOnboarding".into(), Value::Bool(true));
        }
        let projects = object
            .entry("projects")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude projects")?;
        let project = projects
            .entry(root)
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude project entry")?;
        if onboarded && project.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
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

/// The folder of a session's job outputs, in Claude's temporary folder.
fn tasks_folder(transcript: &Path) -> Option<PathBuf> {
    Some(
        Path::new(&format!("claude-{}", vendetta_protocol_rt::process::uid()))
            .join(transcript.parent()?.file_name()?)
            .join(transcript.file_stem()?)
            .join("tasks"),
    )
}

/// The output file of a job a record names: where a command prints to, or in
/// the notification of any job's end.
fn named_output(value: &Value) -> Option<&str> {
    if let Some(path) = value["toolUseResult"]["backgroundOutputPath"].as_str() {
        return Some(path);
    }
    let (head, _) = notification(notice(value)?)?;
    field(head, "output-file")
}

/// Where a Claude started with this environment writes its transcripts.
fn process_session_roots(environment: &[String]) -> Option<Vec<PathBuf>> {
    let variable = |name: &str| {
        environment
            .iter()
            .find_map(|assignment| assignment.strip_prefix(name)?.strip_prefix('='))
            .filter(|value| !value.is_empty())
    };
    let config = match variable("CLAUDE_CONFIG_DIR") {
        Some(folder) => PathBuf::from(folder),
        None => Path::new(variable("HOME")?).join(".claude"),
    };
    config.is_absolute().then(|| vec![config.join("projects")])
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
        && value["isSynthetic"] != true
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

/// How Claude writes a Stop hook's block, which the turn goes on with.
const STOP_HOOK: &str = "Stop hook feedback:";

/// Claude's own line for a request its provider refused or failed, written as a reply.
fn api_error(value: &Value) -> bool {
    root(value) && value["type"] == "assistant" && value["isApiErrorMessage"] == true
}

/// The reply Claude fills in, once the session goes on, for a turn that broke off.
fn filler(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["message"]["model"] == "<synthetic>"
        && matches!(value["message"]["content"].as_array().map(Vec::as_slice),
            Some([block]) if block["text"] == "No response requested.")
}

/// An API error that ended the turn but may clear on its own; the mod may continue the turn.
fn transient_error(value: &Value) -> bool {
    api_error(value) && matches!(value["error"].as_str(), Some("server_error" | "overloaded"))
}

/// Whether a record is what the owner sent through Vendetta: the mod marks that, and its name
/// alone is on its own prompts too. Claude itself marks what one without a terminal was given.
fn given(value: &Value) -> bool {
    let queued = &value["attachment"];
    match root(value) && queued_prompt(queued) {
        true => sent_for_owner(&queued["origin"]) || joined(value).is_some(),
        false => user(value) && (sent_for_owner(&value["origin"]) || from_keeper(value)),
    }
}

/// Whether a prompt came to a Claude without a terminal over its pipe, not from Claude itself.
fn from_keeper(value: &Value) -> bool {
    value["promptSource"] == "sdk" && value["origin"].is_null()
}

/// The id under which a Claude without a terminal was given a message that joined a turn.
fn joined(value: &Value) -> Option<&str> {
    let queued = &value["attachment"];
    let is = value["entrypoint"] == "sdk-cli" && root(value) && queued_prompt(queued);
    queued["source_uuid"]
        .as_str()
        .filter(|id| is && !id.is_empty())
}

fn sent_for_owner(origin: &Value) -> bool {
    origin["kind"] == "plugin" && origin["name"] == "vendetta" && origin["asUser"] == true
}

/// Vendetta's own prompt that continues a turn after a transient API error; not the user's input.
fn continuation(value: &Value) -> bool {
    if value["isMeta"] == true {
        return false;
    }
    let origin = &value["origin"];
    let from_mod = origin["kind"] == "plugin"
        && origin["name"] == "vendetta"
        && origin["asUser"] != true
        && !value["message"]["content"]
            .as_str()
            .is_some_and(|text| text.trim_start().starts_with('<'));
    let from_keep = from_keeper(value)
        && content_text(&value["message"]["content"]).trim() == vendetta_keeper::again::CONTINUE;
    from_mod || from_keep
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

/// The prompts a root tool result carries, delivered mid-turn, and whether each has the Mod's
/// mark, the line end it closes with (`rows.js`): Claude keeps none after a typed one.
fn steered(value: &Value) -> Vec<(String, bool)> {
    if !tool_result(value) {
        return Vec::new();
    }
    // Tagged input, such as another session's message, is not a prompt.
    steered_texts(value)
        .filter(|(text, given)| !text.is_empty() && (*given || !text.starts_with('<')))
        .map(|(text, given)| (text.to_owned(), given))
        .collect()
}

fn steered_texts(value: &Value) -> impl Iterator<Item = (&str, bool)> {
    let blocks = value["message"]["content"].as_array().into_iter().flatten();
    blocks
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str()?.strip_prefix(STEERED))
        .map(|text| (text.trim(), text.ends_with('\n')))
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
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    let mut text = text;
    let mut images = Vec::new();
    // Images go on the final fragment: the first ten that can be read, the rest said.
    if text_end != 0 && text.len() <= text_end {
        let mut unreadable = 0;
        let mut past_limit = 0;
        for block in content.filter(|block| block["type"] == "image") {
            match read_image(block) {
                Ok(_) if images.len() == MAX_IMAGES => past_limit += 1,
                Ok(image) => images.push(image),
                Err(_) => unreadable += 1,
            }
        }
        vendetta_harness::note_images_left_out(&mut text, past_limit, unreadable);
    }
    Ok(Some(Message {
        id: value["uuid"].as_str().unwrap().to_owned(),
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
        error: false,
        record: None,
    }))
}

/// One image block, validated: base64 JPEG, PNG, or WebP within the size bound.
fn read_image(block: &Value) -> Result<MessageImage> {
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
    Ok(MessageImage {
        mime_type: mime.to_owned(),
        data: data.to_owned(),
    })
}

/// The user-input content of a record, for reminder association.
/// A slash command the owner typed: Claude logs it as tags, `<command-name>/review</command-name>`.
fn slash_command(value: &Value) -> bool {
    reminder_content(value)
        .and_then(Value::as_str)
        .map(str::trim_start)
        .is_some_and(|text| {
            text.starts_with("<command-")
                && text
                    .split_once("<command-name>/")
                    .is_some_and(|(_, rest)| rest.contains("</command-name>"))
        })
}

/// Whether it is one of Claude's own, such as `/model`: its name comes first, where one that
/// prompts the agent starts with its message.
fn own_command(value: &Value) -> bool {
    reminder_content(value)
        .and_then(Value::as_str)
        .is_some_and(|text| text.trim_start().starts_with("<command-name>"))
}

/// Tags of what Claude Code writes in a user's place, and nobody said.
const UNSAID: &[&str] = &[
    "<bash-stderr>",
    "<bash-stdout>",
    "<command-",
    "<local-command-",
    "<system-reminder>",
    "<task-notification>",
];

/// Whether anybody said `text`.
fn is_said(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !UNSAID.iter().any(|tag| text.starts_with(tag))
}

/// Tags of what others send the session: another session or teammate, or a channel.
const OTHERS: &[&str] = &[
    "<agent-message",
    "<channel",
    "<cross-session-message",
    "<teammate-message",
];

/// Whose words an `origin` says a message has.
#[derive(PartialEq, Eq)]
enum By {
    /// The owner's, also through Vendetta.
    Owner,
    Other,
    /// A finished task's notice, which a subagent's report handed back is too.
    Nobody,
}

fn by(origin: &Value) -> By {
    match origin["kind"].as_str() {
        _ if origin["handback"] == true => By::Nobody,
        Some("task-notification") => By::Nobody,
        None | Some("human") => By::Owner,
        Some("plugin") if sent_for_owner(origin) => By::Owner,
        Some(_) => By::Other,
    }
}

/// What Claude keeps in forms of its own: a shell line (`!ls`), a command that needs no
/// agent, a prompt that begins with a tag or came while it worked, and another session's message;
/// and the command Vendetta has it load its mod with.
fn other_form(value: &Value) -> Option<OtherForm> {
    if !root(value) {
        return None;
    }
    if value["type"] == "attachment" {
        let queued = &value["attachment"];
        if !queued_prompt(queued) {
            return None;
        }
        let text = vendetta_harness::native::unmarked(&content_text(&queued["prompt"])).to_owned();
        let images = content_images(&queued["prompt"]);
        let meta = queued["isMeta"] == true || value["isMeta"] == true;
        let said = is_said(&text) || text.is_empty() && !images.is_empty();
        return match by(&queued["origin"]) {
            By::Owner if said && !meta => Some(prompt(
                text,
                images,
                &queued["origin"],
                joined(value).is_some(),
            )),
            By::Other if is_said(&text) => Some(OtherForm::Told(text)),
            _ => None,
        };
    }
    if value["type"] == "system" {
        let text = value["content"].as_str()?;
        let command = value["subtype"] == "local_command" && text.starts_with("<command-name>");
        return command.then(|| OtherForm::Command(text.to_owned()));
    }
    let origin = &value["origin"];
    if value["type"] == "user" && origin["kind"] == "peer" {
        let text = content_text(&value["message"]["content"]);
        return (by(origin) == By::Other).then_some(OtherForm::Told(text));
    }
    let content = reminder_content(value)?;
    let text = content_text(content);
    if origin["kind"] == "plugin"
        && origin["name"] == "vendetta"
        && text.starts_with("<command-name>/reload-plugins</command-name>")
    {
        return Some(OtherForm::Reload);
    }
    // History shows that whatever it begins with.
    if given(value) {
        return None;
    }
    if text.starts_with("<bash-input>") {
        return Some(OtherForm::Command(text));
    }
    if text.starts_with('<') && is_said(&text) {
        return match by(origin) {
            By::Owner => Some(prompt(text, content_images(content), origin, false)),
            By::Other => Some(OtherForm::Told(text)),
            By::Nobody => None,
        };
    }
    None
}

/// What came mid-turn and begins with a tag, but for what the Mod marks as given: others' words,
/// then what the owner pasted, then words that may be Claude's own.
fn tagged(value: &Value) -> Vec<OtherForm> {
    if !tool_result(value) {
        return Vec::new();
    }
    let texts = steered_texts(value)
        .filter(|(text, given)| !given && text.starts_with('<') && is_said(text));
    let (told, owners): (Vec<_>, Vec<_>) = texts
        .map(|(text, _)| without_reminder(text))
        .partition(|text| OTHERS.iter().any(|tag| text.starts_with(tag)));
    let (pasted, unknown): (Vec<_>, Vec<_>) =
        (owners.into_iter()).partition(|text| text.starts_with(PASTED));
    let told = (!told.is_empty()).then(|| OtherForm::Told(told.join("\n")));
    let owners = [(pasted, true), (unknown, false)].into_iter();
    let owners = owners
        .filter(|(texts, _)| !texts.is_empty())
        .map(|(texts, shown)| OtherForm::Prompt {
            text: texts.join("\n"),
            images: Vec::new(),
            shown,
        });
    told.into_iter().chain(owners).collect()
}

/// How Claude stores text pasted into a prompt.
const PASTED: &str = "<pasted_content";

/// The owner's prompt. Behind any other tag may be words of Claude's own that are not known here:
/// shown only when its `origin` names who gave it, or it came over the headless SDK pipe.
fn prompt(text: String, images: Vec<MessageImage>, origin: &Value, sdk: bool) -> OtherForm {
    OtherForm::Prompt {
        shown: sdk
            || !text.starts_with('<')
            || text.starts_with(PASTED)
            || origin["kind"].is_string(),
        text,
        images,
    }
}

/// A prompt that came while Claude worked.
fn queued_prompt(attachment: &Value) -> bool {
    attachment["type"] == "queued_command" && attachment["commandMode"] == "prompt"
}

/// `text` without the reminders Claude put behind it.
fn without_reminder(text: &str) -> &str {
    let mut text = text.trim();
    while text.ends_with("</system-reminder>")
        && let Some(start) = text.rfind("\n<system-reminder>")
    {
        text = text[..start].trim();
    }
    text
}

/// The words of a message's content, but for Claude's reminders.
fn content_text(content: &Value) -> String {
    let text = match content {
        Value::String(text) => without_reminder(text).to_owned(),
        content => (content.as_array().into_iter().flatten())
            .filter_map(|block| block["text"].as_str())
            .filter(|text| !text.trim_start().starts_with("<system-reminder>"))
            .map(without_reminder)
            .collect::<Vec<_>>()
            .join("\n"),
    };
    text.trim().to_owned()
}

fn content_images(content: &Value) -> Vec<MessageImage> {
    (content.as_array().into_iter().flatten())
        .filter(|block| block["type"] == "image")
        .filter_map(|block| read_image(block).ok())
        .collect()
}

/// Whether a record nothing was taken from looks like somebody's words: a user's text, or what
/// has a sender.
fn holds_words(value: &Value) -> bool {
    if !root(value)
        || value["isMeta"] == true
        || value["isCompactSummary"] == true
        || by(&value["origin"]) == By::Nobody
        || queued_prompt(&value["attachment"])
    {
        return false;
    }
    let sent = |of: &Value| {
        let origin = &of["origin"];
        let mode = of["commandMode"].as_str();
        by(origin) != By::Nobody
            && (of["humanTurn"] == true
                || mode.is_some_and(|mode| mode != "task-notification")
                || matches!(origin["kind"].as_str(), Some("human" | "peer")))
    };
    let content = &value["message"]["content"];
    // Also in blocks of a kind that is not known.
    let user = value["type"] == "user"
        && match content {
            Value::Array(blocks) => blocks.iter().any(|block| {
                let text = block["text"].as_str();
                let text = text.map(|text| text.strip_prefix(STEERED).unwrap_or(text));
                !tool_block(block) && text.is_none_or(is_said)
            }),
            content => content.as_str().is_some_and(is_said),
        };
    user || value["type"] != "assistant" && (sent(value) || sent(&value["attachment"]))
}

/// The line Claude writes where its turn was interrupted: a block, as typed text is not.
fn interrupted(value: &Value) -> bool {
    reminder_content(value)
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            matches!(&blocks[..], [block] if block["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("[Request interrupted by user")))
        })
}

/// A finished background task's notification, which opens a turn of its own: the ID of
/// the tool call that started the task, where it names one (a monitor's events don't).
fn task_notification(value: &Value) -> Option<Option<String>> {
    let text = reminder_content(value)?.as_str()?.trim_start();
    let body = text.strip_prefix("<task-notification>")?;
    Some(
        body.split_once("<tool-use-id>")
            .and_then(|(_, rest)| rest.split_once("</tool-use-id>"))
            .map(|(id, _)| id.trim().to_owned())
            .filter(|id| !id.is_empty()),
    )
}

/// The background work a call asks for, or its result says was started.
fn background(value: &Value) -> Vec<Background<'_>> {
    if !root(value) {
        return Vec::new();
    }
    if value["type"] != "user" || result_ids(value).is_empty() {
        return calls(value)
            .into_iter()
            .filter(|(_, _, input)| input["run_in_background"] == true)
            .filter_map(|(id, _, _)| id.map(Background::Asked))
            .collect();
    }
    let result = &value["toolUseResult"];
    let status = result["status"].as_str().unwrap_or_default();
    let launched = status.ends_with("_launched") || result["isAsync"] == true;
    let id = [
        &result["backgroundTaskId"],
        &result["resumedAgentId"],
        &result["revivedAgentId"],
        &result["subscription"]["taskId"],
    ]
    .into_iter()
    // Claude's todo list calls its entries tasks too.
    .chain(
        (launched || !result["persistent"].is_null() || !result["timeoutMs"].is_null())
            .then_some(&result["taskId"]),
    )
    .chain(launched.then_some(&result["agentId"]))
    .find_map(Value::as_str);
    if id.is_none()
        && let Some(moved) = moved_call(value)
    {
        return vec![moved];
    }
    let failed = || {
        let blocks = value["message"]["content"].as_array();
        blocks.is_some_and(|blocks| blocks.iter().any(|block| block["is_error"] == true))
    };
    match id {
        Some(id) => vec![Background::Started(id)],
        // A teammate among them, whose end is told otherwise.
        None if launched || status.ends_with("_spawned") => vec![Background::Unknown],
        None if status == "completed" || failed() => vec![Background::Nothing],
        None => Vec::new(),
    }
}

/// What a result says in words alone: a long call to an MCP server that Claude moved to the
/// background, or refused to make again while it runs there, or those its script tool left there.
/// Claude's own words begin the result, or in a script's a line: elsewhere they are quoted. What a
/// command printed, a file has or a subagent reports may be the same, and doesn't count.
fn moved_call(value: &Value) -> Option<Background<'_>> {
    const SAID: [(&str, &str); 2] = [
        ("MCP tool \"", "to the background as task"),
        (
            "This call did not run.",
            "running in the background as task",
        ),
    ];
    const SCRIPT: &str = "MCP calls that moved to the background and keep running:";
    let result = &value["toolUseResult"];
    // Every command's has `isImage`.
    if ["isImage", "file", "filenames", "agentId"]
        .iter()
        .any(|field| !result[*field].is_null())
    {
        return None;
    }
    let blocks = value["message"]["content"].as_array()?;
    let results = blocks.iter().filter(|block| block["type"] == "tool_result");
    let mut texts = results.flat_map(|block| {
        let inner = block["content"].as_array().into_iter().flatten();
        inner
            .map(|inner| &inner["text"])
            .chain([&block["content"]])
            .filter_map(Value::as_str)
    });
    texts.find_map(|text| {
        let after = SAID.iter().find_map(|(begins, said)| {
            let (_, after) = text.strip_prefix(begins)?.split_once(said)?;
            Some(after)
        });
        if let Some(after) = after {
            let id = after.trim_start_matches([' ', '"', '\'', '`']);
            let end = id.find(|c: char| !(c.is_ascii_alphanumeric() || "-_".contains(c)));
            return Some(match &id[..end.unwrap_or(id.len())] {
                "" => Background::Unknown,
                id => Background::Started(id),
            });
        }
        let left = text.lines().any(|line| {
            let line = line.strip_prefix("<log>").unwrap_or(line);
            let line = line.strip_prefix("[stderr] ").unwrap_or(line);
            line.starts_with(SCRIPT)
        });
        left.then_some(Background::Unknown)
    })
}

/// The background task whose end Claude is told of, between turns or, as an
/// attachment, within one, or that it stopped.
fn ended_task(value: &Value) -> Option<&str> {
    let stopped = &value["toolUseResult"];
    if root(value) && value["type"] == "user" && stopped["task_type"].is_string() {
        return stopped["task_id"].as_str();
    }
    notified_end(notice(value)?)
}

/// What an agent is told between turns or, as an attachment, within one.
fn notice(value: &Value) -> Option<&str> {
    let text = if root(value) && value["type"] == "attachment" {
        &value["attachment"]["prompt"]
    } else {
        reminder_content(value)?
    };
    text.as_str()
}

/// Claude's own fields of a notification, which come before the summary, and all of it: what
/// follows them is the task's words, which may hold anything.
fn notification(text: &str) -> Option<(&str, &str)> {
    let body = text.trim_start().strip_prefix("<task-notification>")?;
    Some((body.split("<summary>").next()?, body))
}

fn field<'v>(head: &'v str, tag: &str) -> Option<&'v str> {
    let (_, rest) = head.split_once(&format!("<{tag}>"))?;
    Some(rest.split_once(&format!("</{tag}>"))?.0.trim())
}

/// The background task whose end a notification tells of. A monitor's events have no status, nor
/// has its time running out or its being stopped for too much output.
fn notified_end(text: &str) -> Option<&str> {
    let (head, body) = notification(text)?;
    let rest = body.split_once("</summary>").map_or(body, |(_, rest)| rest);
    let ended = match field(head, "status") {
        Some(status) => matches!(status, "completed" | "failed" | "killed" | "stopped"),
        None => rest.split_once("<event>").is_some_and(|(_, event)| {
            let event = event.trim_start();
            [
                "[Monitor expired after",
                "[Monitor timed out",
                "[Monitor stopped",
            ]
            .iter()
            .any(|end| event.starts_with(end))
        }),
    };
    ended.then(|| field(head, "task-id"))?
}

/// The background task a record says is over: Claude queues the word of its end the moment it
/// ends, also within a turn, and tells the agent later.
pub fn work_over(value: &Value) -> Option<&str> {
    if value["type"] == "queue-operation" {
        return (value["operation"] == "enqueue")
            .then(|| notified_end(value["content"].as_str()?))?;
    }
    ended_task(value)
}

/// The command or watcher a result says the session left running in the background.
pub fn left_running(value: &Value) -> Option<(&str, BackgroundKind)> {
    let result = &value["toolUseResult"];
    let kind = if result["backgroundTaskId"].is_string() {
        BackgroundKind::Shell
    } else if result["timeoutMs"].is_u64() {
        BackgroundKind::Monitor
    } else {
        return None;
    };
    background(value).into_iter().find_map(|work| match work {
        Background::Started(id) => Some((id, kind)),
        _ => None,
    })
}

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

/// Claude Code's agents: their transcripts, usage and limits, launches, and the Mod's helper.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;

/// `vendetta-harness-claude SUBCOMMAND`, beside this program.
fn sibling(subcommand: &str) -> Result<Vec<String>> {
    let current = std::env::current_exe()?;
    let current = current.to_string_lossy();
    let program = Path::new(current.strip_suffix(" (deleted)").unwrap_or(&current))
        .with_file_name("vendetta-harness-claude");
    Ok(vec![
        program.to_string_lossy().into_owned(),
        subcommand.into(),
    ])
}

/// `--model` and `--effort`, when given.
fn choice(argv: &mut Vec<String>, model: Option<&String>, effort: Option<&String>) {
    if let Some(model) = model {
        argv.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = effort {
        argv.extend(["--effort".into(), effort.clone()]);
    }
}

/// The configured program `complete` and `talk` run in place of claude.
fn program_env(program: &[String]) -> Result<Vec<String>> {
    if program.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "{}={}",
        vendetta_harness::install::PROGRAM_ENV,
        serde_json::to_string(program)?
    )])
}
