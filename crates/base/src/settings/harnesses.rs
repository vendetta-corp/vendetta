//! `[harnesses]`: how this host launches each harness, as configured; what a
//! launch then asks its harness for is `agents::harnesses`'.

use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeMap;
use vendetta_harness::valid_model;

#[derive(Clone, Debug, PartialEq)]
pub struct Harness {
    /// The program its agents run, then its leading arguments; unset, the
    /// harness's id on `PATH`.
    pub command: Option<Vec<String>>,
    pub args: Vec<String>,
    // Precompute assignments at configuration time, not on every launch.
    pub environment: Vec<String>,
    /// Models offered when creating an agent, when configured; else what the
    /// provider's own picker offers. Any other may be typed.
    pub models: Option<Vec<String>>,
    /// Start without approval prompts: a sandbox's agents, unless its
    /// config names the arguments or environment itself.
    pub unattended: bool,
    /// Where its agents take each provider's login, when not where the
    /// host's agents take Claude's (`crate::logins`).
    pub logins: crate::logins::Logins,
    /// The login a new agent starts on when the create names none; unset,
    /// the first its harness runs on.
    pub login: Option<vendetta_protocol::LoginProvider>,
    /// Start new agents of this harness headless (without a terminal) by
    /// default when no placement is named.
    pub headless: bool,
}

/// One harness, by id: the program, arguments, environment, models, and
/// logins this host launches it with.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Overrides {
    /// The argv that starts the harness, in place of its own.
    pub command: Option<Vec<String>>,
    /// Launch arguments, after the harness's own ([Launch arguments](agents.md#launch-arguments)).
    pub args: Option<Vec<String>>,
    /// Environment for the launched process only.
    pub env: Option<BTreeMap<String, String>>,
    /// Models the pickers offer; any other may be typed.
    pub models: Option<Vec<String>>,
    /// Where its agents take each provider's login: `own` or `coordinator`,
    /// by provider (`claude`, `codex`, `google`); one left out follows the
    /// host's Claude login.
    pub logins: Option<BTreeMap<String, String>>,
    /// The login a new agent starts on when its create names none (`claude`,
    /// `codex`, `google`, `native`); its source is `logins`'. Unset: the
    /// first its harness runs on.
    pub login: Option<String>,
    /// Start new agents of this harness headless (without a terminal) by
    /// default when no placement is named; refused on harnesses that cannot
    /// run headless.
    pub headless: Option<bool>,
    /// Gone: team defaults are a workflow's `[team]`; refused, naming that.
    #[schemars(skip)]
    pub team: Option<toml::Value>,
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Configuration {
    /// The harness preselected for new agents; the first that launches without.
    pub default: Option<String>,
    /// Prompt an agent whose turn ended on its usage limit to continue a minute after
    /// the limit resets, once, if it still waits there.
    pub resume_after_limit: bool,
    /// Restart an agent idle for 10 minutes on an older build of its harness on the
    /// one installed now, resuming its conversation.
    pub restart_stale_when_idle: bool,
    /// `[harnesses.PROVIDER]`, one per launchable provider.
    #[serde(flatten)]
    pub providers: BTreeMap<String, Overrides>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `[harnesses] default`: the provider preselected for new launches when
    /// none is chosen; unset, the first launchable one.
    pub default: Option<vendetta_protocol::ProviderId>,
    /// Each configured `[harnesses.ID]`; any other harness launches as its
    /// default does.
    pub harnesses: BTreeMap<vendetta_protocol::ProviderId, Harness>,
    /// A sandbox's worker: harnesses start without approval prompts.
    pub sandbox: bool,
    /// `[harnesses] resume_after_limit`: an agent whose turn ended on its
    /// usage limit is prompted to continue once the limit resets.
    pub resume_after_limit: bool,
    /// `[harnesses] restart_stale_when_idle`: an agent long idle on an older
    /// build of its harness is restarted onto the one a launch starts now.
    pub restart_stale_when_idle: bool,
}

impl Default for Settings {
    /// A sandbox's worker keeps YOLO; the host's asks for approval.
    fn default() -> Self {
        Self::defaults(super::sandboxes::inside())
    }
}

impl Settings {
    /// The host's agents use each harness's own approvals and sandbox.
    /// A sandbox's run without prompts: the container is their boundary.
    pub fn defaults(sandbox: bool) -> Self {
        Self {
            default: None,
            harnesses: BTreeMap::new(),
            sandbox,
            resume_after_limit: false,
            restart_stale_when_idle: false,
        }
    }

    /// Each harness `[harnesses]` names: in `default`, or a table of its own.
    pub fn named(&self) -> impl Iterator<Item = &vendetta_protocol::ProviderId> + '_ {
        self.default.iter().chain(self.harnesses.keys())
    }

    /// What a harness launches with before its `[harnesses.ID]`.
    pub fn default_harness(&self) -> Harness {
        Harness {
            command: None,
            args: Vec::new(),
            environment: Vec::new(),
            models: None,
            unattended: self.sandbox,
            logins: crate::logins::Logins::new(),
            login: None,
            headless: false,
        }
    }

    /// The program `provider`'s configured command runs, when it has one.
    pub fn configured_program(&self, provider: &str) -> Option<&str> {
        let harness = self.harnesses.get(provider)?;
        harness.command.as_ref()?.first().map(String::as_str)
    }

    /// The command each configured harness runs through, by id.
    pub fn commands(&self) -> BTreeMap<String, Vec<String>> {
        self.harnesses
            .iter()
            .filter_map(|(id, harness)| Some((id.to_string(), harness.command.clone()?)))
            .collect()
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let configuration = Configuration::deserialize(deserializer)?;
        let mut settings = Self::default();
        let provider = |name: &str| {
            // A harness a plugin serves is configured before it declares
            // itself; `validate` checks each once the worker knows them.
            vendetta_protocol::ProviderId::new(name)
                .map_err(|_| D::Error::custom(format!("unknown harness {name:?} in [harnesses]")))
        };
        if let Some(default) = configuration.default {
            settings.default = Some(provider(&default)?);
        }
        settings.resume_after_limit = configuration.resume_after_limit;
        settings.restart_stale_when_idle = configuration.restart_stale_when_idle;
        for (name, overrides) in configuration.providers {
            let provider = provider(&name)?;
            let mut harness = settings.default_harness();
            if let Some(command) = overrides.command {
                let program = command.first().map(String::as_str).unwrap_or_default();
                if program.is_empty() || command.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.command must be argv: a program, then its arguments, without NUL"
                    )));
                }
                if program.contains('/') && !program.starts_with('/') {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.command: its program is a name on PATH or an absolute path, not {program:?}"
                    )));
                }
                harness.command = Some(command);
            }
            if let Some(args) = overrides.args {
                if args.iter().any(|arg| arg.contains('\0')) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.args must not contain NUL"
                    )));
                }
                harness.args = args;
                harness.unattended = false;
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
                harness.unattended = false;
            }
            if let Some(models) = overrides.models {
                if let Some(model) = models.iter().find(|model| !valid_model(model)) {
                    return Err(D::Error::custom(format!(
                        "harnesses.{provider}.models: invalid model {model:?}"
                    )));
                }
                harness.models = Some(models);
            }
            if let Some(logins) = overrides.logins {
                harness.logins = crate::logins::parse(&logins).map_err(|error| {
                    D::Error::custom(format!("harnesses.{provider}.logins: {error}"))
                })?;
            }
            if let Some(login) = overrides.login {
                harness.login = Some(vendetta_protocol::LoginProvider::parse(&login).ok_or_else(
                    || {
                        D::Error::custom(format!(
                            "harnesses.{provider}.login: {login:?} is no login: claude, codex, google, or native"
                        ))
                    },
                )?);
            }
            if let Some(headless) = overrides.headless {
                harness.headless = headless;
            }
            if overrides.team.is_some() {
                return Err(D::Error::custom(format!(
                    "harnesses.{provider}.team moved: set it as [workflows.default.team] \
                     {provider} = {{ model = \"…\", effort = \"…\" }}"
                )));
            }
            settings.harnesses.insert(provider, harness);
        }
        Ok(settings)
    }
}

/// `settings`' harnesses checked against what the worker knows: each it
/// names launches, or is the id of an enabled harness plugin `plugins`
/// (each named `harness-ID`) whose declaration has not arrived yet. One of
/// `off`, the harness plugins turned off, keeps its table but is no default. A
/// manager's team choice is checked once its harness is known.
pub fn validate(settings: &Settings, plugins: &[String], off: &[String]) -> anyhow::Result<()> {
    let serves = |plugins: &[String], id: &str| {
        plugins
            .iter()
            .any(|plugin| plugin.strip_prefix("harness-") == Some(id))
    };
    if let Some(default) = &settings.default {
        anyhow::ensure!(
            !serves(off, default.as_str()),
            "harnesses.default is {default}, whose plugin harness-{default} is off: choose another default, or turn it on"
        );
    }
    for provider in settings.named() {
        match crate::harnesses::get(provider.as_str()) {
            Some(harness) => anyhow::ensure!(
                harness.capabilities.launchable,
                "harnesses: {provider} is not launched by Vendetta; harnesses take default and one of {}",
                ids(plugins)
            ),
            None => anyhow::ensure!(
                serves(plugins, provider.as_str()) || serves(off, provider.as_str()),
                "unknown harness {provider}: harnesses take default and one of {}",
                ids(plugins)
            ),
        }
    }
    // A login of a provider the harness does not use, once it is known.
    for (provider, harness) in &settings.harnesses {
        if let Some(known) = crate::harnesses::get(provider.as_str()) {
            crate::logins::check_uses(
                provider.as_str(),
                &known.declaration.logins,
                &harness.logins,
            )
            .map_err(|error| anyhow::anyhow!("harnesses.{provider}.logins: {error}"))?;
            if let Some(login) = harness.login {
                anyhow::ensure!(
                    known.declaration.logins.contains(&login),
                    "harnesses.{provider}.login: {provider} runs on no {} login{}",
                    login.name(),
                    crate::logins::used(&known.declaration.logins)
                );
            }
            if harness.headless {
                anyhow::ensure!(
                    known.capabilities.headless,
                    "harnesses.{provider}.headless: {provider} agents can't run without a terminal"
                );
            }
        }
    }
    Ok(())
}

/// The ids a config may name, as a list for the owner: the launchable harnesses', and
/// those of the harness plugins `plugins` that have declared nothing yet.
pub(crate) fn ids(plugins: &[String]) -> String {
    let mut ids: std::collections::BTreeSet<&str> = crate::harnesses::launchable()
        .map(|harness| harness.id().as_str())
        .collect();
    ids.extend(
        plugins
            .iter()
            .filter_map(|plugin| plugin.strip_prefix("harness-"))
            .filter(|id| crate::harnesses::get(id).is_none()),
    );
    ids.into_iter().collect::<Vec<_>>().join(", ")
}

/// The launchable harnesses' ids, as a list for the owner.
pub fn launchable_ids() -> String {
    crate::harnesses::launchable()
        .map(|harness| harness.id().as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_default_parses_and_refuses_unsupported_harnesses() {
        let settings: Settings = toml::from_str("[claude]\nheadless = true\n").unwrap();
        assert!(settings.harnesses["claude"].headless);
        assert!(!settings.default_harness().headless);

        // Register a non-headless launchable harness and a headless launchable harness.
        struct Stub {
            id: &'static str,
            headless: bool,
        }
        impl vendetta_harness::Plugin for Stub {
            fn id(&self) -> &'static str {
                self.id
            }
            fn declaration(&self) -> vendetta_protocol::Declaration {
                let mut capabilities = vec![vendetta_protocol::Capability::Launch];
                if self.headless {
                    capabilities.push(vendetta_protocol::Capability::Headless);
                }
                let mut decl: vendetta_protocol::Declaration =
                    serde_json::from_value(serde_json::json!({
                        "id": self.id,
                        "name": self.id,
                        "icon": {"glyph": "x", "fallback": "x", "color": "#000000"},
                        "capabilities": [],
                        "detect": {},
                    }))
                    .unwrap();
                decl.capabilities = capabilities;
                decl
            }
        }
        static OK: Stub = Stub {
            id: "stub-headless",
            headless: true,
        };
        static NO: Stub = Stub {
            id: "stub-regular",
            headless: false,
        };
        crate::harnesses::serve_in_process(vec![&OK, &NO]);

        let allowed: Settings = toml::from_str("[stub-headless]\nheadless = true\n").unwrap();
        validate(&allowed, &[], &[]).unwrap();

        let refused: Settings = toml::from_str("[stub-regular]\nheadless = true\n").unwrap();
        let error = validate(&refused, &[], &[]).unwrap_err().to_string();
        assert!(
            error.contains("harnesses.stub-regular.headless"),
            "expected key in error: {error}"
        );
        assert!(
            error.contains("can't run without a terminal"),
            "expected reason in error: {error}"
        );
    }
}
