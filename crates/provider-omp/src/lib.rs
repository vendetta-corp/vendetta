//! omp (oh-my-pi) as a Vendetta provider: its sessions and transcripts,
//! resume and launch arguments, efforts, process identity, and slash commands.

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
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, PaneTitle, Provider, ProviderId, Services,
    TitleStep,
};
use vendetta_provider::{
    Command, Extension, ExtensionFile, Message, ParseContext, ProgressBlocks, ProviderPlugin,
    Reported, ResumeTarget, SessionLayout, TurnEvent, Unattended, owned, resume_from_file,
};

/// omp's `--thinking` levels, lowest first.
pub const EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub struct Omp;

impl ProviderPlugin for Omp {
    fn id(&self) -> Provider {
        Provider::Omp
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
                QuestionNotes,
                ChangesModelLive,
                SessionProfiles,
                Completes,
                DefersBaseline,
                RewritesTranscripts,
                ConversationTitles,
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
            resume_from_file(self.id().as_str(), target.session_file)
        }
    }
    fn usage(&self) -> Option<Box<dyn vendetta_provider::UsageRecords>> {
        Some(Box::<usage::Usage>::default())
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
    fn status_source(&self) -> &'static str {
        "extension"
    }
    fn pane_title(
        &self,
        terminal: &str,
        _conversation: Option<&str>,
        _project: &str,
        _cwd: &str,
    ) -> String {
        vendetta_protocol::omp_title(terminal)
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
    fn turn_event(&self, value: &Value, offset: u64) -> TurnEvent {
        records::turn_event(value, offset)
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

    /// The extension in `~/.omp/agent/extensions`, beside the interactive
    /// helper it loads.
    fn extension(&self) -> Result<Option<Extension>> {
        let dir = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
            .join(".omp/agent/extensions");
        Ok(Some(Extension {
            files: vec![
                ExtensionFile {
                    path: dir.join(".vendetta/interactive.ts"),
                    contents: include_str!("../../../integrations/.vendetta/interactive.ts"),
                    mode: 0o644,
                },
                ExtensionFile {
                    path: dir.join("vendetta.ts"),
                    contents: include_str!("../../../integrations/omp.ts"),
                    mode: 0o644,
                },
            ],
            next: "Restart omp and resume your conversation to load the extension.",
        }))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_conforms() {
        use vendetta_provider::conformance::{Fixtures, run};
        run(
            &Omp,
            &Fixtures {
                agents: &[
                    ("omp", b"omp\0fix the browser-relay\0"),
                    ("omp", b"omp\0--model\0x\0"),
                ],
                not_agents: &[
                    ("omp", b"omp\0browser-relay\0--port\09224\0"),
                    ("omp", b"omp\0auth-broker\0serve\0"),
                    ("node", b"node\0omp\0"),
                ],
                pane_titles: &[
                    ("π ⠸ acme-art.shop", None, "", "", "acme-art.shop"),
                    ("π acme-art.shop", None, "", "", "acme-art.shop"),
                    (
                        "\u{e22c} ⠋ Fix π calculation",
                        None,
                        "",
                        "",
                        "Fix π calculation",
                    ),
                    ("Fix π calculation", None, "", "", "Fix π calculation"),
                    (
                        "π > Fix a > b comparison",
                        None,
                        "",
                        "",
                        "Fix a > b comparison",
                    ),
                    (
                        "> Fix a > b comparison",
                        None,
                        "",
                        "",
                        "Fix a > b comparison",
                    ),
                    ("omp", Some("Named"), "omp", "/w/omp", "omp"),
                ],
                ..Default::default()
            },
        );
    }

    #[test]
    fn terminal_less_agents_get_no_commands() {
        let reported = Reported {
            name: "deploy".into(),
            description: String::new(),
            source: "extension".into(),
        };
        assert_eq!(
            Omp.commands(Some(vec![reported]), false, "/"),
            (false, Vec::new())
        );
    }
}
