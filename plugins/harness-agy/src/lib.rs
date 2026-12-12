//! Antigravity CLI (`agy`) as a harness: how its processes are told apart,
//! launch, resume, and its models, its transcripts
//! (`brain/ID/.system_generated/logs/transcript_full.jsonl`), the dialogs its
//! screen shows, and the Vendetta plugin `install` writes for it: hooks that
//! report status and give each root conversation the owner's note and
//! workflows.

mod blocker;
mod cached;
mod commands;
pub mod hook;
pub mod index;
mod install;
mod status;
mod usage;

use anyhow::Result;
use serde_json::Value;
use std::{
    io::BufRead,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::{
    Command, HookStatus, Message, ParseContext, Plugin, Reported, ResumeTarget, SessionLayout,
    TurnEvent, Unattended, UsageRecords, complete_line, owned,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, ProviderId, Services,
};

/// The transcript each conversation keeps, every step in full.
pub const TRANSCRIPT: &str = "transcript_full.jsonl";

/// Its subcommands, which are no agent.
const SERVICES: &[&str] = &[
    "acp",
    "agent",
    "agentapi",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "update",
    "usage",
];

/// Its options that take the next argument.
const VALUE_OPTIONS: &[&str] = &[
    "--add-dir",
    "--agent",
    "--conversation",
    "--resume",
    "-r",
    "--effort",
    "--input-format",
    "--json-schema",
    "--log-file",
    "--mode",
    "--model",
    "--output-format",
    "--print-timeout",
    "--project",
    "--settings",
];

/// Its options that take none.
const SWITCHES: &[&str] = &[
    "-c",
    "--continue",
    "--dangerously-skip-permissions",
    "--disable-slash-commands",
    "--new-project",
    "--remote-agent",
    "--remote-control",
    "--sandbox",
    "-i",
    "--prompt-interactive",
    "-p",
    "--print",
    "--prompt",
];

/// What `agy models` printed, read at most every ten minutes.
static MODELS: cached::Cached = cached::Cached::new(&["models"], Duration::from_secs(600));

pub struct Agy;

impl Plugin for Agy {
    fn id(&self) -> &'static str {
        "agy"
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new("agy").expect("valid id"),
            name: "Antigravity".into(),
            icon: HarnessIcon {
                glyph: "\u{f135}".into(), // nf-fa-rocket
                fallback: "Antigravity".into(),
                color: "#89b4fa".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: vec![
                Launch,
                Transcripts,
                UsageLimits,
                Sandboxes,
                ConversationTitles,
                ReadsSinceStart,
                ChangesModelLive,
                SystemInstructions,
                TranscriptStatus,
                ScreenPrompts,
                IdleUntilRecorded,
                DefersBaseline,
            ],
            detect: Detect {
                names: owned(&["agy"]),
                services: Some(Services {
                    commands: owned(SERVICES),
                    value_options: owned(VALUE_OPTIONS),
                    switches: owned(SWITCHES),
                    ..Services::default()
                }),
                ..Detect::default()
            },
            efforts: owned(&["low", "medium", "high", "xhigh", "max"]),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "hook".into(),
            // It holds its conversation's database open, not its transcript.
            logins: vec![vendetta_protocol::LoginProvider::Google],
            open_transcript_prefix: Some("conversations/".into()),
            pane_title: Default::default(),
        }
    }

    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        hook::status(event, value)
    }

    fn hook_session_id(&self, id: &str) -> bool {
        valid_id(id)
    }

    fn install(&self, executable: &Path) -> Result<()> {
        install::install(executable)
    }

    fn uninstall(&self) -> Result<()> {
        install::uninstall()
    }

    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::<status::Transcript>::default())
    }

    /// `antigravity-cli/conversations/ID.db` stands for that conversation's
    /// transcript under `brain`.
    fn open_transcript(&self, open: &Path) -> Option<PathBuf> {
        let id = open.file_name()?.to_str()?.strip_suffix(".db")?;
        let data = open.parent()?.parent()?;
        valid_id(id).then(|| transcript(data, id))
    }

    fn transcript_session(&self, transcript: &Path) -> Option<String> {
        let id = transcript.ancestors().nth(3)?.file_name()?.to_str()?;
        (valid_id(id) && self.accepts_session_path(transcript, id)).then(|| id.to_owned())
    }

    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }

    fn screen_idle(&self, screen: &str) -> Option<String> {
        blocker::screen_idle(screen)
    }

    // Sessions.

    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        index::data_dir(home)
            .map(|data| data.join("brain"))
            .into_iter()
            .collect()
    }

    fn session_layout(&self, _id: &str) -> Option<SessionLayout> {
        Some(SessionLayout {
            suffix: TRANSCRIPT.into(),
            exact_name: true,
            max_depth: 3,
            skip_directory: None,
        })
    }

    fn valid_session_id(&self, id: &str) -> bool {
        valid_id(id)
    }

    fn accepts_session_path(&self, path: &Path, id: &str) -> bool {
        path.ends_with(
            Path::new(id)
                .join(".system_generated/logs")
                .join(TRANSCRIPT),
        )
    }

    /// agy's transcripts name neither their conversation nor its folder:
    /// the conversation is the one asked for, on a transcript of agy's, and
    /// its folder the workspace its index records.
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        if !valid_id(id) {
            return None;
        }
        let first: Value = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        if !first["step_index"].is_u64() || !first["type"].is_string() {
            return None;
        }
        // agy indexes a conversation some time after it starts; its hooks'
        // records name the folder of one still running.
        let cwd = index::data_dir(None)
            .and_then(|data| index::entry(&data, id)?.cwd)
            .or_else(|| hooked_cwd(&vendetta_protocol::state_directory(), id))?;
        vendetta_harness::header_identity(id, &cwd, id, valid_id)
    }

    fn conversation_title(&self, _file: &mut std::fs::File, id: &str) -> Option<String> {
        index::entry(&index::data_dir(None)?, id)?.title
    }

    // Launch and resume.

    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--conversation", target.session_id])
    }

    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--effort={effort}"))
    }

    /// A model whose id names its effort (`gemini-4-neon-medium`) takes no
    /// `--effort`, which agy ignores for it: the effort picks the id of that
    /// model at that effort when `agy models` lists one.
    fn choice_arguments(&self, model: Option<&str>, effort: Option<&str>) -> Vec<String> {
        let listed = |id: &str| {
            MODELS
                .get()
                .is_some_and(|(text, _)| models(&text).iter().any(|model| model.id == id))
        };
        choice_arguments(model, effort, listed)
    }

    fn prepare(&self, cwd: &Path) -> Result<()> {
        install::trust(cwd)
    }

    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &["--dangerously-skip-permissions"],
            environment: &[],
        }
    }

    /// `agy models`, as its picker names them.
    fn models(&self, _environment: &[String]) -> Vec<vendetta_harness::wire::OfferedModel> {
        MODELS
            .get()
            .map(|(text, _)| models(&text))
            .unwrap_or_default()
    }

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

    // Transcript records.

    fn user_text(&self, value: &Value) -> Option<String> {
        self.is_user_input(value)
            .then(|| value["content"].as_str().map(request))
            .flatten()
    }

    fn history_text(&self, value: &Value) -> Option<String> {
        self.user_text(value)
    }

    fn is_user_input(&self, value: &Value) -> bool {
        value["type"] == "USER_INPUT" && value["source"] == "USER_EXPLICIT"
    }

    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        self.is_user_input(value).then_some(&value["content"])
    }

    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["content"], "")
    }

    fn is_final_record(&self, value: &Value) -> bool {
        value["type"] == "PLANNER_RESPONSE"
            && value["status"] == "DONE"
            && value["content"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
            && value["tool_calls"]
                .as_array()
                .is_none_or(|calls| calls.is_empty())
    }

    fn turn_event(&self, value: &Value, _offset: u64) -> TurnEvent {
        if self.is_user_input(value) {
            value["step_index"]
                .as_u64()
                .map_or(TurnEvent::None, |step| {
                    TurnEvent::Opened(format!("step-{step}"))
                })
        } else if self.is_final_record(value) {
            TurnEvent::Closed
        } else {
            TurnEvent::None
        }
    }

    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        if value["type"] != "PLANNER_RESPONSE" {
            return Vec::new();
        }
        value["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|call| Some((None, call["name"].as_str()?, &call["args"])))
            .collect()
    }

    fn checks_links(&self) -> bool {
        true
    }

    /// A Stop hook's block is a system message naming the hook.
    fn is_links_continuation(&self, value: &Value) -> bool {
        value["type"] == "SYSTEM_MESSAGE"
            && value["content"].as_str().is_some_and(|text| {
                text.contains("Stop hook blocked termination:")
                    && vendetta_harness::native::sends_back(text)
            })
    }

    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        if !self.is_final_record(value) {
            return Ok(None);
        }
        let text = value["content"].as_str().unwrap_or_default().to_owned();
        let id = value["step_index"]
            .as_u64()
            .map(|step| format!("agy-step-{step}"))
            .filter(|id| id.len() <= MAX_MESSAGE_ID_BYTES)
            .unwrap_or_else(|| {
                vendetta_harness::fallback_id("agy", context.line_start, context.line_hash)
            });
        Ok(Some(Message {
            id,
            text,
            images: Vec::new(),
            image_refs: Vec::new(),
            final_reference: None,
            schedule_run: None,
        }))
    }
}

/// Conversation `id`'s transcript in agy's data folder `data`.
pub fn transcript(data: &Path, id: &str) -> PathBuf {
    data.join("brain")
        .join(id)
        .join(".system_generated/logs")
        .join(TRANSCRIPT)
}

/// A conversation id as agy writes them: a UUID.
/// The working folder the newest hook record of conversation `id` names, in
/// the status `directory` (`PID-ID.json`).
pub fn hooked_cwd(directory: &Path, id: &str) -> Option<String> {
    let suffix = format!("-{id}.json");
    std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|file| {
            file.file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(&suffix))
        })
        .filter_map(|file| {
            let modified = file.metadata().ok()?.modified().ok()?;
            let record: Value = serde_json::from_slice(&std::fs::read(file.path()).ok()?).ok()?;
            let cwd = record["cwd"]
                .as_str()
                .filter(|cwd| !cwd.is_empty())?
                .to_owned();
            Some((modified, cwd))
        })
        .max()
        .map(|(_, cwd)| cwd)
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// What the owner typed, from agy's user input: its request, without the
/// metadata agy adds around it.
pub fn request(content: &str) -> String {
    content
        .split_once("<USER_REQUEST>")
        .and_then(|(_, rest)| rest.split_once("</USER_REQUEST>"))
        .map_or(content, |(request, _)| request)
        .trim_matches('\n')
        .to_owned()
}

/// The efforts agy's model ids end in.
const ID_EFFORTS: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

/// `model` without the effort its id ends in, for one that names it.
fn without_effort(model: &str) -> Option<&str> {
    model
        .rsplit_once('-')
        .filter(|(base, effort)| !base.is_empty() && ID_EFFORTS.contains(effort))
        .map(|(base, _)| base)
}

/// `--model` and `--effort` for a launch, the effort folded into a model id
/// that names one: the id at that effort where `listed` has it, else the
/// model as asked.
pub fn choice_arguments(
    model: Option<&str>,
    effort: Option<&str>,
    listed: impl Fn(&str) -> bool,
) -> Vec<String> {
    let Some(model) = model else {
        return effort
            .map(|effort| format!("--effort={effort}"))
            .into_iter()
            .collect();
    };
    match without_effort(model) {
        Some(base) => {
            let chosen = effort
                .map(|effort| format!("{base}-{effort}"))
                .filter(|id| listed(id))
                .unwrap_or_else(|| model.to_owned());
            vec![format!("--model={chosen}")]
        }
        None => std::iter::once(format!("--model={model}"))
            .chain(effort.map(|effort| format!("--effort={effort}")))
            .collect(),
    }
}

/// `agy models`' lines: each model's id and name, tab apart.
pub fn models(text: &str) -> Vec<vendetta_harness::wire::OfferedModel> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, name)| (id.trim(), name.trim()))
        .filter(|(id, name)| {
            !id.is_empty()
                && id.len() <= 128
                && !name.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
        .take(64)
        .map(|(id, name)| vendetta_harness::wire::OfferedModel {
            id: id.into(),
            name: name.chars().take(128).collect(),
            login: None,
            source: None,
        })
        .collect()
}

/// Antigravity CLI's agents and their state, from its plugin's hooks.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
