//! Gemini CLI, only observed: how its processes are told apart, and the
//! observer hooks `install` merges into its settings.

use serde_json::{Value, json};
use vendetta_protocol::{
    Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId, Runtime, Script, State,
    history::Activity,
};
use vendetta_provider::{HookSettings, HookStatus, ProviderPlugin, owned};

const EVENTS: &[&str] = &[
    "SessionStart",
    "BeforeAgent",
    "BeforeTool",
    "AfterTool",
    "Notification",
    "AfterAgent",
    "SessionEnd",
];

pub struct Gemini;

impl ProviderPlugin for Gemini {
    fn id(&self) -> Provider {
        Provider::Gemini
    }
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ProviderId::new("gemini").expect("valid id"),
            name: "Gemini".into(),
            icon: HarnessIcon {
                glyph: "\u{f005}".into(), // nf-fa-star
                fallback: "Gemini".into(),
                color: "#89b4fa".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: Vec::new(),
            detect: Detect {
                names: owned(&["gemini"]),
                scripts: vec![
                    Script {
                        runtime: Runtime::Node,
                        basename: "gemini".into(),
                        suffix: None,
                    },
                    Script {
                        runtime: Runtime::Node,
                        basename: "index.js".into(),
                        suffix: Some("/@google/gemini-cli/dist/index.js".into()),
                    },
                ],
                ..Detect::default()
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "hook".into(),
            open_transcript_prefix: None,
            pane_title: Default::default(),
        }
    }
    fn hook_settings(&self) -> Option<HookSettings> {
        Some(HookSettings {
            variable: None,
            folder: ".gemini",
            file: "settings.json",
            events: EVENTS,
            arguments: "hook >/dev/null 2>&1 || true",
            handler: |command| json!({"name": "vendetta", "type": "command", "command": command, "timeout": 3000}),
            next: "Restart Gemini CLI or review /hooks to load the observer hooks. Disabled hooks and untrusted workspaces may prevent them from running; enable/trust settings were not changed.",
        })
    }
    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        let (state, detail, activity) = match event {
            "SessionStart" => (State::Idle, "Ready for a prompt", Activity::Started),
            "BeforeAgent" => (State::Running, "Working", Activity::Working),
            "BeforeTool" => (State::Running, "Using a tool", Activity::Working),
            "AfterTool" => (State::Running, "Tool complete", Activity::Working),
            "Notification" if value["notification_type"] == "ToolPermission" => {
                if value["details"]["type"] == "ask_user" {
                    (State::Input, "Question needs an answer", Activity::Input)
                } else {
                    (State::Approval, "Permission needed", Activity::Approval)
                }
            }
            "AfterAgent" => (
                State::Input,
                "Turn complete · ready for you",
                Activity::Completed,
            ),
            "SessionEnd" => (State::Idle, "Session ended", Activity::Stopped),
            // Unknown or malformed notifications must revoke stale writable state.
            _ => (
                State::Unknown,
                "Unrecognized hook event",
                Activity::Detected,
            ),
        };
        Some(HookStatus::new(state, detail, activity))
    }
}

#[cfg(test)]
mod tests;
