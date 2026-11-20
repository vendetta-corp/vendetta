//! Aider, only observed: how its processes are told apart, and the hooks
//! its opt-in `vendetta-aider` launcher records.

use serde_json::Value;
use vendetta_harness::detect::{self, Entry};
use vendetta_protocol::{
    Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId, Runtime, Script, State,
    history::Activity,
};
use vendetta_provider::{HookStatus, ProviderPlugin, owned};

pub(crate) struct Aider;

impl ProviderPlugin for Aider {
    fn id(&self) -> Provider {
        Provider::Aider
    }
    fn declaration(&self) -> Declaration {
        let script = |basename: &str| Script {
            runtime: Runtime::Python,
            basename: basename.into(),
            suffix: None,
        };
        Declaration {
            id: ProviderId::new("aider").expect("valid id"),
            name: "Aider".into(),
            icon: HarnessIcon {
                glyph: "\u{f0ad}".into(), // nf-fa-wrench
                fallback: "Aider".into(),
                color: "#a6e3a1".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo/aider.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: Vec::new(),
            detect: Detect {
                names: owned(&["aider"]),
                scripts: vec![script("aider"), script("vendetta-aider")],
                python_modules: owned(&["aider"]),
                services: None,
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
        }
    }
    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        let (state, detail, activity) = match event {
            "SessionStart" => (State::Unknown, "Starting", Activity::Detected),
            "UserPromptSubmit" | "BeforeModel" | "PermissionResolved" => {
                (State::Running, "Working", Activity::Working)
            }
            "InputReady" if value["completed"].as_bool() == Some(true) => (
                State::Input,
                "Turn complete · ready for you",
                Activity::Completed,
            ),
            "InputReady" if value["completed"].as_bool() == Some(false) => {
                (State::Input, "Ready for a prompt", Activity::Started)
            }
            "PermissionRequest" => (State::Approval, "Permission needed", Activity::Approval),
            "SessionEnd" => (State::Unknown, "Session ended", Activity::Stopped),
            _ => (
                State::Unknown,
                "Unrecognized hook event",
                Activity::Detected,
            ),
        };
        Some(HookStatus::new(state, detail, activity))
    }
    /// Aider has no resumable conversation ID: its hooks name none, and the
    /// agent is its process alone.
    fn hook_session_id(&self, id: &str) -> bool {
        id.is_empty()
    }
    /// Only the opt-in launcher has the version-gated observer contract.
    fn records_hooks(&self, name: &str, command_line: &[u8]) -> bool {
        let Some(Runtime::Python) = Runtime::of(name) else {
            return false;
        };
        matches!(
            detect::entry(Runtime::Python, command_line),
            Some(Entry::Script(script))
                if std::path::Path::new(script).file_name().is_some_and(|name| name == "vendetta-aider")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_conforms() {
        use vendetta_provider::conformance::{Fixtures, run};
        run(
            &Aider,
            &Fixtures {
                agents: &[
                    ("aider", b"aider\0"),
                    ("python3", b"python3\0-m\0aider\0"),
                    (
                        "python3",
                        b"python3\0-B\0/home/me/.local/bin/vendetta-aider\0",
                    ),
                ],
                not_agents: &[
                    ("python3", b"python3\0-c\0aider\0"),
                    ("node", b"node\0/tmp/aider\0"),
                ],
                hook_events: &[
                    (
                        "UserPromptSubmit",
                        serde_json::json!({}),
                        Some(vendetta_protocol::State::Running),
                    ),
                    (
                        "PermissionRequest",
                        serde_json::json!({}),
                        Some(vendetta_protocol::State::Approval),
                    ),
                ],
            },
        );
    }
}
