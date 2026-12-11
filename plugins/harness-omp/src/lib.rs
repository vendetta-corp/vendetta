//! omp (oh-my-pi) as a Vendetta provider: its sessions and transcripts,
//! resume and launch arguments, efforts, process identity, and slash commands.

mod blocker;
mod commands;
mod records;
mod usage;

pub use records::{conversation_title, read_blob, read_image};

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs::File,
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    Command, Extension, ExtensionFile, Message, ParseContext, Plugin, ProgressBlocks, Reported,
    ResumeTarget, SessionLayout, TurnEvent, Unattended, owned, resume_from_file,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, PaneTitle, ProviderId, Services, TitleStep,
};

/// omp's `--thinking` levels, lowest first.
pub const EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub struct Omp;

impl Plugin for Omp {
    fn id(&self) -> &'static str {
        "omp"
    }

    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new("omp").expect("valid id"),
            name: "OMP".into(),
            icon: HarnessIcon {
                glyph: "\u{e22c}".into(), // nf-fae-pi
                fallback: "pi".into(),
                color: "#94e2d5".into(),
                large_glyph: true,
                logo: Some(Logo {
                    svg: include_str!("../logo/light.svg").into(),
                    svg_dark: Some(include_str!("../logo/dark.svg").into()),
                }),
            },
            capabilities: vec![
                Launch,
                Transcripts,
                NativeImages,
                NativeInteraction,
                NativeReports,
                ResumesFromFile,
                ResetsFromChat,
                QueuesPrompts,
                DeliversNow,
                QuestionNotes,
                ChangesModelLive,
                SessionProfiles,
                UsageLimits,
                Sandboxes,
                NamesAtLaunch,
                Completes,
                Talks,
                Master,
                DefersBaseline,
                ReadsSinceStart,
                RewritesTranscripts,
                ConversationTitles,
                SystemInstructions,
            ],
            detect: Detect {
                names: owned(&["omp"]),
                services: Some(Services {
                    commands: owned(SERVICES),
                    prefixes: owned(&[WORKER_PREFIX]),
                    ends: owned(ENDS),
                    value_options: owned(VALUE_OPTIONS),
                    switches: owned(SWITCHES),
                    optional_values: owned(&["-r"]),
                }),
                ..Detect::default()
            },
            efforts: owned(EFFORTS),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "extension".into(),
            logins: vec![
                vendetta_protocol::LoginProvider::Claude,
                vendetta_protocol::LoginProvider::Codex,
            ],
            open_transcript_prefix: None,
            // omp brands its title and shows a spinner and a prompt marker.
            pane_title: PaneTitle {
                steps: vec![
                    TitleStep::Prefix {
                        any: owned(&["π ", "\u{e22c} "]),
                    },
                    TitleStep::Spinner,
                    TitleStep::Prefix {
                        any: owned(&["> "]),
                    },
                ],
                generic: None,
                empty_keeps_terminal: false,
            },
        }
    }
    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        records::session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(records::session_layout(id))
    }
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        records::session_header(&mut reader, id)
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        if target.session_file.is_empty() {
            Ok(vec!["--resume", target.session_id])
        } else {
            resume_from_file(self.id(), target.session_file)
        }
    }
    fn usage(&self) -> Option<Box<dyn vendetta_harness::UsageRecords>> {
        Some(Box::<usage::Usage>::default())
    }

    /// Its launcher, `omp-master`, written to Vendetta's state directory,
    /// given the default prompt when the owner has none of their own, as
    /// Claude's Master is: the launcher refuses to start without one.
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
            "omp-master",
            include_str!("../integrations/master"),
            &request,
        )
    }

    /// One token, so an omp without the extension, which registers the flag
    /// and names the new session with it, drops it whole.
    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec![format!("--vendetta-name={name}")]
    }
    /// The models the last omp session started could run, as its extension
    /// wrote them (`omp-models.json` in Vendetta's state directory).
    fn models(&self, _environment: &[String]) -> Vec<vendetta_harness::wire::OfferedModel> {
        offered_models(&vendetta_protocol::state_directory().join("omp-models.json"))
    }
    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--thinking={effort}"))
    }
    fn model_command(&self, model: &str) -> String {
        format!("/switch {model}")
    }
    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &["--approval-mode=yolo"],
            environment: &[],
        }
    }
    fn conversation_title(&self, file: &mut File, id: &str) -> Option<String> {
        records::conversation_title(file, id)
    }
    fn profile_arguments(
        &self,
        skills: Option<&[String]>,
        tools: Option<&[String]>,
    ) -> Vec<String> {
        let mut arguments = Vec::new();
        for (values, flag, disabled) in [
            (skills, "--skills", "--no-skills"),
            (tools, "--tools", "--no-tools"),
        ] {
            match values {
                Some([]) => arguments.push(disabled.into()),
                Some(values) => arguments.push(format!("{flag}={}", values.join(","))),
                None => {}
            }
        }
        arguments
    }
    /// An omp user message, steering included.
    fn user_text(&self, value: &Value) -> Option<String> {
        let message = &value["message"];
        if value["type"] != "message" || message["role"] != "user" {
            return None;
        }
        match &message["content"] {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(
                parts
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(""),
            ),
            _ => None,
        }
    }
    /// Its print mode with no session, tools, extensions, skills, or rules,
    /// which keeps a headless answer quick and private.
    fn complete_command(
        &self,
        request: &vendetta_harness::wire::CompleteRequest,
    ) -> Result<vendetta_harness::wire::CompleteCommand> {
        let mut argv = vendetta_harness::wire::program_or(&request.program, "omp");
        argv.extend(
            [
                "-p",
                "--no-session",
                "--no-tools",
                "--no-extensions",
                "--no-skills",
                "--no-rules",
            ]
            .map(str::to_owned),
        );
        if let Some(model) = &request.model {
            argv.extend(["--model".into(), model.clone()]);
        }
        if let Some(effort) = &request.effort {
            argv.push(format!("--thinking={effort}"));
        }
        Ok(vendetta_harness::wire::CompleteCommand {
            argv,
            env: Vec::new(),
            stdin: Some(request.prompt.clone()),
        })
    }
    /// `vendetta-harness-omp talk`, beside this program: one omp in RPC mode
    /// for the call, turns in and text out as JSON lines.
    fn talk_command(
        &self,
        request: &vendetta_harness::wire::TalkRequest,
    ) -> Result<vendetta_harness::wire::TalkCommand> {
        let current = std::env::current_exe()?;
        let current = current.to_string_lossy();
        let program = Path::new(current.strip_suffix(" (deleted)").unwrap_or(&current))
            .with_file_name("vendetta-harness-omp");
        let mut argv = vec![
            program.to_string_lossy().into_owned(),
            "talk".to_owned(),
            "--system-prompt".to_owned(),
            request.system.clone(),
        ];
        if let Some(model) = &request.model {
            argv.extend(["--model".into(), model.clone()]);
        }
        if let Some(effort) = &request.effort {
            argv.extend(["--effort".into(), effort.clone()]);
        }
        let env = if request.program.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "{}={}",
                vendetta_harness::install::PROGRAM_ENV,
                serde_json::to_string(&request.program)?
            )]
        };
        Ok(vendetta_harness::wire::TalkCommand { argv, env })
    }
    fn commands(
        &self,
        reported: Option<Vec<Reported>>,
        terminal: bool,
        _cwd: &str,
    ) -> (bool, Vec<Command>) {
        if terminal {
            commands::list(reported)
        } else {
            (false, Vec::new())
        }
    }
    fn recover_offset(&self, file: &mut File, len: u64, expected: u64) -> Result<Option<u64>> {
        records::recover_offset(file, len, expected)
    }
    fn blob_root(&self, session: &Path, cwd: &str) -> Option<PathBuf> {
        records::blob_root(session, cwd)
    }
    fn local_root(&self, transcript: &Path) -> Option<PathBuf> {
        records::local_root(transcript)
    }
    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["message"]["content"], "text")
    }
    fn is_user_input(&self, value: &Value) -> bool {
        records::user(value)
    }
    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        records::reminder_content(value)
    }
    fn is_final_record(&self, value: &Value) -> bool {
        records::is_final(value)
    }
    fn checks_links(&self) -> bool {
        true
    }
    /// omp keeps a `session_stop` block as a hidden custom message: the
    /// extension's names a final's broken links.
    fn is_links_continuation(&self, value: &Value) -> bool {
        value["type"] == "custom_message"
            && value["customType"] == "session-stop-continuation"
            && match &value["content"] {
                Value::String(text) => vendetta_harness::native::sends_back(text),
                content => vendetta_harness::native::sends_back(&content.to_string()),
            }
    }
    fn turn_event(&self, value: &Value, offset: u64) -> TurnEvent {
        records::turn_event(value, offset, "omp")
    }
    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        records::progress_blocks(value)
    }
    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        records::calls(value)
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        records::result_ids(value)
    }
    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        records::call_inputs(value)
    }
    fn is_tool_result(&self, value: &Value) -> bool {
        records::is_tool_result(value)
    }
    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        records::parse_final(
            value,
            context.line_start,
            context.line_hash,
            context.blob_root,
            context.text_end,
        )
    }
    fn parse_tool_images(
        &self,
        value: &Value,
        context: &ParseContext<'_>,
    ) -> Result<Option<Message>> {
        records::parse_content(
            value,
            context.line_start,
            context.line_hash,
            context.blob_root,
            context.text_end,
            false,
        )
    }

    /// The extension in omp's agent folder's `extensions`, beside the
    /// interactive helper it loads: `PI_CODING_AGENT_DIR`'s (a sandbox's), else
    /// `~/.omp/agent`.
    fn extension(&self) -> Result<Option<Extension>> {
        let dir = agent_dir(
            std::env::var_os("PI_CODING_AGENT_DIR"),
            std::env::var_os("HOME"),
        )?
        .join("extensions");
        Ok(Some(Extension {
            files: vec![
                vendetta_harness::install::interactive_helper(&dir),
                ExtensionFile {
                    path: dir.join("vendetta.ts"),
                    contents: include_str!("../integrations/omp.ts"),
                    mode: 0o644,
                },
            ],
            next: "Restart omp and resume your conversation to load the extension.",
        }))
    }
}

/// omp's agent folder, where it loads extensions from: `PI_CODING_AGENT_DIR`
/// when set, else `~/.omp/agent`.
fn agent_dir(
    configured: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Result<PathBuf> {
    match configured.filter(|dir| !dir.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(PathBuf::from(home.context("HOME is not set")?).join(".omp/agent")),
    }
}

/// omp's service entry points, as its first positional argument.
const SERVICES: &[&str] = &["browser-relay", "auth-broker", "auth-gateway"];
/// The first argument of omp's internal workers.
const WORKER_PREFIX: &str = "__omp_worker_";
/// Arguments after which nothing is a service.
const ENDS: &[&str] = &["--", "--help", "-h", "--version", "-v"];
/// omp's options whose value is the next argument.
const VALUE_OPTIONS: &[&str] = &[
    "--cwd",
    "--config",
    "--add-dir",
    "--mode",
    "--fork",
    "--provider",
    "--model",
    "--smol",
    "--slow",
    "--plan",
    "--prewalk-into",
    "--plan-yolo-into",
    "--max-time",
    "--service-tier",
    "--api-key",
    "--system-prompt",
    "--system-prompt-template",
    "--append-system-prompt",
    "--provider-session-id",
    "--prompt-cache-key",
    "--session-dir",
    "--models",
    "--tools",
    "--thinking",
    "--export",
    "--hook",
    "--extension",
    "-e",
    "--trusted-extension",
    "--plugin-dir",
    "--skills",
    "--approval-mode",
    "--profile",
    "--alias",
];
/// omp's long options that take no value.
const SWITCHES: &[&str] = &[
    "--allow-home",
    "--continue",
    "--from-claude",
    "--from-codex",
    "--no-session",
    "--no-tools",
    "--no-lsp",
    "--no-pty",
    "--hide-thinking",
    "--advisor",
    "--external-thinking",
    "--prewalk",
    "--no-prewalk",
    "--plan-yolo",
    "--print",
    "--print-thoughts",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-title",
    "--auto-approve",
    "--yolo",
];

/// omp's agents: launched, resumed, their transcripts read, and their questions and images answered.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;

/// The models a list written by the extension offers: at most 512, each a
/// `provider/id` on one line; anything else, or a list past 1 MiB, offers none.
fn offered_models(path: &Path) -> Vec<vendetta_harness::wire::OfferedModel> {
    use std::io::Read;
    let mut text = String::new();
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    if file.take(1 << 20).read_to_string(&mut text).is_err() || text.len() >= 1 << 20 {
        return Vec::new();
    }
    let Ok(models) = serde_json::from_str::<Vec<vendetta_harness::wire::OfferedModel>>(&text)
    else {
        return Vec::new();
    };
    let one_line =
        |text: &str| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control);
    models
        .into_iter()
        .filter(|model| {
            one_line(&model.id)
                && one_line(&model.name)
                && model.id.contains('/')
                && !model.id.starts_with('-')
                && !model.id.chars().any(char::is_whitespace)
        })
        .take(512)
        .collect()
}

#[cfg(test)]
mod offered_tests {
    #[test]
    fn the_extension_list_is_offered_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-models.json");
        assert!(super::offered_models(&path).is_empty());
        std::fs::write(
            &path,
            r#"[{"id":"anthropic/claude-x","name":"Claude X"},{"id":"--model","name":"x"},
                {"id":"bare","name":"b"},{"id":"a/b c","name":"x"}]"#,
        )
        .unwrap();
        let offered = super::offered_models(&path);
        assert_eq!(offered.len(), 1);
        assert_eq!(
            (offered[0].id.as_str(), offered[0].name.as_str()),
            ("anthropic/claude-x", "Claude X")
        );
        std::fs::write(&path, "not json").unwrap();
        assert!(super::offered_models(&path).is_empty());
    }
}
