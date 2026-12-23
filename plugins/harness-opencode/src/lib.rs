//! OpenCode, 1 and 2, as a Vendetta harness: launched and resumed by session
//! ID, its questions and images answered through the plugin `install` puts in
//! its config folder; it keeps no transcripts, and titles are read from its
//! database. OpenCode 2's terminals share a background server that runs their
//! conversations; each records the one it shows itself.

use anyhow::Result;
use std::path::{Path, PathBuf};
use vendetta_harness::{
    Extension, ExtensionFile, Plugin, ResumeTarget, Unattended, wire::Arguments,
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, ProviderId, Services, SharedServer,
};

mod flags;
mod titles;
mod tools;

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
            ],
            detect: Detect {
                names: vendetta_harness::owned(&["opencode"]),
                // OpenCode 2's own servers: the background one, and a
                // `--standalone` terminal's. A server the owner runs
                // (`opencode serve`) is an agent, as OpenCode 1's plugin
                // reports from it.
                services: Some(Services {
                    commands: vendetta_harness::owned(&["serve"]),
                    flags: vendetta_harness::owned(&["--service", "--stdio"]),
                    ..Services::default()
                }),
                shared_server: Some(SharedServer {
                    session_variable: "OPENCODE_SESSION_ID".into(),
                    recorded: true,
                }),
                ..Detect::default()
            },
            efforts: Vec::new(),
            short_flags: [("--model".into(), "-m".into())].into(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "plugin".into(),
            logins: vec![vendetta_protocol::LoginProvider::Native],
            open_transcript_prefix: None,
            pane_title: vendetta_protocol::PaneTitle {
                steps: vec![vendetta_protocol::TitleStep::Prefix {
                    any: vendetta_harness::owned(&["OC | "]),
                }],
                ..Default::default()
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
    fn unattended(&self, program: &[String]) -> Unattended {
        // OpenCode 2 reads only `--auto`, and an older OpenCode 1 (1.17) only
        // the variable, which is JSON, including the string's quotes.
        Unattended {
            arguments: if flags::offers_auto(program) {
                &["--auto"]
            } else {
                &[]
            },
            environment: &["OPENCODE_PERMISSION=\"allow\""],
        }
    }
    fn given_arguments(
        &self,
        program: &[String],
        given: &[String],
        repeats: bool,
    ) -> Result<Arguments> {
        flags::given(program, given, repeats)
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--session", target.session_id])
    }

    /// The plugin in OpenCode's config folder, beside the files it loads.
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

    fn tools_reload(
        &self,
        request: &vendetta_harness::wire::ReloadRequest,
    ) -> Result<vendetta_harness::wire::Reloaded> {
        tools::reload(request)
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

/// The plugin in plugins folder `dir`: `vendetta.ts`, which OpenCode 1 loads
/// in its terminal and 2 in its background server, and `vendetta/tui.ts`,
/// which only 2 loads, in its terminal; what they load comes first.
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
                ".vendetta/opencode.ts",
                include_str!("../integrations/.vendetta/opencode.ts"),
            ),
            file(
                ".vendetta/opencode-server.ts",
                include_str!("../integrations/.vendetta/opencode-server.ts"),
            ),
            file(
                "vendetta/tui.ts",
                include_str!("../integrations/vendetta/tui.ts"),
            ),
            file("vendetta.ts", include_str!("../integrations/opencode.ts")),
        ],
        next: "Restart OpenCode 1 to load the integration; OpenCode 2 loads it by itself.",
    }
}

/// OpenCode's agents: launched and resumed, their questions and images answered.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
