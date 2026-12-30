//! `[[placement]]`: which harness, with which logins, may start on which
//! place (docs/configuration.md, "Placement"). The coordinator's rules while
//! this worker is joined to one, else its own; `crate::placement` reads them.

use crate::logins::Login;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vendetta_protocol::LoginProvider;

/// The most rules one config holds.
pub const MAX_RULES: usize = 256;
/// The longest `reason`.
pub const MAX_REASON: usize = 300;

/// One `[[placement]]` rule: exactly one of `deny` and `allow`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The harnesses it denies: an id, a list of ids, or `"*"` for all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<Harnesses>,
    /// The harnesses it allows, as an exception to an earlier `deny`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<Harnesses>,
    /// The places it applies to, every key given matching; absent: every place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    /// The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start
    /// taking that source; a harness using none of them never matches.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub login: BTreeMap<LoginProvider, Login>,
    /// What a refused start says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Harness ids, as written: one or a list; `"*"` is every harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Harnesses {
    One(String),
    Many(Vec<String>),
}

impl Harnesses {
    pub fn ids(&self) -> &[String] {
        match self {
            Self::One(id) => std::slice::from_ref(id),
            Self::Many(ids) => ids,
        }
    }

    pub fn names(&self, harness: &str) -> bool {
        self.ids().iter().any(|id| id == "*" || id == harness)
    }
}

/// Which places a rule applies to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct On {
    /// A worker's name: its host and its sandboxes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The place's own OS (a sandbox is `linux`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    /// One of the place's tags (`[worker] tags`, a sandbox's `[hosts.NAME] tags`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// A host or a sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Linux,
    Macos,
}

impl Os {
    pub fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "linux" => Some(Self::Linux),
            "macos" => Some(Self::Macos),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Host,
    Sandbox,
}

impl Rule {
    /// The harnesses it names, and whether it denies them.
    pub fn harnesses(&self) -> (&Harnesses, bool) {
        match (&self.deny, &self.allow) {
            (Some(deny), _) => (deny, true),
            (None, Some(allow)) => (allow, false),
            // `validate` refuses a rule with neither.
            (None, None) => (&EVERY, false),
        }
    }
}

/// Why no agent starts on the coordinator's computer while `[coordinator] agents` is off.
pub const NO_AGENTS: &str = "it is the coordinator's computer, which runs no agents unless \
                             coordinator.toml has `[coordinator] agents = true`";

/// The coordinator's own rule while `[coordinator] agents` is off: no agent on its
/// computer's worker `name`, nor in that worker's sandboxes.
pub fn no_agents_on(name: &str) -> Rule {
    Rule {
        deny: Some(Harnesses::One("*".into())),
        on: Some(On {
            worker: Some(name.to_owned()),
            ..On::default()
        }),
        reason: Some(NO_AGENTS.into()),
        ..Rule::default()
    }
}

static EVERY: Harnesses = Harnesses::Many(Vec::new());

/// `rules` checked: each with exactly one of `deny`/`allow`, each harness `"*"` or one
/// this host knows, itself or by its plugin in `plugins`, and its names plain.
pub fn validate(rules: &[Rule], plugins: &[String]) -> Result<()> {
    check(rules, Some(plugins))
}

fn check(rules: &[Rule], plugins: Option<&[String]>) -> Result<()> {
    ensure!(
        rules.len() <= MAX_RULES,
        "placement holds at most {MAX_RULES} rules"
    );
    for (index, rule) in rules.iter().enumerate() {
        let at = format!("placement[{index}]");
        let harnesses = match (&rule.deny, &rule.allow) {
            (Some(_), Some(_)) => bail!("{at} has both deny and allow; give one"),
            (None, None) => bail!("{at} has neither deny nor allow; give one"),
            (Some(harnesses), None) | (None, Some(harnesses)) => harnesses,
        };
        ensure!(
            !harnesses.ids().is_empty(),
            "{at} names no harness: give an id, a list of ids, or \"*\""
        );
        for id in harnesses.ids() {
            let Some(plugins) = plugins else { continue };
            ensure!(
                id == "*" || known(id, plugins),
                "{at} names unknown harness {id:?}; it takes \"*\" or one of {}",
                crate::settings::harnesses::ids(plugins)
            );
        }
        if let Some(on) = &rule.on {
            for (key, value) in [("worker", &on.worker), ("tag", &on.tag)] {
                if let Some(value) = value {
                    ensure!(
                        plain(value),
                        "{at}'s on.{key} is 1 to 64 letters, digits, '.', '_', or '-'"
                    );
                }
            }
        }
        if let Some(reason) = &rule.reason {
            ensure!(
                !reason.trim().is_empty()
                    && reason.chars().count() <= MAX_REASON
                    && !reason.chars().any(char::is_control),
                "{at}'s reason is one line of 1 to {MAX_REASON} characters"
            );
        }
    }
    Ok(())
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// A harness this host knows: one in the registry, or an enabled harness
/// plugin's (`harness-ID`) before it declares itself.
fn known(id: &str, plugins: &[String]) -> bool {
    crate::harnesses::get(id).is_some()
        || plugins
            .iter()
            .any(|plugin| plugin.strip_prefix("harness-") == Some(id))
}

/// The coordinator's rules, checked for shape only: they reach workers that
/// know other harnesses, where an id unknown there simply never matches.
pub fn shape(rules: &[Rule]) -> Result<()> {
    check(rules, None)
}

/// What a joined worker says of rules in its own config, which it ignores:
/// none while it has none or works alone.
pub fn ignored(rules: &[Rule], joined: bool) -> Option<&'static str> {
    (joined && !rules.is_empty()).then_some(
        "[[placement]] in this worker's config is ignored: it is joined to a coordinator, \
         whose coordinator.toml rules apply",
    )
}

/// The rules the config file at `path` names itself, its shared layer
/// aside: those a joined worker ignores.
pub fn own_rules(path: &std::path::Path) -> Vec<Rule> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|mut table| table.remove("placement")?.try_into().ok())
        .unwrap_or_default()
}

vendetta_instance::instance_local! {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
}

/// Logs [`ignored`] once per worker; `joined` as its config says
/// (`[coordinator]`, `vendetta_protocol::config::joined`).
pub fn warn_ignored(rules: &[Rule], joined: bool) {
    if let Some(warning) = ignored(rules, joined)
        && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        eprintln!("{warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        placement: Vec<Rule>,
    }

    fn parse(text: &str) -> Result<Vec<Rule>> {
        let file: File = toml::from_str(text)?;
        let plugins = ["harness-claude", "harness-omp", "harness-codex"].map(str::to_owned);
        validate(&file.placement, &plugins)?;
        Ok(file.placement)
    }

    #[test]
    fn rules_read_as_written() {
        let rules = parse(
            r#"
            [[placement]]
            deny = "claude"
            on = { os = "macos" }
            reason = "Claude stays off the Mac"

            [[placement]]
            allow = ["claude", "omp"]
            on = { worker = "studio", kind = "host" }

            [[placement]]
            deny = "*"
            login = { claude = "own" }
            on = { tag = "shared" }
            "#,
        )
        .unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(
            rules[0].harnesses(),
            (&Harnesses::One("claude".into()), true)
        );
        assert_eq!(rules[0].on.as_ref().unwrap().os, Some(Os::Macos));
        assert!(!rules[1].harnesses().1);
        assert_eq!(rules[1].on.as_ref().unwrap().kind, Some(Kind::Host));
        assert_eq!(rules[2].login[&LoginProvider::Claude], Login::Own);
        assert!(rules[2].harnesses().0.names("anything"));
    }

    #[test]
    fn mistakes_are_config_errors() {
        for (text, says) in [
            ("[[placement]]\non = { os = \"macos\" }", "neither"),
            ("[[placement]]\ndeny = \"claude\"\nallow = \"omp\"", "both"),
            (
                "[[placement]]\ndeny = \"emacs\"",
                "unknown harness \"emacs\"; it takes \"*\" or one of claude, codex, omp",
            ),
            ("[[placement]]\ndeny = []", "names no harness"),
            (
                "[[placement]]\ndeny = \"claude\"\non = { os = \"windows\" }",
                "variant",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\non = { place = \"x\" }",
                "unknown field",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\non = { kind = \"vm\" }",
                "variant",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\nlogin = { openai = \"own\" }",
                "variant",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\nlogin = { claude = \"theirs\" }",
                "variant",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\nwhy = \"x\"",
                "unknown field",
            ),
            ("[[placement]]\ndeny = \"claude\"\nreason = \"\"", "reason"),
            (
                "[[placement]]\ndeny = \"claude\"\non = { tag = \"a b\" }",
                "on.tag",
            ),
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());
            assert!(error.contains(says), "{text}: {error}");
        }
    }
}
