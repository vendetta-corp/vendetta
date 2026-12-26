//! What a supervised plugin needs: its config, the end-of-life signals from
//! the worker, and a feed of agent changes from the control socket.
use anyhow::{Context, Result};
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use std::{
    fmt,
    marker::PhantomData,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_protocol::{AgentInfo, Event, Topic, config::plugin_view};
use vendetta_protocol_rt::{Client, config_path};

pub use vendetta_protocol_rt::{control_socket, terminating, watch_termination};

/// The command line of a plugin that takes only `--config`: the config file
/// it names, if any. `name` and `about` are what its help shows, `version`
/// its package's (`env!("CARGO_PKG_VERSION")`).
pub fn config_flag(
    name: &'static str,
    version: &'static str,
    about: &'static str,
) -> Option<PathBuf> {
    clap::Command::new(name)
        .version(version)
        .about(about)
        .arg(
            clap::Arg::new("config")
                .long("config")
                .value_name("CONFIG")
                .value_parser(clap::value_parser!(PathBuf))
                .help("Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path"),
        )
        .get_matches()
        .remove_one("config")
}

/// Parse the shared config file for plugin `name`, which takes it when `check`
/// does. A missing default file reads as empty. Each `[plugins.NAME]` table
/// lacks the keys only the core reads
/// ([`vendetta_protocol::config::hidden_from_plugin`]). A coordinator's shared
/// value of the plugin's that does not parse, or that `check` refuses, is left
/// out and logged ([`vendetta_protocol_rt::config::read_plugin`]).
pub fn load_config<T: DeserializeOwned>(
    explicit: Option<&Path>,
    name: &str,
    check: impl Fn(&T) -> Result<()>,
) -> Result<T> {
    load_with(
        explicit,
        name,
        |raw, lines| match plugin_view(raw, None)? {
            None if lines => toml::from_str(raw),
            None => toml::Value::Table(toml::from_str(raw)?).try_into(),
            Some(file) => toml::Value::Table(file).try_into(),
        },
        check,
    )
}

/// A plugin's own `[plugins.NAME]` table from the shared config file, and
/// whether the file is a person's worker's (it has a `[person]`).
pub struct PluginTable<T> {
    pub settings: Option<T>,
    pub person: bool,
}

/// Reads `[plugins.NAME]` and `[person]` from the config file Vendetta
/// uses, or `explicit`; a missing default file reads as empty, and every
/// other table is left to its owner. The table lacks the keys only the core
/// reads ([`vendetta_protocol::config::hidden_from_plugin`]).
pub fn plugin_table<T: DeserializeOwned>(
    explicit: Option<&Path>,
    name: &str,
) -> Result<PluginTable<T>> {
    checked_table(explicit, name, |_| Ok(()))
}

/// [`plugin_table`] of a plugin whose settings have rules of their own, which
/// `check` holds: every plugin with a shareable key (`x-shared`) and such a rule
/// reads its table with this, so a shared value that breaks one is left out and
/// logged ([`vendetta_protocol_rt::config::read_plugin`]) instead of stopping it.
pub fn checked_table<T: DeserializeOwned>(
    explicit: Option<&Path>,
    name: &str,
    check: impl Fn(&T) -> Result<()>,
) -> Result<PluginTable<T>> {
    load_with(
        explicit,
        name,
        |raw, lines| read_plugin_table(raw, name, lines),
        |table: &PluginTable<T>| table.settings.as_ref().map_or(Ok(()), &check),
    )
}

/// [`plugin_table`] of this worker's own file alone, with nothing of a
/// coordinator's shared layer: whose a setting is.
pub fn own_table<T: DeserializeOwned>(
    explicit: Option<&Path>,
    name: &str,
) -> Result<PluginTable<T>> {
    let (path, raw) = config_text(explicit)?;
    let raw = raw.unwrap_or_default();
    parse_plugin_table(&raw, name)
        .map_err(|error| vendetta_protocol_rt::config::misread(&error, "", &path, &raw, &raw))
}

/// [`plugin_table`] from a config file's text.
pub fn parse_plugin_table<T: DeserializeOwned>(
    raw: &str,
    name: &str,
) -> Result<PluginTable<T>, toml::de::Error> {
    read_plugin_table(raw, name, true)
}

fn read_plugin_table<T: DeserializeOwned>(
    raw: &str,
    name: &str,
    lines: bool,
) -> Result<PluginTable<T>, toml::de::Error> {
    match plugin_view(raw, Some(name))? {
        None if lines => File(name, PhantomData).deserialize(toml::Deserializer::parse(raw)?),
        None => File(name, PhantomData)
            .deserialize(toml::Value::Table(toml::from_str::<toml::Table>(raw)?)),
        Some(file) => File(name, PhantomData).deserialize(toml::Value::Table(file)),
    }
}

fn load_with<T>(
    explicit: Option<&Path>,
    name: &str,
    parse: impl Fn(&str, bool) -> Result<T, toml::de::Error>,
    check: impl Fn(&T) -> Result<()>,
) -> Result<T> {
    let (path, raw) = config_text(explicit)?;
    let own = raw.as_deref().unwrap_or_default();
    let read = |text: &str| {
        let read = parse(text, text == own)
            .map_err(|error| vendetta_protocol_rt::config::misread(&error, "", &path, own, text))?;
        check(&read)?;
        Ok(read)
    };
    match raw {
        Some(_) => vendetta_protocol_rt::config::read_plugin(&path, own, name, read),
        None => read(""),
    }
}

/// The config file at `explicit`, else the one Vendetta uses, and its text;
/// none for a missing default file.
fn config_text(explicit: Option<&Path>) -> Result<(PathBuf, Option<String>)> {
    let (path, explicit) = config_path(explicit.map(Path::to_path_buf));
    if !explicit && !path.exists() {
        return Ok((path, None));
    }
    let raw = std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
    Ok((path, Some(raw)))
}

/// The config file, read for one plugin's table.
struct File<'a, T>(&'a str, PhantomData<T>);

impl<'de, T: DeserializeOwned> DeserializeSeed<'de> for File<'_, T> {
    type Value = PluginTable<T>;
    fn deserialize<D: Deserializer<'de>>(self, file: D) -> Result<Self::Value, D::Error> {
        file.deserialize_map(self)
    }
}

impl<'de, T: DeserializeOwned> Visitor<'de> for File<'_, T> {
    type Value = PluginTable<T>;
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a config file")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut file: A) -> Result<Self::Value, A::Error> {
        let mut table = PluginTable {
            settings: None,
            person: false,
        };
        while let Some(key) = file.next_key::<String>()? {
            match key.as_str() {
                "plugins" => table.settings = file.next_value_seed(Plugins(self.0, PhantomData))?,
                "person" => {
                    file.next_value::<IgnoredAny>()?;
                    table.person = true;
                }
                _ => {
                    file.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(table)
    }
}

/// The `[plugins]` table, read for one plugin's.
struct Plugins<'a, T>(&'a str, PhantomData<T>);

impl<'de, T: DeserializeOwned> DeserializeSeed<'de> for Plugins<'_, T> {
    type Value = Option<T>;
    fn deserialize<D: Deserializer<'de>>(self, plugins: D) -> Result<Self::Value, D::Error> {
        plugins.deserialize_map(self)
    }
}

impl<'de, T: DeserializeOwned> Visitor<'de> for Plugins<'_, T> {
    type Value = Option<T>;
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a table of plugins")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut plugins: A) -> Result<Self::Value, A::Error> {
        let mut settings = None;
        while let Some(key) = plugins.next_key::<String>()? {
            if key == self.0 {
                settings = Some(plugins.next_value()?);
            } else {
                plugins.next_value::<IgnoredAny>()?;
            }
        }
        Ok(settings)
    }
}

/// Core change hints, and the agent list they ask a plugin to reread.
pub struct Feed {
    client: Client,
    dirty: bool,
    /// The worker's harnesses, and whether they changed since the last read.
    harnesses: vendetta_protocol::Harnesses,
    harnesses_due: bool,
    /// Whether a hint of the extra topics arrived since [`Feed::take_extra`].
    extra: bool,
}

impl Feed {
    /// Connect, subscribe, and start dirty so the first read is complete.
    pub fn connect(name: &str) -> Result<Self> {
        Self::connect_with(name, &[])
    }

    /// [`Feed::connect`], also hearing `extra` topics, which
    /// [`Feed::take_extra`] reports.
    pub fn connect_with(name: &str, extra: &[Topic]) -> Result<Self> {
        let client = Client::connect(&control_socket()?, name)?;
        let mut topics = vec![Topic::Agents, Topic::Harnesses, Topic::Resync];
        topics.extend_from_slice(extra);
        client.subscribe(&topics)?;
        client.call("report_health", serde_json::json!({"state":"running"}))?;
        Ok(Self {
            client,
            dirty: true,
            harnesses: Default::default(),
            harnesses_due: true,
            extra: true,
        })
    }

    /// Wait up to `timeout` for a change hint; this is the plugin's tick.
    pub fn wait(&mut self, timeout: Duration) -> Result<()> {
        if let Some(event) = self.client.next_event(timeout)? {
            self.note(&event);
            for event in self.client.drain_events()? {
                self.note(&event);
            }
        }
        Ok(())
    }

    fn note(&mut self, event: &Event) {
        match event {
            Event::Agents => self.dirty = true,
            Event::Harnesses => self.harnesses_due = true,
            Event::Resync => (self.dirty, self.harnesses_due, self.extra) = (true, true, true),
            _ => self.extra = true,
        }
    }

    /// Whether an extra topic's hint, or a resync, arrived since the last call.
    pub fn take_extra(&mut self) -> bool {
        std::mem::take(&mut self.extra)
    }

    /// Whether agents changed since the last [`Feed::agents`].
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Read the agents again on the next [`Feed::agents`], as for a new view.
    pub fn refresh(&mut self) {
        self.dirty = true;
    }

    /// The control connection, for calls beyond the agents.
    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn closed(&self) -> bool {
        self.client.closed()
    }

    /// The worker's harnesses, read again after it says they changed; the
    /// last ones while a read fails, so the next tick retries.
    pub fn harnesses(&mut self) -> &vendetta_protocol::Harnesses {
        if self.harnesses_due
            && let Ok(harnesses) = self.client.harnesses()
        {
            self.harnesses = harnesses;
            self.harnesses_due = false;
        }
        &self.harnesses
    }

    /// The live agents, rebuilt from the core. An error leaves the feed dirty
    /// so the next tick retries.
    pub fn agents(&mut self) -> Result<Vec<AgentInfo>> {
        let listing = self
            .client
            .request(&vendetta_protocol::rpc::agents::ListAgents {})?;
        self.dirty = false;
        Ok(listing.agents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, Deserialize, PartialEq)]
    #[serde(default, deny_unknown_fields)]
    struct Settings {
        name: String,
    }

    /// The same file read whole, as each plugin once did.
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Whole {
        plugins: WholePlugins,
        person: Option<toml::Value>,
    }

    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct WholePlugins {
        mine: Option<Settings>,
    }

    #[test]
    fn a_plugin_reads_its_own_table_and_errors_as_the_whole_file_would() {
        let raw =
            "[master]\nproject = 'x'\n[plugins.other]\nanything = 1\n[plugins.mine]\nname = 'a'\n";
        let table: PluginTable<Settings> = parse_plugin_table(raw, "mine").unwrap();
        assert_eq!(table.settings.unwrap().name, "a");
        assert!(!table.person);
        let table: PluginTable<Settings> = parse_plugin_table("[person]\n", "mine").unwrap();
        assert!(table.person && table.settings.is_none());
        assert!(
            parse_plugin_table::<Settings>("", "mine")
                .unwrap()
                .settings
                .is_none()
        );
        for raw in [
            "[plugins.mine]\nname = 5\n",
            "[plugins.mine]\nother = 'a'\n",
            "plugins = 5\n",
            "[plugins.mine\n",
        ] {
            let whole = toml::from_str::<Whole>(raw).err().unwrap().to_string();
            let table = parse_plugin_table::<Settings>(raw, "mine")
                .err()
                .unwrap()
                .to_string();
            assert_eq!(
                table.replace("a table of plugins", "struct WholePlugins"),
                whole
            );
        }
        let whole: Whole = toml::from_str("[person]\n").unwrap();
        assert!(whole.person.is_some() && whole.plugins.mine.is_none());
    }

    /// A plugin that denies unknown keys starts whatever of the core's keys its
    /// table holds, shared or its own, and still refuses one of its own it
    /// does not know.
    #[test]
    fn a_plugin_never_sees_the_cores_keys_but_enabled() {
        let raw = "[plugins.mine]\nname = 'a'\nsource = 'shipped'\ncommit = '0123'\n\
                   command = ['x']\nsecret_approvals = false\nhost_only = true\n";
        let table: PluginTable<Settings> = parse_plugin_table(raw, "mine").unwrap();
        assert_eq!(table.settings.unwrap().name, "a");
        let raw = format!("{raw}enabled = true\n");
        assert!(
            parse_plugin_table::<Settings>(&raw, "mine")
                .is_err_and(|error| error.to_string().contains("unknown field `enabled`"))
        );
        let raw = "[plugins.mine]\nsource = 'shipped'\nother = 1\n";
        let error = parse_plugin_table::<Settings>(raw, "mine").err().unwrap();
        assert!(
            error.to_string().contains("unknown field `other`"),
            "{error}"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Its error names the line that is wrong, though a key was left out.
        for (wrong, line) in [
            ("other = 1", "other: unknown"),
            ("name = 5", "name: invalid"),
        ] {
            let raw = format!("icons = 'text'\n[plugins.mine]\nsource = 'shipped'\n{wrong}\n");
            std::fs::write(&path, raw).unwrap();
            let error = plugin_table::<Settings>(Some(&path), "mine").err().unwrap();
            let error = format!("{error:#}");
            assert!(
                error.contains(&format!("config.toml: line 4, plugins.mine.{line}")),
                "{error}"
            );
        }
        // Joined, the text read is in no file: still the line of the config.
        let raw = "[coordinator]\nurl = 'https://c'\n\n[plugins.mine]\nname = 5\n";
        std::fs::write(&path, raw).unwrap();
        let shared = dir.path().join("shared.toml");
        std::fs::write(&shared, "icons = 'text'\n").unwrap();
        let table = plugin_table::<Settings>(Some(&path), "mine").err().unwrap();
        let whole = load_config::<Whole>(Some(&path), "mine", |_| Ok(()))
            .err()
            .unwrap();
        for error in [table, whole].map(|error| format!("{error:#}")) {
            assert!(error.contains("config.toml: line 5, "), "{error}");
            assert!(error.contains("name: invalid"), "{error}");
        }
        std::fs::remove_file(&shared).unwrap();
        std::fs::write(
            &path,
            "[plugins.mine]\nname = 'b'\nsource = 'shipped'\ncommit = '0123'\n\
             [plugins.other]\ncommand = ['x']\n",
        )
        .unwrap();
        let whole: Whole = load_config(Some(&path), "mine", |_| Ok(())).unwrap();
        assert_eq!(whole.plugins.mine.unwrap().name, "b");
    }
}
