//! OpenCode as a Vendetta harness: launched and resumed by session ID, its
//! questions and images answered through the plugin `install` puts in its
//! config folder, which also writes the transcripts read here; titles are read
//! from its database.

use anyhow::Result;
use serde_json::Value;
use std::{
    fs::File,
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    Extension, ExtensionFile, HiddenInput, Message, OtherForm, ParseContext, Plugin,
    ProgressBlocks, ResumeTarget, SessionLayout, TurnEvent, Unattended,
    wire::{Asks, Decided, Noted},
};
use vendetta_omp_records as records;
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MessageImage, PaneTitle, ProviderId,
    Refusals, Services, SharedServer, TitleStep,
};

mod titles;
mod tools;
mod transcript;

pub struct OpenCode;

mod blocker;

impl Plugin for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }
    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ProviderId::new("opencode").expect("valid id"),
            name: "OpenCode".into(),
            icon: HarnessIcon {
                glyph: "\u{f121}".into(), // nf-fa-code
                fallback: "OpenCode".into(),
                color: "#cdd6f4".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("../logo/light.svg").into(),
                    svg_dark: Some(include_str!("../logo/dark.svg").into()),
                }),
            },
            capabilities: vec![
                Capability::Launch,
                Capability::NativeImages,
                Capability::NativeInteraction,
                Capability::SystemInstructions,
                Capability::ConversationTitles,
                Capability::IndexTitles,
                Capability::Transcripts,
                Capability::PluginTranscripts,
                Capability::DefersBaseline,
                Capability::ReadsSinceStart,
                Capability::RepeatsFinals,
                Capability::NamesMessages,
            ],
            detect: Detect {
                names: vendetta_harness::owned(&["opencode"]),
                services: Some(Services {
                    commands: vendetta_harness::owned(&["serve"]),
                    ..Services::default()
                }),
                shared_server: Some(SharedServer {
                    session_variable: "OPENCODE_SESSION_ID".into(),
                    recorded: true,
                }),
                ..Detect::default()
            },
            efforts: Vec::new(),
            short_flags: Default::default(),
            profile_tools: Vec::new(),
            refusals: Refusals {
                model: Some(
                    "OpenCode takes no model at launch: pick it with /models in its terminal"
                        .into(),
                ),
                ..Refusals::default()
            },
            status_source: "plugin".into(),
            logins: vec![vendetta_protocol::LoginProvider::Native],
            open_transcript_prefix: None,
            pane_title: PaneTitle {
                steps: vec![TitleStep::Prefix {
                    any: vendetta_harness::owned(&["OC | "]),
                }],
                ..PaneTitle::default()
            },
        }
    }
    fn stored_title(&self, id: &str) -> Option<String> {
        titles::title(&titles::database()?, id)
    }
    fn title_files(&self) -> Vec<PathBuf> {
        titles::database()
            .map(|database| titles::files(&database))
            .unwrap_or_default()
    }
    /// Its store's, whatever its transcript is.
    fn conversation_title(&self, _file: &mut File, id: &str) -> Option<String> {
        self.stored_title(id)
    }

    fn session_roots(&self, _home: Option<&Path>) -> Vec<PathBuf> {
        vec![transcript::root()]
    }
    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(transcript::layout(id))
    }
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        transcript::header(&mut reader, id)
    }
    /// The folder of its pictures, beside it.
    fn blob_root(&self, session: &Path, _cwd: &str) -> Option<PathBuf> {
        Some(session.with_extension(""))
    }
    fn keeps_log(&self) -> bool {
        true
    }

    fn user_text(&self, value: &Value) -> Option<String> {
        records::user(value).then(|| transcript::text(value))
    }
    /// Every word of it: OpenCode has its own context in other records, so what begins with `<` is
    /// the owner's too.
    fn history_text(&self, value: &Value) -> Option<String> {
        self.user_text(value)
    }
    fn is_user_input(&self, value: &Value) -> bool {
        records::user(value)
    }
    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        records::reminder_content(value)
    }
    fn is_given(&self, value: &Value) -> bool {
        self.given_name(value).is_some()
    }
    fn given_name(&self, value: &Value) -> Option<String> {
        transcript::given_name(value)
    }
    fn prompt_images(
        &self,
        value: &Value,
        context: &ParseContext<'_>,
        _: &dyn Fn() -> Option<Value>,
    ) -> Result<Vec<MessageImage>> {
        Ok(transcript::pictures(value, context.blob_root))
    }
    fn other_forms(&self, value: &Value) -> Vec<OtherForm> {
        transcript::other_forms(value)
    }
    fn hidden_input(&self, value: &Value) -> Option<HiddenInput> {
        transcript::hidden_input(value)
    }
    fn command_typed(&self, value: &Value) -> Option<String> {
        transcript::command_typed(value)
    }
    fn noted(&self, _value: &Value, input: &HiddenInput) -> Option<Noted> {
        transcript::noted(input)
    }
    fn holds_words(&self, value: &Value) -> bool {
        transcript::holds_words(value)
    }
    fn quiet(&self, value: &Value) -> bool {
        transcript::quiet(value)
    }

    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["message"]["content"], "text")
    }
    /// Two terminals of one conversation can each write a reply at the same moment.
    fn final_uuid<'v>(&self, value: &'v Value) -> Option<&'v str> {
        records::is_final(value)
            .then(|| value["id"].as_str())
            .flatten()
    }
    fn is_final_record(&self, value: &Value) -> bool {
        records::is_final(value)
    }
    fn is_error(&self, value: &Value) -> bool {
        value["message"]["role"] == "assistant" && value["message"]["stopReason"] == "error"
    }
    fn turn_event(&self, value: &Value, offset: u64) -> TurnEvent {
        records::turn_event(value, offset, "opencode")
    }
    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        Ok(transcript::parse_final(value, context))
    }
    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        records::progress_blocks(value)
    }

    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        records::calls(value)
    }
    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        records::call_inputs(value)
    }
    fn is_tool_result(&self, value: &Value) -> bool {
        records::is_tool_result(value)
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        records::result_ids(value)
    }
    fn result_text(&self, value: &Value, id: &str) -> Option<String> {
        (records::result_ids(value) == [id]).then(|| transcript::text(value))
    }
    fn failed<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        if value["message"]["isError"] == true {
            records::result_ids(value)
        } else {
            Vec::new()
        }
    }
    fn asks(&self, name: &str) -> Option<Asks> {
        transcript::asks(name)
    }
    fn asked(&self, name: &str, input: &Value) -> Option<String> {
        transcript::asked(name, input)
    }
    fn answer(&self, value: &Value, id: &str) -> Option<String> {
        transcript::answer(value, id)
    }
    fn decided(&self, value: &Value, id: &str) -> Option<Decided> {
        transcript::decided(value, id)
    }

    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &["--auto"],
            environment: &[],
        }
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--session", target.session_id])
    }

    /// The plugin in OpenCode's config folder, beside the interactive helper
    /// it loads.
    fn extension(&self) -> Result<Option<Extension>> {
        Ok(Some(extension_in(&plugins_folder()?)))
    }

    fn tools_home(&self) -> Result<std::path::PathBuf> {
        tools::tools_folder()
    }

    fn tools_register(
        &self,
        request: &vendetta_harness::wire::RegisterRequest,
    ) -> Result<vendetta_harness::wire::Registered> {
        tools::register(&tools::tools_folder()?, request)
    }

    fn tools_import(
        &self,
        request: &vendetta_harness::wire::ImportRequest,
    ) -> Result<vendetta_harness::wire::Imported> {
        tools::import(&tools::tools_folder()?, request)
    }
}

/// OpenCode's plugins folder: in `OPENCODE_CONFIG_DIR`, else its folder in
/// the config home.
fn plugins_folder() -> Result<PathBuf> {
    Ok(tools::config_folder()?.join("plugins"))
}

/// The plugin in plugins folder `dir`: `vendetta.ts`, which OpenCode loads in
/// its background server, and `vendetta/tui.ts`, in each terminal; what they
/// load comes first.
fn extension_in(dir: &Path) -> Extension {
    let file = |name: &str, contents| ExtensionFile {
        path: dir.join(name),
        contents,
        mode: 0o644,
    };
    Extension {
        files: vec![
            vendetta_harness::install::interactive_helper(dir),
            file(
                ".vendetta/reporter.ts",
                include_str!("../integrations/.vendetta/reporter.ts"),
            ),
            file(
                ".vendetta/transcript.ts",
                include_str!("../integrations/.vendetta/transcript.ts"),
            ),
            file(
                "vendetta/tui.ts",
                include_str!("../integrations/vendetta/tui.ts"),
            ),
            file("vendetta.ts", include_str!("../integrations/opencode.ts")),
        ],
        next: "OpenCode 2 loads it; restart a terminal that still shows no state.",
    }
}

/// OpenCode's agents: launched and resumed, their questions and images answered.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
