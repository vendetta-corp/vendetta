//! The provider registry: each `Provider`'s implementation of the
//! `vendetta-provider` contract. Adding a provider is its crate and one line
//! in `plugin`. The adapters here delegate to this folder's modules until each
//! provider moves into its own crate.

use super::{claude, commands, detect, models, session_metadata};
use crate::agents::harnesses;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    io::BufRead,
    path::{Path, PathBuf},
};
use vendetta_protocol::Provider;
use vendetta_provider::{
    Command, Message, ParseContext, ProgressBlocks, ProviderPlugin, Reported, ResumeTarget,
    SessionLayout, TurnEvent, resume_from_file,
};

/// The implementation of `provider`.
pub(crate) fn plugin(provider: Provider) -> &'static dyn ProviderPlugin {
    match provider {
        Provider::Codex => &vendetta_provider_codex::Codex,
        Provider::Omp => &vendetta_provider_omp::Omp,
        Provider::Claude => &Claude,
        Provider::OpenCode => &vendetta_provider_opencode::OpenCode,
        Provider::Gemini => &Gemini,
        Provider::Aider => &Aider,
    }
}

fn identifies(provider: Provider, name: &str, command_line: &[u8]) -> bool {
    detect::process_provider(name, command_line) == Some(provider)
}

fn commands(
    provider: Provider,
    reported: Option<Vec<Reported>>,
    terminal: bool,
    cwd: &str,
) -> (bool, Vec<Command>) {
    let list = commands::list(commands::Agent {
        provider,
        reported,
        terminal,
        cwd,
    });
    (list.live, list.commands)
}

struct Claude;

impl ProviderPlugin for Claude {
    fn id(&self) -> Provider {
        Provider::Claude
    }
    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        claude::session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<SessionLayout> {
        Some(claude::session_layout(id))
    }
    fn valid_session_id(&self, id: &str) -> bool {
        claude::is_session_id(id)
    }
    fn accepts_session_path(&self, path: &Path, id: &str) -> bool {
        claude::accepts_session_path(path, id)
    }
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        claude::session_header(&mut reader, id)
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        ensure!(
            claude::is_session_id(target.session_id),
            "Invalid Claude session UUID"
        );
        let (_, cwd) = session_metadata(
            Path::new(target.session_file),
            Provider::Claude,
            target.session_id,
        )
        .context("The exact saved Claude conversation is unavailable")?;
        ensure!(
            cwd == target.cwd,
            "Saved Claude working directory does not match its transcript"
        );
        resume_from_file(self.id().as_str(), target.session_file)
    }
    fn efforts(&self) -> &'static [&'static str] {
        harnesses::efforts(Provider::Claude)
    }
    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--effort={effort}"))
    }
    fn models(&self, environment: &[String]) -> Vec<String> {
        models::folder(environment, "CLAUDE_CONFIG_DIR", ".claude")
            .map(|config| models::claude(&config))
            .unwrap_or_default()
    }
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
    fn commands(
        &self,
        reported: Option<Vec<Reported>>,
        terminal: bool,
        cwd: &str,
    ) -> (bool, Vec<Command>) {
        commands(self.id(), reported, terminal, cwd)
    }
    fn validate_record(&self, value: Option<&Value>, session_id: &str) -> Result<()> {
        claude::validate_record(
            value.context("Invalid Claude transcript record")?,
            session_id,
        )
    }
    fn record_id<'v>(&self, value: &'v Value) -> Option<&'v str> {
        value["uuid"].as_str()
    }
    fn final_uuid<'v>(&self, value: &'v Value) -> Option<&'v str> {
        claude::is_final(value)
            .then(|| value["uuid"].as_str())
            .flatten()
    }
    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["message"]["content"], "text")
    }
    fn is_user_input(&self, value: &Value) -> bool {
        claude::user(value)
    }
    fn is_transient_error(&self, value: &Value) -> bool {
        claude::transient_error(value)
    }
    fn is_continuation(&self, value: &Value) -> bool {
        claude::root(value) && value["type"] == "user" && claude::continuation(value)
    }
    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        claude::reminder_content(value)
    }
    fn is_final_record(&self, value: &Value) -> bool {
        claude::is_final(value)
    }
    fn turn_event(&self, value: &Value, _offset: u64) -> TurnEvent {
        claude::turn_event(value)
    }
    fn progress_blocks<'v>(&self, value: &'v Value) -> Option<ProgressBlocks<'v>> {
        claude::progress_blocks(value)
    }
    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        claude::calls(value)
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        claude::result_ids(value)
    }
    fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        claude::call_inputs(value)
    }
    fn steered_prompts(&self, value: &Value) -> Vec<String> {
        claude::steered(value)
    }
    fn is_tool_result(&self, value: &Value) -> bool {
        claude::tool_result(value)
    }
    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        claude::parse_final(value, context.text_end)
    }
    fn parse_tool_images(
        &self,
        value: &Value,
        context: &ParseContext<'_>,
    ) -> Result<Option<Message>> {
        claude::parse_tool_images(value, context.text_end)
    }
}

struct Gemini;

impl ProviderPlugin for Gemini {
    fn id(&self) -> Provider {
        Provider::Gemini
    }
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
}

struct Aider;

impl ProviderPlugin for Aider {
    fn id(&self) -> Provider {
        Provider::Aider
    }
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::providers::{resume_arguments, sessions::tests::exited_entry};
    use vendetta_protocol::rpc::launch::Choice;

    #[test]
    fn each_provider_registers_under_its_own_id() {
        for provider in Provider::ALL {
            assert_eq!(plugin(provider).id(), provider);
        }
    }

    #[test]
    fn launch_arguments_match_the_harness_rules() {
        for provider in vendetta_protocol::LAUNCHABLE {
            let plugin = plugin(provider);
            assert_eq!(plugin.efforts(), harnesses::efforts(provider));
            for effort in plugin.efforts().iter().copied().map(Some).chain([None]) {
                let choice = Choice {
                    model: Some("model-1".into()),
                    effort: effort.map(str::to_owned),
                };
                assert_eq!(
                    plugin.launch_arguments(Some("model-1"), effort).unwrap(),
                    harnesses::arguments(provider, &choice).unwrap()
                );
            }
            assert!(plugin.launch_arguments(Some("-x"), None).is_err());
            assert!(plugin.launch_arguments(None, Some("bogus")).is_err());
        }
        assert!(
            plugin(Provider::Gemini)
                .launch_arguments(None, None)
                .is_err()
        );
    }

    #[test]
    fn resume_arguments_match_the_core_dispatch() {
        let dir = crate::test_support::tempdir().unwrap();
        let session = dir.path().join("omp session.jsonl");
        std::fs::write(&session, b"").unwrap();
        for (provider, file) in [
            ("codex", String::new()),
            ("opencode", String::new()),
            ("omp", String::new()),
            ("omp", session.to_string_lossy().into_owned()),
        ] {
            let mut entry = exited_entry(dir.path());
            entry.provider = provider.into();
            entry.session_file = file;
            let target = ResumeTarget {
                session_id: &entry.session_id,
                session_file: &entry.session_file,
                cwd: &entry.cwd,
            };
            assert_eq!(
                plugin(Provider::parse(provider).unwrap())
                    .resume_arguments(&target)
                    .unwrap(),
                resume_arguments(&entry).unwrap(),
                "{provider}"
            );
        }
    }

    #[test]
    fn detection_matches_process_names() {
        assert!(plugin(Provider::Claude).identifies("claude", b"claude\0"));
        assert!(!plugin(Provider::Codex).identifies("claude", b"claude\0"));
        assert!(!plugin(Provider::Omp).identifies("omp", b"omp\0browser-relay\0"));
    }
}
