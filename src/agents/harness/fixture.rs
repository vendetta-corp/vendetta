//! The harness the worker's tests reach in place of a shipped one: it
//! launches, keeps transcripts, and has native reports and profiles, served
//! over a loopback socket as a plugin's harness is.
//!
//! Its sessions are `<root>/<cwd>/<time>_<id>.jsonl` under
//! `$FIXTURE_AGENT_DIR/sessions` or `~/.fixture/sessions`. A transcript opens
//! with `{"type":"session","id","cwd"}` (optionally after a
//! `{"type":"title","title"}` record), then `message` records whose
//! `message` has a `role` (`user`, `assistant`, `toolResult`), `content` (a
//! string or `text`, `thinking`, `toolCall`, and `image` blocks) and, for the
//! assistant, a `stopReason`: `stop` or `length` close a turn, `toolUse`
//! continues it.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use vendetta_harness::{
    Command, MAX_IMAGE_BYTES, MAX_IMAGES, Message, ParseContext, Plugin, ProgressBlocks, Reported,
    ResumeTarget, SessionLayout, TurnEvent, Unattended, complete_line, fallback_id,
    header_identity, owned, resume_from_file, safe_session_id,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, MAX_MESSAGE_ID_BYTES, MessageImage, PaneTitle,
    ProviderId, Services, TitleStep,
};

pub(crate) const ID: &str = "fixture";

const LOGO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" rx="3" fill="#94e2d5"/></svg>"##;

/// Its efforts, lowest first.
pub(crate) const EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The built-in commands it lists before those its extension reports.
const BUILTINS: &[(&str, &str)] = &[("model", "Switch the model"), ("compact", "Compact")];

pub(crate) struct Fixture;

impl Plugin for Fixture {
    fn id(&self) -> &'static str {
        ID
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new(ID).expect("valid id"),
            name: "Fixture".into(),
            icon: HarnessIcon {
                glyph: "F".into(),
                fallback: "fx".into(),
                color: "#94e2d5".into(),
                large_glyph: false,
                logo: Some(vendetta_protocol::Logo {
                    svg: LOGO.into(),
                    svg_dark: None,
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
                Completes,
                DefersBaseline,
                ReadsSinceStart,
                RewritesTranscripts,
                ConversationTitles,
            ],
            detect: Detect {
                names: owned(&[ID]),
                services: Some(Services {
                    commands: owned(&["browser-relay", "auth-broker", "auth-gateway"]),
                    prefixes: owned(&["__fixture_worker_"]),
                    ends: owned(&["--", "--help", "-h", "--version", "-v"]),
                    value_options: owned(&[
                        "--cwd",
                        "--model",
                        "--profile",
                        "--system-prompt",
                        "--thinking",
                        "--tools",
                        "--skills",
                        "--approval-mode",
                    ]),
                    switches: owned(&[
                        "--continue",
                        "--no-session",
                        "--no-tools",
                        "--no-skills",
                        "--yolo",
                    ]),
                    optional_values: owned(&["-r"]),
                }),
                ..Detect::default()
            },
            efforts: owned(EFFORTS),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "extension".into(),
            open_transcript_prefix: None,
            pane_title: PaneTitle {
                steps: vec![
                    TitleStep::Prefix {
                        any: owned(&["F "]),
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
        let mut roots = Vec::new();
        if let Some(root) = std::env::var_os("FIXTURE_AGENT_DIR").map(PathBuf::from) {
            roots.push(root.join("sessions"));
        }
        if let Some(home) = home {
            roots.push(home.join(".fixture/sessions"));
        }
        roots
    }
    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(SessionLayout {
            suffix: format!("_{id}.jsonl"),
            exact_name: false,
            max_depth: 3,
            skip_directory: None,
        })
    }
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        let mut header: Value = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        if header["type"] == "title" {
            header = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        }
        if header["type"] != "session" {
            return None;
        }
        header_identity(
            header["id"].as_str()?,
            header["cwd"].as_str()?,
            id,
            safe_session_id,
        )
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        if target.session_file.is_empty() {
            Ok(vec!["--resume", target.session_id])
        } else {
            resume_from_file(self.id(), target.session_file)
        }
    }
    fn usage(&self) -> Option<Box<dyn vendetta_harness::UsageRecords>> {
        Some(Box::<Usage>::default())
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
        file.seek(SeekFrom::Start(0)).ok()?;
        let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
        let mut record: Value = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        let mut title = None;
        if record["type"] == "title" {
            title = record["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .map(str::to_owned);
            record = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        }
        if record["type"] != "session" || record["id"].as_str() != Some(id) {
            return None;
        }
        Some(
            title
                .or_else(|| record["title"].as_str().map(str::to_owned))?
                .trim()
                .to_owned(),
        )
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
                    .collect(),
            ),
            _ => None,
        }
    }
    fn complete_command(
        &self,
        request: &vendetta_harness::wire::CompleteRequest,
    ) -> Result<vendetta_harness::wire::CompleteCommand> {
        let mut argv: Vec<String> = vec![ID.into(), "-p".into(), "--no-session".into()];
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
    fn commands(
        &self,
        reported: Option<Vec<Reported>>,
        terminal: bool,
        _cwd: &str,
    ) -> (bool, Vec<Command>) {
        if !terminal {
            return (false, Vec::new());
        }
        let live = reported.is_some();
        let builtins = BUILTINS.iter().map(|(name, description)| Command {
            name: (*name).into(),
            description: (*description).into(),
            hint: None,
            source: "builtin".into(),
        });
        let reported = reported.into_iter().flatten().map(|entry| Command {
            name: entry.name,
            description: entry.description,
            hint: None,
            source: entry.source,
        });
        (live, builtins.chain(reported).collect())
    }
    fn local_root(&self, transcript: &Path) -> Option<PathBuf> {
        transcript
            .extension()
            .is_some_and(|extension| extension == "jsonl")
            .then(|| transcript.with_extension("").join("local"))
    }
    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["message"]["content"], "text")
    }
    fn is_user_input(&self, value: &Value) -> bool {
        user(value)
    }
    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        user(value).then(|| &value["message"]["content"])
    }
    fn is_final_record(&self, value: &Value) -> bool {
        completed(&value["message"])
    }
    fn turn_event(&self, value: &Value, offset: u64) -> TurnEvent {
        if value["type"] != "message" {
            TurnEvent::None
        } else if user(value) {
            TurnEvent::Opened(format!("fixture-user-{offset:016x}"))
        } else if completed(&value["message"]) {
            TurnEvent::Closed
        } else {
            TurnEvent::None
        }
    }
    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        if value["type"] != "message" {
            return None;
        }
        let message = &value["message"];
        let blocks = message["content"].as_array()?;
        if message["role"] != "assistant"
            || matches!(message["stopReason"].as_str(), Some("error" | "aborted"))
        {
            return None;
        }
        let completed = completed(message);
        let commentary = !completed
            && (message["stopReason"] == "toolUse"
                || blocks.iter().any(|block| block["type"] == "toolCall"));
        (completed || commentary).then_some(ProgressBlocks {
            blocks,
            text_type: "text",
            thinking_type: "thinking",
            thinking_field: "thinking",
            commentary,
        })
    }
    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        tool_calls(value)
            .filter_map(|block| {
                let input = if block["intent"].is_string() {
                    &block["intent"]
                } else {
                    &block["arguments"]
                };
                Some((block["id"].as_str(), block["name"].as_str()?, input))
            })
            .collect()
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        if !self.is_tool_result(value) {
            return Vec::new();
        }
        value["message"]["toolCallId"]
            .as_str()
            .into_iter()
            .collect()
    }
    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        tool_calls(value)
            .filter_map(|block| Some((block["id"].as_str()?, &block["arguments"])))
            .collect()
    }
    fn is_tool_result(&self, value: &Value) -> bool {
        value["type"] == "message" && value["message"]["role"] == "toolResult"
    }
    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        if value["type"] != "message" || !completed(&value["message"]) {
            return Ok(None);
        }
        content(value, context, true)
    }
    fn parse_tool_images(
        &self,
        value: &Value,
        context: &ParseContext<'_>,
    ) -> Result<Option<Message>> {
        content(value, context, false)
    }
}

/// The model and effort its `model_change` and `thinking_level_change`
/// records name.
#[derive(Default)]
struct Usage {
    model: Option<(String, Option<String>)>,
    effort: Option<String>,
}

impl vendetta_harness::UsageRecords for Usage {
    fn markers(&self) -> &'static [&'static str] {
        &["\"model_change\"", "\"thinking_level_change\""]
    }
    fn observe(&mut self, record: &Value, _session_id: &str) {
        match record["type"].as_str() {
            Some("model_change") => {
                if let Some(model) = record["model"].as_str() {
                    self.model = Some(match model.split_once('/') {
                        Some((vendor, id)) => (id.into(), Some(vendor.into())),
                        None => (model.into(), None),
                    });
                }
            }
            Some("thinking_level_change") => {
                self.effort = record["thinkingLevel"].as_str().map(str::to_owned);
            }
            _ => {}
        }
    }
    fn info(&self, _complete: bool, _transcript: &Path) -> vendetta_harness::usage::Info {
        vendetta_harness::usage::Info {
            model: self
                .model
                .clone()
                .map(|(id, vendor)| vendetta_harness::usage::Model {
                    effort: self.effort.clone(),
                    ..vendetta_harness::usage::model(&id, vendor)
                }),
            ..Default::default()
        }
    }
}

fn user(value: &Value) -> bool {
    value["type"] == "message"
        && value["message"]["role"] == "user"
        && value["message"]["synthetic"] != true
}

fn completed(message: &Value) -> bool {
    message["role"] == "assistant"
        && matches!(message["stopReason"].as_str(), Some("stop" | "length"))
}

fn tool_calls(value: &Value) -> impl Iterator<Item = &Value> {
    let assistant = value["type"] == "message" && value["message"]["role"] == "assistant";
    value["message"]["content"]
        .as_array()
        .filter(|_| assistant)
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "toolCall")
}

/// A record's text (for a final) and its inline images; a tool result's
/// text stays private.
fn content(value: &Value, context: &ParseContext<'_>, is_final: bool) -> Result<Option<Message>> {
    let Some(blocks) = value["message"]["content"].as_array() else {
        return Ok(None);
    };
    let text: String = if is_final {
        blocks
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect()
    } else {
        String::new()
    };
    let images: Vec<&Value> = blocks
        .iter()
        .filter(|block| block["type"] == "image")
        .collect();
    if text.trim().is_empty() && images.is_empty() {
        return Ok(None);
    }
    ensure!(images.len() <= MAX_IMAGES, "Too many images");
    let images = if context.text_end != 0 && text.len() <= context.text_end {
        images.into_iter().map(image).collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let id = value["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_id(ID, context.line_start, context.line_hash));
    Ok(Some(Message {
        id,
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    }))
}

fn image(block: &Value) -> Result<MessageImage> {
    let mime = block["mimeType"].as_str().context("An image has no type")?;
    ensure!(
        matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
        "An image must be JPEG, PNG, or WebP"
    );
    let data = block["data"].as_str().context("An image has no data")?;
    let bytes = STANDARD
        .decode(data)
        .context("An image's data is not base64")?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "An image is empty or too large"
    );
    Ok(MessageImage {
        mime_type: mime.to_owned(),
        data: data.to_owned(),
    })
}
