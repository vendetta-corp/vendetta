//! omp (oh-my-pi) as a Vendetta provider: its sessions and transcripts,
//! resume and launch arguments, efforts, process identity, and slash commands.

mod blocker;
mod commands;
mod records;
mod tools;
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
    Command, Extension, ExtensionFile, HiddenInput, Message, ParseContext, Plugin, ProgressBlocks,
    Reported, ResumeTarget, SessionLayout, TurnEvent, Unattended, owned, resume_from_file,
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
            short_flags: Default::default(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "extension".into(),
            logins: vec![
                vendetta_protocol::LoginProvider::Claude,
                vendetta_protocol::LoginProvider::Codex,
                vendetta_protocol::LoginProvider::Google,
                vendetta_protocol::LoginProvider::Native,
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
                asking: Vec::new(),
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
    /// Nothing newer is added from the login's own list: omp keeps its cache
    /// for a day and won't start on a model that is not in it. Nor is
    /// `omp models` run to renew that cache: offline it leaves only omp's
    /// bundled models there, and exits well.
    fn models(
        &self,
        _request: &vendetta_harness::wire::ModelsRequest,
    ) -> Vec<vendetta_harness::wire::OfferedModel> {
        offered_models(&vendetta_protocol_rt::state_directory().join("omp-models.json"))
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
    fn hidden_input(&self, value: &Value) -> Option<HiddenInput> {
        let message = &value["message"];
        if value["type"] == "message" {
            return (message["role"] == "assistant" && message["stopReason"] == "aborted")
                .then_some(HiddenInput::Interrupt);
        }
        if value["type"] != "custom_message" {
            return None;
        }
        match value["customType"].as_str()? {
            "skill-prompt" => Some(HiddenInput::Owner),
            // A `session_stop` handler's block: the turn goes on.
            "session-stop-continuation" => None,
            "async-result" => {
                let jobs = value["details"]["jobs"].as_array().into_iter().flatten();
                let ids = jobs.map(|job| job["jobId"].as_str().unwrap_or_default().to_owned());
                Some(HiddenInput::FollowUp(ids.collect()))
            }
            _ => Some(HiddenInput::Wake),
        }
    }

    /// Any message but the context omp puts beside a prompt, so an extension's too.
    fn goes_on(&self, value: &Value) -> bool {
        const CONTEXT: [&str; 10] = [
            "attachment",
            "context",
            "notice",
            "prelude",
            "reference",
            "reminder",
            "background-tan-dispatch",
            "interrupted-thinking",
            "irc:autoreply",
            "irc:relay",
        ];
        value["type"] == "custom_message"
            && value["customType"]
                .as_str()
                .is_some_and(|kind| !CONTEXT.iter().any(|word| kind.contains(word)))
    }

    fn jobs(&self, value: &Value) -> Vec<String> {
        let job = &value["message"]["details"]["async"]["jobId"];
        job.as_str().map(str::to_owned).into_iter().collect()
    }

    fn is_error(&self, value: &Value) -> bool {
        let message = &value["message"];
        value["type"] == "message"
            && message["role"] == "assistant"
            && message["stopReason"] == "error"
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
    fn is_exit(&self, value: &Value) -> bool {
        value["type"] == "custom" && value["customType"] == "session_exit"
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
    fn failed<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        if value["message"]["isError"] == true {
            records::result_ids(value)
        } else {
            Vec::new()
        }
    }
    /// The arguments of each call, where `calls` gives its stated intent.
    fn full_calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        if value["type"] != "message" || value["message"]["role"] != "assistant" {
            return Vec::new();
        }
        value["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "toolCall")
            .filter_map(|block| {
                Some((
                    block["id"].as_str(),
                    block["name"].as_str()?,
                    &block["arguments"],
                ))
            })
            .collect()
    }
    fn result_text(&self, value: &Value, id: &str) -> Option<String> {
        if records::result_ids(value) != [id] {
            return None;
        }
        Some(
            value["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
    /// `calls` gives omp's stated intent for a call's input; its edits are in the arguments.
    fn edit_calls(&self, value: &Value) -> Vec<vendetta_harness::edits::EditCall> {
        let blocks = value["message"]["content"].as_array().into_iter().flatten();
        let calls = blocks
            .filter(|block| block["type"] == "toolCall")
            .filter_map(|block| {
                Some((
                    block["id"].as_str(),
                    block["name"].as_str()?,
                    &block["arguments"],
                ))
            });
        vendetta_harness::edits::edit_calls(
            if value["type"] == "message" && value["message"]["role"] == "assistant" {
                calls.collect::<Vec<_>>()
            } else {
                Vec::new()
            },
            |_| None,
        )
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

    fn tools_home(&self) -> Result<PathBuf> {
        tools::agent_folder()
    }

    fn tools_register(
        &self,
        request: &vendetta_harness::wire::RegisterRequest,
    ) -> Result<vendetta_harness::wire::Registered> {
        tools::register(&tools::agent_folder()?, request)
    }

    fn tools_import(
        &self,
        request: &vendetta_harness::wire::ImportRequest,
    ) -> Result<vendetta_harness::wire::Imported> {
        tools::import(&tools::agent_folder()?, request)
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

/// The models the lists written by the extension offer (`omp-models.json`, by
/// login and source): at most 512, each a `provider/id` on one line, tagged
/// with its login, and with its source when only one source lists it; each
/// login's defaults first, so a start on it runs its default
/// (`agents::harnesses::login_model`). Anything else, or a file past 4 MiB,
/// offers none.
fn offered_models(path: &Path) -> Vec<vendetta_harness::wire::OfferedModel> {
    use std::collections::BTreeMap;
    use std::io::Read;
    use vendetta_protocol::LoginProvider;
    use vendetta_protocol::rpc::ui::LoginSource;
    #[derive(serde::Deserialize)]
    struct Listed {
        #[serde(default)]
        default: Option<String>,
        models: Vec<Model>,
    }
    #[derive(serde::Deserialize)]
    struct Model {
        id: String,
        name: String,
    }
    const LIMIT: u64 = 4 << 20;
    let mut text = String::new();
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    if file.take(LIMIT).read_to_string(&mut text).is_err() || text.len() as u64 >= LIMIT {
        return Vec::new();
    }
    let Ok(lists) = serde_json::from_str::<BTreeMap<String, BTreeMap<String, Listed>>>(&text)
    else {
        return Vec::new();
    };
    let one_line =
        |text: &str| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control);
    let valid = |model: &Model| {
        one_line(&model.id)
            && one_line(&model.name)
            && model.id.contains('/')
            && !model.id.starts_with('-')
            && !model.id.chars().any(char::is_whitespace)
    };
    let mut offered = Vec::new();
    for login in LoginProvider::ALL {
        let Some(sources) = lists.get(login.name()) else {
            continue;
        };
        let sources: Vec<(LoginSource, &Listed)> = [
            ("own", LoginSource::Own),
            ("coordinator", LoginSource::Coordinator),
        ]
        .into_iter()
        .filter_map(|(name, source)| Some((source, sources.get(name)?)))
        .collect();
        // Each model once: its name as the first source lists it, its
        // source when that is the only one; defaults first.
        let mut models: Vec<(String, String, Vec<LoginSource>)> = Vec::new();
        let mut defaults = Vec::new();
        for (source, listed) in &sources {
            for model in listed.models.iter().filter(|model| valid(model)) {
                match models.iter_mut().find(|(id, ..)| *id == model.id) {
                    Some((.., has)) => has.push(*source),
                    None => models.push((model.id.clone(), model.name.clone(), vec![*source])),
                }
            }
            if let Some(default) = &listed.default
                && !defaults.contains(default)
            {
                defaults.push(default.clone());
            }
        }
        let rank = |id: &str| defaults.iter().position(|default| default == id);
        models.sort_by_key(|(id, ..)| rank(id).unwrap_or(usize::MAX));
        offered.extend(models.into_iter().map(|(id, name, has)| {
            vendetta_harness::wire::OfferedModel {
                id,
                name,
                login: Some(login),
                source: match has.as_slice() {
                    [only] => Some(*only),
                    _ => None,
                },
            }
        }));
    }
    offered.truncate(512);
    offered
}

#[cfg(test)]
mod offered_tests {
    use vendetta_protocol::LoginProvider;
    use vendetta_protocol::rpc::ui::LoginSource;

    #[test]
    fn the_extension_lists_are_offered_by_login_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-models.json");
        assert!(super::offered_models(&path).is_empty());
        std::fs::write(
            &path,
            r#"{"claude": {
                  "own": {"default": "anthropic/opus", "models": [
                    {"id":"anthropic/sonnet","name":"Sonnet"},{"id":"anthropic/opus","name":"Opus"},
                    {"id":"--model","name":"x"},{"id":"bare","name":"b"},{"id":"a/b c","name":"x"}]},
                  "coordinator": {"default": "anthropic/opus", "models": [
                    {"id":"anthropic/opus","name":"Opus"},{"id":"anthropic/haiku","name":"Haiku"}]}},
                "native": {"own": {"models": [{"id":"openai/gpt","name":"GPT"}]}},
                "google": {"coordinator": {"models": []}}}"#,
        )
        .unwrap();
        let offered: Vec<_> = super::offered_models(&path)
            .into_iter()
            .map(|model| (model.id, model.name, model.login, model.source))
            .collect();
        let claude = Some(LoginProvider::Claude);
        assert_eq!(
            offered,
            [
                ("anthropic/opus".into(), "Opus".into(), claude, None),
                (
                    "anthropic/sonnet".into(),
                    "Sonnet".into(),
                    claude,
                    Some(LoginSource::Own)
                ),
                (
                    "anthropic/haiku".into(),
                    "Haiku".into(),
                    claude,
                    Some(LoginSource::Coordinator)
                ),
                (
                    "openai/gpt".into(),
                    "GPT".into(),
                    Some(LoginProvider::Native),
                    Some(LoginSource::Own)
                ),
            ]
        );
        // The list one session wrote before logins: none, until omp writes again.
        std::fs::write(&path, r#"[{"id":"anthropic/claude-x","name":"Claude X"}]"#).unwrap();
        assert!(super::offered_models(&path).is_empty());
        std::fs::write(&path, "not json").unwrap();
        assert!(super::offered_models(&path).is_empty());
    }
}
