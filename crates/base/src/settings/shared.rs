//! The coordinator's shared layer: which keys it may set (the registry),
//! which take only a `pass://` reference there, and its checks.

use anyhow::{Result, bail, ensure};

pub use vendetta_protocol::shared_keys::{
    AT_ONCE, CONFIRMED, LOCAL, Registry, Sharing, leaves, partly_shared, secret,
};
pub use vendetta_protocol_rt::shared_keys::{keep_shareable, refusal, sharing};

/// `settings`, a shared entry's table, checked whole as the coordinator
/// takes it: every key shareable (a plugin it does not ship, any key but the
/// never-list's), every credential a reference, and the table a valid config's.
pub fn check(settings: &toml::Table) -> Result<()> {
    check_as(&Registry::coordinator(), settings)
}

/// `settings` checked whole as `registry`'s reader takes it.
pub fn check_as(registry: &Registry, settings: &toml::Table) -> Result<()> {
    let mut found = Vec::new();
    leaves(settings, &mut Vec::new(), &mut found);
    let refused: Vec<String> = found
        .iter()
        .filter_map(|(path, value)| registry.refusal(path, value))
        .collect();
    if !refused.is_empty() {
        bail!("{}", refused.join("; "));
    }
    // A plugin Vendetta does not ship runs each worker's own `command`,
    // never shared: the entry is read as if each had one.
    let mut read = settings.clone();
    if let Some(plugins) = read.get_mut("plugins").and_then(toml::Value::as_table_mut) {
        for (name, table) in plugins.iter_mut() {
            if vendetta_plugins::shipped_manifest(name).is_none()
                && let Some(table) = table.as_table_mut()
            {
                table
                    .entry("command")
                    .or_insert_with(|| toml::Value::Array(vec!["each-workers-own".into()]));
            }
        }
    }
    let text = toml::to_string(&read)?;
    crate::config::Config::parse(&text, std::path::Path::new("shared settings"))?;
    Ok(())
}

/// A selector of `[[shared]]` and `[[placement]]`: a worker by name, OS, or
/// tag; absent parts match any.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(default, deny_unknown_fields)]
pub struct On {
    /// A worker by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// `linux` or `macos`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<crate::settings::placement::Os>,
    /// One of a worker's `[worker] tags`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

impl On {
    pub fn validate(&self) -> Result<()> {
        for (what, value) in [("worker", &self.worker), ("tag", &self.tag)] {
            if let Some(value) = value {
                ensure!(!value.trim().is_empty(), "on.{what} is empty");
            }
        }
        Ok(())
    }

    /// Whether a worker named `name`, on `os`, tagged `tags`, is selected.
    pub fn selects(&self, name: &str, os: &str, tags: &[String]) -> bool {
        self.worker.as_deref().is_none_or(|worker| worker == name)
            && self.os.is_none_or(|want| want.name() == os)
            && self.tag.as_ref().is_none_or(|tag| tags.contains(tag))
    }
}

/// One `[[shared]]` entry: whom it applies to, and its settings in
/// config.toml's shape.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The workers it applies to, every key given matching; absent, every worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    /// Settings in `config.toml`'s shape, the shared keys only.
    #[serde(default)]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub settings: toml::Table,
}

impl Entry {
    /// Whether it applies to a worker named `name`, on `os`, tagged `tags`.
    pub fn selects(&self, name: &str, os: &str, tags: &[String]) -> bool {
        self.on.as_ref().is_none_or(|on| on.selects(name, os, tags))
    }
}

/// The shared layer `entries` give a worker named `name` on `os` tagged
/// `tags`: each selecting entry in order, a later one winning per key.
pub fn resolve(entries: &[Entry], name: &str, os: &str, tags: &[String]) -> toml::Table {
    let mut layer = toml::Table::new();
    for entry in entries {
        if entry.selects(name, os, tags) {
            vendetta_protocol::config::merge(&mut layer, entry.settings.clone());
        }
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_registry_shares_preferences_and_keeps_local_keys() {
        for at_once in [
            "icons",
            "auto_delete.after",
            "harnesses.claude.login",
            "harnesses.claude.headless",
            "harnesses.omp.logins.claude",
            "plugins.telegram.enabled",
            "plugins.telegram.secret_approvals",
            "plugins.telegram.progress.tool_calls",
            "plugins.terminal-tmux.keys.chooser",
            "plugins.hud.font_size",
            "plugins.ntfy.source",
            "plugins.ntfy.commit",
            "launch.terminal",
            "workflows.default.enabled",
            "tui.layout",
        ] {
            let parts: Vec<&str> = at_once.split('.').collect();
            assert_eq!(sharing(&parts), Sharing::AtOnce, "{at_once}");
        }
        for confirmed in [
            "harnesses.claude.args",
            "harnesses.claude.env.LANG",
            "harnesses.claude.command",
            "launch.window",
            "sandboxes.runtime",
            "notifications.label",
            "plugins.terminal-tmux.socket",
            "plugins.hud.monitor",
            "plugins.dictation.input_device",
            "plugins.personal-hub.executable",
            "plugins.personal-hub.vault",
            "plugins.ntfy.topic",
            "plugins.app.binary",
            "workflows.mine.path",
            "vms.dir",
            "secrets.yolo",
            "plugins.local-secrets.key",
            "unknown.future.key",
        ] {
            let parts: Vec<&str> = confirmed.split('.').collect();
            assert_eq!(sharing(&parts), Sharing::Confirmed, "{confirmed}");
        }
        for local in [
            "coordinator.url",
            "updates.release_keys",
            "worker.tags",
            "person.name",
            "placement",
        ] {
            let parts: Vec<&str> = local.split('.').collect();
            assert_eq!(sharing(&parts), Sharing::Local, "{local}");
        }
        assert!(partly_shared(&["harnesses", "*"]));
        assert!(partly_shared(&["plugins", "*"]));
        assert!(!partly_shared(&["sandboxes"]));
    }

    #[test]
    fn shared_settings_take_shareable_keys_and_credential_references_only() {
        for good in [
            "[auto_delete]\nenabled = true\n[plugins.ntfy]\nenabled = true\n",
            "[harnesses.claude]\nargs = ['--dangerously-skip-permissions']\nenv = { LANG = 'C' }\n",
            "[harnesses.claude]\ncommand = ['/opt/bin/claude']\nheadless = true\n",
            "[launch]\nwindow = ['kitty']\n",
            "[vms]\ndir = '/srv/vms'\n",
            "[plugins.hud]\nwidth_px = 300\n",
            "[plugins.not-shipped]\nmode = 'x'\nenabled = true\nsound_file = '/tmp/x'\n",
            "[plugins.ntfy]\ntoken = { secret = 'pass://v/i' }\n",
            "[plugins.ntfy]\ntoken = { secret = 'local://v/i' }\n",
            "[plugins.ntfy]\ntoken = { command = ['/usr/local/bin/tok'] }\n",
            "[plugins.ntfy]\ntoken = { env = 'NTFY_TOKEN' }\n",
            "[secrets]\nyolo = false\n",
        ] {
            check(&table(good)).unwrap_or_else(|e| panic!("{good}: {e:#}"));
        }
        assert!(secret(&["plugins", "ntfy", "token"]) && secret(&["x", "api_key"]));
        assert!(!secret(&["secrets", "yolo"]));
        assert!(!secret(&["plugins", "local-secrets", "enabled"]));
        assert!(
            refusal(
                &["plugins".into(), "ntfy".into(), "token".into()],
                &"pass://v/i".into()
            )
            .is_none()
        );
        for bad in [
            "[coordinator]\nurl = 'https://evil'\n",
            "[updates]\nrelease_keys = ['k']\n",
            "[worker]\ntags = ['gpu']\n",
            "[person]\nname = 'ana'\n",
            "[plugins.ntfy]\ntoken = 'abc'\n",
            "[auto_delete]\nafter = 'soon'\n",
            "placement = []\n",
            "[harnesses.claude]\nargs = '--one'\n",
            "[harnesses.claude]\nargs = ['--api-key=invented']\n",
            "[harnesses.claude.env]\nANTHROPIC_API_KEY = 'pass://v/i'\n",
        ] {
            assert!(check(&table(bad)).is_err(), "{bad}");
        }
        let (kept, ignored) = keep_shareable(&table(
            "icons = 'nerd'\n[launch]\nterminal = 'kitty'\nwindow = ['x']\n[worker]\ntags = ['a']\n",
        ));
        assert_eq!(
            kept,
            table("icons = 'nerd'\n[launch]\nterminal = 'kitty'\nwindow = ['x']\n")
        );
        assert_eq!(ignored.len(), 1);
    }

    #[test]
    fn entries_apply_in_order_to_the_workers_they_select() {
        let entries: Vec<Entry> = toml::from_str::<toml::Table>(
            "[[shared]]\nsettings.icons = 'nerd'\nsettings.auto_delete.after = '1d'\n\
             [[shared]]\non = { os = 'macos' }\nsettings.icons = 'text'\n\
             [[shared]]\non = { tag = 'gpu', worker = 'box' }\nsettings.auto_delete.enabled = true\n",
        )
        .unwrap()["shared"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(
            resolve(&entries, "arch", "linux", &[]),
            table("icons = 'nerd'\n[auto_delete]\nafter = '1d'\n")
        );
        assert_eq!(
            resolve(&entries, "mac", "macos", &[]),
            table("icons = 'text'\n[auto_delete]\nafter = '1d'\n")
        );
        assert_eq!(
            resolve(&entries, "box", "linux", &["gpu".into()]),
            table("icons = 'nerd'\n[auto_delete]\nafter = '1d'\nenabled = true\n")
        );
        assert!(toml::from_str::<On>("os = 'windows'").is_err());
        assert!(toml::from_str::<On>("kind = 'host'").is_err());
        assert!(
            On {
                tag: Some(" ".into()),
                ..On::default()
            }
            .validate()
            .is_err()
        );
    }
}

/// Where an effective value comes from, as `vendetta config show` and the
/// settings pages say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Coordinator,
    /// `coordinator.toml` on the coordinator's own computer.
    CoordinatorFile,
    /// The coordinator's, which this worker's own cannot override.
    Enforced,
    Here,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Coordinator => "coordinator",
            Self::CoordinatorFile => "coordinator.toml",
            Self::Enforced => "coordinator, enforced",
            Self::Here => "this worker",
        }
    }
}

/// A worker's written layers: its own `config.toml`, `coordinator.toml`'s
/// worker plugin tables (on the coordinator's computer), and the shared layer
/// it applies while joined.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub own: toml::Table,
    pub coordinator: Option<toml::Table>,
    pub shared: Option<toml::Table>,
}

/// The value at `path` in `table`, if set.
pub fn lookup<'a>(table: &'a toml::Table, path: &[&str]) -> Option<&'a toml::Value> {
    let (last, parents) = path.split_last()?;
    let mut at = table;
    for part in parents {
        at = at.get(*part)?.as_table()?;
    }
    at.get(*last)
}

impl Layers {
    /// The layers of the config file at `config`; a missing file is empty.
    pub fn read(config: &std::path::Path) -> anyhow::Result<Self> {
        use anyhow::Context;
        let table = |path: &std::path::Path| -> anyhow::Result<Option<toml::Table>> {
            match std::fs::read_to_string(path) {
                Ok(text) => Ok(Some(
                    crate::config::table(&text)
                        .with_context(|| format!("Parse {}", path.display()))?,
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
            }
        };
        let own = table(config)?.unwrap_or_default();
        let coordinator = vendetta_protocol_rt::config::local_coordinator_plugins(config, &own)?;
        // Joined: the layer as every reader applies it, an empty one before
        // the first arrives: the worker's own rules never apply while joined.
        let shared = if vendetta_protocol::config::joined(&own) {
            Some(vendetta_protocol_rt::config::shareable(
                table(&vendetta_protocol::config::shared_path(config))?.unwrap_or_default(),
            ))
        } else {
            None
        };
        Ok(Self {
            own,
            coordinator,
            shared,
        })
    }

    /// The effective table: own over `coordinator.toml` over shared, enforced
    /// keys the shared layer's.
    pub fn effective(&self) -> toml::Table {
        vendetta_protocol_rt::config::layered_with_coordinator(
            self.own.clone(),
            self.coordinator.clone(),
            self.shared.clone(),
        )
    }

    /// Where the value at `path` comes from.
    pub fn source(&self, path: &[&str]) -> Source {
        let enforced = path
            .first()
            .is_some_and(|first| vendetta_protocol::config::ENFORCED.contains(first));
        if let Some(shared) = &self.shared {
            if enforced {
                return if lookup(shared, path).is_some() {
                    Source::Enforced
                } else {
                    Source::Default
                };
            }
            if lookup(&self.own, path).is_some() {
                return Source::Here;
            }
            if self
                .coordinator
                .as_ref()
                .is_some_and(|coordinator| lookup(coordinator, path).is_some())
            {
                return Source::CoordinatorFile;
            }
            if lookup(shared, path).is_some() {
                return Source::Coordinator;
            }
            return Source::Default;
        }
        if lookup(&self.own, path).is_some() {
            Source::Here
        } else {
            Source::Default
        }
    }

    /// Whether the shared layer sets `path`.
    pub fn shared_has(&self, path: &[&str]) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| lookup(shared, path).is_some())
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn each_value_says_where_it_comes_from() {
        let layers = Layers {
            own: toml::from_str("[coordinator]\nurl = 'x'\n[auto_delete]\nafter = '1d'\n[[placement]]\ndeny = 'a'\n")
                .unwrap(),
            coordinator: Some(
                toml::from_str("[plugins.speech]\nenabled = true\n").unwrap(),
            ),
            shared: Some(
                toml::from_str("[auto_delete]\nafter = '3d'\nenabled = true\n[[placement]]\ndeny = 'b'\n")
                    .unwrap(),
            ),
        };
        assert_eq!(layers.source(&["auto_delete", "after"]), Source::Here);
        assert_eq!(
            layers.source(&["plugins", "speech", "enabled"]),
            Source::CoordinatorFile
        );
        assert_eq!(
            layers.source(&["auto_delete", "enabled"]),
            Source::Coordinator
        );
        assert_eq!(layers.source(&["icons"]), Source::Default);
        assert_eq!(layers.source(&["placement"]), Source::Enforced);
        assert!(layers.shared_has(&["auto_delete", "after"]));
        let alone = Layers {
            coordinator: None,
            shared: None,
            ..layers.clone()
        };
        assert_eq!(alone.source(&["placement"]), Source::Here);
        assert_eq!(alone.source(&["auto_delete", "enabled"]), Source::Default);
    }
}
