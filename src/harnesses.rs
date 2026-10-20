//! Process-local overrides for managed native launches, never running agents.
use anyhow::{Result, bail};
use muxscope_protocol::Provider;
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeMap;
use std::sync::{LazyLock, OnceLock};

use crate::providers::LAUNCHABLE;

#[derive(Clone, Debug)]
pub(crate) struct Harness {
    args: Vec<String>,
    // Precompute assignments at configuration time, not on every launch.
    environment: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Overrides {
    args: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Configuration {
    default: Option<String>,
    codex: Overrides,
    omp: Overrides,
    claude: Overrides,
    opencode: Overrides,
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    /// Provider preselected for new launches when none is explicitly chosen.
    pub default: Provider,
    pub codex: Harness,
    pub omp: Harness,
    pub claude: Harness,
    pub opencode: Harness,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default: Provider::Claude,
            codex: Harness {
                args: vec!["--dangerously-bypass-approvals-and-sandbox".into()],
                environment: vec![],
            },
            omp: Harness {
                args: vec!["--approval-mode=yolo".into()],
                environment: vec![],
            },
            claude: Harness {
                args: vec!["--dangerously-skip-permissions".into()],
                environment: vec![],
            },
            opencode: Harness {
                args: vec![],
                // OPENCODE_PERMISSION is JSON, including the string's quotes.
                environment: vec!["OPENCODE_PERMISSION=\"allow\"".into()],
            },
        }
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let configuration = Configuration::deserialize(deserializer)?;
        let mut settings = Self::default();
        if let Some(default) = configuration.default {
            settings.default = LAUNCHABLE
                .into_iter()
                .find(|provider| *provider == default.as_str())
                .ok_or_else(|| {
                    D::Error::custom(format!(
                        "harnesses.default must be one of {}",
                        LAUNCHABLE.map(Provider::as_str).join(", ")
                    ))
                })?;
        }
        for (provider, harness, overrides) in [
            (Provider::Codex, &mut settings.codex, configuration.codex),
            (Provider::Omp, &mut settings.omp, configuration.omp),
            (Provider::Claude, &mut settings.claude, configuration.claude),
            (
                Provider::OpenCode,
                &mut settings.opencode,
                configuration.opencode,
            ),
        ] {
            if let Some(args) = overrides.args {
                if args.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.args must not contain NUL"
                    )));
                }
                harness.args = args;
            }
            if let Some(env) = overrides.env {
                let mut assignments = Vec::with_capacity(env.len());
                for (name, value) in env {
                    if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                        return Err(D::Error::custom(format!(
                            "harnesses.{provider}.env requires nonempty keys without '=' or NUL, and values without NUL"
                        )));
                    }
                    assignments.push(format!("{name}={value}"));
                }
                harness.environment = assignments;
            }
        }
        Ok(settings)
    }
}

/// Borrow configuration-owned literal argv and precomputed environment assignments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPolicy<'a> {
    pub arguments: &'a [String],
    pub environment: &'a [String],
}

impl Settings {
    pub(crate) fn policy(&self, provider: Provider) -> Result<LaunchPolicy<'_>> {
        let harness = match provider {
            Provider::Codex => &self.codex,
            Provider::Omp => &self.omp,
            Provider::Claude => &self.claude,
            Provider::OpenCode => &self.opencode,
            _ => bail!("Unsupported launch provider: {provider}"),
        };
        Ok(LaunchPolicy {
            arguments: &harness.args,
            environment: &harness.environment,
        })
    }
}

impl<'a> LaunchPolicy<'a> {
    /// Native flags precede managed profile/resume arguments, without interpretation.
    /// The generated profile marker goes last so configuration cannot override it.
    pub(crate) fn append_command<'command>(
        self,
        command: &mut Vec<&'command str>,
        executable: &'command str,
        profile_environment: Option<&'command str>,
    ) where
        'a: 'command,
    {
        if !self.environment.is_empty() || profile_environment.is_some() {
            command.extend(["env", "--"]);
            command.extend(self.environment.iter().map(String::as_str));
            command.extend(profile_environment);
        }
        command.push(executable);
        command.extend(self.arguments.iter().map(String::as_str));
    }
}

static CONFIGURATION: OnceLock<Settings> = OnceLock::new();
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Configure once from the selected config before starting workers or controls.
pub(crate) fn configure(settings: &Settings) -> Result<()> {
    CONFIGURATION
        .set(settings.clone())
        .map_err(|_| anyhow::anyhow!("Harness configuration was already initialized"))
}

pub(crate) fn default_provider() -> Provider {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).default
}

pub(crate) fn policy(provider: Provider) -> Result<LaunchPolicy<'static>> {
    CONFIGURATION.get().unwrap_or(&DEFAULTS).policy(provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_provider_fails_instead_of_getting_an_empty_policy() {
        for provider in [Provider::Gemini, Provider::Aider] {
            assert!(Settings::default().policy(provider).is_err(), "{provider}");
        }
    }
}
