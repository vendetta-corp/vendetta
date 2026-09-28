//! Process-local overrides for managed native launches, never running agents.
use anyhow::{Result, bail};
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Harness {
    pub yolo: bool,
}

impl Default for Harness {
    fn default() -> Self {
        Self { yolo: true }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub codex: Harness,
    pub omp: Harness,
    pub claude: Harness,
    pub opencode: Harness,
}

/// Borrowed static argv and env assignments; false leaves native settings intact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy {
    pub arguments: &'static [&'static str],
    pub environment: &'static [&'static str],
}

impl Settings {
    pub(crate) fn policy(&self, provider: &str) -> Result<LaunchPolicy> {
        let (harness, arguments, environment): (
            _,
            &'static [&'static str],
            &'static [&'static str],
        ) = match provider {
            "codex" => (
                &self.codex,
                &["--dangerously-bypass-approvals-and-sandbox"],
                &[],
            ),
            "omp" => (&self.omp, &["--approval-mode=yolo"], &[]),
            "claude" => (&self.claude, &["--dangerously-skip-permissions"], &[]),
            // OPENCODE_PERMISSION is JSON, including the string's quotes.
            "opencode" => (&self.opencode, &[], &["OPENCODE_PERMISSION=\"allow\""]),
            _ => bail!("Unsupported launch provider: {provider}"),
        };
        Ok(if harness.yolo {
            LaunchPolicy {
                arguments,
                environment,
            }
        } else {
            LaunchPolicy {
                arguments: &[],
                environment: &[],
            }
        })
    }
}

impl LaunchPolicy {
    /// Preserve literal argv and an optional immutable profile snapshot marker.
    pub(crate) fn append_command<'a>(
        self,
        command: &mut Vec<&'a str>,
        executable: &'a str,
        profile_environment: Option<&'a str>,
    ) {
        if !self.environment.is_empty() || profile_environment.is_some() {
            command.push("env");
            command.extend_from_slice(self.environment);
            command.extend(profile_environment);
        }
        command.push(executable);
        command.extend_from_slice(self.arguments);
    }
}

static CONFIGURATION: OnceLock<Settings> = OnceLock::new();

/// Configure once from the selected config before starting workers or controls.
pub(crate) fn configure(settings: &Settings) -> Result<()> {
    CONFIGURATION
        .set(*settings)
        .map_err(|_| anyhow::anyhow!("Harness configuration was already initialized"))
}

pub(crate) fn policy(provider: &str) -> Result<LaunchPolicy> {
    match CONFIGURATION.get() {
        Some(settings) => settings.policy(provider),
        None => Settings::default().policy(provider),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_provider_fails_instead_of_getting_an_empty_policy() {
        for provider in ["", "unknown", "gemini", "aider", "OMP"] {
            assert!(Settings::default().policy(provider).is_err(), "{provider}");
        }
    }
}
