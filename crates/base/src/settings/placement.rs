//! `[[placement]]`: which harness, with which logins, may start on which
//! place, and which computers run a plugin (docs/configuration.md, "Placement"). The coordinator's rules while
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

/// One `[[placement]]` rule: exactly one of `deny`, `allow`, and `plugins`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The harnesses it denies: an id, a list of ids, or `"*"` for all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<Harnesses>,
    /// The harnesses it allows, as an exception to an earlier `deny`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<Harnesses>,
    /// The plugins it places: a name, a list of names, or `"*"` for all that run once.
    /// They run only on the computers `on` names; one that runs once goes to the first
    /// of them that can run it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Harnesses>,
    /// The places it applies to, every key given matching, or a list of such tables, one
    /// of which matches; absent: every place. For `plugins`, earlier in the list is preferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Ons>,
    /// The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start
    /// taking that source; a harness using none of them never matches.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub login: BTreeMap<LoginProvider, Login>,
    /// What a refused start says, and why a plugin does not run where the rule keeps it from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Harness ids or plugin names, as written: one or a list; `"*"` is every one.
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

/// Which places a rule applies to: one table, or a list, matched by any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Ons {
    One(On),
    Many(Vec<On>),
}

impl Ons {
    pub fn all(&self) -> &[On] {
        match self {
            Self::One(on) => std::slice::from_ref(on),
            Self::Many(all) => all,
        }
    }
}

impl From<On> for Ons {
    fn from(on: On) -> Self {
        Self::One(on)
    }
}

/// By hand, so a mistake in a table is named, which an untagged enum hides.
impl<'de> Deserialize<'de> for Ons {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        struct Either;
        impl<'de> serde::de::Visitor<'de> for Either {
            type Value = Ons;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a table such as { worker = \"NAME\" }, or a list of them")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<Ons, A::Error> {
                On::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Ons::One)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                seq: A,
            ) -> std::result::Result<Ons, A::Error> {
                Vec::deserialize(serde::de::value::SeqAccessDeserializer::new(seq)).map(Ons::Many)
            }
        }
        from.deserialize_any(Either)
    }
}

/// One place a rule applies to, or several alike.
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
            // One for plugins names none.
            (None, None) => (&NO_HARNESS, false),
        }
    }

    /// Whether it places plugin `name`, which `once` says runs once: `"*"` is for those alone.
    pub fn places(&self, name: &str, once: bool) -> bool {
        self.plugins.as_ref().is_some_and(|plugins| {
            plugins
                .ids()
                .iter()
                .any(|id| id == name || (once && id == "*"))
        })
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
        on: Some(Ons::One(On {
            worker: Some(name.to_owned()),
            ..On::default()
        })),
        reason: Some(NO_AGENTS.into()),
        ..Rule::default()
    }
}

static NO_HARNESS: Harnesses = Harnesses::Many(Vec::new());

/// `rules` checked: each with exactly one of `deny`/`allow`/`plugins`, each harness `"*"` or one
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
        let given: Vec<(&str, &Harnesses)> = [
            ("deny", &rule.deny),
            ("allow", &rule.allow),
            ("plugins", &rule.plugins),
        ]
        .into_iter()
        .filter_map(|(key, named)| Some((key, named.as_ref()?)))
        .collect();
        let (key, named) = match given.as_slice() {
            [one] => *one,
            [] => bail!("{at} has neither deny, allow, nor plugins; give one"),
            [(first, _), (second, _), ..] => {
                bail!("{at} has both {first} and {second}; give one")
            }
        };
        if key == "plugins" {
            plugins_named(&at, rule, named)?;
        } else {
            ensure!(
                !named.ids().is_empty(),
                "{at} names no harness: give an id, a list of ids, or \"*\""
            );
            for id in named.ids() {
                let Some(plugins) = plugins else { continue };
                ensure!(
                    id == "*" || known(id, plugins),
                    "{at} names unknown harness {id:?}; it takes \"*\" or one of {}",
                    crate::settings::harnesses::ids(plugins)
                );
            }
        }
        let places = rule.on.as_ref().map_or(&[][..], Ons::all);
        ensure!(
            rule.on.is_none() || !places.is_empty(),
            "{at}'s on is an empty list, which matches no place; leave it out for every place"
        );
        for on in places {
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

/// A rule for plugins: each one a rule can place, or one not known here, which another
/// computer may have.
fn plugins_named(at: &str, rule: &Rule, named: &Harnesses) -> Result<()> {
    use vendetta_plugins::{Runs, shipped_manifest};
    ensure!(
        !named.ids().is_empty(),
        "{at} names no plugin: give a name, a list of names, or \"*\""
    );
    ensure!(
        rule.login.is_empty(),
        "{at} has login, which goes with deny and allow, not with plugins"
    );
    for name in named.ids() {
        ensure!(
            name == "*" || vendetta_plugins::valid_name(name),
            "{at} names {name:?}, which is no plugin's name"
        );
        ensure!(
            shipped_manifest(name).is_none_or(|manifest| manifest.runs != Runs::Local),
            "{at} names {name}, which runs on each computer that turns it on; a rule places \
             plugins that run once or on every computer"
        );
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

            [[placement]]
            plugins = ["telegram", "another-computers"]
            on = [{ worker = "server" }, { tag = "always-on" }]
            "#,
        )
        .unwrap();
        assert_eq!(rules.len(), 4);
        assert!(rules[3].places("telegram", true) && !rules[3].places("forges", true));
        assert!(!rules[3].harnesses().0.names("claude"));
        assert_eq!(rules[3].on.as_ref().unwrap().all().len(), 2);
        // `"*"` is every plugin that runs once; one on every computer takes its name.
        let all = parse("[[placement]]\nplugins = \"*\"").unwrap();
        assert!(all[0].places("forges", true) && !all[0].places("usage", false));
        assert_eq!(
            rules[0].harnesses(),
            (&Harnesses::One("claude".into()), true)
        );
        assert_eq!(rules[0].on.as_ref().unwrap().all()[0].os, Some(Os::Macos));
        assert!(!rules[1].harnesses().1);
        assert_eq!(
            rules[1].on.as_ref().unwrap().all()[0].kind,
            Some(Kind::Host)
        );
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
                "[[placement]]\nplugins = \"ntfy\"\ndeny = \"*\"",
                "both deny and plugins",
            ),
            ("[[placement]]\nplugins = []", "names no plugin"),
            ("[[placement]]\nplugins = \"Ntfy\"", "no plugin's name"),
            (
                "[[placement]]\nplugins = \"app\"",
                "runs on each computer that turns it on",
            ),
            (
                "[[placement]]\nplugins = \"ntfy\"\nlogin = { claude = \"own\" }",
                "has login",
            ),
            ("[[placement]]\nplugins = \"ntfy\"\non = []", "empty list"),
            (
                "[[placement]]\nplugins = \"ntfy\"\non = [{ place = \"x\" }]",
                "unknown field",
            ),
            (
                "[[placement]]\ndeny = \"claude\"\non = \"studio\"",
                "or a list of them",
            ),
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
